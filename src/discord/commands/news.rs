use crate::discord::components_v2::{container, reply_v2_deferred, separator, text_display};
use crate::discord::interactions::{build_lfg_v2_components, LfgCardState};
use crate::discord::publisher::DiscordPublisher;
use crate::discord::{resolve_ctx_locale, Context};
use crate::error::BotError;
use crate::models::Game;
use crate::providers::text::truncate_with_ellipsis;
use crate::storage::BotLocale;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, poise::ChoiceParameter)]
pub enum NewsTarget {
    #[name = "All games"]
    All,
    #[name = "League of Legends"]
    Lol,
    #[name = "VALORANT"]
    Valorant,
    #[name = "Overwatch 2"]
    Overwatch2,
    #[name = "Deadlock"]
    Deadlock,
    #[name = "Counter-Strike 2"]
    Cs2,
    #[name = "Dota 2"]
    Dota2,
}

fn url_matches_target(url: &str, target: NewsTarget) -> bool {
    let lower = url.to_ascii_lowercase();
    match target {
        NewsTarget::All => true,
        NewsTarget::Lol => lower.contains("leagueoflegends.com"),
        NewsTarget::Valorant => {
            lower.contains("playvalorant.com") || lower.contains("valorantesports.com")
        }
        NewsTarget::Overwatch2 => {
            lower.contains("overwatch.blizzard.com")
                || lower.contains("/2357570")
                || lower.contains("overwatch")
        }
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
        NewsTarget::Dota2 => {
            lower.contains("/570") || lower.contains("dota2") || lower.contains("dota-2")
        }
    }
}

/// Manually check or repost the latest game updates
#[poise::command(slash_command, guild_only, required_permissions = "ADMINISTRATOR")]
pub async fn news(
    ctx: Context<'_>,
    #[description = "Which game feed to check (default: all)"] game: Option<NewsTarget>,
    #[description = "Clear seen-news cache for the selected game (default: false)"]
    reset_cache: Option<bool>,
) -> Result<(), BotError> {
    ctx.defer_ephemeral().await?;

    let guild_id = ctx.guild_id().expect("Guild-only command");
    let Some(settings) = ctx.data().store.guild_settings(guild_id).await else {
        let locale = BotLocale::from_discord_locale(ctx.locale());
        let msg = match locale {
            BotLocale::Ru => "Сначала привяжите каналы через `/setup`.",
            BotLocale::En => "Please configure channels first using `/setup`.",
        };
        ctx.say(msg).await?;
        return Ok(());
    };
    let locale = settings.locale;

    let target = game.unwrap_or(NewsTarget::All);
    let reset = reset_cache.unwrap_or(false);
    if reset {
        match target {
            NewsTarget::All => ctx.data().store.clear_seen_news(guild_id).await?,
            NewsTarget::Lol => {
                ctx.data()
                    .store
                    .clear_seen_news_for_game(guild_id, Game::LeagueOfLegends, |url| {
                        url_matches_target(url, NewsTarget::Lol)
                    })
                    .await?;
            }
            NewsTarget::Deadlock => {
                ctx.data()
                    .store
                    .clear_seen_news_for_game(guild_id, Game::Deadlock, |url| {
                        url_matches_target(url, NewsTarget::Deadlock)
                    })
                    .await?;
            }
            NewsTarget::Cs2 => {
                ctx.data()
                    .store
                    .clear_seen_news_for_game(guild_id, Game::CounterStrike2, |url| {
                        url_matches_target(url, NewsTarget::Cs2)
                    })
                    .await?;
            }
            NewsTarget::Dota2 => {
                ctx.data()
                    .store
                    .clear_seen_news_for_game(guild_id, Game::Dota2, |url| {
                        url_matches_target(url, NewsTarget::Dota2)
                    })
                    .await?;
            }
            NewsTarget::Overwatch2 => {
                ctx.data()
                    .store
                    .clear_seen_news_for_game(guild_id, Game::Overwatch2, |url| {
                        url_matches_target(url, NewsTarget::Overwatch2)
                    })
                    .await?;
            }
            NewsTarget::Valorant => {
                ctx.data()
                    .store
                    .clear_seen_news_for_game(guild_id, Game::Valorant, |url| {
                        url_matches_target(url, NewsTarget::Valorant)
                    })
                    .await?;
            }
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
    let mut dota2_sent = 0usize;
    let mut overwatch_sent = 0usize;
    let mut valorant_sent = 0usize;

    if matches!(target, NewsTarget::All | NewsTarget::Lol) && settings.lol_channel.is_some() {
        let articles = ctx
            .data()
            .riot
            .fetch_latest_news_for_locale(locale, limit)
            .await?;
        lol_sent = publisher
            .deliver_news_for_guild(
                store,
                interactions,
                delivery_gate,
                guild_id,
                &articles,
                reset,
            )
            .await?;
    }

    if matches!(target, NewsTarget::All | NewsTarget::Deadlock)
        && settings.deadlock_channel.is_some()
    {
        let articles = ctx.data().deadlock.fetch_latest_news(limit).await?;
        deadlock_sent = publisher
            .deliver_news_for_guild(
                store,
                interactions,
                delivery_gate,
                guild_id,
                &articles,
                reset,
            )
            .await?;
    }

    if matches!(target, NewsTarget::All | NewsTarget::Cs2) && settings.cs2_channel.is_some() {
        let articles = ctx.data().cs2.fetch_latest_news(limit).await?;
        cs2_sent = publisher
            .deliver_news_for_guild(
                store,
                interactions,
                delivery_gate,
                guild_id,
                &articles,
                reset,
            )
            .await?;
    }

    if matches!(target, NewsTarget::All | NewsTarget::Dota2) && settings.dota2_channel.is_some() {
        let articles = ctx.data().dota2.fetch_latest_news(limit).await?;
        dota2_sent = publisher
            .deliver_news_for_guild(
                store,
                interactions,
                delivery_gate,
                guild_id,
                &articles,
                reset,
            )
            .await?;
    }

    if matches!(target, NewsTarget::All | NewsTarget::Overwatch2)
        && settings.overwatch_channel.is_some()
    {
        let articles = ctx
            .data()
            .overwatch
            .fetch_latest_news_for_locale(locale, limit)
            .await?;
        overwatch_sent = publisher
            .deliver_news_for_guild(
                store,
                interactions,
                delivery_gate,
                guild_id,
                &articles,
                reset,
            )
            .await?;
    }

    if matches!(target, NewsTarget::All | NewsTarget::Valorant)
        && settings.valorant_channel.is_some()
    {
        let articles = ctx
            .data()
            .riot
            .fetch_latest_valorant_news_for_locale(locale, limit)
            .await?;
        valorant_sent = publisher
            .deliver_news_for_guild(
                store,
                interactions,
                delivery_gate,
                guild_id,
                &articles,
                reset,
            )
            .await?;
    }

    let msg = match locale {
        BotLocale::Ru => {
            let cache_note = if reset {
                match target {
                    NewsTarget::All => " (кэш этого сервера очищен)",
                    NewsTarget::Lol => " (кэш LoL очищен)",
                    NewsTarget::Valorant => " (кэш VALORANT очищен)",
                    NewsTarget::Overwatch2 => " (кэш Overwatch 2 очищен)",
                    NewsTarget::Deadlock => " (кэш Deadlock очищен)",
                    NewsTarget::Cs2 => " (кэш CS2 очищен)",
                    NewsTarget::Dota2 => " (кэш Dota 2 очищен)",
                }
            } else {
                ""
            };
            format!(
                "✅ Проверка завершена{cache_note}: отправлено **{lol_sent}** LoL, **{valorant_sent}** VALORANT, **{overwatch_sent}** OW2, **{deadlock_sent}** Deadlock, **{cs2_sent}** CS2 и **{dota2_sent}** Dota 2."
            )
        }
        BotLocale::En => {
            let cache_note = if reset {
                match target {
                    NewsTarget::All => " (server cache cleared)",
                    NewsTarget::Lol => " (LoL cache cleared)",
                    NewsTarget::Valorant => " (VALORANT cache cleared)",
                    NewsTarget::Overwatch2 => " (Overwatch 2 cache cleared)",
                    NewsTarget::Deadlock => " (Deadlock cache cleared)",
                    NewsTarget::Cs2 => " (CS2 cache cleared)",
                    NewsTarget::Dota2 => " (Dota 2 cache cleared)",
                }
            } else {
                ""
            };
            format!(
                "✅ Check complete{cache_note}: posted **{lol_sent}** LoL, **{valorant_sent}** VALORANT, **{overwatch_sent}** OW2, **{deadlock_sent}** Deadlock, **{cs2_sent}** CS2, and **{dota2_sent}** Dota 2."
            )
        }
    };
    ctx.say(msg).await?;

    Ok(())
}

/// Create an interactive 5-role Clash LFG signup card
#[poise::command(slash_command, guild_only)]
pub async fn clash_lfg(
    ctx: Context<'_>,
    #[description = "Tournament name or day (optional)"] title: Option<String>,
) -> Result<(), BotError> {
    ctx.defer().await?;
    let locale = resolve_ctx_locale(ctx).await;

    let default_cup = match locale {
        BotLocale::Ru => "Ближайший турнир Clash",
        BotLocale::En => "Upcoming Clash Tournament",
    };

    let cup_name = match title {
        Some(t) if !t.trim().is_empty() => t,
        _ => match ctx.data().riot.fetch_upcoming_clash().await {
            Ok(events) if !events.is_empty() => events[0].cup_title.clone(),
            _ => default_cup.to_string(),
        },
    };

    let components = build_lfg_v2_components(&cup_name, &HashMap::new(), locale);
    if let Some(msg) = reply_v2_deferred(ctx, components, false).await? {
        ctx.data()
            .interactions
            .save_lfg_card_durable(
                &ctx.data().store,
                msg.id,
                LfgCardState {
                    title: cup_name,
                    slots: HashMap::new(),
                    locale,
                },
            )
            .await;
    }

    Ok(())
}

/// Show the current free League of Legends champion rotation
#[poise::command(slash_command)]
pub async fn rotation(ctx: Context<'_>) -> Result<(), BotError> {
    ctx.defer().await?;
    let locale = resolve_ctx_locale(ctx).await;
    let rot = ctx
        .data()
        .riot
        .fetch_champion_rotation_for_locale(locale)
        .await?;

    let no_data = match locale {
        BotLocale::Ru => "*нет данных*",
        BotLocale::En => "*no data*",
    };
    let main_list = if rot.free_champions.is_empty() {
        no_data.to_string()
    } else {
        truncate_with_ellipsis(&rot.free_champions.join(", "), 1500)
    };
    let new_player_list = if rot.new_player_champions.is_empty() {
        no_data.to_string()
    } else {
        truncate_with_ellipsis(&rot.new_player_champions.join(", "), 1500)
    };

    let (header, main_title, new_player_title) = match locale {
        BotLocale::Ru => (
            "-# League of Legends • Data Dragon\n## 🔄 Бесплатная ротация чемпионов",
            format!("**Основной пул ({}):**", rot.free_champions.len()),
            match rot.max_new_player_level {
                Some(lvl) if lvl > 0 => format!("**Для новичков (до {lvl} уровня):**"),
                _ => format!("**Для новичков ({}):**", rot.new_player_champions.len()),
            },
        ),
        BotLocale::En => (
            "-# League of Legends • Data Dragon\n## 🔄 Free Champion Rotation",
            format!("**Main pool ({}):**", rot.free_champions.len()),
            match rot.max_new_player_level {
                Some(lvl) if lvl > 0 => format!("**New players (up to level {lvl}):**"),
                _ => format!("**New players ({}):**", rot.new_player_champions.len()),
            },
        ),
    };

    let components = vec![container(
        0xC89B3C,
        vec![
            text_display(header),
            separator(true, 1),
            text_display(format!("{main_title}\n{main_list}")),
            separator(true, 1),
            text_display(format!("{new_player_title}\n{new_player_list}")),
        ],
    )];

    reply_v2_deferred(ctx, components, false).await?;
    Ok(())
}

/// Show upcoming League of Legends Clash tournaments
#[poise::command(slash_command)]
pub async fn clash(ctx: Context<'_>) -> Result<(), BotError> {
    ctx.defer().await?;
    let locale = resolve_ctx_locale(ctx).await;
    let events = ctx.data().riot.fetch_upcoming_clash().await?;

    let components = if events.is_empty() {
        let (head, empty_text) = match locale {
            BotLocale::Ru => (
                "-# League of Legends • Турнир Clash\n### 🏆 Расписание Clash",
                "Сейчас в расписании нет предстоящих турниров Clash.",
            ),
            BotLocale::En => (
                "-# League of Legends • Clash Tournament\n### 🏆 Clash Schedule",
                "There are no upcoming Clash tournaments on the schedule right now.",
            ),
        };
        vec![container(
            0x0AC8B9,
            vec![
                text_display(head),
                separator(true, 1),
                text_display(empty_text),
            ],
        )]
    } else {
        let start_word = match locale {
            BotLocale::Ru => "старт",
            BotLocale::En => "starts",
        };
        let lines: Vec<String> = events
            .iter()
            .map(|e| {
                format!(
                    "• **{}** - {start_word} <t:{}:F> (<t:{}:R>)",
                    truncate_with_ellipsis(&e.cup_title, 120),
                    e.start_time.timestamp(),
                    e.start_time.timestamp()
                )
            })
            .collect();

        let (head, foot) = match locale {
            BotLocale::Ru => (
                "-# League of Legends • Турнир Clash\n### 🏆 Ближайшие турниры Clash",
                "-# Собрать команду по ролям: `/clash_lfg`",
            ),
            BotLocale::En => (
                "-# League of Legends • Clash Tournament\n### 🏆 Upcoming Clash Tournaments",
                "-# Build a 5-stack by roles: `/clash_lfg`",
            ),
        };

        vec![container(
            0x0AC8B9,
            vec![
                text_display(head),
                separator(true, 1),
                text_display(truncate_with_ellipsis(&lines.join("\n"), 3000)),
                text_display(foot),
            ],
        )]
    };

    reply_v2_deferred(ctx, components, false).await?;
    Ok(())
}
