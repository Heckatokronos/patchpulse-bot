pub mod commands;
pub mod components_v2;
pub mod interactions;
pub mod publisher;
pub mod tts;

use crate::config::Config;
use crate::error::BotError;
use crate::models::BotMetrics;
use crate::providers::NewsProviders;
use crate::storage::{BotLocale, StateStore};
use interactions::InteractionStore;
use publisher::NewsDeliveryGate;
use serenity::all::{
    ActivityData, EventHandler, Guild, Interaction, Message, OnlineStatus, Ready, ResumedEvent,
    ShardMessenger, UnavailableGuild, VoiceState,
};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use tokio::sync::watch;
use tokio::time::{Duration, MissedTickBehavior, interval, sleep};
use tracing::{error, info, warn};
use tts::VoiceTracker;

pub struct AppState {
    pub cfg: Arc<Config>,
    pub providers: Arc<NewsProviders>,
    pub store: Arc<StateStore>,
    pub interactions: Arc<InteractionStore>,
    pub delivery_gate: Arc<NewsDeliveryGate>,
    pub metrics: Arc<BotMetrics>,
    pub voice_tracker: Arc<VoiceTracker>,
}

pub type Context<'a> = poise::Context<'a, AppState, BotError>;

/// Определяет локаль ответа: на сервере - из настроек сервера (по умолчанию En),
/// в личных сообщениях - по локали Discord-клиента пользователя.
pub async fn resolve_ctx_locale(ctx: Context<'_>) -> BotLocale {
    match ctx.guild_id() {
        Some(gid) => ctx.data().store.guild_locale(gid).await,
        None => BotLocale::from_discord_locale(ctx.locale()),
    }
}

pub struct ComponentHandler {
    pub cfg: Arc<Config>,
    pub providers: Arc<NewsProviders>,
    pub store: Arc<StateStore>,
    pub interactions: Arc<InteractionStore>,
    pub metrics: Arc<BotMetrics>,
    pub voice_tracker: Arc<VoiceTracker>,
    pub shutdown_rx: watch::Receiver<bool>,
    pub background_started: AtomicBool,
    pub live_shard: Arc<RwLock<Option<ShardMessenger>>>,
    pub presence_idx: Arc<AtomicUsize>,
}

fn push_next_presence(shard: &ShardMessenger, metrics: &BotMetrics, idx: &AtomicUsize) {
    let pool = metrics.presence_pool();
    if !pool.is_empty() {
        let current = idx.fetch_add(1, Ordering::Relaxed);
        let status_text = &pool[current % pool.len()];
        shard.set_presence(
            Some(ActivityData::custom(status_text)),
            OnlineStatus::Online,
        );
    }
}

#[serenity::async_trait]
impl EventHandler for ComponentHandler {
    async fn ready(&self, ctx: serenity::all::Context, ready: Ready) {
        info!("Discord подключён как {}", ready.user.name);

        // Обновляем живой ShardMessenger при каждом ready (в том числе после реконнекта),
        // чтобы ротатор статуса никогда не писал в закрытый канал старого шарда.
        if let Ok(mut guard) = self.live_shard.write() {
            *guard = Some(ctx.shard.clone());
        }
        push_next_presence(&ctx.shard, &self.metrics, &self.presence_idx);

        if self.background_started.swap(true, Ordering::SeqCst) {
            return;
        }

        let metrics = Arc::clone(&self.metrics);
        let rotate_secs = self.cfg.presence_rotate_secs.max(1);
        let mut shutdown_rx = self.shutdown_rx.clone();
        let live_shard = Arc::clone(&self.live_shard);
        let presence_idx = Arc::clone(&self.presence_idx);

        tokio::spawn(async move {
            let mut ticker = interval(Duration::from_secs(rotate_secs));
            ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
            // Первый тик пропускаем, т.к. статус уже выставлен синхронно в ready()
            ticker.tick().await;

            loop {
                tokio::select! {
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    _ = ticker.tick() => {
                        let shard = live_shard.read().ok().and_then(|g| g.clone());
                        if let Some(shard) = shard {
                            push_next_presence(&shard, &metrics, &presence_idx);
                        }
                    }
                }
            }
        });

        tokio::spawn(tts::run_tts_warmup(
            Arc::clone(&self.cfg),
            Arc::clone(&self.voice_tracker),
            self.shutdown_rx.clone(),
        ));

        tokio::spawn(tts::run_idle_watcher(
            ctx,
            Arc::clone(&self.voice_tracker),
            self.cfg.tts_idle_timeout_secs,
            self.shutdown_rx.clone(),
        ));
    }

    async fn resume(&self, ctx: serenity::all::Context, _: ResumedEvent) {
        info!("Discord сессия возобновлена (RESUME), обновляем статус бота");
        if let Ok(mut guard) = self.live_shard.write() {
            *guard = Some(ctx.shard.clone());
        }
        push_next_presence(&ctx.shard, &self.metrics, &self.presence_idx);
    }

    async fn guild_delete(
        &self,
        _ctx: serenity::all::Context,
        incomplete: UnavailableGuild,
        _full: Option<Guild>,
    ) {
        // Если unavailable == true, это временный сбой Discord - настройки сохраняем.
        if incomplete.unavailable {
            return;
        }

        match self.store.remove_guild(incomplete.id).await {
            Ok(true) => {
                info!(
                    "Бот удалён с сервера {}: настройки удалены из state.json",
                    incomplete.id
                );
            }
            Ok(false) => {}
            Err(e) => {
                error!(
                    "Не удалось удалить настройки сервера {} после выхода бота: {e}",
                    incomplete.id
                );
            }
        }
        self.voice_tracker.remove(incomplete.id).await;
    }

    async fn voice_state_update(
        &self,
        ctx: serenity::all::Context,
        _old: Option<VoiceState>,
        new: VoiceState,
    ) {
        if let Some(guild_id) = new.guild_id {
            tts::leave_if_channel_empty(&ctx, &self.voice_tracker, guild_id).await;
        }
    }

    async fn message(&self, ctx: serenity::all::Context, msg: Message) {
        if msg.author.bot || msg.guild_id.is_some() {
            return;
        }

        match tts::speak_text_for_user(
            &ctx,
            &self.cfg,
            &self.store,
            &self.voice_tracker,
            None,
            msg.author.id,
            &msg.content,
            true,
        )
        .await
        {
            Ok((_, ch_id)) => {
                let _ = msg.react(&ctx.http, '🔊').await;
                info!("TTS из ЛС от {} озвучен в канале {ch_id}", msg.author.name);
            }
            Err(e) => {
                let dm_locale = if msg
                    .content
                    .chars()
                    .any(|c| ('\u{0400}'..='\u{04FF}').contains(&c))
                {
                    BotLocale::Ru
                } else {
                    let voice = self.store.get_user_voice(msg.author.id).await;
                    if voice.starts_with("ru-")
                        && !msg.content.chars().any(|c| c.is_ascii_alphabetic())
                    {
                        BotLocale::Ru
                    } else {
                        BotLocale::En
                    }
                };
                let _ = msg
                    .channel_id
                    .say(&ctx.http, format!("❌ {}", e.user_message(dm_locale)))
                    .await;
            }
        }
    }

    async fn interaction_create(&self, ctx: serenity::all::Context, interaction: Interaction) {
        if let Interaction::Component(comp) = interaction
            && let Err(e) = interactions::handle_component_interaction(
                &ctx,
                &comp,
                &self.interactions,
                &self.providers.riot,
                &self.store,
                &self.metrics,
            )
            .await
        {
            error!("Ошибка обработки нажатия кнопки: {e}");
        }
    }
}

async fn on_framework_error(err: poise::FrameworkError<'_, AppState, BotError>) {
    match err {
        poise::FrameworkError::Command { error, ctx, .. } => {
            error!(
                "Ошибка выполнения команды /{}: {error}",
                ctx.command().qualified_name
            );
            let locale = resolve_ctx_locale(ctx).await;
            let _ = ctx
                .send(
                    poise::CreateReply::default()
                        .content(format!("❌ {}", error.user_message(locale)))
                        .ephemeral(true),
                )
                .await;
        }
        poise::FrameworkError::MissingUserPermissions {
            missing_permissions,
            ctx,
            ..
        } => {
            let locale = resolve_ctx_locale(ctx).await;
            let text = match (locale, missing_permissions) {
                (BotLocale::Ru, Some(perms)) => {
                    format!("❌ Недостаточно прав для этой команды: `{perms}`.")
                }
                (BotLocale::Ru, None) => {
                    "❌ У тебя недостаточно прав для выполнения этой команды.".to_string()
                }
                (BotLocale::En, Some(perms)) => {
                    format!("❌ Missing required permissions for this command: `{perms}`.")
                }
                (BotLocale::En, None) => {
                    "❌ You don't have permission to run this command.".to_string()
                }
            };
            let _ = ctx
                .send(poise::CreateReply::default().content(text).ephemeral(true))
                .await;
        }
        poise::FrameworkError::GuildOnly { ctx, .. } => {
            let locale = BotLocale::from_discord_locale(ctx.locale());
            let msg = match locale {
                BotLocale::Ru => "❌ Эта команда доступна только на сервере.",
                BotLocale::En => "❌ This command can only be used in a server.",
            };
            let _ = ctx
                .send(poise::CreateReply::default().content(msg).ephemeral(true))
                .await;
        }
        other => {
            error!("Внутренняя ошибка Poise: {other}");
            if let Err(e) = poise::builtins::on_error(other).await {
                error!("Не удалось отправить стандартный ответ об ошибке Poise: {e}");
            }
        }
    }
}

pub fn build_framework(state: AppState) -> poise::Framework<AppState, BotError> {
    poise::Framework::builder()
        .options(poise::FrameworkOptions {
            commands: commands::all_commands(),
            on_error: |err| Box::pin(on_framework_error(err)),
            ..Default::default()
        })
        .setup(|ctx, _ready, framework| {
            Box::pin(async move {
                // Отделяем готовность AppState от синхронизации slash-команд с Discord:
                // при временном сбое Discord API бот всё равно инициализирует user_data и повторяет регистрацию.
                let http = Arc::clone(&ctx.http);
                let create_cmds =
                    poise::builtins::create_application_commands(&framework.options().commands);

                tokio::spawn(async move {
                    const MAX_ATTEMPTS: usize = 5;
                    for attempt in 1..=MAX_ATTEMPTS {
                        match serenity::all::Command::set_global_commands(
                            &http,
                            create_cmds.clone(),
                        )
                        .await
                        {
                            Ok(registered) => {
                                info!(
                                    "Глобальные slash-команды зарегистрированы ({} шт.)",
                                    registered.len()
                                );
                                return;
                            }
                            Err(e) => {
                                if attempt < MAX_ATTEMPTS {
                                    let delay = 1u64 << attempt;
                                    warn!(
                                        "Ошибка регистрации slash-команд (попытка {attempt}/{MAX_ATTEMPTS}): {e}. Повтор через {delay} сек."
                                    );
                                    sleep(Duration::from_secs(delay)).await;
                                } else {
                                    error!(
                                        "Не удалось зарегистрировать глобальные slash-команды после {MAX_ATTEMPTS} попыток: {e}"
                                    );
                                }
                            }
                        }
                    }
                });

                Ok(state)
            })
        })
        .build()
}
