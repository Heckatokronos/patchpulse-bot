use chrono::{DateTime, Utc};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Game {
    LeagueOfLegends,
    Deadlock,
}

#[derive(Debug, Clone)]
pub enum AlertSeverity {
    Incident,
    Maintenance,
}

#[derive(Debug, Clone)]
pub struct StatusAlert {
    pub unique_key: String,
    pub severity: AlertSeverity,
    pub title: String,
    pub description: String,
    pub status_url: String,
}

#[derive(Debug, Clone)]
pub struct ClashPhaseEvent {
    pub phase_id: i64,
    pub cup_title: String,
    pub registration_time: DateTime<Utc>,
    pub start_time: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct NewsArticle {
    pub game: Game,
    pub url: String,
    pub title: String,
    pub description: String,
    pub image_url: Option<String>,
}
