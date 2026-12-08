pub mod clash;
pub mod news;
pub mod status;

use crate::error::{BotError, Result};
use serde::de::DeserializeOwned;

#[derive(Clone)]
pub struct RiotClient {
    pub(crate) http: reqwest::Client,
    pub(crate) api_key: String,
    pub(crate) platform: String,
    pub(crate) news_locale: String,
}

impl RiotClient {
    pub fn new(api_key: String, platform: String, news_locale: String) -> Self {
        let http = reqwest::Client::builder()
            .user_agent("PatchPulseBot/0.2")
            .build()
            .expect("Failed to build reqwest client");

        Self {
            http,
            api_key: api_key.trim().to_string(),
            platform: platform.trim().to_lowercase(),
            news_locale: news_locale.trim().to_string(),
        }
    }

    pub(crate) async fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T> {
        let resp = self
            .http
            .get(url)
            .header("X-Riot-Token", &self.api_key)
            .send()
            .await?;
        let status = resp.status();
        let body = resp.text().await?;

        if !status.is_success() {
            return Err(BotError::Parse(format!("Riot API HTTP {status}: {body}")));
        }

        serde_json::from_str::<T>(&body).map_err(|e| {
            BotError::Parse(format!("Ошибка JSON ({e}) для {url}: {body}"))
        })
    }
}
