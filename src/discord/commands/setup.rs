use crate::discord::{Context, resolve_ctx_locale};
use crate::error::BotError;
use crate::models::Game;
use crate::storage::{BotLocale, LolNewsFilter};
use serenity::all::{ChannelId, CreateAllowedMentions, Role, RoleId};

#[derive(Debug, Clone, Copy, poise::ChoiceParameter)]
pub enum LolFilterChoice {
    #[name = "All LoL news"]
    All,
    #[name = "Patch notes & dev blogs only"]
    PatchAndDevOnly,
}

#[derive(Debug, Clone, Copy, poise::ChoiceParameter)]
pub enum LanguageChoice {
    #[name = "English"]
    En,
    #[name = "Русский (Russian)"]
    Ru,
}

impl From<LanguageChoice> for BotLocale {
    fn from(choice: LanguageChoice) -> Self {
        match choice {
            LanguageChoice::En => BotLocale::En,
            LanguageChoice::Ru => BotLocale::Ru,
        }
    }
}

/// Set the server language for bot replies, news, server status, and rotations
#[poise::command(slash_command, guild_only, required_permissions = "ADMINISTRATOR")]
pub async fn language(
    ctx: Context<'_>,
    #[description = "Language for news, Riot API data, and bot messages"] language: LanguageChoice,
) -> Result<(), BotError> {
    let guild_id = ctx.guild_id().expect("Guild-only command");
    let next_locale: BotLocale = language.into();

    ctx.data()
        .store
        .update_guild_settings(guild_id, |s| {
            s.locale = next_locale;
        })
        .await?;

    let msg = match next_locale {
        BotLocale::En => {
            "✅ Server language set to **English** (`en-us`).\n\
            All bot replies, Riot server status, champion rotations, and future localized game news will be in English.\n\
            -# Tip: run `/news game:League of Legends reset_cache:True` if you want to repost the latest articles right away."
        }
        BotLocale::Ru => {
            "✅ Язык сервера переключён на **Русский** (`ru-ru`).\n\
            Ответы бота, статус серверов Riot, ротация чемпионов и локализованные новости игр теперь будут на русском.\n\
            -# Подсказка: выполните `/news game:League of Legends reset_cache:True`, чтобы сразу перевыгрузить свежие новости на русском."
        }
    };

    ctx.say(msg).await?;
    Ok(())
}

/// Configure server-wide roles, auto-threads, and language (use /game for game channels)
#[poise::command(slash_command, guild_only, required_permissions = "ADMINISTRATOR")]
pub async fn setup(
    ctx: Context<'_>,
    #[description = "Server language for bot replies and localized feeds"] language: Option<
        LanguageChoice,
    >,
    #[description = "Role to ping on major patch notes"] patch_role: Option<Role>,
    #[description = "Role to ping on Clash announcements and reminders"] clash_role: Option<Role>,
    #[description = "Role allowed to use voice TTS"] tts_role: Option<Role>,
    #[description = "Create discussion threads under major patch notes"] auto_threads: Option<bool>,
    #[description = "Clear omitted roles (default: false)"] clear_roles: Option<bool>,
) -> Result<(), BotError> {
    let guild_id = ctx.guild_id().expect("Guild-only command");
    let reset_roles = clear_roles.unwrap_or(false);

    let settings = ctx
        .data()
        .store
        .update_guild_settings(guild_id, |s| {
            if reset_roles {
                s.patch_role = patch_role.as_ref().map(|r| r.id);
                s.clash_role = clash_role.as_ref().map(|r| r.id);
                s.tts_role = tts_role.as_ref().map(|r| r.id);
            } else {
                if let Some(role) = &patch_role {
                    s.patch_role = Some(role.id);
                }
                if let Some(role) = &clash_role {
                    s.clash_role = Some(role.id);
                }
                if let Some(role) = &tts_role {
                    s.tts_role = Some(role.id);
                }
            }

            if let Some(threads) = auto_threads {
                s.auto_threads = threads;
            }

            if let Some(lang) = language {
                s.locale = lang.into();
            }
        })
        .await?;

    let locale = if language.is_some() {
        settings.locale
    } else {
        resolve_ctx_locale(ctx).await
    };

    let empty_ch = match locale {
        BotLocale::Ru => "*не задан*",
        BotLocale::En => "*not set*",
    };
    let fmt_ch = |id: Option<ChannelId>| {
        id.map(|c| format!("<#{c}>"))
            .unwrap_or_else(|| empty_ch.into())
    };
    let fmt_role = |id: Option<RoleId>, empty_label: &str| {
        id.map(|r| format!("<@&{r}>"))
            .unwrap_or_else(|| empty_label.into())
    };

    let game_lines: Vec<String> = Game::ALL
        .iter()
        .map(|&g| {
            let meta = g.meta();
            format!(
                "- {} {}: {}",
                meta.presence_emoji,
                meta.short_name,
                fmt_ch(settings.channel_for(g))
            )
        })
        .collect();

    let response = match locale {
        BotLocale::Ru => {
            let filter_label = match settings.lol_news_filter {
                LolNewsFilter::All => "Все новости LoL",
                LolNewsFilter::PatchAndDevOnly => "Только патчноуты и разработка",
            };
            format!(
                "**Настройки PatchPulse для этого сервера:**\n\
- Язык сервера: **{}** (`{}`)\n\
- Пинг на патчноуты: {}\n\
- Пинг на Clash: {}\n\
- Доступ к TTS: {}\n\
- Авто-ветки под патчами: **{}**\n\
- Фильтр новостей LoL: **{}**\n\
- Канал Clash (текст): {}\n\
- Голосовой канал Clash: {}\n\
\n**Каналы игр** (настройка через `/game lol news`, `/game lol clash`, `/game <игра>`):\n{}",
                settings.locale.display_name(),
                settings.locale.riot_news_locale(),
                fmt_role(settings.patch_role, "*без пинга*"),
                fmt_role(settings.clash_role, "*без пинга*"),
                fmt_role(settings.tts_role, "*все участники*"),
                if settings.auto_threads {
                    "вкл"
                } else {
                    "выкл"
                },
                filter_label,
                fmt_ch(settings.clash_channel),
                fmt_ch(settings.clash_voice_channel),
                game_lines.join("\n"),
            )
        }
        BotLocale::En => {
            let filter_label = match settings.lol_news_filter {
                LolNewsFilter::All => "All LoL news",
                LolNewsFilter::PatchAndDevOnly => "Patch notes & dev blogs only",
            };
            format!(
                "**PatchPulse settings for this server:**\n\
- Server language: **{}** (`{}`)\n\
- Patch notes ping: {}\n\
- Clash ping: {}\n\
- TTS access role: {}\n\
- Auto-threads on patches: **{}**\n\
- LoL news filter: **{}**\n\
- Clash text channel: {}\n\
- Clash voice channel: {}\n\
\n**Game channels** (configure via `/game lol news`, `/game lol clash`, `/game <game>`):\n{}",
                settings.locale.display_name(),
                settings.locale.riot_news_locale(),
                fmt_role(settings.patch_role, "*no ping*"),
                fmt_role(settings.clash_role, "*no ping*"),
                fmt_role(settings.tts_role, "*everyone*"),
                if settings.auto_threads { "on" } else { "off" },
                filter_label,
                fmt_ch(settings.clash_channel),
                fmt_ch(settings.clash_voice_channel),
                game_lines.join("\n"),
            )
        }
    };

    ctx.send(
        poise::CreateReply::default()
            .content(response)
            .allowed_mentions(CreateAllowedMentions::new().empty_roles().empty_users()),
    )
    .await?;
    Ok(())
}
