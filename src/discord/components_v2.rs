use crate::discord::Context;
use crate::error::Result;
use crate::providers::text::truncate_with_ellipsis;
use serde_json::{Value, json};
use serenity::all::{ChannelId, ComponentInteraction, Http, Message, RoleId};

/// Флаг Discord MessageFlags::IS_COMPONENTS_V2 (1 << 15).
pub const FLAG_IS_COMPONENTS_V2: u64 = 1 << 15;
/// Флаг Discord MessageFlags::EPHEMERAL (1 << 6).
pub const FLAG_EPHEMERAL: u64 = 1 << 6;

#[derive(Debug, Clone, Copy)]
#[repr(u8)]
pub enum V2ButtonStyle {
    Primary = 1,
    Secondary = 2,
    Success = 3,
    Danger = 4,
    Link = 5,
}

pub fn text_display(content: impl Into<String>) -> Value {
    let text = content.into();
    let safe = if text.trim().is_empty() {
        " ".to_string()
    } else {
        truncate_with_ellipsis(&text, 3800)
    };
    json!({
        "type": 10,
        "content": safe
    })
}

pub fn separator(divider: bool, spacing: u8) -> Value {
    json!({
        "type": 14,
        "divider": divider,
        "spacing": spacing.clamp(1, 2)
    })
}

pub fn button_action(custom_id: &str, label: &str, style: V2ButtonStyle) -> Value {
    json!({
        "type": 2,
        "style": style as u8,
        "label": truncate_with_ellipsis(label, 80),
        "custom_id": custom_id
    })
}

pub fn is_valid_discord_link_url(url: &str) -> bool {
    (url.starts_with("http://") || url.starts_with("https://"))
        && url.len() <= 512
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

pub fn button_link(url: &str, label: &str) -> Value {
    json!({
        "type": 2,
        "style": V2ButtonStyle::Link as u8,
        "label": truncate_with_ellipsis(label, 80),
        "url": url
    })
}

pub fn action_row(buttons: Vec<Value>) -> Value {
    json!({
        "type": 1,
        "components": buttons
    })
}

pub fn section(texts: Vec<Value>, accessory: Value) -> Value {
    json!({
        "type": 9,
        "components": texts,
        "accessory": accessory
    })
}

pub fn thumbnail(url: impl Into<String>, description: Option<&str>) -> Value {
    let mut obj = json!({
        "type": 11,
        "media": { "url": url.into() }
    });
    if let Some(desc) = description.filter(|d| !d.trim().is_empty()) {
        obj["description"] = json!(truncate_with_ellipsis(desc, 256));
    }
    obj
}

pub fn media_gallery(image_urls: Vec<String>) -> Value {
    let items: Vec<Value> = image_urls
        .into_iter()
        .take(10)
        .map(|url| {
            json!({
                "media": { "url": url }
            })
        })
        .collect();
    json!({
        "type": 12,
        "items": items
    })
}

pub fn container(accent_color: u32, components: Vec<Value>) -> Value {
    json!({
        "type": 17,
        "accent_color": accent_color,
        "components": components
    })
}

/// Собирает JSON-пейлоад сообщения Components V2.
pub fn build_message_payload(
    components: Vec<Value>,
    ephemeral: bool,
    allowed_roles: &[RoleId],
) -> Value {
    let flags = if ephemeral {
        FLAG_IS_COMPONENTS_V2 | FLAG_EPHEMERAL
    } else {
        FLAG_IS_COMPONENTS_V2
    };

    let mut payload = json!({
        "flags": flags,
        "components": components
    });

    if !allowed_roles.is_empty() {
        let role_ids: Vec<String> = allowed_roles.iter().map(|r| r.to_string()).collect();
        payload["allowed_mentions"] = json!({
            "parse": [],
            "roles": role_ids
        });
    } else {
        payload["allowed_mentions"] = json!({ "parse": [] });
    }

    payload
}

pub async fn send_v2_channel_message(
    http: &Http,
    channel_id: ChannelId,
    components: Vec<Value>,
    allowed_roles: &[RoleId],
) -> Result<Message> {
    let payload = build_message_payload(components, false, allowed_roles);
    let msg = http.send_message(channel_id, vec![], &payload).await?;
    Ok(msg)
}

/// Отправляет Components V2 в ответ на уже отложенную (`ctx.defer()` / `ctx.defer_ephemeral()`) slash-команду.
pub async fn reply_v2_deferred(
    ctx: Context<'_>,
    components: Vec<Value>,
    ephemeral: bool,
) -> Result<Option<Message>> {
    let payload = build_message_payload(components, ephemeral, &[]);
    if let poise::Context::Application(app_ctx) = ctx {
        let msg = app_ctx
            .serenity_context()
            .http
            .edit_original_interaction_response(&app_ctx.interaction.token, &payload, vec![])
            .await?;
        return Ok(Some(msg));
    }
    Ok(None)
}

/// Отправляет новое сообщение Components V2 в ответ на нажатие кнопки (callback type 4).
pub async fn respond_v2_message(
    http: &Http,
    interaction: &ComponentInteraction,
    components: Vec<Value>,
    ephemeral: bool,
) -> Result<()> {
    let data = build_message_payload(components, ephemeral, &[]);
    let body = json!({
        "type": 4,
        "data": data
    });
    http.create_interaction_response(interaction.id, &interaction.token, &body, vec![])
        .await?;
    Ok(())
}

/// Обновляет существующую карточку Components V2 по нажатию кнопки (callback type 7).
pub async fn respond_v2_update(
    http: &Http,
    interaction: &ComponentInteraction,
    components: Vec<Value>,
) -> Result<()> {
    let data = build_message_payload(components, false, &[]);
    let body = json!({
        "type": 7,
        "data": data
    });
    http.create_interaction_response(interaction.id, &interaction.token, &body, vec![])
        .await?;
    Ok(())
}

/// Мгновенно подтверждает нажатие кнопки с отложенным обновлением карточки (callback type 6),
/// чтобы не упереться в 3-секундный лимит Discord при внешнем HTTP-запросе.
pub async fn defer_v2_update(http: &Http, interaction: &ComponentInteraction) -> Result<()> {
    let body = json!({ "type": 6 });
    http.create_interaction_response(interaction.id, &interaction.token, &body, vec![])
        .await?;
    Ok(())
}

/// Завершает отложенное обновление карточки Components V2 после `defer_v2_update`.
pub async fn edit_v2_interaction_response(
    http: &Http,
    interaction: &ComponentInteraction,
    components: Vec<Value>,
) -> Result<()> {
    let payload = build_message_payload(components, false, &[]);
    http.edit_original_interaction_response(&interaction.token, &payload, vec![])
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v2_payload_sets_flags_and_container_structure() {
        let card = container(
            0xED4245,
            vec![
                section(
                    vec![text_display("### Инцидент")],
                    button_link("https://status.riotgames.com", "Статус"),
                ),
                separator(true, 1),
                text_display("Описание проблемы"),
            ],
        );
        let payload = build_message_payload(vec![card], true, &[RoleId::new(123)]);
        assert_eq!(payload["flags"], FLAG_IS_COMPONENTS_V2 | FLAG_EPHEMERAL);
        assert_eq!(payload["components"][0]["type"], 17);
        assert_eq!(payload["components"][0]["accent_color"], 0xED4245);
        assert_eq!(payload["components"][0]["components"][0]["type"], 9);
        assert_eq!(
            payload["components"][0]["components"][0]["accessory"]["style"],
            5
        );
        assert_eq!(payload["allowed_mentions"]["roles"][0], "123");
    }

    #[test]
    fn v2_thumbnail_sets_type_11_media_and_optional_description() {
        let thumb = thumbnail(
            "https://ddragon.leagueoflegends.com/cdn/16.24.1/img/profileicon/1.png",
            Some("Summoner icon"),
        );
        assert_eq!(thumb["type"], 11);
        assert_eq!(
            thumb["media"]["url"],
            "https://ddragon.leagueoflegends.com/cdn/16.24.1/img/profileicon/1.png"
        );
        assert_eq!(thumb["description"], "Summoner icon");

        let bare = thumbnail("https://example.com/a.png", None);
        assert_eq!(bare["type"], 11);
        assert!(bare.get("description").is_none());
    }
}
