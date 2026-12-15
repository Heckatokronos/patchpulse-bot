use super::components_v2::{
    action_row, button_action, button_link, container, media_gallery, section,
    send_v2_channel_message, separator, text_display, V2ButtonStyle,
};
use super::interactions::{InteractionStore, READ_ARTICLE_PREFIX};
use crate::error::{BotError, Result};
use crate::models::{AlertSeverity, ClashPhaseEvent, Game, NewsArticle, NewsCategory, StatusAlert};
use crate::providers::text::{strip_trailing_ellipsis_line, truncate_with_ellipsis};
use crate::storage::{BotLocale, GuildSettings, LolNewsFilter, StateStore};
use chrono::{Duration, Utc};
use serenity::all::{
    AutoArchiveDuration, ChannelId, CreateScheduledEvent, CreateThread, EditScheduledEvent,
    GuildId, Http, RoleId, ScheduledEventId, ScheduledEventType, Timestamp,
};
use std::collections::HashSet;
use std::sync::{Arc, Mutex as StdMutex};
use tracing::{error, info, warn};

/// Защита от дублей при одновременной доставке одной новости из фонового поллера и `/news`.
#[derive(Default)]
pub struct NewsDeliveryGate {
    in_flight: Arc<StdMutex<HashSet<(GuildId, String)>>>,
}

pub struct NewsDeliveryPermit {
    in_flight: Arc<StdMutex<HashSet<(GuildId, String)>>>,
    key: (GuildId, String),
}

impl Drop for NewsDeliveryPermit {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.in_flight.lock() {
            guard.remove(&self.key);
        }
    }
}

impl NewsDeliveryGate {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn try_reserve(&self, guild_id: GuildId, url: &str) -> Option<NewsDeliveryPermit> {
        let key = (guild_id, url.to_string());
        let mut guard = self.in_flight.lock().ok()?;
        if guard.insert(key.clone()) {
            Some(NewsDeliveryPermit {
                in_flight: Arc::clone(&self.in_flight),
                key,
            })
        } else {
            None
        }
    }
}

pub struct DiscordPublisher<'a> {
    pub http: &'a Http,
}

impl<'a> DiscordPublisher<'a> {
    pub fn new(http: &'a Http) -> Self {
        Self { http }
    }

    pub async fn publish_status(
        &self,
        channel: ChannelId,
        alert: &StatusAlert,
        locale: BotLocale,
    ) -> Result<()> {
        let (badge, color) = match (locale, &alert.severity) {
            (BotLocale::Ru, AlertSeverity::Incident) => ("🔴 Инцидент", 0xED4245),
            (BotLocale::Ru, AlertSeverity::Maintenance) => ("🛠️ Техработы", 0xFEE75C),
            (BotLocale::En, AlertSeverity::Incident) => ("🔴 Incident", 0xED4245),
            (BotLocale::En, AlertSeverity::Maintenance) => ("🛠️ Maintenance", 0xFEE75C),
        };
        let now_unix = Utc::now().timestamp();
        let title = truncate_with_ellipsis(&alert.title, 200);
        let desc = if alert.description.trim().is_empty() {
            match locale {
                BotLocale::Ru => "Подробности доступны на странице статуса Riot Games.".to_string(),
                BotLocale::En => "Details are available on the Riot Games status page.".to_string(),
            }
        } else {
            truncate_with_ellipsis(&alert.description, 3000)
        };
        let status_btn = match locale {
            BotLocale::Ru => "Статус Riot",
            BotLocale::En => "Riot Status",
        };
        let footer = match locale {
            BotLocale::Ru => format!("-# League of Legends • Статус серверов • <t:{now_unix}:R>"),
            BotLocale::En => format!("-# League of Legends • Server Status • <t:{now_unix}:R>"),
        };

        let header = if alert.status_url.starts_with("http://")
            || alert.status_url.starts_with("https://")
        {
            section(
                vec![text_display(format!(
                    "-# {badge} • League of Legends\n### {title}"
                ))],
                button_link(&alert.status_url, status_btn),
            )
        } else {
            text_display(format!("-# {badge} • League of Legends\n### {title}"))
        };

        let card = container(
            color,
            vec![
                header,
                separator(true, 1),
                text_display(desc),
                text_display(footer),
            ],
        );

        send_v2_channel_message(self.http, channel, vec![card], &[]).await?;
        Ok(())
    }

    pub async fn publish_riot_key_alert(
        &self,
        channel: ChannelId,
        locale: BotLocale,
    ) -> Result<()> {
        let now_unix = Utc::now().timestamp();
        let (head, body, foot) = match locale {
            BotLocale::Ru => (
                "-# Системное уведомление • PatchPulse\n### ⚠️ Истёк или отклоняется Riot API Key",
                "Riot API вернул ошибку **401/403 Forbidden**.\n\
                Проверка расписания Clash, статуса серверов и ротации чемпионов временно недоступна, пока ключ `RIOT_API_KEY` в `.env` на сервере не будет обновлён.",
                format!("-# Зафиксировано <t:{now_unix}:R>"),
            ),
            BotLocale::En => (
                "-# System Notice • PatchPulse\n### ⚠️ Riot API Key expired or rejected",
                "Riot API returned **401/403 Forbidden**.\n\
                Clash schedules, server status, and champion rotations are temporarily unavailable until `RIOT_API_KEY` is refreshed on the host.",
                format!("-# Detected <t:{now_unix}:R>"),
            ),
        };
        let card = container(
            0xED4245,
            vec![
                text_display(head),
                separator(true, 1),
                text_display(body),
                text_display(foot),
            ],
        );

        send_v2_channel_message(self.http, channel, vec![card], &[]).await?;
        Ok(())
    }

    fn format_clash_description(event: &ClashPhaseEvent, locale: BotLocale) -> String {
        let reg_unix = event.registration_time.timestamp();
        let start_unix = event.start_time.timestamp();
        match locale {
            BotLocale::Ru => format!(
                "Открыта регистрация на ближайший турнир Clash в League of Legends!\n\n\
                **Подтверждение составов:** <t:{reg_unix}:F> (<t:{reg_unix}:R>)\n\
                **Начало матчей:** <t:{start_unix}:F> (<t:{start_unix}:R>)"
            ),
            BotLocale::En => format!(
                "Registration is open for the upcoming League of Legends Clash tournament!\n\n\
                **Lock-in:** <t:{reg_unix}:F> (<t:{reg_unix}:R>)\n\
                **Matches start:** <t:{start_unix}:F> (<t:{start_unix}:R>)"
            ),
        }
    }

    fn clash_timestamps(event: &ClashPhaseEvent) -> Result<(Timestamp, Timestamp)> {
        let start_ts = Timestamp::from_unix_timestamp(event.start_time.timestamp())
            .map_err(|e| BotError::Parse(format!("Некорректный timestamp старта Clash: {e}")))?;
        let end_ts =
            Timestamp::from_unix_timestamp((event.start_time + Duration::hours(3)).timestamp())
                .map_err(|e| {
                    BotError::Parse(format!("Некорректный timestamp окончания Clash: {e}"))
                })?;
        Ok((start_ts, end_ts))
    }

    pub async fn create_clash_event(
        &self,
        guild_id: GuildId,
        voice_channel: ChannelId,
        event: &ClashPhaseEvent,
        locale: BotLocale,
    ) -> Result<ScheduledEventId> {
        let (start_ts, end_ts) = Self::clash_timestamps(event)?;
        let description = Self::format_clash_description(event, locale);
        let event_name = truncate_with_ellipsis(&event.cup_title, 100);
        let scheduled = CreateScheduledEvent::new(ScheduledEventType::Voice, event_name, start_ts)
            .end_time(end_ts)
            .channel_id(voice_channel)
            .description(truncate_with_ellipsis(&description, 1000));

        let created = guild_id
            .create_scheduled_event(self.http, scheduled)
            .await?;
        Ok(created.id)
    }

    pub async fn update_clash_event(
        &self,
        guild_id: GuildId,
        event_id: ScheduledEventId,
        event: &ClashPhaseEvent,
        locale: BotLocale,
    ) -> Result<()> {
        let (start_ts, end_ts) = Self::clash_timestamps(event)?;
        let description = Self::format_clash_description(event, locale);
        let edit = EditScheduledEvent::new()
            .name(truncate_with_ellipsis(&event.cup_title, 100))
            .start_time(start_ts)
            .end_time(end_ts)
            .description(truncate_with_ellipsis(&description, 1000));

        guild_id
            .edit_scheduled_event(self.http, event_id, edit)
            .await?;
        Ok(())
    }

    pub async fn delete_clash_event(
        &self,
        guild_id: GuildId,
        event_id: ScheduledEventId,
    ) -> Result<()> {
        guild_id.delete_scheduled_event(self.http, event_id).await?;
        Ok(())
    }

    pub async fn send_clash_announcement(
        &self,
        text_channel: ChannelId,
        clash_role: Option<RoleId>,
        event: &ClashPhaseEvent,
        locale: BotLocale,
    ) -> Result<()> {
        let description = Self::format_clash_description(event, locale);
        let title = truncate_with_ellipsis(&event.cup_title, 200);
        let (head, foot) = match locale {
            BotLocale::Ru => (
                format!("-# League of Legends • Турнир Clash\n## 🏆 {title}"),
                "-# Собрать команду по ролям: `/clash_lfg`",
            ),
            BotLocale::En => (
                format!("-# League of Legends • Clash Tournament\n## 🏆 {title}"),
                "-# Build a 5-stack by roles: `/clash_lfg`",
            ),
        };

        let card = container(
            0x0AC8B9,
            vec![
                text_display(head),
                separator(true, 1),
                text_display(description),
                text_display(foot),
            ],
        );

        let mut components = Vec::new();
        let mut allowed_roles = Vec::new();
        if let Some(role_id) = clash_role {
            components.push(text_display(format!("<@&{role_id}>")));
            allowed_roles.push(role_id);
        }
        components.push(card);

        send_v2_channel_message(self.http, text_channel, components, &allowed_roles).await?;
        Ok(())
    }

    /// Идемпотентная публикация Clash: отдельно сохраняет ID события и факт текстового анонса,
    /// поэтому при частичном сбое повторяется только недостающая операция, а при переносе событие обновляется.
    pub async fn publish_clash_idempotent(
        &self,
        guild_id: GuildId,
        settings: &GuildSettings,
        store: &StateStore,
        event: &ClashPhaseEvent,
    ) -> Result<()> {
        let mut state = store
            .clash_phase_state(guild_id, event.phase_id)
            .await
            .unwrap_or_default();
        let start_unix = event.start_time.timestamp();
        let mut first_err: Option<BotError> = None;

        let locale = settings.locale;
        if let Some(voice_channel) = settings.clash_voice_channel {
            match state.event_id {
                None => match self
                    .create_clash_event(guild_id, voice_channel, event, locale)
                    .await
                {
                    Ok(ev_id) => {
                        state.event_id = Some(ev_id);
                        state.start_time_unix = start_unix;
                        state.cup_title = event.cup_title.clone();
                        state.cancelled = false;
                        if let Err(e) = store
                            .update_clash_phase_state(guild_id, event.phase_id, |s| {
                                s.event_id = Some(ev_id);
                                s.start_time_unix = start_unix;
                                s.cup_title = event.cup_title.clone();
                                s.cancelled = false;
                            })
                            .await
                        {
                            store
                                .record_unflushed_clash_event(guild_id, event.phase_id, ev_id)
                                .await;
                            error!(
                                "Не удалось сохранить event_id Clash ({ev_id}) для {guild_id}: {e}"
                            );
                        }
                    }
                    Err(e) => {
                        error!("Ошибка создания события Clash для {guild_id}: {e}");
                        first_err = Some(e);
                    }
                },
                Some(ev_id)
                    if state.start_time_unix != 0 && state.start_time_unix != start_unix =>
                {
                    match self
                        .update_clash_event(guild_id, ev_id, event, locale)
                        .await
                    {
                        Ok(()) => {
                            info!(
                                "Обновлено время события Clash {} на сервере {guild_id}",
                                event.cup_title
                            );
                            if let Err(e) = store
                                .update_clash_phase_state(guild_id, event.phase_id, |s| {
                                    s.start_time_unix = start_unix;
                                    s.cup_title = event.cup_title.clone();
                                    s.cancelled = false;
                                })
                                .await
                            {
                                error!("Не удалось обновить время Clash в state.json для {guild_id}: {e}");
                            }
                        }
                        Err(e) => {
                            warn!(
                                "Не удалось обновить событие Clash ({ev_id}) для {guild_id}: {e}"
                            );
                        }
                    }
                }
                Some(_) => {}
            }
        }

        if let Some(text_channel) = settings.lol_channel {
            if !state.text_announced {
                match self
                    .send_clash_announcement(text_channel, settings.clash_role, event, locale)
                    .await
                {
                    Ok(()) => {
                        info!(
                            "Опубликован анонс {} на сервере {guild_id}",
                            event.cup_title
                        );
                        if let Err(e) = store
                            .update_clash_phase_state(guild_id, event.phase_id, |s| {
                                s.text_announced = true;
                                s.start_time_unix = start_unix;
                                s.cup_title = event.cup_title.clone();
                                s.cancelled = false;
                            })
                            .await
                        {
                            store
                                .record_unflushed_clash_announced(guild_id, event.phase_id)
                                .await;
                            error!("Не удалось отметить анонс Clash для {guild_id}: {e}");
                        }
                    }
                    Err(e) => {
                        error!("Ошибка отправки текстового анонса Clash для {guild_id}: {e}");
                        if first_err.is_none() {
                            first_err = Some(e);
                        }
                    }
                }
            }
        }

        if let Some(err) = first_err {
            return Err(err);
        }
        Ok(())
    }

    pub async fn cancel_clash_phase(
        &self,
        guild_id: GuildId,
        store: &StateStore,
        event: &ClashPhaseEvent,
    ) {
        let Some(state) = store.clash_phase_state(guild_id, event.phase_id).await else {
            return;
        };
        if state.cancelled {
            return;
        }
        if let Some(ev_id) = state.event_id {
            match self.delete_clash_event(guild_id, ev_id).await {
                Ok(()) => {
                    info!(
                        "Удалено отменённое событие Clash {} ({ev_id}) на сервере {guild_id}",
                        event.cup_title
                    );
                }
                Err(e) => {
                    warn!(
                        "Не удалось удалить отменённое событие Clash ({ev_id}) для {guild_id}: {e}"
                    );
                }
            }
        }
        if let Err(e) = store
            .update_clash_phase_state(guild_id, event.phase_id, |s| {
                s.event_id = None;
                s.cancelled = true;
            })
            .await
        {
            error!("Не удалось отметить отмену Clash для {guild_id}: {e}");
        }
    }

    pub async fn publish_clash(
        &self,
        guild_id: GuildId,
        settings: &GuildSettings,
        event: &ClashPhaseEvent,
    ) -> Result<()> {
        if let Some(voice_channel) = settings.clash_voice_channel {
            self.create_clash_event(guild_id, voice_channel, event, settings.locale)
                .await?;
        }
        if let Some(text_channel) = settings.lol_channel {
            self.send_clash_announcement(text_channel, settings.clash_role, event, settings.locale)
                .await?;
        }
        Ok(())
    }

    pub async fn publish_clash_reminder(
        &self,
        settings: &GuildSettings,
        event: &ClashPhaseEvent,
    ) -> Result<()> {
        let Some(text_channel) = settings.lol_channel else {
            return Ok(());
        };

        let start_unix = event.start_time.timestamp();
        let title = truncate_with_ellipsis(&event.cup_title, 200);
        let (head, body) = match settings.locale {
            BotLocale::Ru => (
                format!("-# League of Legends • Напоминание Clash\n## ⏰ Скоро старт: {title}"),
                format!(
                    "Не забудьте подтвердить составы и зайти в лобби!\n\
                    **Начало матчей:** <t:{start_unix}:F> (<t:{start_unix}:R>)"
                ),
            ),
            BotLocale::En => (
                format!("-# League of Legends • Clash Reminder\n## ⏰ Starting soon: {title}"),
                format!(
                    "Don't forget to lock in your roster and join the lobby!\n\
                    **Matches start:** <t:{start_unix}:F> (<t:{start_unix}:R>)"
                ),
            ),
        };
        let card = container(
            0xFEE75C,
            vec![text_display(head), separator(true, 1), text_display(body)],
        );

        let mut components = Vec::new();
        let mut allowed_roles = Vec::new();
        if let Some(role_id) = settings.clash_role {
            components.push(text_display(format!("<@&{role_id}>")));
            allowed_roles.push(role_id);
        }
        components.push(card);

        send_v2_channel_message(self.http, text_channel, components, &allowed_roles).await?;
        Ok(())
    }

    pub async fn publish_news(
        &self,
        settings: &GuildSettings,
        article: &NewsArticle,
        interactions: &InteractionStore,
    ) -> Result<()> {
        let (target_channel, color, game_label) = match article.game {
            Game::LeagueOfLegends => (settings.lol_channel, 0xC89B3C, "League of Legends"),
            Game::Deadlock => (settings.deadlock_channel, 0xE05A2B, "Deadlock • Valve"),
            Game::CounterStrike2 => (settings.cs2_channel, 0xDE9B35, "Counter-Strike 2 • Valve"),
            Game::Dota2 => (settings.dota2_channel, 0xC23C2A, "Dota 2 • Valve"),
            Game::Overwatch2 => (
                settings.overwatch_channel,
                0xF99E1A,
                "Overwatch 2 • Blizzard",
            ),
            Game::Valorant => (settings.valorant_channel, 0xFF4655, "VALORANT • Riot Games"),
        };

        let Some(channel) = target_channel else {
            return Ok(());
        };

        let locale = settings.locale;
        let category_badge = match (locale, article.category) {
            (BotLocale::Ru, NewsCategory::PatchNotes) => "📌 Патчноут",
            (BotLocale::Ru, NewsCategory::DevBlog) => "🛠️ Разработка",
            (BotLocale::Ru, NewsCategory::General) => "📰 Новости",
            (BotLocale::En, NewsCategory::PatchNotes) => "📌 Patch Notes",
            (BotLocale::En, NewsCategory::DevBlog) => "🛠️ Dev Blog",
            (BotLocale::En, NewsCategory::General) => "📰 News",
        };

        let title = truncate_with_ellipsis(&article.title, 220);
        let has_more_details =
            article.full_description.chars().count() > article.description.chars().count() + 40;
        let has_url = article.url.starts_with("http://") || article.url.starts_with("https://");

        let raw_body = if article.description.trim().is_empty() {
            match locale {
                BotLocale::Ru => "Подробности доступны по ссылке ниже.".to_string(),
                BotLocale::En => "Full details are available via the link below.".to_string(),
            }
        } else {
            truncate_with_ellipsis(&article.description, 2600)
        };
        let (mut body, was_truncated) = strip_trailing_ellipsis_line(&raw_body);
        if has_more_details {
            let hint = match (locale, article.category) {
                (BotLocale::Ru, NewsCategory::PatchNotes) => {
                    "-# Показана часть списка изменений - нажмите «Подробнее»"
                }
                (BotLocale::Ru, _) => "-# Показана часть публикации - нажмите «Подробнее»",
                (BotLocale::En, NewsCategory::PatchNotes) => {
                    "-# Showing part of the changelog - click «Read more»"
                }
                (BotLocale::En, _) => "-# Showing part of the post - click «Read more»",
            };
            body.push_str("\n\n");
            body.push_str(hint);
        } else if was_truncated && has_url {
            let hint = match locale {
                BotLocale::Ru => "\n\n-# Показана часть публикации - полный текст по кнопке ниже",
                BotLocale::En => "\n\n-# Showing part of the post - full text via the button below",
            };
            body.push_str(hint);
        }

        let mut card_children = Vec::new();
        if let Some(img) = &article.image_url {
            if img.starts_with("http://") || img.starts_with("https://") {
                card_children.push(media_gallery(vec![img.clone()]));
            }
        }

        card_children.push(text_display(format!(
            "-# {game_label} • {category_badge}\n## {title}"
        )));
        card_children.push(separator(true, 1));
        card_children.push(text_display(body));

        let read_more_label = match locale {
            BotLocale::Ru => "📖 Подробнее",
            BotLocale::En => "📖 Read more",
        };
        let open_source_label = match locale {
            BotLocale::Ru => "Открыть оригинал",
            BotLocale::En => "Open source",
        };

        let mut buttons = Vec::new();
        if has_more_details {
            let article_id = interactions
                .put_article_with_url(
                    article.title.clone(),
                    article.full_description.clone(),
                    Some(article.url.clone()),
                )
                .await;
            buttons.push(button_action(
                &format!("{READ_ARTICLE_PREFIX}{article_id}"),
                read_more_label,
                V2ButtonStyle::Secondary,
            ));
        }
        if has_url {
            buttons.push(button_link(&article.url, open_source_label));
        }
        if !buttons.is_empty() {
            card_children.push(separator(true, 1));
            card_children.push(action_row(buttons));
        }

        let card = container(color, card_children);
        let mut components = Vec::new();
        let mut allowed_roles = Vec::new();
        if article.category.is_major_patch() {
            if let Some(role_id) = settings.patch_role {
                components.push(text_display(format!("<@&{role_id}>")));
                allowed_roles.push(role_id);
            }
        }
        components.push(card);

        let sent_msg =
            send_v2_channel_message(self.http, channel, components, &allowed_roles).await?;

        if settings.auto_threads && article.category.is_major_patch() {
            let thread_prefix = match locale {
                BotLocale::Ru => "Обсуждение",
                BotLocale::En => "Discussion",
            };
            let thread_name: String = format!("{thread_prefix}: {}", article.title)
                .chars()
                .take(95)
                .collect();
            if let Err(e) = channel
                .create_thread_from_message(
                    self.http,
                    sent_msg.id,
                    CreateThread::new(thread_name)
                        .auto_archive_duration(AutoArchiveDuration::ThreeDays),
                )
                .await
            {
                warn!(
                    "Не удалось создать ветку обсуждения для сообщения {} в канале {channel}: {e}",
                    sent_msg.id
                );
            }
        }

        Ok(())
    }

    /// Единая доставка новостей для сервера с перечитыванием актуальных настроек и in-flight резервацией,
    /// исключающей дубли при одновременной работе `/news` и фонового поллера.
    #[allow(clippy::too_many_arguments)]
    pub async fn deliver_news_for_guild(
        &self,
        store: &StateStore,
        interactions: &InteractionStore,
        delivery_gate: &NewsDeliveryGate,
        guild_id: GuildId,
        articles: &[NewsArticle],
        ignore_seen: bool,
    ) -> Result<usize> {
        let mut sent = 0usize;

        for article in articles.iter().rev() {
            // Перечитываем актуальные настройки сервера перед каждой отправкой (защита от смены /setup в полёте)
            let Some(settings) = store.guild_settings(guild_id).await else {
                break;
            };

            let target_channel = match article.game {
                Game::LeagueOfLegends => settings.lol_channel,
                Game::Deadlock => settings.deadlock_channel,
                Game::CounterStrike2 => settings.cs2_channel,
                Game::Dota2 => settings.dota2_channel,
                Game::Overwatch2 => settings.overwatch_channel,
                Game::Valorant => settings.valorant_channel,
            };
            if target_channel.is_none() {
                continue;
            }

            if article.game == Game::LeagueOfLegends
                && settings.lol_news_filter == LolNewsFilter::PatchAndDevOnly
                && !article.category.is_patch_or_dev()
            {
                continue;
            }

            let Some(_permit) = delivery_gate.try_reserve(guild_id, &article.url) else {
                continue;
            };

            if !ignore_seen
                && store
                    .is_game_news_seen(guild_id, article.game, &article.url)
                    .await
            {
                continue;
            }

            self.publish_news(&settings, article, interactions).await?;
            if let Err(e) = store
                .mark_game_news_seen(guild_id, article.game, article.url.clone())
                .await
            {
                store
                    .record_unflushed_news(guild_id, article.url.clone())
                    .await;
                error!(
                    "Новость {} отправлена на {guild_id}, но не удалось сохранить отметку в state.json: {e}",
                    article.url
                );
            }
            sent += 1;
        }

        Ok(sent)
    }
}
