use super::interactions::{build_lfg_components, build_lfg_embed};
use super::publisher::DiscordPublisher;
use super::tts::{speak_text_for_user, TtsVoice};
use super::Context;
use crate::error::BotError;
use crate::storage::LolNewsFilter;
use serenity::all::{Channel, ChannelId, CreateEmbed, CreateEmbedFooter, Role, RoleId};
use std::collections::HashMap;
use std::sync::atomic::Ordering;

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

#[derive(Debug, Clone, Copy, poise::ChoiceParameter)]
pub enum LolFilterChoice {
    #[name = "Все новости LoL"]
    All,
    #[name = "Только патчноуты и разработка"]
    PatchAndDevOnly,
}

/// Выбрать голос для озвучки сообщений (TTS)
#[poise::command(slash_command)]
pub async fn voice(
    ctx: Context<'_>,
    #[description = "Выберите голос для озвучки"] preset: TtsVoice,
) -> Result<(), BotError> {
    ctx.data()
        .store
        .set_user_voice(ctx.author().id, preset.edge_id().to_string())
        .await?;

    ctx.send(
        poise::CreateReply::default()
            .content(format!(
                "🗣️ Выбран голос: **{}** (`{}`)",
                preset.display_name(),
                preset.edge_id()
            ))
            .ephemeral(true),
    )
    .await?;
    Ok(())
}

/// Озвучить текст в вашем текущем голосовом канале
#[poise::command(slash_command, guild_only)]
pub async fn say(
    ctx: Context<'_>,
    #[description = "Текст, который должен произнести бот"] text: String,
) -> Result<(), BotError> {
    ctx.defer_ephemeral().await?;

    match speak_text_for_user(
        ctx.serenity_context(),
        &ctx.data().store,
        ctx.author().id,
        &text,
    )
    .await
    {
        Ok((_, ch_id)) => {
            ctx.say(format!("🔊 Озвучено в <#{ch_id}>.")).await?;
        }
        Err(e) => {
            ctx.say(format!("❌ {e}")).await?;
        }
    }
    Ok(())
}

/// Отключить бота от голосового канала
#[poise::command(slash_command, guild_only)]
pub async fn leave(ctx: Context<'_>) -> Result<(), BotError> {
    let guild_id = ctx.guild_id().expect("Команда только для сервера");
    if let Some(manager) = songbird::get(ctx.serenity_context()).await {
        if manager.get(guild_id).is_some() {
            let _ = manager.remove(guild_id).await;
            ctx.say("👋 Вышел из голосового канала.").await?;
            return Ok(());
        }
    }
    ctx.say("Я сейчас не нахожусь в голосовом канале.").await?;
    Ok(())
}

/// Настроить каналы, роли для пинга, TTS-доступ, ветки и фильтры новостей
#[poise::command(
    slash_command,
    guild_only,
    required_permissions = "ADMINISTRATOR"
)]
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
         • Новости, Clash и статус LoL: {}\n\
         • Голосовой канал Clash: {}\n\
         • Новости Deadlock: {}\n\
         • Новости CS2: {}\n\
         • Пинг на патчноуты: {}\n\
         • Пинг на Clash: {}\n\
         • Доступ к TTS: {}\n\
         • Авто-ветки под патчами: **{}**\n\
         • Фильтр новостей LoL: **{}**",
        fmt_ch(settings.lol_channel),
        fmt_ch(settings.clash_voice_channel),
        fmt_ch(settings.deadlock_channel),
        fmt_ch(settings.cs2_channel),
        fmt_role(settings.patch_role, "*без пинга*"),
        fmt_role(settings.clash_role, "*без пинга*"),
        fmt_role(settings.tts_role, "*отключено*"),
        if settings.auto_threads { "вкл" } else { "выкл" },
        filter_label,
    ))
    .await?;

    Ok(())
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
    let interactions = &ctx.data().interactions;
    let mut lol_sent = 0usize;
    let mut deadlock_sent = 0usize;
    let mut cs2_sent = 0usize;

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
            publisher
                .publish_news(&settings, &article, interactions)
                .await?;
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
            publisher
                .publish_news(&settings, &article, interactions)
                .await?;
            ctx.data().store.mark_news_seen(guild_id, article.url).await?;
            deadlock_sent += 1;
        }
    }

    if matches!(target, NewsTarget::All | NewsTarget::Cs2) && settings.cs2_channel.is_some() {
        let articles = ctx.data().cs2.fetch_latest_news(5).await?;
        for article in articles.into_iter().rev() {
            if !reset && ctx.data().store.is_news_seen(guild_id, &article.url).await {
                continue;
            }
            publisher
                .publish_news(&settings, &article, interactions)
                .await?;
            ctx.data().store.mark_news_seen(guild_id, article.url).await?;
            cs2_sent += 1;
        }
    }

    let cache_note = if reset {
        " (кэш этого сервера очищен)"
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

    let embed = CreateEmbed::new()
        .title("🔄 Бесплатная ротация чемпионов League of Legends")
        .field(
            format!("Основной пул ({}):", rot.free_champions.len()),
            rot.free_champions.join(", "),
            false,
        )
        .field(
            format!("Для новичков (до {} уровня):", rot.max_new_player_level),
            rot.new_player_champions.join(", "),
            false,
        )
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

/// Диагностика состояния бота, аптайма и API (только для администраторов)
#[poise::command(
    slash_command,
    guild_only,
    required_permissions = "ADMINISTRATOR"
)]
pub async fn health(ctx: Context<'_>) -> Result<(), BotError> {
    ctx.defer_ephemeral().await?;

    let metrics = &ctx.data().metrics;
    let uptime_secs = metrics.started_at.elapsed().as_secs();
    let hours = uptime_secs / 3600;
    let mins = (uptime_secs % 3600) / 60;
    let secs = uptime_secs % 60;

    let cycles = metrics.poll_cycles.load(Ordering::Relaxed);
    let errors = metrics.poll_errors.load(Ordering::Relaxed);
    let key_invalid = metrics.riot_key_invalid.load(Ordering::Relaxed);

    let last_poll = metrics
        .last_poll_at
        .lock()
        .ok()
        .and_then(|g| *g)
        .map(|dt| format!("<t:{}:R>", dt.timestamp()))
        .unwrap_or_else(|| "*ещё не выполнялся*".to_string());

    let guilds_count = ctx.data().store.all_guild_settings().await.len();
    let state_bytes = ctx.data().store.file_size_bytes().await;
    let cached_articles = ctx.data().riot.article_cache.read().await.len();

    let key_status = if key_invalid {
        "❌ Недействителен / протух (401/403)"
    } else {
        "✅ Активен"
    };

    let embed = CreateEmbed::new()
        .title("🩺 Диагностика PatchPulse v0.5.0")
        .description(format!(
            "• **Аптайм:** {hours}ч {mins}м {secs}с\n\
             • **Последний цикл опроса:** {last_poll}\n\
             • **Циклов / ошибок API:** {cycles} / {errors}\n\
             • **Статус Riot API Key:** {key_status}\n\
             • **Подключено серверов:** {guilds_count}\n\
             • **Статей в RAM-кэше:** {cached_articles}\n\
             • **Размер `state.json`:** {:.1} КБ",
            state_bytes as f64 / 1024.0
        ))
        .color(if key_invalid { 0xED4245 } else { 0x57F287 });

    ctx.send(
        poise::CreateReply::default()
            .embed(embed)
            .ephemeral(true),
    )
    .await?;

    Ok(())
}
