use crate::error::{BotError, Result};
use crate::models::{Game, NewsArticle, NewsCategory};
use crate::providers::deadlock::news::clean_snippet;
use reqwest::{Client, StatusCode};
use serde::Deserialize;
use std::time::Duration;
use tokio::time::sleep;

const CS2_APP_ID: u32 = 730;

#[derive(Deserialize)]
struct SteamNewsResponse {
    appnews: SteamAppNews,
}

#[derive(Deserialize)]
struct SteamAppNews {
    newsitems: Vec<SteamNewsItem>,
}

#[derive(Deserialize)]
struct SteamNewsItem {
    title: String,
    url: String,
    contents: String,
    feedname: String,
}

#[derive(Clone)]
pub struct Cs2Client {
    http: Client,
}

impl Cs2Client {
    pub fn new() -> Self {
        let http = Client::builder()
            .user_agent("PatchPulseBot/0.4")
            .timeout(Duration::from_secs(15))
            .build()
            .expect("Не удалось создать HTTP клиент для CS2");

        Self { http }
    }

    pub async fn fetch_latest_news(&self, limit: usize) -> Result<Vec<NewsArticle>> {
        let url = format!(
            "https://api.steampowered.com/ISteamNews/GetNewsForApp/v2/?appid={CS2_APP_ID}&count={limit}&maxlength=0"
        );

        let mut last_err = None;
        let mut raw_body = None;

        for attempt in 0..3u64 {
            match self.http.get(&url).send().await {
                Ok(resp) => {
                    let status = resp.status();
                    let body = resp.text().await?;
                    if status.is_success() {
                        raw_body = Some(body);
                        break;
                    }
                    if (status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error())
                        && attempt < 2
                    {
                        sleep(Duration::from_secs(1 << attempt)).await;
                        continue;
                    }
                    return Err(BotError::Parse(format!("CS2 Steam HTTP {status}: {body}")));
                }
                Err(e) => {
                    last_err = Some(e);
                    if attempt < 2 {
                        sleep(Duration::from_secs(1 << attempt)).await;
                    }
                }
            }
        }

        let raw = match raw_body {
            Some(b) => b,
            None => return Err(BotError::Http(last_err.unwrap())),
        };

        let resp: SteamNewsResponse = serde_json::from_str(&raw)?;
        let out = resp
            .appnews
            .newsitems
            .into_iter()
            .filter(|i| i.feedname == "steam_community_announcements")
            .map(|i| NewsArticle {
                game: Game::CounterStrike2,
                category: NewsCategory::from_title_and_url(&i.title, &i.url),
                url: i.url,
                title: i.title,
                description: clean_snippet(&i.contents, 1400),
                full_description: clean_snippet(&i.contents, 3900),
                image_url: None,
            })
            .collect();

        Ok(out)
    }
}

impl Default for Cs2Client {
    fn default() -> Self {
        Self::new()
    }
}
