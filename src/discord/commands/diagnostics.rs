use crate::config::APP_VERSION;
use crate::discord::components_v2::{
    button_action, button_link, container, reply_v2_deferred, section, separator, text_display,
    V2ButtonStyle,
};
use crate::discord::interactions::{REFRESH_HEALTH_ID, REFRESH_STATUS_ID};
use crate::discord::{resolve_ctx_locale, Context};
use crate::error::BotError;
use crate::models::{AlertSeverity, BotMetrics, StatusAlert};
use crate::providers::riot::RiotClient;
use crate::providers::text::truncate_with_ellipsis;
use crate::storage::{BotLocale, StateStore};
use chrono::Utc;
use serde_json::Value;
use std::sync::atomic::Ordering;

pub fn build_status_v2_components(
    alerts: &[StatusAlert],
    platform: &str,
    locale: BotLocale,
) -> Vec<Value> {
    let now_unix = Utc::now().timestamp();
    let ddragon = locale.ddragon_locale();
    let status_url = format!("https://status.riotgames.com/lol?region={platform}&locale={ddragon}");
    let region_upper = platform.to_ascii_uppercase();

    let (region_label, riot_btn, refresh_btn, updated_word) = match locale {
        BotLocale::Ru => ("Регион", "Статус Riot", "🔄 Обновить", "Обновлено"),
        BotLocale::En => ("Region", "Riot Status", "🔄 Refresh", "Updated"),
    };

    if alerts.is_empty() {
        let (ok_title, ok_body) = match locale {
            BotLocale::Ru => (
                "### ✅ Серверы работают штатно",
                "Активных инцидентов и технических работ сейчас нет.",
            ),
            BotLocale::En => (
                "### ✅ All servers operational",
                "There are no active incidents or scheduled maintenances right now.",
            ),
        };
        return vec![container(
            0x57F287,
            vec![
                section(
                    vec![text_display(format!(
                        "-# League of Legends • {region_label} {region_upper}\n{ok_title}"
                    ))],
                    button_link(&status_url, riot_btn),
                ),
                separator(true, 1),
                text_display(ok_body),
                separator(true, 1),
                section(
                    vec![text_display(format!("-# {updated_word} <t:{now_unix}:R>"))],
                    button_action(REFRESH_STATUS_ID, refresh_btn, V2ButtonStyle::Secondary),
                ),
            ],
        )];
    }

    let has_incident = alerts
        .iter()
        .any(|a| matches!(a.severity, AlertSeverity::Incident));
    let color = if has_incident { 0xED4245 } else { 0xFEE75C };
    let header_title = match (locale, has_incident) {
        (BotLocale::Ru, true) => format!("### 🔴 Активных уведомлений: {}", alerts.len()),
        (BotLocale::Ru, false) => format!("### 🛠️ Технические работы ({})", alerts.len()),
        (BotLocale::En, true) => format!("### 🔴 Active notices: {}", alerts.len()),
        (BotLocale::En, false) => format!("### 🛠️ Scheduled maintenance ({})", alerts.len()),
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
                    "-# League of Legends • {region_label} {region_upper}\n{header_title}"
                ))],
                button_link(&status_url, riot_btn),
            ),
            separator(true, 1),
            text_display(body),
            separator(true, 1),
            section(
                vec![text_display(format!("-# {updated_word} <t:{now_unix}:R>"))],
                button_action(REFRESH_STATUS_ID, refresh_btn, V2ButtonStyle::Secondary),
            ),
        ],
    )]
}

pub async fn build_health_v2_components(
    metrics: &BotMetrics,
    store: &StateStore,
    riot: &RiotClient,
    locale: BotLocale,
) -> Vec<Value> {
    let now_unix = Utc::now().timestamp();
    let uptime_secs = metrics.started_at.elapsed().as_secs();
    let hours = uptime_secs / 3600;
    let mins = (uptime_secs % 3600) / 60;
    let secs = uptime_secs % 60;

    let cycles = metrics.poll_cycles.load(Ordering::Relaxed);
    let errors = metrics.poll_errors.load(Ordering::Relaxed);
    let key_invalid = metrics.is_riot_key_invalid();

    let never_polled = match locale {
        BotLocale::Ru => "*ещё не выполнялся*",
        BotLocale::En => "*not yet run*",
    };
    let last_poll = metrics
        .last_poll_at
        .lock()
        .ok()
        .and_then(|g| *g)
        .map(|dt| format!("<t:{}:R>", dt.timestamp()))
        .unwrap_or_else(|| never_polled.to_string());

    let guilds_count = store.all_guild_settings().await.len();
    let state_bytes = store.file_size_bytes().await;
    let cached_articles = riot.article_cache.read().await.len();

    let key_status = if key_invalid {
        let status_bad = metrics.riot_status_unauthorized.load(Ordering::Relaxed);
        let clash_bad = metrics.riot_clash_unauthorized.load(Ordering::Relaxed);
        match (locale, status_bad, clash_bad) {
            (BotLocale::Ru, true, true) => "❌ Отклонён на Status и Clash (401/403)",
            (BotLocale::Ru, true, false) => "⚠️ Отклонён на Status (401/403)",
            (BotLocale::Ru, false, true) => "⚠️ Отклонён на Clash (401/403)",
            (BotLocale::Ru, false, false) => "❌ Недействителен / протух (401/403)",
            (BotLocale::En, true, true) => "❌ Rejected on Status & Clash (401/403)",
            (BotLocale::En, true, false) => "⚠️ Rejected on Status (401/403)",
            (BotLocale::En, false, true) => "⚠️ Rejected on Clash (401/403)",
            (BotLocale::En, false, false) => "❌ Invalid / expired (401/403)",
        }
    } else {
        match locale {
            BotLocale::Ru => "✅ Активен",
            BotLocale::En => "✅ Active",
        }
    };

    let deadlock_sources = if !metrics.deadlock_checked.load(Ordering::Relaxed) {
        match locale {
            BotLocale::Ru => "*ещё не проверялись*",
            BotLocale::En => "*not checked yet*",
        }
    } else {
        match (
            locale,
            metrics.deadlock_rss_ok.load(Ordering::Relaxed),
            metrics.deadlock_steam_ok.load(Ordering::Relaxed),
        ) {
            (_, true, true) => "✅ RSS + Steam",
            (BotLocale::Ru, false, true) => "⚠️ Только Steam (форум RSS недоступен)",
            (BotLocale::Ru, true, false) => "⚠️ Только форум RSS (Steam недоступен)",
            (BotLocale::Ru, false, false) => "❌ Оба источника недоступны",
            (BotLocale::En, false, true) => "⚠️ Steam only (Forum RSS unreachable)",
            (BotLocale::En, true, false) => "⚠️ Forum RSS only (Steam unreachable)",
            (BotLocale::En, false, false) => "❌ Both sources unreachable",
        }
    };

    let color = if key_invalid { 0xED4245 } else { 0x57F287 };

    let (head, refresh_btn, body, foot) = match locale {
        BotLocale::Ru => (
            format!("-# PatchPulse • Системная диагностика\n### 🩺 PatchPulse v{APP_VERSION}"),
            "🔄 Обновить",
            format!(
                "• **Аптайм:** {hours}ч {mins}м {secs}с\n\
• **Последний цикл опроса:** {last_poll}\n\
• **Циклов / ошибок API:** {cycles} / {errors}\n\
• **Riot API Key:** {key_status}\n\
• **Источники Deadlock:** {deadlock_sources}\n\
• **Подключено серверов:** {guilds_count}\n\
• **Статей в RAM-кэше:** {cached_articles}\n\
• **Размер `state.json`:** {:.1} КБ",
                state_bytes as f64 / 1024.0
            ),
            format!("-# Снимок обновлён <t:{now_unix}:R>"),
        ),
        BotLocale::En => (
            format!("-# PatchPulse • System Diagnostics\n### 🩺 PatchPulse v{APP_VERSION}"),
            "🔄 Refresh",
            format!(
                "• **Uptime:** {hours}h {mins}m {secs}s\n\
• **Last poll cycle:** {last_poll}\n\
• **Poll cycles / API errors:** {cycles} / {errors}\n\
• **Riot API Key:** {key_status}\n\
• **Deadlock feeds:** {deadlock_sources}\n\
• **Connected servers:** {guilds_count}\n\
• **Cached articles in RAM:** {cached_articles}\n\
• **`state.json` size:** {:.1} KB",
                state_bytes as f64 / 1024.0
            ),
            format!("-# Snapshot updated <t:{now_unix}:R>"),
        ),
    };

    vec![container(
        color,
        vec![
            section(
                vec![text_display(head)],
                button_action(REFRESH_HEALTH_ID, refresh_btn, V2ButtonStyle::Secondary),
            ),
            separator(true, 1),
            text_display(body),
            text_display(foot),
        ],
    )]
}

/// Check current League of Legends server status
#[poise::command(slash_command)]
pub async fn status(ctx: Context<'_>) -> Result<(), BotError> {
    ctx.defer().await?;
    let locale = resolve_ctx_locale(ctx).await;
    let riot = &ctx.data().providers.riot;
    let alerts = riot.fetch_status_for_locale(locale).await?;
    let components = build_status_v2_components(&alerts, &riot.platform, locale);
    reply_v2_deferred(ctx, components, false).await?;
    Ok(())
}

/// Bot health diagnostics, uptime, and API status (administrators only)
#[poise::command(slash_command, guild_only, required_permissions = "ADMINISTRATOR")]
pub async fn health(ctx: Context<'_>) -> Result<(), BotError> {
    ctx.defer_ephemeral().await?;
    let locale = resolve_ctx_locale(ctx).await;
    let components = build_health_v2_components(
        &ctx.data().metrics,
        &ctx.data().store,
        &ctx.data().providers.riot,
        locale,
    )
    .await;
    reply_v2_deferred(ctx, components, true).await?;
    Ok(())
}
