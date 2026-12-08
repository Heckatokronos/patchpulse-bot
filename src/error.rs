use thiserror::Error;

#[derive(Debug, Error)]
pub enum BotError {
    #[error("Ошибка HTTP-запроса: {0}")]
    Http(#[from] reqwest::Error),

    #[error("Ошибка Discord API: {0}")]
    Discord(#[from] serenity::Error),

    #[error("Ошибка ввода-вывода: {0}")]
    Io(#[from] std::io::Error),

    #[error("Ошибка парсинга JSON: {0}")]
    Json(#[from] serde_json::Error),

    #[error("Riot API вернул HTTP {status}: {context}")]
    RiotApi { status: u16, context: String },

    #[error("Ошибка парсинга страницы: {0}")]
    Parse(String),
}

pub type Result<T> = std::result::Result<T, BotError>;
