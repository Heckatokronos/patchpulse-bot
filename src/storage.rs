use crate::error::{BotError, Result};
use crate::models::Game;
use serde::{Deserialize, Serialize};
use serenity::all::{ChannelId, GuildId, MessageId, RoleId, ScheduledEventId, UserId};
use std::borrow::Borrow;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::hash::Hash;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::fs;
use tokio::io::AsyncWriteExt;
use tokio::sync::RwLock;
use tracing::{error, warn};

const MAX_HISTORY_ITEMS: usize = 150;
const MAX_CLASH_PHASE_ENTRIES: usize = 64;
const MAX_PERSISTED_LFG_CARDS: usize = 60;
const MAX_UNFLUSHED_ITEMS: usize = 500;

pub fn game_storage_key(game: Game) -> &'static str {
    game.meta().key
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BotLocale {
    #[default]
    En,
    Ru,
}

impl BotLocale {
    pub const ALL: [Self; 2] = [Self::En, Self::Ru];

    pub fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Ru => "ru",
        }
    }

    pub fn riot_news_locale(self) -> &'static str {
        match self {
            Self::En => "en-us",
            Self::Ru => "ru-ru",
        }
    }

    pub fn ddragon_locale(self) -> &'static str {
        match self {
            Self::En => "en_US",
            Self::Ru => "ru_RU",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::Ru => "Русский",
        }
    }

    pub fn from_code(raw: &str) -> Self {
        let lower = raw.trim().to_ascii_lowercase();
        if lower == "ru" || lower.starts_with("ru-") || lower.starts_with("ru_") {
            Self::Ru
        } else {
            Self::En
        }
    }

    pub fn from_discord_locale(raw: Option<&str>) -> Self {
        match raw {
            Some(loc) if loc.trim().to_ascii_lowercase().starts_with("ru") => Self::Ru,
            _ => Self::En,
        }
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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedLfgCard {
    pub title: String,
    #[serde(default)]
    pub slots: HashMap<String, UserId>,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub locale: BotLocale,
    #[serde(default)]
    pub guild_id: Option<GuildId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkedLolProfile {
    pub game_name: String,
    pub tag_line: String,
    pub platform: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GuildSettings {
    #[serde(default)]
    pub locale: BotLocale,
    pub lol_channel: Option<ChannelId>,
    #[serde(default)]
    pub clash_channel: Option<ChannelId>,
    pub clash_voice_channel: Option<ChannelId>,
    pub deadlock_channel: Option<ChannelId>,
    #[serde(default)]
    pub cs2_channel: Option<ChannelId>,
    #[serde(default)]
    pub dota2_channel: Option<ChannelId>,
    #[serde(default)]
    pub overwatch_channel: Option<ChannelId>,
    #[serde(default)]
    pub valorant_channel: Option<ChannelId>,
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
    pub seen_news_by_game: HashMap<String, BoundedHistory<String>>,
    #[serde(default)]
    pub seen_incidents: BoundedHistory<String>,
    #[serde(default)]
    pub seen_clash_phases: BoundedHistory<i64>,
    #[serde(default)]
    pub reminded_clash_phases: BoundedHistory<i64>,
    #[serde(default)]
    pub clash_phases: HashMap<i64, ClashPhaseState>,
}

impl GuildSettings {
    pub fn channel_for(&self, game: Game) -> Option<ChannelId> {
        match game {
            Game::LeagueOfLegends => self.lol_channel,
            Game::Valorant => self.valorant_channel,
            Game::Overwatch2 => self.overwatch_channel,
            Game::Deadlock => self.deadlock_channel,
            Game::CounterStrike2 => self.cs2_channel,
            Game::Dota2 => self.dota2_channel,
        }
    }

    pub fn set_channel(&mut self, game: Game, channel: Option<ChannelId>) {
        match game {
            Game::LeagueOfLegends => self.lol_channel = channel,
            Game::Valorant => self.valorant_channel = channel,
            Game::Overwatch2 => self.overwatch_channel = channel,
            Game::Deadlock => self.deadlock_channel = channel,
            Game::CounterStrike2 => self.cs2_channel = channel,
            Game::Dota2 => self.dota2_channel = channel,
        }
    }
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
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    user_lol_profiles: HashMap<UserId, LinkedLolProfile>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    lfg_cards: HashMap<MessageId, PersistedLfgCard>,
}

/// Временные отметки уже доставленных в Discord сообщений/событий,
/// которые не удалось записать в `state.json` из-за ошибки диска.
/// Исключают дубли в Discord на следующем цикле и дозаписываются при восстановлении диска.
#[derive(Default, Clone)]
struct UnflushedDeliveries {
    news: HashMap<(GuildId, String), Game>,
    incidents: HashSet<(GuildId, String)>,
    clash_events: HashMap<(GuildId, i64), ScheduledEventId>,
    clash_announced: HashSet<(GuildId, i64)>,
    clash_reminded: HashSet<(GuildId, i64)>,
}

impl UnflushedDeliveries {
    fn is_empty(&self) -> bool {
        self.news.is_empty()
            && self.incidents.is_empty()
            && self.clash_events.is_empty()
            && self.clash_announced.is_empty()
            && self.clash_reminded.is_empty()
    }

    fn apply_to(&self, data: &mut StateData) {
        for ((guild_id, url), &game) in &self.news {
            if let Some(guild) = data.guilds.get_mut(guild_id) {
                guild
                    .seen_news_by_game
                    .entry(game_storage_key(game).to_string())
                    .or_default()
                    .insert(url.clone());
            }
        }
        for (guild_id, key) in &self.incidents {
            if let Some(guild) = data.guilds.get_mut(guild_id) {
                guild.seen_incidents.insert(key.clone());
            }
        }
        for (&(guild_id, phase_id), &ev_id) in &self.clash_events {
            if let Some(guild) = data.guilds.get_mut(&guild_id) {
                let entry = guild.clash_phases.entry(phase_id).or_default();
                if entry.event_id.is_none() && !entry.cancelled {
                    entry.event_id = Some(ev_id);
                }
            }
        }
        for &(guild_id, phase_id) in &self.clash_announced {
            if let Some(guild) = data.guilds.get_mut(&guild_id) {
                guild
                    .clash_phases
                    .entry(phase_id)
                    .or_default()
                    .text_announced = true;
            }
        }
        for &(guild_id, phase_id) in &self.clash_reminded {
            if let Some(guild) = data.guilds.get_mut(&guild_id) {
                guild.clash_phases.entry(phase_id).or_default().reminded = true;
            }
        }
    }

    fn clear(&mut self) {
        self.news.clear();
        self.incidents.clear();
        self.clash_events.clear();
        self.clash_announced.clear();
        self.clash_reminded.clear();
    }

    fn remove_guild(&mut self, guild_id: GuildId) {
        self.news.retain(|(gid, _), _| *gid != guild_id);
        self.incidents.retain(|(gid, _)| *gid != guild_id);
        self.clash_events.retain(|(gid, _), _| *gid != guild_id);
        self.clash_announced.retain(|(gid, _)| *gid != guild_id);
        self.clash_reminded.retain(|(gid, _)| *gid != guild_id);
    }
}

pub struct StateStore {
    path: PathBuf,
    inner: RwLock<StateData>,
    unflushed: RwLock<UnflushedDeliveries>,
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

        // Однократная миграция legacy seen_clash_phases / reminded_clash_phases в clash_phases:
        // очищаем старые поля после переноса, чтобы обрезанные фазы не воскресали при перезапуске.
        for settings in data.guilds.values_mut() {
            if !settings.seen_clash_phases.items.is_empty() {
                for &phase_id in &settings.seen_clash_phases.items {
                    settings
                        .clash_phases
                        .entry(phase_id)
                        .or_default()
                        .text_announced = true;
                }
                settings.seen_clash_phases.clear();
                migrated = true;
            }
            if !settings.reminded_clash_phases.items.is_empty() {
                for &phase_id in &settings.reminded_clash_phases.items {
                    settings.clash_phases.entry(phase_id).or_default().reminded = true;
                }
                settings.reminded_clash_phases.clear();
                migrated = true;
            }
        }

        let store = Self {
            path,
            inner: RwLock::new(data),
            unflushed: RwLock::new(UnflushedDeliveries::default()),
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

    /// Транзакционная запись: сначала готовит копию (подмешивая уже доставленные в Discord
    /// unflushed-отметки, если ранее был сбой диска) и атомарно записывает на диск,
    /// и только после успеха обновляет состояние в памяти и очищает unflushed-буфер.
    async fn mutate_and_persist<F, R>(&self, f: F) -> Result<R>
    where
        F: FnOnce(&mut StateData) -> R,
    {
        let mut guard = self.inner.write().await;
        let mut unflushed = self.unflushed.write().await;
        let mut next = guard.clone();
        if !unflushed.is_empty() {
            unflushed.apply_to(&mut next);
        }
        let result = f(&mut next);
        self.persist(&next).await?;
        *guard = next;
        unflushed.clear();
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

    pub async fn set_user_lol_profile(
        &self,
        user_id: UserId,
        profile: LinkedLolProfile,
    ) -> Result<()> {
        self.mutate_and_persist(|data| {
            data.user_lol_profiles.insert(user_id, profile);
        })
        .await
    }

    pub async fn get_user_lol_profile(&self, user_id: UserId) -> Option<LinkedLolProfile> {
        self.inner
            .read()
            .await
            .user_lol_profiles
            .get(&user_id)
            .cloned()
    }

    pub async fn remove_user_lol_profile(&self, user_id: UserId) -> Result<bool> {
        let exists = self
            .inner
            .read()
            .await
            .user_lol_profiles
            .contains_key(&user_id);
        if !exists {
            return Ok(false);
        }
        self.mutate_and_persist(|data| data.user_lol_profiles.remove(&user_id).is_some())
            .await
    }

    pub async fn get_lfg_card(&self, message_id: MessageId) -> Option<PersistedLfgCard> {
        self.inner.read().await.lfg_cards.get(&message_id).cloned()
    }

    pub async fn upsert_lfg_card(
        &self,
        message_id: MessageId,
        card: PersistedLfgCard,
    ) -> Result<()> {
        self.mutate_and_persist(|data| {
            data.lfg_cards.insert(message_id, card);
            if data.lfg_cards.len() > MAX_PERSISTED_LFG_CARDS {
                let mut by_time: Vec<(MessageId, i64)> = data
                    .lfg_cards
                    .iter()
                    .map(|(&id, c)| (id, c.updated_at))
                    .collect();
                by_time.sort_by_key(|&(_, ts)| ts);
                let to_remove = data.lfg_cards.len() - MAX_PERSISTED_LFG_CARDS;
                for (old_id, _) in by_time.into_iter().take(to_remove) {
                    if old_id != message_id {
                        data.lfg_cards.remove(&old_id);
                    }
                }
            }
        })
        .await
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
            self.unflushed.write().await.remove_guild(guild_id);
            return Ok(false);
        }
        self.mutate_and_persist(|data| {
            data.lfg_cards.retain(|_, c| c.guild_id != Some(guild_id));
            data.guilds.remove(&guild_id).is_some()
        })
        .await
    }

    pub async fn guild_settings(&self, guild_id: GuildId) -> Option<GuildSettings> {
        self.inner.read().await.guilds.get(&guild_id).cloned()
    }

    pub async fn guild_locale(&self, guild_id: GuildId) -> BotLocale {
        self.inner
            .read()
            .await
            .guilds
            .get(&guild_id)
            .map(|g| g.locale)
            .unwrap_or_default()
    }

    pub async fn all_guild_settings(&self) -> HashMap<GuildId, GuildSettings> {
        self.inner.read().await.guilds.clone()
    }

    pub async fn is_incident_seen(&self, guild_id: GuildId, key: &str) -> bool {
        let inner = self.inner.read().await;
        if inner
            .guilds
            .get(&guild_id)
            .is_some_and(|g| g.seen_incidents.contains(key))
        {
            return true;
        }
        let unflushed = self.unflushed.read().await;
        unflushed.incidents.contains(&(guild_id, key.to_string()))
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

    pub async fn record_unflushed_incident(&self, guild_id: GuildId, key: String) {
        let mut guard = self.unflushed.write().await;
        if guard.incidents.len() < MAX_UNFLUSHED_ITEMS {
            guard.incidents.insert((guild_id, key));
        }
    }

    pub async fn clash_phase_state(
        &self,
        guild_id: GuildId,
        phase_id: i64,
    ) -> Option<ClashPhaseState> {
        let inner = self.inner.read().await;
        let unflushed = self.unflushed.read().await;

        let mut state = inner
            .guilds
            .get(&guild_id)
            .and_then(|g| g.clash_phases.get(&phase_id).cloned());

        let pending_ev = unflushed.clash_events.get(&(guild_id, phase_id)).copied();
        let pending_txt = unflushed.clash_announced.contains(&(guild_id, phase_id));
        let pending_rem = unflushed.clash_reminded.contains(&(guild_id, phase_id));

        if pending_ev.is_some() || pending_txt || pending_rem {
            let entry = state.get_or_insert_with(ClashPhaseState::default);
            if entry.event_id.is_none() && !entry.cancelled {
                entry.event_id = pending_ev;
            }
            if pending_txt {
                entry.text_announced = true;
            }
            if pending_rem {
                entry.reminded = true;
            }
        }

        state
    }

    pub async fn record_unflushed_clash_event(
        &self,
        guild_id: GuildId,
        phase_id: i64,
        event_id: ScheduledEventId,
    ) {
        let mut guard = self.unflushed.write().await;
        if guard.clash_events.len() < MAX_UNFLUSHED_ITEMS {
            guard.clash_events.insert((guild_id, phase_id), event_id);
        }
    }

    pub async fn record_unflushed_clash_announced(&self, guild_id: GuildId, phase_id: i64) {
        let mut guard = self.unflushed.write().await;
        if guard.clash_announced.len() < MAX_UNFLUSHED_ITEMS {
            guard.clash_announced.insert((guild_id, phase_id));
        }
    }

    pub async fn record_unflushed_clash_reminded(&self, guild_id: GuildId, phase_id: i64) {
        let mut guard = self.unflushed.write().await;
        if guard.clash_reminded.len() < MAX_UNFLUSHED_ITEMS {
            guard.clash_reminded.insert((guild_id, phase_id));
        }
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
        let inner = self.inner.read().await;
        if inner.guilds.get(&guild_id).is_some_and(|g| {
            g.seen_clash_phases.contains(&phase_id)
                || g.clash_phases
                    .get(&phase_id)
                    .is_some_and(|st| st.text_announced)
        }) {
            return true;
        }
        let unflushed = self.unflushed.read().await;
        unflushed.clash_announced.contains(&(guild_id, phase_id))
    }

    pub async fn mark_clash_seen(&self, guild_id: GuildId, phase_id: i64) -> Result<()> {
        self.mutate_and_persist(|data| {
            let guild = data.guilds.entry(guild_id).or_default();
            guild
                .clash_phases
                .entry(phase_id)
                .or_default()
                .text_announced = true;
        })
        .await
    }

    pub async fn is_clash_reminded(&self, guild_id: GuildId, phase_id: i64) -> bool {
        let inner = self.inner.read().await;
        if inner.guilds.get(&guild_id).is_some_and(|g| {
            g.reminded_clash_phases.contains(&phase_id)
                || g.clash_phases.get(&phase_id).is_some_and(|st| st.reminded)
        }) {
            return true;
        }
        let unflushed = self.unflushed.read().await;
        unflushed.clash_reminded.contains(&(guild_id, phase_id))
    }

    pub async fn mark_clash_reminded(&self, guild_id: GuildId, phase_id: i64) -> Result<()> {
        self.mutate_and_persist(|data| {
            let guild = data.guilds.entry(guild_id).or_default();
            guild.clash_phases.entry(phase_id).or_default().reminded = true;
        })
        .await
    }

    pub async fn is_news_seen(&self, guild_id: GuildId, url: &str) -> bool {
        let inner = self.inner.read().await;
        if inner.guilds.get(&guild_id).is_some_and(|g| {
            g.seen_news.contains(url) || g.seen_news_by_game.values().any(|hist| hist.contains(url))
        }) {
            return true;
        }
        let unflushed = self.unflushed.read().await;
        unflushed.news.contains_key(&(guild_id, url.to_string()))
    }

    pub async fn is_game_news_seen(&self, guild_id: GuildId, game: Game, url: &str) -> bool {
        let key = game_storage_key(game);
        let inner = self.inner.read().await;
        if inner.guilds.get(&guild_id).is_some_and(|g| {
            g.seen_news_by_game
                .get(key)
                .is_some_and(|hist| hist.contains(url))
                || g.seen_news.contains(url)
        }) {
            return true;
        }
        let unflushed = self.unflushed.read().await;
        unflushed.news.contains_key(&(guild_id, url.to_string()))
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

    pub async fn mark_game_news_seen(
        &self,
        guild_id: GuildId,
        game: Game,
        url: String,
    ) -> Result<()> {
        self.mark_game_news_seen_batch(guild_id, game, vec![url])
            .await
    }

    pub async fn mark_game_news_seen_batch(
        &self,
        guild_id: GuildId,
        game: Game,
        urls: Vec<String>,
    ) -> Result<()> {
        if urls.is_empty() {
            return Ok(());
        }
        let key = game_storage_key(game).to_string();
        self.mutate_and_persist(|data| {
            let guild = data.guilds.entry(guild_id).or_default();
            let hist = guild.seen_news_by_game.entry(key).or_default();
            for url in urls {
                hist.insert(url);
            }
        })
        .await
    }

    pub async fn record_unflushed_news(&self, guild_id: GuildId, game: Game, url: String) {
        let mut guard = self.unflushed.write().await;
        if guard.news.len() < MAX_UNFLUSHED_ITEMS {
            guard.news.insert((guild_id, url), game);
        }
    }

    pub async fn clear_seen_news(&self, guild_id: GuildId) -> Result<()> {
        // mutate_and_persist применяет unflushed к next до вызова замыкания и очищает unflushed только при успешном persist
        self.mutate_and_persist(|data| {
            if let Some(entry) = data.guilds.get_mut(&guild_id) {
                entry.seen_news.clear();
                entry.seen_news_by_game.clear();
            }
        })
        .await
    }

    pub async fn clear_seen_news_for_game<F>(
        &self,
        guild_id: GuildId,
        game: Game,
        mut legacy_matcher: F,
    ) -> Result<()>
    where
        F: FnMut(&str) -> bool,
    {
        let key = game_storage_key(game);
        self.mutate_and_persist(|data| {
            if let Some(entry) = data.guilds.get_mut(&guild_id) {
                entry.seen_news_by_game.remove(key);
                entry.seen_news.retain(|url| !legacy_matcher(url));
            }
        })
        .await
    }

    pub async fn clear_seen_news_matching<F>(
        &self,
        guild_id: GuildId,
        mut should_clear: F,
    ) -> Result<()>
    where
        F: FnMut(&str) -> bool,
    {
        self.mutate_and_persist(|data| {
            if let Some(entry) = data.guilds.get_mut(&guild_id) {
                entry.seen_news.retain(|url| !should_clear(url));
                for hist in entry.seen_news_by_game.values_mut() {
                    hist.retain(|url| !should_clear(url));
                }
            }
        })
        .await
    }

    pub async fn file_size_bytes(&self) -> u64 {
        fs::metadata(&self.path).await.map(|m| m.len()).unwrap_or(0)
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
        let mut file = fs::File::create(&tmp_path).await?;
        file.write_all(json.as_bytes()).await?;
        file.flush().await?;
        file.sync_all().await?;
        drop(file);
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

    #[tokio::test]
    async fn legacy_clash_migration_runs_once_and_unflushed_flushes_on_recovery() {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("patchpulse_state_mig_{ts}"));
        fs::create_dir_all(&dir).await.unwrap();
        let state_path = dir.join("state.json");
        let guild = GuildId::new(7);

        let legacy_json = serde_json::json!({
            "guilds": {
                "7": {
                    "locale": "en",
                    "seen_clash_phases": [101],
                    "reminded_clash_phases": [101]
                }
            }
        });
        fs::write(&state_path, legacy_json.to_string())
            .await
            .unwrap();

        let store = StateStore::load(&state_path).await;
        let phase = store.clash_phase_state(guild, 101).await.unwrap();
        assert!(phase.text_announced);
        assert!(phase.reminded);
        let settings = store.guild_settings(guild).await.unwrap();
        assert!(settings.seen_clash_phases.items.is_empty());
        assert!(settings.reminded_clash_phases.items.is_empty());

        // Имитируем отметку unflushed после сбоя диска, затем проверяем сброс при восстановлении
        store.record_unflushed_incident(guild, "inc-1".into()).await;
        store.record_unflushed_clash_reminded(guild, 202).await;
        assert!(store.is_incident_seen(guild, "inc-1").await);
        assert!(store.is_clash_reminded(guild, 202).await);

        store
            .set_user_voice(UserId::new(1), "en-US-JennyNeural".into())
            .await
            .unwrap();

        let reloaded = StateStore::load(&state_path).await;
        assert!(reloaded.is_incident_seen(guild, "inc-1").await);
        assert!(reloaded.is_clash_reminded(guild, 202).await);

        let _ = fs::remove_dir_all(&dir).await;
    }
}
