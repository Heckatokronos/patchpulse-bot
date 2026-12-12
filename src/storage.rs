use crate::error::{BotError, Result};
use serde::{Deserialize, Serialize};
use serenity::all::{ChannelId, GuildId, RoleId, ScheduledEventId, UserId};
use std::borrow::Borrow;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::hash::Hash;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::fs;
use tokio::sync::RwLock;
use tracing::{error, warn};

const MAX_HISTORY_ITEMS: usize = 150;
const MAX_CLASH_PHASE_ENTRIES: usize = 64;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BoundedHistory<T: Eq + Hash + Clone> {
    items: VecDeque<T>,
}

impl<T: Eq + Hash + Clone> BoundedHistory<T> {
    pub fn contains<Q>(&self, item: &Q) -> bool
    where
        T: Borrow<Q>,
        Q: Eq + ?Sized,
    {
        self.items.iter().any(|existing| existing.borrow() == item)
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

    pub fn retain<F>(&mut self, f: F)
    where
        F: FnMut(&T) -> bool,
    {
        self.items.retain(f);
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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClashPhaseState {
    #[serde(default)]
    pub event_id: Option<ScheduledEventId>,
    #[serde(default)]
    pub text_announced: bool,
    #[serde(default)]
    pub reminded: bool,
    #[serde(default)]
    pub start_time_unix: i64,
    #[serde(default)]
    pub cup_title: String,
    #[serde(default)]
    pub cancelled: bool,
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
    #[serde(default)]
    pub clash_phases: HashMap<i64, ClashPhaseState>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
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
    inner: RwLock<StateData>,
    persist_blocked: AtomicBool,
}

impl StateStore {
    pub async fn load(path: impl AsRef<Path>) -> Self {
        let path = path.as_ref().to_path_buf();
        let mut persist_blocked = false;

        let mut data: StateData = match fs::read(&path).await {
            Ok(raw_bytes) => match serde_json::from_slice(&raw_bytes) {
                Ok(parsed) => parsed,
                Err(e) => {
                    let ts = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs();
                    let mut backup_os = OsString::from(path.as_os_str());
                    backup_os.push(format!(".corrupt.{ts}"));
                    let backup_path = PathBuf::from(backup_os);
                    error!(
                        "Повреждён файл состояния {} ({e}). Сохраняем исходные байты в {}",
                        path.display(),
                        backup_path.display()
                    );
                    if let Err(write_err) = fs::write(&backup_path, &raw_bytes).await {
                        error!(
                            "Не удалось сохранить резервную копию повреждённого состояния ({write_err}) - запись в {} заблокирована до восстановления",
                            path.display()
                        );
                        persist_blocked = true;
                    }
                    StateData::default()
                }
            },
            Err(e) if e.kind() == ErrorKind::NotFound => StateData::default(),
            Err(e) => {
                error!(
                    "Не удалось прочитать файл состояния {} ({e}) - запись заблокирована для защиты исходного файла",
                    path.display()
                );
                persist_blocked = true;
                StateData::default()
            }
        };

        let legacy_news = std::mem::take(&mut data.seen_news);
        let legacy_incidents = std::mem::take(&mut data.seen_incidents);
        let legacy_clash = std::mem::take(&mut data.seen_clash_phases);

        let mut migrated =
            !legacy_news.is_empty() || !legacy_incidents.is_empty() || !legacy_clash.is_empty();
        if migrated {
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

        // Мигрируем legacy seen_clash_phases / reminded_clash_phases в clash_phases
        for settings in data.guilds.values_mut() {
            for &phase_id in &settings.seen_clash_phases.items {
                let entry = settings.clash_phases.entry(phase_id).or_default();
                if !entry.text_announced {
                    entry.text_announced = true;
                    migrated = true;
                }
            }
            for &phase_id in &settings.reminded_clash_phases.items {
                let entry = settings.clash_phases.entry(phase_id).or_default();
                if !entry.reminded {
                    entry.reminded = true;
                    migrated = true;
                }
            }
        }

        let store = Self {
            path,
            inner: RwLock::new(data),
            persist_blocked: AtomicBool::new(persist_blocked),
        };

        if migrated && !persist_blocked {
            let guard = store.inner.read().await;
            if let Err(e) = store.persist(&guard).await {
                warn!("Не удалось сохранить state.json после миграции legacy-полей: {e}");
            }
        }

        store
    }

    /// Транзакционная запись: сначала готовит копию и атомарно записывает на диск,
    /// и только после успеха обновляет состояние в памяти.
    async fn mutate_and_persist<F, R>(&self, f: F) -> Result<R>
    where
        F: FnOnce(&mut StateData) -> R,
    {
        let mut guard = self.inner.write().await;
        let mut next = guard.clone();
        let result = f(&mut next);
        self.persist(&next).await?;
        *guard = next;
        Ok(result)
    }

    pub async fn set_user_voice(&self, user_id: UserId, voice_id: String) -> Result<()> {
        self.mutate_and_persist(|data| {
            data.user_voices.insert(user_id, voice_id);
        })
        .await
    }

    pub async fn get_user_voice(&self, user_id: UserId) -> String {
        self.inner
            .read()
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
        self.mutate_and_persist(|data| {
            let entry = data.guilds.entry(guild_id).or_default();
            f(entry);
            entry.clone()
        })
        .await
    }

    pub async fn remove_guild(&self, guild_id: GuildId) -> Result<bool> {
        let exists = self.inner.read().await.guilds.contains_key(&guild_id);
        if !exists {
            return Ok(false);
        }
        self.mutate_and_persist(|data| data.guilds.remove(&guild_id).is_some())
            .await
    }

    pub async fn guild_settings(&self, guild_id: GuildId) -> Option<GuildSettings> {
        self.inner.read().await.guilds.get(&guild_id).cloned()
    }

    pub async fn all_guild_settings(&self) -> HashMap<GuildId, GuildSettings> {
        self.inner.read().await.guilds.clone()
    }

    pub async fn is_incident_seen(&self, guild_id: GuildId, key: &str) -> bool {
        self.inner
            .read()
            .await
            .guilds
            .get(&guild_id)
            .map(|g| g.seen_incidents.contains(key))
            .unwrap_or(false)
    }

    pub async fn mark_incident_seen(&self, guild_id: GuildId, key: String) -> Result<()> {
        self.mutate_and_persist(|data| {
            data.guilds
                .entry(guild_id)
                .or_default()
                .seen_incidents
                .insert(key);
        })
        .await
    }

    pub async fn clash_phase_state(
        &self,
        guild_id: GuildId,
        phase_id: i64,
    ) -> Option<ClashPhaseState> {
        self.inner
            .read()
            .await
            .guilds
            .get(&guild_id)
            .and_then(|g| g.clash_phases.get(&phase_id).cloned())
    }

    pub async fn update_clash_phase_state<F>(
        &self,
        guild_id: GuildId,
        phase_id: i64,
        f: F,
    ) -> Result<ClashPhaseState>
    where
        F: FnOnce(&mut ClashPhaseState),
    {
        self.mutate_and_persist(|data| {
            let guild = data.guilds.entry(guild_id).or_default();
            let state = guild.clash_phases.entry(phase_id).or_default();
            f(state);
            let snapshot = state.clone();

            if snapshot.text_announced {
                guild.seen_clash_phases.insert(phase_id);
            }
            if snapshot.reminded {
                guild.reminded_clash_phases.insert(phase_id);
            }

            // Ограничиваем размер карты clash_phases, удаляя самые старые записи
            if guild.clash_phases.len() > MAX_CLASH_PHASE_ENTRIES {
                let mut by_time: Vec<(i64, i64)> = guild
                    .clash_phases
                    .iter()
                    .map(|(&id, st)| (id, st.start_time_unix))
                    .collect();
                by_time.sort_by_key(|&(_, ts)| ts);
                let to_remove = guild.clash_phases.len() - MAX_CLASH_PHASE_ENTRIES;
                for (old_id, _) in by_time.into_iter().take(to_remove) {
                    if old_id != phase_id {
                        guild.clash_phases.remove(&old_id);
                    }
                }
            }

            snapshot
        })
        .await
    }

    pub async fn is_clash_seen(&self, guild_id: GuildId, phase_id: i64) -> bool {
        self.inner
            .read()
            .await
            .guilds
            .get(&guild_id)
            .map(|g| {
                g.seen_clash_phases.contains(&phase_id)
                    || g.clash_phases
                        .get(&phase_id)
                        .is_some_and(|st| st.text_announced)
            })
            .unwrap_or(false)
    }

    pub async fn mark_clash_seen(&self, guild_id: GuildId, phase_id: i64) -> Result<()> {
        self.mutate_and_persist(|data| {
            let guild = data.guilds.entry(guild_id).or_default();
            guild.seen_clash_phases.insert(phase_id);
            guild.clash_phases.entry(phase_id).or_default().text_announced = true;
        })
        .await
    }

    pub async fn is_clash_reminded(&self, guild_id: GuildId, phase_id: i64) -> bool {
        self.inner
            .read()
            .await
            .guilds
            .get(&guild_id)
            .map(|g| {
                g.reminded_clash_phases.contains(&phase_id)
                    || g.clash_phases
                        .get(&phase_id)
                        .is_some_and(|st| st.reminded)
            })
            .unwrap_or(false)
    }

    pub async fn mark_clash_reminded(&self, guild_id: GuildId, phase_id: i64) -> Result<()> {
        self.mutate_and_persist(|data| {
            let guild = data.guilds.entry(guild_id).or_default();
            guild.reminded_clash_phases.insert(phase_id);
            guild.clash_phases.entry(phase_id).or_default().reminded = true;
        })
        .await
    }

    pub async fn is_news_seen(&self, guild_id: GuildId, url: &str) -> bool {
        self.inner
            .read()
            .await
            .guilds
            .get(&guild_id)
            .map(|g| g.seen_news.contains(url))
            .unwrap_or(false)
    }

    pub async fn mark_news_seen(&self, guild_id: GuildId, url: String) -> Result<()> {
        self.mutate_and_persist(|data| {
            data.guilds
                .entry(guild_id)
                .or_default()
                .seen_news
                .insert(url);
        })
        .await
    }

    pub async fn clear_seen_news(&self, guild_id: GuildId) -> Result<()> {
        self.mutate_and_persist(|data| {
            if let Some(entry) = data.guilds.get_mut(&guild_id) {
                entry.seen_news.clear();
            }
        })
        .await
    }

    pub async fn clear_seen_news_matching<F>(&self, guild_id: GuildId, mut should_clear: F) -> Result<()>
    where
        F: FnMut(&str) -> bool,
    {
        self.mutate_and_persist(|data| {
            if let Some(entry) = data.guilds.get_mut(&guild_id) {
                entry.seen_news.retain(|url| !should_clear(url));
            }
        })
        .await
    }

    pub async fn file_size_bytes(&self) -> u64 {
        fs::metadata(&self.path)
            .await
            .map(|m| m.len())
            .unwrap_or(0)
    }

    async fn persist(&self, data: &StateData) -> Result<()> {
        if self.persist_blocked.load(Ordering::Acquire) {
            return Err(BotError::Io(std::io::Error::other(format!(
                "Запись в {} заблокирована из-за ошибки чтения исходного файла состояния",
                self.path.display()
            ))));
        }

        let json = serde_json::to_string_pretty(data)?;
        let mut tmp_os = OsString::from(self.path.as_os_str());
        tmp_os.push(".tmp");
        let tmp_path = PathBuf::from(tmp_os);
        fs::write(&tmp_path, json).await?;
        fs::rename(&tmp_path, &self.path).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_history_evicts_oldest_and_supports_borrowed_lookup() {
        let mut history = BoundedHistory::default();
        for i in 0..(MAX_HISTORY_ITEMS + 5) {
            history.insert(format!("url-{i}"));
        }
        assert!(!history.contains("url-0"));
        assert!(!history.contains("url-4"));
        assert!(history.contains("url-5"));
        assert!(history.contains(&format!("url-{}", MAX_HISTORY_ITEMS + 4)));
    }

    #[tokio::test]
    async fn load_backs_up_corrupt_state_file() {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("patchpulse_state_test_{ts}"));
        fs::create_dir_all(&dir).await.unwrap();
        let state_path = dir.join("state.json");
        fs::write(&state_path, "{broken json").await.unwrap();

        let store = StateStore::load(&state_path).await;
        assert!(store.all_guild_settings().await.is_empty());

        let mut entries = fs::read_dir(&dir).await.unwrap();
        let mut found_backup = false;
        while let Some(entry) = entries.next_entry().await.unwrap() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("state.json.corrupt.") {
                let content = fs::read_to_string(entry.path()).await.unwrap();
                assert_eq!(content, "{broken json");
                found_backup = true;
            }
        }

        let _ = fs::remove_dir_all(&dir).await;
        assert!(
            found_backup,
            "Должна создаться резервная копия повреждённого state.json"
        );
    }
}
