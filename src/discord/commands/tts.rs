use crate::discord::tts::{
    TtsVoice, leave_voice_channel_for_user, speak_text_for_user, stop_playback_for_user,
};
use crate::discord::{Context, resolve_ctx_locale};
use crate::error::BotError;
use crate::storage::BotLocale;
use serenity::all::Permissions;

/// Choose your personal TTS voice
#[poise::command(slash_command)]
pub async fn voice(
    ctx: Context<'_>,
    #[description = "Select a TTS voice"] preset: TtsVoice,
) -> Result<(), BotError> {
    let locale = resolve_ctx_locale(ctx).await;
    ctx.data()
        .store
        .set_user_voice(ctx.author().id, preset.edge_id().to_string())
        .await?;

    let msg = match locale {
        BotLocale::Ru => format!(
            "🗣️ Выбран голос: **{}** (`{}`)",
            preset.display_name(),
            preset.edge_id()
        ),
        BotLocale::En => format!(
            "🗣️ Selected voice: **{}** (`{}`)",
            preset.display_name(),
            preset.edge_id()
        ),
    };

    ctx.send(poise::CreateReply::default().content(msg).ephemeral(true))
        .await?;
    Ok(())
}

/// Speak text in your current voice channel
#[poise::command(slash_command, guild_only)]
pub async fn say(
    ctx: Context<'_>,
    #[description = "Text for the bot to speak"] text: String,
) -> Result<(), BotError> {
    ctx.defer_ephemeral().await?;
    let locale = resolve_ctx_locale(ctx).await;

    match speak_text_for_user(
        ctx.serenity_context(),
        &ctx.data().cfg,
        &ctx.data().store,
        &ctx.data().voice_tracker,
        ctx.guild_id(),
        ctx.author().id,
        &text,
        false,
    )
    .await
    {
        Ok((_, ch_id)) => {
            let msg = match locale {
                BotLocale::Ru => format!("🔊 Добавлено в очередь для <#{ch_id}>."),
                BotLocale::En => format!("🔊 Queued playback in <#{ch_id}>."),
            };
            ctx.say(msg).await?;
        }
        Err(e) => {
            ctx.say(format!("❌ {}", e.user_message(locale))).await?;
        }
    }
    Ok(())
}

/// Disconnect the bot from the voice channel
#[poise::command(slash_command, guild_only)]
pub async fn leave(ctx: Context<'_>) -> Result<(), BotError> {
    let guild_id = ctx.guild_id().expect("Guild-only command");
    let locale = resolve_ctx_locale(ctx).await;
    let is_privileged = ctx
        .author_member()
        .await
        .and_then(|m| m.permissions)
        .is_some_and(|p| {
            p.contains(Permissions::ADMINISTRATOR) || p.contains(Permissions::MOVE_MEMBERS)
        });
    let left = leave_voice_channel_for_user(
        ctx.serenity_context(),
        &ctx.data().store,
        &ctx.data().voice_tracker,
        guild_id,
        ctx.author().id,
        is_privileged,
    )
    .await?;

    let msg = match (locale, left) {
        (BotLocale::Ru, true) => "👋 Вышел из голосового канала.",
        (BotLocale::Ru, false) => "Я сейчас не нахожусь в голосовом канале.",
        (BotLocale::En, true) => "👋 Left the voice channel.",
        (BotLocale::En, false) => "I'm not currently in a voice channel.",
    };
    ctx.say(msg).await?;
    Ok(())
}

/// Stop current TTS playback and clear the queue
#[poise::command(slash_command)]
pub async fn stop(ctx: Context<'_>) -> Result<(), BotError> {
    let locale = resolve_ctx_locale(ctx).await;
    stop_playback_for_user(
        ctx.serenity_context(),
        &ctx.data().store,
        &ctx.data().voice_tracker,
        ctx.guild_id(),
        ctx.author().id,
    )
    .await?;

    let msg = match locale {
        BotLocale::Ru => "⏹️ Озвучка остановлена, очередь очищена.",
        BotLocale::En => "⏹️ Playback stopped and queue cleared.",
    };
    ctx.send(poise::CreateReply::default().content(msg).ephemeral(true))
        .await?;
    Ok(())
}
