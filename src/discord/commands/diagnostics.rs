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
    let key_invalid = metrics.is_riot_key_invalid();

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
        let status_bad = metrics.riot_status_unauthorized.load(Ordering::Relaxed);
        let clash_bad = metrics.riot_clash_unauthorized.load(Ordering::Relaxed);
        match (status_bad, clash_bad) {
            (true, true) => "❌ Отклонён на Status и Clash (401/403)",
            (true, false) => "⚠️ Отклонён на Status (401/403)",
            (false, true) => "⚠️ Отклонён на Clash (401/403)",
            (false, false) => "❌ Недействителен / протух (401/403)",
        }
    } else {
        "✅ Активен"
    };

    let deadlock_sources = if !metrics.deadlock_checked.load(Ordering::Relaxed) {
        "*ещё не проверялись*"
    } else {
        match (
            metrics.deadlock_rss_ok.load(Ordering::Relaxed),
            metrics.deadlock_steam_ok.load(Ordering::Relaxed),
        ) {
            (true, true) => "✅ RSS + Steam",
            (false, true) => "⚠️ Только Steam (форум RSS недоступен)",
            (true, false) => "⚠️ Только форум RSS (Steam недоступен)",
            (false, false) => "❌ Оба источника недоступны",
        }
    };

    let embed = CreateEmbed::new()
        .title(format!("🩺 Диагностика PatchPulse v{APP_VERSION}"))
        .description(format!(
            "• **Аптайм:** {hours}ч {mins}м {secs}с\n\
- **Последний цикл опроса:** {last_poll}\n\
- **Циклов / ошибок API:** {cycles} / {errors}\n\
- **Статус Riot API Key:** {key_status}\n\
- **Источники Deadlock:** {deadlock_sources}\n\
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
