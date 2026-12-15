use crate::config::APP_VERSION;
use crate::models::{
    AlertSeverity, BotMetrics, ChampionRotation, ClashPhaseEvent, Game, NewsArticle, NewsCategory,
    StatusAlert,
};
use crate::storage::BotLocale;
use chrono::Utc;
use serde::Serialize;
use std::collections::HashMap;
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
struct LocalizedSnapshot {
    status_alerts: Vec<PublicStatusAlert>,
    status_updated_at: Option<i64>,
    rotation: Option<PublicRotation>,
    lol_news: Vec<PublicArticle>,
    overwatch_news: Vec<PublicArticle>,
    valorant_news: Vec<PublicArticle>,
}

#[derive(Debug, Clone, Default)]
struct SnapshotInner {
    by_locale: HashMap<BotLocale, LocalizedSnapshot>,
    clash: Vec<PublicClashEvent>,
    deadlock_news: Vec<PublicArticle>,
    cs2_news: Vec<PublicArticle>,
    dota2_news: Vec<PublicArticle>,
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

    pub fn set_status_for_locale(&self, locale: BotLocale, alerts: &[StatusAlert]) {
        if let Ok(mut g) = self.inner.write() {
            let entry = g.by_locale.entry(locale).or_default();
            entry.status_alerts = alerts
                .iter()
                .take(MAX_PUBLIC_ALERTS)
                .map(PublicStatusAlert::from)
                .collect();
            entry.status_updated_at = Some(Utc::now().timestamp());
        }
    }

    pub fn set_status(&self, alerts: &[StatusAlert]) {
        self.set_status_for_locale(BotLocale::En, alerts);
    }

    pub fn set_rotation_for_locale(&self, locale: BotLocale, rotation: &ChampionRotation) {
        if let Ok(mut g) = self.inner.write() {
            let entry = g.by_locale.entry(locale).or_default();
            entry.rotation = Some(PublicRotation {
                free_champions: rotation.free_champions.clone(),
                new_player_champions: rotation.new_player_champions.clone(),
                max_new_player_level: rotation.max_new_player_level,
                updated_at_unix: Utc::now().timestamp(),
            });
        }
    }

    pub fn set_rotation(&self, rotation: &ChampionRotation) {
        self.set_rotation_for_locale(BotLocale::En, rotation);
    }

    pub fn rotation_is_stale(&self, max_age_secs: i64) -> bool {
        let now = Utc::now().timestamp();
        self.inner
            .read()
            .ok()
            .map(|g| {
                BotLocale::ALL.iter().any(|loc| {
                    g.by_locale
                        .get(loc)
                        .and_then(|s| s.rotation.as_ref())
                        .map(|r| now - r.updated_at_unix >= max_age_secs)
                        .unwrap_or(true)
                })
            })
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

    pub fn set_lol_news_for_locale(&self, locale: BotLocale, articles: &[NewsArticle]) {
        if let Ok(mut g) = self.inner.write() {
            let mapped: Vec<PublicArticle> = articles
                .iter()
                .take(MAX_PUBLIC_ARTICLES_PER_GAME)
                .map(PublicArticle::from)
                .collect();
            g.by_locale.entry(locale).or_default().lol_news = mapped;
        }
    }

    pub fn set_overwatch_news_for_locale(&self, locale: BotLocale, articles: &[NewsArticle]) {
        if let Ok(mut g) = self.inner.write() {
            let mapped: Vec<PublicArticle> = articles
                .iter()
                .take(MAX_PUBLIC_ARTICLES_PER_GAME)
                .map(PublicArticle::from)
                .collect();
            g.by_locale.entry(locale).or_default().overwatch_news = mapped;
        }
    }

    pub fn set_valorant_news_for_locale(&self, locale: BotLocale, articles: &[NewsArticle]) {
        if let Ok(mut g) = self.inner.write() {
            let mapped: Vec<PublicArticle> = articles
                .iter()
                .take(MAX_PUBLIC_ARTICLES_PER_GAME)
                .map(PublicArticle::from)
                .collect();
            g.by_locale.entry(locale).or_default().valorant_news = mapped;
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
                Game::LeagueOfLegends => {
                    g.by_locale.entry(BotLocale::En).or_default().lol_news = mapped;
                }
                Game::Deadlock => g.deadlock_news = mapped,
                Game::CounterStrike2 => g.cs2_news = mapped,
                Game::Dota2 => g.dota2_news = mapped,
                Game::Overwatch2 => {
                    g.by_locale.entry(BotLocale::En).or_default().overwatch_news = mapped;
                }
                Game::Valorant => {
                    g.by_locale.entry(BotLocale::En).or_default().valorant_news = mapped;
                }
            }
        }
    }

    pub fn build_overview_json(
        &self,
        metrics: &BotMetrics,
        riot_platform: &str,
        locale: BotLocale,
    ) -> String {
        let snap = self.inner.read().map(|g| g.clone()).unwrap_or_default();
        let fallback_loc = match locale {
            BotLocale::En => BotLocale::Ru,
            BotLocale::Ru => BotLocale::En,
        };
        let loc_data = snap
            .by_locale
            .get(&locale)
            .or_else(|| snap.by_locale.get(&fallback_loc))
            .cloned()
            .unwrap_or_default();
        let lol_news = if !loc_data.lol_news.is_empty() {
            loc_data.lol_news
        } else {
            snap.by_locale
                .get(&fallback_loc)
                .map(|s| s.lol_news.clone())
                .unwrap_or_default()
        };
        let overwatch_news = if !loc_data.overwatch_news.is_empty() {
            loc_data.overwatch_news
        } else {
            snap.by_locale
                .get(&fallback_loc)
                .map(|s| s.overwatch_news.clone())
                .unwrap_or_default()
        };
        let valorant_news = if !loc_data.valorant_news.is_empty() {
            loc_data.valorant_news
        } else {
            snap.by_locale
                .get(&fallback_loc)
                .map(|s| s.valorant_news.clone())
                .unwrap_or_default()
        };
        let rotation = loc_data.rotation.or_else(|| {
            snap.by_locale
                .get(&fallback_loc)
                .and_then(|s| s.rotation.clone())
        });

        let guilds_count = metrics.presence.read().map(|p| p.guilds_count).unwrap_or(0);
        let last_poll_unix = metrics
            .last_poll_at
            .lock()
            .ok()
            .and_then(|g| g.map(|dt| dt.timestamp()));

        let payload = serde_json::json!({
            "locale": locale.code(),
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
                "alerts": loc_data.status_alerts,
                "updated_at_unix": loc_data.status_updated_at,
            },
            "rotation": rotation,
            "clash": snap.clash,
            "news": {
                "lol": lol_news,
                "deadlock": snap.deadlock_news,
                "cs2": snap.cs2_news,
                "dota2": snap.dota2_news,
                "overwatch2": overwatch_news,
                "valorant": valorant_news,
            }
        });

        payload.to_string()
    }
}

fn parse_query_locale(raw_target: &str) -> BotLocale {
    let Some((_, query)) = raw_target.split_once('?') else {
        return BotLocale::En;
    };
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k.eq_ignore_ascii_case("locale") || k.eq_ignore_ascii_case("lang") {
                return BotLocale::from_code(v);
            }
        }
    }
    BotLocale::En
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
            let locale = parse_query_locale(raw_target);
            let body = snapshot.build_overview_json(&metrics, &riot_platform, locale);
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
        snap.set_lol_news_for_locale(
            BotLocale::En,
            &[NewsArticle {
                game: Game::LeagueOfLegends,
                category: NewsCategory::PatchNotes,
                url: "https://www.leagueoflegends.com/en-us/news/patch-26-24/".into(),
                title: "Patch 26.24 Notes".into(),
                description: "English notes".into(),
                full_description: "English notes".into(),
                image_url: None,
            }],
        );
        snap.set_lol_news_for_locale(
            BotLocale::Ru,
            &[NewsArticle {
                game: Game::LeagueOfLegends,
                category: NewsCategory::PatchNotes,
                url: "https://www.leagueoflegends.com/ru-ru/news/patch-26-24/".into(),
                title: "Обновление 26.24".into(),
                description: "Русские заметки".into(),
                full_description: "Русские заметки".into(),
                image_url: None,
            }],
        );
        snap.set_news(
            Game::Dota2,
            &[NewsArticle {
                game: Game::Dota2,
                category: NewsCategory::PatchNotes,
                url: "https://store.steampowered.com/news/app/570/view/1".into(),
                title: "Gameplay Update 7.38".into(),
                description: "Dota 2 balance notes".into(),
                full_description: "Dota 2 balance notes".into(),
                image_url: None,
            }],
        );
        snap.set_overwatch_news_for_locale(
            BotLocale::En,
            &[NewsArticle {
                game: Game::Overwatch2,
                category: NewsCategory::PatchNotes,
                url: "https://overwatch.blizzard.com/en-us/news/patch-notes/#patch-2026-12-11"
                    .into(),
                title: "Overwatch Retail Patch Notes".into(),
                description: "Bug Fix Update".into(),
                full_description: "Bug Fix Update".into(),
                image_url: None,
            }],
        );
        snap.set_valorant_news_for_locale(
            BotLocale::En,
            &[NewsArticle {
                game: Game::Valorant,
                category: NewsCategory::PatchNotes,
                url: "https://playvalorant.com/en-us/news/game-updates/valorant-patch-notes-10-04/"
                    .into(),
                title: "VALORANT Patch Notes 10.04".into(),
                description: "Agent balance updates".into(),
                full_description: "Agent balance updates".into(),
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
        assert!(ok.contains("Patch 26.24 Notes"), "{ok}");
        assert!(ok.contains("Gameplay Update 7.38"), "{ok}");
        assert!(ok.contains("Overwatch Retail Patch Notes"), "{ok}");
        assert!(ok.contains("VALORANT Patch Notes 10.04"), "{ok}");
        assert!(ok.contains("X-Content-Type-Options: nosniff"), "{ok}");

        let ok_ru = send_raw(
            addr,
            "GET /api/v1/public/overview?locale=ru HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Internal-Token: top-secret-123\r\n\r\n",
        )
        .await;
        assert!(ok_ru.starts_with("HTTP/1.1 200 OK"), "{ok_ru}");
        assert!(ok_ru.contains("Обновление 26.24"), "{ok_ru}");

        let _ = tx.send(true);
        let _ = handle.await;
    }
}
