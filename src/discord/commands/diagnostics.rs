use crate::config::APP_VERSION;
use crate::discord::Context;
use crate::error::BotError;
use crate::providers::text::truncate_with_ellipsis;
use serenity::all::CreateEmbed;
use std::sync::atomic::Ordering;

/// Проверить текущий статус серверов LoL
#[poise::command(slash_command)]
pub async fn status(ctx: Context<'_>) -> Result<(), BotError> {
    ctx.defer().await?;
    let alerts = ctx.data().riot.fetch_status().await?;

    if alerts.is_empty() {
        ctx.say("✅ Серверы League of Legends работают штатно, активных инцидентов нет.")
            .await?;
        return Ok(());
    }

    let lines: Vec<String> = alerts
        .iter()
        .map(|a| format!("• **{}**: {}", a.title, a.description))
        .collect();

    ctx.say(truncate_with_ellipsis(&lines.join("\n"), 2000))
        .await?;
    Ok(())
}

/// Диагностика состояния бота, аптайма и API (только для администраторов)
#[poise::command(
    slash_command,
    guild_only,
    required_permissions = "ADMINISTRATOR"
)]
pub async fn health(ctx: Context<'_>) -> Result<(), BotError> {
    ctx.defer_ephemeral().await?;

    let metrics = &ctx.data().metrics;
    let uptime_secs = metrics.started_at.elapsed().as_secs();
    let hours = uptime_secs / 3600;
    let mins = (uptime_secs % 3600) / 60;
    let secs = uptime_secs % 60;

    let cycles = metrics.poll_cycles.load(Ordering::Relaxed);
    let errors = metrics.poll_errors.load(Ordering::Relaxed);
    let key_invalid = metrics.riot_key_invalid.load(Ordering::Relaxed);

    let last_poll = metrics
        .last_poll_at
        .lock()
        .ok()
        .and_then(|g| *g)
        .map(|dt| format!("<t:{}:R>", dt.timestamp()))
        .unwrap_or_else(|| "*ещё не выполнялся*".to_string());

    let guilds_count = ctx.data().store.all_guild_settings().await.len();
    let state_bytes = ctx.data().store.file_size_bytes().await;
    let cached_articles = ctx.data().riot.article_cache.read().await.len();

    let key_status = if key_invalid {
        "❌ Недействителен / протух (401/403)"
    } else {
        "✅ Активен"
    };

    let embed = CreateEmbed::new()
        .title(format!("🩺 Диагностика PatchPulse v{APP_VERSION}"))
        .description(format!(
            "• **Аптайм:** {hours}ч {mins}м {secs}с\n\
- **Последний цикл опроса:** {last_poll}\n\
- **Циклов / ошибок API:** {cycles} / {errors}\n\
- **Статус Riot API Key:** {key_status}\n\
- **Подключено серверов:** {guilds_count}\n\
- **Статей в RAM-кэше:** {cached_articles}\n\
- **Размер `state.json`:** {:.1} КБ",
            state_bytes as f64 / 1024.0
        ))
        .color(if key_invalid { 0xED4245 } else { 0x57F287 });

    ctx.send(
        poise::CreateReply::default()
            .embed(embed)
            .ephemeral(true),
    )
    .await?;

    Ok(())
}
