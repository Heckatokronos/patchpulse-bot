use crate::api::PublicSnapshot;
use crate::config::Config;
use crate::discord::interactions::InteractionStore;
use crate::discord::publisher::{DiscordPublisher, NewsDeliveryGate};
use crate::error::BotError;
use crate::models::{BotMetrics, Game, NewsArticle, NewsCategory};
use crate::providers::NewsProviders;
use crate::providers::riot::news::{extract_lol_patch_number, extract_valorant_patch_number};
use crate::providers::riot::profile::{LolRegion, parse_riot_id};
use crate::storage::{BotLocale, GuildSettings, StateStore};
use chrono::{Duration, Utc};
use serenity::all::{GuildId, Http};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tokio::sync::watch;
use tokio::time::{Duration as TokioDuration, MissedTickBehavior, interval};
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

struct PollContext<'a> {
    publisher: &'a DiscordPublisher<'a>,
    cfg: &'a Config,
    providers: &'a NewsProviders,
    store: &'a StateStore,
    interactions: &'a InteractionStore,
    delivery_gate: &'a NewsDeliveryGate,
    metrics: &'a BotMetrics,
    public_snapshot: &'a PublicSnapshot,
    guilds: &'a HashMap<GuildId, GuildSettings>,
    shutdown_rx: &'a watch::Receiver<bool>,
}

impl<'a> PollContext<'a> {
    fn is_shutting_down(&self) -> bool {
        *self.shutdown_rx.borrow()
    }

    async fn deliver_to_guilds(&self, game: Game, articles: &[NewsArticle]) {
        let label = game.meta().short_name;
        for &guild_id in self.guilds.keys() {
            if self.is_shutting_down() {
                break;
            }
            if let Err(e) = self
                .publisher
                .deliver_news_for_guild(
                    self.store,
                    self.interactions,
                    self.delivery_gate,
                    guild_id,
                    articles,
                    false,
                )
                .await
            {
                error!("Ошибка публикации новости {label} для {guild_id}: {e}");
            }
        }
    }

    async fn deliver_localized_to_guilds(
        &self,
        game: Game,
        news_by_locale: &HashMap<BotLocale, Vec<NewsArticle>>,
    ) {
        let label = game.meta().short_name;
        for &guild_id in self.guilds.keys() {
            if self.is_shutting_down() {
                break;
            }
            let locale = self.store.guild_locale(guild_id).await;
            let Some(articles) = news_by_locale.get(&locale) else {
                continue;
            };
            if let Err(e) = self
                .publisher
                .deliver_news_for_guild(
                    self.store,
                    self.interactions,
                    self.delivery_gate,
                    guild_id,
                    articles,
                    false,
                )
                .await
            {
                error!("Ошибка публикации новости {label} для {guild_id}: {e}");
            }
        }
    }

    fn update_latest_presence(&self, game: Game, articles: &[NewsArticle]) {
        if let Some(first) = articles.first() {
            let meta = game.meta();
            let prefix = format!("{} {}: ", meta.presence_emoji, meta.short_name);
            let hint = truncate_status(&prefix, &first.title);
            self.metrics.update_presence(|p| {
                p.latest.insert(game, hint);
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn run_background_poller(
    http: Arc<Http>,
    cfg: Arc<Config>,
    providers: Arc<NewsProviders>,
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

        let pctx = PollContext {
            publisher: &publisher,
            cfg: &cfg,
            providers: &providers,
            store: &store,
            interactions: &interactions,
            delivery_gate: &delivery_gate,
            metrics: &metrics,
            public_snapshot: &public_snapshot,
            guilds: &guilds,
            shutdown_rx: &shutdown_rx,
        };

        // Не прерываем активную транзакцию доставки через select!: завершаем текущую отправку
        // и запись state.json, а между серверами/фазами проверяем shutdown_rx.
        let (lol_err, val_err, ow_err, dl_err, cs2_err, dota2_err) = tokio::join!(
            poll_lol(&pctx),
            poll_valorant(&pctx),
            poll_overwatch(&pctx),
            poll_deadlock(&pctx),
            poll_steam_game(&pctx, Game::CounterStrike2),
            poll_steam_game(&pctx, Game::Dota2),
        );

        if *shutdown_rx.borrow() {
            info!("PatchPulse: фоновый поллер аккуратно завершён после сохранения состояния.");
            break;
        }

        metrics.record_poll_success();
        if lol_err || val_err || ow_err || dl_err || cs2_err || dota2_err {
            metrics.record_poll_error();
        }
    }
}

async fn poll_lol(pctx: &PollContext<'_>) -> bool {
    let mut had_errors = false;
    let mut any_riot_unauthorized = false;
    let riot = &pctx.providers.riot;

    match riot.fetch_status_for_locales(&BotLocale::ALL).await {
        Ok(alerts_by_locale) => {
            pctx.metrics.set_riot_status_auth(false);
            for (&loc, alerts) in &alerts_by_locale {
                pctx.public_snapshot.set_status_for_locale(loc, alerts);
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
            pctx.metrics
                .update_presence(|p| p.lol_status = Some(status_line));

            for &guild_id in pctx.guilds.keys() {
                if pctx.is_shutting_down() {
                    break;
                }
                let Some(settings) = pctx.store.guild_settings(guild_id).await else {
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
                    if pctx.is_shutting_down() {
                        break;
                    }
                    if pctx
                        .store
                        .is_incident_seen(guild_id, &alert.unique_key)
                        .await
                    {
                        continue;
                    }
                    if let Err(e) = pctx.publisher.publish_status(ch, alert, locale).await {
                        error!("Ошибка публикации статуса LoL для {guild_id}: {e}");
                    } else if let Err(e) = pctx
                        .store
                        .mark_incident_seen(guild_id, alert.unique_key.clone())
                        .await
                    {
                        pctx.store
                            .record_unflushed_incident(guild_id, alert.unique_key.clone())
                            .await;
                        error!("Не удалось сохранить отметку инцидента LoL для {guild_id}: {e}");
                    }
                }
            }
        }
        Err(BotError::RiotUnauthorized { status }) => {
            had_errors = true;
            any_riot_unauthorized = true;
            pctx.metrics.set_riot_status_auth(true);
            error!("Riot API отклонил ключ на /lol/status (HTTP {status})");
        }
        Err(e) => {
            had_errors = true;
            warn!("Не удалось получить статус серверов LoL: {e}");
        }
    }

    if pctx.is_shutting_down() {
        return had_errors;
    }

    match riot.fetch_clash_schedule().await {
        Ok(entries) => {
            pctx.metrics.set_riot_clash_auth(false);

            let now = Utc::now();
            let active_events: Vec<_> = entries
                .iter()
                .filter(|e| !e.cancelled && e.event.start_time > now)
                .map(|e| e.event.clone())
                .collect();
            pctx.public_snapshot.set_clash(&active_events);

            let next_clash = entries
                .iter()
                .find(|e| !e.cancelled && e.event.start_time > now);
            pctx.metrics.update_presence(|p| {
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
                if pctx.is_shutting_down() {
                    break;
                }
                let event = entry.event;
                let until_start = event.start_time - now;
                let should_remind = !entry.cancelled
                    && until_start > Duration::zero()
                    && until_start <= Duration::minutes(pctx.cfg.clash_remind_mins);

                for &guild_id in pctx.guilds.keys() {
                    if pctx.is_shutting_down() {
                        break;
                    }
                    let Some(settings) = pctx.store.guild_settings(guild_id).await else {
                        continue;
                    };
                    if settings.clash_voice_channel.is_none() && settings.clash_channel.is_none() {
                        continue;
                    }

                    if entry.cancelled {
                        pctx.publisher
                            .cancel_clash_phase(guild_id, pctx.store, &event)
                            .await;
                        continue;
                    }

                    if let Err(e) = pctx
                        .publisher
                        .publish_clash_idempotent(guild_id, &settings, pctx.store, &event)
                        .await
                    {
                        error!("Ошибка публикации Clash для {guild_id}: {e}");
                    }

                    if should_remind
                        && settings.clash_channel.is_some()
                        && !pctx.store.is_clash_reminded(guild_id, event.phase_id).await
                    {
                        if let Err(e) = pctx
                            .publisher
                            .publish_clash_reminder(&settings, &event)
                            .await
                        {
                            error!("Ошибка отправки напоминания Clash для {guild_id}: {e}");
                        } else if let Err(e) = pctx
                            .store
                            .mark_clash_reminded(guild_id, event.phase_id)
                            .await
                        {
                            pctx.store
                                .record_unflushed_clash_reminded(guild_id, event.phase_id)
                                .await;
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
            pctx.metrics.set_riot_clash_auth(true);
            error!("Riot API отклонил ключ на /lol/clash (HTTP {status})");
        }
        Err(e) => {
            had_errors = true;
            warn!("Не удалось получить расписание Clash: {e}");
        }
    }

    if any_riot_unauthorized && !pctx.metrics.riot_alert_sent.load(Ordering::Relaxed) {
        let mut delivered = false;
        for &guild_id in pctx.guilds.keys() {
            if let Some(settings) = pctx.store.guild_settings(guild_id).await
                && let Some(ch) = settings.lol_channel.or(settings.clash_channel)
                && pctx
                    .publisher
                    .publish_riot_key_alert(ch, settings.locale)
                    .await
                    .is_ok()
            {
                delivered = true;
            }
        }
        if delivered {
            pctx.metrics.riot_alert_sent.store(true, Ordering::Relaxed);
        }
    }

    let mut found_official_patch = false;
    let mut news_by_locale = HashMap::new();
    for locale in BotLocale::ALL {
        if pctx.is_shutting_down() {
            return had_errors;
        }
        match riot
            .fetch_latest_news_for_locale(locale, pctx.cfg.news_fetch_limit)
            .await
        {
            Ok(articles) => {
                pctx.public_snapshot
                    .set_news_for_locale(locale, Game::LeagueOfLegends, &articles);
                if locale == BotLocale::En {
                    pctx.update_latest_presence(Game::LeagueOfLegends, &articles);
                    if let Some(patch_ver) = articles
                        .iter()
                        .filter(|a| a.category == NewsCategory::PatchNotes)
                        .find_map(|a| extract_lol_patch_number(&a.title, &a.url))
                    {
                        found_official_patch = true;
                        pctx.metrics.update_presence(|p| {
                            p.patches.insert(
                                Game::LeagueOfLegends,
                                format!("📌 LoL: Patch {patch_ver}"),
                            );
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

    pctx.deliver_localized_to_guilds(Game::LeagueOfLegends, &news_by_locale)
        .await;

    if !pctx.is_shutting_down()
        && !found_official_patch
        && pctx
            .metrics
            .presence
            .read()
            .map(|p| !p.patches.contains_key(&Game::LeagueOfLegends))
            .unwrap_or(false)
        && let Ok(ver) = riot.fetch_live_patch_version().await
    {
        pctx.metrics.update_presence(|p| {
            p.patches
                .insert(Game::LeagueOfLegends, format!("📌 LoL: Data Dragon {ver}"));
        });
    }

    // Ротацию и демо-профиль для веб-снимка опрашиваем только при включённом Web API
    let web_api_enabled = pctx.cfg.web_api_token.is_some();

    if web_api_enabled
        && !pctx.is_shutting_down()
        && !any_riot_unauthorized
        && pctx.public_snapshot.rotation_is_stale(1800)
        && let Ok(rotations) = riot
            .fetch_champion_rotation_for_locales(&BotLocale::ALL)
            .await
    {
        for (loc, rot) in rotations {
            pctx.public_snapshot.set_rotation_for_locale(loc, &rot);
        }
    }

    if web_api_enabled
        && !pctx.is_shutting_down()
        && !any_riot_unauthorized
        && pctx.public_snapshot.profile_is_stale(1800)
        && let Some(raw_id) = pctx.cfg.web_demo_lol_profile.as_deref()
        && let Ok((name, tag)) = parse_riot_id(raw_id)
    {
        let region = pctx
            .cfg
            .web_demo_lol_region
            .as_deref()
            .and_then(LolRegion::from_code)
            .unwrap_or_else(|| riot.default_region());
        match riot
            .fetch_lol_profile_for_locales(&name, &tag, region, &BotLocale::ALL)
            .await
        {
            Ok(profiles) => {
                for (loc, prof) in profiles {
                    pctx.public_snapshot
                        .set_featured_profile_for_locale(loc, &prof);
                }
            }
            Err(e) => {
                warn!("Не удалось обновить демо-профиль LoL ({name}#{tag}): {e}");
            }
        }
    }

    had_errors
}

async fn poll_valorant(pctx: &PollContext<'_>) -> bool {
    let mut had_errors = false;
    let mut news_by_locale = HashMap::new();

    for locale in BotLocale::ALL {
        if pctx.is_shutting_down() {
            return had_errors;
        }
        match pctx
            .providers
            .riot
            .fetch_latest_valorant_news_for_locale(locale, pctx.cfg.news_fetch_limit)
            .await
        {
            Ok(articles) => {
                pctx.public_snapshot
                    .set_news_for_locale(locale, Game::Valorant, &articles);
                if locale == BotLocale::En {
                    pctx.update_latest_presence(Game::Valorant, &articles);
                    if let Some(patch_ver) = articles
                        .iter()
                        .filter(|a| a.category == NewsCategory::PatchNotes)
                        .find_map(|a| extract_valorant_patch_number(&a.title, &a.url))
                    {
                        pctx.metrics.update_presence(|p| {
                            p.patches
                                .insert(Game::Valorant, format!("📌 VALORANT: Patch {patch_ver}"));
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

    pctx.deliver_localized_to_guilds(Game::Valorant, &news_by_locale)
        .await;
    had_errors
}

async fn poll_overwatch(pctx: &PollContext<'_>) -> bool {
    let mut had_errors = false;
    let mut news_by_locale = HashMap::new();

    let fetched = pctx
        .providers
        .overwatch
        .fetch_latest_news_all_locales(pctx.cfg.news_fetch_limit)
        .await;

    for (locale, res) in fetched {
        match res {
            Ok(articles) => {
                pctx.public_snapshot
                    .set_news_for_locale(locale, Game::Overwatch2, &articles);
                if locale == BotLocale::En {
                    pctx.update_latest_presence(Game::Overwatch2, &articles);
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

    pctx.deliver_localized_to_guilds(Game::Overwatch2, &news_by_locale)
        .await;
    had_errors
}

async fn poll_deadlock(pctx: &PollContext<'_>) -> bool {
    match pctx
        .providers
        .deadlock
        .fetch_latest_news_detailed(pctx.cfg.news_fetch_limit)
        .await
    {
        Ok(report) => {
            pctx.metrics
                .record_deadlock_sources(report.rss_ok, report.steam_ok);
            let articles = report.articles;
            pctx.public_snapshot.set_news(Game::Deadlock, &articles);
            pctx.update_latest_presence(Game::Deadlock, &articles);

            if let Some(patch) = articles
                .iter()
                .find(|a| a.category == NewsCategory::PatchNotes)
            {
                let hint = truncate_status("📌 Deadlock: ", &patch.title);
                pctx.metrics.update_presence(|p| {
                    p.patches.insert(Game::Deadlock, hint);
                });
            }

            pctx.deliver_to_guilds(Game::Deadlock, &articles).await;
            !report.steam_ok
        }
        Err(e) => {
            pctx.metrics.record_deadlock_sources(false, false);
            warn!("Не удалось получить новости Deadlock: {e}");
            true
        }
    }
}

async fn poll_steam_game(pctx: &PollContext<'_>, game: Game) -> bool {
    let meta = game.meta();
    let Some(app_id) = meta.steam_app_id else {
        return false;
    };

    if let Ok(ver) = pctx.providers.steam.fetch_live_version(app_id).await {
        pctx.metrics.update_presence(|p| {
            p.patches
                .insert(game, format!("📌 {}: build {ver}", meta.short_name));
        });
    }

    match pctx
        .providers
        .steam
        .fetch_app_news(game, app_id, pctx.cfg.news_fetch_limit)
        .await
    {
        Ok(articles) => {
            pctx.public_snapshot.set_news(game, &articles);
            pctx.update_latest_presence(game, &articles);

            if pctx
                .metrics
                .presence
                .read()
                .map(|p| !p.patches.contains_key(&game))
                .unwrap_or(false)
                && let Some(patch) = articles
                    .iter()
                    .find(|a| a.category == NewsCategory::PatchNotes)
            {
                let prefix = format!("📌 {}: ", meta.short_name);
                let hint = truncate_status(&prefix, &patch.title);
                pctx.metrics.update_presence(|p| {
                    p.patches.insert(game, hint);
                });
            }

            pctx.deliver_to_guilds(game, &articles).await;
            false
        }
        Err(e) => {
            warn!("Не удалось получить новости {}: {e}", meta.short_name);
            true
        }
    }
}
