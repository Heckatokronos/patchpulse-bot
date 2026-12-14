use crate::config::APP_VERSION;
use crate::models::{
    AlertSeverity, BotMetrics, ChampionRotation, ClashPhaseEvent, Game, NewsArticle, NewsCategory,
    StatusAlert,
};
use chrono::Utc;
use serde::Serialize;
use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::sync::{Arc, RwLock};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Semaphore};
use tokio::time::{timeout, Duration};
use tracing::{error, info, warn};

const MAX_REQUEST_BYTES: usize = 4096;
const READ_TIMEOUT_SECS: u64 = 3;
const MAX_CONCURRENT_CONNS: usize = 32;
const MAX_PUBLIC_ARTICLES_PER_GAME: usize = 3;
const MAX_PUBLIC_ALERTS: usize = 5;
const MAX_PUBLIC_CLASH: usize = 5;

#[derive(Debug, Clone, Serialize)]
pub struct PublicArticle {
    pub category: &'static str,
    pub title: String,
    pub description: String,
    pub full_description: String,
    pub url: String,
    pub image_url: Option<String>,
}

impl From<&NewsArticle> for PublicArticle {
    fn from(a: &NewsArticle) -> Self {
        Self {
            category: match a.category {
                NewsCategory::PatchNotes => "patch_notes",
                NewsCategory::DevBlog => "dev_blog",
                NewsCategory::General => "general",
            },
            title: a.title.clone(),
            description: a.description.clone(),
            full_description: a.full_description.clone(),
            url: a.url.clone(),
            image_url: a.image_url.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PublicStatusAlert {
    pub severity: &'static str,
    pub title: String,
    pub description: String,
    pub status_url: String,
}

impl From<&StatusAlert> for PublicStatusAlert {
    fn from(a: &StatusAlert) -> Self {
        Self {
            severity: match a.severity {
                AlertSeverity::Incident => "incident",
                AlertSeverity::Maintenance => "maintenance",
            },
            title: a.title.clone(),
            description: a.description.clone(),
            status_url: a.status_url.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PublicRotation {
    pub free_champions: Vec<String>,
    pub new_player_champions: Vec<String>,
    pub max_new_player_level: Option<i32>,
    pub updated_at_unix: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PublicClashEvent {
    pub cup_title: String,
    pub registration_unix: i64,
    pub start_unix: i64,
}

impl From<&ClashPhaseEvent> for PublicClashEvent {
    fn from(ev: &ClashPhaseEvent) -> Self {
        Self {
            cup_title: ev.cup_title.clone(),
            registration_unix: ev.registration_time.timestamp(),
            start_unix: ev.start_time.timestamp(),
        }
    }
}

#[derive(Debug, Clone, Default)]
struct SnapshotInner {
    status_alerts: Vec<PublicStatusAlert>,
    status_updated_at: Option<i64>,
    rotation: Option<PublicRotation>,
    clash: Vec<PublicClashEvent>,
    lol_news: Vec<PublicArticle>,
    deadlock_news: Vec<PublicArticle>,
    cs2_news: Vec<PublicArticle>,
}

/// Потокобезопасный публичный кэш только-для-чтения для локального API сайта.
/// Никогда не хранит Discord ID, секреты, `state.json` или сообщения TTS.
#[derive(Default)]
pub struct PublicSnapshot {
    inner: RwLock<SnapshotInner>,
}

impl PublicSnapshot {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_status(&self, alerts: &[StatusAlert]) {
        if let Ok(mut g) = self.inner.write() {
            g.status_alerts = alerts
                .iter()
                .take(MAX_PUBLIC_ALERTS)
                .map(PublicStatusAlert::from)
                .collect();
            g.status_updated_at = Some(Utc::now().timestamp());
        }
    }

    pub fn set_rotation(&self, rotation: &ChampionRotation) {
        if let Ok(mut g) = self.inner.write() {
            g.rotation = Some(PublicRotation {
                free_champions: rotation.free_champions.clone(),
                new_player_champions: rotation.new_player_champions.clone(),
                max_new_player_level: rotation.max_new_player_level,
                updated_at_unix: Utc::now().timestamp(),
            });
        }
    }

    pub fn rotation_is_stale(&self, max_age_secs: i64) -> bool {
        let now = Utc::now().timestamp();
        self.inner
            .read()
            .ok()
            .and_then(|g| g.rotation.as_ref().map(|r| now - r.updated_at_unix))
            .map(|age| age >= max_age_secs)
            .unwrap_or(true)
    }

    pub fn set_clash(&self, events: &[ClashPhaseEvent]) {
        if let Ok(mut g) = self.inner.write() {
            g.clash = events
                .iter()
                .take(MAX_PUBLIC_CLASH)
                .map(PublicClashEvent::from)
                .collect();
        }
    }

    pub fn set_news(&self, game: Game, articles: &[NewsArticle]) {
        if let Ok(mut g) = self.inner.write() {
            let mapped: Vec<PublicArticle> = articles
                .iter()
                .take(MAX_PUBLIC_ARTICLES_PER_GAME)
                .map(PublicArticle::from)
                .collect();
            match game {
                Game::LeagueOfLegends => g.lol_news = mapped,
                Game::Deadlock => g.deadlock_news = mapped,
                Game::CounterStrike2 => g.cs2_news = mapped,
            }
        }
    }

    pub fn build_overview_json(&self, metrics: &BotMetrics, riot_platform: &str) -> String {
        let snap = self.inner.read().map(|g| g.clone()).unwrap_or_default();
        let guilds_count = metrics.presence.read().map(|p| p.guilds_count).unwrap_or(0);
        let last_poll_unix = metrics
            .last_poll_at
            .lock()
            .ok()
            .and_then(|g| g.map(|dt| dt.timestamp()));

        let payload = serde_json::json!({
            "bot": {
                "version": APP_VERSION,
                "uptime_secs": metrics.started_at.elapsed().as_secs(),
                "guilds_count": guilds_count,
                "poll_cycles": metrics.poll_cycles.load(Ordering::Relaxed),
                "poll_errors": metrics.poll_errors.load(Ordering::Relaxed),
                "last_poll_unix": last_poll_unix,
                "riot_platform": riot_platform,
                "riot_key_ok": !metrics.is_riot_key_invalid(),
                "deadlock_checked": metrics.deadlock_checked.load(Ordering::Relaxed),
                "deadlock_rss_ok": metrics.deadlock_rss_ok.load(Ordering::Relaxed),
                "deadlock_steam_ok": metrics.deadlock_steam_ok.load(Ordering::Relaxed),
            },
            "status": {
                "platform": riot_platform,
                "alerts": snap.status_alerts,
                "updated_at_unix": snap.status_updated_at,
            },
            "rotation": snap.rotation,
            "clash": snap.clash,
            "news": {
                "lol": snap.lol_news,
                "deadlock": snap.deadlock_news,
                "cs2": snap.cs2_news,
            }
        });

        payload.to_string()
    }
}

/// Сравнение токена за постоянное время (защита от timing-атак).
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    let min_len = a.len().min(b.len());
    for i in 0..min_len {
        diff |= (a[i] ^ b[i]) as usize;
    }
    diff == 0
}

fn parse_loopback_addr(bind: &str) -> Result<SocketAddr, String> {
    let addr: SocketAddr = bind
        .parse()
        .map_err(|e| format!("Некорректный WEB_API_BIND '{bind}': {e}"))?;
    if !addr.ip().is_loopback() {
        return Err(format!(
            "Отказ запуска Web API на '{bind}': разрешены только loopback-адреса (127.0.0.1 / ::1)"
        ));
    }
    Ok(addr)
}

async fn write_json_response(
    stream: &mut TcpStream,
    status_line: &str,
    body: &str,
) -> std::io::Result<()> {
    let resp = format!(
        "HTTP/1.1 {status_line}\r\n\
         Content-Type: application/json; charset=utf-8\r\n\
         Cache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Connection: close\r\n\
         Content-Length: {}\r\n\r\n\
         {body}",
        body.len()
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.flush().await
}

async fn handle_connection(
    mut stream: TcpStream,
    expected_token: Arc<String>,
    snapshot: Arc<PublicSnapshot>,
    metrics: Arc<BotMetrics>,
    riot_platform: Arc<String>,
) {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];

    let read_res = timeout(Duration::from_secs(READ_TIMEOUT_SECS), async {
        loop {
            let n = stream.read(&mut chunk).await?;
            if n == 0 {
                break;
            }
            if buf.len() + n > MAX_REQUEST_BYTES {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "request too large",
                ));
            }
            buf.extend_from_slice(&chunk[..n]);
            if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
        }
        Ok::<(), std::io::Error>(())
    })
    .await;

    match read_res {
        Ok(Ok(())) => {}
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::InvalidData => {
            let _ = write_json_response(
                &mut stream,
                "413 Payload Too Large",
                r#"{"error":"payload_too_large"}"#,
            )
            .await;
            return;
        }
        _ => {
            let _ =
                write_json_response(&mut stream, "408 Request Timeout", r#"{"error":"timeout"}"#)
                    .await;
            return;
        }
    }

    let Ok(req_str) = std::str::from_utf8(&buf) else {
        let _ = write_json_response(
            &mut stream,
            "400 Bad Request",
            r#"{"error":"invalid_utf8"}"#,
        )
        .await;
        return;
    };

    let mut lines = req_str.lines();
    let Some(request_line) = lines.next() else {
        let _ = write_json_response(
            &mut stream,
            "400 Bad Request",
            r#"{"error":"empty_request"}"#,
        )
        .await;
        return;
    };

    let mut parts = request_line.split_whitespace();
    let (Some(method), Some(raw_target), Some(version)) =
        (parts.next(), parts.next(), parts.next())
    else {
        let _ = write_json_response(
            &mut stream,
            "400 Bad Request",
            r#"{"error":"malformed_request_line"}"#,
        )
        .await;
        return;
    };

    if !version.starts_with("HTTP/1.") {
        let _ = write_json_response(
            &mut stream,
            "400 Bad Request",
            r#"{"error":"unsupported_http_version"}"#,
        )
        .await;
        return;
    }

    if method != "GET" {
        let _ = write_json_response(
            &mut stream,
            "405 Method Not Allowed",
            r#"{"error":"method_not_allowed"}"#,
        )
        .await;
        return;
    }

    let mut provided_token: Option<&str> = None;
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((name, val)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("x-internal-token") {
                provided_token = Some(val.trim());
            }
        }
    }

    let path = raw_target.split('?').next().unwrap_or(raw_target);

    if path == "/api/v1/public/health" {
        let _ = write_json_response(&mut stream, "200 OK", r#"{"ok":true}"#).await;
        return;
    }

    let authorized = provided_token
        .map(|tok| constant_time_eq(tok.as_bytes(), expected_token.as_bytes()))
        .unwrap_or(false);
    if !authorized {
        let _ = write_json_response(
            &mut stream,
            "401 Unauthorized",
            r#"{"error":"unauthorized"}"#,
        )
        .await;
        return;
    }

    match path {
        "/api/v1/public/overview" => {
            let body = snapshot.build_overview_json(&metrics, &riot_platform);
            let _ = write_json_response(&mut stream, "200 OK", &body).await;
        }
        _ => {
            let _ =
                write_json_response(&mut stream, "404 Not Found", r#"{"error":"not_found"}"#).await;
        }
    }
}

/// Запускает read-only локальный HTTP API для SSR-сайта (строго на loopback + X-Internal-Token).
pub async fn run_public_api(
    bind: String,
    token: String,
    snapshot: Arc<PublicSnapshot>,
    metrics: Arc<BotMetrics>,
    riot_platform: String,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let addr = match parse_loopback_addr(&bind) {
        Ok(addr) => addr,
        Err(msg) => {
            error!("{msg}");
            return;
        }
    };

    let listener = match TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            error!("Не удалось запустить локальный Web API на {addr}: {e}");
            return;
        }
    };

    info!("Локальный read-only Web API запущен на http://{addr}");
    let sem = Arc::new(Semaphore::new(MAX_CONCURRENT_CONNS));
    let expected_token = Arc::new(token);
    let platform = Arc::new(riot_platform);

    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    info!("Локальный Web API получил сигнал остановки.");
                    break;
                }
            }
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _peer)) => {
                        let Ok(permit) = Arc::clone(&sem).try_acquire_owned() else {
                            warn!("Web API: превышен лимит одновременных подключений ({MAX_CONCURRENT_CONNS})");
                            drop(stream);
                            continue;
                        };
                        let tok = Arc::clone(&expected_token);
                        let snap = Arc::clone(&snapshot);
                        let met = Arc::clone(&metrics);
                        let plat = Arc::clone(&platform);
                        tokio::spawn(async move {
                            handle_connection(stream, tok, snap, met, plat).await;
                            drop(permit);
                        });
                    }
                    Err(e) => {
                        warn!("Ошибка accept локального Web API: {e}");
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    #[test]
    fn parse_loopback_addr_rejects_public_interfaces() {
        assert!(parse_loopback_addr("127.0.0.1:8766").is_ok());
        assert!(parse_loopback_addr("[::1]:8766").is_ok());
        assert!(parse_loopback_addr("0.0.0.0:8766").is_err());
        assert!(parse_loopback_addr("192.168.1.10:8766").is_err());
    }

    #[test]
    fn constant_time_eq_checks_exact_match() {
        assert!(constant_time_eq(b"secret-token", b"secret-token"));
        assert!(!constant_time_eq(b"secret-token", b"secret-tokeN"));
        assert!(!constant_time_eq(b"secret", b"secret-token"));
    }

    async fn send_raw(addr: SocketAddr, req: &str) -> String {
        let mut s = TcpStream::connect(addr).await.unwrap();
        s.write_all(req.as_bytes()).await.unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).await.unwrap();
        resp
    }

    #[tokio::test]
    async fn api_enforces_token_method_and_returns_overview() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);

        let snap = Arc::new(PublicSnapshot::new());
        snap.set_news(
            Game::Deadlock,
            &[NewsArticle {
                game: Game::Deadlock,
                category: NewsCategory::PatchNotes,
                url: "https://store.steampowered.com/news/app/1422450/view/1".into(),
                title: "Minor Update".into(),
                description: "**Apollo**\n- Change 1".into(),
                full_description: "**Apollo**\n- Change 1".into(),
                image_url: None,
            }],
        );
        let metrics = Arc::new(BotMetrics::new());
        let (tx, rx) = watch::channel(false);

        let handle = tokio::spawn(run_public_api(
            addr.to_string(),
            "top-secret-123".into(),
            Arc::clone(&snap),
            Arc::clone(&metrics),
            "ru".into(),
            rx,
        ));
        tokio::time::sleep(Duration::from_millis(60)).await;

        let unauth = send_raw(
            addr,
            "GET /api/v1/public/overview HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        )
        .await;
        assert!(unauth.starts_with("HTTP/1.1 401 Unauthorized"), "{unauth}");

        let post = send_raw(
            addr,
            "POST /api/v1/public/overview HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Internal-Token: top-secret-123\r\n\r\n",
        )
        .await;
        assert!(
            post.starts_with("HTTP/1.1 405 Method Not Allowed"),
            "{post}"
        );

        let ok = send_raw(
            addr,
            "GET /api/v1/public/overview HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Internal-Token: top-secret-123\r\n\r\n",
        )
        .await;
        assert!(ok.starts_with("HTTP/1.1 200 OK"), "{ok}");
        assert!(ok.contains("Minor Update"), "{ok}");
        assert!(ok.contains("X-Content-Type-Options: nosniff"), "{ok}");

        let _ = tx.send(true);
        let _ = handle.await;
    }
}
