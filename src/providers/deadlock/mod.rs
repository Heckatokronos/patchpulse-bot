pub mod news;

use reqwest::Client;
use std::time::Duration;

#[derive(Clone)]
pub struct DeadlockClient {
    pub http: Client,
}

impl DeadlockClient {
    pub fn new() -> Self {
        let http = Client::builder()
            .user_agent("PatchPulseBot/0.2")
            .timeout(Duration::from_secs(15))
            .build()
            .expect("Не удалось создать HTTP клиент для Deadlock");

        Self { http }
    }
}

impl Default for DeadlockClient {
    fn default() -> Self {
        Self::new()
    }
}
