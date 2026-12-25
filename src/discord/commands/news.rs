use crate::discord::components_v2::{container, reply_v2_deferred, separator, text_display};
use crate::discord::interactions::{
    LfgCardState, build_lfg_v2_components, normalize_lfg_title_raw,
};
use crate::discord::publisher::DiscordPublisher;
use crate::discord::{Context, resolve_ctx_locale};
use crate::error::BotError;
use crate::models::Game;
use crate::providers::text::truncate_with_ellipsis;
use crate::storage::BotLocale;
use std::collections::HashMap;
use tracing::warn;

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

impl NewsTarget {
    fn as_game(self) -> Option<Game> {
        match self {
            Self::All => None,
            Self::Lol => Some(Game::LeagueOfLegends),
            Self::Valorant => Some(Game::Valorant),
            Self::Overwatch2 => Some(Game::Overwatch2),
            Self::Deadlock => Some(Game::Deadlock),
            Self::Cs2 => Some(Game::CounterStrike2),
            Self::Dota2 => Some(Game::Dota2),
        }
    }

    fn games(self) -> &'static [Game] {
        match self {
            Self::All => &Game::ALL,
            Self::Lol => &[Game::LeagueOfLegends],
            Self::Valorant => &[Game::Valorant],
            Self::Overwatch2 => &[Game::Overwatch2],
            Self::Deadlock => &[Game::Deadlock],
            Self::Cs2 => &[Game::CounterStrike2],
            Self::Dota2 => &[Game::Dota2],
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
            BotLocale::Ru => "Сначала привяжите каналы игр через `/game`.",
            BotLocale::En => "Please configure game channels first using `/game`.",
        };
        ctx.say(msg).await?;
        return Ok(());
    };
    let locale = settings.locale;

    let target = game.unwrap_or(NewsTarget::All);
    let reset = reset_cache.unwrap_or(false);

    let limit = ctx.data().cfg.news_fetch_limit;
    let publisher = DiscordPublisher::new(ctx.serenity_context().http.as_ref());
    let store = &ctx.data().store;
    let interactions = &ctx.data().interactions;
    let delivery_gate = &ctx.data().delivery_gate;
    let providers = &ctx.data().providers;

    let mut summary_parts = Vec::new();
    let mut failed_games = Vec::new();
    for &g in target.games() {
        if settings.channel_for(g).is_none() {
            continue;
        }
        let articles = match providers.fetch_news_for_game(g, locale, limit).await {
            Ok(a) => a,
            Err(e) => {
                warn!(
                    "Не удалось загрузить новости {} для /news: {e}",
                    g.meta().short_name
                );
                failed_games.push(g.meta().short_name);
                continue;
            }
        };
        if reset
            && let Err(e) = store
                .clear_seen_news_for_game(guild_id, g, |url| g.url_matches(url))
                .await
        {
            warn!(
                "Не удалось очистить кэш {} для {guild_id}: {e}",
                g.meta().short_name
            );
        }
        match publisher
            .deliver_news_for_guild(
                store,
                interactions,
                delivery_gate,
                guild_id,
                &articles,
                reset,
            )
            .await
        {
            Ok(sent) => summary_parts.push(format!("**{sent}** {}", g.meta().short_name)),
            Err(e) => {
                warn!(
                    "Ошибка доставки новостей {} для {guild_id}: {e}",
                    g.meta().short_name
                );
                failed_games.push(g.meta().short_name);
            }
        }
    }

    let msg = if summary_parts.is_empty() && failed_games.is_empty() {
        match locale {
            BotLocale::Ru => "⚠️ Для выбранных игр не привязаны каналы. Используйте `/game <игра> news_channel:#канал`.".to_string(),
            BotLocale::En => "⚠️ No channels are configured for the selected games. Use `/game <game> news_channel:#channel`.".to_string(),
        }
    } else {
        let cache_note = if reset {
            match (locale, target.as_game()) {
                (BotLocale::Ru, None) => " (кэш выбранных игр очищен)".to_string(),
                (BotLocale::Ru, Some(g)) => format!(" (кэш {} очищен)", g.meta().short_name),
                (BotLocale::En, None) => " (selected game caches cleared)".to_string(),
                (BotLocale::En, Some(g)) => format!(" ({} cache cleared)", g.meta().short_name),
            }
        } else {
            String::new()
        };
        let joined = if summary_parts.is_empty() {
            "0".to_string()
        } else {
            summary_parts.join(", ")
        };
        let err_suffix = if failed_games.is_empty() {
            String::new()
        } else {
            let errs = failed_games.join(", ");
            match locale {
                BotLocale::Ru => format!("\n⚠️ Ошибка загрузки/доставки: {errs}."),
                BotLocale::En => format!("\n⚠️ Failed to fetch/deliver: {errs}."),
            }
        };
        match locale {
            BotLocale::Ru => {
                format!("✅ Проверка завершена{cache_note}: отправлено {joined}.{err_suffix}")
            }
            BotLocale::En => {
                format!("✅ Check complete{cache_note}: posted {joined}.{err_suffix}")
            }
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

    let raw_cup_name = match title {
        Some(t) if !t.trim().is_empty() => t,
        _ => match ctx.data().providers.riot.fetch_upcoming_clash().await {
            Ok(events) if !events.is_empty() => events[0].cup_title.clone(),
            _ => default_cup.to_string(),
        },
    };
    let cup_name = normalize_lfg_title_raw(&raw_cup_name);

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
                    guild_id: ctx.guild_id(),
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
        .providers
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
    let events = ctx.data().providers.riot.fetch_upcoming_clash().await?;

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
