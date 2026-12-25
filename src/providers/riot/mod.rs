pub mod clash;
pub mod news;
pub mod profile;
pub mod rotation;
pub mod status;

use crate::error::{BotError, Result};
use crate::providers::http::SharedHttpClient;
use crate::storage::BotLocale;
use serde::de::DeserializeOwned;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::RwLock;

const MAX_ARTICLE_CACHE_ENTRIES: usize = 100;
const MAX_PROFILE_CACHE_ENTRIES: usize = 64;
pub(crate) const PROFILE_CACHE_TTL: Duration = Duration::from_secs(60);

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

#[derive(Default)]
pub(crate) struct ArticleCacheRing {
    order: VecDeque<String>,
    map: HashMap<String, (String, String)>,
}

impl ArticleCacheRing {
    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }

    pub(crate) fn get(&self, url: &str) -> Option<(String, String)> {
        self.map.get(url).cloned()
    }

    pub(crate) fn insert(&mut self, url: String, value: (String, String)) {
        if let std::collections::hash_map::Entry::Occupied(mut e) = self.map.entry(url.clone()) {
            e.insert(value);
            return;
        }
        if self.order.len() >= MAX_ARTICLE_CACHE_ENTRIES
            && let Some(oldest) = self.order.pop_front()
        {
            self.map.remove(&oldest);
        }
        self.order.push_back(url.clone());
        self.map.insert(url, value);
    }
}

pub(crate) type ProfileCacheKey = (profile::LolRegion, String, String, BotLocale);

#[derive(Default)]
pub(crate) struct ProfileTtlCache {
    order: VecDeque<ProfileCacheKey>,
    map: HashMap<ProfileCacheKey, (Instant, profile::LolProfile)>,
}

impl ProfileTtlCache {
    pub(crate) fn get(&self, key: &ProfileCacheKey) -> Option<profile::LolProfile> {
        self.map.get(key).and_then(|(at, prof)| {
            if at.elapsed() < PROFILE_CACHE_TTL {
                Some(prof.clone())
            } else {
                None
            }
        })
    }

    pub(crate) fn insert(&mut self, key: ProfileCacheKey, prof: profile::LolProfile) {
        let now = Instant::now();
        if let std::collections::hash_map::Entry::Occupied(mut e) = self.map.entry(key.clone()) {
            e.insert((now, prof));
            return;
        }
        if self.order.len() >= MAX_PROFILE_CACHE_ENTRIES
            && let Some(oldest) = self.order.pop_front()
        {
            self.map.remove(&oldest);
        }
        self.order.push_back(key.clone());
        self.map.insert(key, (now, prof));
    }
}

type ChampionCatalogCache = HashMap<&'static str, (Instant, DdragonCatalog)>;

#[derive(Clone)]
pub struct RiotClient {
    pub(crate) http: SharedHttpClient,
    pub(crate) api_key: String,
    pub(crate) platform: String,
    pub(crate) news_locale: String,
    pub(crate) article_cache: Arc<RwLock<ArticleCacheRing>>,
    pub(crate) champion_catalog: Arc<RwLock<ChampionCatalogCache>>,
    pub(crate) match_cache: Arc<RwLock<HashMap<String, profile::CachedMatch>>>,
    pub(crate) profile_cache: Arc<RwLock<ProfileTtlCache>>,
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
            article_cache: Arc::new(RwLock::new(ArticleCacheRing::default())),
            champion_catalog: Arc::new(RwLock::new(HashMap::new())),
            match_cache: Arc::new(RwLock::new(HashMap::new())),
            profile_cache: Arc::new(RwLock::new(ProfileTtlCache::default())),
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
