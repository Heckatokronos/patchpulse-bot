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
use tokio::sync::{mpsc, watch, Mutex, RwLock};
use tokio::time::interval;
use tracing::{info, warn};

const TTS_RETRY_DELAY_MS: u64 = 150;
const IDLE_CHECK_INTERVAL_SECS: u64 = 30;
const WARMUP_INTERVAL_SECS: u64 = 45;
const STREAM_BUFFER_BYTES: usize = 64 * 1024;
const MAX_STREAM_AUDIO_BYTES: usize = 4 * 1024 * 1024;
const MAX_RAM_CACHE_ITEMS: usize = 150;
const MAX_TTS_QUEUE_LEN: usize = 10;
const SAME_SPEAKER_COOLDOWN_SECS: u64 = 20;

static FALLBACK_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Очищает встроенную очередь Songbird и останавливает текущее воспроизведение.
pub fn clear_call_queue(call: &mut songbird::Call) {
    call.queue().stop();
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
    guild_locks: RwLock<HashMap<GuildId, Arc<Mutex<()>>>>,
    generations: RwLock<HashMap<GuildId, watch::Sender<u64>>>,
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
            guild_locks: RwLock::new(HashMap::new()),
            generations: RwLock::new(HashMap::new()),
            audio_cache: RwLock::new(AudioRamCache::default()),
            http,
        }
    }

    pub async fn guild_lock(&self, guild_id: GuildId) -> Arc<Mutex<()>> {
        if let Some(lock) = self.guild_locks.read().await.get(&guild_id).cloned() {
            return lock;
        }
        let mut guard = self.guild_locks.write().await;
        guard
            .entry(guild_id)
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    async fn generation_channel(&self, guild_id: GuildId) -> (u64, watch::Receiver<u64>) {
        if let Some(tx) = self.generations.read().await.get(&guild_id) {
            let rx = tx.subscribe();
            let current = *rx.borrow();
            return (current, rx);
        }
        let mut guard = self.generations.write().await;
        let tx = guard
            .entry(guild_id)
            .or_insert_with(|| watch::channel(0u64).0);
        let rx = tx.subscribe();
        let current = *rx.borrow();
        (current, rx)
    }

    /// Инкрементирует поколение голосовых задач сервера, отменяя незавершённые синтезы.
    pub async fn bump_generation(&self, guild_id: GuildId) -> u64 {
        if let Some(tx) = self.generations.read().await.get(&guild_id) {
            let mut next = 0;
            tx.send_modify(|g| {
                *g = g.wrapping_add(1);
                next = *g;
            });
            return next;
        }
        let mut guard = self.generations.write().await;
        let tx = guard
            .entry(guild_id)
            .or_insert_with(|| watch::channel(0u64).0);
        let mut next = 0;
        tx.send_modify(|g| {
            *g = g.wrapping_add(1);
            next = *g;
        });
        next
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

    pub async fn is_guild_expired(&self, guild_id: GuildId, timeout: Duration) -> bool {
        let now = Instant::now();
        self.last_activity
            .lock()
            .await
            .get(&guild_id)
            .is_some_and(|&last| now.duration_since(last) >= timeout)
    }

    pub async fn should_announce_speaker(&self, guild_id: GuildId, user_id: UserId) -> bool {
        let now = Instant::now();
        let mut guard = self.last_speaker.lock().await;
        let should = !matches!(
            guard.get(&guild_id),
            Some(&(prev_user, prev_at))
                if prev_user == user_id
                    && now.duration_since(prev_at)
                        < Duration::from_secs(SAME_SPEAKER_COOLDOWN_SECS)
        );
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
                        text: "а",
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
                    let guild_lock = tracker.guild_lock(guild_id).await;
                    let _guard = guild_lock.lock().await;

                    // Перепроверяем таймаут уже под блокировкой - за время ожидания могла прийти фраза
                    if !tracker.is_guild_expired(guild_id, timeout).await {
                        continue;
                    }

                    if let Some(call_lock) = manager.get(guild_id) {
                        let is_playing = {
                            let call = call_lock.lock().await;
                            !call.queue().is_empty()
                        };
                        if is_playing {
                            // Не прерываем активное воспроизведение очереди
                            tracker.touch(guild_id).await;
                            continue;
                        }

                        tracker.bump_generation(guild_id).await;
                        match manager.remove(guild_id).await {
                            Ok(()) => {
                                tracker.remove(guild_id).await;
                                info!(
                                    "Автовыход из голосового канала на сервере {guild_id}: нет команд более {} сек.",
                                    idle_timeout_secs
                                );
                            }
                            Err(e) => {
                                warn!("Не удалось выполнить автовыход из войса на сервере {guild_id}: {e}");
                            }
                        }
                    } else {
                        tracker.remove(guild_id).await;
                    }
                }
            }
        }
    }
}

fn bot_channel_and_humans_present(ctx: &Context, guild_id: GuildId) -> Option<(bool, bool)> {
    let bot_id = ctx.cache.current_user().id;
    ctx.cache.guild(guild_id).map(|guild| {
        let Some(bot_ch) = guild.voice_states.get(&bot_id).and_then(|vs| vs.channel_id) else {
            return (false, false);
        };

        let humans_present = guild.voice_states.iter().any(|(uid, vs)| {
            *uid != bot_id
                && vs.channel_id == Some(bot_ch)
                && !guild.members.get(uid).map(|m| m.user.bot).unwrap_or(false)
        });

        (true, humans_present)
    })
}

pub async fn leave_if_channel_empty(ctx: &Context, tracker: &VoiceTracker, guild_id: GuildId) {
    match bot_channel_and_humans_present(ctx, guild_id) {
        Some((false, _)) => {
            tracker.remove(guild_id).await;
        }
        Some((true, false)) => {
            let guild_lock = tracker.guild_lock(guild_id).await;
            let _guard = guild_lock.lock().await;

            // Перепроверяем состав канала уже под блокировкой - за время ожидания мог зайти участник
            if !matches!(
                bot_channel_and_humans_present(ctx, guild_id),
                Some((true, false))
            ) {
                return;
            }

            if let Some(manager) = songbird::get(ctx).await {
                if manager.get(guild_id).is_some() {
                    tracker.bump_generation(guild_id).await;
                    match manager.remove(guild_id).await {
                        Ok(()) => {
                            tracker.remove(guild_id).await;
                            info!("Автовыход из голосового канала на сервере {guild_id}: все участники вышли.");
                        }
                        Err(e) => {
                            warn!("Не удалось выйти из пустого войса на сервере {guild_id}: {e}");
                        }
                    }
                } else {
                    tracker.remove(guild_id).await;
                }
            }
        }
        _ => {}
    }
}

pub async fn leave_voice_channel(
    ctx: &Context,
    tracker: &VoiceTracker,
    guild_id: GuildId,
) -> Result<bool> {
    tracker.bump_generation(guild_id).await;
    let guild_lock = tracker.guild_lock(guild_id).await;
    let _guard = guild_lock.lock().await;

    let Some(manager) = songbird::get(ctx).await else {
        return Err(BotError::Voice(
            "Голосовой менеджер Songbird не инициализирован.".into(),
        ));
    };

    if let Some(call_lock) = manager.get(guild_id) {
        {
            let mut call = call_lock.lock().await;
            clear_call_queue(&mut call);
        }
        manager
            .remove(guild_id)
            .await
            .map_err(|e| BotError::Voice(format!("Не удалось выйти из голосового канала: {e}")))?;
        tracker.remove(guild_id).await;
        return Ok(true);
    }

    tracker.remove(guild_id).await;
    Ok(false)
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

pub fn find_user_voice_channel_in_guild(
    ctx: &Context,
    guild_id: GuildId,
    user_id: UserId,
) -> Option<ChannelId> {
    ctx.cache.guild(guild_id).and_then(|guild| {
        guild
            .voice_states
            .get(&user_id)
            .and_then(|vs| vs.channel_id)
    })
}

pub fn find_user_voice_channels(ctx: &Context, user_id: UserId) -> Vec<(GuildId, ChannelId)> {
    let mut matches = Vec::new();
    for guild_id in ctx.cache.guilds() {
        if let Some(channel_id) = find_user_voice_channel_in_guild(ctx, guild_id, user_id) {
            matches.push((guild_id, channel_id));
        }
    }
    matches
}

pub fn resolve_target_voice_channel(
    ctx: &Context,
    target_guild: Option<GuildId>,
    user_id: UserId,
) -> Result<(GuildId, ChannelId)> {
    if let Some(guild_id) = target_guild {
        let channel_id =
            find_user_voice_channel_in_guild(ctx, guild_id, user_id).ok_or_else(|| {
                BotError::Voice(
                    "Ты сейчас не находишься ни в одном голосовом канале на этом сервере.".into(),
                )
            })?;
        return Ok((guild_id, channel_id));
    }

    let matches = find_user_voice_channels(ctx, user_id);
    match matches.as_slice() {
        [] => Err(BotError::Voice(
            "Ты сейчас не находишься ни в одном голосовом канале на сервере.".into(),
        )),
        [single] => Ok(*single),
        _ => Err(BotError::Voice(
            "Ты подключён к голосовым каналам сразу на нескольких серверах - используй команду `/say` на нужном сервере."
                .into(),
        )),
    }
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

    let has_role_in_cache = ctx.cache.guild(guild_id).and_then(|g| {
        g.members
            .get(&user_id)
            .map(|m| m.roles.contains(&required_role))
    });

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

/// Заменяет URL на "ссылка", кастомные эмодзи <:name:id> на имя, теги <@id> убирает,
/// при этом сохраняет переносы строк для естественных пауз и нарезки предложений в TTS.
fn normalize_tts_text(raw: &str) -> String {
    let mut lines_out = Vec::new();

    for line in raw.lines() {
        let mut out = String::with_capacity(line.len());
        let chars: Vec<char> = line.chars().collect();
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
                let clean_w = w.replace(['"', '«', '»'], "");
                let trimmed = clean_w.trim_start_matches(['(', '[', '\'']);
                if trimmed.starts_with("http://")
                    || trimmed.starts_with("https://")
                    || trimmed.starts_with("www.")
                {
                    "ссылка".to_string()
                } else {
                    clean_w
                }
            })
            .filter(|w| !w.is_empty())
            .collect();

        if !words.is_empty() {
            lines_out.push(words.join(" "));
        }
    }

    lines_out.join("\n")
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

        // Отделяем сетевой таймаут заголовков/чанка от времени ожидания трека в очереди Songbird
        let chunk_idle_timeout = if attempt == 0 {
            Duration::from_millis(dynamic_ms)
        } else {
            Duration::from_secs(cfg.tts_timeout_secs.max(15))
        };

        let send_fut = tracker
            .http
            .post(&cfg.tts_daemon_url)
            .json(&TtsRequest {
                text: &attempt_text,
                voice: attempt_voice,
                rate: &cfg.tts_rate,
            })
            .send();

        let send_res = match tokio::time::timeout(chunk_idle_timeout, send_fut).await {
            Ok(res) => res,
            Err(_) => {
                if attempt == 0 {
                    tokio::time::sleep(Duration::from_millis(TTS_RETRY_DELAY_MS)).await;
                    // При сетевом таймауте повторяем тем же голосом, не меняя пол/голос пользователя
                    if !attempt_text.ends_with(['.', '!', '?']) {
                        attempt_text.push('.');
                    }
                    continue;
                }
                return Err(BotError::Voice(
                    "Таймаут ожидания ответа от edge-tts-daemon.".into(),
                ));
            }
        };

        match send_res {
            Ok(mut resp) if resp.status().is_success() => {
                let first_chunk = match tokio::time::timeout(chunk_idle_timeout, resp.chunk()).await
                {
                    Ok(Ok(Some(c))) if !c.is_empty() => c,
                    Ok(Ok(_)) => {
                        if attempt == 0 {
                            tokio::time::sleep(Duration::from_millis(TTS_RETRY_DELAY_MS)).await;
                            continue;
                        }
                        return Err(BotError::Voice("Пустой аудиопоток от edge-tts.".into()));
                    }
                    Ok(Err(e)) => {
                        if attempt == 0 {
                            tokio::time::sleep(Duration::from_millis(TTS_RETRY_DELAY_MS)).await;
                            continue;
                        }
                        return Err(BotError::Voice(format!("Ошибка чтения потока TTS: {e}")));
                    }
                    Err(_) => {
                        if attempt == 0 {
                            tokio::time::sleep(Duration::from_millis(TTS_RETRY_DELAY_MS)).await;
                            continue;
                        }
                        return Err(BotError::Voice(
                            "Таймаут получения первого фрагмента TTS.".into(),
                        ));
                    }
                };

                // Развязываем чтение HTTP от backpressure duplex: продюсер сразу вычитывает ответ
                // демона в RAM-буфер (с лимитом MAX_STREAM_AUDIO_BYTES), поэтому ожидание в очереди
                // Songbird не приводит к сетевому таймауту и потере хвоста фразы.
                let (chunk_tx, mut chunk_rx) = mpsc::unbounded_channel::<Bytes>();
                let _ = chunk_tx.send(first_chunk.clone());

                let tracker_clone = Arc::clone(&tracker);
                tokio::spawn(async move {
                    let mut full_buf = BytesMut::with_capacity(32 * 1024);
                    full_buf.extend_from_slice(&first_chunk);
                    let mut total_bytes = first_chunk.len();

                    loop {
                        match tokio::time::timeout(chunk_idle_timeout, resp.chunk()).await {
                            Ok(Ok(Some(chunk))) => {
                                total_bytes = total_bytes.saturating_add(chunk.len());
                                if total_bytes > MAX_STREAM_AUDIO_BYTES {
                                    warn!(
                                        "Аудиопоток TTS превысил лимит {} байт и был остановлен",
                                        MAX_STREAM_AUDIO_BYTES
                                    );
                                    break;
                                }
                                full_buf.extend_from_slice(&chunk);
                                if chunk_tx.send(chunk).is_err() {
                                    return;
                                }
                            }
                            Ok(Ok(None)) => {
                                if !full_buf.is_empty() {
                                    tracker_clone
                                        .audio_cache
                                        .write()
                                        .await
                                        .insert(attempt_key, full_buf.freeze());
                                }
                                break;
                            }
                            Ok(Err(e)) => {
                                warn!("Поток TTS прервался во время передачи: {e}");
                                break;
                            }
                            Err(_) => {
                                warn!("Таймаут чтения очередного чанка от edge-tts-daemon");
                                break;
                            }
                        }
                    }
                });

                let (mut writer, reader) = tokio::io::duplex(STREAM_BUFFER_BYTES);
                tokio::spawn(async move {
                    while let Some(chunk) = chunk_rx.recv().await {
                        if writer.write_all(&chunk).await.is_err() {
                            return;
                        }
                    }
                    let _ = writer.flush().await;
                    let _ = writer.shutdown().await;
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
                    && (err.trim().is_empty()
                        || err.contains("NoAudioReceived")
                        || err.contains("close code 1006")
                        || err.contains("closed the connection")
                        || err.to_lowercase().contains("timed out"))
                {
                    tokio::time::sleep(Duration::from_millis(TTS_RETRY_DELAY_MS)).await;
                    if err.contains("NoAudioReceived") {
                        attempt_voice = fallback_voice;
                    }
                    if !attempt_text.ends_with(['.', '!', '?']) {
                        attempt_text.push('.');
                    }
                    continue;
                }
                return Err(BotError::Voice(format!("Ошибка edge-tts: {}", err.trim())));
            }
            Err(err) if err.is_timeout() && attempt == 0 => {
                tokio::time::sleep(Duration::from_millis(TTS_RETRY_DELAY_MS)).await;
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

#[allow(clippy::too_many_arguments)]
pub async fn speak_text_for_user(
    ctx: &Context,
    cfg: &Config,
    store: &StateStore,
    tracker: &Arc<VoiceTracker>,
    target_guild: Option<GuildId>,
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

    let (guild_id, channel_id) = resolve_target_voice_channel(ctx, target_guild, user_id)?;
    check_user_tts_permission(ctx, store, guild_id, user_id).await?;

    // Сериализуем запросы в рамках сервера, чтобы сохранить порядок реплик и не перехватывать чужой канал
    let guild_lock = tracker.guild_lock(guild_id).await;
    let _guild_guard = guild_lock.lock().await;

    let (my_gen, mut gen_rx) = tracker.generation_channel(guild_id).await;

    let manager = songbird::get(ctx)
        .await
        .ok_or_else(|| BotError::Voice("Голосовой менеджер Songbird не инициализирован.".into()))?;

    // Проверяем занятость другого канала и лимит длины очереди на сервере
    let bot_id = ctx.cache.current_user().id;
    let bot_channel = ctx
        .cache
        .guild(guild_id)
        .and_then(|g| g.voice_states.get(&bot_id).and_then(|vs| vs.channel_id));
    if let Some(existing_call) = manager.get(guild_id) {
        let queue_len = existing_call.lock().await.queue().len();
        if let Some(current_ch) = bot_channel {
            if current_ch != channel_id && queue_len > 0 {
                return Err(BotError::Voice(format!(
                    "Бот сейчас озвучивает в другом голосовом канале (<#{current_ch}>). Дождись окончания или останови озвучку."
                )));
            }
        }
        if queue_len >= MAX_TTS_QUEUE_LEN {
            return Err(BotError::Voice(format!(
                "Очередь озвучки переполнена (максимум {MAX_TTS_QUEUE_LEN} сообщений). Дождись окончания или используй `/stop`."
            )));
        }
    }

    let configured_voice = store.get_user_voice(user_id).await;
    let voice_id = resolve_effective_voice(&configured_voice, text);

    let spoken_text = if announce_author && tracker.should_announce_speaker(guild_id, user_id).await
    {
        let speaker = resolve_speaker_name(ctx, guild_id, user_id).await;
        format!("{speaker}: {text}")
    } else {
        text.to_string()
    };

    // Фиксируем tracker.touch сразу при успешном manager.join (до завершения синтеза),
    // чтобы при отмене select! командой /stop бот не остался неучтённым в канале.
    let join_with_touch = async {
        let res = manager.join(guild_id, channel_id).await;
        if res.is_ok() {
            tracker.touch(guild_id).await;
        }
        res
    };

    // Если во время синтеза придут /stop или /leave (поменяется поколение), немедленно отменяем задачу
    let (join_res, audio_res) = tokio::select! {
        _ = gen_rx.changed() => {
            return Err(BotError::Voice("Озвучка была отменена командой остановки.".into()));
        }
        joined = async {
            tokio::join!(
                join_with_touch,
                build_audio_input(cfg, Arc::clone(tracker), &voice_id, &spoken_text),
            )
        } => joined,
    };

    let call_lock = join_res
        .map_err(|e| BotError::Voice(format!("Не удалось зайти в голосовой канал: {e}")))?;
    tracker.touch(guild_id).await;

    if *gen_rx.borrow() != my_gen {
        return Err(BotError::Voice(
            "Озвучка была отменена командой остановки.".into(),
        ));
    }

    let audio_input = audio_res?;

    if *gen_rx.borrow() != my_gen {
        return Err(BotError::Voice(
            "Озвучка была отменена командой остановки.".into(),
        ));
    }

    {
        let mut call = call_lock.lock().await;
        if let Some(actual_ch) = call.current_channel() {
            if actual_ch.0.get() != channel_id.get() {
                return Err(BotError::Voice(
                    "Голосовой канал бота изменился во время подготовки озвучки.".into(),
                ));
            }
        }
        call.set_bitrate(songbird::driver::Bitrate::Max);
        call.enqueue_input(audio_input).await;
    }

    tracker.touch(guild_id).await;

    Ok((guild_id, channel_id))
}

pub async fn stop_playback_for_user(
    ctx: &Context,
    store: &StateStore,
    tracker: &VoiceTracker,
    target_guild: Option<GuildId>,
    user_id: UserId,
) -> Result<()> {
    let (guild_id, user_channel_id) = resolve_target_voice_channel(ctx, target_guild, user_id)?;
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

    // Сначала отменяем все синтезы в полёте, затем очищаем встроенную очередь Songbird
    tracker.bump_generation(guild_id).await;

    let manager = songbird::get(ctx)
        .await
        .ok_or_else(|| BotError::Voice("Голосовой менеджер Songbird не инициализирован.".into()))?;

    let Some(call_lock) = manager.get(guild_id) else {
        return Err(BotError::Voice(
            "Бот сейчас не подключён к голосовому каналу.".into(),
        ));
    };

    {
        let mut call = call_lock.lock().await;
        clear_call_queue(&mut call);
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
    fn normalize_tts_text_preserves_multiline_breaks() {
        let raw = "Первая строка\n\nВторая строка и т.д.\nТретья строка";
        let normalized = normalize_tts_text(raw);
        assert_eq!(
            normalized,
            "Первая строка\nВторая строка и т.д.\nТретья строка"
        );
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
