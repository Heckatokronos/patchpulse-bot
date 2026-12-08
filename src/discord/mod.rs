pub mod commands;
pub mod interactions;
pub mod publisher;

use crate::error::BotError;
use crate::models::BotMetrics;
use crate::providers::cs2::Cs2Client;
use crate::providers::deadlock::DeadlockClient;
use crate::providers::riot::RiotClient;
use crate::storage::StateStore;
use interactions::InteractionStore;
use serenity::all::{EventHandler, Interaction};
use std::sync::Arc;
use tracing::error;

pub struct AppState {
    pub riot: Arc<RiotClient>,
    pub deadlock: Arc<DeadlockClient>,
    pub cs2: Arc<Cs2Client>,
    pub store: Arc<StateStore>,
    pub interactions: Arc<InteractionStore>,
    pub metrics: Arc<BotMetrics>,
}

pub type Context<'a> = poise::Context<'a, AppState, BotError>;

pub struct ComponentHandler {
    pub interactions: Arc<InteractionStore>,
}

#[serenity::async_trait]
impl EventHandler for ComponentHandler {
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

pub fn build_framework(state: AppState) -> poise::Framework<AppState, BotError> {
    poise::Framework::builder()
        .options(poise::FrameworkOptions {
            commands: vec![
                commands::setup(),
                commands::news(),
                commands::clash(),
                commands::clash_lfg(),
                commands::rotation(),
                commands::status(),
                commands::health(),
            ],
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
