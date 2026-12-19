pub mod clash;
pub mod news;
pub mod profile;
pub mod rotation;
pub mod status;

use crate::error::{BotError, Result};
use crate::providers::http::SharedHttpClient;
use crate::storage::BotLocale;
use serde::de::DeserializeOwned;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::RwLock;

#[derive(Debug, Clone)]
pub struct DdragonChampion {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Default)]
pub struct DdragonCatalog {
    pub version: String,
    pub champions: HashMap<i32, DdragonChampion>,
}

type ChampionCatalogCache = HashMap<&'static str, (Instant, DdragonCatalog)>;

#[derive(Clone)]
pub struct RiotClient {
    pub(crate) http: SharedHttpClient,
    pub(crate) api_key: String,
    pub(crate) platform: String,
    pub(crate) news_locale: String,
    pub(crate) article_cache: Arc<RwLock<HashMap<String, (String, String)>>>,
    pub(crate) champion_catalog: Arc<RwLock<ChampionCatalogCache>>,
    pub(crate) match_cache: Arc<RwLock<HashMap<String, profile::CachedMatch>>>,
}

impl RiotClient {
    pub fn new(
        http: SharedHttpClient,
        api_key: String,
        platform: String,
        news_locale: String,
    ) -> Self {
        Self {
            http,
            api_key: api_key.trim().to_string(),
            platform: platform.trim().to_lowercase(),
            news_locale: news_locale.trim().to_string(),
            article_cache: Arc::new(RwLock::new(HashMap::new())),
            champion_catalog: Arc::new(RwLock::new(HashMap::new())),
            match_cache: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub fn default_locale(&self) -> BotLocale {
        BotLocale::from_code(&self.news_locale)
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
        if with_api_key {
            self.http.get_text_with_riot_key(url, &self.api_key).await
        } else {
            self.http.get_text_with_retry(url).await
        }
    }

    pub(crate) async fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T> {
        self.http.get_json_with_riot_key(url, &self.api_key).await
    }
}
