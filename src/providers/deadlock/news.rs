use super::DeadlockClient;
use crate::error::{BotError, Result};
use crate::models::{Game, NewsArticle, NewsCategory};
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
                description: clean_snippet(&raw_desc, 1400),
                full_description: clean_snippet(&raw_desc, 3900),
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
            .map(|i| NewsArticle {
                game: Game::Deadlock,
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

fn child_text(node: roxmltree::Node, tag: &str) -> Option<String> {
    node.children()
        .find(|n| n.has_tag_name(tag))
        .and_then(|n| n.text())
        .map(|s| s.trim().to_string())
}

pub fn clean_snippet(raw: &str, max_chars: usize) -> String {
    let pre = raw
        .replace("<br>", "\n")
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("</p>", "\n\n")
        .replace("</div>", "\n")
        .replace("</li>", "\n")
        .replace("<li>", "\n• ")
        .replace("[*]", "\n• ")
        .replace("&nbsp;", " ")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
        .replace("&#39;", "'")
        .replace("&#10;", "\n");

    let mut out = String::with_capacity(pre.len());
    let mut in_tag = false;
    let mut in_bbcode = false;

    for ch in pre.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            '[' => in_bbcode = true,
            ']' => in_bbcode = false,
            _ if !in_tag && !in_bbcode => out.push(ch),
            _ => {}
        }
    }

    let lines: Vec<String> = out
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .map(|l| {
            if let Some(rest) = l.strip_prefix("-- ") {
                format!("  ◦ {rest}")
            } else if let Some(rest) = l.strip_prefix("- ") {
                format!("• {rest}")
            } else {
                l
            }
        })
        .collect();

    let joined = lines.join("\n");
    if joined.chars().count() <= max_chars {
        return joined;
    }

    let mut cut = String::new();
    for line in &lines {
        let next_len = if cut.is_empty() {
            line.chars().count()
        } else {
            cut.chars().count() + 1 + line.chars().count()
        };
        if next_len > max_chars {
            break;
        }
        if !cut.is_empty() {
            cut.push('\n');
        }
        cut.push_str(line);
    }

    if !cut.is_empty() {
        format!("{cut}\n…")
    } else {
        let truncated: String = joined.chars().take(max_chars).collect();
        let trimmed = truncated
            .rfind(' ')
            .map(|idx| &truncated[..idx])
            .unwrap_or(&truncated);
        format!("{}…", trimmed.trim_end())
    }
}
