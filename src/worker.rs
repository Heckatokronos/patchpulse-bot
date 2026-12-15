use crate::api::PublicSnapshot;
use crate::config::Config;
use crate::discord::interactions::InteractionStore;
use crate::discord::publisher::{DiscordPublisher, NewsDeliveryGate};
use crate::error::BotError;
use crate::models::{BotMetrics, Game, NewsCategory};
use crate::providers::cs2::Cs2Client;
use crate::providers::deadlock::DeadlockClient;
use crate::providers::dota2::Dota2Client;
use crate::providers::overwatch::OverwatchClient;
use crate::providers::riot::news::{extract_lol_patch_number, extract_valorant_patch_number};
use crate::providers::riot::RiotClient;
use crate::storage::{BotLocale, GuildSettings, StateStore};
use chrono::{Duration, Utc};
use serenity::all::{GuildId, Http};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tokio::sync::watch;
use tokio::time::{interval, Duration as TokioDuration, MissedTickBehavior};
use tracing::{error, info, warn};

fn truncate_status(prefix: &str, title: &str) -> String {
    let full = format!("{prefix}{title}");
    if full.chars().count() <= 90 {
        full
    } else {
        let cut: String = full.chars().take(87).collect();
        format!("{}…", cut.trim_end())
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn run_background_poller(
    http: Arc<Http>,
    cfg: Arc<Config>,
    riot: Arc<RiotClient>,
    deadlock: Arc<DeadlockClient>,
    cs2: Arc<Cs2Client>,
    dota2: Arc<Dota2Client>,
    overwatch: Arc<OverwatchClient>,
    store: Arc<StateStore>,
    interactions: Arc<InteractionStore>,
    delivery_gate: Arc<NewsDeliveryGate>,
    metrics: Arc<BotMetrics>,
    public_snapshot: Arc<PublicSnapshot>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let mut ticker = interval(TokioDuration::from_secs(cfg.poll_interval_secs.max(1)));
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let publisher = DiscordPublisher::new(&http);

    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    info!("PatchPulse: фоновый поллер получил сигнал остановки и завершается.");
                    break;
                }
            }
            _ = ticker.tick() => {}
        }

        let guilds = store.all_guild_settings().await;
        metrics.update_presence(|p| {
            p.guilds_count = guilds.len();
        });

        info!("PatchPulse: запуск плановой проверки LoL, VALORANT, OW2, Deadlock, CS2 и Dota 2");

        let poll_fut = async {
            tokio::join!(
                poll_lol(
                    &publisher,
                    &cfg,
                    &riot,
                    &store,
                    &interactions,
                    &delivery_gate,
                    &metrics,
                    &public_snapshot,
                    &guilds,
                ),
                poll_valorant(
                    &publisher,
                    &cfg,
                    &riot,
                    &store,
                    &interactions,
                    &delivery_gate,
                    &metrics,
                    &public_snapshot,
                    &guilds,
                ),
                poll_overwatch(
                    &publisher,
                    &cfg,
                    &overwatch,
                    &store,
                    &interactions,
                    &delivery_gate,
                    &metrics,
                    &public_snapshot,
                    &guilds,
                ),
                poll_deadlock(
                    &publisher,
                    &cfg,
                    &deadlock,
                    &store,
                    &interactions,
                    &delivery_gate,
                    &metrics,
                    &public_snapshot,
                    &guilds,
                ),
                poll_cs2(
                    &publisher,
                    &cfg,
                    &cs2,
                    &store,
                    &interactions,
                    &delivery_gate,
                    &metrics,
                    &public_snapshot,
                    &guilds,
                ),
                poll_dota2(
                    &publisher,
                    &cfg,
                    &dota2,
                    &store,
                    &interactions,
                    &delivery_gate,
                    &metrics,
                    &public_snapshot,
                    &guilds,
                ),
            )
        };

        let (lol_err, val_err, ow_err, dl_err, cs2_err, dota2_err) = tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    info!("PatchPulse: фоновый поллер прерван сигналом остановки.");
                    break;
                }
                continue;
            }
            res = poll_fut => res,
        };

        metrics.record_poll_success();
        if lol_err || val_err || ow_err || dl_err || cs2_err || dota2_err {
            metrics.record_poll_error();
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn poll_lol(
    publisher: &DiscordPublisher<'_>,
    cfg: &Config,
    riot: &RiotClient,
    store: &StateStore,
    interactions: &InteractionStore,
    delivery_gate: &NewsDeliveryGate,
    metrics: &BotMetrics,
    public_snapshot: &PublicSnapshot,
    guilds: &HashMap<GuildId, GuildSettings>,
) -> bool {
    let mut had_errors = false;
    let mut any_riot_unauthorized = false;

    match riot.fetch_status_for_locales(&BotLocale::ALL).await {
        Ok(alerts_by_locale) => {
            metrics.set_riot_status_auth(false);
            for (&loc, alerts) in &alerts_by_locale {
                public_snapshot.set_status_for_locale(loc, alerts);
            }
            let en_alerts = alerts_by_locale
                .get(&BotLocale::En)
                .map(|v| v.as_slice())
                .unwrap_or(&[]);
            let status_line = if en_alerts.is_empty() {
                "✅ LoL: Servers operational".to_string()
            } else {
                format!("⚠️ LoL: Active notices ({})", en_alerts.len())
            };
            metrics.update_presence(|p| p.lol_status = Some(status_line));

            for &guild_id in guilds.keys() {
                let Some(settings) = store.guild_settings(guild_id).await else {
                    continue;
                };
                let Some(ch) = settings.lol_channel else {
                    continue;
                };
                let locale = settings.locale;
                let Some(alerts) = alerts_by_locale.get(&locale) else {
                    continue;
                };
                for alert in alerts {
                    if store.is_incident_seen(guild_id, &alert.unique_key).await {
                        continue;
                    }
                    if let Err(e) = publisher.publish_status(ch, alert, locale).await {
                        error!("Ошибка публикации статуса LoL для {guild_id}: {e}");
                    } else if let Err(e) = store
                        .mark_incident_seen(guild_id, alert.unique_key.clone())
                        .await
                    {
                        error!("Не удалось сохранить отметку инцидента LoL для {guild_id}: {e}");
                    }
                }
            }
        }
        Err(BotError::RiotUnauthorized { status }) => {
            had_errors = true;
            any_riot_unauthorized = true;
            metrics.set_riot_status_auth(true);
            error!("Riot API отклонил ключ на /lol/status (HTTP {status})");
        }
        Err(e) => {
            had_errors = true;
            warn!("Не удалось получить статус серверов LoL: {e}");
        }
    }

    match riot.fetch_clash_schedule().await {
        Ok(entries) => {
            metrics.set_riot_clash_auth(false);

            let now = Utc::now();
            let active_events: Vec<_> = entries
                .iter()
                .filter(|e| !e.cancelled && e.event.start_time > now)
                .map(|e| e.event.clone())
                .collect();
            public_snapshot.set_clash(&active_events);

            let next_clash = entries
                .iter()
                .find(|e| !e.cancelled && e.event.start_time > now);
            metrics.update_presence(|p| {
                p.clash_status = next_clash.map(|entry| {
                    let diff = entry.event.start_time - now;
                    if diff.num_days() > 0 {
                        format!(
                            "🏆 Clash in {}d {}h",
                            diff.num_days(),
                            diff.num_hours() % 24
                        )
                    } else if diff.num_hours() > 0 {
                        format!(
                            "🏆 Clash in {}h {}m",
                            diff.num_hours(),
                            diff.num_minutes() % 60
                        )
                    } else {
                        format!("⚔️ Clash in {}m!", diff.num_minutes().max(1))
                    }
                });
            });

            for entry in entries {
                let event = entry.event;
                let until_start = event.start_time - now;
                let should_remind = !entry.cancelled
                    && until_start > Duration::zero()
                    && until_start <= Duration::minutes(cfg.clash_remind_mins);

                for &guild_id in guilds.keys() {
                    let Some(settings) = store.guild_settings(guild_id).await else {
                        continue;
                    };
                    if settings.clash_voice_channel.is_none() && settings.lol_channel.is_none() {
                        continue;
                    }

                    if entry.cancelled {
                        publisher.cancel_clash_phase(guild_id, store, &event).await;
                        continue;
                    }

                    if let Err(e) = publisher
                        .publish_clash_idempotent(guild_id, &settings, store, &event)
                        .await
                    {
                        error!("Ошибка публикации Clash для {guild_id}: {e}");
                    }

                    if should_remind
                        && settings.lol_channel.is_some()
                        && !store.is_clash_reminded(guild_id, event.phase_id).await
                    {
                        if let Err(e) = publisher.publish_clash_reminder(&settings, &event).await {
                            error!("Ошибка отправки напоминания Clash для {guild_id}: {e}");
                        } else if let Err(e) =
                            store.mark_clash_reminded(guild_id, event.phase_id).await
                        {
                            error!(
                                "Не удалось сохранить отметку напоминания Clash для {guild_id}: {e}"
                            );
                        }
                    }
                }
            }
        }
        Err(BotError::RiotUnauthorized { status }) => {
            had_errors = true;
            any_riot_unauthorized = true;
            metrics.set_riot_clash_auth(true);
            error!("Riot API отклонил ключ на /lol/clash (HTTP {status})");
        }
        Err(e) => {
            had_errors = true;
            warn!("Не удалось получить расписание Clash: {e}");
        }
    }

    // Отправляем предупреждение о ключе только после завершения всех проверок Riot за цикл
    // и помечаем отправленным только если хотя бы один сервер получил уведомление.
    if any_riot_unauthorized && !metrics.riot_alert_sent.load(Ordering::Relaxed) {
        let mut delivered = false;
        for &guild_id in guilds.keys() {
            if let Some(settings) = store.guild_settings(guild_id).await {
                if let Some(ch) = settings.lol_channel {
                    if publisher
                        .publish_riot_key_alert(ch, settings.locale)
                        .await
                        .is_ok()
                    {
                        delivered = true;
                    }
                }
            }
        }
        if delivered {
            metrics.riot_alert_sent.store(true, Ordering::Relaxed);
        }
    }

    let mut found_official_patch = false;
    let mut news_by_locale = HashMap::new();
    for locale in BotLocale::ALL {
        match riot
            .fetch_latest_news_for_locale(locale, cfg.news_fetch_limit)
            .await
        {
            Ok(articles) => {
                public_snapshot.set_lol_news_for_locale(locale, &articles);
                if locale == BotLocale::En {
                    if let Some(first) = articles.first() {
                        let hint = truncate_status("📘 LoL: ", &first.title);
                        metrics.update_presence(|p| p.lol_latest = Some(hint));
                    }
                    if let Some(patch_ver) = articles
                        .iter()
                        .filter(|a| a.category == NewsCategory::PatchNotes)
                        .find_map(|a| extract_lol_patch_number(&a.title, &a.url))
                    {
                        found_official_patch = true;
                        metrics.update_presence(|p| {
                            p.lol_patch = Some(format!("📌 LoL: Patch {patch_ver}"));
                        });
                    }
                }
                news_by_locale.insert(locale, articles);
            }
            Err(e) => {
                had_errors = true;
                warn!(
                    "Не удалось спарсить новости LoL ({}): {e}",
                    locale.riot_news_locale()
                );
            }
        }
    }

    for &guild_id in guilds.keys() {
        let locale = store.guild_locale(guild_id).await;
        let Some(articles) = news_by_locale.get(&locale) else {
            continue;
        };
        if let Err(e) = publisher
            .deliver_news_for_guild(
                store,
                interactions,
                delivery_gate,
                guild_id,
                articles,
                false,
            )
            .await
        {
            error!("Ошибка публикации новости LoL для {guild_id}: {e}");
        }
    }

    if !found_official_patch
        && metrics
            .presence
            .read()
            .map(|p| p.lol_patch.is_none())
            .unwrap_or(false)
    {
        if let Ok(ver) = riot.fetch_live_patch_version().await {
            metrics.update_presence(|p| {
                p.lol_patch = Some(format!("📌 LoL: Data Dragon {ver}"));
            });
        }
    }

    if !any_riot_unauthorized && public_snapshot.rotation_is_stale(1800) {
        if let Ok(rotations) = riot
            .fetch_champion_rotation_for_locales(&BotLocale::ALL)
            .await
        {
            for (loc, rot) in rotations {
                public_snapshot.set_rotation_for_locale(loc, &rot);
            }
        }
    }

    had_errors
}

#[allow(clippy::too_many_arguments)]
async fn poll_deadlock(
    publisher: &DiscordPublisher<'_>,
    cfg: &Config,
    deadlock: &DeadlockClient,
    store: &StateStore,
    interactions: &InteractionStore,
    delivery_gate: &NewsDeliveryGate,
    metrics: &BotMetrics,
    public_snapshot: &PublicSnapshot,
    guilds: &HashMap<GuildId, GuildSettings>,
) -> bool {
    match deadlock
        .fetch_latest_news_detailed(cfg.news_fetch_limit)
        .await
    {
        Ok(report) => {
            metrics.record_deadlock_sources(report.rss_ok, report.steam_ok);
            let articles = report.articles;
            public_snapshot.set_news(Game::Deadlock, &articles);

            if let Some(first) = articles.first() {
                let hint = truncate_status("🔮 Deadlock: ", &first.title);
                metrics.update_presence(|p| p.deadlock_latest = Some(hint));
            }
            if let Some(patch) = articles
                .iter()
                .find(|a| a.category == NewsCategory::PatchNotes)
            {
                let hint = truncate_status("📌 Deadlock: ", &patch.title);
                metrics.update_presence(|p| p.deadlock_patch = Some(hint));
            }

            for &guild_id in guilds.keys() {
                if let Err(e) = publisher
                    .deliver_news_for_guild(
                        store,
                        interactions,
                        delivery_gate,
                        guild_id,
                        &articles,
                        false,
                    )
                    .await
                {
                    error!("Ошибка публикации новости Deadlock для {guild_id}: {e}");
                }
            }
            !report.rss_ok || !report.steam_ok
        }
        Err(e) => {
            metrics.record_deadlock_sources(false, false);
            warn!("Не удалось получить новости Deadlock: {e}");
            true
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn poll_cs2(
    publisher: &DiscordPublisher<'_>,
    cfg: &Config,
    cs2: &Cs2Client,
    store: &StateStore,
    interactions: &InteractionStore,
    delivery_gate: &NewsDeliveryGate,
    metrics: &BotMetrics,
    public_snapshot: &PublicSnapshot,
    guilds: &HashMap<GuildId, GuildSettings>,
) -> bool {
    if let Ok(ver) = cs2.fetch_live_version().await {
        metrics.update_presence(|p| {
            p.cs2_patch = Some(format!("📌 CS2: build {ver}"));
        });
    }

    match cs2.fetch_latest_news(cfg.news_fetch_limit).await {
        Ok(articles) => {
            public_snapshot.set_news(Game::CounterStrike2, &articles);
            if let Some(first) = articles.first() {
                let hint = truncate_status("🔫 CS2: ", &first.title);
                metrics.update_presence(|p| p.cs2_latest = Some(hint));
            }
            if metrics
                .presence
                .read()
                .map(|p| p.cs2_patch.is_none())
                .unwrap_or(false)
            {
                if let Some(patch) = articles
                    .iter()
                    .find(|a| a.category == NewsCategory::PatchNotes)
                {
                    let hint = truncate_status("📌 CS2: ", &patch.title);
                    metrics.update_presence(|p| p.cs2_patch = Some(hint));
                }
            }

            for &guild_id in guilds.keys() {
                if let Err(e) = publisher
                    .deliver_news_for_guild(
                        store,
                        interactions,
                        delivery_gate,
                        guild_id,
                        &articles,
                        false,
                    )
                    .await
                {
                    error!("Ошибка публикации новости CS2 для {guild_id}: {e}");
                }
            }
            false
        }
        Err(e) => {
            warn!("Не удалось получить новости CS2: {e}");
            true
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn poll_dota2(
    publisher: &DiscordPublisher<'_>,
    cfg: &Config,
    dota2: &Dota2Client,
    store: &StateStore,
    interactions: &InteractionStore,
    delivery_gate: &NewsDeliveryGate,
    metrics: &BotMetrics,
    public_snapshot: &PublicSnapshot,
    guilds: &HashMap<GuildId, GuildSettings>,
) -> bool {
    if let Ok(ver) = dota2.fetch_live_version().await {
        metrics.update_presence(|p| {
            p.dota2_patch = Some(format!("📌 Dota 2: build {ver}"));
        });
    }

    match dota2.fetch_latest_news(cfg.news_fetch_limit).await {
        Ok(articles) => {
            public_snapshot.set_news(Game::Dota2, &articles);
            if let Some(first) = articles.first() {
                let hint = truncate_status("🛡️ Dota 2: ", &first.title);
                metrics.update_presence(|p| p.dota2_latest = Some(hint));
            }
            if metrics
                .presence
                .read()
                .map(|p| p.dota2_patch.is_none())
                .unwrap_or(false)
            {
                if let Some(patch) = articles
                    .iter()
                    .find(|a| a.category == NewsCategory::PatchNotes)
                {
                    let hint = truncate_status("📌 Dota 2: ", &patch.title);
                    metrics.update_presence(|p| p.dota2_patch = Some(hint));
                }
            }

            for &guild_id in guilds.keys() {
                if let Err(e) = publisher
                    .deliver_news_for_guild(
                        store,
                        interactions,
                        delivery_gate,
                        guild_id,
                        &articles,
                        false,
                    )
                    .await
                {
                    error!("Ошибка публикации новости Dota 2 для {guild_id}: {e}");
                }
            }
            false
        }
        Err(e) => {
            warn!("Не удалось получить новости Dota 2: {e}");
            true
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn poll_valorant(
    publisher: &DiscordPublisher<'_>,
    cfg: &Config,
    riot: &RiotClient,
    store: &StateStore,
    interactions: &InteractionStore,
    delivery_gate: &NewsDeliveryGate,
    metrics: &BotMetrics,
    public_snapshot: &PublicSnapshot,
    guilds: &HashMap<GuildId, GuildSettings>,
) -> bool {
    let mut had_errors = false;
    let mut news_by_locale = HashMap::new();

    for locale in BotLocale::ALL {
        match riot
            .fetch_latest_valorant_news_for_locale(locale, cfg.news_fetch_limit)
            .await
        {
            Ok(articles) => {
                public_snapshot.set_valorant_news_for_locale(locale, &articles);
                if locale == BotLocale::En {
                    if let Some(first) = articles.first() {
                        let hint = truncate_status("🎯 VALORANT: ", &first.title);
                        metrics.update_presence(|p| p.valorant_latest = Some(hint));
                    }
                    if let Some(patch_ver) = articles
                        .iter()
                        .filter(|a| a.category == NewsCategory::PatchNotes)
                        .find_map(|a| extract_valorant_patch_number(&a.title, &a.url))
                    {
                        metrics.update_presence(|p| {
                            p.valorant_patch = Some(format!("📌 VALORANT: Patch {patch_ver}"));
                        });
                    }
                }
                news_by_locale.insert(locale, articles);
            }
            Err(e) => {
                had_errors = true;
                warn!(
                    "Не удалось спарсить новости VALORANT ({}): {e}",
                    locale.riot_news_locale()
                );
            }
        }
    }

    for &guild_id in guilds.keys() {
        let locale = store.guild_locale(guild_id).await;
        let Some(articles) = news_by_locale.get(&locale) else {
            continue;
        };
        if let Err(e) = publisher
            .deliver_news_for_guild(
                store,
                interactions,
                delivery_gate,
                guild_id,
                articles,
                false,
            )
            .await
        {
            error!("Ошибка публикации новости VALORANT для {guild_id}: {e}");
        }
    }

    had_errors
}

#[allow(clippy::too_many_arguments)]
async fn poll_overwatch(
    publisher: &DiscordPublisher<'_>,
    cfg: &Config,
    overwatch: &OverwatchClient,
    store: &StateStore,
    interactions: &InteractionStore,
    delivery_gate: &NewsDeliveryGate,
    metrics: &BotMetrics,
    public_snapshot: &PublicSnapshot,
    guilds: &HashMap<GuildId, GuildSettings>,
) -> bool {
    let mut had_errors = false;
    let mut news_by_locale = HashMap::new();

    for locale in BotLocale::ALL {
        match overwatch
            .fetch_latest_news_for_locale(locale, cfg.news_fetch_limit)
            .await
        {
            Ok(articles) => {
                public_snapshot.set_overwatch_news_for_locale(locale, &articles);
                if locale == BotLocale::En {
                    if let Some(first) = articles.first() {
                        let hint = truncate_status("🧡 Overwatch 2: ", &first.title);
                        metrics.update_presence(|p| p.overwatch_latest = Some(hint));
                    }
                }
                news_by_locale.insert(locale, articles);
            }
            Err(e) => {
                had_errors = true;
                warn!(
                    "Не удалось получить новости Overwatch 2 ({}): {e}",
                    locale.riot_news_locale()
                );
            }
        }
    }

    for &guild_id in guilds.keys() {
        let locale = store.guild_locale(guild_id).await;
        let Some(articles) = news_by_locale.get(&locale) else {
            continue;
        };
        if let Err(e) = publisher
            .deliver_news_for_guild(
                store,
                interactions,
                delivery_gate,
                guild_id,
                articles,
                false,
            )
            .await
        {
            error!("Ошибка публикации новости Overwatch 2 для {guild_id}: {e}");
        }
    }

    had_errors
}
