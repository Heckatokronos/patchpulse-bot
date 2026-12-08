pub mod news;

use crate::error::{BotError, Result};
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
            .user_agent("PatchPulseBot/0.3")
            .timeout(Duration::from_secs(15))
            .build()
            .expect("Не удалось создать HTTP клиент для Deadlock");

        Self { http }
    }

    pub(crate) async fn get_text_with_retry(&self, url: &str) -> Result<String> {
        let mut last_err = None;

        for attempt in 0..3u64 {
            match self.http.get(url).send().await {
                Ok(resp) => {
                    let status = resp.status();
                    let body = resp.text().await?;
                    if status.is_success() {
                        return Ok(body);
                    }
                    if (status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error())
                        && attempt < 2
                    {
                        sleep(Duration::from_secs(1 << attempt)).await;
                        continue;
                    }
                    return Err(BotError::Parse(format!("HTTP {status} для {url}: {body}")));
                }
                Err(e) => {
                    last_err = Some(e);
                    if attempt < 2 {
                        sleep(Duration::from_secs(1 << attempt)).await;
                    }
                }
            }
        }

        Err(BotError::Http(last_err.unwrap()))
    }
}

impl Default for DeadlockClient {
    fn default() -> Self {
        Self::new()
    }
}
