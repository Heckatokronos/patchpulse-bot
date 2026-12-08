use crate::error::Result;
use crate::models::{AlertSeverity, ClashPhaseEvent, Game, NewsArticle, StatusAlert};
use crate::storage::GuildSettings;
use chrono::Duration;
use serenity::all::{
    ChannelId, CreateAllowedMentions, CreateEmbed, CreateEmbedFooter, CreateMessage,
    CreateScheduledEvent, GuildId, Http, ScheduledEventType, Timestamp,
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
            .title(format!("[{label}] {}", alert.title))
            .description(&alert.description)
            .url(&alert.status_url)
            .color(color)
            .footer(CreateEmbedFooter::new("League of Legends • Статус серверов"));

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
            let start_ts =
                Timestamp::from_unix_timestamp(start_unix).expect("Валидный timestamp");
            let end_ts =
                Timestamp::from_unix_timestamp((event.start_time + Duration::hours(3)).timestamp())
                    .expect("Валидный timestamp");

            let scheduled =
                CreateScheduledEvent::new(ScheduledEventType::Voice, &event.cup_title, start_ts)
                    .end_time(end_ts)
                    .channel_id(voice_channel)
                    .description(&description);

            guild_id.create_scheduled_event(self.http, scheduled).await?;
        }

        if let Some(text_channel) = settings.lol_channel {
            let embed = CreateEmbed::new()
                .title(format!("🏆 {}", event.cup_title))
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
            .title(format!("⏰ Скоро старт: {}", event.cup_title))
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
    ) -> Result<()> {
        let (target_channel, color, footer_text) = match article.game {
            Game::LeagueOfLegends => (settings.lol_channel, 0xC89B3C, "League of Legends"),
            Game::Deadlock => (settings.deadlock_channel, 0xE05A2B, "Deadlock • Valve"),
        };

        let Some(channel) = target_channel else {
            return Ok(());
        };

        let mut embed = CreateEmbed::new()
            .title(&article.title)
            .description(&article.description)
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

        channel.send_message(self.http, msg).await?;

        Ok(())
    }
}
