use crate::config::{APP_USER_AGENT, HTTP_MAX_RETRIES, HTTP_TIMEOUT_SECS};
use crate::error::{BotError, Result};
use crate::models::{Game, NewsArticle, NewsCategory};
use crate::providers::text::{
    clean_rich_text, extract_steam_news_content, format_steam_news_text, truncate_with_ellipsis,
};
use crate::storage::BotLocale;
use chrono::NaiveDate;
use reqwest::{Client, StatusCode};
use serde::Deserialize;
use std::time::Duration;
use tokio::time::sleep;
use tracing::warn;

const OVERWATCH_APP_ID: u32 = 2357570;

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

#[derive(Clone)]
pub struct OverwatchClient {
    http: Client,
}

impl OverwatchClient {
    pub fn new() -> Self {
        let http = Client::builder()
            .user_agent(APP_USER_AGENT)
            .timeout(Duration::from_secs(HTTP_TIMEOUT_SECS))
            .build()
            .expect("Не удалось создать HTTP клиент для Overwatch 2");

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
                        "Overwatch HTTP {status}: {}",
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

    pub async fn fetch_latest_news_for_locale(
        &self,
        locale: BotLocale,
        limit: usize,
    ) -> Result<Vec<NewsArticle>> {
        let (blizz_res, steam_res) = tokio::join!(
            self.fetch_blizzard_patch_notes(locale, limit),
            self.fetch_steam_news(limit),
        );

        let mut dated_articles: Vec<(i64, NewsArticle)> = Vec::new();
        let mut blizz_err = None;
        let mut steam_err = None;

        match blizz_res {
            Ok(items) => dated_articles.extend(items),
            Err(e) => {
                warn!(
                    "Не удалось получить патчноуты Overwatch с сайта Blizzard ({}): {e}",
                    locale.riot_news_locale()
                );
                blizz_err = Some(e);
            }
        }

        match steam_res {
            Ok(items) => {
                for (ts, item) in items {
                    if !dated_articles.iter().any(|(_, a)| a.url == item.url) {
                        dated_articles.push((ts, item));
                    }
                }
            }
            Err(e) => {
                warn!("Не удалось получить новости Overwatch из Steam API: {e}");
                steam_err = Some(e);
            }
        }

        if let (Some(be), Some(se)) = (blizz_err, steam_err) {
            return Err(BotError::Parse(format!(
                "Оба источника Overwatch 2 недоступны (Blizzard: {be}; Steam: {se})"
            )));
        }

        Ok(merge_and_limit_articles(dated_articles, limit))
    }

    async fn fetch_blizzard_patch_notes(
        &self,
        locale: BotLocale,
        limit: usize,
    ) -> Result<Vec<(i64, NewsArticle)>> {
        let url = format!(
            "https://overwatch.blizzard.com/{}/news/patch-notes/",
            locale.riot_news_locale()
        );
        let html = self.get_text_with_retry(&url).await?;
        Ok(parse_blizzard_patch_notes(&html, locale, limit))
    }

    async fn fetch_steam_news(&self, limit: usize) -> Result<Vec<(i64, NewsArticle)>> {
        let url = format!(
            "https://api.steampowered.com/ISteamNews/GetNewsForApp/v2/?appid={OVERWATCH_APP_ID}&count={limit}&maxlength=0&feeds=steam_community_announcements"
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
                        game: Game::Overwatch2,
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
}

impl Default for OverwatchClient {
    fn default() -> Self {
        Self::new()
    }
}

fn parse_blizzard_patch_notes(
    html: &str,
    locale: BotLocale,
    limit: usize,
) -> Vec<(i64, NewsArticle)> {
    let base_url = format!(
        "https://overwatch.blizzard.com/{}/news/patch-notes/",
        locale.riot_news_locale()
    );
    let marker = r#"<div class="PatchNotes-patch"#;
    let mut out = Vec::new();

    for block in html.split(marker).skip(1).take(limit) {
        let trimmed_block = match block.find(r#"<div class="PatchNotesTop"#) {
            Some(pos) => &block[..pos],
            None => block,
        };

        let Some(anchor) = extract_patch_anchor(trimmed_block) else {
            continue;
        };
        let Some(raw_title) = extract_tag_inner_by_class(trimmed_block, "PatchNotes-patchTitle")
        else {
            continue;
        };
        let title = clean_rich_text(&raw_title, 220, false, false);
        if title.is_empty() {
            continue;
        }

        let body_html = match trimmed_block.find("</h3>") {
            Some(pos) => &trimmed_block[pos + 5..],
            None => trimmed_block,
        };
        let structured_html = format_blizzard_patch_html(body_html);
        let description = clean_rich_text(&structured_html, 1400, false, true);
        let full_description = clean_rich_text(&structured_html, 3300, false, true);
        let ts = parse_anchor_timestamp(&anchor);

        out.push((
            ts,
            NewsArticle {
                game: Game::Overwatch2,
                category: NewsCategory::PatchNotes,
                url: format!("{base_url}#{anchor}"),
                title,
                description,
                full_description,
                image_url: None,
            },
        ));
    }

    out
}

fn extract_patch_anchor(block: &str) -> Option<String> {
    let needle = r#"id="patch-"#;
    let start = block.find(needle)? + 4; // skip `id="`
    let rest = &block[start..];
    let end = rest.find('"')?;
    let anchor = rest[..end].trim();
    if anchor.is_empty() {
        None
    } else {
        Some(anchor.to_string())
    }
}

fn extract_tag_inner_by_class(block: &str, class_needle: &str) -> Option<String> {
    let class_pos = block.find(class_needle)?;
    let after_class = &block[class_pos..];
    let open_end = after_class.find('>')? + 1;
    let content_start = &after_class[open_end..];
    let close_pos = content_start.find("</")?;
    Some(content_start[..close_pos].to_string())
}

fn format_blizzard_patch_html(raw: &str) -> String {
    // Превращаем заголовки разделов и имена героев Blizzard в читаемые абзацы с переносами.
    raw.replace(r#"<h4 class="PatchNotes-sectionTitle">"#, "<p><strong>")
        .replace("</h4>", "</strong></p>")
        .replace(
            r#"<h5 class="PatchNotes-heroUpdate-hero-name">"#,
            "<p><strong>",
        )
        .replace("</h5>", "</strong></p>")
}

fn parse_anchor_timestamp(anchor: &str) -> i64 {
    let date_part = anchor.strip_prefix("patch-").unwrap_or(anchor);
    // Якорь может быть `patch-2026-12-11` или `patch-2026-12-11-2`
    let ymd: String = date_part.chars().take(10).collect();
    NaiveDate::parse_from_str(&ymd, "%Y-%m-%d")
        .ok()
        .and_then(|d| d.and_hms_opt(18, 0, 0))
        .map(|dt| dt.and_utc().timestamp())
        .unwrap_or(0)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_blizzard_patch_notes_extracts_anchor_title_date_and_body() {
        let html = r#"<div class="PatchNotes-list"><div class="PatchNotes-body">
            <div class="PatchNotes-patch PatchNotes-live">
                <div class="anchor" id="patch-2026-12-11"></div>
                <div class="PatchNotes-labels"><div class="PatchNotes-date">December 11, 2026</div></div>
                <h3 class="PatchNotes-patchTitle">Overwatch Retail Patch Notes – December 11, 2026</h3>
                <div class="PatchNotes-section">
                    <h4 class="PatchNotes-sectionTitle">Bug Fix Update</h4>
                    <div class="PatchNotes-sectionDescription"><p>Replay codes from December 8 are still available.</p></div>
                </div>
                <div class="PatchNotesTop"><blz-button>Top of post</blz-button></div>
            </div>
            <div class="PatchNotes-patch PatchNotes-live">
                <div class="anchor" id="patch-2026-12-08"></div>
                <h3 class="PatchNotes-patchTitle">Overwatch Retail Patch Notes – December 8, 2026</h3>
                <div class="PatchNotes-section">
                    <h4 class="PatchNotes-sectionTitle">Hero Updates</h4>
                    <ul><li>Tracer health adjusted.</li></ul>
                </div>
                <div class="PatchNotesTop"><blz-button>Top of post</blz-button></div>
            </div>
        </div></div>"#;

        let items = parse_blizzard_patch_notes(html, BotLocale::En, 5);
        assert_eq!(items.len(), 2);
        assert_eq!(
            items[0].1.url,
            "https://overwatch.blizzard.com/en-us/news/patch-notes/#patch-2026-12-11"
        );
        assert!(items[0].1.title.contains("December 11, 2026"));
        assert!(items[0].1.description.contains("Bug Fix Update"));
        assert!(!items[0].1.description.contains("Top of post"));
        assert!(items[0].0 > items[1].0);
    }
}
