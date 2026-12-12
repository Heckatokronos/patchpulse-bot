pub mod news;

use crate::config::{APP_USER_AGENT, HTTP_MAX_RETRIES, HTTP_TIMEOUT_SECS};
use crate::error::{BotError, Result};
use crate::providers::text::truncate_with_ellipsis;
use reqwest::{Client, StatusCode};
use std::time::Duration;
use tokio::time::sleep;

#[derive(Clone)]
pub struct DeadlockClient {
    pub http: Client,
}

impl DeadlockClient {
    pub fn new() -> Self {
        let http = Client::builder()
            .user_agent(APP_USER_AGENT)
            .timeout(Duration::from_secs(HTTP_TIMEOUT_SECS))
            .build()
            .expect("Не удалось создать HTTP клиент для Deadlock");

        Self { http }
    }

    pub(crate) async fn get_text_with_retry(&self, url: &str) -> Result<String> {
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

impl Default for DeadlockClient {
    fn default() -> Self {
        Self::new()
    }
}

