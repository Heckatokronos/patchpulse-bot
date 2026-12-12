use super::DeadlockClient;
use crate::error::{BotError, Result};
use crate::models::{Game, NewsArticle, NewsCategory};
use crate::providers::text::{clean_rich_text, extract_steam_news_content};
use chrono::DateTime;
use serde::Deserialize;
use tracing::warn;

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
    #[serde(default)]
    date: i64,
}

#[derive(Debug, Clone)]
pub struct DeadlockFetchReport {
    pub articles: Vec<NewsArticle>,
    pub rss_ok: bool,
    pub steam_ok: bool,
}

impl DeadlockClient {
    pub async fn fetch_latest_news(&self, limit: usize) -> Result<Vec<NewsArticle>> {
        Ok(self.fetch_latest_news_detailed(limit).await?.articles)
    }

    pub async fn fetch_latest_news_detailed(&self, limit: usize) -> Result<DeadlockFetchReport> {
        let (forum_res, steam_res) =
            tokio::join!(self.fetch_forum_rss(limit), self.fetch_steam_news(limit),);

        let mut dated_articles: Vec<(i64, NewsArticle)> = Vec::new();
        let mut forum_err = None;
        let mut steam_err = None;
        let mut rss_ok = false;
        let mut steam_ok = false;

        match forum_res {
            Ok(items) => {
                rss_ok = true;
                dated_articles.extend(items);
            }
            Err(e) => {
                warn!("Не удалось получить RSS форума Deadlock: {e}");
                forum_err = Some(e);
            }
        }

        match steam_res {
            Ok(items) => {
                steam_ok = true;
                for (ts, item) in items {
                    if !dated_articles.iter().any(|(_, a)| a.url == item.url) {
                        dated_articles.push((ts, item));
                    }
                }
            }
            Err(e) => {
                warn!("Не удалось получить новости Deadlock из Steam API: {e}");
                steam_err = Some(e);
            }
        }

        if let (Some(fe), Some(se)) = (forum_err, steam_err) {
            return Err(BotError::Parse(format!(
                "Оба источника Deadlock недоступны (RSS: {fe}; Steam: {se})"
            )));
        }

        Ok(DeadlockFetchReport {
            articles: merge_and_limit_articles(dated_articles, limit),
            rss_ok,
            steam_ok,
        })
    }

    async fn fetch_forum_rss(&self, limit: usize) -> Result<Vec<(i64, NewsArticle)>> {
        let xml = self.get_text_with_retry(FORUM_CHANGELOG_RSS).await?;
        parse_forum_rss(&xml, limit)
    }

    async fn fetch_steam_news(&self, limit: usize) -> Result<Vec<(i64, NewsArticle)>> {
        let url = format!(
            "https://api.steampowered.com/ISteamNews/GetNewsForApp/v2/?appid={DEADLOCK_APP_ID}&count={limit}&maxlength=0&feeds=steam_community_announcements"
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
                (
                    i.date,
                    NewsArticle {
                        game: Game::Deadlock,
                        category: NewsCategory::from_title_and_url(&i.title, &i.url),
                        url: i.url,
                        title: i.title,
                        description: clean_rich_text(&cleaned_body, 1400, true, false),
                        full_description: clean_rich_text(&cleaned_body, 3900, true, false),
                        image_url,
                    },
                )
            })
            .collect();

        Ok(out)
    }
}

fn parse_forum_rss(xml: &str, limit: usize) -> Result<Vec<(i64, NewsArticle)>> {
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| BotError::Parse(format!("Ошибка парсинга RSS Deadlock: {e}")))?;

    let mut out = Vec::new();
    for node in doc
        .descendants()
        .filter(|n| n.has_tag_name("item"))
        .take(limit)
    {
        let title = child_text(node, "title").unwrap_or_default();
        let url = child_text(node, "link").unwrap_or_default();
        let raw_desc = child_text(node, "description").unwrap_or_default();
        let published_ts = child_text(node, "pubDate")
            .and_then(|s| DateTime::parse_from_rfc2822(&s).ok())
            .map(|dt| dt.timestamp())
            .unwrap_or(0);

        if title.is_empty() || url.is_empty() {
            continue;
        }

        out.push((
            published_ts,
            NewsArticle {
                game: Game::Deadlock,
                category: NewsCategory::PatchNotes,
                url,
                title,
                description: clean_rich_text(&raw_desc, 1400, true, false),
                full_description: clean_rich_text(&raw_desc, 3900, true, false),
                image_url: None,
            },
        ));
    }

    Ok(out)
}

fn merge_and_limit_articles(
    mut dated_articles: Vec<(i64, NewsArticle)>,
    limit: usize,
) -> Vec<NewsArticle> {
    dated_articles.sort_by_key(|a| std::cmp::Reverse(a.0));
    dated_articles
        .into_iter()
        .take(limit)
        .map(|(_, article)| article)
        .collect()
}

fn child_text(node: roxmltree::Node, tag: &str) -> Option<String> {
    node.children()
        .find(|n| n.has_tag_name(tag))
        .and_then(|n| n.text())
        .map(|s| s.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_forum_rss_extracts_pub_date() {
        let xml = r#"<rss><channel>
            <item>
                <title>Update 1</title>
                <link>https://forums.playdeadlock.com/threads/1</link>
                <pubDate>Thu, 14 Nov 2024 22:15:00 +0000</pubDate>
                <description>Patch body</description>
            </item>
        </channel></rss>"#;

        let items = parse_forum_rss(xml, 5).expect("RSS должен распарситься");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].0, 1731622500);
        assert_eq!(items[0].1.title, "Update 1");
    }

    #[test]
    fn merge_and_limit_keeps_newer_steam_item_above_older_rss() {
        let make_article = |title: &str| NewsArticle {
            game: Game::Deadlock,
            category: NewsCategory::PatchNotes,
            url: format!("https://example.com/{title}"),
            title: title.to_string(),
            description: String::new(),
            full_description: String::new(),
            image_url: None,
        };

        let items = vec![
            (100, make_article("rss-old-1")),
            (200, make_article("rss-old-2")),
            (300, make_article("steam-newest")),
        ];

        let merged = merge_and_limit_articles(items, 2);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].title, "steam-newest");
        assert_eq!(merged[1].title, "rss-old-2");
    }
}
