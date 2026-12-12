use crate::config::APP_VERSION;
use crate::discord::components_v2::{
    action_row, button_action, button_link, container, reply_v2_deferred, section, separator,
    text_display, V2ButtonStyle,
};
use crate::discord::interactions::{REFRESH_HEALTH_ID, REFRESH_STATUS_ID};
use crate::discord::Context;
use crate::error::BotError;
use crate::models::{AlertSeverity, BotMetrics, StatusAlert};
use crate::providers::riot::RiotClient;
use crate::providers::text::truncate_with_ellipsis;
use crate::storage::StateStore;
use chrono::Utc;
use serde_json::Value;
use std::sync::atomic::Ordering;

pub fn build_status_v2_components(alerts: &[StatusAlert], platform: &str) -> Vec<Value> {
    let now_unix = Utc::now().timestamp();
    let status_url = format!(
        "https://status.riotgames.com/lol?region={platform}&locale=ru_RU"
    );

    if alerts.is_empty() {
        return vec![container(
            0x57F287,
            vec![
                section(
                    vec![text_display(format!(
                        "-# League of Legends • Регион {}\n### ✅ Серверы работают штатно",
                        platform.to_ascii_uppercase()
                    ))],
                    button_link(&status_url, "Статус Riot"),
                ),
                separator(true, 1),
                text_display("Активных инцидентов и технических работ сейчас нет."),
                separator(true, 1),
                section(
                    vec![text_display(format!("-# Обновлено <t:{now_unix}:R>"))],
                    button_action(REFRESH_STATUS_ID, "🔄 Обновить", V2ButtonStyle::Secondary),
                ),
            ],
        )];
    }

    let has_incident = alerts
        .iter()
        .any(|a| matches!(a.severity, AlertSeverity::Incident));
    let color = if has_incident { 0xED4245 } else { 0xFEE75C };
    let header_title = if has_incident {
        format!("### 🔴 Активных уведомлений: {}", alerts.len())
    } else {
        format!("### 🛠️ Технические работы ({})", alerts.len())
    };

    let lines: Vec<String> = alerts
        .iter()
        .map(|a| {
            let icon = match a.severity {
                AlertSeverity::Incident => "🔴",
                AlertSeverity::Maintenance => "🛠️",
            };
            let title = truncate_with_ellipsis(&a.title, 140);
            let desc = truncate_with_ellipsis(&a.description, 450);
            if desc.is_empty() {
                format!("{icon} **{title}**")
            } else {
                format!("{icon} **{title}**\n{desc}")
            }
        })
        .collect();

    let body = truncate_with_ellipsis(&lines.join("\n\n"), 2800);

    vec![container(
        color,
        vec![
            section(
                vec![text_display(format!(
                    "-# League of Legends • Регион {}\n{header_title}",
                    platform.to_ascii_uppercase()
                ))],
                button_link(&status_url, "Статус Riot"),
            ),
            separator(true, 1),
            text_display(body),
            separator(true, 1),
            action_row(vec![button_action(
                REFRESH_STATUS_ID,
                "🔄 Обновить",
                V2ButtonStyle::Secondary,
            )]),
            text_display(format!("-# Обновлено <t:{now_unix}:R>")),
        ],
    )]
}

pub async fn build_health_v2_components(
    metrics: &BotMetrics,
    store: &StateStore,
    riot: &RiotClient,
) -> Vec<Value> {
    let now_unix = Utc::now().timestamp();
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

    let guilds_count = store.all_guild_settings().await.len();
    let state_bytes = store.file_size_bytes().await;
    let cached_articles = riot.article_cache.read().await.len();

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

    let color = if key_invalid { 0xED4245 } else { 0x57F287 };

    vec![container(
        color,
        vec![
            section(
                vec![text_display(format!(
                    "-# PatchPulse • Системная диагностика\n### 🩺 PatchPulse v{APP_VERSION}"
                ))],
                button_action(REFRESH_HEALTH_ID, "🔄 Обновить", V2ButtonStyle::Secondary),
            ),
            separator(true, 1),
            text_display(format!(
                "• **Аптайм:** {hours}ч {mins}м {secs}с\n\
• **Последний цикл опроса:** {last_poll}\n\
• **Циклов / ошибок API:** {cycles} / {errors}\n\
• **Riot API Key:** {key_status}\n\
• **Источники Deadlock:** {deadlock_sources}\n\
• **Подключено серверов:** {guilds_count}\n\
• **Статей в RAM-кэше:** {cached_articles}\n\
• **Размер `state.json`:** {:.1} КБ",
                state_bytes as f64 / 1024.0
            )),
            text_display(format!("-# Снимок обновлён <t:{now_unix}:R>")),
        ],
    )]
}

/// Проверить текущий статус серверов LoL
#[poise::command(slash_command)]
pub async fn status(ctx: Context<'_>) -> Result<(), BotError> {
    ctx.defer().await?;
    let riot = &ctx.data().riot;
    let alerts = riot.fetch_status().await?;
    let components = build_status_v2_components(&alerts, &riot.platform);
    reply_v2_deferred(ctx, components, false).await?;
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
    let components = build_health_v2_components(
        &ctx.data().metrics,
        &ctx.data().store,
        &ctx.data().riot,
    )
    .await;
    reply_v2_deferred(ctx, components, true).await?;
    Ok(())
}
