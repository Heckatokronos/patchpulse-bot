use super::RiotClient;
use crate::error::Result;
use crate::models::ClashPhaseEvent;
use chrono::{DateTime, Utc};
use serde::Deserialize;

#[derive(Deserialize)]
struct ClashTournament {
    #[serde(rename = "nameKey")]
    name_key: String,
    #[serde(rename = "nameKeySecondary")]
    name_key_secondary: String,
    #[serde(default)]
    schedule: Vec<ClashSchedule>,
}

#[derive(Deserialize)]
struct ClashSchedule {
    id: i64,
    #[serde(rename = "registrationTime")]
    registration_time: i64,
    #[serde(rename = "startTime")]
    start_time: i64,
    cancelled: bool,
}

impl RiotClient {
    pub async fn fetch_upcoming_clash(&self) -> Result<Vec<ClashPhaseEvent>> {
        let url = format!(
            "https://{}.api.riotgames.com/lol/clash/v1/tournaments",
            self.platform
        );
        let tournaments: Vec<ClashTournament> = self.get_json(&url).await?;
        let now = Utc::now();
        let mut events = Vec::new();

        for tour in tournaments {
            for phase in tour.schedule {
                if phase.cancelled {
                    continue;
                }
                let Some(start_time) = DateTime::from_timestamp_millis(phase.start_time) else {
                    continue;
                };
                let Some(registration_time) =
                    DateTime::from_timestamp_millis(phase.registration_time)
                else {
                    continue;
                };

                if start_time > now {
                    events.push(ClashPhaseEvent {
                        phase_id: phase.id,
                        cup_title: format!("Clash: {} ({})", tour.name_key, tour.name_key_secondary),
                        registration_time,
                        start_time,
                    });
                }
            }
        }

        events.sort_by_key(|e| e.start_time);
        Ok(events)
    }
}
