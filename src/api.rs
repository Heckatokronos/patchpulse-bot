use crate::config::APP_VERSION;
use crate::models::{
    AlertSeverity, BotMetrics, ChampionRotation, ClashPhaseEvent, Game, NewsArticle, NewsCategory,
    StatusAlert,
};
use crate::providers::riot::profile::{LolProfile, RankedEntry};
use crate::providers::text::truncate_with_ellipsis;
use crate::storage::BotLocale;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, watch};
use tokio::time::{Duration, timeout};
use tracing::{error, info, warn};

const MAX_REQUEST_BYTES: usize = 4096;
const READ_TIMEOUT_SECS: u64 = 3;
const WRITE_TIMEOUT_SECS: u64 = 5;
const MAX_CONCURRENT_CONNS: usize = 32;
const MAX_PUBLIC_ARTICLES_PER_GAME: usize = 3;
const MAX_PUBLIC_ALERTS: usize = 5;
const MAX_PUBLIC_CLASH: usize = 5;
const MAX_PUBLIC_CHANGELOG: usize = 12;
const RAW_CHANGELOG_JSON: &str = include_str!("../changelog.json");

#[derive(Debug, Clone, Deserialize)]
struct RawChangelogEntry {
    version: String,
    date_ru: String,
    date_en: String,
    tag_ru: String,
    tag_en: String,
    title_ru: String,
    title_en: String,
    #[serde(default)]
    paragraphs_ru: Vec<String>,
    #[serde(default)]
    paragraphs_en: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PublicChangelogEntry {
    pub version: String,
    pub date: String,
    pub tag: String,
    pub title: String,
    pub paragraphs: Vec<String>,
}

fn embedded_changelog() -> &'static [RawChangelogEntry] {
    static PARSED: OnceLock<Vec<RawChangelogEntry>> = OnceLock::new();
    PARSED.get_or_init(|| {
        serde_json::from_str::<Vec<RawChangelogEntry>>(RAW_CHANGELOG_JSON).unwrap_or_else(|e| {
            error!("Не удалось распарсить встроенный changelog.json: {e}");
            Vec::new()
        })
    })
}

pub fn changelog_for_locale(locale: BotLocale) -> Vec<PublicChangelogEntry> {
    embedded_changelog()
        .iter()
        .take(MAX_PUBLIC_CHANGELOG)
        .map(|entry| match locale {
            BotLocale::Ru => PublicChangelogEntry {
                version: entry.version.clone(),
                date: entry.date_ru.clone(),
                tag: entry.tag_ru.clone(),
                title: entry.title_ru.clone(),
                paragraphs: entry.paragraphs_ru.clone(),
            },
            BotLocale::En => PublicChangelogEntry {
                version: entry.version.clone(),
                date: entry.date_en.clone(),
                tag: entry.tag_en.clone(),
                title: entry.title_en.clone(),
                paragraphs: entry.paragraphs_en.clone(),
            },
        })
        .collect()
}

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
            title: truncate_with_ellipsis(&a.title, 200),
            description: truncate_with_ellipsis(&a.description, 1500),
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

#[derive(Debug, Clone, Serialize)]
pub struct PublicRankedEntry {
    pub tier: String,
    pub division: String,
    pub label: String,
    pub emoji: &'static str,
    pub lp: i32,
    pub wins: i32,
    pub losses: i32,
    pub winrate_pct: u32,
    pub hot_streak: bool,
}

impl PublicRankedEntry {
    fn from_ranked(r: &RankedEntry, locale: BotLocale) -> Self {
        Self {
            tier: r.tier.to_ascii_uppercase(),
            division: r.division.clone(),
            label: r.format_rank(locale),
            emoji: r.tier_emoji(),
            lp: r.lp,
            wins: r.wins,
            losses: r.losses,
            winrate_pct: r.winrate_pct(),
            hot_streak: r.hot_streak,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PublicTopChampion {
    pub name: String,
    pub level: i32,
    pub points: i64,
    pub last_play_unix: Option<i64>,
    pub icon_url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PublicChallengeSummary {
    pub level: String,
    pub label: &'static str,
    pub emoji: &'static str,
    pub current: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PublicRecentForm {
    pub games: u32,
    pub wins: u32,
    pub losses: u32,
    pub winrate_pct: u32,
    pub avg_kills: f64,
    pub avg_deaths: f64,
    pub avg_assists: f64,
    pub kda_ratio: f64,
    pub avg_dpm: i32,
    pub avg_cs_per_min: f64,
    pub avg_kp_pct: u32,
    pub avg_vision: f64,
    pub main_role_label: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PublicRecentMatch {
    pub queue_label: String,
    pub champion_name: String,
    pub champion_icon_url: Option<String>,
    pub win: bool,
    pub remake: bool,
    pub kills: i32,
    pub deaths: i32,
    pub assists: i32,
    pub kda_ratio: f64,
    pub cs_per_min: f64,
    pub dpm: i32,
    pub kp_pct: u32,
    pub duration_secs: i64,
    pub end_unix: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PublicLolProfile {
    pub game_name: String,
    pub tag_line: String,
    pub region: String,
    pub accent_color: String,
    pub summoner_level: u64,
    pub profile_icon_url: Option<String>,
    pub splash_url: Option<String>,
    pub solo_rank: Option<PublicRankedEntry>,
    pub flex_rank: Option<PublicRankedEntry>,
    pub total_mastery_score: Option<i32>,
    pub challenges: Option<PublicChallengeSummary>,
    pub recent_form: Option<PublicRecentForm>,
    pub recent_matches: Vec<PublicRecentMatch>,
    pub top_champions: Vec<PublicTopChampion>,
    pub dpm_url: String,
    pub log_url: String,
    pub fetched_at_unix: i64,
}

impl PublicLolProfile {
    fn from_profile(p: &LolProfile, locale: BotLocale) -> Self {
        use crate::providers::riot::profile::{
            localized_role_name, localized_tier_name, tier_emoji,
        };
        Self {
            game_name: p.game_name.clone(),
            tag_line: p.tag_line.clone(),
            region: p.region.display_code().to_string(),
            accent_color: format!("#{:06x}", p.accent_color()),
            summoner_level: p.summoner_level,
            profile_icon_url: p.profile_icon_url.clone(),
            splash_url: p.main_splash_url().map(str::to_string),
            solo_rank: p
                .solo_rank
                .as_ref()
                .map(|r| PublicRankedEntry::from_ranked(r, locale)),
            flex_rank: p
                .flex_rank
                .as_ref()
                .map(|r| PublicRankedEntry::from_ranked(r, locale)),
            total_mastery_score: p.total_mastery_score,
            challenges: p.challenges.as_ref().map(|c| PublicChallengeSummary {
                level: c.level.clone(),
                label: localized_tier_name(&c.level, locale),
                emoji: tier_emoji(&c.level),
                current: c.current,
            }),
            recent_form: p.recent_form.as_ref().map(|f| PublicRecentForm {
                games: f.games,
                wins: f.wins,
                losses: f.losses,
                winrate_pct: f.winrate_pct,
                avg_kills: (f.avg_kills * 10.0).round() / 10.0,
                avg_deaths: (f.avg_deaths * 10.0).round() / 10.0,
                avg_assists: (f.avg_assists * 10.0).round() / 10.0,
                kda_ratio: (f.kda_ratio * 100.0).round() / 100.0,
                avg_dpm: f.avg_dpm,
                avg_cs_per_min: (f.avg_cs_per_min * 10.0).round() / 10.0,
                avg_kp_pct: f.avg_kp_pct,
                avg_vision: (f.avg_vision * 10.0).round() / 10.0,
                main_role_label: f
                    .main_role
                    .as_deref()
                    .and_then(|r| localized_role_name(r, locale)),
            }),
            recent_matches: p
                .recent_matches
                .iter()
                .take(5)
                .map(|m| PublicRecentMatch {
                    queue_label: m.queue_label.clone(),
                    champion_name: m.champion_name.clone(),
                    champion_icon_url: m.champion_icon_url.clone(),
                    win: m.win,
                    remake: m.remake,
                    kills: m.kills,
                    deaths: m.deaths,
                    assists: m.assists,
                    kda_ratio: (m.kda_ratio() * 10.0).round() / 10.0,
                    cs_per_min: (m.cs_per_min * 10.0).round() / 10.0,
                    dpm: m.dpm,
                    kp_pct: m.kp_pct,
                    duration_secs: m.duration_secs,
                    end_unix: m.end_unix,
                })
                .collect(),
            top_champions: p
                .top_champions
                .iter()
                .take(4)
                .map(|c| PublicTopChampion {
                    name: c.name.clone(),
                    level: c.level,
                    points: c.points,
                    last_play_unix: c.last_play_unix,
                    icon_url: c.icon_url.clone(),
                })
                .collect(),
            dpm_url: p.dpm_url.clone(),
            log_url: p.log_url.clone(),
            fetched_at_unix: p.fetched_at_unix,
        }
    }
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
    featured_profile: Option<PublicLolProfile>,
    news_by_game: HashMap<Game, Vec<PublicArticle>>,
}

#[derive(Debug, Clone, Default)]
struct SnapshotInner {
    by_locale: HashMap<BotLocale, LocalizedSnapshot>,
    clash: Vec<PublicClashEvent>,
    global_news: HashMap<Game, Vec<PublicArticle>>,
}

/// Потокобезопасный публичный кэш только-для-чтения для локального API сайта.
/// Никогда не хранит Discord ID, секреты, `state.json` или сообщения TTS.
pub struct PublicSnapshot {
    inner: RwLock<SnapshotInner>,
    featured_profile_enabled: AtomicBool,
}

impl Default for PublicSnapshot {
    fn default() -> Self {
        Self {
            inner: RwLock::new(SnapshotInner::default()),
            featured_profile_enabled: AtomicBool::new(true),
        }
    }
}

impl PublicSnapshot {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_featured_profile_enabled(&self, enabled: bool) {
        self.featured_profile_enabled
            .store(enabled, Ordering::Relaxed);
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

    pub fn set_featured_profile_for_locale(&self, locale: BotLocale, profile: &LolProfile) {
        if let Ok(mut g) = self.inner.write() {
            let entry = g.by_locale.entry(locale).or_default();
            entry.featured_profile = Some(PublicLolProfile::from_profile(profile, locale));
        }
    }

    pub fn profile_is_stale(&self, max_age_secs: i64) -> bool {
        let now = Utc::now().timestamp();
        self.inner
            .read()
            .ok()
            .map(|g| {
                BotLocale::ALL.iter().any(|loc| {
                    g.by_locale
                        .get(loc)
                        .and_then(|s| s.featured_profile.as_ref())
                        .map(|p| now - p.fetched_at_unix >= max_age_secs)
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

    pub fn set_news_for_locale(&self, locale: BotLocale, game: Game, articles: &[NewsArticle]) {
        if let Ok(mut g) = self.inner.write() {
            let mapped: Vec<PublicArticle> = articles
                .iter()
                .take(MAX_PUBLIC_ARTICLES_PER_GAME)
                .map(PublicArticle::from)
                .collect();
            g.by_locale
                .entry(locale)
                .or_default()
                .news_by_game
                .insert(game, mapped);
        }
    }

    pub fn set_news(&self, game: Game, articles: &[NewsArticle]) {
        if game.meta().is_localized {
            self.set_news_for_locale(BotLocale::En, game, articles);
            return;
        }
        if let Ok(mut g) = self.inner.write() {
            let mapped: Vec<PublicArticle> = articles
                .iter()
                .take(MAX_PUBLIC_ARTICLES_PER_GAME)
                .map(PublicArticle::from)
                .collect();
            g.global_news.insert(game, mapped);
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
        let (status_alerts, status_updated_at) = if loc_data.status_updated_at.is_some() {
            (loc_data.status_alerts, loc_data.status_updated_at)
        } else if let Some(fb) = snap.by_locale.get(&fallback_loc) {
            (fb.status_alerts.clone(), fb.status_updated_at)
        } else {
            (Vec::new(), None)
        };
        let rotation = loc_data.rotation.or_else(|| {
            snap.by_locale
                .get(&fallback_loc)
                .and_then(|s| s.rotation.clone())
        });
        let featured_profile = loc_data.featured_profile.or_else(|| {
            snap.by_locale
                .get(&fallback_loc)
                .and_then(|s| s.featured_profile.clone())
        });

        let mut news_map = serde_json::Map::new();
        for game in Game::ALL {
            let list = if game.meta().is_localized {
                let primary = loc_data
                    .news_by_game
                    .get(&game)
                    .filter(|v| !v.is_empty())
                    .cloned();
                primary
                    .or_else(|| {
                        snap.by_locale
                            .get(&fallback_loc)
                            .and_then(|s| s.news_by_game.get(&game))
                            .cloned()
                    })
                    .unwrap_or_default()
            } else {
                snap.global_news.get(&game).cloned().unwrap_or_default()
            };
            news_map.insert(
                game.meta().key.to_string(),
                serde_json::to_value(list).unwrap_or_else(|_| serde_json::Value::Array(vec![])),
            );
        }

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
                "alerts": status_alerts,
                "updated_at_unix": status_updated_at,
            },
            "rotation": rotation,
            "featured_profile_enabled": self.featured_profile_enabled.load(Ordering::Relaxed),
            "featured_profile": featured_profile,
            "clash": snap.clash,
            "news": news_map,
            "changelog": changelog_for_locale(locale),
        });

        payload.to_string()
    }
}

fn parse_query_locale(raw_target: &str) -> BotLocale {
    let Some((_, query)) = raw_target.split_once('?') else {
        return BotLocale::En;
    };
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=')
            && (k.eq_ignore_ascii_case("locale") || k.eq_ignore_ascii_case("lang"))
        {
            return BotLocale::from_code(v);
        }
    }
    BotLocale::En
}

/// Сравнение токена за постоянное время без раннего выхода по длине (защита от timing-атак).
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    let max_len = a.len().max(b.len());
    for i in 0..max_len {
        let ba = a.get(i).copied().unwrap_or(0);
        let bb = b.get(i).copied().unwrap_or(0);
        diff |= (ba ^ bb) as usize;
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
    let write_fut = async {
        stream.write_all(resp.as_bytes()).await?;
        stream.flush().await
    };
    timeout(Duration::from_secs(WRITE_TIMEOUT_SECS), write_fut)
        .await
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "response write timeout"))?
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
        if let Some((name, val)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("x-internal-token")
        {
            provided_token = Some(val.trim());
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
        snap.set_news_for_locale(
            BotLocale::En,
            Game::LeagueOfLegends,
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
        snap.set_news_for_locale(
            BotLocale::Ru,
            Game::LeagueOfLegends,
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
        snap.set_news_for_locale(
            BotLocale::En,
            Game::Overwatch2,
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
        snap.set_news_for_locale(
            BotLocale::En,
            Game::Valorant,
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
        snap.set_featured_profile_for_locale(
            BotLocale::En,
            &crate::providers::riot::profile::LolProfile {
                game_name: "AevaStyleLol".into(),
                tag_line: "Hecka".into(),
                region: crate::providers::riot::profile::LolRegion::Ru,
                summoner_level: 250,
                profile_icon_url: None,
                solo_rank: None,
                flex_rank: None,
                total_mastery_score: Some(320),
                top_champions: vec![],
                challenges: None,
                recent_form: None,
                recent_matches: vec![],
                dpm_url: "https://dpm.lol/AevaStyleLol-Hecka".into(),
                log_url: "https://www.leagueofgraphs.com/summoner/ru/AevaStyleLol-Hecka".into(),
                fetched_at_unix: Utc::now().timestamp(),
            },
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
        assert!(ok.contains("AevaStyleLol"), "{ok}");
        assert!(ok.contains(&format!("Release {APP_VERSION}")), "{ok}");
        assert!(ok.contains("X-Content-Type-Options: nosniff"), "{ok}");

        let ok_ru = send_raw(
            addr,
            "GET /api/v1/public/overview?locale=ru HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Internal-Token: top-secret-123\r\n\r\n",
        )
        .await;
        assert!(ok_ru.starts_with("HTTP/1.1 200 OK"), "{ok_ru}");
        assert!(ok_ru.contains("Обновление 26.24"), "{ok_ru}");
        assert!(ok_ru.contains(&format!("Релиз {APP_VERSION}")), "{ok_ru}");

        let _ = tx.send(true);
        let _ = handle.await;
    }

    #[test]
    fn embedded_changelog_json_is_valid_and_matches_current_version() {
        let ru = changelog_for_locale(BotLocale::Ru);
        let en = changelog_for_locale(BotLocale::En);
        assert!(!ru.is_empty(), "changelog.json не должен быть пустым");
        assert_eq!(ru.len(), en.len());
        assert_eq!(ru[0].version, APP_VERSION);
        assert!(!ru[0].paragraphs.is_empty());
        assert!(!en[0].paragraphs.is_empty());
    }
}
