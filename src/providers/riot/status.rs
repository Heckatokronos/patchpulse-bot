use super::RiotClient;
use crate::error::Result;
use crate::models::{AlertSeverity, StatusAlert};
use crate::storage::BotLocale;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::collections::HashMap;

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
struct StatusResponse {
    #[serde(default)]
    incidents: Vec<StatusEntry>,
    #[serde(default)]
    maintenances: Vec<StatusEntry>,
}

#[derive(Deserialize)]
struct StatusEntry {
    id: i64,
    #[serde(default)]
    maintenance_status: Option<String>,
    #[serde(default)]
    archive_at: Option<String>,
    #[serde(default)]
    titles: Vec<LocalizedText>,
    #[serde(default)]
    updates: Vec<StatusUpdate>,
}

#[derive(Deserialize)]
struct StatusUpdate {
    id: i64,
    #[serde(default = "default_true")]
    publish: bool,
    #[serde(default)]
    publish_locations: Vec<String>,
    #[serde(default)]
    translations: Vec<LocalizedText>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
}

#[derive(Deserialize)]
struct LocalizedText {
    locale: String,
    content: String,
}

impl RiotClient {
    pub async fn fetch_status(&self) -> Result<Vec<StatusAlert>> {
        self.fetch_status_for_locale(self.default_locale()).await
    }

    pub async fn fetch_status_for_locale(&self, locale: BotLocale) -> Result<Vec<StatusAlert>> {
        let mut by_locale = self.fetch_status_for_locales(&[locale]).await?;
        Ok(by_locale.remove(&locale).unwrap_or_default())
    }

    /// Делает ровно один запрос к Riot Status API и извлекает активные публичные уведомления
    /// (совпадающие со страницей `status.riotgames.com`) для всех нужных локалей.
    pub async fn fetch_status_for_locales(
        &self,
        locales: &[BotLocale],
    ) -> Result<HashMap<BotLocale, Vec<StatusAlert>>> {
        let url = format!(
            "https://{}.api.riotgames.com/lol/status/v4/platform-data",
            self.platform
        );
        let data: StatusResponse = self.get_json(&url).await?;
        Ok(build_alerts_by_locale(
            &data,
            &self.platform,
            locales,
            Utc::now(),
        ))
    }
}

fn parse_rfc3339_utc(raw: Option<&str>) -> Option<DateTime<Utc>> {
    raw.and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc))
}

fn is_public_status_update(update: &StatusUpdate) -> bool {
    update.publish
        && (update.publish_locations.is_empty()
            || update
                .publish_locations
                .iter()
                .any(|loc| loc.eq_ignore_ascii_case("riotstatus")))
}

fn select_active_update(entry: &StatusEntry, now: DateTime<Utc>) -> Option<Option<&StatusUpdate>> {
    if entry
        .maintenance_status
        .as_deref()
        .is_some_and(|s| s.eq_ignore_ascii_case("complete"))
    {
        return None;
    }

    if parse_rfc3339_utc(entry.archive_at.as_deref()).is_some_and(|archived| archived <= now) {
        return None;
    }

    if entry.updates.is_empty() {
        return Some(None);
    }

    let mut matching: Vec<(usize, i64, &StatusUpdate)> = entry
        .updates
        .iter()
        .enumerate()
        .filter(|(_, u)| is_public_status_update(u))
        .map(|(idx, u)| {
            let ts = parse_rfc3339_utc(u.updated_at.as_deref())
                .or_else(|| parse_rfc3339_utc(u.created_at.as_deref()))
                .map(|dt| dt.timestamp())
                .unwrap_or(0);
            (idx, ts, u)
        })
        .collect();

    if matching.is_empty() {
        return None;
    }

    // При наличии таймстемпов берём самое свежее обновление, при равенстве сохраняем порядок Riot
    matching.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Some(matching.first().map(|(_, _, u)| *u))
}

fn build_alerts_by_locale(
    data: &StatusResponse,
    platform: &str,
    locales: &[BotLocale],
    now: DateTime<Utc>,
) -> HashMap<BotLocale, Vec<StatusAlert>> {
    let mut result = HashMap::with_capacity(locales.len());

    for &bot_locale in locales {
        let ddragon = bot_locale.ddragon_locale();
        let public_url =
            format!("https://status.riotgames.com/lol?region={platform}&locale={ddragon}");
        let default_title = match bot_locale {
            BotLocale::En => "Riot Games server notice",
            BotLocale::Ru => "Уведомление сервера Riot Games",
        };

        let mut alerts = Vec::new();
        let raw_items = data
            .incidents
            .iter()
            .map(|e| (e, AlertSeverity::Incident))
            .chain(
                data.maintenances
                    .iter()
                    .map(|e| (e, AlertSeverity::Maintenance)),
            );

        for (entry, severity) in raw_items {
            let Some(latest) = select_active_update(entry, now) else {
                continue;
            };
            let update_id = latest.map(|u| u.id).unwrap_or(entry.id);

            let title =
                pick_locale(&entry.titles, ddragon).unwrap_or_else(|| default_title.to_string());
            let description = latest
                .and_then(|u| pick_locale(&u.translations, ddragon))
                .unwrap_or_default();

            alerts.push(StatusAlert {
                unique_key: format!("{}_{}", entry.id, update_id),
                severity,
                title,
                description,
                status_url: public_url.clone(),
            });
        }

        result.insert(bot_locale, alerts);
    }

    result
}

fn pick_locale(items: &[LocalizedText], preferred: &str) -> Option<String> {
    items
        .iter()
        .find(|t| t.locale == preferred)
        .or_else(|| items.iter().find(|t| t.locale == "en_US"))
        .or_else(|| items.first())
        .map(|t| t.content.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_archived_completed_unpublished_and_non_riotstatus_entries() {
        let raw = r#"{
            "incidents": [
                {
                    "id": 1,
                    "archive_at": null,
                    "titles": [{"locale": "ru_RU", "content": "Активный инцидент"}],
                    "updates": [{
                        "id": 10,
                        "publish": true,
                        "publish_locations": ["riotstatus", "riotclient"],
                        "translations": [{"locale": "ru_RU", "content": "Серверы недоступны"}]
                    }]
                },
                {
                    "id": 2,
                    "archive_at": null,
                    "titles": [{"locale": "ru_RU", "content": "Проблемы с игровым процессом"}],
                    "updates": [{
                        "id": 20,
                        "publish": true,
                        "publish_locations": ["game", "riotclient"],
                        "translations": [{"locale": "ru_RU", "content": "Только в клиенте"}]
                    }]
                },
                {
                    "id": 3,
                    "archive_at": "2026-12-15T10:00:00+00:00",
                    "titles": [{"locale": "ru_RU", "content": "Архивный инцидент"}],
                    "updates": [{
                        "id": 30,
                        "publish": true,
                        "publish_locations": ["riotstatus"],
                        "translations": [{"locale": "ru_RU", "content": "Уже закрыт"}]
                    }]
                },
                {
                    "id": 4,
                    "archive_at": null,
                    "titles": [{"locale": "ru_RU", "content": "Скрытый черновик"}],
                    "updates": [{
                        "id": 40,
                        "publish": false,
                        "publish_locations": ["riotstatus"],
                        "translations": [{"locale": "ru_RU", "content": "Не опубликовано"}]
                    }]
                }
            ],
            "maintenances": [
                {
                    "id": 5,
                    "maintenance_status": "complete",
                    "archive_at": null,
                    "titles": [{"locale": "ru_RU", "content": "Завершённые техработы"}],
                    "updates": [{
                        "id": 50,
                        "publish": true,
                        "publish_locations": ["riotstatus"],
                        "translations": [{"locale": "ru_RU", "content": "Готово"}]
                    }]
                }
            ]
        }"#;

        let parsed: StatusResponse = serde_json::from_str(raw).expect("валидный JSON");
        let now = DateTime::parse_from_rfc3339("2026-12-16T12:00:00+00:00")
            .unwrap()
            .with_timezone(&Utc);
        let by_loc = build_alerts_by_locale(&parsed, "ru", &[BotLocale::Ru], now);
        let ru_alerts = &by_loc[&BotLocale::Ru];

        assert_eq!(ru_alerts.len(), 1);
        assert_eq!(ru_alerts[0].title, "Активный инцидент");
        assert_eq!(ru_alerts[0].unique_key, "1_10");
    }
}
