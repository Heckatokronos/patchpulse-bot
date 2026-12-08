use crate::config::Config;
use crate::error::{BotError, Result};
use crate::storage::StateStore;
use serenity::all::{ChannelId, Context, GuildId, UserId};
use songbird::input::File as SongbirdFile;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::fs;
use tokio::process::Command;

const TTS_RETRY_DELAY_MS: u64 = 400;
const TTS_TEMP_FILE_TTL_SECS: u64 = 45;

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

    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(TTS_TEMP_FILE_TTL_SECS)).await;
        let _ = fs::remove_file(&out_path).await;
    });

    Ok((guild_id, channel_id))
}
