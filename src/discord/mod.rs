pub mod commands;
pub mod interactions;
pub mod publisher;
pub mod tts;

use crate::config::Config;
use crate::error::BotError;
use crate::models::BotMetrics;
use crate::providers::cs2::Cs2Client;
use crate::providers::deadlock::DeadlockClient;
use crate::providers::riot::RiotClient;
use crate::storage::StateStore;
use interactions::InteractionStore;
use serenity::all::{
    ActivityData, EventHandler, Interaction, Message, OnlineStatus, Ready, VoiceState,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::watch;
use tokio::time::{interval, Duration, MissedTickBehavior};
use tracing::{error, info};
use tts::VoiceTracker;

pub struct AppState {
    pub cfg: Arc<Config>,
    pub riot: Arc<RiotClient>,
    pub deadlock: Arc<DeadlockClient>,
    pub cs2: Arc<Cs2Client>,
    pub store: Arc<StateStore>,
    pub interactions: Arc<InteractionStore>,
    pub metrics: Arc<BotMetrics>,
    pub voice_tracker: Arc<VoiceTracker>,
}

pub type Context<'a> = poise::Context<'a, AppState, BotError>;

pub struct ComponentHandler {
    pub cfg: Arc<Config>,
    pub store: Arc<StateStore>,
    pub interactions: Arc<InteractionStore>,
    pub metrics: Arc<BotMetrics>,
    pub voice_tracker: Arc<VoiceTracker>,
    pub shutdown_rx: watch::Receiver<bool>,
    pub background_started: AtomicBool,
}

#[serenity::async_trait]
impl EventHandler for ComponentHandler {
    async fn ready(&self, ctx: serenity::all::Context, ready: Ready) {
        info!("Discord подключён как {}", ready.user.name);

        if self.background_started.swap(true, Ordering::SeqCst) {
            return;
        }

        let metrics = Arc::clone(&self.metrics);
        let rotate_secs = self.cfg.presence_rotate_secs.max(1);
        let mut shutdown_rx = self.shutdown_rx.clone();
        let presence_ctx = ctx.clone();

        tokio::spawn(async move {
            let mut ticker = interval(Duration::from_secs(rotate_secs));
            ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
            let mut idx = 0usize;

            loop {
                tokio::select! {
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    _ = ticker.tick() => {
                        let pool = metrics.presence_pool();
                        if !pool.is_empty() {
                            let status_text = &pool[idx % pool.len()];
                            presence_ctx.set_presence(
                                Some(ActivityData::custom(status_text)),
                                OnlineStatus::Online,
                            );
                            idx = idx.wrapping_add(1);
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
                let _ = msg.channel_id.say(&ctx.http, format!("❌ {e}")).await;
            }
        }
    }

    async fn interaction_create(&self, ctx: serenity::all::Context, interaction: Interaction) {
        if let Interaction::Component(comp) = interaction {
            if let Err(e) =
                interactions::handle_component_interaction(&ctx, &comp, &self.interactions).await
            {
                error!("Ошибка обработки нажатия кнопки: {e}");
            }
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
            let _ = ctx
                .send(
                    poise::CreateReply::default()
                        .content(format!("❌ {error}"))
                        .ephemeral(true),
                )
                .await;
        }
        poise::FrameworkError::MissingUserPermissions {
            missing_permissions,
            ctx,
            ..
        } => {
            let text = match missing_permissions {
                Some(perms) => format!("❌ Недостаточно прав для этой команды: `{perms}`."),
                None => "❌ У тебя недостаточно прав для выполнения этой команды.".to_string(),
            };
            let _ = ctx
                .send(poise::CreateReply::default().content(text).ephemeral(true))
                .await;
        }
        poise::FrameworkError::GuildOnly { ctx, .. } => {
            let _ = ctx
                .send(
                    poise::CreateReply::default()
                        .content("❌ Эта команда доступна только на сервере.")
                        .ephemeral(true),
                )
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
                poise::builtins::register_globally(ctx, &framework.options().commands).await?;
                Ok(state)
            })
        })
        .build()
}



