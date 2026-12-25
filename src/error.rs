use crate::storage::BotLocale;
use thiserror::Error;

#[derive(Error, Debug)]
pub enum BotError {
    #[error("Ошибка HTTP запроса: {0}")]
    Http(#[from] reqwest::Error),

    #[error("Ошибка сериализации JSON: {0}")]
    Json(#[from] serde_json::Error),

    #[error("Ошибка файлового ввода-вывода: {0}")]
    Io(#[from] std::io::Error),

    #[error("Ошибка Discord API: {0}")]
    Discord(#[from] serenity::Error),

    #[error("Ошибка голосового модуля: {0}")]
    Voice(String),

    #[error("Недействительный или истёкший Riot API Key (HTTP {status})")]
    RiotUnauthorized { status: u16 },

    #[error("Данные не найдены в Riot API (HTTP 404)")]
    RiotNotFound,

    #[error("{ru}")]
    Localized { ru: String, en: String },

    #[error("Ошибка парсинга ответа: {0}")]
    Parse(String),
}

impl BotError {
    pub fn localized(ru: impl Into<String>, en: impl Into<String>) -> Self {
        Self::Localized {
            ru: ru.into(),
            en: en.into(),
        }
    }

    pub fn user_message(&self, locale: BotLocale) -> String {
        match locale {
            BotLocale::Ru => self.to_string(),
            BotLocale::En => match self {
                Self::Http(e) => format!("HTTP request failed: {e}"),
                Self::Json(e) => format!("JSON serialization error: {e}"),
                Self::Io(e) => format!("File I/O error: {e}"),
                Self::Discord(e) => format!("Discord API error: {e}"),
                Self::Voice(msg) => format!("Voice module error: {msg}"),
                Self::RiotUnauthorized { status } => {
                    format!("Invalid or expired Riot API Key (HTTP {status})")
                }
                Self::RiotNotFound => "Data not found in Riot API (HTTP 404)".to_string(),
                Self::Localized { en, .. } => en.clone(),
                Self::Parse(msg) => format!("Response parsing error: {msg}"),
            },
        }
    }
}

pub type Result<T> = std::result::Result<T, BotError>;
