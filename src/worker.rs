use crate::config::Config;
use crate::discord::publisher::DiscordPublisher;
use crate::providers::deadlock::DeadlockClient;
use crate::providers::riot::RiotClient;
use crate::storage::StateStore;
use serenity::all::Http;
use std::sync::Arc;
use tokio::time::{interval, Duration};
use tracing::{error, info, warn};

pub async fn run_background_poller(
    http: Arc<Http>,
    cfg: Arc<Config>,
    riot: Arc<RiotClient>,
    deadlock: Arc<DeadlockClient>,
    store: Arc<StateStore>,
) {
    let mut ticker = interval(Duration::from_secs(cfg.poll_interval_secs));
    let publisher = DiscordPublisher::new(&http);

    loop {
        ticker.tick().await;
        let guilds = store.all_guild_settings().await;
        if guilds.is_empty() {
            info!("PatchPulse: нет настроенных серверов (выполните /setup в Discord)");
            continue;
        }

        info!("PatchPulse: запуск плановой проверки LoL и Deadlock");

        // 1. Статус серверов LoL
        match riot.fetch_status().await {
            Ok(alerts) => {
                for alert in alerts {
                    if store.is_incident_seen(&alert.unique_key).await {
                        continue;
                    }
                    let mut delivered = false;
                    for settings in guilds.values() {
                        if let Some(ch) = settings.lol_channel {
                            if let Err(e) = publisher.publish_status(ch, &alert).await {
                                error!("Ошибка публикации статуса LoL: {e}");
                            } else {
                                delivered = true;
                            }
                        }
                    }
                    if delivered {
                        let _ = store.mark_incident_seen(alert.unique_key).await;
                    }
                }
            }
            Err(e) => warn!("Не удалось получить статус серверов LoL: {e}"),
        }

        // 2. Расписание Clash
        match riot.fetch_upcoming_clash().await {
            Ok(events) => {
                for event in events {
                    if store.is_clash_seen(event.phase_id).await {
                        continue;
                    }
                    let mut delivered = false;
                    for (guild_id, settings) in &guilds {
                        if settings.clash_voice_channel.is_some() || settings.lol_channel.is_some() {
                            if let Err(e) = publisher.publish_clash(*guild_id, settings, &event).await {
                                error!("Ошибка публикации Clash для {guild_id}: {e}");
                            } else {
                                info!("Опубликован анонс {} на сервере {guild_id}", event.cup_title);
                                delivered = true;
                            }
                        }
                    }
                    if delivered {
                        let _ = store.mark_clash_seen(event.phase_id).await;
                    }
                }
            }
            Err(e) => warn!("Не удалось получить расписание Clash: {e}"),
        }

        // 3. Новости LoL (раздельно по серверам)
        match riot.fetch_latest_news(5).await {
            Ok(articles) => {
                for article in articles.into_iter().rev() {
                    for (guild_id, settings) in &guilds {
                        if settings.lol_channel.is_none() {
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

        // 4. Новости и патчноуты Deadlock (раздельно по серверам)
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
