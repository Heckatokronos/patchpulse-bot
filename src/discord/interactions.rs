use crate::error::Result;
use crate::providers::text::truncate_with_ellipsis;
use serenity::all::{
    ButtonStyle, ComponentInteraction, Context, CreateActionRow, CreateButton, CreateEmbed,
    CreateEmbedFooter, CreateInteractionResponse, CreateInteractionResponseMessage, UserId,
};
use std::collections::{HashMap, VecDeque};
use tokio::sync::RwLock;

pub const READ_ARTICLE_PREFIX: &str = "pp_read:";
pub const LFG_PREFIX: &str = "pp_lfg:";
pub const LFG_ACTION_LEAVE: &str = "leave";
pub const LFG_TITLE_PREFIX: &str = "⚔️ Сбор команды на Clash: ";

const MAX_FULL_ARTICLES: usize = 100;

#[derive(Default)]
pub struct InteractionStore {
    articles: RwLock<ArticleRing>,
}

#[derive(Default)]
struct ArticleRing {
    order: VecDeque<String>,
    map: HashMap<String, (String, String)>, // id -> (title, full_description)
}

impl InteractionStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn put_article(&self, title: String, full_text: String) -> String {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        title.hash(&mut hasher);
        full_text.len().hash(&mut hasher);
        let id = format!("{:x}", hasher.finish());

        let mut guard = self.articles.write().await;
        if !guard.map.contains_key(&id) {
            if guard.order.len() >= MAX_FULL_ARTICLES {
                if let Some(old) = guard.order.pop_front() {
                    guard.map.remove(&old);
                }
            }
            guard.order.push_back(id.clone());
            guard.map.insert(id.clone(), (title, full_text));
        }
        id
    }

    pub async fn get_article(&self, id: &str) -> Option<(String, String)> {
        self.articles.read().await.map.get(id).cloned()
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
            if let Some(rest) = line.strip_prefix(&prefix) {
                if let Some(id_str) = rest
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
    }
    slots
}

pub async fn handle_component_interaction(
    ctx: &Context,
    interaction: &ComponentInteraction,
    store: &InteractionStore,
) -> Result<()> {
    let custom_id = interaction.data.custom_id.as_str();

    if let Some(article_id) = custom_id.strip_prefix(READ_ARTICLE_PREFIX) {
        let response = match store.get_article(article_id).await {
            Some((title, full_text)) => CreateInteractionResponseMessage::new()
                .embed(
                    CreateEmbed::new()
                        .title(truncate_with_ellipsis(&title, 256))
                        .description(truncate_with_ellipsis(&full_text, 4096))
                        .color(0x5865F2),
                )
                .ephemeral(true),
            None => CreateInteractionResponseMessage::new()
                .content("Полный текст этой публикации уже вытеснен из кэша памяти - откройте ссылку в заголовке поста.")
                .ephemeral(true),
        };

        interaction
            .create_response(&ctx.http, CreateInteractionResponse::Message(response))
            .await?;
        return Ok(());
    }

    if let Some(action) = custom_id.strip_prefix(LFG_PREFIX) {
        let Some(embed) = interaction.message.embeds.first() else {
            return Ok(());
        };
        let title = embed
            .title
            .as_deref()
            .and_then(|t| t.strip_prefix(LFG_TITLE_PREFIX))
            .unwrap_or("Турнир Clash")
            .to_string();

        let desc = embed.description.as_deref().unwrap_or("");
        let mut slots = parse_slots_from_description(desc);
        let user_id = interaction.user.id;

        if action == LFG_ACTION_LEAVE {
            slots.retain(|_, uid| *uid != user_id);
        } else if let Some(role) = ClashRole::from_code(action) {
            match slots.get(&role).copied() {
                Some(current) if current == user_id => {
                    slots.remove(&role);
                }
                Some(_) => {
                    interaction
                        .create_response(
                            &ctx.http,
                            CreateInteractionResponse::Message(
                                CreateInteractionResponseMessage::new()
                                    .content("Эта роль уже занята другим игроком.")
                                    .ephemeral(true),
                            ),
                        )
                        .await?;
                    return Ok(());
                }
                None => {
                    slots.retain(|_, uid| *uid != user_id);
                    slots.insert(role, user_id);
                }
            }
        }

        let updated_embed = build_lfg_embed(&title, &slots);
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
    }

    Ok(())
}
