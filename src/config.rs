use dotenvy::dotenv;
use std::env;

pub struct Config {
    pub discord_token: String,
    pub riot_api_key: String,
    pub riot_platform: String,
    pub news_locale: String,
    pub poll_interval_secs: u64,
}

impl Config {
    pub fn from_env() -> Self {
        dotenv().ok();

        Self {
            discord_token: env::var("DISCORD_TOKEN").expect("DISCORD_TOKEN не задан в .env"),
            riot_api_key: env::var("RIOT_API_KEY").expect("RIOT_API_KEY не задан в .env"),
            riot_platform: env::var("RIOT_PLATFORM").unwrap_or_else(|_| "ru".into()),
            news_locale: env::var("RIOT_NEWS_LOCALE").unwrap_or_else(|_| "ru-ru".into()),
            poll_interval_secs: env::var("POLL_INTERVAL_SECS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(300),
        }
    }
}
