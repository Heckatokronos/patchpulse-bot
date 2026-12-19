use super::RiotClient;
use crate::error::{BotError, Result};
use crate::storage::BotLocale;
use chrono::Utc;
use serde::Deserialize;
use std::collections::HashMap;
use tracing::warn;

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

    pub const fn opgg_region(self) -> &'static str {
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
    pub opgg_url: String,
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
        || !tag_line.chars().all(|c| c.is_ascii_alphanumeric())
    {
        return Err(BotError::Localized {
            ru: "Некорректный Riot ID. Формат: `Ник#Тег` (тег — только латиница и цифры, до 10 символов).".into(),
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

pub fn build_opgg_url(region: LolRegion, game_name: &str, tag_line: &str) -> String {
    format!(
        "https://www.op.gg/summoners/{}/{}-{}",
        region.opgg_region(),
        percent_encode_path_segment(game_name),
        percent_encode_path_segment(tag_line),
    )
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

impl RiotClient {
    pub fn default_region(&self) -> LolRegion {
        LolRegion::from_code(&self.platform).unwrap_or(LolRegion::Ru)
    }

    pub async fn fetch_lol_profile(
        &self,
        game_name: &str,
        tag_line: &str,
        region: LolRegion,
        locale: BotLocale,
    ) -> Result<LolProfile> {
        let mut by_locale = self
            .fetch_lol_profile_for_locales(game_name, tag_line, region, &[locale])
            .await?;
        by_locale.remove(&locale).ok_or_else(|| {
            BotError::Parse("Пустой результат загрузки профиля League of Legends".into())
        })
    }

    /// Делает один набор запросов к Riot API и маппит имена чемпионов для всех запрошенных локалей.
    pub async fn fetch_lol_profile_for_locales(
        &self,
        game_name: &str,
        tag_line: &str,
        region: LolRegion,
        locales: &[BotLocale],
    ) -> Result<HashMap<BotLocale, LolProfile>> {
        let cluster = region.account_cluster();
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

        let (summoner_res, league_res, mastery_res, score_res, challenges_res) = tokio::join!(
            self.get_json::<SummonerDto>(&summoner_url),
            self.get_json::<Vec<LeagueEntryDto>>(&league_url),
            self.get_json::<Vec<ChampionMasteryDto>>(&mastery_url),
            self.get_json::<i32>(&score_url),
            self.get_json::<PlayerChallengesDto>(&challenges_url),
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

        let opgg_url = build_opgg_url(region, &resolved_name, &resolved_tag);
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
                    opgg_url: opgg_url.clone(),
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

        let (name2, tag2) = parse_riot_id("lolmak#noFF").unwrap();
        assert_eq!(name2, "lolmak");
        assert_eq!(tag2, "noFF");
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
    fn region_routing_maps_sea_to_asia_and_me_to_europe() {
        assert_eq!(LolRegion::Ru.account_cluster(), "europe");
        assert_eq!(LolRegion::Me1.account_cluster(), "europe");
        assert_eq!(LolRegion::Oc1.account_cluster(), "asia");
        assert_eq!(LolRegion::Sg2.account_cluster(), "asia");
        assert_eq!(LolRegion::Na1.account_cluster(), "americas");
        assert_eq!(LolRegion::from_code("euw"), Some(LolRegion::Euw1));
        assert_eq!(LolRegion::from_code("eune"), Some(LolRegion::Eun1));
    }

    #[test]
    fn opgg_url_encodes_game_name_and_region() {
        assert_eq!(
            build_opgg_url(LolRegion::Euw1, "Hide on bush", "KR1"),
            "https://www.op.gg/summoners/euw/Hide%20on%20bush-KR1"
        );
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

        let diamond = RankedEntry {
            tier: "DIAMOND".into(),
            division: "II".into(),
            lp: 55,
            wins: 45,
            losses: 40,
            hot_streak: false,
        };
        assert_eq!(diamond.format_rank(BotLocale::Ru), "Алмаз II");
        assert_eq!(diamond.format_rank(BotLocale::En), "Diamond II");
    }
}
