use super::commands::diagnostics::{build_health_v2_components, build_status_v2_components};
use super::commands::profile::{ProfileView, build_lol_profile_v2_components};
use super::components_v2::{
    V2ButtonStyle, action_row, button_action, button_link, container, defer_v2_update,
    edit_v2_interaction_response, is_valid_discord_link_url, respond_v2_message, respond_v2_update,
    section, separator, text_display,
};
use crate::error::Result;
use crate::models::BotMetrics;
use crate::providers::riot::RiotClient;
use crate::providers::riot::profile::LolProfile;
use crate::providers::text::{strip_trailing_ellipsis_line, truncate_with_ellipsis};
use crate::storage::{BotLocale, PersistedLfgCard, StateStore};
use chrono::Utc;
use serde_json::Value;
use serenity::all::{
    ButtonStyle, ComponentInteraction, Context, CreateActionRow, CreateButton, CreateEmbed,
    CreateEmbedFooter, CreateInteractionResponse, CreateInteractionResponseMessage, GuildId,
    MessageId, UserId,
};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, RwLock};
use tracing::warn;

pub const READ_ARTICLE_PREFIX: &str = "pp_read:";
pub const LFG_PREFIX: &str = "pp_lfg:";
pub const LFG_ACTION_LEAVE: &str = "leave";
pub const LFG_TITLE_PREFIX: &str = "⚔️ Сбор команды на Clash: ";
pub const REFRESH_STATUS_ID: &str = "pp_refresh:status";
pub const REFRESH_HEALTH_ID: &str = "pp_refresh:health";
pub const PROFILE_PREFIX: &str = "pp_prof:";

const MAX_FULL_ARTICLES: usize = 100;
const MAX_LFG_MESSAGES: usize = 200;
const MAX_PROFILE_CARDS: usize = 100;
const MAX_PROFILE_COOLDOWN_USERS: usize = 512;
const PROFILE_REFRESH_COOLDOWN: Duration = Duration::from_secs(15);

static PROFILE_CARD_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
pub struct CachedProfileCard {
    pub profile: LolProfile,
    pub view: ProfileView,
    pub locale: BotLocale,
    pub last_refresh: Instant,
    pub in_flight: bool,
}

pub enum ProfileRefreshGate {
    Missing,
    InFlight(BotLocale),
    Cooldown(BotLocale, u64),
    Allowed(Box<CachedProfileCard>),
}

#[derive(Clone)]
pub struct CachedArticle {
    pub title: String,
    pub full_text: String,
    pub url: Option<String>,
}

#[derive(Clone, Default)]
pub struct LfgCardState {
    pub title: String,
    pub slots: HashMap<ClashRole, UserId>,
    pub locale: BotLocale,
    pub guild_id: Option<GuildId>,
}

#[derive(Default)]
pub struct InteractionStore {
    articles: RwLock<ArticleRing>,
    lfg_locks: RwLock<HashMap<MessageId, Arc<Mutex<()>>>>,
    lfg_states: RwLock<LfgStateRing>,
    profiles: RwLock<ProfileCardRing>,
    profile_cmd_cooldowns: RwLock<HashMap<UserId, Instant>>,
}

#[derive(Default)]
struct ProfileCardRing {
    order: VecDeque<String>,
    map: HashMap<String, CachedProfileCard>,
}

#[derive(Default)]
struct ArticleRing {
    order: VecDeque<String>,
    map: HashMap<String, CachedArticle>,
}

#[derive(Default)]
struct LfgStateRing {
    order: VecDeque<MessageId>,
    map: HashMap<MessageId, LfgCardState>,
}

impl InteractionStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn put_article(&self, title: String, full_text: String) -> String {
        self.put_article_with_url(title, full_text, None).await
    }

    pub async fn put_article_with_url(
        &self,
        title: String,
        full_text: String,
        url: Option<String>,
    ) -> String {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        title.hash(&mut hasher);
        full_text.hash(&mut hasher);
        let base_id = format!("{:x}", hasher.finish());

        let mut guard = self.articles.write().await;
        let mut id = base_id.clone();
        let mut suffix = 1u32;
        while let Some(existing) = guard.map.get(&id) {
            if existing.title == title && existing.full_text == full_text {
                return id;
            }
            id = format!("{base_id}-{suffix}");
            suffix += 1;
        }

        if guard.order.len() >= MAX_FULL_ARTICLES
            && let Some(old) = guard.order.pop_front()
        {
            guard.map.remove(&old);
        }
        guard.order.push_back(id.clone());
        guard.map.insert(
            id.clone(),
            CachedArticle {
                title,
                full_text,
                url,
            },
        );
        id
    }

    pub async fn get_article(&self, id: &str) -> Option<(String, String)> {
        self.articles
            .read()
            .await
            .map
            .get(id)
            .map(|a| (a.title.clone(), a.full_text.clone()))
    }

    pub async fn get_article_full(&self, id: &str) -> Option<CachedArticle> {
        self.articles.read().await.map.get(id).cloned()
    }

    pub async fn put_profile_card(&self, card: CachedProfileCard) -> String {
        let seq = PROFILE_CARD_SEQ.fetch_add(1, Ordering::Relaxed);
        let ts = Utc::now().timestamp() as u64;
        let id = format!("{:x}{:x}", ts & 0xFFFF_FFFF, seq);

        let mut guard = self.profiles.write().await;
        if guard.order.len() >= MAX_PROFILE_CARDS
            && let Some(old) = guard.order.pop_front()
        {
            guard.map.remove(&old);
        }
        guard.order.push_back(id.clone());
        guard.map.insert(id.clone(), card);
        id
    }

    pub async fn get_profile_card(&self, id: &str) -> Option<CachedProfileCard> {
        self.profiles.read().await.map.get(id).cloned()
    }

    pub async fn set_profile_view(
        &self,
        id: &str,
        next_view: ProfileView,
    ) -> Option<CachedProfileCard> {
        let mut guard = self.profiles.write().await;
        let card = guard.map.get_mut(id)?;
        card.view = next_view;
        Some(card.clone())
    }

    pub async fn try_begin_profile_refresh(&self, id: &str) -> ProfileRefreshGate {
        let mut guard = self.profiles.write().await;
        let Some(card) = guard.map.get_mut(id) else {
            return ProfileRefreshGate::Missing;
        };
        if card.in_flight {
            return ProfileRefreshGate::InFlight(card.locale);
        }
        let elapsed = card.last_refresh.elapsed();
        if elapsed < PROFILE_REFRESH_COOLDOWN {
            let wait_secs = (PROFILE_REFRESH_COOLDOWN - elapsed).as_secs().max(1);
            return ProfileRefreshGate::Cooldown(card.locale, wait_secs);
        }
        card.in_flight = true;
        ProfileRefreshGate::Allowed(Box::new(card.clone()))
    }

    pub async fn finish_profile_refresh(
        &self,
        id: &str,
        fresh: Option<LolProfile>,
    ) -> Option<CachedProfileCard> {
        let mut guard = self.profiles.write().await;
        let card = guard.map.get_mut(id)?;
        card.in_flight = false;
        if let Some(profile) = fresh {
            card.profile = profile;
            card.last_refresh = Instant::now();
        }
        Some(card.clone())
    }

    /// Проверяет и атомарно фиксирует per-user кулдаун для `/profile lol` и `/profile link`.
    pub async fn check_profile_command_cooldown(
        &self,
        user_id: UserId,
        cooldown: Duration,
    ) -> Option<u64> {
        let mut guard = self.profile_cmd_cooldowns.write().await;
        if let Some(&last) = guard.get(&user_id) {
            let elapsed = last.elapsed();
            if elapsed < cooldown {
                return Some((cooldown - elapsed).as_secs().max(1));
            }
        }
        if guard.len() >= MAX_PROFILE_COOLDOWN_USERS {
            guard.retain(|_, ts| ts.elapsed() < cooldown);
            if guard.len() >= MAX_PROFILE_COOLDOWN_USERS
                && let Some((&oldest_uid, _)) = guard.iter().min_by_key(|(_, ts)| *ts)
            {
                guard.remove(&oldest_uid);
            }
        }
        guard.insert(user_id, Instant::now());
        None
    }

    pub async fn register_lfg(&self, message_id: MessageId, title: String) {
        self.set_lfg_card(
            message_id,
            LfgCardState {
                title,
                slots: HashMap::new(),
                locale: BotLocale::En,
                guild_id: None,
            },
        )
        .await;
    }

    pub async fn load_lfg_card_durable(
        &self,
        state_store: &StateStore,
        message_id: MessageId,
    ) -> Option<LfgCardState> {
        if let Some(cached) = self.get_lfg_card(message_id).await {
            return Some(cached);
        }
        let persisted = state_store.get_lfg_card(message_id).await?;
        let mut slots = HashMap::new();
        for (code, uid) in persisted.slots {
            if let Some(role) = ClashRole::from_code(&code) {
                slots.insert(role, uid);
            }
        }
        let card = LfgCardState {
            title: persisted.title,
            slots,
            locale: persisted.locale,
            guild_id: persisted.guild_id,
        };
        self.set_lfg_card(message_id, card.clone()).await;
        Some(card)
    }

    pub async fn save_lfg_card_durable(
        &self,
        state_store: &StateStore,
        message_id: MessageId,
        card: LfgCardState,
    ) {
        let persisted = PersistedLfgCard {
            title: card.title.clone(),
            slots: card
                .slots
                .iter()
                .map(|(role, &uid)| (role.code().to_string(), uid))
                .collect(),
            updated_at: Utc::now().timestamp(),
            locale: card.locale,
            guild_id: card.guild_id,
        };
        self.set_lfg_card(message_id, card).await;
        if let Err(e) = state_store.upsert_lfg_card(message_id, persisted).await {
            warn!("Не удалось сохранить LFG-карточку {message_id} в state.json: {e}");
        }
    }

    async fn lfg_lock(&self, message_id: MessageId) -> Arc<Mutex<()>> {
        if let Some(lock) = self.lfg_locks.read().await.get(&message_id).cloned() {
            return lock;
        }
        let mut guard = self.lfg_locks.write().await;
        if guard.len() >= MAX_LFG_MESSAGES {
            guard.retain(|_, v| Arc::strong_count(v) > 1);
        }
        guard
            .entry(message_id)
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    async fn get_lfg_card(&self, message_id: MessageId) -> Option<LfgCardState> {
        self.lfg_states.read().await.map.get(&message_id).cloned()
    }

    async fn set_lfg_card(&self, message_id: MessageId, card: LfgCardState) {
        let mut guard = self.lfg_states.write().await;
        if !guard.map.contains_key(&message_id) {
            if guard.order.len() >= MAX_LFG_MESSAGES
                && let Some(old) = guard.order.pop_front()
            {
                guard.map.remove(&old);
            }
            guard.order.push_back(message_id);
        }
        guard.map.insert(message_id, card);
    }

    /// Применяет действие игрока к составу Clash. Вызывается под per-message блокировкой.
    pub fn apply_lfg_action(
        slots: &mut HashMap<ClashRole, UserId>,
        action: &str,
        user_id: UserId,
    ) -> std::result::Result<(), &'static str> {
        if action == LFG_ACTION_LEAVE {
            slots.retain(|_, uid| *uid != user_id);
            return Ok(());
        }
        if let Some(role) = ClashRole::from_code(action) {
            match slots.get(&role).copied() {
                Some(current) if current == user_id => {
                    slots.remove(&role);
                }
                Some(_) => {
                    return Err("Эта роль уже занята другим игроком.");
                }
                None => {
                    slots.retain(|_, uid| *uid != user_id);
                    slots.insert(role, user_id);
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClashRole {
    Top,
    Jungle,
    Mid,
    Bot,
    Support,
}

impl ClashRole {
    pub const ALL: [Self; 5] = [Self::Top, Self::Jungle, Self::Mid, Self::Bot, Self::Support];

    pub fn code(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Jungle => "jgl",
            Self::Mid => "mid",
            Self::Bot => "bot",
            Self::Support => "sup",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Top => "🛡️ Top",
            Self::Jungle => "🌲 Jungle",
            Self::Mid => "⚡ Mid",
            Self::Bot => "🏹 Bot",
            Self::Support => "✨ Support",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "top" => Some(Self::Top),
            "jgl" => Some(Self::Jungle),
            "mid" => Some(Self::Mid),
            "bot" => Some(Self::Bot),
            "sup" => Some(Self::Support),
            _ => None,
        }
    }
}

/// Нормализует сырое название карточки `/clash_lfg` перед сохранением в state.json
/// (без Markdown-экранирования, чтобы при повторном рендере не происходило двойного экранирования).
pub fn normalize_lfg_title_raw(raw: &str) -> String {
    let flat: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    truncate_with_ellipsis(&flat, 160)
}

/// Убирает переносы строк/управляющие символы и экранирует Discord Markdown/ссылки в заголовке LFG.
pub fn sanitize_lfg_title(raw: &str) -> String {
    let flat = normalize_lfg_title_raw(raw);
    let mut escaped = String::with_capacity(flat.len());
    for ch in flat.chars() {
        if matches!(
            ch,
            '\\' | '[' | ']' | '*' | '_' | '~' | '`' | '|' | '>' | '#'
        ) {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    truncate_with_ellipsis(&escaped, 180)
}

/// Интерактивная карточка сбора команды Clash на Components V2 (по Section на каждую роль).
pub fn build_lfg_v2_components(
    title: &str,
    slots: &HashMap<ClashRole, UserId>,
    locale: BotLocale,
) -> Vec<Value> {
    let filled = slots.len();
    let accent = if filled == 5 { 0x57F287 } else { 0x0AC8B9 };
    let safe_title = sanitize_lfg_title(title);

    let (filled_label, subtitle, open_text, release_btn, claim_btn, leave_btn) = match locale {
        BotLocale::Ru => (
            "Собрано",
            if filled == 5 {
                "✅ **Состав укомплектован (5/5)! Удачи в сетке!**"
            } else {
                "Нажмите **Занять** справа от роли, чтобы войти в состав (повторное нажатие освободит слот)."
            },
            "*свободно*",
            "Освободить",
            "Занять",
            "Покинуть состав",
        ),
        BotLocale::En => (
            "Filled",
            if filled == 5 {
                "✅ **Roster complete (5/5)! Good luck in the bracket!**"
            } else {
                "Click **Claim** next to a role to join the roster (click again to leave your slot)."
            },
            "*open*",
            "Leave slot",
            "Claim",
            "Leave roster",
        ),
    };

    let mut children = vec![
        text_display(format!(
            "-# PatchPulse LFG • {filled_label} {filled}/5\n## ⚔️ {safe_title}\n{subtitle}"
        )),
        separator(true, 1),
    ];

    for role in ClashRole::ALL {
        let (occupant, btn_label, btn_style) = match slots.get(&role) {
            Some(uid) => (format!("<@{uid}>"), release_btn, V2ButtonStyle::Success),
            None => (open_text.to_string(), claim_btn, V2ButtonStyle::Secondary),
        };
        children.push(section(
            vec![text_display(format!("**{}** · {occupant}", role.label()))],
            button_action(
                &format!("{LFG_PREFIX}{}", role.code()),
                btn_label,
                btn_style,
            ),
        ));
    }

    children.push(separator(true, 1));
    children.push(action_row(vec![button_action(
        &format!("{LFG_PREFIX}{LFG_ACTION_LEAVE}"),
        leave_btn,
        V2ButtonStyle::Danger,
    )]));

    vec![container(accent, children)]
}

pub fn build_lfg_embed(title: &str, slots: &HashMap<ClashRole, UserId>) -> CreateEmbed {
    let mut lines = Vec::with_capacity(5);
    let mut filled = 0usize;

    for role in ClashRole::ALL {
        let occupant = match slots.get(&role) {
            Some(uid) => {
                filled += 1;
                format!("<@{uid}>")
            }
            None => "*свободно*".to_string(),
        };
        lines.push(format!("**{}:** {occupant}", role.label()));
    }

    let status_line = if filled == 5 {
        "\n\n✅ **Состав укомплектован (5/5)! Удачи в сетке!**"
    } else {
        "\n\nНажмите на кнопку роли ниже, чтобы занять или освободить слот."
    };

    CreateEmbed::new()
        .title(truncate_with_ellipsis(
            &format!("{LFG_TITLE_PREFIX}{title}"),
            256,
        ))
        .description(format!("{}{status_line}", lines.join("\n")))
        .color(if filled == 5 { 0x57F287 } else { 0x0AC8B9 })
        .footer(CreateEmbedFooter::new(format!(
            "PatchPulse LFG • Собрано {filled}/5"
        )))
}

pub fn build_lfg_components() -> Vec<CreateActionRow> {
    let row1 = CreateActionRow::Buttons(vec![
        CreateButton::new(format!("{LFG_PREFIX}{}", ClashRole::Top.code()))
            .label("Top")
            .style(ButtonStyle::Secondary),
        CreateButton::new(format!("{LFG_PREFIX}{}", ClashRole::Jungle.code()))
            .label("Jungle")
            .style(ButtonStyle::Secondary),
        CreateButton::new(format!("{LFG_PREFIX}{}", ClashRole::Mid.code()))
            .label("Mid")
            .style(ButtonStyle::Secondary),
        CreateButton::new(format!("{LFG_PREFIX}{}", ClashRole::Bot.code()))
            .label("Bot")
            .style(ButtonStyle::Secondary),
        CreateButton::new(format!("{LFG_PREFIX}{}", ClashRole::Support.code()))
            .label("Support")
            .style(ButtonStyle::Secondary),
    ]);

    let row2 = CreateActionRow::Buttons(vec![
        CreateButton::new(format!("{LFG_PREFIX}{LFG_ACTION_LEAVE}"))
            .label("Покинуть состав")
            .style(ButtonStyle::Danger),
    ]);

    vec![row1, row2]
}

fn parse_slots_from_description(desc: &str) -> HashMap<ClashRole, UserId> {
    let mut slots = HashMap::new();
    for line in desc.lines() {
        for role in ClashRole::ALL {
            let prefix = format!("**{}:** ", role.label());
            if let Some(rest) = line.strip_prefix(&prefix)
                && let Some(id_str) = rest
                    .trim()
                    .strip_prefix("<@")
                    .and_then(|s| s.strip_suffix('>'))
            {
                let clean_id = id_str.trim_start_matches('!');
                if let Ok(uid) = clean_id.parse::<u64>() {
                    slots.insert(role, UserId::new(uid));
                }
            }
        }
    }
    slots
}

#[allow(clippy::too_many_arguments)]
pub async fn handle_component_interaction(
    ctx: &Context,
    interaction: &ComponentInteraction,
    store: &InteractionStore,
    riot: &RiotClient,
    state_store: &StateStore,
    metrics: &BotMetrics,
) -> Result<()> {
    let custom_id = interaction.data.custom_id.as_str();
    let locale = match interaction.guild_id {
        Some(gid) => state_store.guild_locale(gid).await,
        None => BotLocale::from_discord_locale(Some(interaction.locale.as_str())),
    };

    if custom_id == REFRESH_STATUS_ID {
        // Сначала подтверждаем взаимодействие (type 6), чтобы не упереться в 3-секундный лимит Discord
        defer_v2_update(&ctx.http, interaction).await?;
        let components = match riot.fetch_status_for_locale(locale).await {
            Ok(alerts) => build_status_v2_components(&alerts, &riot.platform, locale),
            Err(e) => {
                let (err_head, retry_btn) = match locale {
                    BotLocale::Ru => ("### ❌ Не удалось обновить статус LoL", "🔄 Повторить"),
                    BotLocale::En => ("### ❌ Failed to refresh LoL status", "🔄 Retry"),
                };
                vec![container(
                    0xED4245,
                    vec![
                        text_display(err_head),
                        separator(true, 1),
                        text_display(e.user_message(locale)),
                        separator(true, 1),
                        action_row(vec![button_action(
                            REFRESH_STATUS_ID,
                            retry_btn,
                            V2ButtonStyle::Secondary,
                        )]),
                    ],
                )]
            }
        };
        edit_v2_interaction_response(&ctx.http, interaction, components).await?;
        return Ok(());
    }

    if custom_id == REFRESH_HEALTH_ID {
        let is_admin = interaction
            .member
            .as_ref()
            .and_then(|m| m.permissions)
            .is_some_and(|p| p.administrator());
        if !is_admin {
            let denied = match locale {
                BotLocale::Ru => "Обновлять системную диагностику могут только администраторы.",
                BotLocale::En => "Only server administrators can refresh system diagnostics.",
            };
            respond_v2_message(
                &ctx.http,
                interaction,
                vec![container(0xED4245, vec![text_display(denied)])],
                true,
            )
            .await?;
            return Ok(());
        }
        let components = build_health_v2_components(metrics, state_store, riot, locale).await;
        respond_v2_update(&ctx.http, interaction, components).await?;
        return Ok(());
    }

    if let Some(rest) = custom_id.strip_prefix(PROFILE_PREFIX)
        && let Some((action, card_id)) = rest.split_once(':')
    {
        match action {
            "ov" | "ch" | "mt" => {
                let next_view = match action {
                    "ch" => ProfileView::Champions,
                    "mt" => ProfileView::Matches,
                    _ => ProfileView::Overview,
                };
                let Some(cached) = store.set_profile_view(card_id, next_view).await else {
                    let expired_msg = match locale {
                        BotLocale::Ru => {
                            "Эта карточка профиля устарела в памяти — вызови `/profile lol` заново."
                        }
                        BotLocale::En => {
                            "This profile card has expired from cache — please run `/profile lol` again."
                        }
                    };
                    respond_v2_message(
                        &ctx.http,
                        interaction,
                        vec![container(0x5865F2, vec![text_display(expired_msg)])],
                        true,
                    )
                    .await?;
                    return Ok(());
                };
                let components = build_lol_profile_v2_components(
                    &cached.profile,
                    card_id,
                    next_view,
                    cached.locale,
                );
                respond_v2_update(&ctx.http, interaction, components).await?;
            }
            "rf" => {
                let cached = match store.try_begin_profile_refresh(card_id).await {
                    ProfileRefreshGate::Missing => {
                        let expired_msg = match locale {
                            BotLocale::Ru => {
                                "Эта карточка профиля устарела в памяти — вызови `/profile lol` заново."
                            }
                            BotLocale::En => {
                                "This profile card has expired from cache — please run `/profile lol` again."
                            }
                        };
                        respond_v2_message(
                            &ctx.http,
                            interaction,
                            vec![container(0x5865F2, vec![text_display(expired_msg)])],
                            true,
                        )
                        .await?;
                        return Ok(());
                    }
                    ProfileRefreshGate::InFlight(card_locale) => {
                        let busy_msg = match card_locale {
                            BotLocale::Ru => "Профиль уже обновляется — подожди пару секунд.",
                            BotLocale::En => {
                                "This profile is already refreshing — please wait a moment."
                            }
                        };
                        respond_v2_message(
                            &ctx.http,
                            interaction,
                            vec![container(0xFEE75C, vec![text_display(busy_msg)])],
                            true,
                        )
                        .await?;
                        return Ok(());
                    }
                    ProfileRefreshGate::Cooldown(card_locale, wait_secs) => {
                        let cd_msg = match card_locale {
                            BotLocale::Ru => {
                                format!("Профиль только что обновлялся — подожди {wait_secs} сек.")
                            }
                            BotLocale::En => {
                                format!(
                                    "This profile was just refreshed — please wait {wait_secs}s."
                                )
                            }
                        };
                        respond_v2_message(
                            &ctx.http,
                            interaction,
                            vec![container(0xFEE75C, vec![text_display(cd_msg)])],
                            true,
                        )
                        .await?;
                        return Ok(());
                    }
                    ProfileRefreshGate::Allowed(card) => card,
                };

                if let Err(e) = defer_v2_update(&ctx.http, interaction).await {
                    store.finish_profile_refresh(card_id, None).await;
                    return Err(e);
                }

                match riot
                    .fetch_lol_profile_fresh(
                        &cached.profile.game_name,
                        &cached.profile.tag_line,
                        cached.profile.region,
                        cached.locale,
                    )
                    .await
                {
                    Ok(fresh) => {
                        let updated = store
                            .finish_profile_refresh(card_id, Some(fresh.clone()))
                            .await;
                        let active_view = updated.as_ref().map(|c| c.view).unwrap_or(cached.view);
                        let components = build_lol_profile_v2_components(
                            &fresh,
                            card_id,
                            active_view,
                            cached.locale,
                        );
                        edit_v2_interaction_response(&ctx.http, interaction, components).await?;
                    }
                    Err(e) => {
                        let updated = store.finish_profile_refresh(card_id, None).await;
                        let active_view = updated.as_ref().map(|c| c.view).unwrap_or(cached.view);
                        let (err_head, retry_btn, back_btn) = match cached.locale {
                            BotLocale::Ru => (
                                "### ❌ Не удалось обновить профиль LoL",
                                "🔄 Повторить",
                                "⬅️ Назад",
                            ),
                            BotLocale::En => (
                                "### ❌ Failed to refresh LoL profile",
                                "🔄 Retry",
                                "⬅️ Back",
                            ),
                        };
                        let back_action = match active_view {
                            ProfileView::Overview => "ov",
                            ProfileView::Champions => "ch",
                            ProfileView::Matches => "mt",
                        };
                        let err_card = vec![container(
                            0xED4245,
                            vec![
                                text_display(err_head),
                                separator(true, 1),
                                text_display(e.user_message(cached.locale)),
                                separator(true, 1),
                                action_row(vec![
                                    button_action(
                                        &format!("{PROFILE_PREFIX}rf:{card_id}"),
                                        retry_btn,
                                        V2ButtonStyle::Secondary,
                                    ),
                                    button_action(
                                        &format!("{PROFILE_PREFIX}{back_action}:{card_id}"),
                                        back_btn,
                                        V2ButtonStyle::Secondary,
                                    ),
                                ]),
                            ],
                        )];
                        edit_v2_interaction_response(&ctx.http, interaction, err_card).await?;
                    }
                }
            }
            _ => {}
        }
        return Ok(());
    }

    if let Some(article_id) = custom_id.strip_prefix(READ_ARTICLE_PREFIX) {
        let components = match store.get_article_full(article_id).await {
            Some(article) => {
                let title = truncate_with_ellipsis(&article.title, 220);
                let has_valid_url = article
                    .url
                    .as_deref()
                    .is_some_and(is_valid_discord_link_url);
                let raw_body = truncate_with_ellipsis(&article.full_text, 3400);
                let (mut body, was_truncated) = strip_trailing_ellipsis_line(&raw_body);
                if was_truncated && has_valid_url {
                    let hint = match locale {
                        BotLocale::Ru => {
                            "\n\n-# Полная версия доступна по кнопке «Открыть оригинал»"
                        }
                        BotLocale::En => "\n\n-# Full text available via «Open source» below",
                    };
                    body.push_str(hint);
                }
                let open_label = match locale {
                    BotLocale::Ru => "Открыть оригинал",
                    BotLocale::En => "Open source",
                };
                let mut inner = vec![
                    text_display(format!("### 📖 {title}")),
                    separator(true, 1),
                    text_display(body),
                ];
                if let Some(url) = article.url
                    && is_valid_discord_link_url(&url)
                {
                    inner.push(separator(true, 1));
                    inner.push(action_row(vec![button_link(&url, open_label)]));
                }
                vec![container(0x5865F2, inner)]
            }
            None => {
                let evicted_msg = match locale {
                    BotLocale::Ru => {
                        "Предпросмотр этой публикации уже вытеснен из кэша памяти - откройте ссылку на оригинал."
                    }
                    BotLocale::En => {
                        "This article preview was evicted from memory cache - please use the source link."
                    }
                };
                vec![container(0x5865F2, vec![text_display(evicted_msg)])]
            }
        };

        respond_v2_message(&ctx.http, interaction, components, true).await?;
        return Ok(());
    }

    if let Some(action) = custom_id.strip_prefix(LFG_PREFIX) {
        let msg_id = interaction.message.id;
        let msg_lock = store.lfg_lock(msg_id).await;
        let _guard = msg_lock.lock().await;

        // Если это старая Embed-карточка LFG, поддерживаем её бесшовно
        if let Some(embed) = interaction.message.embeds.first() {
            let title = embed
                .title
                .as_deref()
                .and_then(|t| t.strip_prefix(LFG_TITLE_PREFIX))
                .unwrap_or("Турнир Clash")
                .to_string();

            let mut card = match store.get_lfg_card(msg_id).await {
                Some(cached) => cached,
                None => {
                    let latest_desc = match interaction.channel_id.message(&ctx.http, msg_id).await
                    {
                        Ok(fresh_msg) => fresh_msg
                            .embeds
                            .first()
                            .and_then(|e| e.description.clone())
                            .unwrap_or_default(),
                        Err(_) => embed.description.clone().unwrap_or_default(),
                    };
                    LfgCardState {
                        title,
                        slots: parse_slots_from_description(&latest_desc),
                        locale,
                        guild_id: interaction.guild_id,
                    }
                }
            };

            if let Err(err_msg) =
                InteractionStore::apply_lfg_action(&mut card.slots, action, interaction.user.id)
            {
                interaction
                    .create_response(
                        &ctx.http,
                        CreateInteractionResponse::Message(
                            CreateInteractionResponseMessage::new()
                                .content(err_msg)
                                .ephemeral(true),
                        ),
                    )
                    .await?;
                return Ok(());
            }

            let updated_embed = build_lfg_embed(&card.title, &card.slots);
            interaction
                .create_response(
                    &ctx.http,
                    CreateInteractionResponse::UpdateMessage(
                        CreateInteractionResponseMessage::new()
                            .embed(updated_embed)
                            .components(build_lfg_components()),
                    ),
                )
                .await?;
            store.set_lfg_card(msg_id, card).await;
            return Ok(());
        }

        // Новая Components V2 карточка LFG (с восстановлением из state.json после перезапуска)
        let Some(mut card) = store.load_lfg_card_durable(state_store, msg_id).await else {
            let expired_msg = match locale {
                BotLocale::Ru => {
                    "Эта карточка сбора команды уже вытеснена из истории - создайте новую через `/clash_lfg`."
                }
                BotLocale::En => {
                    "This LFG card has expired from history - please create a new one with `/clash_lfg`."
                }
            };
            interaction
                .create_response(
                    &ctx.http,
                    CreateInteractionResponse::Message(
                        CreateInteractionResponseMessage::new()
                            .content(expired_msg)
                            .ephemeral(true),
                    ),
                )
                .await?;
            return Ok(());
        };

        if let Err(_err_msg) =
            InteractionStore::apply_lfg_action(&mut card.slots, action, interaction.user.id)
        {
            let occupied_msg = match card.locale {
                BotLocale::Ru => "Эта роль уже занята другим игроком.",
                BotLocale::En => "This role is already claimed by another player.",
            };
            interaction
                .create_response(
                    &ctx.http,
                    CreateInteractionResponse::Message(
                        CreateInteractionResponseMessage::new()
                            .content(occupied_msg)
                            .ephemeral(true),
                    ),
                )
                .await?;
            return Ok(());
        }

        let updated_components = build_lfg_v2_components(&card.title, &card.slots, card.locale);
        respond_v2_update(&ctx.http, interaction, updated_components).await?;
        store.save_lfg_card_durable(state_store, msg_id, card).await;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lfg_actions_preserve_distinct_players_and_block_occupied_role() {
        let mut slots = HashMap::new();
        let u1 = UserId::new(1);
        let u2 = UserId::new(2);

        assert!(InteractionStore::apply_lfg_action(&mut slots, "top", u1).is_ok());
        assert!(InteractionStore::apply_lfg_action(&mut slots, "mid", u2).is_ok());
        assert_eq!(slots.get(&ClashRole::Top), Some(&u1));
        assert_eq!(slots.get(&ClashRole::Mid), Some(&u2));

        // Попытка второго игрока занять уже занятый Top должна отклоняться
        assert!(InteractionStore::apply_lfg_action(&mut slots, "top", u2).is_err());
        assert_eq!(slots.get(&ClashRole::Top), Some(&u1));
        assert_eq!(slots.get(&ClashRole::Mid), Some(&u2));
    }

    #[test]
    fn lfg_v2_card_builds_five_role_sections_inside_container() {
        let mut slots = HashMap::new();
        slots.insert(ClashRole::Top, UserId::new(77));
        let comps_ru = build_lfg_v2_components("Bandle City Cup", &slots, BotLocale::Ru);
        assert_eq!(comps_ru.len(), 1);
        assert_eq!(comps_ru[0]["type"], 17);
        let inner = comps_ru[0]["components"].as_array().unwrap();
        let sections: Vec<_> = inner.iter().filter(|c| c["type"] == 9).collect();
        assert_eq!(sections.len(), 5);
        assert_eq!(sections[0]["accessory"]["label"], "Освободить");
        assert_eq!(sections[1]["accessory"]["label"], "Занять");

        let comps_en = build_lfg_v2_components("Bandle City Cup", &slots, BotLocale::En);
        let inner_en = comps_en[0]["components"].as_array().unwrap();
        let sections_en: Vec<_> = inner_en.iter().filter(|c| c["type"] == 9).collect();
        assert_eq!(sections_en[0]["accessory"]["label"], "Leave slot");
        assert_eq!(sections_en[1]["accessory"]["label"], "Claim");
    }

    #[test]
    fn sanitize_lfg_title_strips_newlines_and_escapes_markdown_links() {
        let raw = "Clash\n[Free RP](https://evil.test) **Admin**";
        let sanitized = sanitize_lfg_title(raw);
        assert!(!sanitized.contains('\n'));
        assert!(sanitized.contains(r"\[Free RP\]"));
        assert!(sanitized.contains(r"\*\*Admin\*\*"));
    }
}
