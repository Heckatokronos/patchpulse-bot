use super::RiotClient;
use crate::error::Result;
use crate::models::{AlertSeverity, StatusAlert};
use crate::storage::BotLocale;
use serde::Deserialize;
use std::collections::HashMap;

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
        self.fetch_status_for_locale(self.default_locale()).await
    }

    pub async fn fetch_status_for_locale(&self, locale: BotLocale) -> Result<Vec<StatusAlert>> {
        let mut by_locale = self.fetch_status_for_locales(&[locale]).await?;
        Ok(by_locale.remove(&locale).unwrap_or_default())
    }

    /// Делает ровно один запрос к Riot Status API и извлекает переводы для всех нужных локалей.
    pub async fn fetch_status_for_locales(
        &self,
        locales: &[BotLocale],
    ) -> Result<HashMap<BotLocale, Vec<StatusAlert>>> {
        let url = format!(
            "https://{}.api.riotgames.com/lol/status/v4/platform-data",
            self.platform
        );
        let data: StatusResponse = self.get_json(&url).await?;
        let mut result = HashMap::with_capacity(locales.len());

        for &bot_locale in locales {
            let ddragon = bot_locale.ddragon_locale();
            let public_url = format!(
                "https://status.riotgames.com/lol?region={}&locale={ddragon}",
                self.platform
            );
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
                let latest = entry.updates.first();
                let update_id = latest.map(|u| u.id).unwrap_or(entry.id);

                let title = pick_locale(&entry.titles, ddragon)
                    .unwrap_or_else(|| default_title.to_string());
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

        Ok(result)
    }
}

fn pick_locale(items: &[LocalizedText], preferred: &str) -> Option<String> {
    items
        .iter()
        .find(|t| t.locale == preferred)
        .or_else(|| items.iter().find(|t| t.locale == "en_US"))
        .or_else(|| items.first())
        .map(|t| t.content.clone())
}
