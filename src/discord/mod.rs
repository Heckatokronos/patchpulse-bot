pub mod commands;
pub mod publisher;

use crate::error::BotError;
use crate::providers::deadlock::DeadlockClient;
use crate::providers::riot::RiotClient;
use crate::storage::StateStore;
use std::sync::Arc;

pub struct BotData {
    pub riot: Arc<RiotClient>,
    pub deadlock: Arc<DeadlockClient>,
    pub store: Arc<StateStore>,
}

pub type Context<'a> = poise::Context<'a, BotData, BotError>;
