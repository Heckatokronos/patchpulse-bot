use super::{DdragonCatalog, DdragonChampion, RiotClient};
use crate::error::Result;
use crate::models::ChampionRotation;
use crate::storage::BotLocale;
use serde::Deserialize;
use std::collections::HashMap;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RotationResponse {
    #[serde(default, alias = "sr")]
    free_champion_ids: Vec<i32>,
    #[serde(default, alias = "newplayer")]
    free_champion_ids_for_new_players: Vec<i32>,
    #[serde(default)]
    max_new_player_level: Option<i32>,
}

#[derive(Deserialize)]
struct DdragonChampions {
    data: HashMap<String, DdragonChampionInfo>,
}

#[derive(Deserialize)]
struct DdragonChampionInfo {
    id: String,
    key: String,
    name: String,
}

impl RiotClient {
    pub async fn fetch_champion_rotation(&self) -> Result<ChampionRotation> {
        self.fetch_champion_rotation_for_locale(self.default_locale())
            .await
    }

    pub async fn fetch_champion_rotation_for_locale(
        &self,
        locale: BotLocale,
    ) -> Result<ChampionRotation> {
        let mut by_locale = self.fetch_champion_rotation_for_locales(&[locale]).await?;
        Ok(by_locale.remove(&locale).unwrap_or(ChampionRotation {
            free_champions: Vec::new(),
            new_player_champions: Vec::new(),
            max_new_player_level: None,
        }))
    }

    /// Делает один запрос к Riot API и маппит имена чемпионов из Data Dragon для каждой локали.
    pub async fn fetch_champion_rotation_for_locales(
        &self,
        locales: &[BotLocale],
    ) -> Result<HashMap<BotLocale, ChampionRotation>> {
        let url = format!(
            "https://{}.api.riotgames.com/lol/platform/v3/champion-rotations",
            self.platform
        );
        let resp: RotationResponse = self.get_json(&url).await?;
        let mut out = HashMap::with_capacity(locales.len());

        for &locale in locales {
            let catalog = self.load_ddragon_catalog(locale).await;
            let resolve = |ids: &[i32]| -> Vec<String> {
                let mut list: Vec<String> = ids
                    .iter()
                    .map(|id| {
                        catalog
                            .champions
                            .get(id)
                            .map(|c| c.name.clone())
                            .unwrap_or_else(|| format!("Champion #{id}"))
                    })
                    .collect();
                list.sort();
                list
            };

            out.insert(
                locale,
                ChampionRotation {
                    free_champions: resolve(&resp.free_champion_ids),
                    new_player_champions: resolve(&resp.free_champion_ids_for_new_players),
                    max_new_player_level: resp.max_new_player_level,
                },
            );
        }

        Ok(out)
    }

    pub(crate) async fn load_ddragon_catalog(&self, bot_locale: BotLocale) -> DdragonCatalog {
        const CHAMPION_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(6 * 3600);
        let ddragon = bot_locale.ddragon_locale();

        let stale_fallback = {
            let guard = self.champion_catalog.read().await;
            if let Some((fetched_at, catalog)) = guard.get(ddragon) {
                if !catalog.champions.is_empty() && fetched_at.elapsed() < CHAMPION_CACHE_TTL {
                    return catalog.clone();
                }
                Some(catalog.clone())
            } else {
                None
            }
        };

        let versions_raw = match self
            .get_text_with_retry(
                "https://ddragon.leagueoflegends.com/api/versions.json",
                false,
            )
            .await
        {
            Ok(raw) => raw,
            Err(_) => return stale_fallback.unwrap_or_default(),
        };

        let versions: Vec<String> = serde_json::from_str(&versions_raw).unwrap_or_default();
        let Some(latest) = versions.first().cloned() else {
            return stale_fallback.unwrap_or_default();
        };

        let ddragon_url = format!(
            "https://ddragon.leagueoflegends.com/cdn/{latest}/data/{ddragon}/champion.json"
        );
        let Ok(champ_raw) = self.get_text_with_retry(&ddragon_url, false).await else {
            return stale_fallback.unwrap_or_default();
        };

        let Ok(parsed) = serde_json::from_str::<DdragonChampions>(&champ_raw) else {
            return stale_fallback.unwrap_or_default();
        };

        let mut champions = HashMap::with_capacity(parsed.data.len());
        for info in parsed.data.values() {
            if let Ok(id) = info.key.parse::<i32>() {
                champions.insert(
                    id,
                    DdragonChampion {
                        id: info.id.clone(),
                        name: info.name.clone(),
                    },
                );
            }
        }

        if !champions.is_empty() {
            let catalog = DdragonCatalog {
                version: latest,
                champions,
            };
            self.champion_catalog
                .write()
                .await
                .insert(ddragon, (std::time::Instant::now(), catalog.clone()));
            catalog
        } else {
            stale_fallback.unwrap_or_default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_response_parses_new_sr_newplayer_schema() {
        let raw = r#"{"sr":[29,30,40],"newplayer":[17,18]}"#;
        let parsed: RotationResponse = serde_json::from_str(raw).unwrap();
        assert_eq!(parsed.free_champion_ids, vec![29, 30, 40]);
        assert_eq!(parsed.free_champion_ids_for_new_players, vec![17, 18]);
        assert_eq!(parsed.max_new_player_level, None);
    }

    #[test]
    fn rotation_response_parses_legacy_schema() {
        let raw = r#"{"freeChampionIds":[1,2],"freeChampionIdsForNewPlayers":[3],"maxNewPlayerLevel":10}"#;
        let parsed: RotationResponse = serde_json::from_str(raw).unwrap();
        assert_eq!(parsed.free_champion_ids, vec![1, 2]);
        assert_eq!(parsed.free_champion_ids_for_new_players, vec![3]);
        assert_eq!(parsed.max_new_player_level, Some(10));
    }
}
