use chrono::{DateTime, Utc};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Game {
    LeagueOfLegends,
    Deadlock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewsCategory {
    PatchNotes,
    DevBlog,
    General,
}

impl NewsCategory {
    pub fn from_title_and_url(title: &str, url: &str) -> Self {
        let t = title.to_lowercase();
        let u = url.to_lowercase();

        if t.contains("обновление")
            || t.contains("патч")
            || t.contains("patch")
            || t.contains("update")
            || u.contains("patch-")
            || u.contains("-notes")
        {
            Self::PatchNotes
        } else if t.contains("новости разработки")
            || t.contains("dev")
            || t.contains("взгляд на")
            || t.contains("состояние игры")
            || u.contains("/dev/")
        {
            Self::DevBlog
        } else {
            Self::General
        }
    }

    pub fn is_major_patch(self) -> bool {
        matches!(self, Self::PatchNotes)
    }

    pub fn is_patch_or_dev(self) -> bool {
        matches!(self, Self::PatchNotes | Self::DevBlog)
    }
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
    pub category: NewsCategory,
    pub url: String,
    pub title: String,
    pub description: String,
    pub image_url: Option<String>,
}
