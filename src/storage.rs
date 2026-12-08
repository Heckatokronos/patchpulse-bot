use crate::error::Result;
use serde::{Deserialize, Serialize};
use serenity::all::{ChannelId, GuildId};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use tokio::fs;
use tokio::sync::Mutex;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GuildSettings {
    pub lol_channel: Option<ChannelId>,
    pub clash_voice_channel: Option<ChannelId>,
    pub deadlock_channel: Option<ChannelId>,
    #[serde(default)]
    pub seen_news: HashSet<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct StateData {
    seen_incidents: HashSet<String>,
    seen_clash_phases: HashSet<i64>,
    #[serde(default, skip_serializing_if = "HashSet::is_empty")]
    seen_news: HashSet<String>,
    #[serde(default)]
    guilds: HashMap<GuildId, GuildSettings>,
}

pub struct StateStore {
    path: PathBuf,
    inner: Mutex<StateData>,
}

impl StateStore {
    pub async fn load(path: impl AsRef<Path>) -> Self {
        let path = path.as_ref().to_path_buf();
        let mut data: StateData = match fs::read_to_string(&path).await {
            Ok(raw) => serde_json::from_str(&raw).unwrap_or_default(),
            Err(_) => StateData::default(),
        };

        // Миграция старого глобального seen_news в настройки каждого сервера без дублей
        if !data.seen_news.is_empty() {
            let legacy = std::mem::take(&mut data.seen_news);
            for settings in data.guilds.values_mut() {
                settings.seen_news.extend(legacy.iter().cloned());
            }
        }

        Self {
            path,
            inner: Mutex::new(data),
        }
    }

    pub async fn update_guild_settings<F>(&self, guild_id: GuildId, f: F) -> Result<GuildSettings>
    where
        F: FnOnce(&mut GuildSettings),
    {
        let mut guard = self.inner.lock().await;
        let entry = guard.guilds.entry(guild_id).or_default();
        f(entry);
        let updated = entry.clone();
        self.persist(&guard).await?;
        Ok(updated)
    }

    pub async fn guild_settings(&self, guild_id: GuildId) -> Option<GuildSettings> {
        self.inner.lock().await.guilds.get(&guild_id).cloned()
    }

    pub async fn all_guild_settings(&self) -> HashMap<GuildId, GuildSettings> {
        self.inner.lock().await.guilds.clone()
    }

    pub async fn is_incident_seen(&self, key: &str) -> bool {
        self.inner.lock().await.seen_incidents.contains(key)
    }

    pub async fn mark_incident_seen(&self, key: String) -> Result<()> {
        let mut guard = self.inner.lock().await;
        guard.seen_incidents.insert(key);
        self.persist(&guard).await
    }

    pub async fn is_clash_seen(&self, phase_id: i64) -> bool {
        self.inner.lock().await.seen_clash_phases.contains(&phase_id)
    }

    pub async fn mark_clash_seen(&self, phase_id: i64) -> Result<()> {
        let mut guard = self.inner.lock().await;
        guard.seen_clash_phases.insert(phase_id);
        self.persist(&guard).await
    }

    pub async fn is_news_seen(&self, guild_id: GuildId, url: &str) -> bool {
        self.inner
            .lock()
            .await
            .guilds
            .get(&guild_id)
            .map(|g| g.seen_news.contains(url))
            .unwrap_or(false)
    }

    pub async fn mark_news_seen(&self, guild_id: GuildId, url: String) -> Result<()> {
        let mut guard = self.inner.lock().await;
        let entry = guard.guilds.entry(guild_id).or_default();
        entry.seen_news.insert(url);
        self.persist(&guard).await
    }

    pub async fn clear_seen_news(&self, guild_id: GuildId) -> Result<()> {
        let mut guard = self.inner.lock().await;
        if let Some(entry) = guard.guilds.get_mut(&guild_id) {
            entry.seen_news.clear();
        }
        self.persist(&guard).await
    }

    async fn persist(&self, data: &StateData) -> Result<()> {
        let json = serde_json::to_string_pretty(data)?;
        let tmp_path = self.path.with_extension("json.tmp");
        fs::write(&tmp_path, json).await?;
        fs::rename(&tmp_path, &self.path).await?;
        Ok(())
    }
}
