use std::env;

#[derive(Clone)]
pub struct Config {
    pub discord_token: String,
    pub riot_api_key: String,
    pub riot_platform: String,
    pub news_locale: String,
    pub poll_interval_secs: u64,
}

impl Config {
    pub fn from_env() -> Self {
        dotenvy::dotenv().ok();

        Self {
            discord_token: must_env("DISCORD_TOKEN"),
            riot_api_key: must_env("RIOT_API_KEY"),
            riot_platform: env::var("RIOT_PLATFORM").unwrap_or_else(|_| "ru".into()),
            news_locale: env::var("NEWS_LOCALE").unwrap_or_else(|_| "ru-ru".into()),
            poll_interval_secs: env::var("POLL_INTERVAL_SECS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(900),
        }
    }
}

fn must_env(key: &str) -> String {
    env::var(key).unwrap_or_else(|_| panic!("Не задана обязательная переменная {key}"))
}
