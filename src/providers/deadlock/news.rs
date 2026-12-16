use super::DeadlockClient;
use crate::error::Result;
use crate::models::{Game, NewsArticle};
use crate::providers::http::merge_and_limit_articles;

const DEADLOCK_APP_ID: u32 = 1422450;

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
        let dated_articles = self
            .steam
            .fetch_app_news_dated(Game::Deadlock, DEADLOCK_APP_ID, limit)
            .await?;

        Ok(DeadlockFetchReport {
            articles: merge_and_limit_articles(dated_articles, limit),
            rss_ok: false,
            steam_ok: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::NewsCategory;

    #[test]
    fn merge_and_limit_keeps_newest_steam_item_first() {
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
            (100, make_article("old-1")),
            (200, make_article("old-2")),
            (300, make_article("newest")),
        ];

        let merged = merge_and_limit_articles(items, 2);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].title, "newest");
        assert_eq!(merged[1].title, "old-2");
    }
}
