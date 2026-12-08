use super::RiotClient;
use crate::error::Result;
use crate::models::{AlertSeverity, StatusAlert};
use serde::Deserialize;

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
    titles: Vec<LocalizedText>,
    #[serde(default)]
    updates: Vec<StatusUpdate>,
}

#[derive(Deserialize)]
struct StatusUpdate {
    id: i64,
    #[serde(default)]
    translations: Vec<LocalizedText>,
}

#[derive(Deserialize)]
struct LocalizedText {
    locale: String,
    content: String,
}

impl RiotClient {
    pub async fn fetch_status(&self) -> Result<Vec<StatusAlert>> {
        let url = format!(
            "https://{}.api.riotgames.com/lol/status/v4/platform-data",
            self.platform
        );
        let data: StatusResponse = self.get_json(&url).await?;
        let public_url = format!(
            "https://status.riotgames.com/lol?region={}&locale=ru_RU",
            self.platform
        );

        let mut alerts = Vec::new();
        let raw_items = data
            .incidents
            .into_iter()
            .map(|e| (e, AlertSeverity::Incident))
            .chain(
                data.maintenances
                    .into_iter()
                    .map(|e| (e, AlertSeverity::Maintenance)),
            );

        for (entry, severity) in raw_items {
            let latest = entry.updates.first();
            let update_id = latest.map(|u| u.id).unwrap_or(entry.id);

            let title = pick_locale(&entry.titles)
                .unwrap_or_else(|| "Уведомление сервера Riot Games".into());
            let description = latest
                .and_then(|u| pick_locale(&u.translations))
                .unwrap_or_default();

            alerts.push(StatusAlert {
                unique_key: format!("{}_{}", entry.id, update_id),
                severity,
                title,
                description,
                status_url: public_url.clone(),
            });
        }

        Ok(alerts)
    }
}

fn pick_locale(items: &[LocalizedText]) -> Option<String> {
    items
        .iter()
        .find(|t| t.locale == "ru_RU")
        .or_else(|| items.first())
        .map(|t| t.content.clone())
}
