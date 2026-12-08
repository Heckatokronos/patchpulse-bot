use crate::error::Result;
use serde::{Deserialize, Serialize};
use serenity::all::{ChannelId, GuildId, RoleId, UserId};
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::Hash;
use std::path::{Path, PathBuf};
use tokio::fs;
use tokio::sync::Mutex;

const MAX_HISTORY_ITEMS: usize = 150;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BoundedHistory<T: Eq + Hash + Clone> {
    items: VecDeque<T>,
}

impl<T: Eq + Hash + Clone> BoundedHistory<T> {
    pub fn contains(&self, item: &T) -> bool {
        self.items.contains(item)
    }

    pub fn insert(&mut self, item: T) {
        if self.items.contains(&item) {
            return;
        }
        if self.items.len() >= MAX_HISTORY_ITEMS {
            self.items.pop_front();
        }
        self.items.push_back(item);
    }

    pub fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) {
        for item in iter {
            self.insert(item);
        }
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LolNewsFilter {
    #[default]
    All,
    PatchAndDevOnly,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GuildSettings {
    pub lol_channel: Option<ChannelId>,
    pub clash_voice_channel: Option<ChannelId>,
    pub deadlock_channel: Option<ChannelId>,
    #[serde(default)]
    pub cs2_channel: Option<ChannelId>,
    #[serde(default)]
    pub patch_role: Option<RoleId>,
    #[serde(default)]
    pub clash_role: Option<RoleId>,
    #[serde(default)]
    pub tts_role: Option<RoleId>,
    #[serde(default)]
    pub lol_news_filter: LolNewsFilter,
    #[serde(default)]
    pub auto_threads: bool,
    #[serde(default)]
    pub seen_news: BoundedHistory<String>,
    #[serde(default)]
    pub seen_incidents: BoundedHistory<String>,
    #[serde(default)]
    pub seen_clash_phases: BoundedHistory<i64>,
    #[serde(default)]
    pub reminded_clash_phases: BoundedHistory<i64>,
}

#[derive(Default, Serialize, Deserialize)]
struct StateData {
    #[serde(default, skip_serializing_if = "HashSet::is_empty")]
    seen_incidents: HashSet<String>,
    #[serde(default, skip_serializing_if = "HashSet::is_empty")]
    seen_clash_phases: HashSet<i64>,
    #[serde(default, skip_serializing_if = "HashSet::is_empty")]
    seen_news: HashSet<String>,
    #[serde(default)]
    guilds: HashMap<GuildId, GuildSettings>,
    #[serde(default)]
    user_voices: HashMap<UserId, String>,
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

        let legacy_news = std::mem::take(&mut data.seen_news);
        let legacy_incidents = std::mem::take(&mut data.seen_incidents);
        let legacy_clash = std::mem::take(&mut data.seen_clash_phases);

        if !legacy_news.is_empty() || !legacy_incidents.is_empty() || !legacy_clash.is_empty() {
            for settings in data.guilds.values_mut() {
                settings.seen_news.extend(legacy_news.iter().cloned());
                settings
                    .seen_incidents
                    .extend(legacy_incidents.iter().cloned());
                settings
                    .seen_clash_phases
                    .extend(legacy_clash.iter().copied());
            }
        }

        Self {
            path,
            inner: Mutex::new(data),
        }
    }

    pub async fn set_user_voice(&self, user_id: UserId, voice_id: String) -> Result<()> {
        let mut guard = self.inner.lock().await;
        guard.user_voices.insert(user_id, voice_id);
        self.persist(&guard).await
    }

    pub async fn get_user_voice(&self, user_id: UserId) -> String {
        self.inner
            .lock()
            .await
            .user_voices
            .get(&user_id)
            .cloned()
            .unwrap_or_else(|| "ru-RU-DmitryNeural".to_string())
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

    pub async fn is_incident_seen(&self, guild_id: GuildId, key: &str) -> bool {
        self.inner
            .lock()
            .await
            .guilds
            .get(&guild_id)
            .map(|g| g.seen_incidents.contains(&key.to_string()))
            .unwrap_or(false)
    }

    pub async fn mark_incident_seen(&self, guild_id: GuildId, key: String) -> Result<()> {
        let mut guard = self.inner.lock().await;
        guard
            .guilds
            .entry(guild_id)
            .or_default()
            .seen_incidents
            .insert(key);
        self.persist(&guard).await
    }

    pub async fn is_clash_seen(&self, guild_id: GuildId, phase_id: i64) -> bool {
        self.inner
            .lock()
            .await
            .guilds
            .get(&guild_id)
            .map(|g| g.seen_clash_phases.contains(&phase_id))
            .unwrap_or(false)
    }

    pub async fn mark_clash_seen(&self, guild_id: GuildId, phase_id: i64) -> Result<()> {
        let mut guard = self.inner.lock().await;
        guard
            .guilds
            .entry(guild_id)
            .or_default()
            .seen_clash_phases
            .insert(phase_id);
        self.persist(&guard).await
    }

    pub async fn is_clash_reminded(&self, guild_id: GuildId, phase_id: i64) -> bool {
        self.inner
            .lock()
            .await
            .guilds
            .get(&guild_id)
            .map(|g| g.reminded_clash_phases.contains(&phase_id))
            .unwrap_or(false)
    }

    pub async fn mark_clash_reminded(&self, guild_id: GuildId, phase_id: i64) -> Result<()> {
        let mut guard = self.inner.lock().await;
        guard
            .guilds
            .entry(guild_id)
            .or_default()
            .reminded_clash_phases
            .insert(phase_id);
        self.persist(&guard).await
    }

    pub async fn is_news_seen(&self, guild_id: GuildId, url: &str) -> bool {
        self.inner
            .lock()
            .await
            .guilds
            .get(&guild_id)
            .map(|g| g.seen_news.contains(&url.to_string()))
            .unwrap_or(false)
    }

    pub async fn mark_news_seen(&self, guild_id: GuildId, url: String) -> Result<()> {
        let mut guard = self.inner.lock().await;
        guard
            .guilds
            .entry(guild_id)
            .or_default()
            .seen_news
            .insert(url);
        self.persist(&guard).await
    }

    pub async fn clear_seen_news(&self, guild_id: GuildId) -> Result<()> {
        let mut guard = self.inner.lock().await;
        if let Some(entry) = guard.guilds.get_mut(&guild_id) {
            entry.seen_news.clear();
        }
        self.persist(&guard).await
    }

    pub async fn file_size_bytes(&self) -> u64 {
        fs::metadata(&self.path)
            .await
            .map(|m| m.len())
            .unwrap_or(0)
    }

    async fn persist(&self, data: &StateData) -> Result<()> {
        let json = serde_json::to_string_pretty(data)?;
        let tmp_path = self.path.with_extension("json.tmp");
        fs::write(&tmp_path, json).await?;
        fs::rename(&tmp_path, &self.path).await?;
        Ok(())
    }
}
