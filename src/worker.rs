use crate::config::Config;
use crate::discord::publisher::DiscordPublisher;
use crate::providers::deadlock::DeadlockClient;
use crate::providers::riot::RiotClient;
use crate::storage::{LolNewsFilter, StateStore};
use chrono::{Duration, Utc};
use serenity::all::Http;
use std::sync::Arc;
use tokio::time::{interval, Duration as TokioDuration};
use tracing::{error, info, warn};

pub async fn run_background_poller(
    http: Arc<Http>,
    cfg: Arc<Config>,
    riot: Arc<RiotClient>,
    deadlock: Arc<DeadlockClient>,
    store: Arc<StateStore>,
) {
    let mut ticker = interval(TokioDuration::from_secs(cfg.poll_interval_secs));
    let publisher = DiscordPublisher::new(&http);

    loop {
        ticker.tick().await;
        let guilds = store.all_guild_settings().await;
        if guilds.is_empty() {
            info!("PatchPulse: нет настроенных серверов (выполните /setup в Discord)");
            continue;
        }

        info!("PatchPulse: запуск плановой проверки LoL и Deadlock");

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
            Err(e) => warn!("Не удалось получить статус серверов LoL: {e}"),
        }

        // 2. Расписание Clash + напоминание за 30 минут до старта (per-guild)
        match riot.fetch_upcoming_clash().await {
            Ok(events) => {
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
            Err(e) => warn!("Не удалось получить расписание Clash: {e}"),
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
                        if let Err(e) = publisher.publish_news(settings, &article).await {
                            error!("Ошибка публикации новости LoL для {guild_id}: {e}");
                        } else {
                            let _ = store.mark_news_seen(*guild_id, article.url.clone()).await;
                        }
                    }
                }
            }
            Err(e) => warn!("Не удалось спарсить новости LoL: {e}"),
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
                        if let Err(e) = publisher.publish_news(settings, &article).await {
                            error!("Ошибка публикации новости Deadlock для {guild_id}: {e}");
                        } else {
                            let _ = store.mark_news_seen(*guild_id, article.url.clone()).await;
                        }
                    }
                }
            }
            Err(e) => warn!("Не удалось получить новости Deadlock: {e}"),
        }
    }
}
