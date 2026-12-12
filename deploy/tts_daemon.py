import asyncio
import concurrent.futures
import inspect
import json
import logging
import re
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
SHARED_CONNECTOR = None
SUPPORTS_CONNECTOR = "connector" in inspect.signature(edge_tts.Communicate.__init__).parameters

FALLBACK_VOICE = {
    "ru-RU-DmitryNeural": "ru-RU-SvetlanaNeural",
    "ru-RU-SvetlanaNeural": "ru-RU-DmitryNeural",
    "en-US-ChristopherNeural": "en-US-JennyNeural",
    "en-US-JennyNeural": "en-US-ChristopherNeural",
}

FIRST_SEGMENT_MAX_CHARS = 100
MAX_SEGMENT_CHARS = 180
FIRST_CHUNK_TIMEOUT_SECS = 4.0
CHUNK_IDLE_TIMEOUT_SECS = 8.0
MAX_CONCURRENT_SEGMENTS = 3

# Сокращения, после которых точка не является концом предложения
ABBREV_RE = re.compile(
    r"\b(т\.д|т\.п|т\.е|т\.к|и т\.д|и т\.п|др|пр|г|гг|ул|д|стр|руб|коп)\.",
    re.IGNORECASE,
)
SENTENCE_SPLIT_RE = re.compile(r"(?<=[.!?…])\s+")


def _run_loop():
    global SHARED_CONNECTOR
    asyncio.set_event_loop(LOOP)
    if aiohttp is not None and SUPPORTS_CONNECTOR:
        SHARED_CONNECTOR = aiohttp.TCPConnector(limit=16, ttl_dns_cache=300)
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
        parts = [
            p.replace("\uE000", ".").strip()
            for p in SENTENCE_SPLIT_RE.split(protected)
            if p.strip()
        ]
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
    """Синтезирует один короткий сегмент в память с быстрым таймаутом на первый чанк."""
    kwargs = {"text": text, "voice": voice, "rate": rate}
    if SHARED_CONNECTOR is not None and SUPPORTS_CONNECTOR:
        kwargs["connector"] = SHARED_CONNECTOR

    communicate = edge_tts.Communicate(**kwargs)
    stream = communicate.stream()
    out = bytearray()

    while True:
        timeout = FIRST_CHUNK_TIMEOUT_SECS if not out else CHUNK_IDLE_TIMEOUT_SECS
        try:
            chunk = await asyncio.wait_for(stream.__anext__(), timeout=timeout)
        except StopAsyncIteration:
            break
        if chunk["type"] == "audio":
            out.extend(chunk["data"])

    if not out:
        raise RuntimeError("NoAudioReceived")
    return bytes(out)


def _is_no_audio_error(err: Exception) -> bool:
    return "NoAudioReceived" in type(err).__name__ or "NoAudioReceived" in str(err)


async def _synth_segment_with_retries(
    idx: int,
    total: int,
    segment: str,
    voice: str,
    rate: str,
    sem: asyncio.Semaphore,
    cancel_event: asyncio.Event,
) -> bytes:
    """Повторяет сегмент до 3 раз ТЕМ ЖЕ голосом (быстрый ретрай при зависании WS)."""
    cleaned = _clean_punctuation_for_retry(segment) or segment
    attempts = [segment, segment, cleaned]
    last_err: Exception | None = None

    async with sem:
        for attempt_num, candidate_text in enumerate(attempts, start=1):
            if cancel_event.is_set():
                raise asyncio.CancelledError()
            try:
                return await _synth_segment_bytes(candidate_text, voice, rate)
            except Exception as err:
                last_err = err
                logger.warning(
                    "TTS segment %d/%d attempt %d/3 failed for voice=%s (len=%d): %s",
                    idx + 1,
                    total,
                    attempt_num,
                    voice,
                    len(candidate_text),
                    type(err).__name__,
                )
                if attempt_num < len(attempts):
                    await asyncio.sleep(0.1 * attempt_num)

    assert last_err is not None
    raise last_err


async def stream_segments_to_queue(
    segments: list[str],
    voice: str,
    rate: str,
    q: asyncio.Queue,
    cancel_event: asyncio.Event,
):
    """
    Параллельный prefetch сегментов с отдачей строго по порядку:
    - Все сегменты стартуют сразу (до MAX_CONCURRENT_SEGMENTS одновременно), поэтому пока играет
      1-й сегмент, остальные уже синтезированы в памяти и пауз между строками нет.
    - Никогда не переключает голос посреди сообщения; парный голос используется только если
      1-й сегмент 3 раза подряд получил NoAudioReceived до начала отправки байтов.
    """
    sem = asyncio.Semaphore(MAX_CONCURRENT_SEGMENTS)
    tasks = [
        asyncio.create_task(
            _synth_segment_with_retries(idx, len(segments), seg, voice, rate, sem, cancel_event)
        )
        for idx, seg in enumerate(segments)
    ]
    any_audio_sent = False

    try:
        for idx, task in enumerate(tasks):
            if cancel_event.is_set():
                break

            try:
                audio = await task
            except Exception as err:
                alt_voice = FALLBACK_VOICE.get(voice)
                # Парный голос допускается только до начала воспроизведения и только при NoAudioReceived
                if idx == 0 and not any_audio_sent and alt_voice and _is_no_audio_error(err):
                    logger.warning(
                        "TTS voice=%s rejected text with NoAudioReceived, falling back to %s before stream start",
                        voice,
                        alt_voice,
                    )
                    for pending in tasks[1:]:
                        pending.cancel()
                    # Перезапускаем все сегменты парным голосом параллельно, чтобы голос был единым
                    fallback_tasks = [
                        asyncio.create_task(
                            _synth_segment_with_retries(
                                j, len(segments), seg, alt_voice, rate, sem, cancel_event
                            )
                        )
                        for j, seg in enumerate(segments)
                    ]
                    for ftask in fallback_tasks:
                        if cancel_event.is_set():
                            break
                        faudio = await ftask
                        any_audio_sent = True
                        await q.put(faudio)
                    await q.put(None)
                    return
                raise err

            any_audio_sent = True
            await q.put(audio)

        await q.put(None)
    except Exception as err:
        for pending in tasks:
            if not pending.done():
                pending.cancel()
        logger.error(
            "TTS stream aborted (voice=%s, sent_any=%s): %s",
            voice,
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

            q, cancel_event = asyncio.run_coroutine_threadsafe(_init_queue(), LOOP).result(
                timeout=5.0
            )
            asyncio.run_coroutine_threadsafe(
                stream_segments_to_queue(segments, voice, rate, q, cancel_event),
                LOOP,
            )

            first = asyncio.run_coroutine_threadsafe(q.get(), LOOP).result(timeout=20.0)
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
