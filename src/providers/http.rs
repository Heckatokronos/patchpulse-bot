use crate::config::{APP_USER_AGENT, HTTP_MAX_RETRIES, HTTP_TIMEOUT_SECS};
use crate::error::{BotError, Result};
use crate::models::NewsArticle;
use crate::providers::text::truncate_with_ellipsis;
use reqwest::{Client, StatusCode};
use serde::de::DeserializeOwned;
use std::time::Duration;
use tokio::time::sleep;

#[derive(Clone)]
pub struct SharedHttpClient {
    client: Client,
}

impl SharedHttpClient {
    pub fn new() -> Self {
        let client = Client::builder()
            .user_agent(APP_USER_AGENT)
            .timeout(Duration::from_secs(HTTP_TIMEOUT_SECS))
            .build()
            .expect("Не удалось создать общий HTTP-клиент");

        Self { client }
    }

    pub async fn get_text_with_retry(&self, url: &str) -> Result<String> {
        self.get_text_with_optional_header(url, None, false).await
    }

    pub async fn get_text_with_riot_key(&self, url: &str, api_key: &str) -> Result<String> {
        self.get_text_with_optional_header(url, Some(("X-Riot-Token", api_key)), true)
            .await
    }

    pub async fn get_json_with_riot_key<T: DeserializeOwned>(
        &self,
        url: &str,
        api_key: &str,
    ) -> Result<T> {
        let body = self.get_text_with_riot_key(url, api_key).await?;
        serde_json::from_str::<T>(&body).map_err(|e| {
            BotError::Parse(format!(
                "Ошибка JSON ({e}) для {url}: {}",
                truncate_with_ellipsis(&body, 300)
            ))
        })
    }

    async fn get_text_with_optional_header(
        &self,
        url: &str,
        header: Option<(&str, &str)>,
        treat_auth_as_riot_err: bool,
    ) -> Result<String> {
        let mut last_err = None;

        for attempt in 0..HTTP_MAX_RETRIES {
            let mut req = self.client.get(url);
            if let Some((name, val)) = header {
                req = req.header(name, val);
            }

            match req.send().await {
                Ok(resp) => {
                    let status = resp.status();
                    let body = resp.text().await?;
                    if status.is_success() {
                        return Ok(body);
                    }
                    if treat_auth_as_riot_err
                        && (status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN)
                    {
                        return Err(BotError::RiotUnauthorized {
                            status: status.as_u16(),
                        });
                    }
                    if treat_auth_as_riot_err && status == StatusCode::NOT_FOUND {
                        return Err(BotError::RiotNotFound);
                    }
                    if (status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error())
                        && attempt + 1 < HTTP_MAX_RETRIES
                    {
                        sleep(Duration::from_secs(1 << attempt)).await;
                        continue;
                    }
                    return Err(BotError::Parse(format!(
                        "HTTP {status} для {url}: {}",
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
}

impl Default for SharedHttpClient {
    fn default() -> Self {
        Self::new()
    }
}

pub fn merge_and_limit_articles(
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
