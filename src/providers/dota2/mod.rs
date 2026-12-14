use crate::config::{APP_USER_AGENT, HTTP_MAX_RETRIES, HTTP_TIMEOUT_SECS};
use crate::error::{BotError, Result};
use crate::models::{Game, NewsArticle, NewsCategory};
use crate::providers::text::{
    extract_steam_news_content, format_steam_news_text, truncate_with_ellipsis,
};
use reqwest::{Client, StatusCode};
use serde::Deserialize;
use std::time::Duration;
use tokio::time::sleep;

const DOTA2_APP_ID: u32 = 570;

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

#[derive(Deserialize)]
struct UpToDateResponse {
    response: UpToDateInner,
}

#[derive(Deserialize)]
struct UpToDateInner {
    required_version: Option<u64>,
}

#[derive(Clone)]
pub struct Dota2Client {
    http: Client,
}

impl Dota2Client {
    pub fn new() -> Self {
        let http = Client::builder()
            .user_agent(APP_USER_AGENT)
            .timeout(Duration::from_secs(HTTP_TIMEOUT_SECS))
            .build()
            .expect("Не удалось создать HTTP клиент для Dota 2");

        Self { http }
    }

    async fn get_text_with_retry(&self, url: &str) -> Result<String> {
        let mut last_err = None;

        for attempt in 0..HTTP_MAX_RETRIES {
            match self.http.get(url).send().await {
                Ok(resp) => {
                    let status = resp.status();
                    let body = resp.text().await?;
                    if status.is_success() {
                        return Ok(body);
                    }
                    if (status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error())
                        && attempt + 1 < HTTP_MAX_RETRIES
                    {
                        sleep(Duration::from_secs(1 << attempt)).await;
                        continue;
                    }
                    return Err(BotError::Parse(format!(
                        "Dota 2 Steam HTTP {status}: {}",
                        truncate_with_ellipsis(&body, 300)
                    )));
                }
                Err(e) => {
                    last_err = Some(e);
                    if attempt + 1 < HTTP_MAX_RETRIES {
                        sleep(Duration::from_secs(1 << attempt)).await;
                    }
                }
            }
        }

        match last_err {
            Some(e) => Err(BotError::Http(e)),
            None => Err(BotError::Parse(format!(
                "Исчерпаны попытки HTTP-запроса для {url}"
            ))),
        }
    }

    pub async fn fetch_live_version(&self) -> Result<u64> {
        let url = format!(
            "https://api.steampowered.com/ISteamApps/UpToDateCheck/v1/?appid={DOTA2_APP_ID}&version=0"
        );
        let raw = self.get_text_with_retry(&url).await?;
        let parsed: UpToDateResponse = serde_json::from_str(&raw)?;
        parsed
            .response
            .required_version
            .ok_or_else(|| BotError::Parse("Поле required_version не найдено для Dota 2".into()))
    }

    pub async fn fetch_latest_news(&self, limit: usize) -> Result<Vec<NewsArticle>> {
        let url = format!(
            "https://api.steampowered.com/ISteamNews/GetNewsForApp/v2/?appid={DOTA2_APP_ID}&count={limit}&maxlength=0&feeds=steam_community_announcements"
        );
        let raw = self.get_text_with_retry(&url).await?;
        let resp: SteamNewsResponse = serde_json::from_str(&raw)?;

        let out = resp
            .appnews
            .newsitems
            .into_iter()
            .filter(|i| i.feedname == "steam_community_announcements")
            .map(|i| {
                let (cleaned_body, image_url) = extract_steam_news_content(&i.contents);
                NewsArticle {
                    game: Game::Dota2,
                    category: NewsCategory::from_title_and_url(&i.title, &i.url),
                    url: i.url,
                    title: i.title,
                    description: format_steam_news_text(&cleaned_body, 1400),
                    full_description: format_steam_news_text(&cleaned_body, 3300),
                    image_url,
                }
            })
            .collect();

        Ok(out)
    }
}

impl Default for Dota2Client {
    fn default() -> Self {
        Self::new()
    }
}
