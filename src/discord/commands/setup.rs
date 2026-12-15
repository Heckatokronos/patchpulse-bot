use crate::discord::{resolve_ctx_locale, Context};
use crate::error::BotError;
use crate::storage::{BotLocale, LolNewsFilter};
use serenity::all::{Channel, ChannelId, Role, RoleId};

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

/// Set the server language for bot replies, LoL news, server status, and rotations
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
        BotLocale::En => "✅ Server language set to **English** (`en-us`).\n\
            All bot replies, Riot server status, champion rotations, and future League of Legends news will be in English.\n\
            -# Tip: run `/news game:League of Legends reset_cache:True` if you want to repost the latest LoL articles right away.",
        BotLocale::Ru => "✅ Язык сервера переключён на **Русский** (`ru-ru`).\n\
            Ответы бота, статус серверов Riot, ротация чемпионов и новые новости League of Legends теперь будут на русском.\n\
            -# Подсказка: выполните `/news game:League of Legends reset_cache:True`, чтобы сразу перевыгрузить свежие новости LoL на русском.",
    };

    ctx.say(msg).await?;
    Ok(())
}

/// Configure game channels, ping roles, TTS access, threads, news filter, and server language
#[poise::command(slash_command, guild_only, required_permissions = "ADMINISTRATOR")]
#[allow(clippy::too_many_arguments)]
pub async fn setup(
    ctx: Context<'_>,
    #[description = "Text channel for LoL news, Clash, and server status"]
    #[channel_types("Text")]
    lol_channel: Option<Channel>,

    #[description = "Voice channel for scheduled Clash events (optional)"]
    #[channel_types("Voice")]
    clash_voice: Option<Channel>,

    #[description = "Text channel for Deadlock patch notes"]
    #[channel_types("Text")]
    deadlock_channel: Option<Channel>,

    #[description = "Text channel for Counter-Strike 2 patch notes"]
    #[channel_types("Text")]
    cs2_channel: Option<Channel>,

    #[description = "Text channel for Dota 2 patch notes and news"]
    #[channel_types("Text")]
    dota2_channel: Option<Channel>,

    #[description = "Text channel for Overwatch 2 patch notes and news"]
    #[channel_types("Text")]
    overwatch_channel: Option<Channel>,

    #[description = "Text channel for VALORANT patch notes and news"]
    #[channel_types("Text")]
    valorant_channel: Option<Channel>,

    #[description = "Role to ping on major patch notes"] patch_role: Option<Role>,

    #[description = "Role to ping on Clash announcements and reminders"] clash_role: Option<Role>,

    #[description = "Role allowed to use voice TTS"] tts_role: Option<Role>,

    #[description = "Which LoL news categories to publish"] lol_filter: Option<LolFilterChoice>,

    #[description = "Create discussion threads under major patch notes"] auto_threads: Option<bool>,

    #[description = "Server language for bot replies and Riot API data"] language: Option<
        LanguageChoice,
    >,

    #[description = "Clear omitted channels and roles (default: false)"] clear_unset: Option<bool>,
) -> Result<(), BotError> {
    let guild_id = ctx.guild_id().expect("Guild-only command");
    let reset_missing = clear_unset.unwrap_or(false);

    let settings = ctx
        .data()
        .store
        .update_guild_settings(guild_id, |s| {
            if reset_missing {
                s.lol_channel = lol_channel.as_ref().map(|c| c.id());
                s.clash_voice_channel = clash_voice.as_ref().map(|c| c.id());
                s.deadlock_channel = deadlock_channel.as_ref().map(|c| c.id());
                s.cs2_channel = cs2_channel.as_ref().map(|c| c.id());
                s.dota2_channel = dota2_channel.as_ref().map(|c| c.id());
                s.overwatch_channel = overwatch_channel.as_ref().map(|c| c.id());
                s.valorant_channel = valorant_channel.as_ref().map(|c| c.id());
                s.patch_role = patch_role.as_ref().map(|r| r.id);
                s.clash_role = clash_role.as_ref().map(|r| r.id);
                s.tts_role = tts_role.as_ref().map(|r| r.id);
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
                if let Some(ch) = &cs2_channel {
                    s.cs2_channel = Some(ch.id());
                }
                if let Some(ch) = &dota2_channel {
                    s.dota2_channel = Some(ch.id());
                }
                if let Some(ch) = &overwatch_channel {
                    s.overwatch_channel = Some(ch.id());
                }
                if let Some(ch) = &valorant_channel {
                    s.valorant_channel = Some(ch.id());
                }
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

            if let Some(filter) = lol_filter {
                s.lol_news_filter = match filter {
                    LolFilterChoice::All => LolNewsFilter::All,
                    LolFilterChoice::PatchAndDevOnly => LolNewsFilter::PatchAndDevOnly,
                };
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

    let response = match locale {
        BotLocale::Ru => {
            let filter_label = match settings.lol_news_filter {
                LolNewsFilter::All => "Все новости LoL",
                LolNewsFilter::PatchAndDevOnly => "Только патчноуты и разработка",
            };
            format!(
                "**Текущие настройки PatchPulse для этого сервера:**\n\
- Язык сервера: **{}** (`{}`)\n\
- Новости, Clash и статус LoL: {}\n\
- Голосовой канал Clash: {}\n\
- Новости Deadlock: {}\n\
- Новости CS2: {}\n\
- Новости Dota 2: {}\n\
- Новости Overwatch 2: {}\n\
- Новости VALORANT: {}\n\
- Пинг на патчноуты: {}\n\
- Пинг на Clash: {}\n\
- Доступ к TTS: {}\n\
- Авто-ветки под патчами: **{}**\n\
- Фильтр новостей LoL: **{}**",
                settings.locale.display_name(),
                settings.locale.riot_news_locale(),
                fmt_ch(settings.lol_channel),
                fmt_ch(settings.clash_voice_channel),
                fmt_ch(settings.deadlock_channel),
                fmt_ch(settings.cs2_channel),
                fmt_ch(settings.dota2_channel),
                fmt_ch(settings.overwatch_channel),
                fmt_ch(settings.valorant_channel),
                fmt_role(settings.patch_role, "*без пинга*"),
                fmt_role(settings.clash_role, "*без пинга*"),
                fmt_role(settings.tts_role, "*все участники*"),
                if settings.auto_threads {
                    "вкл"
                } else {
                    "выкл"
                },
                filter_label,
            )
        }
        BotLocale::En => {
            let filter_label = match settings.lol_news_filter {
                LolNewsFilter::All => "All LoL news",
                LolNewsFilter::PatchAndDevOnly => "Patch notes & dev blogs only",
            };
            format!(
                "**Current PatchPulse settings for this server:**\n\
- Server language: **{}** (`{}`)\n\
- LoL news, Clash & status: {}\n\
- Clash voice channel: {}\n\
- Deadlock news: {}\n\
- CS2 news: {}\n\
- Dota 2 news: {}\n\
- Overwatch 2 news: {}\n\
- VALORANT news: {}\n\
- Patch notes ping: {}\n\
- Clash ping: {}\n\
- TTS access role: {}\n\
- Auto-threads on patches: **{}**\n\
- LoL news filter: **{}**",
                settings.locale.display_name(),
                settings.locale.riot_news_locale(),
                fmt_ch(settings.lol_channel),
                fmt_ch(settings.clash_voice_channel),
                fmt_ch(settings.deadlock_channel),
                fmt_ch(settings.cs2_channel),
                fmt_ch(settings.dota2_channel),
                fmt_ch(settings.overwatch_channel),
                fmt_ch(settings.valorant_channel),
                fmt_role(settings.patch_role, "*no ping*"),
                fmt_role(settings.clash_role, "*no ping*"),
                fmt_role(settings.tts_role, "*everyone*"),
                if settings.auto_threads { "on" } else { "off" },
                filter_label,
            )
        }
    };

    ctx.say(response).await?;
    Ok(())
}
