use super::RiotClient;
use crate::error::{BotError, Result};
use crate::models::{Game, NewsArticle, NewsCategory};
use serde_json::Value;

impl RiotClient {
    pub async fn fetch_latest_news(&self, limit: usize) -> Result<Vec<NewsArticle>> {
        let url = format!("https://www.leagueoflegends.com/{}/news/", self.news_locale);
        let html = self.get_text_with_retry(&url, false).await?;

        let next_data = parse_next_data(&html)?;
        let mut articles = Vec::new();
        extract_articles(&next_data, &mut articles);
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

            if let Ok((short_desc, full_desc)) = self.fetch_article_summary(&article.url).await {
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
                    (article.description.clone(), article.full_description.clone()),
                );
            }
        }

        Ok(articles)
    }

    async fn fetch_article_summary(&self, article_url: &str) -> Result<(String, String)> {
        let html = self.get_text_with_retry(article_url, false).await?;
        let mut paragraphs = Vec::new();

        if let Ok(next_data) = parse_next_data(&html) {
            collect_body_html(&next_data, &mut paragraphs);
        }

        let combined = paragraphs.join("\n\n");
        let short_clean = clean_html_text(&combined, 900);
        if !short_clean.is_empty() {
            let full_clean = clean_html_text(&combined, 3900);
            return Ok((short_clean, full_clean));
        }

        if let Some(meta) = extract_meta_description(&html) {
            let clean_meta = clean_html_text(&meta, 900);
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

fn extract_articles(val: &Value, out: &mut Vec<NewsArticle>) {
    match val {
        Value::Object(map) => {
            if let (Some(title), Some(rel_url)) = (
                map.get("title").and_then(|v| v.as_str()),
                val.pointer("/action/payload/url").and_then(|v| v.as_str()),
            ) {
                if rel_url.contains("/news/") && !title.is_empty() {
                    let full_url = if rel_url.starts_with("http") {
                        rel_url.to_string()
                    } else {
                        format!("https://www.leagueoflegends.com{rel_url}")
                    };

                    let desc = map
                        .get("description")
                        .and_then(|v| v.as_str())
                        .or_else(|| val.pointer("/description/body").and_then(|v| v.as_str()))
                        .unwrap_or("");

                    if !out.iter().any(|a| a.url == full_url) {
                        let cleaned = clean_html_text(desc, 900);
                        out.push(NewsArticle {
                            game: Game::LeagueOfLegends,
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
            }
            for v in map.values() {
                extract_articles(v, out);
            }
        }
        Value::Array(arr) => {
            for v in arr {
                extract_articles(v, out);
            }
        }
        _ => {}
    }
}

fn is_ui_boilerplate(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.contains("не помните свое имя пользователя")
        || lower.contains("помощи при входе в учетную запись")
        || lower.contains("can't sign in")
        || lower.contains("учетную запись riot")
        || lower.contains("политика конфиденциальности")
        || lower.contains("условия оказания услуг")
}

fn collect_body_html(val: &Value, out: &mut Vec<String>) {
    if out.iter().map(|s| s.len()).sum::<usize>() > 8000 {
        return;
    }
    match val {
        Value::Object(map) => {
            if let Some(body) = map.get("body").and_then(|v| v.as_str()) {
                if (body.contains("<p") || body.contains("<li")) && !is_ui_boilerplate(body) {
                    out.push(body.to_string());
                }
            }
            for v in map.values() {
                collect_body_html(v, out);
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

pub fn clean_html_text(raw: &str, max_chars: usize) -> String {
    let pre = raw
        .replace("<br>", "\n")
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("</p>", "\n\n")
        .replace("</li>", "\n")
        .replace("<li>", "\n• ")
        .replace("&nbsp;", " ")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
        .replace("&#39;", "'");

    let mut stripped = String::with_capacity(pre.len());
    let mut in_tag = false;
    for ch in pre.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => stripped.push(ch),
            _ => {}
        }
    }

    let lines: Vec<String> = stripped
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty() && !is_ui_boilerplate(l))
        .map(|l| {
            if let Some(rest) = l.strip_prefix("• - ") {
                format!("• {rest}")
            } else if let Some(rest) = l.strip_prefix("• – ") {
                format!("• {rest}")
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
