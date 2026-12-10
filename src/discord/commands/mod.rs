pub mod diagnostics;
pub mod news;
pub mod setup;
pub mod tts;

use super::AppState;
use crate::error::BotError;

pub fn all_commands() -> Vec<poise::Command<AppState, BotError>> {
    vec![
        setup::setup(),
        news::news(),
        news::clash(),
        news::clash_lfg(),
        news::rotation(),
        diagnostics::status(),
        diagnostics::health(),
        tts::voice(),
        tts::say(),
        tts::leave(),
        tts::stop(),
    ]
}


