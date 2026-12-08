use super::publisher::DiscordPublisher;
use super::Context;
use crate::error::BotError;
use crate::storage::LolNewsFilter;
use serenity::all::{Channel, ChannelId, Role, RoleId};

#[derive(Debug, Clone, Copy, poise::ChoiceParameter)]
pub enum NewsTarget {
    #[name = "Все игры (LoL + Deadlock)"]
    All,
    #[name = "League of Legends"]
    Lol,
    #[name = "Deadlock"]
    Deadlock,
}

#[derive(Debug, Clone, Copy, poise::ChoiceParameter)]
pub enum LolFilterChoice {
    #[name = "Все новости LoL"]
    All,
    #[name = "Только патчноуты и разработка"]
    PatchAndDevOnly,
}

/// Настроить каналы, роли для пинга и фильтры новостей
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

    #[description = "Роль для пинга при выходе патчноутов"] patch_role: Option<Role>,

    #[description = "Роль для пинга на анонсы и напоминания Clash"] clash_role: Option<Role>,

    #[description = "Какие новости LoL публиковать"] lol_filter: Option<LolFilterChoice>,

    #[description = "Сбросить невыбранные каналы и роли (по умолчанию: нет)"]
    clear_unset: Option<bool>,
) -> Result<(), BotError> {
    let guild_id = ctx.guild_id().expect("Команда только для сервера");
    let reset_missing = clear_unset.unwrap_or(false);

    let settings = ctx
        .data()
        .store
        .update_guild_settings(guild_id, |s| {
            if reset_missing {
                s.lol_channel = lol_channel.as_ref().map(|c| c.id());
                s.clash_voice_channel = clash_voice.as_ref().map(|c| c.id());
                s.deadlock_channel = deadlock_channel.as_ref().map(|c| c.id());
                s.patch_role = patch_role.as_ref().map(|r| r.id);
                s.clash_role = clash_role.as_ref().map(|r| r.id);
            } else {
                if let Some(ch) = &lol_channel {
                    s.lol_channel = Some(ch.id());
                }
                if let Some(ch) = &clash_voice {
                    s.clash_voice_channel = Some(ch.id());
                }
                if let Some(ch) = &deadlock_channel {
                    s.deadlock_channel = Some(ch.id());
                }
                if let Some(role) = &patch_role {
                    s.patch_role = Some(role.id);
                }
                if let Some(role) = &clash_role {
                    s.clash_role = Some(role.id);
                }
            }

            if let Some(filter) = lol_filter {
                s.lol_news_filter = match filter {
                    LolFilterChoice::All => LolNewsFilter::All,
                    LolFilterChoice::PatchAndDevOnly => LolNewsFilter::PatchAndDevOnly,
                };
            }
        })
        .await?;

    let fmt_ch = |id: Option<ChannelId>| {
        id.map(|c| format!("<#{c}>"))
            .unwrap_or_else(|| "*не задан*".into())
    };
    let fmt_role = |id: Option<RoleId>| {
        id.map(|r| format!("<@&{r}>"))
            .unwrap_or_else(|| "*без пинга*".into())
    };
    let filter_label = match settings.lol_news_filter {
        LolNewsFilter::All => "Все новости LoL",
        LolNewsFilter::PatchAndDevOnly => "Только патчноуты и разработка",
    };

    ctx.say(format!(
        "**Текущие настройки PatchPulse для этого сервера:**\n\
         • Новости, Clash и статус LoL: {}\n\
         • Голосовой канал Clash: {}\n\
         • Новости Deadlock: {}\n\
         • Пинг на патчноуты: {}\n\
         • Пинг на Clash: {}\n\
         • Фильтр новостей LoL: **{}**",
        fmt_ch(settings.lol_channel),
        fmt_ch(settings.clash_voice_channel),
        fmt_ch(settings.deadlock_channel),
        fmt_role(settings.patch_role),
        fmt_role(settings.clash_role),
        filter_label,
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
            if settings.lol_news_filter == LolNewsFilter::PatchAndDevOnly
                && !article.category.is_patch_or_dev()
            {
                continue;
            }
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
