use crate::discord::Context;
use crate::error::BotError;
use crate::storage::LolNewsFilter;
use serenity::all::{Channel, ChannelId, Role, RoleId};

#[derive(Debug, Clone, Copy, poise::ChoiceParameter)]
pub enum LolFilterChoice {
    #[name = "Все новости LoL"]
    All,
    #[name = "Только патчноуты и разработка"]
    PatchAndDevOnly,
}

/// Настроить каналы, роли для пинга, TTS-доступ, ветки и фильтры новостей
#[poise::command(slash_command, guild_only, required_permissions = "ADMINISTRATOR")]
#[allow(clippy::too_many_arguments)]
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

    #[description = "Текстовый канал для патчноутов Counter-Strike 2"]
    #[channel_types("Text")]
    cs2_channel: Option<Channel>,

    #[description = "Роль для пинга при выходе патчноутов"] patch_role: Option<Role>,

    #[description = "Роль для пинга на анонсы и напоминания Clash"] clash_role: Option<Role>,

    #[description = "Роль, которой разрешено озвучивать текст через TTS"] tts_role: Option<Role>,

    #[description = "Какие новости LoL публиковать"] lol_filter: Option<LolFilterChoice>,

    #[description = "Создавать ветки обсуждения под патчноутами"] auto_threads: Option<bool>,

    #[description = "Сбросить невыбранные каналы и роли (по умолчанию: нет)"] clear_unset: Option<
        bool,
    >,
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
                s.cs2_channel = cs2_channel.as_ref().map(|c| c.id());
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
        })
        .await?;

    let fmt_ch = |id: Option<ChannelId>| {
        id.map(|c| format!("<#{c}>"))
            .unwrap_or_else(|| "*не задан*".into())
    };
    let fmt_role = |id: Option<RoleId>, empty_label: &str| {
        id.map(|r| format!("<@&{r}>"))
            .unwrap_or_else(|| empty_label.into())
    };
    let filter_label = match settings.lol_news_filter {
        LolNewsFilter::All => "Все новости LoL",
        LolNewsFilter::PatchAndDevOnly => "Только патчноуты и разработка",
    };

    ctx.say(format!(
        "**Текущие настройки PatchPulse для этого сервера:**\n\
- Новости, Clash и статус LoL: {}\n\
- Голосовой канал Clash: {}\n\
- Новости Deadlock: {}\n\
- Новости CS2: {}\n\
- Пинг на патчноуты: {}\n\
- Пинг на Clash: {}\n\
- Доступ к TTS: {}\n\
- Авто-ветки под патчами: **{}**\n\
- Фильтр новостей LoL: **{}**",
        fmt_ch(settings.lol_channel),
        fmt_ch(settings.clash_voice_channel),
        fmt_ch(settings.deadlock_channel),
        fmt_ch(settings.cs2_channel),
        fmt_role(settings.patch_role, "*без пинга*"),
        fmt_role(settings.clash_role, "*без пинга*"),
        fmt_role(settings.tts_role, "*все участники*"),
        if settings.auto_threads {
            "вкл"
        } else {
            "выкл"
        },
        filter_label,
    ))
    .await?;

    Ok(())
}
