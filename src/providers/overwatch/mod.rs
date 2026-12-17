use crate::error::{BotError, Result};
use crate::models::{Game, NewsArticle, NewsCategory};
use crate::providers::http::{SharedHttpClient, merge_and_limit_articles};
use crate::providers::steam::SteamNewsClient;
use crate::providers::text::clean_rich_text;
use crate::storage::BotLocale;
use chrono::NaiveDate;
use std::collections::HashMap;
use tracing::warn;

const OVERWATCH_APP_ID: u32 = 2357570;

#[derive(Clone)]
pub struct OverwatchClient {
    http: SharedHttpClient,
    steam: SteamNewsClient,
}

impl OverwatchClient {
    pub fn new(http: SharedHttpClient, steam: SteamNewsClient) -> Self {
        Self { http, steam }
    }

    /// Опрашивает Steam-ленту Overwatch 2 ровно 1 раз и объединяет с патчноутами Blizzard для всех локалей.
    pub async fn fetch_latest_news_all_locales(
        &self,
        limit: usize,
    ) -> HashMap<BotLocale, Result<Vec<NewsArticle>>> {
        let (steam_res, blizz_en_res, blizz_ru_res) = tokio::join!(
            self.steam
                .fetch_app_news_dated(Game::Overwatch2, OVERWATCH_APP_ID, limit),
            self.fetch_blizzard_patch_notes(BotLocale::En, limit),
            self.fetch_blizzard_patch_notes(BotLocale::Ru, limit),
        );

        let steam_items = match steam_res {
            Ok(items) => Ok(items),
            Err(e) => {
                warn!("Не удалось получить новости Overwatch из Steam API: {e}");
                Err(e.to_string())
            }
        };

        let mut results = HashMap::new();
        for (locale, blizz_res) in [(BotLocale::En, blizz_en_res), (BotLocale::Ru, blizz_ru_res)] {
            results.insert(
                locale,
                combine_sources(locale, blizz_res, &steam_items, limit),
            );
        }
        results
    }

    pub async fn fetch_latest_news_for_locale(
        &self,
        locale: BotLocale,
        limit: usize,
    ) -> Result<Vec<NewsArticle>> {
        let (blizz_res, steam_res) = tokio::join!(
            self.fetch_blizzard_patch_notes(locale, limit),
            self.steam
                .fetch_app_news_dated(Game::Overwatch2, OVERWATCH_APP_ID, limit),
        );

        let steam_items = match steam_res {
            Ok(items) => Ok(items),
            Err(e) => {
                warn!("Не удалось получить новости Overwatch из Steam API: {e}");
                Err(e.to_string())
            }
        };

        combine_sources(locale, blizz_res, &steam_items, limit)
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
        let html = self.http.get_text_with_retry(&url).await?;
        Ok(parse_blizzard_patch_notes(&html, locale, limit))
    }
}

fn combine_sources(
    locale: BotLocale,
    blizz_res: Result<Vec<(i64, NewsArticle)>>,
    steam_items: &std::result::Result<Vec<(i64, NewsArticle)>, String>,
    limit: usize,
) -> Result<Vec<NewsArticle>> {
    let mut dated_articles: Vec<(i64, NewsArticle)> = Vec::new();
    let mut blizz_err = None;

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

    match steam_items {
        Ok(items) => {
            for (ts, item) in items {
                if !dated_articles.iter().any(|(_, a)| a.url == item.url) {
                    dated_articles.push((*ts, item.clone()));
                }
            }
        }
        Err(se) => {
            if let Some(be) = blizz_err {
                return Err(BotError::Parse(format!(
                    "Оба источника Overwatch 2 недоступны (Blizzard: {be}; Steam: {se})"
                )));
            }
        }
    }

    Ok(merge_and_limit_articles(dated_articles, limit))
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
    let start = block.find(needle)? + 4;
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
    let ymd: String = date_part.chars().take(10).collect();
    NaiveDate::parse_from_str(&ymd, "%Y-%m-%d")
        .ok()
        .and_then(|d| d.and_hms_opt(18, 0, 0))
        .map(|dt| dt.and_utc().timestamp())
        .unwrap_or(0)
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
