use super::publisher::DiscordPublisher;
use super::Context;
use crate::error::BotError;
use serenity::all::{Channel, ChannelId};

#[derive(Debug, Clone, Copy, poise::ChoiceParameter)]
pub enum NewsTarget {
    #[name = "Все игры (LoL + Deadlock)"]
    All,
    #[name = "League of Legends"]
    Lol,
    #[name = "Deadlock"]
    Deadlock,
}

/// Настроить каналы для уведомлений LoL, Clash и Deadlock
#[poise::command(
    slash_command,
    guild_only,
    required_permissions = "ADMINISTRATOR"
)]
pub async fn setup(
    ctx: Context<'_>,
    #[description = "Текстовый канал для новостей, Clash и статуса LoL"]
    #[channel_types("Text")]
    lol_channel: Option<Channel>,

    #[description = "Голосовой канал для событий Clash (необязательно)"]
    #[channel_types("Voice")]
    clash_voice: Option<Channel>,

    #[description = "Текстовый канал для патчноутов Deadlock"]
    #[channel_types("Text")]
    deadlock_channel: Option<Channel>,
) -> Result<(), BotError> {
    let guild_id = ctx.guild_id().expect("Команда только для сервера");

    let settings = ctx
        .data()
        .store
        .update_guild_settings(guild_id, |s| {
            if let Some(ch) = &lol_channel {
                s.lol_channel = Some(ch.id());
            }
            if let Some(ch) = &clash_voice {
                s.clash_voice_channel = Some(ch.id());
            }
            if let Some(ch) = &deadlock_channel {
                s.deadlock_channel = Some(ch.id());
            }
        })
        .await?;

    let fmt_ch = |id: Option<ChannelId>| {
        id.map(|c| format!("<#{c}>"))
            .unwrap_or_else(|| "*не задан*".into())
    };

    ctx.say(format!(
        "**Текущие настройки каналов PatchPulse:**\n\
         • Новости, Clash и статус LoL: {}\n\
         • Голосовой канал Clash: {}\n\
         • Новости Deadlock: {}",
        fmt_ch(settings.lol_channel),
        fmt_ch(settings.clash_voice_channel),
        fmt_ch(settings.deadlock_channel),
    ))
    .await?;

    Ok(())
}

/// Принудительно проверить или перевыгрузить последние новости (с опцией сброса кэша)
#[poise::command(
    slash_command,
    guild_only,
    required_permissions = "ADMINISTRATOR"
)]
pub async fn news(
    ctx: Context<'_>,
    #[description = "Какие новости проверить (по умолчанию: все)"] game: Option<NewsTarget>,
    #[description = "Очистить кэш просмотренных новостей для этого сервера (по умолчанию: нет)"]
    reset_cache: Option<bool>,
) -> Result<(), BotError> {
    ctx.defer_ephemeral().await?;

    let guild_id = ctx.guild_id().expect("Команда только для сервера");
    let Some(settings) = ctx.data().store.guild_settings(guild_id).await else {
        ctx.say("Сначала привяжите каналы через `/setup`.").await?;
        return Ok(());
    };

    let reset = reset_cache.unwrap_or(false);
    if reset {
        ctx.data().store.clear_seen_news(guild_id).await?;
    }

    let target = game.unwrap_or(NewsTarget::All);
    let publisher = DiscordPublisher::new(ctx.serenity_context().http.as_ref());
    let mut lol_sent = 0usize;
    let mut deadlock_sent = 0usize;

    if matches!(target, NewsTarget::All | NewsTarget::Lol) && settings.lol_channel.is_some() {
        let articles = ctx.data().riot.fetch_latest_news(5).await?;
        for article in articles.into_iter().rev() {
            if !reset && ctx.data().store.is_news_seen(guild_id, &article.url).await {
                continue;
            }
            publisher.publish_news(&settings, &article).await?;
            ctx.data().store.mark_news_seen(guild_id, article.url).await?;
            lol_sent += 1;
        }
    }

    if matches!(target, NewsTarget::All | NewsTarget::Deadlock)
        && settings.deadlock_channel.is_some()
    {
        let articles = ctx.data().deadlock.fetch_latest_news(5).await?;
        for article in articles.into_iter().rev() {
            if !reset && ctx.data().store.is_news_seen(guild_id, &article.url).await {
                continue;
            }
            publisher.publish_news(&settings, &article).await?;
            ctx.data().store.mark_news_seen(guild_id, article.url).await?;
            deadlock_sent += 1;
        }
    }

    let cache_note = if reset {
        " (кэш этого сервера очищен)"
    } else {
        ""
    };
    ctx.say(format!(
        "✅ Проверка завершена{cache_note}: отправлено **{lol_sent}** новостей LoL и **{deadlock_sent}** новостей Deadlock."
    ))
    .await?;

    Ok(())
}

/// Показать ближайшие турниры Clash
#[poise::command(slash_command)]
pub async fn clash(ctx: Context<'_>) -> Result<(), BotError> {
    ctx.defer().await?;
    let events = ctx.data().riot.fetch_upcoming_clash().await?;

    if events.is_empty() {
        ctx.say("Сейчас в расписании нет предстоящих турниров Clash.").await?;
        return Ok(());
    }

    let lines: Vec<String> = events
        .iter()
        .map(|e| {
            format!(
                "• **{}** — старт <t:{}:F> (<t:{}:R>)",
                e.cup_title,
                e.start_time.timestamp(),
                e.start_time.timestamp()
            )
        })
        .collect();

    ctx.say(lines.join("\n")).await?;
    Ok(())
}

/// Проверить текущий статус серверов LoL
#[poise::command(slash_command)]
pub async fn status(ctx: Context<'_>) -> Result<(), BotError> {
    ctx.defer().await?;
    let alerts = ctx.data().riot.fetch_status().await?;

    if alerts.is_empty() {
        ctx.say("✅ Серверы League of Legends работают штатно, активных инцидентов нет.")
            .await?;
        return Ok(());
    }

    let lines: Vec<String> = alerts
        .iter()
        .map(|a| format!("• **{}**: {}", a.title, a.description))
        .collect();

    ctx.say(lines.join("\n")).await?;
    Ok(())
}
