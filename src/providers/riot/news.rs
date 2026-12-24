use super::RiotClient;
use crate::error::{BotError, Result};
use crate::models::{Game, NewsArticle, NewsCategory};
use crate::providers::text::{build_article_highlights, clean_rich_text, is_ui_boilerplate};
use crate::storage::BotLocale;
use serde_json::Value;

impl RiotClient {
    pub async fn fetch_latest_news(&self, limit: usize) -> Result<Vec<NewsArticle>> {
        self.fetch_latest_news_for_locale(self.default_locale(), limit)
            .await
    }

    pub async fn fetch_latest_news_for_locale(
        &self,
        locale: BotLocale,
        limit: usize,
    ) -> Result<Vec<NewsArticle>> {
        self.fetch_riot_site_news_for_locale(
            Game::LeagueOfLegends,
            "https://www.leagueoflegends.com",
            locale,
            limit,
        )
        .await
    }

    pub async fn fetch_latest_valorant_news_for_locale(
        &self,
        locale: BotLocale,
        limit: usize,
    ) -> Result<Vec<NewsArticle>> {
        self.fetch_riot_site_news_for_locale(
            Game::Valorant,
            "https://playvalorant.com",
            locale,
            limit,
        )
        .await
    }

    async fn fetch_riot_site_news_for_locale(
        &self,
        game: Game,
        base_origin: &str,
        locale: BotLocale,
        limit: usize,
    ) -> Result<Vec<NewsArticle>> {
        let url = format!("{base_origin}/{}/news/", locale.riot_news_locale());
        let html = self.get_text_with_retry(&url, false).await?;

        let next_data = parse_next_data(&html)?;
        let mut articles = Vec::new();
        extract_articles(&next_data, game, base_origin, &mut articles);
        articles.truncate(limit);

        for article in &mut articles {
            if let Some((short_cached, full_cached)) =
                self.article_cache.read().await.get(&article.url).cloned()
            {
                if !short_cached.is_empty() {
                    article.description = short_cached;
                    article.full_description = full_cached;
                }
                continue;
            }

            if let Ok((short_desc, full_desc)) = self
                .fetch_article_summary(&article.url, &article.title, article.category)
                .await
            {
                if !short_desc.is_empty() {
                    article.description = short_desc.clone();
                    article.full_description = full_desc.clone();
                }
                let mut cache = self.article_cache.write().await;
                if cache.len() >= 100 {
                    cache.clear();
                }
                cache.insert(
                    article.url.clone(),
                    (
                        article.description.clone(),
                        article.full_description.clone(),
                    ),
                );
            }
        }

        Ok(articles)
    }

    async fn fetch_article_summary(
        &self,
        article_url: &str,
        article_title: &str,
        category: NewsCategory,
    ) -> Result<(String, String)> {
        let html = self.get_text_with_retry(article_url, false).await?;
        let mut paragraphs = Vec::new();

        if let Ok(next_data) = parse_next_data(&html) {
            collect_body_html(&next_data, &mut paragraphs);
        }

        let combined = paragraphs.join("\n\n");
        let full_clean = clean_rich_text(&combined, 3900, false, true);
        if !full_clean.is_empty() {
            let short_clean =
                if matches!(category, NewsCategory::PatchNotes | NewsCategory::DevBlog) {
                    build_article_highlights(&full_clean, article_title, 4)
                        .unwrap_or_else(|| clean_rich_text(&combined, 900, false, true))
                } else {
                    clean_rich_text(&combined, 900, false, true)
                };
            return Ok((short_clean, full_clean));
        }

        if let Some(meta) = extract_meta_description(&html) {
            let clean_meta = clean_rich_text(&meta, 900, false, true);
            return Ok((clean_meta.clone(), clean_meta));
        }

        Ok((String::new(), String::new()))
    }
}

fn parse_next_data(html: &str) -> Result<Value> {
    let marker = r#"<script id="__NEXT_DATA__" type="application/json">"#;
    let start = html
        .find(marker)
        .ok_or_else(|| BotError::Parse("Блок __NEXT_DATA__ не найден".into()))?
        + marker.len();
    let end = html[start..]
        .find("</script>")
        .ok_or_else(|| BotError::Parse("Закрывающий тег </script> не найден".into()))?;

    Ok(serde_json::from_str(&html[start..start + end])?)
}

fn extract_articles(val: &Value, game: Game, base_origin: &str, out: &mut Vec<NewsArticle>) {
    match val {
        Value::Object(map) => {
            if let (Some(title), Some(rel_url)) = (
                map.get("title").and_then(|v| v.as_str()),
                val.pointer("/action/payload/url").and_then(|v| v.as_str()),
            ) && rel_url.contains("/news/")
                && !title.is_empty()
            {
                let full_url = if rel_url.starts_with("http") {
                    rel_url.to_string()
                } else {
                    format!("{base_origin}{rel_url}")
                };

                let desc = map
                    .get("description")
                    .and_then(|v| v.as_str())
                    .or_else(|| val.pointer("/description/body").and_then(|v| v.as_str()))
                    .unwrap_or("");

                if !out.iter().any(|a| a.url == full_url) {
                    let cleaned = clean_rich_text(desc, 900, false, true);
                    out.push(NewsArticle {
                        game,
                        category: NewsCategory::from_title_and_url(title, &full_url),
                        url: full_url,
                        title: title.to_string(),
                        description: cleaned.clone(),
                        full_description: cleaned,
                        image_url: val
                            .pointer("/media/url")
                            .and_then(|v| v.as_str())
                            .map(String::from),
                    });
                }
            }
            for v in map.values() {
                extract_articles(v, game, base_origin, out);
            }
        }
        Value::Array(arr) => {
            for v in arr {
                extract_articles(v, game, base_origin, out);
            }
        }
        _ => {}
    }
}

fn is_non_article_key(key: &str) -> bool {
    matches!(
        key,
        "header"
            | "footer"
            | "navigation"
            | "nav"
            | "cookie"
            | "cookies"
            | "modal"
            | "modals"
            | "relatedArticles"
            | "relatedContent"
            | "moreNews"
            | "recommendedArticles"
            | "socialLinks"
            | "cta"
            | "action"
            | "actions"
            | "button"
            | "buttons"
    )
}

fn is_non_article_blade(map: &serde_json::Map<String, Value>) -> bool {
    for field in ["type", "__typename", "fragmentName"] {
        if let Some(raw) = map.get(field).and_then(|v| v.as_str()) {
            let lower = raw.to_ascii_lowercase();
            if lower.contains("footer")
                || lower.contains("navigation")
                || lower.contains("cookie")
                || lower.contains("related")
                || lower.contains("signin")
                || lower.contains("login")
                || lower.contains("modal")
                || lower.contains("social")
                || lower.ends_with("cta")
            {
                return true;
            }
        }
    }
    false
}

fn collect_body_html(val: &Value, out: &mut Vec<String>) {
    if out.iter().map(|s| s.len()).sum::<usize>() > 24_000 {
        return;
    }
    match val {
        Value::Object(map) => {
            if is_non_article_blade(map) {
                return;
            }
            if let Some(body) = map.get("body").and_then(|v| v.as_str())
                && (body.contains("<p")
                    || body.contains("<li")
                    || body.contains("<h2")
                    || body.contains("<h3"))
                && !is_ui_boilerplate(body)
            {
                let has_inline_heading = body.contains("<h1")
                    || body.contains("<h2")
                    || body.contains("<h3")
                    || body.contains("<h4");
                if !has_inline_heading
                    && let Some(blade_title) = map
                        .get("title")
                        .or_else(|| map.get("header").and_then(|h| h.get("title")))
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                    && !blade_title.is_empty()
                    && blade_title.chars().count() <= 80
                    && !is_ui_boilerplate(blade_title)
                {
                    out.push(format!("<h3>{blade_title}</h3>\n{body}"));
                } else {
                    out.push(body.to_string());
                }
            }
            for (k, v) in map {
                if !is_non_article_key(k) {
                    collect_body_html(v, out);
                }
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_body_html(v, out);
            }
        }
        _ => {}
    }
}

fn extract_meta_description(html: &str) -> Option<String> {
    for needle in [
        r#"property="og:description" content=""#,
        r#"name="description" content=""#,
    ] {
        if let Some(pos) = html.find(needle) {
            let rest = &html[pos + needle.len()..];
            if let Some(end) = rest.find('"') {
                return Some(rest[..end].to_string());
            }
        }
    }
    None
}

/// Извлекает официальный номер патча (например, `26.24`) из заголовка или URL патчноута LoL.
pub fn extract_lol_patch_number(title: &str, url: &str) -> Option<String> {
    for token in title.split(|c: char| !c.is_ascii_digit() && c != '.') {
        let trimmed = token.trim_matches('.');
        if let Some((major, minor)) = trimmed.split_once('.')
            && !minor.contains('.')
            && (1..=2).contains(&major.len())
            && (1..=2).contains(&minor.len())
            && major.parse::<u32>().is_ok_and(|m| m >= 10)
            && minor.parse::<u32>().is_ok_and(|n| n > 0)
        {
            return Some(format!("{major}.{minor}"));
        }
    }

    let lower_url = url.to_ascii_lowercase();
    if let Some(pos) = lower_url.find("patch-") {
        let rest = &lower_url[pos + 6..];
        let mut parts = rest.split('-');
        if let (Some(major), Some(minor)) = (parts.next(), parts.next())
            && (1..=2).contains(&major.len())
            && (1..=2).contains(&minor.len())
            && major.chars().all(|c| c.is_ascii_digit())
            && minor.chars().all(|c| c.is_ascii_digit())
            && major.parse::<u32>().is_ok_and(|m| m >= 10)
            && minor.parse::<u32>().is_ok_and(|n| n > 0)
        {
            return Some(format!("{major}.{minor}"));
        }
    }

    None
}

/// Извлекает номер патча VALORANT (например, `10.04` или `9.11`) из заголовка или URL.
pub fn extract_valorant_patch_number(title: &str, url: &str) -> Option<String> {
    for token in title.split(|c: char| !c.is_ascii_digit() && c != '.') {
        let trimmed = token.trim_matches('.');
        if let Some((major, minor)) = trimmed.split_once('.')
            && !minor.contains('.')
            && (1..=2).contains(&major.len())
            && (1..=2).contains(&minor.len())
            && major.parse::<u32>().is_ok_and(|m| (1..=40).contains(&m))
            && minor.parse::<u32>().is_ok()
        {
            return Some(format!("{major}.{minor}"));
        }
    }

    let lower_url = url.to_ascii_lowercase();
    if let Some(pos) = lower_url.find("patch-notes-") {
        let rest = &lower_url[pos + 12..];
        let mut parts = rest.split(['-', '/', '?', '#']);
        if let (Some(major), Some(minor)) = (parts.next(), parts.next())
            && (1..=2).contains(&major.len())
            && (1..=2).contains(&minor.len())
            && major.chars().all(|c| c.is_ascii_digit())
            && minor.chars().all(|c| c.is_ascii_digit())
        {
            return Some(format!("{major}.{minor}"));
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_valorant_patch_number_reads_official_patch() {
        assert_eq!(
            extract_valorant_patch_number(
                "VALORANT Patch Notes 10.04",
                "https://playvalorant.com/en-us/news/game-updates/valorant-patch-notes-10-04/"
            )
            .as_deref(),
            Some("10.04")
        );
        assert_eq!(
            extract_valorant_patch_number(
                "Список изменений патча",
                "https://playvalorant.com/ru-ru/news/game-updates/valorant-patch-notes-9-11/"
            )
            .as_deref(),
            Some("9.11")
        );
    }

    #[test]
    fn extract_lol_patch_number_reads_official_patch_number() {
        assert_eq!(
            extract_lol_patch_number(
                "Список изменений обновления 26.24",
                "https://www.leagueoflegends.com/ru-ru/news/game-updates/league-of-legends-patch-26-24-notes/"
            )
            .as_deref(),
            Some("26.24")
        );
        assert_eq!(
            extract_lol_patch_number(
                "Patch Notes",
                "https://www.leagueoflegends.com/en-us/news/game-updates/patch-26-24-notes/"
            )
            .as_deref(),
            Some("26.24")
        );
    }

    #[test]
    fn collect_body_html_skips_footer_related_and_cta_blades() {
        let data = serde_json::json!({
            "props": {
                "pageProps": {
                    "page": {
                        "blades": [
                            {
                                "type": "articleRichText",
                                "body": "<h2>Patch 10.04</h2><p>Agent balance tweaks.</p>"
                            },
                            {
                                "type": "promoCta",
                                "body": "<p>REDEEM CODE</p>"
                            },
                            {
                                "type": "relatedArticles",
                                "body": "<p>Other unrelated news</p>"
                            }
                        ]
                    },
                    "footer": {
                        "body": "<p>Riot Games footer text</p>"
                    }
                }
            }
        });
        let mut out = Vec::new();
        collect_body_html(&data, &mut out);
        assert_eq!(out.len(), 1);
        assert!(out[0].contains("Agent balance tweaks"));
    }

    #[test]
    fn collect_body_html_attaches_blade_title_when_body_has_no_heading() {
        let data = serde_json::json!({
            "blades": [
                {
                    "type": "articleRichText",
                    "title": "Ranked Regalia",
                    "body": "<p>Crests update after every split milestone.</p>"
                }
            ]
        });
        let mut out = Vec::new();
        collect_body_html(&data, &mut out);
        assert_eq!(out.len(), 1);
        assert!(out[0].starts_with("<h3>Ranked Regalia</h3>"), "{}", out[0]);
    }
}
