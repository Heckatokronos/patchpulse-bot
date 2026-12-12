use crate::config::Config;
use crate::error::{BotError, Result};
use crate::storage::StateStore;
use bytes::{Bytes, BytesMut};
use reqwest::Client;
use serde::Serialize;
use serenity::all::{ChannelId, Context, GuildId, UserId};
use songbird::input::{AsyncAdapterStream, AsyncReadOnlySource, AudioStream, Input, LiveInput};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::fs;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::sync::{watch, Mutex, RwLock};
use tokio::time::interval;
use tracing::{info, warn};

const TTS_RETRY_DELAY_MS: u64 = 150;
const IDLE_CHECK_INTERVAL_SECS: u64 = 30;
const WARMUP_INTERVAL_SECS: u64 = 45;
const STREAM_BUFFER_BYTES: usize = 32 * 1024;
const MAX_RAM_CACHE_ITEMS: usize = 150;
const SAME_SPEAKER_COOLDOWN_SECS: u64 = 20;

static FALLBACK_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[derive(Default)]
struct AudioRamCache {
    order: VecDeque<u64>,
    entries: HashMap<u64, Bytes>,
}

impl AudioRamCache {
    fn get(&self, key: u64) -> Option<Bytes> {
        self.entries.get(&key).cloned()
    }

    fn insert(&mut self, key: u64, data: Bytes) {
        if self.entries.contains_key(&key) {
            return;
        }
        if self.order.len() >= MAX_RAM_CACHE_ITEMS {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            }
        }
        self.order.push_back(key);
        self.entries.insert(key, data);
    }
}

pub struct VoiceTracker {
    last_activity: Mutex<HashMap<GuildId, Instant>>,
    last_speaker: Mutex<HashMap<GuildId, (UserId, Instant)>>,
    audio_cache: RwLock<AudioRamCache>,
    http: Client,
}

impl Default for VoiceTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl VoiceTracker {
    pub fn new() -> Self {
        let http = Client::builder()
            .pool_max_idle_per_host(8)
            .tcp_nodelay(true)
            .build()
            .expect("Не удалось создать HTTP клиент для TTS");

        Self {
            last_activity: Mutex::new(HashMap::new()),
            last_speaker: Mutex::new(HashMap::new()),
            audio_cache: RwLock::new(AudioRamCache::default()),
            http,
        }
    }

    pub async fn touch(&self, guild_id: GuildId) {
        self.last_activity
            .lock()
            .await
            .insert(guild_id, Instant::now());
    }

    pub async fn has_active_voices(&self) -> bool {
        !self.last_activity.lock().await.is_empty()
    }

    pub async fn should_announce_speaker(&self, guild_id: GuildId, user_id: UserId) -> bool {
        let now = Instant::now();
        let mut guard = self.last_speaker.lock().await;
        let should = match guard.get(&guild_id) {
            Some(&(prev_user, prev_at))
                if prev_user == user_id
                    && now.duration_since(prev_at)
                        < Duration::from_secs(SAME_SPEAKER_COOLDOWN_SECS) =>
            {
                false
            }
            _ => true,
        };
        guard.insert(guild_id, (user_id, now));
        should
    }

    pub async fn remove(&self, guild_id: GuildId) {
        self.last_activity.lock().await.remove(&guild_id);
        self.last_speaker.lock().await.remove(&guild_id);
    }

    pub async fn expired_guilds(&self, timeout: Duration) -> Vec<GuildId> {
        let now = Instant::now();
        let guard = self.last_activity.lock().await;
        guard
            .iter()
            .filter_map(|(&guild_id, &last)| {
                if now.duration_since(last) >= timeout {
                    Some(guild_id)
                } else {
                    None
                }
            })
            .collect()
    }
}

pub async fn run_tts_warmup(
    cfg: Arc<Config>,
    tracker: Arc<VoiceTracker>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let mut ticker = interval(Duration::from_secs(WARMUP_INTERVAL_SECS));

    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
            _ = ticker.tick() => {
                // Греем маршрут до Microsoft только пока бот реально находится в войс-канале
                if !tracker.has_active_voices().await {
                    continue;
                }
                if let Ok(resp) = tracker
                    .http
                    .post(&cfg.tts_daemon_url)
                    .timeout(Duration::from_secs(6))
                    .json(&TtsRequest {
                        text: ".",
                        voice: TtsVoice::DmitryRu.edge_id(),
                        rate: &cfg.tts_rate,
                    })
                    .send()
                    .await
                {
                    let _ = resp.bytes().await;
                }
            }
        }
    }
}

pub async fn run_idle_watcher(
    ctx: Context,
    tracker: Arc<VoiceTracker>,
    idle_timeout_secs: u64,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    if idle_timeout_secs == 0 {
        return;
    }

    let timeout = Duration::from_secs(idle_timeout_secs);
    let mut ticker = interval(Duration::from_secs(IDLE_CHECK_INTERVAL_SECS));

    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
            _ = ticker.tick() => {
                let expired = tracker.expired_guilds(timeout).await;
                if expired.is_empty() {
                    continue;
                }

                let Some(manager) = songbird::get(&ctx).await else {
                    continue;
                };

                for guild_id in expired {
                    if manager.get(guild_id).is_some() {
                        let _ = manager.remove(guild_id).await;
                        info!("Автовыход из голосового канала на сервере {guild_id}: нет команд более {} сек.", idle_timeout_secs);
                    }
                    tracker.remove(guild_id).await;
                }
            }
        }
    }
}

pub async fn leave_if_channel_empty(ctx: &Context, tracker: &VoiceTracker, guild_id: GuildId) {
    let bot_id = ctx.cache.current_user().id;

    let status = ctx.cache.guild(guild_id).map(|guild| {
        let Some(bot_ch) = guild.voice_states.get(&bot_id).and_then(|vs| vs.channel_id) else {
            return (false, false);
        };

        let humans_present = guild.voice_states.iter().any(|(uid, vs)| {
            *uid != bot_id
                && vs.channel_id == Some(bot_ch)
                && !guild.members.get(uid).map(|m| m.user.bot).unwrap_or(false)
        });

        (true, humans_present)
    });

    match status {
        Some((false, _)) => {
            tracker.remove(guild_id).await;
        }
        Some((true, false)) => {
            if let Some(manager) = songbird::get(ctx).await {
                if manager.get(guild_id).is_some() {
                    let _ = manager.remove(guild_id).await;
                    info!("Автовыход из голосового канала на сервере {guild_id}: все участники вышли.");
                }
            }
            tracker.remove(guild_id).await;
        }
        _ => {}
    }
}

#[derive(Debug, Clone, Copy, poise::ChoiceParameter)]
pub enum TtsVoice {
    #[name = "Дмитрий (Мужской, RU)"]
    DmitryRu,
    #[name = "Светлана (Женский, RU)"]
    SvetlanaRu,
    #[name = "Christopher (Мужской, EN)"]
    ChristopherEn,
    #[name = "Jenny (Женский, EN)"]
    JennyEn,
}

impl TtsVoice {
    pub const fn edge_id(self) -> &'static str {
        match self {
            Self::DmitryRu => "ru-RU-DmitryNeural",
            Self::SvetlanaRu => "ru-RU-SvetlanaNeural",
            Self::ChristopherEn => "en-US-ChristopherNeural",
            Self::JennyEn => "en-US-JennyNeural",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::DmitryRu => "Дмитрий (RU)",
            Self::SvetlanaRu => "Светлана (RU)",
            Self::ChristopherEn => "Christopher (EN)",
            Self::JennyEn => "Jenny (EN)",
        }
    }
}

pub fn find_user_voice_channel(ctx: &Context, user_id: UserId) -> Option<(GuildId, ChannelId)> {
    for guild_id in ctx.cache.guilds() {
        if let Some(guild) = ctx.cache.guild(guild_id) {
            if let Some(vs) = guild.voice_states.get(&user_id) {
                if let Some(channel_id) = vs.channel_id {
                    return Some((guild_id, channel_id));
                }
            }
        }
    }
    None
}

async fn check_user_tts_permission(
    ctx: &Context,
    store: &StateStore,
    guild_id: GuildId,
    user_id: UserId,
) -> Result<()> {
    let Some(settings) = store.guild_settings(guild_id).await else {
        return Ok(());
    };

    let Some(required_role) = settings.tts_role else {
        return Ok(());
    };

    let has_role_in_cache = ctx
        .cache
        .guild(guild_id)
        .and_then(|g| g.members.get(&user_id).map(|m| m.roles.contains(&required_role)));

    let allowed = match has_role_in_cache {
        Some(val) => val,
        None => match guild_id.member(&ctx.http, user_id).await {
            Ok(member) => member.roles.contains(&required_role),
            Err(_) => false,
        },
    };

    if !allowed {
        return Err(BotError::Voice(
            "У тебя нет роли, разрешающей озвучку TTS на этом сервере.".into(),
        ));
    }

    Ok(())
}

fn sanitize_speaker_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '_' || *c == '-')
        .collect();
    let collapsed = cleaned
        .replace(['_', '-'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    collapsed.chars().take(24).collect()
}

/// Заменяет URL на "ссылка", кастомные эмодзи <:name:id> на имя, а теги <@id> убирает
fn normalize_tts_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        if chars[i] == '<' {
            if let Some(end_offset) = chars[i..].iter().position(|&c| c == '>') {
                let tag: String = chars[i + 1..i + end_offset].iter().collect();
                if let Some(rest) = tag.strip_prefix(':').or_else(|| tag.strip_prefix("a:")) {
                    if let Some((name, _id)) = rest.split_once(':') {
                        out.push_str(&name.replace('_', " "));
                    }
                    i += end_offset + 1;
                    continue;
                }
                if tag.starts_with('@') || tag.starts_with('#') {
                    i += end_offset + 1;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }

    let words: Vec<String> = out
        .split_whitespace()
        .map(|w| {
            let clean_w = w.replace(['"', '«', '»'], ""); let trimmed = clean_w.trim_start_matches(['(', '[', '\'']);
            if trimmed.starts_with("http://")
                || trimmed.starts_with("https://")
                || trimmed.starts_with("www.")
            {
                "ссылка".to_string()
            } else {
                clean_w
            }
        })
        .collect();

    words.join(" ")
}

async fn resolve_speaker_name(ctx: &Context, guild_id: GuildId, user_id: UserId) -> String {
    if let Some(guild) = ctx.cache.guild(guild_id) {
        if let Some(member) = guild.members.get(&user_id) {
            let candidate = member
                .nick
                .as_deref()
                .or(member.user.global_name.as_deref())
                .unwrap_or(&member.user.name);
            let clean = sanitize_speaker_name(candidate);
            if !clean.is_empty() {
                return clean;
            }
        }
    }

    if let Ok(member) = guild_id.member(&ctx.http, user_id).await {
        let candidate = member
            .nick
            .as_deref()
            .or(member.user.global_name.as_deref())
            .unwrap_or(&member.user.name);
        let clean = sanitize_speaker_name(candidate);
        if !clean.is_empty() {
            return clean;
        }
    }

    "Участник".to_string()
}

fn resolve_effective_voice(configured_voice: &str, text: &str) -> String {
    let has_cyrillic = text.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c));
    let has_latin = text.chars().any(|c| c.is_ascii_alphabetic());

    if !has_cyrillic && has_latin {
        return match configured_voice {
            "ru-RU-SvetlanaNeural" => TtsVoice::JennyEn.edge_id().to_string(),
            "ru-RU-DmitryNeural" => TtsVoice::ChristopherEn.edge_id().to_string(),
            other => other.to_string(),
        };
    }
    if has_cyrillic {
        return match configured_voice {
            "en-US-JennyNeural" => TtsVoice::SvetlanaRu.edge_id().to_string(),
            "en-US-ChristopherNeural" => TtsVoice::DmitryRu.edge_id().to_string(),
            other => other.to_string(),
        };
    }
    configured_voice.to_string()
}

fn cache_key(voice: &str, rate: &str, text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    voice.hash(&mut hasher);
    rate.hash(&mut hasher);
    text.to_lowercase().hash(&mut hasher);
    hasher.finish()
}

#[derive(Serialize)]
struct TtsRequest<'a> {
    text: &'a str,
    voice: &'a str,
    rate: &'a str,
}

async fn synth_via_cli(
    bin: &str,
    timeout_secs: u64,
    voice: &str,
    rate: &str,
    text: &str,
) -> std::result::Result<Bytes, String> {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seq = FALLBACK_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let out_path = std::env::temp_dir().join(format!("patchpulse_tts_fallback_{ts}_{seq}.mp3"));
    let _cleanup_guard = TempFileGuard(out_path.clone());

    let mut cmd = Command::new(bin);
    cmd.arg(format!("--voice={voice}"))
        .arg(format!("--rate={rate}"))
        .arg(format!("--text={text}"))
        .arg("--write-media")
        .arg(&out_path)
        .kill_on_drop(true);

    let output = tokio::time::timeout(Duration::from_secs(timeout_secs), cmd.output())
        .await
        .map_err(|_| format!("Таймаут ожидания ответа от {bin} ({timeout_secs} сек)"))?
        .map_err(|e| format!("Не удалось запустить {bin}: {e}"))?;

    if !output.status.success() {
        let _ = fs::remove_file(&out_path).await;
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }

    let data = fs::read(&out_path)
        .await
        .map_err(|e| format!("Ошибка чтения аудио: {e}"))?;
    let _ = fs::remove_file(&out_path).await;
    Ok(Bytes::from(data))
}

async fn build_audio_input(
    cfg: &Config,
    tracker: Arc<VoiceTracker>,
    voice_id: &str,
    text: &str,
) -> Result<Input> {
    let key = cache_key(voice_id, &cfg.tts_rate, text);
    if let Some(cached) = tracker.audio_cache.read().await.get(key) {
        return Ok(cached.into());
    }

    let fallback_voice = match voice_id {
        "ru-RU-DmitryNeural" => "ru-RU-SvetlanaNeural",
        "ru-RU-SvetlanaNeural" => "ru-RU-DmitryNeural",
        "en-US-ChristopherNeural" => "en-US-JennyNeural",
        "en-US-JennyNeural" => "en-US-ChristopherNeural",
        other => other,
    };

    let mut attempt_voice = voice_id;
    let mut attempt_text = text.to_string();

    let dynamic_ms = (5000 + (text.chars().count() as u64) * 15).max(cfg.tts_timeout_secs * 1000);

    for attempt in 0..2 {
        let attempt_key = cache_key(attempt_voice, &cfg.tts_rate, &attempt_text);
        if attempt > 0 {
            if let Some(cached) = tracker.audio_cache.read().await.get(attempt_key) {
                return Ok(cached.into());
            }
        }

        let req_timeout = if attempt == 0 {
            Duration::from_millis(dynamic_ms)
        } else {
            Duration::from_secs(cfg.tts_timeout_secs.max(15))
        };

        let send_res = tracker
            .http
            .post(&cfg.tts_daemon_url)
            .timeout(req_timeout)
            .json(&TtsRequest {
                text: &attempt_text,
                voice: attempt_voice,
                rate: &cfg.tts_rate,
            })
            .send()
            .await;

        match send_res {
            Ok(mut resp) if resp.status().is_success() => {
                let first_chunk = match resp.chunk().await {
                    Ok(Some(c)) if !c.is_empty() => c,
                    Ok(_) => {
                        if attempt == 0 {
                            tokio::time::sleep(Duration::from_millis(TTS_RETRY_DELAY_MS)).await;
                            attempt_voice = fallback_voice;
                            continue;
                        }
                        return Err(BotError::Voice("Пустой аудиопоток от edge-tts.".into()));
                    }
                    Err(e) => {
                        if attempt == 0 {
                            tokio::time::sleep(Duration::from_millis(TTS_RETRY_DELAY_MS)).await;
                            attempt_voice = fallback_voice;
                            continue;
                        }
                        return Err(BotError::Voice(format!("Ошибка чтения потока TTS: {e}")));
                    }
                };

                let (mut writer, reader) = tokio::io::duplex(STREAM_BUFFER_BYTES);
                let tracker_clone = Arc::clone(&tracker);

                tokio::spawn(async move {
                    let mut full_buf = BytesMut::with_capacity(32 * 1024);
                    full_buf.extend_from_slice(&first_chunk);
                    if writer.write_all(&first_chunk).await.is_err() {
                        return;
                    }

                    loop {
                        match resp.chunk().await {
                            Ok(Some(chunk)) => {
                                full_buf.extend_from_slice(&chunk);
                                if writer.write_all(&chunk).await.is_err() {
                                    return;
                                }
                            }
                            Ok(None) => {
                                let _ = writer.flush().await;
                                let _ = writer.shutdown().await;
                                if !full_buf.is_empty() {
                                    tracker_clone
                                        .audio_cache
                                        .write()
                                        .await
                                        .insert(attempt_key, full_buf.freeze());
                                }
                                break;
                            }
                            Err(e) => {
                                warn!("Поток TTS прервался во время передачи: {e}");
                                let _ = writer.shutdown().await;
                                break;
                            }
                        }
                    }
                });

                let source = AsyncReadOnlySource::new(reader);
                let adapter = AsyncAdapterStream::new(Box::new(source), STREAM_BUFFER_BYTES);
                let audio_stream: AudioStream<Box<dyn symphonia::core::io::MediaSource>> =
                    AudioStream {
                        input: Box::new(adapter),
                    };
                return Ok(Input::Live(LiveInput::Raw(audio_stream), None));
            }
            Ok(resp) => {
                let err = resp.text().await.unwrap_or_default();
                if attempt == 0
                    && (err.trim().is_empty() || err.contains("NoAudioReceived")
                        || err.contains("close code 1006")
                        || err.contains("closed the connection")
                        || err.to_lowercase().contains("timed out"))
                {
                    tokio::time::sleep(Duration::from_millis(TTS_RETRY_DELAY_MS)).await;
                    attempt_voice = fallback_voice;
                    if !attempt_text.ends_with(['.', '!', '?']) {
                        attempt_text.push('.');
                    }
                    continue;
                }
                return Err(BotError::Voice(format!("Ошибка edge-tts: {}", err.trim())));
            }
            Err(err) if err.is_timeout() && attempt == 0 => {
                tokio::time::sleep(Duration::from_millis(TTS_RETRY_DELAY_MS)).await;
                attempt_voice = fallback_voice;
                if !attempt_text.ends_with(['.', '!', '?']) {
                    attempt_text.push('.');
                }
                continue;
            }
            Err(err) => {
                warn!("Локальный edge-tts-daemon недоступен ({err}), используем CLI фолбэк");
                let audio = synth_via_cli(
                    &cfg.edge_tts_bin,
                    cfg.tts_timeout_secs.max(15),
                    attempt_voice,
                    &cfg.tts_rate,
                    &attempt_text,
                )
                .await
                .map_err(|e| BotError::Voice(format!("Ошибка edge-tts: {e}")))?;

                tracker
                    .audio_cache
                    .write()
                    .await
                    .insert(attempt_key, audio.clone());
                return Ok(audio.into());
            }
        }
    }

    Err(BotError::Voice(
        "Не удалось синтезировать аудио после повторной попытки.".into(),
    ))
}

pub async fn speak_text_for_user(
    ctx: &Context,
    cfg: &Config,
    store: &StateStore,
    tracker: &Arc<VoiceTracker>,
    user_id: UserId,
    raw_text: &str,
    announce_author: bool,
) -> Result<(GuildId, ChannelId)> {
    let normalized = normalize_tts_text(raw_text);
    let text = normalized.trim();
    if text.is_empty() {
        return Err(BotError::Voice("Текст для озвучки пуст.".into()));
    }
    if text.chars().count() > cfg.tts_max_chars {
        return Err(BotError::Voice(format!(
            "Сообщение слишком длинное (максимум {} символов за раз).",
            cfg.tts_max_chars
        )));
    }

    let (guild_id, channel_id) = find_user_voice_channel(ctx, user_id).ok_or_else(|| {
        BotError::Voice("Ты сейчас не находишься ни в одном голосовом канале на сервере.".into())
    })?;

    check_user_tts_permission(ctx, store, guild_id, user_id).await?;

    let configured_voice = store.get_user_voice(user_id).await;
    let voice_id = resolve_effective_voice(&configured_voice, text);

    let spoken_text =
        if announce_author && tracker.should_announce_speaker(guild_id, user_id).await {
            let speaker = resolve_speaker_name(ctx, guild_id, user_id).await;
            format!("{speaker}: {text}")
        } else {
            text.to_string()
        };

    let manager = songbird::get(ctx)
        .await
        .ok_or_else(|| BotError::Voice("Голосовой менеджер Songbird не инициализирован.".into()))?;

    let (join_res, audio_res) = tokio::join!(
        manager.join(guild_id, channel_id),
        build_audio_input(cfg, Arc::clone(tracker), &voice_id, &spoken_text),
    );

    let call_lock = join_res
        .map_err(|e| BotError::Voice(format!("Не удалось зайти в голосовой канал: {e}")))?;
    // Фиксируем активность сразу после входа, чтобы idle_watcher вывел бота даже при ошибке синтеза
    tracker.touch(guild_id).await;
    let audio_input = audio_res?;

    {
        let mut call = call_lock.lock().await;
        call.enqueue_input(audio_input).await;
    }

    tracker.touch(guild_id).await;

    Ok((guild_id, channel_id))
}

pub async fn stop_playback_for_user(
    ctx: &Context,
    store: &StateStore,
    tracker: &VoiceTracker,
    user_id: UserId,
) -> Result<()> {
    let (guild_id, user_channel_id) = find_user_voice_channel(ctx, user_id).ok_or_else(|| {
        BotError::Voice("Ты сейчас не находишься ни в одном голосовом канале на сервере.".into())
    })?;

    check_user_tts_permission(ctx, store, guild_id, user_id).await?;

    let bot_id = ctx.cache.current_user().id;
    let bot_channel = ctx
        .cache
        .guild(guild_id)
        .and_then(|g| g.voice_states.get(&bot_id).and_then(|vs| vs.channel_id));
    if let Some(bot_ch) = bot_channel {
        if bot_ch != user_channel_id {
            return Err(BotError::Voice(
                "Нужно находиться в одном голосовом канале с ботом, чтобы остановить озвучку."
                    .into(),
            ));
        }
    }

    let manager = songbird::get(ctx)
        .await
        .ok_or_else(|| BotError::Voice("Голосовой менеджер Songbird не инициализирован.".into()))?;

    let Some(call_lock) = manager.get(guild_id) else {
        return Err(BotError::Voice("Бот сейчас не подключён к голосовому каналу.".into()));
    };

    {
        let mut call = call_lock.lock().await;
        call.stop();
    }

    tracker.touch(guild_id).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_tts_text_replaces_links_emoji_mentions_and_quotes() {
        let raw = "Привет <@123456> <:pepe_happy:999> «смотри» https://example.com/patch";
        let normalized = normalize_tts_text(raw);
        assert_eq!(normalized, "Привет pepe happy смотри ссылка");
    }

    #[test]
    fn resolve_effective_voice_switches_language_preserving_gender() {
        assert_eq!(
            resolve_effective_voice("ru-RU-DmitryNeural", "hello world"),
            "en-US-ChristopherNeural"
        );
        assert_eq!(
            resolve_effective_voice("ru-RU-SvetlanaNeural", "good game"),
            "en-US-JennyNeural"
        );
        assert_eq!(
            resolve_effective_voice("en-US-JennyNeural", "привет"),
            "ru-RU-SvetlanaNeural"
        );
    }

    #[test]
    fn cache_key_differs_between_primary_and_fallback_voice() {
        let primary = cache_key("ru-RU-DmitryNeural", "+0%", "тест");
        let fallback = cache_key("ru-RU-SvetlanaNeural", "+0%", "тест");
        assert_ne!(primary, fallback);
    }

    #[test]
    fn temp_file_guard_removes_file_on_drop() {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("patchpulse_guard_test_{ts}.mp3"));
        std::fs::write(&path, b"tmp").unwrap();
        assert!(path.exists());
        {
            let _guard = TempFileGuard(path.clone());
        }
        assert!(!path.exists());
    }
}


