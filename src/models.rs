use chrono::{DateTime, Utc};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Game {
    LeagueOfLegends,
    Valorant,
    Overwatch2,
    Deadlock,
    CounterStrike2,
    Dota2,
}

#[derive(Debug, Clone, Copy)]
pub struct GameMeta {
    pub key: &'static str,
    pub display_name: &'static str,
    pub short_name: &'static str,
    pub card_label: &'static str,
    pub embed_color: u32,
    pub presence_emoji: &'static str,
    pub is_localized: bool,
    pub steam_app_id: Option<u32>,
    pub url_hints: &'static [&'static str],
}

impl Game {
    pub const ALL: [Self; 6] = [
        Self::LeagueOfLegends,
        Self::Valorant,
        Self::Overwatch2,
        Self::Deadlock,
        Self::CounterStrike2,
        Self::Dota2,
    ];

    pub const fn meta(self) -> GameMeta {
        match self {
            Self::LeagueOfLegends => GameMeta {
                key: "lol",
                display_name: "League of Legends",
                short_name: "LoL",
                card_label: "League of Legends",
                embed_color: 0xC89B3C,
                presence_emoji: "📘",
                is_localized: true,
                steam_app_id: None,
                url_hints: &["leagueoflegends.com"],
            },
            Self::Valorant => GameMeta {
                key: "valorant",
                display_name: "VALORANT",
                short_name: "VALORANT",
                card_label: "VALORANT • Riot Games",
                embed_color: 0xFF4655,
                presence_emoji: "🎯",
                is_localized: true,
                steam_app_id: None,
                url_hints: &["playvalorant.com", "valorantesports.com"],
            },
            Self::Overwatch2 => GameMeta {
                key: "overwatch2",
                display_name: "Overwatch 2",
                short_name: "OW2",
                card_label: "Overwatch 2 • Blizzard",
                embed_color: 0xF99E1A,
                presence_emoji: "🧡",
                is_localized: true,
                steam_app_id: Some(2357570),
                url_hints: &["overwatch.blizzard.com", "/2357570", "overwatch"],
            },
            Self::Deadlock => GameMeta {
                key: "deadlock",
                display_name: "Deadlock",
                short_name: "Deadlock",
                card_label: "Deadlock • Valve",
                embed_color: 0xE05A2B,
                presence_emoji: "🔮",
                is_localized: false,
                steam_app_id: Some(1422450),
                url_hints: &["playdeadlock.com", "/1422450", "deadlock"],
            },
            Self::CounterStrike2 => GameMeta {
                key: "cs2",
                display_name: "Counter-Strike 2",
                short_name: "CS2",
                card_label: "Counter-Strike 2 • Valve",
                embed_color: 0xDE9B35,
                presence_emoji: "🔫",
                is_localized: false,
                steam_app_id: Some(730),
                url_hints: &["/730", "counter-strike", "counterstrike"],
            },
            Self::Dota2 => GameMeta {
                key: "dota2",
                display_name: "Dota 2",
                short_name: "Dota 2",
                card_label: "Dota 2 • Valve",
                embed_color: 0xC23C2A,
                presence_emoji: "🛡️",
                is_localized: false,
                steam_app_id: Some(570),
                url_hints: &["/570", "dota2", "dota-2"],
            },
        }
    }

    pub fn url_matches(self, url: &str) -> bool {
        let lower = url.to_ascii_lowercase();
        self.meta()
            .url_hints
            .iter()
            .any(|hint| lower.contains(hint))
    }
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

        // Явные признаки блога разработчиков проверяем до общих слов вроде "update"
        if u.contains("/dev/")
            || t.contains("новости разработки")
            || t.contains("dev update")
            || t.contains("dev blog")
            || t.contains("взгляд на")
            || t.contains("состояние игры")
        {
            Self::DevBlog
        } else if t.contains("обновление")
            || t.contains("патч")
            || t.contains("patch")
            || t.contains("update")
            || t.contains("release notes")
            || u.contains("patch-")
            || u.contains("-notes")
        {
            Self::PatchNotes
        } else if t.contains("dev") {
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
    pub max_new_player_level: Option<i32>,
}

#[derive(Debug, Clone, Default)]
pub struct PresenceSnapshot {
    pub patches: HashMap<Game, String>,
    pub latest: HashMap<Game, String>,
    pub lol_status: Option<String>,
    pub clash_status: Option<String>,
    pub guilds_count: usize,
}

impl PresenceSnapshot {
    pub fn build_pool(&self) -> Vec<String> {
        let mut pool = vec![
            "🎮 LoL • Valorant • OW2 • CS2 • Dota 2 • Deadlock".to_string(),
            "🔄 Free Champions • /rotation".to_string(),
            "⚔️ Clash LFG • /clash_lfg".to_string(),
        ];

        for game in Game::ALL {
            if let Some(p) = self.patches.get(&game) {
                pool.push(p.clone());
            }
        }
        if self.guilds_count > 0 {
            pool.push(format!("📡 Servers: {} • /setup", self.guilds_count));
        }
        if let Some(s) = &self.lol_status {
            pool.push(s.clone());
        }
        if let Some(s) = &self.clash_status {
            pool.push(s.clone());
        }
        for game in Game::ALL {
            if let Some(s) = self.latest.get(&game) {
                pool.push(s.clone());
            }
        }

        pool
    }
}

pub struct BotMetrics {
    pub started_at: Instant,
    pub poll_cycles: AtomicU64,
    pub poll_errors: AtomicU64,
    pub riot_key_invalid: AtomicBool,
    pub riot_status_unauthorized: AtomicBool,
    pub riot_clash_unauthorized: AtomicBool,
    pub riot_alert_sent: AtomicBool,
    pub deadlock_checked: AtomicBool,
    pub deadlock_rss_ok: AtomicBool,
    pub deadlock_steam_ok: AtomicBool,
    pub last_poll_at: Mutex<Option<DateTime<Utc>>>,
    pub presence: RwLock<PresenceSnapshot>,
}

impl BotMetrics {
    pub fn new() -> Self {
        Self {
            started_at: Instant::now(),
            poll_cycles: AtomicU64::new(0),
            poll_errors: AtomicU64::new(0),
            riot_key_invalid: AtomicBool::new(false),
            riot_status_unauthorized: AtomicBool::new(false),
            riot_clash_unauthorized: AtomicBool::new(false),
            riot_alert_sent: AtomicBool::new(false),
            deadlock_checked: AtomicBool::new(false),
            deadlock_rss_ok: AtomicBool::new(false),
            deadlock_steam_ok: AtomicBool::new(false),
            last_poll_at: Mutex::new(None),
            presence: RwLock::new(PresenceSnapshot::default()),
        }
    }

    pub fn set_riot_status_auth(&self, unauthorized: bool) {
        self.riot_status_unauthorized
            .store(unauthorized, Ordering::Relaxed);
        self.refresh_riot_key_summary();
    }

    pub fn set_riot_clash_auth(&self, unauthorized: bool) {
        self.riot_clash_unauthorized
            .store(unauthorized, Ordering::Relaxed);
        self.refresh_riot_key_summary();
    }

    fn refresh_riot_key_summary(&self) {
        let invalid = self.riot_status_unauthorized.load(Ordering::Relaxed)
            || self.riot_clash_unauthorized.load(Ordering::Relaxed);
        self.riot_key_invalid.store(invalid, Ordering::Relaxed);
        if !invalid {
            self.riot_alert_sent.store(false, Ordering::Relaxed);
        }
    }

    pub fn is_riot_key_invalid(&self) -> bool {
        self.riot_key_invalid.load(Ordering::Relaxed)
    }

    pub fn record_deadlock_sources(&self, rss_ok: bool, steam_ok: bool) {
        self.deadlock_checked.store(true, Ordering::Relaxed);
        self.deadlock_rss_ok.store(rss_ok, Ordering::Relaxed);
        self.deadlock_steam_ok.store(steam_ok, Ordering::Relaxed);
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

    pub fn update_presence<F>(&self, f: F)
    where
        F: FnOnce(&mut PresenceSnapshot),
    {
        if let Ok(mut guard) = self.presence.write() {
            f(&mut guard);
        }
    }

    pub fn presence_pool(&self) -> Vec<String> {
        self.presence
            .read()
            .map(|g| g.build_pool())
            .unwrap_or_else(|_| {
                vec!["🎮 LoL • Valorant • OW2 • CS2 • Dota 2 • Deadlock".to_string()]
            })
    }
}

impl Default for BotMetrics {
    fn default() -> Self {
        Self::new()
    }
}
