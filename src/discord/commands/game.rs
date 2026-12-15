use crate::discord::commands::setup::LolFilterChoice;
use crate::discord::{resolve_ctx_locale, Context};
use crate::error::BotError;
use crate::models::Game;
use crate::storage::{BotLocale, LolNewsFilter};
use serenity::all::{Channel, ChannelId};

/// Configure news channels per game (or inspect bound channels with /game list)
#[poise::command(
    slash_command,
    guild_only,
    required_permissions = "ADMINISTRATOR",
    subcommands("lol", "valorant", "overwatch", "deadlock", "cs2", "dota2", "list"),
    subcommand_required
)]
pub async fn game(_ctx: Context<'_>) -> Result<(), BotError> {
    Ok(())
}

/// Configure League of Legends news, Clash voice channel, and news filter
#[poise::command(slash_command, guild_only, required_permissions = "ADMINISTRATOR")]
pub async fn lol(
    ctx: Context<'_>,
    #[description = "Text channel for LoL news, Clash, and server status"]
    #[channel_types("Text")]
    news_channel: Option<Channel>,
    #[description = "Voice channel for scheduled Clash events"]
    #[channel_types("Voice")]
    clash_voice: Option<Channel>,
    #[description = "Which LoL news categories to publish"] lol_filter: Option<LolFilterChoice>,
    #[description = "Unbind LoL news and Clash channels (default: false)"] disable: Option<bool>,
) -> Result<(), BotError> {
    let guild_id = ctx.guild_id().expect("Guild-only command");
    let disable_game = disable.unwrap_or(false);

    let settings = ctx
        .data()
        .store
        .update_guild_settings(guild_id, |s| {
            if disable_game {
                s.lol_channel = None;
                s.clash_voice_channel = None;
            } else {
                if let Some(ch) = &news_channel {
                    s.lol_channel = Some(ch.id());
                }
                if let Some(ch) = &clash_voice {
                    s.clash_voice_channel = Some(ch.id());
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

    let locale = resolve_ctx_locale(ctx).await;
    let empty = empty_channel_label(locale);
    let fmt_ch = |id: Option<ChannelId>| {
        id.map(|c| format!("<#{c}>"))
            .unwrap_or_else(|| empty.to_string())
    };

    let msg = match locale {
        BotLocale::Ru => {
            let filter_label = match settings.lol_news_filter {
                LolNewsFilter::All => "Все новости LoL",
                LolNewsFilter::PatchAndDevOnly => "Только патчноуты и разработка",
            };
            format!(
                "**Настройки League of Legends:**\n\
- Канал новостей, Clash и статуса: {}\n\
- Голосовой канал Clash: {}\n\
- Фильтр новостей: **{filter_label}**",
                fmt_ch(settings.lol_channel),
                fmt_ch(settings.clash_voice_channel),
            )
        }
        BotLocale::En => {
            let filter_label = match settings.lol_news_filter {
                LolNewsFilter::All => "All LoL news",
                LolNewsFilter::PatchAndDevOnly => "Patch notes & dev blogs only",
            };
            format!(
                "**League of Legends settings:**\n\
- News, Clash & status channel: {}\n\
- Clash voice channel: {}\n\
- News filter: **{filter_label}**",
                fmt_ch(settings.lol_channel),
                fmt_ch(settings.clash_voice_channel),
            )
        }
    };

    ctx.say(msg).await?;
    Ok(())
}

/// Configure VALORANT patch notes and news channel
#[poise::command(slash_command, guild_only, required_permissions = "ADMINISTRATOR")]
pub async fn valorant(
    ctx: Context<'_>,
    #[description = "Text channel for VALORANT updates"]
    #[channel_types("Text")]
    news_channel: Option<Channel>,
    #[description = "Unbind VALORANT news channel (default: false)"] disable: Option<bool>,
) -> Result<(), BotError> {
    configure_simple_game(ctx, Game::Valorant, news_channel, disable).await
}

/// Configure Overwatch 2 patch notes and news channel
#[poise::command(slash_command, guild_only, required_permissions = "ADMINISTRATOR")]
pub async fn overwatch(
    ctx: Context<'_>,
    #[description = "Text channel for Overwatch 2 updates"]
    #[channel_types("Text")]
    news_channel: Option<Channel>,
    #[description = "Unbind Overwatch 2 news channel (default: false)"] disable: Option<bool>,
) -> Result<(), BotError> {
    configure_simple_game(ctx, Game::Overwatch2, news_channel, disable).await
}

/// Configure Deadlock patch notes and news channel
#[poise::command(slash_command, guild_only, required_permissions = "ADMINISTRATOR")]
pub async fn deadlock(
    ctx: Context<'_>,
    #[description = "Text channel for Deadlock updates"]
    #[channel_types("Text")]
    news_channel: Option<Channel>,
    #[description = "Unbind Deadlock news channel (default: false)"] disable: Option<bool>,
) -> Result<(), BotError> {
    configure_simple_game(ctx, Game::Deadlock, news_channel, disable).await
}

/// Configure Counter-Strike 2 patch notes and news channel
#[poise::command(slash_command, guild_only, required_permissions = "ADMINISTRATOR")]
pub async fn cs2(
    ctx: Context<'_>,
    #[description = "Text channel for Counter-Strike 2 updates"]
    #[channel_types("Text")]
    news_channel: Option<Channel>,
    #[description = "Unbind CS2 news channel (default: false)"] disable: Option<bool>,
) -> Result<(), BotError> {
    configure_simple_game(ctx, Game::CounterStrike2, news_channel, disable).await
}

/// Configure Dota 2 patch notes and news channel
#[poise::command(slash_command, guild_only, required_permissions = "ADMINISTRATOR")]
pub async fn dota2(
    ctx: Context<'_>,
    #[description = "Text channel for Dota 2 updates"]
    #[channel_types("Text")]
    news_channel: Option<Channel>,
    #[description = "Unbind Dota 2 news channel (default: false)"] disable: Option<bool>,
) -> Result<(), BotError> {
    configure_simple_game(ctx, Game::Dota2, news_channel, disable).await
}

/// Show all configured game news channels on this server
#[poise::command(slash_command, guild_only, required_permissions = "ADMINISTRATOR")]
pub async fn list(ctx: Context<'_>) -> Result<(), BotError> {
    let guild_id = ctx.guild_id().expect("Guild-only command");
    let settings = ctx
        .data()
        .store
        .guild_settings(guild_id)
        .await
        .unwrap_or_default();
    let locale = resolve_ctx_locale(ctx).await;
    let empty = empty_channel_label(locale);

    let mut lines = Vec::new();
    for g in Game::ALL {
        let meta = g.meta();
        let ch = settings
            .channel_for(g)
            .map(|c| format!("<#{c}>"))
            .unwrap_or_else(|| empty.to_string());
        lines.push(format!(
            "- {} **{}**: {ch}",
            meta.presence_emoji, meta.display_name
        ));
    }

    let clash_ch = settings
        .clash_voice_channel
        .map(|c| format!("<#{c}>"))
        .unwrap_or_else(|| empty.to_string());

    let msg = match locale {
        BotLocale::Ru => format!(
            "**Привязанные каналы игр:**\n{}\n- 🏆 **Голосовой канал Clash**: {clash_ch}\n-# Настройка канала: `/game <игра> news_channel:#канал`",
            lines.join("\n")
        ),
        BotLocale::En => format!(
            "**Configured game channels:**\n{}\n- 🏆 **Clash voice channel**: {clash_ch}\n-# Configure a game: `/game <game> news_channel:#channel`",
            lines.join("\n")
        ),
    };

    ctx.say(msg).await?;
    Ok(())
}

async fn configure_simple_game(
    ctx: Context<'_>,
    game: Game,
    news_channel: Option<Channel>,
    disable: Option<bool>,
) -> Result<(), BotError> {
    let guild_id = ctx.guild_id().expect("Guild-only command");
    let disable_game = disable.unwrap_or(false);

    let settings = ctx
        .data()
        .store
        .update_guild_settings(guild_id, |s| {
            if disable_game {
                s.set_channel(game, None);
            } else if let Some(ch) = &news_channel {
                s.set_channel(game, Some(ch.id()));
            }
        })
        .await?;

    let locale = resolve_ctx_locale(ctx).await;
    let meta = game.meta();
    let ch_text = settings
        .channel_for(game)
        .map(|c| format!("<#{c}>"))
        .unwrap_or_else(|| empty_channel_label(locale).to_string());

    let msg = match (locale, disable_game) {
        (BotLocale::Ru, true) => {
            format!("✅ Уведомления для **{}** отключены.", meta.display_name)
        }
        (BotLocale::Ru, false) => format!(
            "{} Канал новостей для **{}**: {ch_text}",
            meta.presence_emoji, meta.display_name
        ),
        (BotLocale::En, true) => {
            format!("✅ Notifications for **{}** disabled.", meta.display_name)
        }
        (BotLocale::En, false) => format!(
            "{} News channel for **{}**: {ch_text}",
            meta.presence_emoji, meta.display_name
        ),
    };

    ctx.say(msg).await?;
    Ok(())
}

fn empty_channel_label(locale: BotLocale) -> &'static str {
    match locale {
        BotLocale::Ru => "*не задан*",
        BotLocale::En => "*not set*",
    }
}
