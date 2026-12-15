pub mod news;

use crate::providers::http::SharedHttpClient;
use crate::providers::steam::SteamNewsClient;

#[derive(Clone)]
pub struct DeadlockClient {
    pub(crate) http: SharedHttpClient,
    pub(crate) steam: SteamNewsClient,
}

impl DeadlockClient {
    pub fn new(http: SharedHttpClient, steam: SteamNewsClient) -> Self {
        Self { http, steam }
    }
}
