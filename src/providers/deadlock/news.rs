use super::DeadlockClient;
use crate::error::{BotError, Result};
use crate::models::{Game, NewsArticle, NewsCategory};
use crate::providers::text::{clean_rich_text, extract_steam_news_content};
use serde::Deserialize;

const DEADLOCK_APP_ID: u32 = 1422450;
const FORUM_CHANGELOG_RSS: &str = "https://forums.playdeadlock.com/forums/changelog.6/index.rss";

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

impl DeadlockClient {
    pub async fn fetch_latest_news(&self, limit: usize) -> Result<Vec<NewsArticle>> {
        let mut articles = Vec::new();

        if let Ok(forum_items) = self.fetch_forum_rss(limit).await {
            articles.extend(forum_items);
        }

        if let Ok(steam_items) = self.fetch_steam_news(limit).await {
            for item in steam_items {
                if !articles.iter().any(|a| a.url == item.url) {
                    articles.push(item);
                }
            }
        }

        articles.truncate(limit);
        Ok(articles)
    }

    async fn fetch_forum_rss(&self, limit: usize) -> Result<Vec<NewsArticle>> {
        let xml = self.get_text_with_retry(FORUM_CHANGELOG_RSS).await?;
        let doc = roxmltree::Document::parse(&xml)
            .map_err(|e| BotError::Parse(format!("Ошибка парсинга RSS Deadlock: {e}")))?;

        let mut out = Vec::new();
        for node in doc.descendants().filter(|n| n.has_tag_name("item")).take(limit) {
            let title = child_text(node, "title").unwrap_or_default();
            let url = child_text(node, "link").unwrap_or_default();
            let raw_desc = child_text(node, "description").unwrap_or_default();

            if title.is_empty() || url.is_empty() {
                continue;
            }

            out.push(NewsArticle {
                game: Game::Deadlock,
                category: NewsCategory::PatchNotes,
                url,
                title,
                description: clean_rich_text(&raw_desc, 1400, true, false),
                full_description: clean_rich_text(&raw_desc, 3900, true, false),
                image_url: None,
            });
        }

        Ok(out)
    }

    async fn fetch_steam_news(&self, limit: usize) -> Result<Vec<NewsArticle>> {
        let url = format!(
            "https://api.steampowered.com/ISteamNews/GetNewsForApp/v2/?appid={DEADLOCK_APP_ID}&count={limit}&maxlength=0"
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
                    game: Game::Deadlock,
                    category: NewsCategory::from_title_and_url(&i.title, &i.url),
                    url: i.url,
                    title: i.title,
                    description: clean_rich_text(&cleaned_body, 1400, true, false),
                    full_description: clean_rich_text(&cleaned_body, 3900, true, false),
                    image_url,
                }
            })
            .collect();

        Ok(out)
    }
}

fn child_text(node: roxmltree::Node, tag: &str) -> Option<String> {
    node.children()
        .find(|n| n.has_tag_name(tag))
        .and_then(|n| n.text())
        .map(|s| s.trim().to_string())
}
