pub mod deadlock;
pub mod http;
pub mod overwatch;
pub mod riot;
pub mod steam;
pub mod text;

use crate::error::Result;
use crate::models::{Game, NewsArticle};
use crate::storage::BotLocale;
use deadlock::DeadlockClient;
use http::SharedHttpClient;
use overwatch::OverwatchClient;
use riot::RiotClient;
use steam::SteamNewsClient;

/// Единая точка доступа ко всем игровым провайдерам с общим пулом HTTP-соединений.
#[derive(Clone)]
pub struct NewsProviders {
    pub riot: RiotClient,
    pub steam: SteamNewsClient,
    pub deadlock: DeadlockClient,
    pub overwatch: OverwatchClient,
}

impl NewsProviders {
    pub fn new(riot_api_key: String, riot_platform: String, news_locale: String) -> Self {
        let http = SharedHttpClient::new();
        let steam = SteamNewsClient::new(http.clone());
        let riot = RiotClient::new(http.clone(), riot_api_key, riot_platform, news_locale);
        let deadlock = DeadlockClient::new(http.clone(), steam.clone());
        let overwatch = OverwatchClient::new(http, steam.clone());

        Self {
            riot,
            steam,
            deadlock,
            overwatch,
        }
    }

    /// Единый диспетчер загрузки последних новостей по любой поддерживаемой игре.
    pub async fn fetch_news_for_game(
        &self,
        game: Game,
        locale: BotLocale,
        limit: usize,
    ) -> Result<Vec<NewsArticle>> {
        match game {
            Game::LeagueOfLegends => self.riot.fetch_latest_news_for_locale(locale, limit).await,
            Game::Valorant => {
                self.riot
                    .fetch_latest_valorant_news_for_locale(locale, limit)
                    .await
            }
            Game::Overwatch2 => {
                self.overwatch
                    .fetch_latest_news_for_locale(locale, limit)
                    .await
            }
            Game::Deadlock => self.deadlock.fetch_latest_news(limit).await,
            Game::CounterStrike2 | Game::Dota2 => {
                let app_id = game
                    .meta()
                    .steam_app_id
                    .expect("Steam AppID должен быть задан");
                self.steam.fetch_app_news(game, app_id, limit).await
            }
        }
    }
}
