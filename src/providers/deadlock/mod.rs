pub mod news;

use crate::providers::steam::SteamNewsClient;

#[derive(Clone)]
pub struct DeadlockClient {
    pub(crate) steam: SteamNewsClient,
}

impl DeadlockClient {
    pub fn new(steam: SteamNewsClient) -> Self {
        Self { steam }
    }
}
