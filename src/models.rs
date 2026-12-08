use chrono::{DateTime, Utc};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Game {
    LeagueOfLegends,
    Deadlock,
    CounterStrike2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewsCategory {
    PatchNotes,
    DevBlog,
    General,
}

impl NewsCategory {
    pub fn from_title_and_url(title: &str, url: &str) -> Self {
        let t = title.to_lowercase();
        let u = url.to_lowercase();

        if t.contains("обновление")
            || t.contains("патч")
            || t.contains("patch")
            || t.contains("update")
            || t.contains("release notes")
            || u.contains("patch-")
            || u.contains("-notes")
        {
            Self::PatchNotes
        } else if t.contains("новости разработки")
            || t.contains("dev")
            || t.contains("взгляд на")
            || t.contains("состояние игры")
            || u.contains("/dev/")
        {
            Self::DevBlog
        } else {
            Self::General
        }
    }

    pub fn is_major_patch(self) -> bool {
        matches!(self, Self::PatchNotes)
    }

    pub fn is_patch_or_dev(self) -> bool {
        matches!(self, Self::PatchNotes | Self::DevBlog)
    }
}

#[derive(Debug, Clone)]
pub enum AlertSeverity {
    Incident,
    Maintenance,
}

#[derive(Debug, Clone)]
pub struct StatusAlert {
    pub unique_key: String,
    pub severity: AlertSeverity,
    pub title: String,
    pub description: String,
    pub status_url: String,
}

#[derive(Debug, Clone)]
pub struct ClashPhaseEvent {
    pub phase_id: i64,
    pub cup_title: String,
    pub registration_time: DateTime<Utc>,
    pub start_time: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct NewsArticle {
    pub game: Game,
    pub category: NewsCategory,
    pub url: String,
    pub title: String,
    pub description: String,
    pub full_description: String,
    pub image_url: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ChampionRotation {
    pub free_champions: Vec<String>,
    pub new_player_champions: Vec<String>,
    pub max_new_player_level: i32,
}

pub struct BotMetrics {
    pub started_at: Instant,
    pub poll_cycles: AtomicU64,
    pub poll_errors: AtomicU64,
    pub riot_key_invalid: AtomicBool,
    pub riot_alert_sent: AtomicBool,
    pub last_poll_at: Mutex<Option<DateTime<Utc>>>,
}

impl BotMetrics {
    pub fn new() -> Self {
        Self {
            started_at: Instant::now(),
            poll_cycles: AtomicU64::new(0),
            poll_errors: AtomicU64::new(0),
            riot_key_invalid: AtomicBool::new(false),
            riot_alert_sent: AtomicBool::new(false),
            last_poll_at: Mutex::new(None),
        }
    }

    pub fn record_poll_success(&self) {
        self.poll_cycles.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut guard) = self.last_poll_at.lock() {
            *guard = Some(Utc::now());
        }
    }

    pub fn record_poll_error(&self) {
        self.poll_errors.fetch_add(1, Ordering::Relaxed);
    }
}

impl Default for BotMetrics {
    fn default() -> Self {
        Self::new()
    }
}
