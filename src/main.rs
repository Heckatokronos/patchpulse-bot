use patchpulse_bot::api::{self, PublicSnapshot};
use patchpulse_bot::config::{APP_VERSION, Config};
use patchpulse_bot::discord::interactions::InteractionStore;
use patchpulse_bot::discord::publisher::NewsDeliveryGate;
use patchpulse_bot::discord::tts::VoiceTracker;
use patchpulse_bot::discord::{AppState, ComponentHandler, build_framework};
use patchpulse_bot::error;
use patchpulse_bot::models::BotMetrics;
use patchpulse_bot::providers::NewsProviders;
use patchpulse_bot::storage;
use patchpulse_bot::worker;
use serenity::all::{ClientBuilder, GatewayIntents};
use songbird::SerenityInit;
use songbird::driver::MixMode;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Arc, RwLock};
use tokio::sync::watch;
use tracing::info;

#[tokio::main]
async fn main() -> error::Result<()> {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let env_filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(env_filter).init();

    let cfg = Arc::new(Config::from_env());
    let store = Arc::new(storage::StateStore::load(&cfg.state_path).await);
    let providers = Arc::new(NewsProviders::new(
        cfg.riot_api_key.clone(),
        cfg.riot_platform.clone(),
        cfg.news_locale.clone(),
    ));
    let interactions = Arc::new(InteractionStore::new());
    let delivery_gate = Arc::new(NewsDeliveryGate::new());
    let metrics = Arc::new(BotMetrics::new());
    let public_snapshot = Arc::new(PublicSnapshot::new());
    public_snapshot.set_featured_profile_enabled(cfg.web_demo_lol_profile.is_some());
    let voice_tracker = Arc::new(VoiceTracker::new());

    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let framework = build_framework(AppState {
        cfg: Arc::clone(&cfg),
        providers: Arc::clone(&providers),
        store: Arc::clone(&store),
        interactions: Arc::clone(&interactions),
        delivery_gate: Arc::clone(&delivery_gate),
        metrics: Arc::clone(&metrics),
        voice_tracker: Arc::clone(&voice_tracker),
    });

    let intents = GatewayIntents::non_privileged()
        | GatewayIntents::GUILD_VOICE_STATES
        | GatewayIntents::DIRECT_MESSAGES;

    let mut client = ClientBuilder::new(&cfg.discord_token, intents)
        .framework(framework)
        .event_handler(ComponentHandler {
            cfg: Arc::clone(&cfg),
            providers: Arc::clone(&providers),
            store: Arc::clone(&store),
            interactions: Arc::clone(&interactions),
            metrics: Arc::clone(&metrics),
            voice_tracker: Arc::clone(&voice_tracker),
            shutdown_rx: shutdown_rx.clone(),
            background_started: AtomicBool::new(false),
            live_shard: Arc::new(RwLock::new(None)),
            presence_idx: Arc::new(AtomicUsize::new(0)),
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
        providers,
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
        use tokio::signal::unix::{SignalKind, signal};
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
