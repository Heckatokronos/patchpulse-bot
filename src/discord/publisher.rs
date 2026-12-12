use super::interactions::{InteractionStore, READ_ARTICLE_PREFIX};
use crate::error::{BotError, Result};
use crate::models::{AlertSeverity, ClashPhaseEvent, Game, NewsArticle, StatusAlert};
use crate::providers::text::truncate_with_ellipsis;
use crate::storage::{GuildSettings, LolNewsFilter, StateStore};
use chrono::Duration;
use serenity::all::{
    AutoArchiveDuration, ButtonStyle, ChannelId, CreateActionRow, CreateAllowedMentions,
    CreateButton, CreateEmbed, CreateEmbedFooter, CreateMessage, CreateScheduledEvent,
    CreateThread, EditScheduledEvent, GuildId, Http, ScheduledEventId, ScheduledEventType,
    Timestamp,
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

    pub async fn publish_status(&self, channel: ChannelId, alert: &StatusAlert) -> Result<()> {
        let (label, color) = match alert.severity {
            AlertSeverity::Incident => ("Инцидент", 0xED4245),
            AlertSeverity::Maintenance => ("Техработы", 0xFEE75C),
        };

        let embed = CreateEmbed::new()
            .title(truncate_with_ellipsis(
                &format!("[{label}] {}", alert.title),
                256,
            ))
            .description(truncate_with_ellipsis(&alert.description, 4096))
            .url(&alert.status_url)
            .color(color)
            .footer(CreateEmbedFooter::new("League of Legends • Статус серверов"));

        channel
            .send_message(self.http, CreateMessage::new().embed(embed))
            .await?;
        Ok(())
    }

    pub async fn publish_riot_key_alert(&self, channel: ChannelId) -> Result<()> {
        let embed = CreateEmbed::new()
            .title("⚠️ Внимание: истёк или отклоняется Riot API Key")
            .description(
                "Riot API вернул ошибку **401/403 Forbidden**.\n\
                Проверка расписания Clash и ротации чемпионов временно недоступна, пока ключ `RIOT_API_KEY` в `.env` на сервере не будет обновлён.",
            )
            .color(0xED4245)
            .footer(CreateEmbedFooter::new("PatchPulse • Системное уведомление"));

        channel
            .send_message(self.http, CreateMessage::new().embed(embed))
            .await?;
        Ok(())
    }

    fn format_clash_description(event: &ClashPhaseEvent) -> String {
        let reg_unix = event.registration_time.timestamp();
        let start_unix = event.start_time.timestamp();
        format!(
            "Открыта регистрация на ближайший турнир Clash в League of Legends!\n\n\
            **Подтверждение составов:** <t:{reg_unix}:F> (<t:{reg_unix}:R>)\n\
            **Начало матчей:** <t:{start_unix}:F> (<t:{start_unix}:R>)"
        )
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
    ) -> Result<ScheduledEventId> {
        let (start_ts, end_ts) = Self::clash_timestamps(event)?;
        let description = Self::format_clash_description(event);
        let event_name = truncate_with_ellipsis(&event.cup_title, 100);
        let scheduled =
            CreateScheduledEvent::new(ScheduledEventType::Voice, event_name, start_ts)
                .end_time(end_ts)
                .channel_id(voice_channel)
                .description(truncate_with_ellipsis(&description, 1000));

        let created = guild_id.create_scheduled_event(self.http, scheduled).await?;
        Ok(created.id)
    }

    pub async fn update_clash_event(
        &self,
        guild_id: GuildId,
        event_id: ScheduledEventId,
        event: &ClashPhaseEvent,
    ) -> Result<()> {
        let (start_ts, end_ts) = Self::clash_timestamps(event)?;
        let description = Self::format_clash_description(event);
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
        clash_role: Option<serenity::all::RoleId>,
        event: &ClashPhaseEvent,
    ) -> Result<()> {
        let description = Self::format_clash_description(event);
        let embed = CreateEmbed::new()
            .title(truncate_with_ellipsis(&format!("🏆 {}", event.cup_title), 256))
            .description(description)
            .color(0x0AC8B9)
            .footer(CreateEmbedFooter::new("League of Legends • Турнир Clash"));

        let mut msg = CreateMessage::new().embed(embed);
        if let Some(role_id) = clash_role {
            msg = msg
                .content(format!("<@&{role_id}>"))
                .allowed_mentions(CreateAllowedMentions::new().roles([role_id]));
        }

        text_channel.send_message(self.http, msg).await?;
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

        if let Some(voice_channel) = settings.clash_voice_channel {
            match state.event_id {
                None => match self.create_clash_event(guild_id, voice_channel, event).await {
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
                    match self.update_clash_event(guild_id, ev_id, event).await {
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
                            warn!("Не удалось обновить событие Clash ({ev_id}) для {guild_id}: {e}");
                        }
                    }
                }
                Some(_) => {}
            }
        }

        if let Some(text_channel) = settings.lol_channel {
            if !state.text_announced {
                match self
                    .send_clash_announcement(text_channel, settings.clash_role, event)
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
                    warn!("Не удалось удалить отменённое событие Clash ({ev_id}) для {guild_id}: {e}");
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
            self.create_clash_event(guild_id, voice_channel, event)
                .await?;
        }
        if let Some(text_channel) = settings.lol_channel {
            self.send_clash_announcement(text_channel, settings.clash_role, event)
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
        let embed = CreateEmbed::new()
            .title(truncate_with_ellipsis(
                &format!("⏰ Скоро старт: {}", event.cup_title),
                256,
            ))
            .description(format!(
                "Не забудьте подтвердить составы и зайти в лобби!\n\
                **Начало матчей:** <t:{start_unix}:F> (<t:{start_unix}:R>)"
            ))
            .color(0xFEE75C)
            .footer(CreateEmbedFooter::new(
                "League of Legends • Напоминание Clash",
            ));

        let mut msg = CreateMessage::new().embed(embed);
        if let Some(role_id) = settings.clash_role {
            msg = msg
                .content(format!("<@&{role_id}>"))
                .allowed_mentions(CreateAllowedMentions::new().roles([role_id]));
        }

        text_channel.send_message(self.http, msg).await?;
        Ok(())
    }

    pub async fn publish_news(
        &self,
        settings: &GuildSettings,
        article: &NewsArticle,
        interactions: &InteractionStore,
    ) -> Result<()> {
        let (target_channel, color, footer_text) = match article.game {
            Game::LeagueOfLegends => (settings.lol_channel, 0xC89B3C, "League of Legends"),
            Game::Deadlock => (settings.deadlock_channel, 0xE05A2B, "Deadlock • Valve"),
            Game::CounterStrike2 => (settings.cs2_channel, 0xDE9B35, "Counter-Strike 2 • Valve"),
        };

        let Some(channel) = target_channel else {
            return Ok(());
        };

        let mut embed = CreateEmbed::new()
            .title(truncate_with_ellipsis(&article.title, 256))
            .description(truncate_with_ellipsis(&article.description, 4096))
            .url(&article.url)
            .color(color)
            .footer(CreateEmbedFooter::new(footer_text));

        if let Some(img) = &article.image_url {
            embed = embed.image(img);
        }

        let mut msg = CreateMessage::new().embed(embed);
        if article.category.is_major_patch() {
            if let Some(role_id) = settings.patch_role {
                msg = msg
                    .content(format!("<@&{role_id}>"))
                    .allowed_mentions(CreateAllowedMentions::new().roles([role_id]));
            }
        }

        let mut buttons = Vec::new();
        if article.full_description.chars().count() > article.description.chars().count() + 40 {
            let article_id = interactions
                .put_article(article.title.clone(), article.full_description.clone())
                .await;
            buttons.push(
                CreateButton::new(format!("{READ_ARTICLE_PREFIX}{article_id}"))
                    .label("Подробнее")
                    .style(ButtonStyle::Secondary),
            );
        }
        if article.url.starts_with("http://") || article.url.starts_with("https://") {
            buttons.push(CreateButton::new_link(&article.url).label("Открыть оригинал"));
        }
        if !buttons.is_empty() {
            msg = msg.components(vec![CreateActionRow::Buttons(buttons)]);
        }

        let sent_msg = channel.send_message(self.http, msg).await?;

        if settings.auto_threads && article.category.is_major_patch() {
            let thread_name: String = format!("Обсуждение: {}", article.title)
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

            if !ignore_seen && store.is_news_seen(guild_id, &article.url).await {
                continue;
            }

            self.publish_news(&settings, article, interactions).await?;
            if let Err(e) = store.mark_news_seen(guild_id, article.url.clone()).await {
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
