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

#[derive(Debug, Clone)]
pub struct ClashScheduleEntry {
    pub event: ClashPhaseEvent,
    pub cancelled: bool,
}

impl RiotClient {
    /// Возвращает все будущие фазы Clash, включая отменённые (для синхронизации событий в Discord).
    pub async fn fetch_clash_schedule(&self) -> Result<Vec<ClashScheduleEntry>> {
        let url = format!(
            "https://{}.api.riotgames.com/lol/clash/v1/tournaments",
            self.platform
        );
        let tournaments: Vec<ClashTournament> = self.get_json(&url).await?;
        let now = Utc::now();
        let mut entries = Vec::new();

        for tour in tournaments {
            for phase in tour.schedule {
                let Some(start_time) = DateTime::from_timestamp_millis(phase.start_time) else {
                    continue;
                };
                let Some(registration_time) =
                    DateTime::from_timestamp_millis(phase.registration_time)
                else {
                    continue;
                };

                if start_time > now {
                    entries.push(ClashScheduleEntry {
                        event: ClashPhaseEvent {
                            phase_id: phase.id,
                            cup_title: format!(
                                "Clash: {} ({})",
                                tour.name_key, tour.name_key_secondary
                            ),
                            registration_time,
                            start_time,
                        },
                        cancelled: phase.cancelled,
                    });
                }
            }
        }

        entries.sort_by_key(|e| e.event.start_time);
        Ok(entries)
    }

    pub async fn fetch_upcoming_clash(&self) -> Result<Vec<ClashPhaseEvent>> {
        let entries = self.fetch_clash_schedule().await?;
        Ok(entries
            .into_iter()
            .filter(|e| !e.cancelled)
            .map(|e| e.event)
            .collect())
    }
}
