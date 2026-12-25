use super::RiotClient;
use crate::error::{BotError, Result};
use crate::storage::BotLocale;
use chrono::Utc;
use serde::Deserialize;
use std::collections::HashMap;
use tokio::task::JoinSet;
use tracing::warn;

const MAX_RECENT_MATCHES_FETCH: usize = 6;
const MAX_MATCH_CACHE_ENTRIES: usize = 240;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, poise::ChoiceParameter)]
pub enum LolRegion {
    #[name = "RU (Russia)"]
    Ru,
    #[name = "EUW (Europe West)"]
    Euw1,
    #[name = "EUNE (Europe Nordic & East)"]
    Eun1,
    #[name = "NA (North America)"]
    Na1,
    #[name = "KR (Korea)"]
    Kr,
    #[name = "TR (Turkey)"]
    Tr1,
    #[name = "BR (Brazil)"]
    Br1,
    #[name = "JP (Japan)"]
    Jp1,
    #[name = "OCE (Oceania)"]
    Oc1,
    #[name = "LAN (Latin America North)"]
    La1,
    #[name = "LAS (Latin America South)"]
    La2,
    #[name = "SG (Singapore / SEA)"]
    Sg2,
    #[name = "TW (Taiwan)"]
    Tw2,
    #[name = "VN (Vietnam)"]
    Vn2,
    #[name = "ME (Middle East)"]
    Me1,
}

impl LolRegion {
    pub const fn platform_code(self) -> &'static str {
        match self {
            Self::Ru => "ru",
            Self::Euw1 => "euw1",
            Self::Eun1 => "eun1",
            Self::Na1 => "na1",
            Self::Kr => "kr",
            Self::Tr1 => "tr1",
            Self::Br1 => "br1",
            Self::Jp1 => "jp1",
            Self::Oc1 => "oc1",
            Self::La1 => "la1",
            Self::La2 => "la2",
            Self::Sg2 => "sg2",
            Self::Tw2 => "tw2",
            Self::Vn2 => "vn2",
            Self::Me1 => "me1",
        }
    }

    pub const fn display_code(self) -> &'static str {
        match self {
            Self::Ru => "RU",
            Self::Euw1 => "EUW",
            Self::Eun1 => "EUNE",
            Self::Na1 => "NA",
            Self::Kr => "KR",
            Self::Tr1 => "TR",
            Self::Br1 => "BR",
            Self::Jp1 => "JP",
            Self::Oc1 => "OCE",
            Self::La1 => "LAN",
            Self::La2 => "LAS",
            Self::Sg2 => "SG",
            Self::Tw2 => "TW",
            Self::Vn2 => "VN",
            Self::Me1 => "ME",
        }
    }

    /// Региональный кластер для Riot `account-v1` (только americas / asia / europe).
    pub const fn account_cluster(self) -> &'static str {
        match self {
            Self::Ru | Self::Euw1 | Self::Eun1 | Self::Tr1 | Self::Me1 => "europe",
            Self::Na1 | Self::Br1 | Self::La1 | Self::La2 => "americas",
            Self::Kr | Self::Jp1 | Self::Oc1 | Self::Sg2 | Self::Tw2 | Self::Vn2 => "asia",
        }
    }

    /// Региональный кластер для Riot `match-v5` (americas / asia / europe / sea).
    pub const fn match_cluster(self) -> &'static str {
        match self {
            Self::Ru | Self::Euw1 | Self::Eun1 | Self::Tr1 | Self::Me1 => "europe",
            Self::Na1 | Self::Br1 | Self::La1 | Self::La2 => "americas",
            Self::Kr | Self::Jp1 => "asia",
            Self::Oc1 | Self::Sg2 | Self::Tw2 | Self::Vn2 => "sea",
        }
    }

    /// Короткий код сервера для внешних трекеров (League of Graphs и др.).
    pub const fn tracker_region(self) -> &'static str {
        match self {
            Self::Ru => "ru",
            Self::Euw1 => "euw",
            Self::Eun1 => "eune",
            Self::Na1 => "na",
            Self::Kr => "kr",
            Self::Tr1 => "tr",
            Self::Br1 => "br",
            Self::Jp1 => "jp",
            Self::Oc1 => "oce",
            Self::La1 => "lan",
            Self::La2 => "las",
            Self::Sg2 => "sg",
            Self::Tw2 => "tw",
            Self::Vn2 => "vn",
            Self::Me1 => "me",
        }
    }

    pub fn from_code(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ru" => Some(Self::Ru),
            "euw" | "euw1" => Some(Self::Euw1),
            "eune" | "eun" | "eun1" => Some(Self::Eun1),
            "na" | "na1" => Some(Self::Na1),
            "kr" => Some(Self::Kr),
            "tr" | "tr1" => Some(Self::Tr1),
            "br" | "br1" => Some(Self::Br1),
            "jp" | "jp1" => Some(Self::Jp1),
            "oce" | "oc" | "oc1" => Some(Self::Oc1),
            "lan" | "la1" => Some(Self::La1),
            "las" | "la2" => Some(Self::La2),
            "sg" | "sg2" | "sea" => Some(Self::Sg2),
            "tw" | "tw2" => Some(Self::Tw2),
            "vn" | "vn2" => Some(Self::Vn2),
            "me" | "me1" => Some(Self::Me1),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RankedEntry {
    pub tier: String,
    pub division: String,
    pub lp: i32,
    pub wins: i32,
    pub losses: i32,
    pub hot_streak: bool,
}

impl RankedEntry {
    pub fn total_games(&self) -> i32 {
        self.wins.saturating_add(self.losses)
    }

    pub fn winrate_pct(&self) -> u32 {
        let total = self.total_games();
        if total <= 0 {
            return 0;
        }
        ((self.wins as f64 * 100.0) / total as f64).round() as u32
    }

    pub fn tier_weight(&self) -> u8 {
        match self.tier.to_ascii_uppercase().as_str() {
            "IRON" => 1,
            "BRONZE" => 2,
            "SILVER" => 3,
            "GOLD" => 4,
            "PLATINUM" => 5,
            "EMERALD" => 6,
            "DIAMOND" => 7,
            "MASTER" => 8,
            "GRANDMASTER" => 9,
            "CHALLENGER" => 10,
            _ => 0,
        }
    }

    pub fn accent_color(&self) -> u32 {
        tier_accent_color(&self.tier)
    }

    pub fn tier_emoji(&self) -> &'static str {
        tier_emoji(&self.tier)
    }

    pub fn format_rank(&self, locale: BotLocale) -> String {
        let tier_upper = self.tier.to_ascii_uppercase();
        let tier_name = localized_tier_name(&tier_upper, locale);
        let is_apex = matches!(tier_upper.as_str(), "MASTER" | "GRANDMASTER" | "CHALLENGER");
        if is_apex || self.division.trim().is_empty() {
            tier_name.to_string()
        } else {
            format!("{tier_name} {}", self.division)
        }
    }
}

#[derive(Debug, Clone)]
pub struct TopChampionMastery {
    pub champion_id: i32,
    pub name: String,
    pub level: i32,
    pub points: i64,
    pub last_play_unix: Option<i64>,
    pub icon_url: Option<String>,
    pub splash_url: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ChallengeSummary {
    pub level: String,
    pub current: i64,
}

/// Лёгкий неизменяемый снимок матча `match-v5` для RAM-кэша.
#[derive(Debug, Clone)]
pub(crate) struct CachedParticipant {
    puuid: String,
    team_id: i32,
    player_subteam_id: i32,
    champion_id: i32,
    champion_name: String,
    kills: i32,
    deaths: i32,
    assists: i32,
    win: bool,
    remake: bool,
    cs: i32,
    damage_to_champs: i32,
    vision_score: i32,
    position: String,
}

#[derive(Debug, Clone)]
pub(crate) struct CachedMatch {
    queue_id: i32,
    duration_secs: i64,
    end_unix: i64,
    participants: Vec<CachedParticipant>,
}

#[derive(Debug, Clone)]
pub struct RecentMatch {
    pub queue_id: i32,
    pub queue_label: String,
    pub champion_id: i32,
    pub champion_name: String,
    pub champion_icon_url: Option<String>,
    pub win: bool,
    pub remake: bool,
    pub kills: i32,
    pub deaths: i32,
    pub assists: i32,
    pub cs: i32,
    pub cs_per_min: f64,
    pub dpm: i32,
    pub kp_pct: u32,
    pub vision_score: i32,
    pub position: String,
    pub duration_secs: i64,
    pub end_unix: i64,
}

impl RecentMatch {
    pub fn kda_ratio(&self) -> f64 {
        let num = (self.kills + self.assists) as f64;
        if self.deaths <= 0 {
            num
        } else {
            num / self.deaths as f64
        }
    }
}

/// Агрегированная форма игрока за последние матчи в стиле DPM.lol (DPM, KDA, CS/м, KP%, роль).
#[derive(Debug, Clone)]
pub struct RecentFormStats {
    pub games: u32,
    pub wins: u32,
    pub losses: u32,
    pub winrate_pct: u32,
    pub avg_kills: f64,
    pub avg_deaths: f64,
    pub avg_assists: f64,
    pub kda_ratio: f64,
    pub avg_dpm: i32,
    pub avg_cs_per_min: f64,
    pub avg_kp_pct: u32,
    pub avg_vision: f64,
    pub main_role: Option<String>,
}

#[derive(Debug, Clone)]
pub struct LolProfile {
    pub game_name: String,
    pub tag_line: String,
    pub region: LolRegion,
    pub summoner_level: u64,
    pub profile_icon_url: Option<String>,
    pub solo_rank: Option<RankedEntry>,
    pub flex_rank: Option<RankedEntry>,
    pub total_mastery_score: Option<i32>,
    pub top_champions: Vec<TopChampionMastery>,
    pub challenges: Option<ChallengeSummary>,
    pub recent_form: Option<RecentFormStats>,
    pub recent_matches: Vec<RecentMatch>,
    pub dpm_url: String,
    pub log_url: String,
    pub fetched_at_unix: i64,
}

impl LolProfile {
    pub fn accent_color(&self) -> u32 {
        let best = match (&self.solo_rank, &self.flex_rank) {
            (Some(s), Some(f)) => {
                if s.tier_weight() >= f.tier_weight() {
                    Some(s)
                } else {
                    Some(f)
                }
            }
            (Some(s), None) => Some(s),
            (None, Some(f)) => Some(f),
            (None, None) => None,
        };
        best.map(RankedEntry::accent_color).unwrap_or(0x0AC8B9)
    }

    pub fn main_splash_url(&self) -> Option<&str> {
        self.top_champions
            .first()
            .and_then(|c| c.splash_url.as_deref())
    }
}

pub fn tier_accent_color(tier: &str) -> u32 {
    match tier.to_ascii_uppercase().as_str() {
        "IRON" => 0x6B6B6B,
        "BRONZE" => 0xA86A3D,
        "SILVER" => 0x8FA4B8,
        "GOLD" => 0xE5B84B,
        "PLATINUM" => 0x25B5A4,
        "EMERALD" => 0x10B981,
        "DIAMOND" => 0x5B9BFF,
        "MASTER" => 0xB86BFF,
        "GRANDMASTER" => 0xEF4444,
        "CHALLENGER" => 0xFACC15,
        _ => 0x0AC8B9,
    }
}

pub fn tier_emoji(tier: &str) -> &'static str {
    match tier.to_ascii_uppercase().as_str() {
        "IRON" => "⚙️",
        "BRONZE" => "🥉",
        "SILVER" => "🥈",
        "GOLD" => "🥇",
        "PLATINUM" => "💠",
        "EMERALD" => "💚",
        "DIAMOND" => "💎",
        "MASTER" => "🔮",
        "GRANDMASTER" => "🔥",
        "CHALLENGER" => "👑",
        _ => "🎮",
    }
}

pub fn localized_tier_name(tier: &str, locale: BotLocale) -> &'static str {
    match (locale, tier.to_ascii_uppercase().as_str()) {
        (BotLocale::Ru, "IRON") => "Железо",
        (BotLocale::Ru, "BRONZE") => "Бронза",
        (BotLocale::Ru, "SILVER") => "Серебро",
        (BotLocale::Ru, "GOLD") => "Золото",
        (BotLocale::Ru, "PLATINUM") => "Платина",
        (BotLocale::Ru, "EMERALD") => "Изумруд",
        (BotLocale::Ru, "DIAMOND") => "Алмаз",
        (BotLocale::Ru, "MASTER") => "Мастер",
        (BotLocale::Ru, "GRANDMASTER") => "Грандмастер",
        (BotLocale::Ru, "CHALLENGER") => "Претендент",
        (BotLocale::En, "IRON") => "Iron",
        (BotLocale::En, "BRONZE") => "Bronze",
        (BotLocale::En, "SILVER") => "Silver",
        (BotLocale::En, "GOLD") => "Gold",
        (BotLocale::En, "PLATINUM") => "Platinum",
        (BotLocale::En, "EMERALD") => "Emerald",
        (BotLocale::En, "DIAMOND") => "Diamond",
        (BotLocale::En, "MASTER") => "Master",
        (BotLocale::En, "GRANDMASTER") => "Grandmaster",
        (BotLocale::En, "CHALLENGER") => "Challenger",
        (BotLocale::Ru, _) => "Без ранга",
        (BotLocale::En, _) => "Unranked",
    }
}

pub fn localized_queue_name(queue_id: i32, locale: BotLocale) -> &'static str {
    match (locale, queue_id) {
        (_, 420) => "Solo / Duo",
        (BotLocale::Ru, 440) => "Flex 5×5",
        (BotLocale::En, 440) => "Flex 5v5",
        (_, 450) => "ARAM",
        (_, 700) => "Clash",
        (BotLocale::Ru, 400) => "Драфт",
        (BotLocale::En, 400) => "Normal Draft",
        (BotLocale::Ru, 480 | 490) => "Быстрая игра",
        (BotLocale::En, 480 | 490) => "Swiftplay",
        (BotLocale::Ru, 1700 | 1710) => "Арена",
        (BotLocale::En, 1700 | 1710) => "Arena",
        (_, 900 | 1900) => "URF",
        (BotLocale::Ru, _) => "Обычная",
        (BotLocale::En, _) => "Normal",
    }
}

pub fn localized_role_name(pos: &str, locale: BotLocale) -> Option<&'static str> {
    match (locale, pos.trim().to_ascii_uppercase().as_str()) {
        (BotLocale::Ru, "TOP") => Some("🛡️ Топ"),
        (BotLocale::En, "TOP") => Some("🛡️ Top"),
        (BotLocale::Ru, "JUNGLE") => Some("🌲 Лес"),
        (BotLocale::En, "JUNGLE") => Some("🌲 Jungle"),
        (BotLocale::Ru, "MIDDLE") => Some("⚡ Мид"),
        (BotLocale::En, "MIDDLE") => Some("⚡ Mid"),
        (BotLocale::Ru, "BOTTOM") => Some("🏹 Бот"),
        (BotLocale::En, "BOTTOM") => Some("🏹 Bot"),
        (BotLocale::Ru, "UTILITY") => Some("✨ Саппорт"),
        (BotLocale::En, "UTILITY") => Some("✨ Support"),
        _ => None,
    }
}

/// Разбирает Riot ID вида `Name#TAG` с проверкой допустимых символов и длины.
pub fn parse_riot_id(raw: &str) -> Result<(String, String)> {
    let trimmed = raw.trim();
    let Some((name_raw, tag_raw)) = trimmed.split_once('#') else {
        return Err(BotError::Localized {
            ru: "Укажи Riot ID в формате `Ник#Тег` (например, `lolmak#noFF`).".into(),
            en: "Please provide a Riot ID in `Name#TAG` format (for example, `lolmak#noFF`)."
                .into(),
        });
    };

    let game_name = name_raw.trim();
    let tag_line = tag_raw.trim();

    let name_len = game_name.chars().count();
    let tag_len = tag_line.chars().count();

    if !(1..=32).contains(&name_len)
        || !(1..=10).contains(&tag_len)
        || game_name.chars().any(|c| c.is_control() || c == '#')
        || !tag_line
            .chars()
            .all(|c| c.is_alphanumeric() && !c.is_control())
    {
        return Err(BotError::Localized {
            ru: "Некорректный Riot ID. Формат: `Ник#Тег` (тег — только буквы и цифры, до 10 символов).".into(),
            en: "Invalid Riot ID. Expected `Name#TAG` (tag must be 1–10 alphanumeric characters)."
                .into(),
        });
    }

    Ok((game_name.to_string(), tag_line.to_string()))
}

/// RFC 3986 percent-encoding для безопасной подстановки сегмента URL (пробелы, кириллица, спецсимволы).
pub fn percent_encode_path_segment(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        let unreserved = byte.is_ascii_alphanumeric() || matches!(*byte, b'-' | b'_' | b'.' | b'~');
        if unreserved {
            out.push(*byte as char);
        } else {
            out.push_str(&format!("%{:02X}", byte));
        }
    }
    out
}

pub fn build_dpm_url(game_name: &str, tag_line: &str) -> String {
    format!(
        "https://dpm.lol/{}-{}",
        percent_encode_path_segment(game_name),
        percent_encode_path_segment(tag_line),
    )
}

pub fn build_log_url(region: LolRegion, game_name: &str, tag_line: &str) -> String {
    format!(
        "https://www.leagueofgraphs.com/summoner/{}/{}-{}",
        region.tracker_region(),
        percent_encode_path_segment(game_name),
        percent_encode_path_segment(tag_line),
    )
}

fn aggregate_recent_form(matches: &[RecentMatch]) -> Option<RecentFormStats> {
    let valid: Vec<&RecentMatch> = matches.iter().filter(|m| !m.remake).collect();
    if valid.is_empty() {
        return None;
    }

    let games = valid.len() as u32;
    let wins = valid.iter().filter(|m| m.win).count() as u32;
    let losses = games.saturating_sub(wins);
    let winrate_pct = ((wins as f64 * 100.0) / games as f64).round() as u32;

    let sum_k: i32 = valid.iter().map(|m| m.kills).sum();
    let sum_d: i32 = valid.iter().map(|m| m.deaths).sum();
    let sum_a: i32 = valid.iter().map(|m| m.assists).sum();
    let avg_kills = sum_k as f64 / games as f64;
    let avg_deaths = sum_d as f64 / games as f64;
    let avg_assists = sum_a as f64 / games as f64;
    let kda_ratio = if sum_d <= 0 {
        (sum_k + sum_a) as f64
    } else {
        (sum_k + sum_a) as f64 / sum_d as f64
    };

    let avg_dpm = (valid.iter().map(|m| m.dpm as f64).sum::<f64>() / games as f64).round() as i32;
    let avg_cs_per_min = valid.iter().map(|m| m.cs_per_min).sum::<f64>() / games as f64;
    let avg_kp_pct =
        (valid.iter().map(|m| m.kp_pct as f64).sum::<f64>() / games as f64).round() as u32;
    let avg_vision = valid.iter().map(|m| m.vision_score as f64).sum::<f64>() / games as f64;

    let mut role_counts: HashMap<&str, usize> = HashMap::new();
    for m in &valid {
        let pos = m.position.trim();
        if matches!(pos, "TOP" | "JUNGLE" | "MIDDLE" | "BOTTOM" | "UTILITY") {
            *role_counts.entry(pos).or_insert(0) += 1;
        }
    }
    let main_role = role_counts
        .into_iter()
        .max_by(|(role_a, count_a), (role_b, count_b)| {
            count_a.cmp(count_b).then_with(|| role_b.cmp(role_a))
        })
        .map(|(role, _)| role.to_string());

    Some(RecentFormStats {
        games,
        wins,
        losses,
        winrate_pct,
        avg_kills,
        avg_deaths,
        avg_assists,
        kda_ratio,
        avg_dpm,
        avg_cs_per_min,
        avg_kp_pct,
        avg_vision,
        main_role,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountDto {
    puuid: String,
    #[serde(default)]
    game_name: Option<String>,
    #[serde(default)]
    tag_line: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SummonerDto {
    #[serde(default)]
    profile_icon_id: i32,
    #[serde(default)]
    summoner_level: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LeagueEntryDto {
    queue_type: String,
    #[serde(default)]
    tier: String,
    #[serde(default)]
    rank: String,
    #[serde(default)]
    league_points: i32,
    #[serde(default)]
    wins: i32,
    #[serde(default)]
    losses: i32,
    #[serde(default)]
    hot_streak: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChampionMasteryDto {
    champion_id: i32,
    #[serde(default)]
    champion_level: i32,
    #[serde(default)]
    champion_points: i64,
    #[serde(default)]
    last_play_time: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlayerChallengesDto {
    #[serde(default)]
    total_points: Option<ChallengePointsDto>,
}

#[derive(Deserialize)]
struct ChallengePointsDto {
    #[serde(default)]
    level: String,
    #[serde(default)]
    current: i64,
}

#[derive(Deserialize)]
struct MatchDto {
    info: MatchInfoDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MatchInfoDto {
    #[serde(default)]
    queue_id: i32,
    #[serde(default)]
    game_duration: i64,
    #[serde(default)]
    game_end_timestamp: i64,
    #[serde(default)]
    game_creation: i64,
    #[serde(default)]
    participants: Vec<MatchParticipantDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MatchParticipantDto {
    #[serde(default)]
    puuid: String,
    #[serde(default)]
    team_id: i32,
    #[serde(default)]
    player_subteam_id: i32,
    #[serde(default)]
    champion_id: i32,
    #[serde(default)]
    champion_name: String,
    #[serde(default)]
    kills: i32,
    #[serde(default)]
    deaths: i32,
    #[serde(default)]
    assists: i32,
    #[serde(default)]
    win: bool,
    #[serde(default)]
    game_ended_in_early_surrender: bool,
    #[serde(default)]
    total_minions_killed: i32,
    #[serde(default)]
    neutral_minions_killed: i32,
    #[serde(default)]
    total_damage_dealt_to_champions: i32,
    #[serde(default)]
    vision_score: i32,
    #[serde(default)]
    team_position: String,
    #[serde(default)]
    individual_position: String,
}

impl From<MatchDto> for CachedMatch {
    fn from(dto: MatchDto) -> Self {
        let info = dto.info;
        // В старых патчах Riot gameDuration мог быть в миллисекундах, если gameEndTimestamp == 0
        let duration_secs = if info.game_end_timestamp == 0 && info.game_duration > 10_000 {
            info.game_duration / 1000
        } else {
            info.game_duration
        };
        let end_unix = if info.game_end_timestamp > 0 {
            info.game_end_timestamp / 1000
        } else if info.game_creation > 0 {
            (info.game_creation / 1000) + duration_secs
        } else {
            Utc::now().timestamp()
        };

        let participants = info
            .participants
            .into_iter()
            .map(|p| {
                let pos = if !p.team_position.trim().is_empty()
                    && p.team_position != "Invalid"
                    && p.team_position != "NONE"
                {
                    p.team_position
                } else if !p.individual_position.trim().is_empty()
                    && p.individual_position != "Invalid"
                    && p.individual_position != "NONE"
                {
                    p.individual_position
                } else {
                    String::new()
                };
                CachedParticipant {
                    puuid: p.puuid,
                    team_id: p.team_id,
                    player_subteam_id: p.player_subteam_id,
                    champion_id: p.champion_id,
                    champion_name: p.champion_name,
                    kills: p.kills,
                    deaths: p.deaths,
                    assists: p.assists,
                    win: p.win,
                    // Riot выставляет gameEndedInEarlySurrender=true и на /ff на 15-й минуте,
                    // поэтому ремейком считаем только ранние сдачи до 5 минут (или матчи < 4 мин).
                    remake: (p.game_ended_in_early_surrender && duration_secs < 300)
                        || duration_secs < 240,
                    cs: p
                        .total_minions_killed
                        .saturating_add(p.neutral_minions_killed),
                    damage_to_champs: p.total_damage_dealt_to_champions,
                    vision_score: p.vision_score,
                    position: pos,
                }
            })
            .collect();

        Self {
            queue_id: info.queue_id,
            duration_secs,
            end_unix,
            participants,
        }
    }
}

impl RiotClient {
    pub fn default_region(&self) -> LolRegion {
        LolRegion::from_code(&self.platform).unwrap_or(LolRegion::Ru)
    }

    async fn fetch_cached_matches(
        &self,
        match_cluster: &str,
        match_ids: &[String],
    ) -> Vec<CachedMatch> {
        let mut by_id: HashMap<String, CachedMatch> = HashMap::with_capacity(match_ids.len());
        let mut missing = Vec::new();

        {
            let guard = self.match_cache.read().await;
            for id in match_ids {
                if let Some(m) = guard.get(id) {
                    by_id.insert(id.clone(), m.clone());
                } else {
                    missing.push(id.clone());
                }
            }
        }

        if !missing.is_empty() {
            let mut set = JoinSet::new();
            for id in missing {
                let client = self.clone();
                let url = format!(
                    "https://{match_cluster}.api.riotgames.com/lol/match/v5/matches/{}",
                    percent_encode_path_segment(&id)
                );
                set.spawn(async move {
                    let res = client.get_json::<MatchDto>(&url).await;
                    (id, res)
                });
            }

            let mut newly_fetched = Vec::new();
            while let Some(joined) = set.join_next().await {
                match joined {
                    Ok((id, Ok(dto))) => {
                        let cached = CachedMatch::from(dto);
                        by_id.insert(id.clone(), cached.clone());
                        newly_fetched.push((id, cached));
                    }
                    Ok((id, Err(e))) => {
                        warn!("Не удалось загрузить матч LoL {id}: {e}");
                    }
                    Err(e) => {
                        warn!("Задача загрузки матча LoL завершилась с ошибкой: {e}");
                    }
                }
            }

            if !newly_fetched.is_empty() {
                let mut guard = self.match_cache.write().await;
                if guard.len() + newly_fetched.len() > MAX_MATCH_CACHE_ENTRIES {
                    // Оставляем свежую половину кэша по времени окончания матча
                    let mut by_end: Vec<(String, i64)> =
                        guard.iter().map(|(k, v)| (k.clone(), v.end_unix)).collect();
                    by_end.sort_by_key(|&(_, ts)| ts);
                    let drop_count = (guard.len() / 2).max(newly_fetched.len());
                    for (old_id, _) in by_end.into_iter().take(drop_count) {
                        guard.remove(&old_id);
                    }
                }
                for (id, m) in newly_fetched {
                    guard.insert(id, m);
                }
            }
        }

        // Сохраняем исходный порядок (от самых свежих к более старым)
        match_ids.iter().filter_map(|id| by_id.remove(id)).collect()
    }

    pub async fn fetch_lol_profile(
        &self,
        game_name: &str,
        tag_line: &str,
        region: LolRegion,
        locale: BotLocale,
    ) -> Result<LolProfile> {
        let key = (
            region,
            game_name.trim().to_lowercase(),
            tag_line.trim().to_lowercase(),
            locale,
        );
        if let Some(cached) = self.profile_cache.read().await.get(&key) {
            return Ok(cached);
        }
        self.fetch_lol_profile_fresh(game_name, tag_line, region, locale)
            .await
    }

    pub async fn fetch_lol_profile_fresh(
        &self,
        game_name: &str,
        tag_line: &str,
        region: LolRegion,
        locale: BotLocale,
    ) -> Result<LolProfile> {
        let mut by_locale = self
            .fetch_lol_profile_for_locales(game_name, tag_line, region, &[locale])
            .await?;
        let profile = by_locale.remove(&locale).ok_or_else(|| {
            BotError::Parse("Пустой результат загрузки профиля League of Legends".into())
        })?;
        let req_key = (
            region,
            game_name.trim().to_lowercase(),
            tag_line.trim().to_lowercase(),
            locale,
        );
        let resolved_key = (
            region,
            profile.game_name.to_lowercase(),
            profile.tag_line.to_lowercase(),
            locale,
        );
        let mut cache = self.profile_cache.write().await;
        cache.insert(req_key, profile.clone());
        cache.insert(resolved_key, profile.clone());
        Ok(profile)
    }

    /// Делает один набор запросов к Riot API (`account-v1`, `summoner-v4`, `league-v4`,
    /// `champion-mastery-v4`, `challenges-v1`, `match-v5`) и маппит имена чемпионов для локалей.
    pub async fn fetch_lol_profile_for_locales(
        &self,
        game_name: &str,
        tag_line: &str,
        region: LolRegion,
        locales: &[BotLocale],
    ) -> Result<HashMap<BotLocale, LolProfile>> {
        let cluster = region.account_cluster();
        let match_cluster = region.match_cluster();
        let platform = region.platform_code();
        let enc_name = percent_encode_path_segment(game_name);
        let enc_tag = percent_encode_path_segment(tag_line);

        let account_url = format!(
            "https://{cluster}.api.riotgames.com/riot/account/v1/accounts/by-riot-id/{enc_name}/{enc_tag}"
        );
        let account: AccountDto = match self.get_json(&account_url).await {
            Ok(acc) => acc,
            Err(BotError::RiotNotFound) => {
                return Err(BotError::Localized {
                    ru: format!("Аккаунт Riot `{game_name}#{tag_line}` не найден."),
                    en: format!("Riot account `{game_name}#{tag_line}` was not found."),
                });
            }
            Err(e) => return Err(e),
        };

        let resolved_name = account
            .game_name
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| game_name.to_string());
        let resolved_tag = account
            .tag_line
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| tag_line.to_string());

        let enc_puuid = percent_encode_path_segment(&account.puuid);
        let summoner_url = format!(
            "https://{platform}.api.riotgames.com/lol/summoner/v4/summoners/by-puuid/{enc_puuid}"
        );
        let league_url = format!(
            "https://{platform}.api.riotgames.com/lol/league/v4/entries/by-puuid/{enc_puuid}"
        );
        let mastery_url = format!(
            "https://{platform}.api.riotgames.com/lol/champion-mastery/v4/champion-masteries/by-puuid/{enc_puuid}/top?count=4"
        );
        let score_url = format!(
            "https://{platform}.api.riotgames.com/lol/champion-mastery/v4/scores/by-puuid/{enc_puuid}"
        );
        let challenges_url = format!(
            "https://{platform}.api.riotgames.com/lol/challenges/v1/player-data/{enc_puuid}"
        );
        let match_ids_url = format!(
            "https://{match_cluster}.api.riotgames.com/lol/match/v5/matches/by-puuid/{enc_puuid}/ids?start=0&count={MAX_RECENT_MATCHES_FETCH}"
        );

        let (summoner_res, league_res, mastery_res, score_res, challenges_res, match_ids_res) = tokio::join!(
            self.get_json::<SummonerDto>(&summoner_url),
            self.get_json::<Vec<LeagueEntryDto>>(&league_url),
            self.get_json::<Vec<ChampionMasteryDto>>(&mastery_url),
            self.get_json::<i32>(&score_url),
            self.get_json::<PlayerChallengesDto>(&challenges_url),
            self.get_json::<Vec<String>>(&match_ids_url),
        );

        let summoner = match summoner_res {
            Ok(s) => s,
            Err(BotError::RiotNotFound) => {
                let srv = region.display_code();
                return Err(BotError::Localized {
                    ru: format!(
                        "Профиль League of Legends для `{resolved_name}#{resolved_tag}` не найден на сервере **{srv}**. Попробуй выбрать другой регион."
                    ),
                    en: format!(
                        "No League of Legends profile for `{resolved_name}#{resolved_tag}` was found on **{srv}**. Try selecting another region."
                    ),
                });
            }
            Err(e) => return Err(e),
        };

        let match_ids = match match_ids_res {
            Ok(ids) => ids,
            Err(BotError::RiotNotFound) => Vec::new(),
            Err(e) => {
                warn!(
                    "Не удалось загрузить список матчей LoL для {resolved_name}#{resolved_tag}: {e}"
                );
                Vec::new()
            }
        };
        let cached_matches = self.fetch_cached_matches(match_cluster, &match_ids).await;

        let entries = match league_res {
            Ok(v) => v,
            Err(BotError::RiotNotFound) => Vec::new(),
            Err(e) => {
                warn!("Не удалось загрузить ранги LoL для {resolved_name}#{resolved_tag}: {e}");
                Vec::new()
            }
        };

        let mut solo_rank = None;
        let mut flex_rank = None;
        for entry in entries {
            let parsed = RankedEntry {
                tier: entry.tier,
                division: entry.rank,
                lp: entry.league_points,
                wins: entry.wins,
                losses: entry.losses,
                hot_streak: entry.hot_streak,
            };
            match entry.queue_type.as_str() {
                "RANKED_SOLO_5x5" => solo_rank = Some(parsed),
                "RANKED_FLEX_SR" => flex_rank = Some(parsed),
                _ => {}
            }
        }

        let raw_masteries = match mastery_res {
            Ok(v) => v,
            Err(BotError::RiotNotFound) => Vec::new(),
            Err(e) => {
                warn!(
                    "Не удалось загрузить мастерство LoL для {resolved_name}#{resolved_tag}: {e}"
                );
                Vec::new()
            }
        };

        let total_mastery_score = match score_res {
            Ok(score) if score > 0 => Some(score),
            Ok(_) | Err(BotError::RiotNotFound) => None,
            Err(e) => {
                warn!(
                    "Не удалось загрузить общий счёт мастерства LoL для {resolved_name}#{resolved_tag}: {e}"
                );
                None
            }
        };

        let challenges = match challenges_res {
            Ok(dto) => dto.total_points.and_then(|tp| {
                let lvl = tp.level.trim().to_ascii_uppercase();
                if tp.current <= 0 || lvl.is_empty() || lvl == "NONE" {
                    None
                } else {
                    Some(ChallengeSummary {
                        level: lvl,
                        current: tp.current,
                    })
                }
            }),
            Err(BotError::RiotNotFound) => None,
            Err(e) => {
                warn!("Не удалось загрузить испытания LoL для {resolved_name}#{resolved_tag}: {e}");
                None
            }
        };

        let dpm_url = build_dpm_url(&resolved_name, &resolved_tag);
        let log_url = build_log_url(region, &resolved_name, &resolved_tag);
        let fetched_at_unix = Utc::now().timestamp();
        let mut out = HashMap::with_capacity(locales.len());

        for &locale in locales {
            let catalog = self.load_ddragon_catalog(locale).await;
            let dd_ver = (!catalog.version.is_empty()).then_some(catalog.version.as_str());
            let profile_icon_url = dd_ver.map(|ver| {
                format!(
                    "https://ddragon.leagueoflegends.com/cdn/{ver}/img/profileicon/{}.png",
                    summoner.profile_icon_id
                )
            });

            let top_champions = raw_masteries
                .iter()
                .take(4)
                .map(|m| {
                    let info = catalog.champions.get(&m.champion_id);
                    let name = info
                        .map(|c| c.name.clone())
                        .unwrap_or_else(|| format!("Champion #{}", m.champion_id));
                    let icon_url = match (dd_ver, info) {
                        (Some(ver), Some(c)) => Some(format!(
                            "https://ddragon.leagueoflegends.com/cdn/{ver}/img/champion/{}.png",
                            c.id
                        )),
                        _ => None,
                    };
                    let splash_url = info.map(|c| {
                        format!(
                            "https://ddragon.leagueoflegends.com/cdn/img/champion/splash/{}_0.jpg",
                            c.id
                        )
                    });
                    let last_play_unix = (m.last_play_time > 0).then_some(m.last_play_time / 1000);
                    TopChampionMastery {
                        champion_id: m.champion_id,
                        name,
                        level: m.champion_level,
                        points: m.champion_points,
                        last_play_unix,
                        icon_url,
                        splash_url,
                    }
                })
                .collect();

            let mut all_matches = Vec::with_capacity(cached_matches.len());
            for m in &cached_matches {
                let Some(me) = m.participants.iter().find(|p| p.puuid == account.puuid) else {
                    continue;
                };
                let is_arena = matches!(m.queue_id, 1700 | 1710) && me.player_subteam_id > 0;
                let team_kills: i32 = m
                    .participants
                    .iter()
                    .filter(|p| {
                        if is_arena {
                            p.player_subteam_id == me.player_subteam_id
                        } else {
                            p.team_id == me.team_id
                        }
                    })
                    .map(|p| p.kills)
                    .sum();
                let kp_pct = if team_kills > 0 {
                    (((me.kills + me.assists) as f64 * 100.0) / team_kills as f64)
                        .round()
                        .clamp(0.0, 100.0) as u32
                } else {
                    0
                };
                let mins = (m.duration_secs.max(60) as f64) / 60.0;
                let dpm = (me.damage_to_champs as f64 / mins).round() as i32;
                let cs_per_min = me.cs as f64 / mins;

                let info = catalog.champions.get(&me.champion_id);
                let champion_name = info
                    .map(|c| c.name.clone())
                    .or_else(|| (!me.champion_name.is_empty()).then(|| me.champion_name.clone()))
                    .unwrap_or_else(|| format!("Champion #{}", me.champion_id));
                let champion_icon_url = match (dd_ver, info) {
                    (Some(ver), Some(c)) => Some(format!(
                        "https://ddragon.leagueoflegends.com/cdn/{ver}/img/champion/{}.png",
                        c.id
                    )),
                    _ => None,
                };

                all_matches.push(RecentMatch {
                    queue_id: m.queue_id,
                    queue_label: localized_queue_name(m.queue_id, locale).to_string(),
                    champion_id: me.champion_id,
                    champion_name,
                    champion_icon_url,
                    win: me.win,
                    remake: me.remake,
                    kills: me.kills,
                    deaths: me.deaths,
                    assists: me.assists,
                    cs: me.cs,
                    cs_per_min,
                    dpm,
                    kp_pct,
                    vision_score: me.vision_score,
                    position: me.position.clone(),
                    duration_secs: m.duration_secs,
                    end_unix: m.end_unix,
                });
            }

            let recent_form = aggregate_recent_form(&all_matches);
            let recent_matches: Vec<RecentMatch> = all_matches.into_iter().take(5).collect();

            out.insert(
                locale,
                LolProfile {
                    game_name: resolved_name.clone(),
                    tag_line: resolved_tag.clone(),
                    region,
                    summoner_level: summoner.summoner_level,
                    profile_icon_url,
                    solo_rank: solo_rank.clone(),
                    flex_rank: flex_rank.clone(),
                    total_mastery_score,
                    top_champions,
                    challenges: challenges.clone(),
                    recent_form,
                    recent_matches,
                    dpm_url: dpm_url.clone(),
                    log_url: log_url.clone(),
                    fetched_at_unix,
                },
            );
        }

        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_riot_id_accepts_unicode_and_spaces() {
        let (name, tag) = parse_riot_id("  Аева Стайл #RU1 ").unwrap();
        assert_eq!(name, "Аева Стайл");
        assert_eq!(tag, "RU1");

        let (name2, tag2) = parse_riot_id("AevaStyleLol#Hecka").unwrap();
        assert_eq!(name2, "AevaStyleLol");
        assert_eq!(tag2, "Hecka");

        let (name3, tag3) = parse_riot_id("Игрок#РУ1").unwrap();
        assert_eq!(name3, "Игрок");
        assert_eq!(tag3, "РУ1");
    }

    #[test]
    fn match_dto_distinguishes_3m_remake_from_15m_early_surrender() {
        let make_dto = |duration: i64, early_ff: bool| MatchDto {
            info: MatchInfoDto {
                queue_id: 420,
                game_duration: duration,
                game_end_timestamp: 1_797_640_000_000,
                game_creation: 1_797_639_000_000,
                participants: vec![MatchParticipantDto {
                    puuid: "p1".into(),
                    team_id: 100,
                    player_subteam_id: 0,
                    champion_id: 16,
                    champion_name: "Soraka".into(),
                    kills: 1,
                    deaths: 2,
                    assists: 5,
                    win: false,
                    game_ended_in_early_surrender: early_ff,
                    total_minions_killed: 20,
                    neutral_minions_killed: 0,
                    total_damage_dealt_to_champions: 5000,
                    vision_score: 18,
                    team_position: "UTILITY".into(),
                    individual_position: "UTILITY".into(),
                }],
            },
        };

        let remake_3m = CachedMatch::from(make_dto(195, true));
        assert!(remake_3m.participants[0].remake);

        let ff_15m = CachedMatch::from(make_dto(915, true));
        assert!(
            !ff_15m.participants[0].remake,
            "15-minute early surrender must not be dropped as a remake"
        );
    }

    #[test]
    fn aggregate_recent_form_breaks_main_role_ties_deterministically() {
        let base = RecentMatch {
            queue_id: 420,
            queue_label: "Solo / Duo".into(),
            champion_id: 16,
            champion_name: "Soraka".into(),
            champion_icon_url: None,
            win: true,
            remake: false,
            kills: 3,
            deaths: 2,
            assists: 7,
            cs: 100,
            cs_per_min: 5.0,
            dpm: 500,
            kp_pct: 60,
            vision_score: 25,
            position: "TOP".into(),
            duration_secs: 1800,
            end_unix: 1000,
        };
        let mid = RecentMatch {
            position: "MIDDLE".into(),
            ..base.clone()
        };
        let form = aggregate_recent_form(&[base, mid]).unwrap();
        assert_eq!(form.main_role.as_deref(), Some("MIDDLE"));
    }

    #[test]
    fn parse_riot_id_rejects_malformed_inputs() {
        assert!(parse_riot_id("missing_tag").is_err());
        assert!(parse_riot_id("#TAG").is_err());
        assert!(parse_riot_id("Name#").is_err());
        assert!(parse_riot_id("Name#BAD/TAG").is_err());
        assert!(parse_riot_id("Name#12345678901").is_err());
    }

    #[test]
    fn percent_encode_escapes_spaces_cyrillic_and_slashes() {
        assert_eq!(percent_encode_path_segment("lolmak"), "lolmak");
        assert_eq!(percent_encode_path_segment("A B/C"), "A%20B%2FC");
        assert_eq!(
            percent_encode_path_segment("Привет"),
            "%D0%9F%D1%80%D0%B8%D0%B2%D0%B5%D1%82"
        );
    }

    #[test]
    fn region_routing_maps_account_and_match_clusters_correctly() {
        assert_eq!(LolRegion::Ru.account_cluster(), "europe");
        assert_eq!(LolRegion::Ru.match_cluster(), "europe");
        assert_eq!(LolRegion::Me1.account_cluster(), "europe");
        assert_eq!(LolRegion::Me1.match_cluster(), "europe");
        assert_eq!(LolRegion::Oc1.account_cluster(), "asia");
        assert_eq!(LolRegion::Oc1.match_cluster(), "sea");
        assert_eq!(LolRegion::Sg2.account_cluster(), "asia");
        assert_eq!(LolRegion::Sg2.match_cluster(), "sea");
        assert_eq!(LolRegion::Kr.match_cluster(), "asia");
        assert_eq!(LolRegion::Na1.match_cluster(), "americas");
    }

    #[test]
    fn tracker_urls_encode_game_name_and_region() {
        assert_eq!(
            build_dpm_url("Hide on bush", "KR1"),
            "https://dpm.lol/Hide%20on%20bush-KR1"
        );
        assert_eq!(
            build_log_url(LolRegion::Ru, "AevaStyleLol", "Hecka"),
            "https://www.leagueofgraphs.com/summoner/ru/AevaStyleLol-Hecka"
        );
    }

    #[test]
    fn aggregate_recent_form_excludes_remakes_and_computes_dpm_kda_kp() {
        let m1 = RecentMatch {
            queue_id: 420,
            queue_label: "Solo / Duo".into(),
            champion_id: 16,
            champion_name: "Soraka".into(),
            champion_icon_url: None,
            win: true,
            remake: false,
            kills: 2,
            deaths: 2,
            assists: 18,
            cs: 30,
            cs_per_min: 1.0,
            dpm: 400,
            kp_pct: 70,
            vision_score: 60,
            position: "UTILITY".into(),
            duration_secs: 1800,
            end_unix: 1000,
        };
        let m2 = RecentMatch {
            win: false,
            kills: 4,
            deaths: 4,
            assists: 12,
            dpm: 600,
            kp_pct: 50,
            position: "UTILITY".into(),
            ..m1.clone()
        };
        let remake = RecentMatch {
            remake: true,
            win: false,
            kills: 0,
            deaths: 0,
            assists: 0,
            dpm: 50,
            kp_pct: 0,
            ..m1.clone()
        };

        let form = aggregate_recent_form(&[m1, m2, remake]).unwrap();
        assert_eq!(form.games, 2);
        assert_eq!(form.wins, 1);
        assert_eq!(form.losses, 1);
        assert_eq!(form.winrate_pct, 50);
        assert_eq!(form.avg_dpm, 500);
        assert_eq!(form.avg_kp_pct, 60);
        assert!((form.kda_ratio - 6.0).abs() < 0.01);
        assert_eq!(form.main_role.as_deref(), Some("UTILITY"));
    }

    #[test]
    fn ranked_entry_formats_apex_without_division() {
        let master = RankedEntry {
            tier: "MASTER".into(),
            division: "I".into(),
            lp: 240,
            wins: 60,
            losses: 40,
            hot_streak: true,
        };
        assert_eq!(master.format_rank(BotLocale::Ru), "Мастер");
        assert_eq!(master.format_rank(BotLocale::En), "Master");
        assert_eq!(master.winrate_pct(), 60);
    }
}
