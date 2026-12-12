use super::interactions::{InteractionStore, READ_ARTICLE_PREFIX};
use crate::error::{BotError, Result};
use crate::models::{AlertSeverity, ClashPhaseEvent, Game, NewsArticle, StatusAlert};
use crate::providers::text::truncate_with_ellipsis;
use crate::storage::GuildSettings;
use chrono::Duration;
use serenity::all::{
    AutoArchiveDuration, ButtonStyle, ChannelId, CreateActionRow, CreateAllowedMentions,
    CreateButton, CreateEmbed, CreateEmbedFooter, CreateMessage, CreateScheduledEvent,
    CreateThread, GuildId, Http, ScheduledEventType, Timestamp,
};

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

    pub async fn publish_clash(
        &self,
        guild_id: GuildId,
        settings: &GuildSettings,
        event: &ClashPhaseEvent,
    ) -> Result<()> {
        let reg_unix = event.registration_time.timestamp();
        let start_unix = event.start_time.timestamp();

        let description = format!(
            "Открыта регистрация на ближайший турнир Clash в League of Legends!\n\n\
            **Подтверждение составов:** <t:{reg_unix}:F> (<t:{reg_unix}:R>)\n\
            **Начало матчей:** <t:{start_unix}:F> (<t:{start_unix}:R>)"
        );

        if let Some(voice_channel) = settings.clash_voice_channel {
            let start_ts = Timestamp::from_unix_timestamp(start_unix)
                .map_err(|e| BotError::Parse(format!("Некорректный timestamp старта Clash: {e}")))?;
            let end_ts =
                Timestamp::from_unix_timestamp((event.start_time + Duration::hours(3)).timestamp())
                    .map_err(|e| {
                        BotError::Parse(format!("Некорректный timestamp окончания Clash: {e}"))
                    })?;

            let event_name = truncate_with_ellipsis(&event.cup_title, 100);
            let scheduled =
                CreateScheduledEvent::new(ScheduledEventType::Voice, event_name, start_ts)
                    .end_time(end_ts)
                    .channel_id(voice_channel)
                    .description(truncate_with_ellipsis(&description, 1000));

            guild_id.create_scheduled_event(self.http, scheduled).await?;
        }

        if let Some(text_channel) = settings.lol_channel {
            let embed = CreateEmbed::new()
                .title(truncate_with_ellipsis(&format!("🏆 {}", event.cup_title), 256))
                .description(description)
                .color(0x0AC8B9)
                .footer(CreateEmbedFooter::new("League of Legends • Турнир Clash"));

            let mut msg = CreateMessage::new().embed(embed);
            if let Some(role_id) = settings.clash_role {
                msg = msg
                    .content(format!("<@&{role_id}>"))
                    .allowed_mentions(CreateAllowedMentions::new().roles([role_id]));
            }

            text_channel.send_message(self.http, msg).await?;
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
            .footer(CreateEmbedFooter::new("League of Legends • Напоминание Clash"));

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

        if article.full_description.chars().count() > article.description.chars().count() + 40 {
            let article_id = interactions
                .put_article(article.title.clone(), article.full_description.clone())
                .await;
            let btn = CreateButton::new(format!("{READ_ARTICLE_PREFIX}{article_id}"))
                .label("Читать полностью")
                .style(ButtonStyle::Secondary);
            msg = msg.components(vec![CreateActionRow::Buttons(vec![btn])]);
        }

        let sent_msg = channel.send_message(self.http, msg).await?;

        if settings.auto_threads && article.category.is_major_patch() {
            let thread_name: String = format!("Обсуждение: {}", article.title)
                .chars()
                .take(95)
                .collect();
            let _ = channel
                .create_thread_from_message(
                    self.http,
                    sent_msg.id,
                    CreateThread::new(thread_name)
                        .auto_archive_duration(AutoArchiveDuration::ThreeDays),
                )
                .await;
        }

        Ok(())
    }
}

