mod config;
mod discord;
mod error;
mod models;
mod providers;
mod storage;
mod worker;

use config::Config;
use discord::{commands, BotData};
use providers::deadlock::DeadlockClient;
use providers::riot::RiotClient;
use serenity::gateway::ActivityData;
use serenity::prelude::*;
use std::sync::Arc;
use storage::StateStore;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt::init();

    let cfg = Arc::new(Config::from_env());
    let store = Arc::new(StateStore::load("state.json").await);
    let riot = Arc::new(RiotClient::new(
        cfg.riot_api_key.clone(),
        cfg.riot_platform.clone(),
        cfg.news_locale.clone(),
    ));
    let deadlock = Arc::new(DeadlockClient::new());

    let worker_cfg = cfg.clone();
    let worker_riot = riot.clone();
    let worker_deadlock = deadlock.clone();
    let worker_store = store.clone();
    let framework_riot = riot.clone();
    let framework_deadlock = deadlock.clone();
    let framework_store = store.clone();

    let framework = poise::Framework::builder()
        .options(poise::FrameworkOptions {
            commands: vec![
                commands::setup(),
                commands::news(),
                commands::clash(),
                commands::status(),
            ],
            ..Default::default()
        })
        .setup(move |ctx, _ready, framework| {
            Box::pin(async move {
                ctx.set_activity(Some(ActivityData::watching("патчи LoL и Deadlock")));

                poise::builtins::register_globally(ctx, &framework.options().commands).await?;

                let http = ctx.http.clone();
                tokio::spawn(worker::run_background_poller(
                    http,
                    worker_cfg,
                    worker_riot,
                    worker_deadlock,
                    worker_store,
                ));

                Ok(BotData {
                    riot: framework_riot,
                    deadlock: framework_deadlock,
                    store: framework_store,
                })
            })
        })
        .build();

    let mut client = Client::builder(&cfg.discord_token, GatewayIntents::GUILDS)
        .framework(framework)
        .await
        .expect("Ошибка инициализации Discord клиента");

    if let Err(why) = client.start().await {
        tracing::error!("Критическая ошибка клиента: {why:?}");
    }
}
