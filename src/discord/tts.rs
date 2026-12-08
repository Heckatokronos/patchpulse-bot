use crate::config::Config;
use crate::error::{BotError, Result};
use crate::storage::StateStore;
use serenity::all::{ChannelId, Context, GuildId, UserId};
use songbird::input::File as SongbirdFile;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::fs;
use tokio::process::Command;
use tokio::sync::{watch, Mutex};
use tokio::time::interval;
use tracing::info;

const TTS_RETRY_DELAY_MS: u64 = 400;
const TTS_TEMP_FILE_TTL_SECS: u64 = 45;
const IDLE_CHECK_INTERVAL_SECS: u64 = 30;

#[derive(Default)]
pub struct VoiceTracker {
    last_activity: Mutex<HashMap<GuildId, Instant>>,
}

impl VoiceTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn touch(&self, guild_id: GuildId) {
        self.last_activity
            .lock()
            .await
            .insert(guild_id, Instant::now());
    }

    pub async fn remove(&self, guild_id: GuildId) {
        self.last_activity.lock().await.remove(&guild_id);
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

    let (bot_channel, has_humans) = match ctx.cache.guild(guild_id) {
        Some(guild) => {
            let Some(bot_ch) = guild.voice_states.get(&bot_id).and_then(|vs| vs.channel_id) else {
                tracker.remove(guild_id).await;
                return;
            };

            let humans_present = guild.voice_states.iter().any(|(uid, vs)| {
                *uid != bot_id
                    && vs.channel_id == Some(bot_ch)
                    && !guild.members.get(uid).map(|m| m.user.bot).unwrap_or(false)
            });

            (Some(bot_ch), humans_present)
        }
        None => return,
    };

    if bot_channel.is_some() && !has_humans {
        if let Some(manager) = songbird::get(ctx).await {
            if manager.get(guild_id).is_some() {
                let _ = manager.remove(guild_id).await;
                info!("Автовыход из голосового канала на сервере {guild_id}: все участники вышли.");
            }
        }
        tracker.remove(guild_id).await;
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
    let settings = store
        .guild_settings(guild_id)
        .await
        .ok_or_else(|| BotError::Voice("На этом сервере ещё не выполнен `/setup`.".into()))?;

    let required_role = settings.tts_role.ok_or_else(|| {
        BotError::Voice(
            "На этом сервере не настроена роль для TTS (укажите `tts_role` в `/setup`).".into(),
        )
    })?;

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

fn resolve_effective_voice(configured_voice: &str, text: &str) -> String {
    let has_cyrillic = text.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c));
    let has_latin = text.chars().any(|c| c.is_ascii_alphabetic());

    if !has_cyrillic && has_latin && configured_voice.starts_with("ru-RU-") {
        return TtsVoice::ChristopherEn.edge_id().to_string();
    }
    if has_cyrillic && configured_voice.starts_with("en-US-") {
        return TtsVoice::DmitryRu.edge_id().to_string();
    }
    configured_voice.to_string()
}

async fn run_edge_tts(
    bin: &str,
    timeout_secs: u64,
    voice: &str,
    text: &str,
    out_path: &Path,
) -> std::result::Result<(), String> {
    let mut cmd = Command::new(bin);
    cmd.arg(format!("--voice={voice}"))
        .arg(format!("--text={text}"))
        .arg("--write-media")
        .arg(out_path)
        .kill_on_drop(true);

    let output = tokio::time::timeout(Duration::from_secs(timeout_secs), cmd.output())
        .await
        .map_err(|_| format!("Таймаут ожидания ответа от {bin} ({timeout_secs} сек)"))?
        .map_err(|e| format!("Не удалось запустить {bin}: {e}"))?;

    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    Ok(())
}

pub async fn speak_text_for_user(
    ctx: &Context,
    cfg: &Config,
    store: &StateStore,
    tracker: &VoiceTracker,
    user_id: UserId,
    raw_text: &str,
) -> Result<(GuildId, ChannelId)> {
    let text = raw_text.trim();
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

    let manager = songbird::get(ctx)
        .await
        .ok_or_else(|| BotError::Voice("Голосовой менеджер Songbird не инициализирован.".into()))?;

    let call_lock = manager
        .join(guild_id, channel_id)
        .await
        .map_err(|e| BotError::Voice(format!("Не удалось зайти в голосовой канал: {e}")))?;

    tracker.touch(guild_id).await;

    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let out_path: PathBuf = std::env::temp_dir().join(format!("patchpulse_tts_{ts}.mp3"));

    if let Err(first_err) =
        run_edge_tts(&cfg.edge_tts_bin, cfg.tts_timeout_secs, &voice_id, text, &out_path).await
    {
        if first_err.contains("NoAudioReceived") || first_err.contains("Таймаут") {
            tokio::time::sleep(Duration::from_millis(TTS_RETRY_DELAY_MS)).await;
            let retry_text = if text.ends_with(['.', '!', '?']) {
                text.to_string()
            } else {
                format!("{text}.")
            };
            if let Err(second_err) = run_edge_tts(
                &cfg.edge_tts_bin,
                cfg.tts_timeout_secs,
                &voice_id,
                &retry_text,
                &out_path,
            )
            .await
            {
                let _ = fs::remove_file(&out_path).await;
                return Err(BotError::Voice(format!("Ошибка edge-tts: {second_err}")));
            }
        } else {
            let _ = fs::remove_file(&out_path).await;
            return Err(BotError::Voice(format!("Ошибка edge-tts: {first_err}")));
        }
    }

    {
        let mut call = call_lock.lock().await;
        let _ = symphonia::default::get_probe();
        let source = SongbirdFile::new(out_path.clone());
        call.enqueue_input(source.into()).await;
    }

    tracker.touch(guild_id).await;

    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(TTS_TEMP_FILE_TTL_SECS)).await;
        let _ = fs::remove_file(&out_path).await;
    });

    Ok((guild_id, channel_id))
}
