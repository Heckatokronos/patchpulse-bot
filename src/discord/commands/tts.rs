use crate::discord::tts::{speak_text_for_user, TtsVoice};
use crate::discord::Context;
use crate::error::BotError;

/// Выбрать голос для озвучки сообщений (TTS)
#[poise::command(slash_command)]
pub async fn voice(
    ctx: Context<'_>,
    #[description = "Выберите голос для озвучки"] preset: TtsVoice,
) -> Result<(), BotError> {
    ctx.data()
        .store
        .set_user_voice(ctx.author().id, preset.edge_id().to_string())
        .await?;

    ctx.send(
        poise::CreateReply::default()
            .content(format!(
                "🗣️ Выбран голос: **{}** (`{}`)",
                preset.display_name(),
                preset.edge_id()
            ))
            .ephemeral(true),
    )
    .await?;
    Ok(())
}

/// Озвучить текст в вашем текущем голосовом канале
#[poise::command(slash_command, guild_only)]
pub async fn say(
    ctx: Context<'_>,
    #[description = "Текст, который должен произнести бот"] text: String,
) -> Result<(), BotError> {
    ctx.defer_ephemeral().await?;

    match speak_text_for_user(
        ctx.serenity_context(),
        &ctx.data().cfg,
        &ctx.data().store,
        &ctx.data().voice_tracker,
        ctx.author().id,
        &text,
        false,
    )
    .await
    {
        Ok((_, ch_id)) => {
            ctx.say(format!("🔊 Озвучено в <#{ch_id}>.")).await?;
        }
        Err(e) => {
            ctx.say(format!("❌ {e}")).await?;
        }
    }
    Ok(())
}

/// Отключить бота от голосового канала
#[poise::command(slash_command, guild_only)]
pub async fn leave(ctx: Context<'_>) -> Result<(), BotError> {
    let guild_id = ctx.guild_id().expect("Команда только для сервера");
    ctx.data().voice_tracker.remove(guild_id).await;

    if let Some(manager) = songbird::get(ctx.serenity_context()).await {
        if manager.get(guild_id).is_some() {
            let _ = manager.remove(guild_id).await;
            ctx.say("👋 Вышел из голосового канала.").await?;
            return Ok(());
        }
    }
    ctx.say("Я сейчас не нахожусь в голосовом канале.").await?;
    Ok(())
}


/// Остановить текущую озвучку и очистить очередь TTS
#[poise::command(slash_command)]
pub async fn stop(ctx: Context<'_>) -> Result<(), BotError> {
    crate::discord::tts::stop_playback_for_user(
        ctx.serenity_context(),
        &ctx.data().store,
        &ctx.data().voice_tracker,
        ctx.author().id,
    )
    .await?;

    ctx.send(
        poise::CreateReply::default()
            .content("⏹️ Озвучка остановлена, очередь очищена.")
            .ephemeral(true),
    )
    .await?;
    Ok(())
}


