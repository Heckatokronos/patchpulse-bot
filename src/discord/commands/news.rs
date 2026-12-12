use crate::discord::interactions::{build_lfg_components, build_lfg_embed};
use crate::discord::publisher::DiscordPublisher;
use crate::discord::Context;
use crate::error::BotError;
use crate::providers::text::truncate_with_ellipsis;
use serenity::all::{CreateEmbed, CreateEmbedFooter};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, poise::ChoiceParameter)]
pub enum NewsTarget {
    #[name = "Все игры (LoL + Deadlock + CS2)"]
    All,
    #[name = "League of Legends"]
    Lol,
    #[name = "Deadlock"]
    Deadlock,
    #[name = "Counter-Strike 2"]
    Cs2,
}

fn url_matches_target(url: &str, target: NewsTarget) -> bool {
    let lower = url.to_ascii_lowercase();
    match target {
        NewsTarget::All => true,
        NewsTarget::Lol => lower.contains("leagueoflegends.com"),
        NewsTarget::Deadlock => {
            lower.contains("playdeadlock.com")
                || lower.contains("/1422450")
                || lower.contains("deadlock")
        }
        NewsTarget::Cs2 => {
            lower.contains("/730")
                || lower.contains("counter-strike")
                || lower.contains("counterstrike")
        }
    }
}

/// Принудительно проверить или перевыгрузить последние новости
#[poise::command(
    slash_command,
    guild_only,
    required_permissions = "ADMINISTRATOR"
)]
pub async fn news(
    ctx: Context<'_>,
    #[description = "Какие новости проверить (по умолчанию: все)"] game: Option<NewsTarget>,
    #[description = "Очистить кэш просмотренных новостей для выбранной игры (по умолчанию: нет)"]
    reset_cache: Option<bool>,
) -> Result<(), BotError> {
    ctx.defer_ephemeral().await?;

    let guild_id = ctx.guild_id().expect("Команда только для сервера");
    let Some(settings) = ctx.data().store.guild_settings(guild_id).await else {
        ctx.say("Сначала привяжите каналы через `/setup`.").await?;
        return Ok(());
    };

    let target = game.unwrap_or(NewsTarget::All);
    let reset = reset_cache.unwrap_or(false);
    if reset {
        if matches!(target, NewsTarget::All) {
            ctx.data().store.clear_seen_news(guild_id).await?;
        } else {
            ctx.data()
                .store
                .clear_seen_news_matching(guild_id, |url| url_matches_target(url, target))
                .await?;
        }
    }

    let limit = ctx.data().cfg.news_fetch_limit;
    let publisher = DiscordPublisher::new(ctx.serenity_context().http.as_ref());
    let store = &ctx.data().store;
    let interactions = &ctx.data().interactions;
    let delivery_gate = &ctx.data().delivery_gate;
    let mut lol_sent = 0usize;
    let mut deadlock_sent = 0usize;
    let mut cs2_sent = 0usize;

    if matches!(target, NewsTarget::All | NewsTarget::Lol) && settings.lol_channel.is_some() {
        let articles = ctx.data().riot.fetch_latest_news(limit).await?;
        lol_sent = publisher
            .deliver_news_for_guild(store, interactions, delivery_gate, guild_id, &articles, reset)
            .await?;
    }

    if matches!(target, NewsTarget::All | NewsTarget::Deadlock)
        && settings.deadlock_channel.is_some()
    {
        let articles = ctx.data().deadlock.fetch_latest_news(limit).await?;
        deadlock_sent = publisher
            .deliver_news_for_guild(store, interactions, delivery_gate, guild_id, &articles, reset)
            .await?;
    }

    if matches!(target, NewsTarget::All | NewsTarget::Cs2) && settings.cs2_channel.is_some() {
        let articles = ctx.data().cs2.fetch_latest_news(limit).await?;
        cs2_sent = publisher
            .deliver_news_for_guild(store, interactions, delivery_gate, guild_id, &articles, reset)
            .await?;
    }

    let cache_note = if reset {
        match target {
            NewsTarget::All => " (кэш этого сервера очищен)",
            NewsTarget::Lol => " (кэш LoL очищен)",
            NewsTarget::Deadlock => " (кэш Deadlock очищен)",
            NewsTarget::Cs2 => " (кэш CS2 очищен)",
        }
    } else {
        ""
    };
    ctx.say(format!(
        "✅ Проверка завершена{cache_note}: отправлено **{lol_sent}** LoL, **{deadlock_sent}** Deadlock и **{cs2_sent}** CS2."
    ))
    .await?;

    Ok(())
}

/// Создать интерактивную карточку сбора команды на Clash по ролям
#[poise::command(slash_command, guild_only)]
pub async fn clash_lfg(
    ctx: Context<'_>,
    #[description = "Название турнира или день (необязательно)"] title: Option<String>,
) -> Result<(), BotError> {
    ctx.defer().await?;

    let cup_name = match title {
        Some(t) if !t.trim().is_empty() => t,
        _ => match ctx.data().riot.fetch_upcoming_clash().await {
            Ok(events) if !events.is_empty() => events[0].cup_title.clone(),
            _ => "Ближайший турнир Clash".to_string(),
        },
    };

    let embed = build_lfg_embed(&cup_name, &HashMap::new());
    ctx.send(
        poise::CreateReply::default()
            .embed(embed)
            .components(build_lfg_components()),
    )
    .await?;

    Ok(())
}

/// Показать текущую бесплатную ротацию чемпионов LoL
#[poise::command(slash_command)]
pub async fn rotation(ctx: Context<'_>) -> Result<(), BotError> {
    ctx.defer().await?;
    let rot = ctx.data().riot.fetch_champion_rotation().await?;

    let main_list = if rot.free_champions.is_empty() {
        "*нет данных*".to_string()
    } else {
        truncate_with_ellipsis(&rot.free_champions.join(", "), 1024)
    };
    let new_player_list = if rot.new_player_champions.is_empty() {
        "*нет данных*".to_string()
    } else {
        truncate_with_ellipsis(&rot.new_player_champions.join(", "), 1024)
    };
    let new_player_title = match rot.max_new_player_level {
        Some(lvl) if lvl > 0 => format!("Для новичков (до {lvl} уровня):"),
        _ => format!("Для новичков ({}):", rot.new_player_champions.len()),
    };

    let embed = CreateEmbed::new()
        .title("🔄 Бесплатная ротация чемпионов League of Legends")
        .field(
            format!("Основной пул ({}):", rot.free_champions.len()),
            main_list,
            false,
        )
        .field(new_player_title, new_player_list, false)
        .color(0xC89B3C)
        .footer(CreateEmbedFooter::new("League of Legends • Data Dragon"));

    ctx.send(poise::CreateReply::default().embed(embed)).await?;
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
                "• **{}** - старт <t:{}:F> (<t:{}:R>)",
                e.cup_title,
                e.start_time.timestamp(),
                e.start_time.timestamp()
            )
        })
        .collect();

    ctx.say(truncate_with_ellipsis(&lines.join("\n"), 2000))
        .await?;
    Ok(())
}
