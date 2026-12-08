mod config;
mod discord;
mod error;
mod models;
mod providers;
mod storage;
mod worker;

use config::{Config, APP_VERSION};
use discord::interactions::InteractionStore;
use discord::tts::VoiceTracker;
use discord::{build_framework, AppState, ComponentHandler};
use models::BotMetrics;
use providers::cs2::Cs2Client;
use providers::deadlock::DeadlockClient;
use providers::riot::RiotClient;
use serenity::all::{ClientBuilder, GatewayIntents};
use songbird::SerenityInit;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tokio::sync::watch;
use tracing::info;

#[tokio::main]
async fn main() -> error::Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let env_filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(env_filter)
        .init();

    let cfg = Arc::new(Config::from_env());
    let store = Arc::new(storage::StateStore::load(&cfg.state_path).await);
    let riot = Arc::new(RiotClient::new(
        cfg.riot_api_key.clone(),
        cfg.riot_platform.clone(),
        cfg.news_locale.clone(),
    ));
    let deadlock = Arc::new(DeadlockClient::new());
    let cs2 = Arc::new(Cs2Client::new());
    let interactions = Arc::new(InteractionStore::new());
    let metrics = Arc::new(BotMetrics::new());
    let voice_tracker = Arc::new(VoiceTracker::new());

    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let framework = build_framework(AppState {
        cfg: Arc::clone(&cfg),
        riot: Arc::clone(&riot),
        deadlock: Arc::clone(&deadlock),
        cs2: Arc::clone(&cs2),
        store: Arc::clone(&store),
        interactions: Arc::clone(&interactions),
        metrics: Arc::clone(&metrics),
        voice_tracker: Arc::clone(&voice_tracker),
    });

    let intents = GatewayIntents::non_privileged()
        | GatewayIntents::GUILD_VOICE_STATES
        | GatewayIntents::DIRECT_MESSAGES
        | GatewayIntents::MESSAGE_CONTENT;

    let mut client = ClientBuilder::new(&cfg.discord_token, intents)
        .framework(framework)
        .event_handler(ComponentHandler {
            cfg: Arc::clone(&cfg),
            store: Arc::clone(&store),
            interactions: Arc::clone(&interactions),
            metrics: Arc::clone(&metrics),
            voice_tracker: Arc::clone(&voice_tracker),
            shutdown_rx: shutdown_rx.clone(),
            background_started: AtomicBool::new(false),
        })
        .register_songbird()
        .await?;

    let http = Arc::clone(&client.http);

    let poller_handle = tokio::spawn(worker::run_background_poller(
        http,
        cfg,
        riot,
        deadlock,
        cs2,
        store,
        interactions,
        metrics,
        shutdown_rx,
    ));

    let shard_manager = Arc::clone(&client.shard_manager);
    tokio::spawn(async move {
        wait_for_shutdown_signal().await;
        info!("Получен сигнал завершения (SIGINT/SIGTERM), выполняем graceful shutdown...");
        let _ = shutdown_tx.send(true);
        shard_manager.shutdown_all().await;
    });

    info!("Запуск PatchPulse v{APP_VERSION}...");
    client.start().await?;
    let _ = poller_handle.await;
    info!("PatchPulse корректно остановлен.");

    Ok(())
}

async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut sigterm =
            signal(SignalKind::terminate()).expect("Не удалось подписаться на SIGTERM");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = sigterm.recv() => {}
        }
    }

    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
