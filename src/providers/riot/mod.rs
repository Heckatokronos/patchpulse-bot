pub mod clash;
pub mod news;
pub mod rotation;
pub mod status;

use crate::config::{APP_USER_AGENT, HTTP_MAX_RETRIES, HTTP_TIMEOUT_SECS};
use crate::error::{BotError, Result};
use crate::providers::text::truncate_with_ellipsis;
use reqwest::StatusCode;
use serde::de::DeserializeOwned;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::RwLock;
use tokio::time::sleep;

type ChampionNameCache = Option<(Instant, HashMap<i32, String>)>;

#[derive(Clone)]
pub struct RiotClient {
    pub(crate) http: reqwest::Client,
    pub(crate) api_key: String,
    pub(crate) platform: String,
    pub(crate) news_locale: String,
    pub(crate) article_cache: Arc<RwLock<HashMap<String, (String, String)>>>,
    pub(crate) champion_names: Arc<RwLock<ChampionNameCache>>,
}

impl RiotClient {
    pub fn new(api_key: String, platform: String, news_locale: String) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(APP_USER_AGENT)
            .timeout(Duration::from_secs(HTTP_TIMEOUT_SECS))
            .build()
            .expect("Failed to build reqwest client");

        Self {
            http,
            api_key: api_key.trim().to_string(),
            platform: platform.trim().to_lowercase(),
            news_locale: news_locale.trim().to_string(),
            article_cache: Arc::new(RwLock::new(HashMap::new())),
            champion_names: Arc::new(RwLock::new(None)),
        }
    }

    pub(crate) fn ddragon_locale(&self) -> &'static str {
        match self.news_locale.to_lowercase().as_str() {
            "ru-ru" => "ru_RU",
            "en-us" => "en_US",
            "en-gb" => "en_GB",
            "ko-kr" => "ko_KR",
            _ => "en_US",
        }
    }

    pub async fn fetch_live_patch_version(&self) -> Result<String> {
        let raw = self
            .get_text_with_retry(
                "https://ddragon.leagueoflegends.com/api/versions.json",
                false,
            )
            .await?;
        let versions: Vec<String> = serde_json::from_str(&raw)?;
        let latest = versions
            .first()
            .ok_or_else(|| BotError::Parse("Пустой список версий Data Dragon".into()))?;

        let parts: Vec<&str> = latest.split('.').collect();
        if parts.len() >= 2 {
            Ok(format!("{}.{}", parts[0], parts[1]))
        } else {
            Ok(latest.clone())
        }
    }

    pub(crate) async fn get_text_with_retry(
        &self,
        url: &str,
        with_api_key: bool,
    ) -> Result<String> {
        let mut last_err = None;

        for attempt in 0..HTTP_MAX_RETRIES {
            let mut req = self.http.get(url);
            if with_api_key {
                req = req.header("X-Riot-Token", &self.api_key);
            }

            match req.send().await {
                Ok(resp) => {
                    let status = resp.status();
                    let body = resp.text().await?;
                    if status.is_success() {
                        return Ok(body);
                    }
                    if with_api_key
                        && (status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN)
                    {
                        return Err(BotError::RiotUnauthorized {
                            status: status.as_u16(),
                        });
                    }
                    if (status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error())
                        && attempt + 1 < HTTP_MAX_RETRIES
                    {
                        sleep(Duration::from_secs(1 << attempt)).await;
                        continue;
                    }
                    return Err(BotError::Parse(format!(
                        "HTTP {status} для {url}: {}",
                        truncate_with_ellipsis(&body, 300)
                    )));
                }
                Err(e) => {
                    last_err = Some(e);
                    if attempt + 1 < HTTP_MAX_RETRIES {
                        sleep(Duration::from_secs(1 << attempt)).await;
                    }
                }
            }
        }

        match last_err {
            Some(e) => Err(BotError::Http(e)),
            None => Err(BotError::Parse(format!(
                "Исчерпаны попытки HTTP-запроса для {url}"
            ))),
        }
    }

    pub(crate) async fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T> {
        let body = self.get_text_with_retry(url, true).await?;
        serde_json::from_str::<T>(&body).map_err(|e| {
            BotError::Parse(format!(
                "Ошибка JSON ({e}) для {url}: {}",
                truncate_with_ellipsis(&body, 300)
            ))
        })
    }
}
