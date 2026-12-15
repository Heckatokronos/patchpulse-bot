use crate::error::{BotError, Result};
use crate::models::{Game, NewsArticle, NewsCategory};
use crate::providers::http::SharedHttpClient;
use crate::providers::text::{extract_steam_news_content, format_steam_news_text};
use serde::Deserialize;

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
    #[serde(default)]
    date: i64,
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
pub struct SteamNewsClient {
    http: SharedHttpClient,
}

impl SteamNewsClient {
    pub fn new(http: SharedHttpClient) -> Self {
        Self { http }
    }

    pub async fn fetch_live_version(&self, app_id: u32) -> Result<u64> {
        let url = format!(
            "https://api.steampowered.com/ISteamApps/UpToDateCheck/v1/?appid={app_id}&version=0"
        );
        let raw = self.http.get_text_with_retry(&url).await?;
        let parsed: UpToDateResponse = serde_json::from_str(&raw)?;
        parsed.response.required_version.ok_or_else(|| {
            BotError::Parse(format!(
                "Поле required_version не найдено для Steam AppID {app_id}"
            ))
        })
    }

    pub async fn fetch_app_news_dated(
        &self,
        game: Game,
        app_id: u32,
        limit: usize,
    ) -> Result<Vec<(i64, NewsArticle)>> {
        let url = format!(
            "https://api.steampowered.com/ISteamNews/GetNewsForApp/v2/?appid={app_id}&count={limit}&maxlength=0&feeds=steam_community_announcements"
        );
        let raw = self.http.get_text_with_retry(&url).await?;
        let resp: SteamNewsResponse = serde_json::from_str(&raw)?;

        let out = resp
            .appnews
            .newsitems
            .into_iter()
            .filter(|i| i.feedname == "steam_community_announcements")
            .map(|i| {
                let (cleaned_body, image_url) = extract_steam_news_content(&i.contents);
                (
                    i.date,
                    NewsArticle {
                        game,
                        category: NewsCategory::from_title_and_url(&i.title, &i.url),
                        url: i.url,
                        title: i.title,
                        description: format_steam_news_text(&cleaned_body, 1400),
                        full_description: format_steam_news_text(&cleaned_body, 3300),
                        image_url,
                    },
                )
            })
            .collect();

        Ok(out)
    }

    pub async fn fetch_app_news(
        &self,
        game: Game,
        app_id: u32,
        limit: usize,
    ) -> Result<Vec<NewsArticle>> {
        let dated = self.fetch_app_news_dated(game, app_id, limit).await?;
        Ok(dated.into_iter().map(|(_, article)| article).collect())
    }
}
