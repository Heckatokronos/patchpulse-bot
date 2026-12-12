import asyncio
import concurrent.futures
import json
import logging
import re
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import edge_tts

logging.basicConfig(
    level=logging.INFO,
    format="%(asctime)s %(levelname)s %(message)s",
    stream=sys.stderr,
)
logger = logging.getLogger("edge-tts-daemon")

LOOP = asyncio.new_event_loop()

FALLBACK_VOICE = {
    "ru-RU-DmitryNeural": "ru-RU-SvetlanaNeural",
    "ru-RU-SvetlanaNeural": "ru-RU-DmitryNeural",
    "en-US-ChristopherNeural": "en-US-JennyNeural",
    "en-US-JennyNeural": "en-US-ChristopherNeural",
}

FIRST_SEGMENT_MAX_CHARS = 100
MAX_SEGMENT_CHARS = 180
CHUNK_IDLE_TIMEOUT_SECS = 10.0

# Сокращения, после которых точка не является концом предложения
ABBREV_RE = re.compile(r"\b(т\.д|т\.п|т\.е|т\.к|и т\.д|и т\.п|др|пр|г|гг|ул|д|стр|руб|коп)\.", re.IGNORECASE)
SENTENCE_SPLIT_RE = re.compile(r"(?<=[.!?…])\s+")


def _run_loop():
    asyncio.set_event_loop(LOOP)
    LOOP.run_forever()


threading.Thread(target=_run_loop, daemon=True).start()


def _sanitize_text(raw: str) -> str:
    # Убираем кавычки и управляющие символы, но не делаем html.escape (edge_tts экранирует SSML сам)
    cleaned = raw.replace('"', "").replace("«", "").replace("»", "")
    cleaned = re.sub(r"[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]", " ", cleaned)
    return cleaned


def _clean_punctuation_for_retry(text: str) -> str:
    cleaned = re.sub(r"[^\w\s.,!?а-яА-ЯёЁ-]", " ", text)
    cleaned = re.sub(r"\s+", " ", cleaned).strip()
    return cleaned


def _join_sentences(a: str, b: str) -> str:
    if a[-1] in ".!?…,;:":
        return f"{a} {b}"
    return f"{a}. {b}"


def split_segments(raw_text: str, max_chars: int = MAX_SEGMENT_CHARS) -> list[str]:
    """Разбивает текст по строкам и предложениям: первый сегмент короче для быстрого старта."""
    sanitized = _sanitize_text(raw_text)
    lines = [re.sub(r"\s+", " ", line).strip() for line in sanitized.splitlines() if line.strip()]
    if not lines:
        return []

    raw_sentences: list[str] = []
    for line in lines:
        # Временно защищаем точки в сокращениях, чтобы не резать внутри "т.д."
        protected = ABBREV_RE.sub(lambda m: m.group(0).replace(".", "\uE000"), line)
        parts = [p.replace("\uE000", ".").strip() for p in SENTENCE_SPLIT_RE.split(protected) if p.strip()]
        raw_sentences.extend(parts)

    segments: list[str] = []
    current = ""

    def current_limit() -> int:
        return min(FIRST_SEGMENT_MAX_CHARS, max_chars) if not segments else max_chars

    def flush_current():
        nonlocal current
        if current:
            segments.append(current)
            current = ""

    for sentence in raw_sentences:
        limit = current_limit()
        if len(sentence) <= limit:
            if not current:
                current = sentence
            else:
                candidate = _join_sentences(current, sentence)
                if len(candidate) <= limit:
                    current = candidate
                else:
                    flush_current()
                    current = sentence
            continue

        flush_current()
        limit = current_limit()
        words = sentence.split(" ")
        buf = ""
        for word in words:
            if not buf:
                buf = word
            elif len(buf) + 1 + len(word) <= limit:
                buf = f"{buf} {word}"
            else:
                segments.append(buf)
                limit = current_limit()
                buf = word
        if buf:
            segments.append(buf)

    flush_current()
    # Отбрасываем сегменты без букв/цифр (вроде одиночной "."), на которые Microsoft всегда шлёт NoAudioReceived
    return [seg for seg in segments if any(ch.isalnum() for ch in seg)]


async def _synth_segment_bytes(text: str, voice: str, rate: str) -> bytes:
    """Синтезирует один короткий сегмент полностью в память с per-chunk idle timeout."""
    communicate = edge_tts.Communicate(text=text, voice=voice, rate=rate)
    stream = communicate.stream()
    out = bytearray()

    while True:
        try:
            chunk = await asyncio.wait_for(stream.__anext__(), timeout=CHUNK_IDLE_TIMEOUT_SECS)
        except StopAsyncIteration:
            break
        if chunk["type"] == "audio":
            out.extend(chunk["data"])

    if not out:
        raise RuntimeError("NoAudioReceived")
    return bytes(out)


async def stream_segments_to_queue(
    segments: list[str],
    voice: str,
    rate: str,
    q: asyncio.Queue,
    cancel_event: asyncio.Event,
):
    """
    Посегментный синтез:
    - Первый сегмент быстро отдаёт аудио в очередь (низкий TTFB).
    - При сбое сегмента сначала повторяем ТЕМ ЖЕ голосом с очищенной пунктуацией.
    - Переключение на парный голос допустимо ТОЛЬКО до отправки первого байта (idx == 0),
      чтобы никогда не склеивать два разных голоса в одном сообщении.
    """
    active_voice = voice
    any_audio_sent = False

    try:
        for idx, segment in enumerate(segments):
            if cancel_event.is_set():
                return

            try:
                audio = await _synth_segment_bytes(segment, active_voice, rate)
            except Exception as first_err:
                logger.warning(
                    "TTS segment %d/%d failed for voice=%s (len=%d): %s",
                    idx + 1,
                    len(segments),
                    active_voice,
                    len(segment),
                    type(first_err).__name__,
                )
                await asyncio.sleep(0.1)
                cleaned = _clean_punctuation_for_retry(segment) or segment
                try:
                    audio = await _synth_segment_bytes(cleaned, active_voice, rate)
                except Exception as retry_err:
                    alt_voice = FALLBACK_VOICE.get(active_voice)
                    if not any_audio_sent and alt_voice:
                        logger.warning(
                            "TTS retry failed for voice=%s, falling back to %s before stream start: %s",
                            active_voice,
                            alt_voice,
                            type(retry_err).__name__,
                        )
                        active_voice = alt_voice
                        audio = await _synth_segment_bytes(cleaned, active_voice, rate)
                    else:
                        raise retry_err

            if cancel_event.is_set():
                return

            any_audio_sent = True
            await q.put(audio)

        await q.put(None)
    except Exception as err:
        logger.error(
            "TTS stream aborted (voice=%s, sent_any=%s): %s",
            active_voice,
            any_audio_sent,
            type(err).__name__,
        )
        await q.put(err)


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self):
        if self.path == "/health":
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
            payload = json.loads(self.rfile.read(length).decode("utf-8"))
            raw_text = payload.get("text", "").strip()
            voice = payload.get("voice", "ru-RU-DmitryNeural")
            rate = payload.get("rate", "+0%")
            if not raw_text:
                self.send_error(400, "Empty text")
                return

            segments = split_segments(raw_text)
            if not segments:
                self.send_error(400, "Empty text")
                return

            async def _init_queue():
                return asyncio.Queue(), asyncio.Event()

            q, cancel_event = asyncio.run_coroutine_threadsafe(_init_queue(), LOOP).result(timeout=5.0)
            asyncio.run_coroutine_threadsafe(
                stream_segments_to_queue(segments, voice, rate, q, cancel_event),
                LOOP,
            )

            first = asyncio.run_coroutine_threadsafe(q.get(), LOOP).result(timeout=26.0)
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
                    item = asyncio.run_coroutine_threadsafe(q.get(), LOOP).result(timeout=25.0)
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
