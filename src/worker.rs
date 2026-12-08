use crate::config::Config;
use crate::discord::interactions::InteractionStore;
use crate::discord::publisher::DiscordPublisher;
use crate::error::BotError;
use crate::models::BotMetrics;
use crate::providers::cs2::Cs2Client;
use crate::providers::deadlock::DeadlockClient;
use crate::providers::riot::RiotClient;
use crate::storage::{LolNewsFilter, StateStore};
use chrono::{Duration, Utc};
use serenity::all::Http;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tokio::sync::watch;
use tokio::time::{interval, Duration as TokioDuration};
use tracing::{error, info, warn};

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
    let mut ticker = interval(TokioDuration::from_secs(cfg.poll_interval_secs));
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
        if guilds.is_empty() {
            info!("PatchPulse: нет настроенных серверов (выполните /setup в Discord)");
            continue;
        }

        info!("PatchPulse: запуск плановой проверки LoL, Deadlock и CS2");
        let mut had_errors = false;

        // 1. Статус серверов LoL (per-guild)
        match riot.fetch_status().await {
            Ok(alerts) => {
                for alert in alerts {
                    for (guild_id, settings) in &guilds {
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
            Err(e) => {
                had_errors = true;
                warn!("Не удалось получить статус серверов LoL: {e}");
            }
        }

        // 2. Расписание Clash + напоминание за 30 минут + детект протухшего Riot API Key
        match riot.fetch_upcoming_clash().await {
            Ok(events) => {
                metrics.riot_key_invalid.store(false, Ordering::Relaxed);
                metrics.riot_alert_sent.store(false, Ordering::Relaxed);

                let now = Utc::now();
                for event in events {
                    let until_start = event.start_time - now;
                    let should_remind =
                        until_start > Duration::zero() && until_start <= Duration::minutes(35);

                    for (guild_id, settings) in &guilds {
                        if settings.clash_voice_channel.is_none()
                            && settings.lol_channel.is_none()
                        {
                            continue;
                        }

                        if !store.is_clash_seen(*guild_id, event.phase_id).await {
                            if let Err(e) =
                                publisher.publish_clash(*guild_id, settings, &event).await
                            {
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
                            if let Err(e) =
                                publisher.publish_clash_reminder(settings, &event).await
                            {
                                error!(
                                    "Ошибка отправки напоминания Clash для {guild_id}: {e}"
                                );
                            } else {
                                let _ = store
                                    .mark_clash_reminded(*guild_id, event.phase_id)
                                    .await;
                            }
                        }
                    }
                }
            }
            Err(BotError::RiotUnauthorized { status }) => {
                had_errors = true;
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
            Err(e) => {
                had_errors = true;
                warn!("Не удалось получить расписание Clash: {e}");
            }
        }

        // 3. Новости LoL (per-guild + фильтр категорий)
        match riot.fetch_latest_news(5).await {
            Ok(articles) => {
                for article in articles.into_iter().rev() {
                    for (guild_id, settings) in &guilds {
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
                            .publish_news(settings, &article, &interactions)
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

        // 4. Новости и патчноуты Deadlock (per-guild)
        match deadlock.fetch_latest_news(5).await {
            Ok(articles) => {
                for article in articles.into_iter().rev() {
                    for (guild_id, settings) in &guilds {
                        if settings.deadlock_channel.is_none() {
                            continue;
                        }
                        if store.is_news_seen(*guild_id, &article.url).await {
                            continue;
                        }
                        if let Err(e) = publisher
                            .publish_news(settings, &article, &interactions)
                            .await
                        {
                            error!("Ошибка публикации новости Deadlock для {guild_id}: {e}");
                        } else {
                            let _ = store.mark_news_seen(*guild_id, article.url.clone()).await;
                        }
                    }
                }
            }
            Err(e) => {
                had_errors = true;
                warn!("Не удалось получить новости Deadlock: {e}");
            }
        }

        // 5. Новости и патчноуты Counter-Strike 2 (per-guild)
        if guilds.values().any(|g| g.cs2_channel.is_some()) {
            match cs2.fetch_latest_news(5).await {
                Ok(articles) => {
                    for article in articles.into_iter().rev() {
                        for (guild_id, settings) in &guilds {
                            if settings.cs2_channel.is_none() {
                                continue;
                            }
                            if store.is_news_seen(*guild_id, &article.url).await {
                                continue;
                            }
                            if let Err(e) = publisher
                                .publish_news(settings, &article, &interactions)
                                .await
                            {
                                error!("Ошибка публикации новости CS2 для {guild_id}: {e}");
                            } else {
                                let _ = store.mark_news_seen(*guild_id, article.url.clone()).await;
                            }
                        }
                    }
                }
                Err(e) => {
                    had_errors = true;
                    warn!("Не удалось получить новости CS2: {e}");
                }
            }
        }

        metrics.record_poll_success();
        if had_errors {
            metrics.record_poll_error();
        }
    }
}
