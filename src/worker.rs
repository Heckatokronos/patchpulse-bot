use crate::config::Config;
use crate::discord::interactions::InteractionStore;
use crate::discord::publisher::DiscordPublisher;
use crate::error::BotError;
use crate::models::{BotMetrics, NewsCategory};
use crate::providers::cs2::Cs2Client;
use crate::providers::deadlock::DeadlockClient;
use crate::providers::riot::RiotClient;
use crate::storage::{GuildSettings, LolNewsFilter, StateStore};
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
    store: Arc<StateStore>,
    interactions: Arc<InteractionStore>,
    metrics: Arc<BotMetrics>,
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

        info!("PatchPulse: запуск плановой проверки LoL, Deadlock и CS2");

        let (lol_err, dl_err, cs2_err) = tokio::join!(
            poll_lol(&publisher, &cfg, &riot, &store, &interactions, &metrics, &guilds),
            poll_deadlock(&publisher, &cfg, &deadlock, &store, &interactions, &metrics, &guilds),
            poll_cs2(&publisher, &cfg, &cs2, &store, &interactions, &metrics, &guilds),
        );

        metrics.record_poll_success();
        if lol_err || dl_err || cs2_err {
            metrics.record_poll_error();
        }
    }
}

async fn poll_lol(
    publisher: &DiscordPublisher<'_>,
    cfg: &Config,
    riot: &RiotClient,
    store: &StateStore,
    interactions: &InteractionStore,
    metrics: &BotMetrics,
    guilds: &HashMap<GuildId, GuildSettings>,
) -> bool {
    let mut had_errors = false;

    if let Ok(ver) = riot.fetch_live_patch_version().await {
        metrics.update_presence(|p| {
            p.lol_patch = Some(format!("📌 LoL: Патч {ver}"));
        });
    }

    match riot.fetch_status().await {
        Ok(alerts) => {
            let status_line = if alerts.is_empty() {
                "✅ LoL: серверы в норме".to_string()
            } else {
                format!("⚠️ LoL: активных инцидентов ({})", alerts.len())
            };
            metrics.update_presence(|p| p.lol_status = Some(status_line));

            for alert in alerts {
                for (guild_id, settings) in guilds {
                    let Some(ch) = settings.lol_channel else {
                        continue;
                    };
                    if store.is_incident_seen(*guild_id, &alert.unique_key).await {
                        continue;
                    }
                    if let Err(e) = publisher.publish_status(ch, &alert).await {
                        error!("Ошибка публикации статуса LoL для {guild_id}: {e}");
                    } else {
                        let _ = store
                            .mark_incident_seen(*guild_id, alert.unique_key.clone())
                            .await;
                    }
                }
            }
        }
        Err(BotError::RiotUnauthorized { status }) => {
            had_errors = true;
            handle_riot_unauthorized(publisher, metrics, guilds, status).await;
        }
        Err(e) => {
            had_errors = true;
            warn!("Не удалось получить статус серверов LoL: {e}");
        }
    }

    match riot.fetch_upcoming_clash().await {
        Ok(events) => {
            metrics.riot_key_invalid.store(false, Ordering::Relaxed);
            metrics.riot_alert_sent.store(false, Ordering::Relaxed);

            let now = Utc::now();
            let next_clash = events.iter().find(|e| e.start_time > now);
            metrics.update_presence(|p| {
                p.clash_status = next_clash.map(|ev| {
                    let diff = ev.start_time - now;
                    if diff.num_days() > 0 {
                        format!("🏆 Clash через {}д {}ч", diff.num_days(), diff.num_hours() % 24)
                    } else if diff.num_hours() > 0 {
                        format!("🏆 Clash через {}ч {}м", diff.num_hours(), diff.num_minutes() % 60)
                    } else {
                        format!("⚔️ Clash через {} мин!", diff.num_minutes().max(1))
                    }
                });
            });

            for event in events {
                let until_start = event.start_time - now;
                let should_remind = until_start > Duration::zero()
                    && until_start <= Duration::minutes(cfg.clash_remind_mins);

                for (guild_id, settings) in guilds {
                    if settings.clash_voice_channel.is_none() && settings.lol_channel.is_none() {
                        continue;
                    }

                    if !store.is_clash_seen(*guild_id, event.phase_id).await {
                        if let Err(e) = publisher.publish_clash(*guild_id, settings, &event).await {
                            error!("Ошибка публикации Clash для {guild_id}: {e}");
                        } else {
                            info!(
                                "Опубликован анонс {} на сервере {guild_id}",
                                event.cup_title
                            );
                            let _ = store.mark_clash_seen(*guild_id, event.phase_id).await;
                        }
                    }

                    if should_remind
                        && settings.lol_channel.is_some()
                        && !store.is_clash_reminded(*guild_id, event.phase_id).await
                    {
                        if let Err(e) = publisher.publish_clash_reminder(settings, &event).await {
                            error!("Ошибка отправки напоминания Clash для {guild_id}: {e}");
                        } else {
                            let _ = store.mark_clash_reminded(*guild_id, event.phase_id).await;
                        }
                    }
                }
            }
        }
        Err(BotError::RiotUnauthorized { status }) => {
            had_errors = true;
            handle_riot_unauthorized(publisher, metrics, guilds, status).await;
        }
        Err(e) => {
            had_errors = true;
            warn!("Не удалось получить расписание Clash: {e}");
        }
    }

    match riot.fetch_latest_news(cfg.news_fetch_limit).await {
        Ok(articles) => {
            if let Some(first) = articles.first() {
                let hint = truncate_status("📘 LoL: ", &first.title);
                metrics.update_presence(|p| p.lol_latest = Some(hint));
            }

            for article in articles.into_iter().rev() {
                for (guild_id, settings) in guilds {
                    if settings.lol_channel.is_none() {
                        continue;
                    }
                    if settings.lol_news_filter == LolNewsFilter::PatchAndDevOnly
                        && !article.category.is_patch_or_dev()
                    {
                        continue;
                    }
                    if store.is_news_seen(*guild_id, &article.url).await {
                        continue;
                    }
                    if let Err(e) = publisher
                        .publish_news(settings, &article, interactions)
                        .await
                    {
                        error!("Ошибка публикации новости LoL для {guild_id}: {e}");
                    } else {
                        let _ = store.mark_news_seen(*guild_id, article.url.clone()).await;
                    }
                }
            }
        }
        Err(e) => {
            had_errors = true;
            warn!("Не удалось спарсить новости LoL: {e}");
        }
    }

    had_errors
}

async fn handle_riot_unauthorized(
    publisher: &DiscordPublisher<'_>,
    metrics: &BotMetrics,
    guilds: &HashMap<GuildId, GuildSettings>,
    status: u16,
) {
    metrics.riot_key_invalid.store(true, Ordering::Relaxed);
    error!("Riot API отклонил ключ (HTTP {status})");

    if !metrics.riot_alert_sent.swap(true, Ordering::Relaxed) {
        for settings in guilds.values() {
            if let Some(ch) = settings.lol_channel {
                let _ = publisher.publish_riot_key_alert(ch).await;
            }
        }
    }
}

async fn poll_deadlock(
    publisher: &DiscordPublisher<'_>,
    cfg: &Config,
    deadlock: &DeadlockClient,
    store: &StateStore,
    interactions: &InteractionStore,
    metrics: &BotMetrics,
    guilds: &HashMap<GuildId, GuildSettings>,
) -> bool {
    match deadlock.fetch_latest_news(cfg.news_fetch_limit).await {
        Ok(articles) => {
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

            for article in articles.into_iter().rev() {
                for (guild_id, settings) in guilds {
                    if settings.deadlock_channel.is_none() {
                        continue;
                    }
                    if store.is_news_seen(*guild_id, &article.url).await {
                        continue;
                    }
                    if let Err(e) = publisher
                        .publish_news(settings, &article, interactions)
                        .await
                    {
                        error!("Ошибка публикации новости Deadlock для {guild_id}: {e}");
                    } else {
                        let _ = store.mark_news_seen(*guild_id, article.url.clone()).await;
                    }
                }
            }
            false
        }
        Err(e) => {
            warn!("Не удалось получить новости Deadlock: {e}");
            true
        }
    }
}

async fn poll_cs2(
    publisher: &DiscordPublisher<'_>,
    cfg: &Config,
    cs2: &Cs2Client,
    store: &StateStore,
    interactions: &InteractionStore,
    metrics: &BotMetrics,
    guilds: &HashMap<GuildId, GuildSettings>,
) -> bool {
    if let Ok(ver) = cs2.fetch_live_version().await {
        metrics.update_presence(|p| {
            p.cs2_patch = Some(format!("📌 CS2: билд {ver}"));
        });
    }

    match cs2.fetch_latest_news(cfg.news_fetch_limit).await {
        Ok(articles) => {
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

            for article in articles.into_iter().rev() {
                for (guild_id, settings) in guilds {
                    if settings.cs2_channel.is_none() {
                        continue;
                    }
                    if store.is_news_seen(*guild_id, &article.url).await {
                        continue;
                    }
                    if let Err(e) = publisher
                        .publish_news(settings, &article, interactions)
                        .await
                    {
                        error!("Ошибка публикации новости CS2 для {guild_id}: {e}");
                    } else {
                        let _ = store.mark_news_seen(*guild_id, article.url.clone()).await;
                    }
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
