import asyncio
import concurrent.futures
import hmac
import inspect
import json
import logging
import os
import re
import socket
import sys
import threading
import time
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

# Microsoft's ru-RU-* shard intermittently stalls/times out on both IPv4 & IPv6;
# US Multilingual Neural voices speak Russian natively and stay fast (~0.8-1.5s).
MULTILINGUAL_FALLBACK_VOICE = {
    "ru-RU-DmitryNeural": "en-US-BrianMultilingualNeural",
    "ru-RU-SvetlanaNeural": "en-US-EmmaMultilingualNeural",
}

ALLOWED_VOICES = frozenset(
    set(FALLBACK_VOICE.keys()) | set(MULTILINGUAL_FALLBACK_VOICE.values())
)
RATE_PATTERN = re.compile(r"^[+-]\d{1,3}%$")

PRIMARY_FAST_TIMEOUT_SECS = 4.0
FIRST_CHUNK_TIMEOUT_SECS = 7.0
CHUNK_IDLE_TIMEOUT_SECS = 8.0
FIRST_BYTE_OUTER_TIMEOUT_SECS = 14.0
DEGRADED_VOICE_TTL_SECS = 300.0
MAX_REQUEST_BODY_BYTES = 8 * 1024
MAX_TEXT_CHARS = 1000
MAX_CONCURRENT_SYNTH = 8
SYNTH_SEMAPHORE = threading.Semaphore(MAX_CONCURRENT_SYNTH)
TTS_DAEMON_TOKEN = os.environ.get("TTS_DAEMON_TOKEN", "").strip()

# Accessed exclusively from the single-threaded asyncio LOOP inside stream_to_queue.
DEGRADED_VOICES_UNTIL: dict[str, float] = {}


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
    first_chunk_timeout: float = FIRST_CHUNK_TIMEOUT_SECS,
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
            timeout = first_chunk_timeout if not got_audio else CHUNK_IDLE_TIMEOUT_SECS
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


def _is_timeout_error(err: Exception) -> bool:
    return isinstance(err, (TimeoutError, asyncio.TimeoutError)) or "Timeout" in type(err).__name__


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
    - Если кластер ru-RU-* зависает по таймауту (>4с), мгновенно переключается на парный
      по полу Multilingual Neural голос (US-кластер) и кэширует обход на 5 минут.
    - Никогда не склеивает два разных голоса в одном сообщении.
    """
    now = time.monotonic()
    ml_fallback = MULTILINGUAL_FALLBACK_VOICE.get(voice)
    bypassed_degraded = ml_fallback is not None and now < DEGRADED_VOICES_UNTIL.get(voice, 0.0)
    initial_voice = ml_fallback if bypassed_degraded else voice
    initial_timeout = (
        PRIMARY_FAST_TIMEOUT_SECS
        if (ml_fallback is not None and not bypassed_degraded)
        else FIRST_CHUNK_TIMEOUT_SECS
    )

    try:
        await _stream_once(
            text,
            initial_voice,
            rate,
            q,
            cancel_event,
            first_chunk_timeout=initial_timeout,
        )
        if not bypassed_degraded:
            DEGRADED_VOICES_UNTIL.pop(voice, None)
        await q.put(None)
        return
    except _StreamError as wrapped:
        cause = wrapped.cause
        if wrapped.sent_any:
            logger.error(
                "TTS mid-stream error (voice=%s, len=%d): %s",
                initial_voice,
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
        initial_voice,
        len(text),
        type(first_err).__name__,
    )

    if cancel_event.is_set():
        await q.put(None)
        return

    # Если родной ru-RU-* завис до первого байта — ставим circuit breaker на 5 мин и сразу идём в Multilingual
    if ml_fallback is not None and not bypassed_degraded and _is_timeout_error(first_err):
        DEGRADED_VOICES_UNTIL[voice] = time.monotonic() + DEGRADED_VOICE_TTL_SECS
        logger.warning(
            "Marking %s degraded for %ds -> failing over to %s",
            voice,
            int(DEGRADED_VOICE_TTL_SECS),
            ml_fallback,
        )
        retry_voice = ml_fallback
        retry_text = text
    else:
        await asyncio.sleep(0.15)
        retry_text = _clean_punctuation_for_retry(text) or text
        retry_voice = (
            FALLBACK_VOICE.get(initial_voice, initial_voice)
            if _is_no_audio_error(first_err)
            else initial_voice
        )

    try:
        await _stream_once(
            retry_text,
            retry_voice,
            rate,
            q,
            cancel_event,
            first_chunk_timeout=FIRST_CHUNK_TIMEOUT_SECS,
        )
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
    timeout = 15

    def _send_plain(self, code: int, body: bytes):
        self.send_response(code)
        self.send_header("Content-Type", "text/plain; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        if code >= 400:
            # Закрываем HTTP/1.1 keep-alive соединение при раннем отказе до чтения rfile,
            # иначе непрочитанное тело POST десинхронизирует следующий запрос в пуле.
            self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path == "/health":
            if not LOOP.is_running():
                self.send_error(500, "Event loop is not running")
                return
            self._send_plain(200, b"ok")
            return
        self.send_error(404)

    def do_POST(self):
        if self.path != "/tts":
            self.send_error(404)
            return

        if TTS_DAEMON_TOKEN:
            provided = (self.headers.get("X-Internal-Token") or "").strip()
            if not hmac.compare_digest(
                provided.encode("utf-8"),
                TTS_DAEMON_TOKEN.encode("utf-8"),
            ):
                self._send_plain(401, b"unauthorized")
                return

        if not SYNTH_SEMAPHORE.acquire(blocking=False):
            self._send_plain(503, b"tts daemon busy")
            return

        cancel_event = None
        synth_fut = None
        get_fut = None
        headers_sent = False

        try:
            try:
                length = int(self.headers.get("Content-Length", "0"))
            except ValueError:
                self._send_plain(400, b"Invalid Content-Length")
                return
            if length <= 0 or length > MAX_REQUEST_BODY_BYTES:
                self._send_plain(400, b"Invalid Content-Length")
                return
            try:
                payload = json.loads(self.rfile.read(length).decode("utf-8"))
            except Exception:
                self._send_plain(400, b"Invalid JSON payload")
                return
            if not isinstance(payload, dict):
                self._send_plain(400, b"JSON body must be an object")
                return

            raw_text = payload.get("text", "")
            voice = payload.get("voice", "ru-RU-DmitryNeural")
            rate = payload.get("rate", "+0%")
            if not isinstance(raw_text, str) or not isinstance(voice, str) or not isinstance(rate, str):
                self._send_plain(400, b"text, voice, and rate must be strings")
                return
            if voice not in ALLOWED_VOICES:
                self._send_plain(400, b"Unsupported voice")
                return
            if not RATE_PATTERN.match(rate.strip()):
                self._send_plain(400, b"Invalid rate")
                return

            prepared = _prepare_text(raw_text.strip())
            if not prepared or not any(ch.isalnum() for ch in prepared):
                self._send_plain(400, b"Empty text")
                return
            if len(prepared) > MAX_TEXT_CHARS:
                self._send_plain(400, b"Text too long")
                return

            async def _init_queue():
                return asyncio.Queue(), asyncio.Event()

            q, cancel_event = asyncio.run_coroutine_threadsafe(_init_queue(), LOOP).result(
                timeout=5.0
            )
            synth_fut = asyncio.run_coroutine_threadsafe(
                stream_to_queue(prepared, voice, rate.strip(), q, cancel_event),
                LOOP,
            )

            get_fut = asyncio.run_coroutine_threadsafe(q.get(), LOOP)
            first = get_fut.result(timeout=FIRST_BYTE_OUTER_TIMEOUT_SECS)
            get_fut = None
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
                    get_fut = asyncio.run_coroutine_threadsafe(q.get(), LOOP)
                    item = get_fut.result(timeout=15.0)
                    get_fut = None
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
            if get_fut is not None:
                get_fut.cancel()
            if cancel_event is not None:
                LOOP.call_soon_threadsafe(cancel_event.set)
            if synth_fut is not None:
                synth_fut.cancel()
            if headers_sent:
                self.close_connection = True
                return
            try:
                self._send_plain(502, b"timed out waiting for edge-tts stream")
            except Exception:
                pass
        except Exception as e:
            if get_fut is not None:
                get_fut.cancel()
            if cancel_event is not None:
                LOOP.call_soon_threadsafe(cancel_event.set)
            if synth_fut is not None:
                synth_fut.cancel()
            if headers_sent:
                self.close_connection = True
                return
            msg = str(e).strip() or type(e).__name__
            err = msg.encode("utf-8", errors="replace")
            try:
                self._send_plain(502, err)
            except Exception:
                pass
        finally:
            SYNTH_SEMAPHORE.release()

    def log_message(self, format, *args):
        return


if __name__ == "__main__":
    logger.info("Starting edge-tts-daemon on 127.0.0.1:8765")
    server = ThreadingHTTPServer(("127.0.0.1", 8765), Handler)
    server.daemon_threads = True
    server.serve_forever()
