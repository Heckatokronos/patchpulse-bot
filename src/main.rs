use patchpulse_bot::api::{self, PublicSnapshot};
use patchpulse_bot::config::{Config, APP_VERSION};
use patchpulse_bot::discord::interactions::InteractionStore;
use patchpulse_bot::discord::publisher::NewsDeliveryGate;
use patchpulse_bot::discord::tts::VoiceTracker;
use patchpulse_bot::discord::{build_framework, AppState, ComponentHandler};
use patchpulse_bot::error;
use patchpulse_bot::models::BotMetrics;
use patchpulse_bot::providers::cs2::Cs2Client;
use patchpulse_bot::providers::deadlock::DeadlockClient;
use patchpulse_bot::providers::dota2::Dota2Client;
use patchpulse_bot::providers::overwatch::OverwatchClient;
use patchpulse_bot::providers::riot::RiotClient;
use patchpulse_bot::storage;
use patchpulse_bot::worker;
use serenity::all::{ClientBuilder, GatewayIntents};
use songbird::driver::MixMode;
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
    tracing_subscriber::fmt().with_env_filter(env_filter).init();

    let cfg = Arc::new(Config::from_env());
    let store = Arc::new(storage::StateStore::load(&cfg.state_path).await);
    let riot = Arc::new(RiotClient::new(
        cfg.riot_api_key.clone(),
        cfg.riot_platform.clone(),
        cfg.news_locale.clone(),
    ));
    let deadlock = Arc::new(DeadlockClient::new());
    let cs2 = Arc::new(Cs2Client::new());
    let dota2 = Arc::new(Dota2Client::new());
    let overwatch = Arc::new(OverwatchClient::new());
    let interactions = Arc::new(InteractionStore::new());
    let delivery_gate = Arc::new(NewsDeliveryGate::new());
    let metrics = Arc::new(BotMetrics::new());
    let public_snapshot = Arc::new(PublicSnapshot::new());
    let voice_tracker = Arc::new(VoiceTracker::new());

    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let framework = build_framework(AppState {
        cfg: Arc::clone(&cfg),
        riot: Arc::clone(&riot),
        deadlock: Arc::clone(&deadlock),
        cs2: Arc::clone(&cs2),
        dota2: Arc::clone(&dota2),
        overwatch: Arc::clone(&overwatch),
        store: Arc::clone(&store),
        interactions: Arc::clone(&interactions),
        delivery_gate: Arc::clone(&delivery_gate),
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
            riot: Arc::clone(&riot),
            store: Arc::clone(&store),
            interactions: Arc::clone(&interactions),
            metrics: Arc::clone(&metrics),
            voice_tracker: Arc::clone(&voice_tracker),
            shutdown_rx: shutdown_rx.clone(),
            background_started: AtomicBool::new(false),
        })
        .register_songbird_from_config(songbird::Config::default().mix_mode(MixMode::Mono))
        .await?;

    let http = Arc::clone(&client.http);

    let api_handle = cfg.web_api_token.clone().map(|token| {
        tokio::spawn(api::run_public_api(
            cfg.web_api_bind.clone(),
            token,
            Arc::clone(&public_snapshot),
            Arc::clone(&metrics),
            cfg.riot_platform.clone(),
            shutdown_rx.clone(),
        ))
    });

    let poller_handle = tokio::spawn(worker::run_background_poller(
        http,
        cfg,
        riot,
        deadlock,
        cs2,
        dota2,
        overwatch,
        store,
        interactions,
        delivery_gate,
        metrics,
        public_snapshot,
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
    if let Some(handle) = api_handle {
        let _ = handle.await;
    }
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
