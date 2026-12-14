import asyncio
import concurrent.futures
import inspect
import json
import logging
import re
import socket
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import edge_tts

try:
    import aiohttp
except ImportError:
    aiohttp = None

logging.basicConfig(
    level=logging.INFO,
    format="%(asctime)s %(levelname)s %(message)s",
    stream=sys.stderr,
)
logger = logging.getLogger("edge-tts-daemon")

LOOP = asyncio.new_event_loop()
SUPPORTS_CONNECTOR = "connector" in inspect.signature(edge_tts.Communicate.__init__).parameters

FALLBACK_VOICE = {
    "ru-RU-DmitryNeural": "ru-RU-SvetlanaNeural",
    "ru-RU-SvetlanaNeural": "ru-RU-DmitryNeural",
    "en-US-ChristopherNeural": "en-US-JennyNeural",
    "en-US-JennyNeural": "en-US-ChristopherNeural",
}

FIRST_CHUNK_TIMEOUT_SECS = 10.0
CHUNK_IDLE_TIMEOUT_SECS = 10.0
MAX_REQUEST_BODY_BYTES = 64 * 1024


def _run_loop():
    asyncio.set_event_loop(LOOP)
    LOOP.run_forever()


threading.Thread(target=_run_loop, daemon=True).start()


def _prepare_text(raw: str) -> str:
    # Убираем кавычки и управляющие символы, но не делаем html.escape (edge_tts экранирует SSML сам).
    # Переносы строк превращаем в естественные паузы между предложениями.
    cleaned = raw.replace('"', "").replace("«", "").replace("»", "")
    cleaned = re.sub(r"[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]", " ", cleaned)
    lines = [re.sub(r"\s+", " ", line).strip() for line in cleaned.splitlines() if line.strip()]
    if not lines:
        return ""

    out = lines[0]
    for line in lines[1:]:
        if out[-1] in ".!?…,;:—-":
            out = f"{out} {line}"
        else:
            out = f"{out}. {line}"
    return out


def _clean_punctuation_for_retry(text: str) -> str:
    cleaned = re.sub(r"[^\w\s.,!?а-яА-ЯёЁ-]", " ", text)
    cleaned = re.sub(r"\s+", " ", cleaned).strip()
    return cleaned


def _is_no_audio_error(err: Exception) -> bool:
    return "NoAudioReceived" in type(err).__name__ or "NoAudioReceived" in str(err)


async def _stream_once(
    text: str,
    voice: str,
    rate: str,
    q: asyncio.Queue,
    cancel_event: asyncio.Event,
) -> bool:
    """
    Стримит один непрерывный WebSocket-поток edge-tts по IPv4 с per-chunk idle timeout.
    Возвращает True, если хотя бы один аудиочанк уже был отправлен в очередь.
    """
    conn = (
        aiohttp.TCPConnector(family=socket.AF_INET)
        if (aiohttp is not None and SUPPORTS_CONNECTOR)
        else None
    )
    kwargs = {"text": text, "voice": voice, "rate": rate}
    if conn is not None:
        kwargs["connector"] = conn

    communicate = edge_tts.Communicate(**kwargs)
    stream = communicate.stream()
    got_audio = False

    try:
        while True:
            if cancel_event.is_set():
                return got_audio
            timeout = FIRST_CHUNK_TIMEOUT_SECS if not got_audio else CHUNK_IDLE_TIMEOUT_SECS
            try:
                chunk = await asyncio.wait_for(stream.__anext__(), timeout=timeout)
            except StopAsyncIteration:
                break
            if chunk["type"] == "audio" and chunk["data"]:
                got_audio = True
                await q.put(chunk["data"])
    except Exception as exc:
        # Пробрасываем наверх с пометкой, успели ли отправить хотя бы один чанк
        raise _StreamError(got_audio, exc) from exc
    finally:
        try:
            await stream.aclose()
        except Exception:
            pass
        if conn is not None and not conn.closed:
            try:
                await conn.close()
            except Exception:
                pass

    if not got_audio:
        raise RuntimeError("NoAudioReceived")
    return True


class _StreamError(Exception):
    def __init__(self, sent_any: bool, cause: Exception):
        super().__init__(str(cause))
        self.sent_any = sent_any
        self.cause = cause


async def stream_to_queue(
    text: str,
    voice: str,
    rate: str,
    q: asyncio.Queue,
    cancel_event: asyncio.Event,
):
    """
    Один непрерывный поток на сообщение:
    - Мгновенный старт (отдаёт чанки сразу по приходу от Microsoft).
    - Нет общего лимита на длительность всего текста (только per-chunk idle timeout).
    - Ретрай выполняется ТОЛЬКО если ещё не было отправлено ни одного байта:
      сначала тем же голосом, парный голос — только при явном NoAudioReceived.
    - Никогда не склеивает два разных голоса в одном сообщении.
    """
    try:
        await _stream_once(text, voice, rate, q, cancel_event)
        await q.put(None)
        return
    except _StreamError as wrapped:
        cause = wrapped.cause
        if wrapped.sent_any:
            logger.error(
                "TTS mid-stream error (voice=%s, len=%d): %s",
                voice,
                len(text),
                type(cause).__name__,
            )
            await q.put(cause)
            return
        first_err = cause
    except Exception as err:
        first_err = err

    logger.warning(
        "TTS initial attempt failed before first byte (voice=%s, len=%d): %s",
        voice,
        len(text),
        type(first_err).__name__,
    )

    if cancel_event.is_set():
        return

    # Повтор №1: тем же выбранным голосом с очищенной пунктуацией
    await asyncio.sleep(0.15)
    cleaned = _clean_punctuation_for_retry(text) or text
    retry_voice = FALLBACK_VOICE.get(voice, voice) if _is_no_audio_error(first_err) else voice

    try:
        await _stream_once(cleaned, retry_voice, rate, q, cancel_event)
        await q.put(None)
    except _StreamError as wrapped:
        cause = wrapped.cause
        logger.error(
            "TTS retry failed (voice=%s, sent_any=%s): %s",
            retry_voice,
            wrapped.sent_any,
            type(cause).__name__,
        )
        await q.put(cause)
    except Exception as second_err:
        logger.error(
            "TTS retry failed (voice=%s, sent_any=False): %s",
            retry_voice,
            type(second_err).__name__,
        )
        await q.put(second_err)


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self):
        if self.path == "/health":
            if not LOOP.is_running():
                self.send_error(500, "Event loop is not running")
                return
            self.send_response(200)
            self.send_header("Content-Type", "text/plain")
            self.send_header("Content-Length", "2")
            self.end_headers()
            self.wfile.write(b"ok")
            return
        self.send_error(404)

    def do_POST(self):
        if self.path != "/tts":
            self.send_error(404)
            return

        cancel_event = None
        headers_sent = False

        try:
            length = int(self.headers.get("Content-Length", "0"))
            if length <= 0 or length > MAX_REQUEST_BODY_BYTES:
                self.send_error(400, "Invalid Content-Length")
                return
            payload = json.loads(self.rfile.read(length).decode("utf-8"))
            raw_text = payload.get("text", "").strip()
            voice = payload.get("voice", "ru-RU-DmitryNeural")
            rate = payload.get("rate", "+0%")

            prepared = _prepare_text(raw_text)
            if not prepared or not any(ch.isalnum() for ch in prepared):
                self.send_error(400, "Empty text")
                return

            async def _init_queue():
                return asyncio.Queue(), asyncio.Event()

            q, cancel_event = asyncio.run_coroutine_threadsafe(_init_queue(), LOOP).result(
                timeout=5.0
            )
            asyncio.run_coroutine_threadsafe(
                stream_to_queue(prepared, voice, rate, q, cancel_event),
                LOOP,
            )

            first = asyncio.run_coroutine_threadsafe(q.get(), LOOP).result(timeout=24.0)
            if isinstance(first, Exception):
                raise first

            self.send_response(200)
            self.send_header("Content-Type", "audio/mpeg")
            self.send_header("Transfer-Encoding", "chunked")
            self.end_headers()
            headers_sent = True

            def write_chunk(data: bytes):
                self.wfile.write(f"{len(data):X}\r\n".encode("ascii"))
                self.wfile.write(data)
                self.wfile.write(b"\r\n")
                self.wfile.flush()

            stream_failed = False
            if first is not None:
                write_chunk(first)
                while True:
                    item = asyncio.run_coroutine_threadsafe(q.get(), LOOP).result(timeout=20.0)
                    if item is None:
                        break
                    if isinstance(item, Exception):
                        stream_failed = True
                        break
                    write_chunk(item)

            if stream_failed:
                # Не отправляем завершающий "0\r\n\r\n", чтобы клиент понял обрыв и не кэшировал битый MP3
                self.close_connection = True
                return

            self.wfile.write(b"0\r\n\r\n")
            self.wfile.flush()
        except concurrent.futures.TimeoutError:
            if cancel_event is not None:
                LOOP.call_soon_threadsafe(cancel_event.set)
            if headers_sent:
                self.close_connection = True
                return
            err = b"timed out waiting for edge-tts stream"
            try:
                self.send_response(502)
                self.send_header("Content-Type", "text/plain; charset=utf-8")
                self.send_header("Content-Length", str(len(err)))
                self.end_headers()
                self.wfile.write(err)
            except Exception:
                pass
        except Exception as e:
            if cancel_event is not None:
                LOOP.call_soon_threadsafe(cancel_event.set)
            if headers_sent:
                self.close_connection = True
                return
            msg = str(e).strip() or type(e).__name__
            err = msg.encode("utf-8", errors="replace")
            try:
                self.send_response(502)
                self.send_header("Content-Type", "text/plain; charset=utf-8")
                self.send_header("Content-Length", str(len(err)))
                self.end_headers()
                self.wfile.write(err)
            except Exception:
                pass

    def log_message(self, format, *args):
        return


if __name__ == "__main__":
    logger.info("Starting edge-tts-daemon on 127.0.0.1:8765")
    server = ThreadingHTTPServer(("127.0.0.1", 8765), Handler)
    server.serve_forever()
