use crate::config::{APP_USER_AGENT, HTTP_MAX_RETRIES, HTTP_TIMEOUT_SECS};
use crate::error::{BotError, Result};
use crate::models::NewsArticle;
use crate::providers::text::truncate_with_ellipsis;
use reqwest::{Client, StatusCode};
use serde::de::DeserializeOwned;
use std::time::Duration;
use tokio::time::sleep;

const MAX_HTTP_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
const MAX_RETRY_AFTER_SLEEP_SECS: u64 = 10;
const MAX_RETRY_AFTER_ACCEPT_SECS: u64 = 15;

fn parse_retry_after_secs(resp: &reqwest::Response) -> Option<u64> {
    resp.headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
}

async fn read_body_bounded(mut resp: reqwest::Response, url: &str) -> Result<String> {
    if let Some(len) = resp.content_length()
        && len as usize > MAX_HTTP_RESPONSE_BYTES
    {
        return Err(BotError::Parse(format!(
            "Ответ HTTP для {url} превышает лимит {MAX_HTTP_RESPONSE_BYTES} байт ({len})"
        )));
    }
    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await? {
        if buf.len().saturating_add(chunk.len()) > MAX_HTTP_RESPONSE_BYTES {
            return Err(BotError::Parse(format!(
                "Ответ HTTP для {url} превысил лимит {MAX_HTTP_RESPONSE_BYTES} байт"
            )));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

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
                    let retry_after = parse_retry_after_secs(&resp);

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
                    if status == StatusCode::TOO_MANY_REQUESTS {
                        if let Some(secs) = retry_after
                            && secs > MAX_RETRY_AFTER_ACCEPT_SECS
                        {
                            return Err(BotError::localized(
                                format!(
                                    "Riot/API временно ограничил частоту запросов (повтори через {secs} сек)."
                                ),
                                format!(
                                    "Upstream API rate-limited requests (Retry-After: {secs}s)."
                                ),
                            ));
                        }
                        if attempt + 1 < HTTP_MAX_RETRIES {
                            let wait_secs = retry_after
                                .map(|s| s.clamp(1, MAX_RETRY_AFTER_SLEEP_SECS))
                                .unwrap_or(1 << attempt);
                            sleep(Duration::from_secs(wait_secs)).await;
                            continue;
                        }
                    } else if status.is_server_error() && attempt + 1 < HTTP_MAX_RETRIES {
                        sleep(Duration::from_secs(1 << attempt)).await;
                        continue;
                    }

                    match read_body_bounded(resp, url).await {
                        Ok(body) if status.is_success() => return Ok(body),
                        Ok(body) => {
                            return Err(BotError::Parse(format!(
                                "HTTP {status} для {url}: {}",
                                truncate_with_ellipsis(&body, 300)
                            )));
                        }
                        Err(BotError::Http(e)) => {
                            last_err = Some(e);
                            if attempt + 1 < HTTP_MAX_RETRIES {
                                sleep(Duration::from_secs(1 << attempt)).await;
                                continue;
                            }
                        }
                        Err(e) => return Err(e),
                    }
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
