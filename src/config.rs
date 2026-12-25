use dotenvy::dotenv;
use std::env;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const APP_USER_AGENT: &str = concat!("PatchPulseBot/", env!("CARGO_PKG_VERSION"));
pub const HTTP_TIMEOUT_SECS: u64 = 15;
pub const HTTP_MAX_RETRIES: u64 = 3;

#[derive(Clone)]
pub struct Config {
    pub discord_token: String,
    pub riot_api_key: String,
    pub riot_platform: String,
    pub news_locale: String,
    pub state_path: String,
    pub poll_interval_secs: u64,
    pub presence_rotate_secs: u64,
    pub news_fetch_limit: usize,
    pub clash_remind_mins: i64,
    pub edge_tts_bin: String,
    pub tts_timeout_secs: u64,
    pub tts_max_chars: usize,
    pub tts_idle_timeout_secs: u64,
    pub tts_rate: String,
    pub tts_daemon_url: String,
    pub tts_daemon_token: Option<String>,
    pub web_api_bind: String,
    pub web_api_token: Option<String>,
    pub web_demo_lol_profile: Option<String>,
    pub web_demo_lol_region: Option<String>,
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("discord_token", &"[REDACTED]")
            .field("riot_api_key", &"[REDACTED]")
            .field("riot_platform", &self.riot_platform)
            .field("news_locale", &self.news_locale)
            .field("state_path", &self.state_path)
            .field("poll_interval_secs", &self.poll_interval_secs)
            .field("presence_rotate_secs", &self.presence_rotate_secs)
            .field("news_fetch_limit", &self.news_fetch_limit)
            .field("clash_remind_mins", &self.clash_remind_mins)
            .field("edge_tts_bin", &self.edge_tts_bin)
            .field("tts_timeout_secs", &self.tts_timeout_secs)
            .field("tts_max_chars", &self.tts_max_chars)
            .field("tts_idle_timeout_secs", &self.tts_idle_timeout_secs)
            .field("tts_rate", &self.tts_rate)
            .field("tts_daemon_url", &self.tts_daemon_url)
            .field(
                "tts_daemon_token",
                &self.tts_daemon_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("web_api_bind", &self.web_api_bind)
            .field(
                "web_api_token",
                &self.web_api_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("web_demo_lol_profile", &self.web_demo_lol_profile)
            .field("web_demo_lol_region", &self.web_demo_lol_region)
            .finish()
    }
}

fn env_parse<T: std::str::FromStr>(key: &str, default: T) -> T {
    env::var(key)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

impl Config {
    pub fn from_env() -> Self {
        dotenv().ok();

        let news_locale = env::var("RIOT_NEWS_LOCALE")
            .or_else(|_| env::var("NEWS_LOCALE"))
            .unwrap_or_else(|_| "en-us".into());

        Self {
            discord_token: env::var("DISCORD_TOKEN").expect("DISCORD_TOKEN не задан в .env"),
            riot_api_key: env::var("RIOT_API_KEY").expect("RIOT_API_KEY не задан в .env"),
            riot_platform: env::var("RIOT_PLATFORM").unwrap_or_else(|_| "ru".into()),
            news_locale,
            state_path: env::var("STATE_PATH").unwrap_or_else(|_| "state.json".into()),
            poll_interval_secs: env_parse("POLL_INTERVAL_SECS", 300).max(1),
            presence_rotate_secs: env_parse("PRESENCE_ROTATE_SECS", 45).max(1),
            news_fetch_limit: env_parse("NEWS_FETCH_LIMIT", 5).max(1),
            clash_remind_mins: env_parse("CLASH_REMIND_MINS", 35).max(0),
            edge_tts_bin: env::var("EDGE_TTS_BIN").unwrap_or_else(|_| "edge-tts".into()),
            tts_timeout_secs: env_parse("TTS_TIMEOUT_SECS", 16).max(1),
            tts_max_chars: env_parse("TTS_MAX_CHARS", 500).max(1),
            tts_idle_timeout_secs: env_parse("TTS_IDLE_TIMEOUT_SECS", 900),
            tts_rate: env::var("TTS_RATE").unwrap_or_else(|_| "+0%".into()),
            tts_daemon_url: env::var("TTS_DAEMON_URL")
                .unwrap_or_else(|_| "http://127.0.0.1:8765/tts".into()),
            tts_daemon_token: env::var("TTS_DAEMON_TOKEN")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            web_api_bind: env::var("WEB_API_BIND").unwrap_or_else(|_| "127.0.0.1:8766".into()),
            web_api_token: env::var("WEB_API_TOKEN")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            web_demo_lol_profile: match env::var("WEB_DEMO_LOL_PROFILE") {
                Ok(raw) => {
                    let trimmed = raw.trim();
                    if trimmed.is_empty()
                        || trimmed.eq_ignore_ascii_case("off")
                        || trimmed.eq_ignore_ascii_case("none")
                    {
                        None
                    } else {
                        Some(trimmed.to_string())
                    }
                }
                Err(_) => Some("AevaStyleLol#Hecka".into()),
            },
            web_demo_lol_region: env::var("WEB_DEMO_LOL_REGION")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
        }
    }
}
