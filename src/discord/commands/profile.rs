use crate::discord::components_v2::{
    V2ButtonStyle, action_row, button_action, button_link, container, media_gallery,
    reply_v2_deferred, section, separator, text_display, thumbnail,
};
use crate::discord::interactions::{CachedProfileCard, PROFILE_PREFIX};
use crate::discord::{Context, resolve_ctx_locale};
use crate::error::BotError;
use crate::providers::riot::profile::{
    LolProfile, LolRegion, RankedEntry, RecentFormStats, localized_role_name, localized_tier_name,
    parse_riot_id, tier_emoji,
};
use crate::storage::{BotLocale, LinkedLolProfile};
use serde_json::Value;
use serenity::all::User;
use std::time::{Duration, Instant};

const PROFILE_CMD_COOLDOWN: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileView {
    Overview,
    Champions,
    Matches,
}

fn escape_markdown(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if matches!(ch, '\\' | '*' | '_' | '~' | '`' | '|' | '>') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn format_grouped_int(value: i64, locale: BotLocale) -> String {
    let sep = match locale {
        BotLocale::Ru => ' ',
        BotLocale::En => ',',
    };
    let s = value.abs().to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3 + 1);
    if value < 0 {
        out.push('-');
    }
    let len = s.len();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(sep);
        }
        out.push(ch);
    }
    out
}

pub fn format_mastery_points(points: i64, locale: BotLocale) -> String {
    if points >= 1_000_000 {
        let m = points as f64 / 1_000_000.0;
        match locale {
            BotLocale::Ru => format!("{:.1} млн", m).replace('.', ","),
            BotLocale::En => format!("{:.1}M", m),
        }
    } else if points >= 1_000 {
        let k = (points as f64 / 1_000.0).round() as i64;
        match locale {
            BotLocale::Ru => format!("{k} тыс."),
            BotLocale::En => format!("{k}K"),
        }
    } else {
        points.to_string()
    }
}

fn format_ranked_line(label: &str, entry: Option<&RankedEntry>, locale: BotLocale) -> String {
    match entry {
        Some(r) => {
            let streak = if r.hot_streak { " 🔥" } else { "" };
            let rank = r.format_rank(locale);
            let wr = r.winrate_pct();
            let (w_unit, l_unit) = match locale {
                BotLocale::Ru => ("П", "Пор."),
                BotLocale::En => ("W", "L"),
            };
            format!(
                "• **{label}:** {} **{rank}** · {} LP · {}{w_unit} / {}{l_unit} ({wr}%){streak}",
                r.tier_emoji(),
                r.lp,
                r.wins,
                r.losses,
            )
        }
        None => {
            let unranked = match locale {
                BotLocale::Ru => "*Без ранга*",
                BotLocale::En => "*Unranked*",
            };
            format!("• **{label}:** {unranked}")
        }
    }
}

fn format_recent_form_block(form: &RecentFormStats, locale: BotLocale) -> String {
    let role_suffix = form
        .main_role
        .as_deref()
        .and_then(|r| localized_role_name(r, locale))
        .map(|lbl| format!(" · {lbl}"))
        .unwrap_or_default();

    match locale {
        BotLocale::Ru => format!(
            "### 📈 Форма (последние {} игр)\n\
• **{}% WR** ({}П / {}Пор.) · **{:.2} KDA** ({:.1} / {:.1} / {:.1})\n\
• **{} DPM** · **{:.1} CS/м** · **{}% KP**{role_suffix}",
            form.games,
            form.winrate_pct,
            form.wins,
            form.losses,
            form.kda_ratio,
            form.avg_kills,
            form.avg_deaths,
            form.avg_assists,
            form.avg_dpm,
            form.avg_cs_per_min,
            form.avg_kp_pct,
        ),
        BotLocale::En => format!(
            "### 📈 Recent Form (last {} games)\n\
• **{}% WR** ({}W / {}L) · **{:.2} KDA** ({:.1} / {:.1} / {:.1})\n\
• **{} DPM** · **{:.1} CS/m** · **{}% KP**{role_suffix}",
            form.games,
            form.winrate_pct,
            form.wins,
            form.losses,
            form.kda_ratio,
            form.avg_kills,
            form.avg_deaths,
            form.avg_assists,
            form.avg_dpm,
            form.avg_cs_per_min,
            form.avg_kp_pct,
        ),
    }
}

/// Интерактивная Components V2 карточка профиля League of Legends
/// (вкладки Профиль / Чемпионы / Матчи + Обновить + DPM.lol / League of Graphs).
pub fn build_lol_profile_v2_components(
    profile: &LolProfile,
    card_id: &str,
    view: ProfileView,
    locale: BotLocale,
) -> Vec<Value> {
    let safe_name = escape_markdown(&profile.game_name);
    let safe_tag = escape_markdown(&profile.tag_line);
    let srv = profile.region.display_code();

    let (
        server_label,
        level_label,
        mastery_label,
        challenges_label,
        ranked_heading,
        solo_label,
        flex_label,
        champs_heading,
        no_champs_text,
        no_matches_text,
        updated_label,
        tab_overview,
        tab_champions,
        tab_matches,
        refresh_btn,
    ) = match locale {
        BotLocale::Ru => (
            "Сервер",
            "Уровень",
            "Мастерство",
            "Испытания",
            "### 🏅 Рейтинг",
            "Solo / Duo",
            "Flex 5×5",
            "### 🏆 Лучшие чемпионы",
            "Нет данных о мастерстве чемпионов.",
            "Недавних матчей в истории Riot пока нет.",
            "Обновлено",
            "📊 Профиль",
            "🏆 Чемпионы",
            "📜 Матчи",
            "🔄 Обновить",
        ),
        BotLocale::En => (
            "Server",
            "Level",
            "Mastery",
            "Challenges",
            "### 🏅 Ranked",
            "Solo / Duo",
            "Flex 5v5",
            "### 🏆 Top Champions",
            "No champion mastery data yet.",
            "No recent matches found in Riot match history.",
            "Updated",
            "📊 Overview",
            "🏆 Champions",
            "📜 Matches",
            "🔄 Refresh",
        ),
    };

    let mut meta_parts = vec![format!("{level_label}: **{}**", profile.summoner_level)];
    if let Some(score) = profile.total_mastery_score {
        meta_parts.push(format!("{mastery_label}: **{score}**"));
    }

    let mut header_text = format!(
        "-# League of Legends • {server_label} {srv}\n## {safe_name}#{safe_tag}\n{}",
        meta_parts.join(" · ")
    );
    if let Some(ch) = &profile.challenges {
        let ch_tier = localized_tier_name(&ch.level, locale);
        let ch_icon = tier_emoji(&ch.level);
        let ch_pts = format_grouped_int(ch.current, locale);
        header_text.push_str(&format!(
            "\n{challenges_label}: {ch_icon} **{ch_tier}** ({ch_pts})"
        ));
    }

    let mut inner = Vec::new();
    if let Some(icon_url) = &profile.profile_icon_url {
        inner.push(section(
            vec![text_display(header_text)],
            thumbnail(
                icon_url,
                Some(&format!("{}#{}", profile.game_name, profile.tag_line)),
            ),
        ));
    } else {
        inner.push(text_display(header_text));
    }

    match view {
        ProfileView::Overview => {
            if let Some(splash) = profile.main_splash_url() {
                inner.push(media_gallery(vec![splash.to_string()]));
            }
            inner.push(separator(true, 1));
            let ranked_block = format!(
                "{ranked_heading}\n{}\n{}",
                format_ranked_line(solo_label, profile.solo_rank.as_ref(), locale),
                format_ranked_line(flex_label, profile.flex_rank.as_ref(), locale),
            );
            inner.push(text_display(ranked_block));

            if let Some(form) = &profile.recent_form {
                inner.push(separator(true, 1));
                inner.push(text_display(format_recent_form_block(form, locale)));
            }

            if !profile.top_champions.is_empty() {
                inner.push(separator(true, 1));
                let lv_short = match locale {
                    BotLocale::Ru => "ур.",
                    BotLocale::En => "Lv.",
                };
                let lines: Vec<String> = profile
                    .top_champions
                    .iter()
                    .enumerate()
                    .map(|(i, c)| {
                        format!(
                            "{}. **{}** · {lv_short} {} · {}",
                            i + 1,
                            escape_markdown(&c.name),
                            c.level,
                            format_mastery_points(c.points, locale),
                        )
                    })
                    .collect();
                inner.push(text_display(format!(
                    "{champs_heading}\n{}",
                    lines.join("\n")
                )));
            }
        }
        ProfileView::Champions => {
            inner.push(separator(true, 1));
            if profile.top_champions.is_empty() {
                inner.push(text_display(no_champs_text));
            } else {
                for (idx, champ) in profile.top_champions.iter().enumerate() {
                    let pts = format_mastery_points(champ.points, locale);
                    let mut text = match locale {
                        BotLocale::Ru => format!(
                            "**{}. {}**\nУровень мастерства: **{}** · Очки: **{pts}**",
                            idx + 1,
                            escape_markdown(&champ.name),
                            champ.level,
                        ),
                        BotLocale::En => format!(
                            "**{}. {}**\nMastery level: **{}** · Points: **{pts}**",
                            idx + 1,
                            escape_markdown(&champ.name),
                            champ.level,
                        ),
                    };
                    if let Some(ts) = champ.last_play_unix {
                        let last_label = match locale {
                            BotLocale::Ru => "Последняя игра",
                            BotLocale::En => "Last played",
                        };
                        text.push_str(&format!("\n-# {last_label}: <t:{ts}:R>"));
                    }

                    if let Some(icon_url) = &champ.icon_url {
                        inner.push(section(
                            vec![text_display(text)],
                            thumbnail(icon_url, Some(&champ.name)),
                        ));
                    } else {
                        inner.push(text_display(text));
                    }
                }
            }
        }
        ProfileView::Matches => {
            inner.push(separator(true, 1));
            if let Some(form) = &profile.recent_form {
                inner.push(text_display(format_recent_form_block(form, locale)));
                inner.push(separator(true, 1));
            }
            if profile.recent_matches.is_empty() {
                inner.push(text_display(no_matches_text));
            } else {
                let (win_lbl, loss_lbl, remake_lbl, cs_unit, min_unit) = match locale {
                    BotLocale::Ru => ("Победа", "Поражение", "Ремейк", "CS/м", "м"),
                    BotLocale::En => ("Win", "Loss", "Remake", "CS/m", "m"),
                };
                for m in &profile.recent_matches {
                    let outcome = if m.remake {
                        format!("⚪ **{remake_lbl}**")
                    } else if m.win {
                        format!("🟢 **{win_lbl}**")
                    } else {
                        format!("🔴 **{loss_lbl}**")
                    };
                    let mins = (m.duration_secs / 60).max(1);
                    let kda_str = if m.deaths == 0 {
                        "Perfect".to_string()
                    } else {
                        format!("{:.1} KDA", m.kda_ratio())
                    };
                    let text = format!(
                        "{outcome} · {} · <t:{}:R>\n**{}** — **{} / {} / {}** ({kda_str})\n-# {} DPM · {:.1} {cs_unit} · {}% KP · {mins}{min_unit}",
                        m.queue_label,
                        m.end_unix,
                        escape_markdown(&m.champion_name),
                        m.kills,
                        m.deaths,
                        m.assists,
                        m.dpm,
                        m.cs_per_min,
                        m.kp_pct,
                    );
                    if let Some(icon_url) = &m.champion_icon_url {
                        inner.push(section(
                            vec![text_display(text)],
                            thumbnail(icon_url, Some(&m.champion_name)),
                        ));
                    } else {
                        inner.push(text_display(text));
                    }
                }
            }
        }
    }

    inner.push(separator(true, 1));
    inner.push(text_display(format!(
        "-# {updated_label} <t:{}:R>",
        profile.fetched_at_unix
    )));

    let btn_style = |target: ProfileView| {
        if view == target {
            V2ButtonStyle::Primary
        } else {
            V2ButtonStyle::Secondary
        }
    };

    inner.push(action_row(vec![
        button_action(
            &format!("{PROFILE_PREFIX}ov:{card_id}"),
            tab_overview,
            btn_style(ProfileView::Overview),
        ),
        button_action(
            &format!("{PROFILE_PREFIX}ch:{card_id}"),
            tab_champions,
            btn_style(ProfileView::Champions),
        ),
        button_action(
            &format!("{PROFILE_PREFIX}mt:{card_id}"),
            tab_matches,
            btn_style(ProfileView::Matches),
        ),
        button_action(
            &format!("{PROFILE_PREFIX}rf:{card_id}"),
            refresh_btn,
            V2ButtonStyle::Secondary,
        ),
    ]));
    inner.push(action_row(vec![
        button_link(&profile.dpm_url, "DPM.lol"),
        button_link(&profile.log_url, "League of Graphs"),
    ]));

    vec![container(profile.accent_color(), inner)]
}

/// View or link player profiles (League of Legends stats card)
#[poise::command(
    slash_command,
    subcommands("lol", "link", "unlink"),
    subcommand_required
)]
pub async fn profile(_ctx: Context<'_>) -> Result<(), BotError> {
    Ok(())
}

/// Interactive League of Legends profile card (rank, DPM/KDA form, recent matches & top champions)
#[poise::command(slash_command)]
pub async fn lol(
    ctx: Context<'_>,
    #[description = "Riot ID in Name#TAG format (optional if linked via /profile link)"]
    riot_id: Option<String>,
    #[description = "LoL server region (defaults to linked region or bot default)"] region: Option<
        LolRegion,
    >,
    #[description = "Show the linked LoL profile of another Discord user"] user: Option<User>,
) -> Result<(), BotError> {
    let locale = resolve_ctx_locale(ctx).await;

    let (game_name, tag_line, target_region) = if let Some(raw_id) = riot_id {
        let (name, tag) = parse_riot_id(&raw_id)?;
        let reg = region.unwrap_or_else(|| ctx.data().providers.riot.default_region());
        (name, tag, reg)
    } else {
        let target_uid = user
            .as_ref()
            .map(|u| u.id)
            .unwrap_or_else(|| ctx.author().id);
        let Some(linked) = ctx.data().store.get_user_lol_profile(target_uid).await else {
            let err = if let Some(target_user) = user {
                BotError::Localized {
                    ru: format!(
                        "У пользователя **{}** ещё не привязан профиль LoL. Можно указать `riot_id:Ник#Тег` вручную.",
                        escape_markdown(&target_user.name)
                    ),
                    en: format!(
                        "**{}** hasn't linked a LoL profile yet. You can pass `riot_id:Name#TAG` directly.",
                        escape_markdown(&target_user.name)
                    ),
                }
            } else {
                BotError::Localized {
                    ru: "Укажи `riot_id:Ник#Тег` или один раз привяжи свой аккаунт командой `/profile link`.".into(),
                    en: "Provide `riot_id:Name#TAG` or link your account once with `/profile link`."
                        .into(),
                }
            };
            return Err(err);
        };
        let reg = region
            .or_else(|| LolRegion::from_code(&linked.platform))
            .unwrap_or_else(|| ctx.data().providers.riot.default_region());
        (linked.game_name, linked.tag_line, reg)
    };

    if let Some(wait_secs) = ctx
        .data()
        .interactions
        .check_profile_command_cooldown(ctx.author().id, PROFILE_CMD_COOLDOWN)
        .await
    {
        return Err(BotError::localized(
            format!("Подожди {wait_secs} сек. перед следующим запросом `/profile`."),
            format!("Please wait {wait_secs}s before running `/profile` again."),
        ));
    }

    ctx.defer().await?;

    let profile = ctx
        .data()
        .providers
        .riot
        .fetch_lol_profile(&game_name, &tag_line, target_region, locale)
        .await?;

    let card_id = ctx
        .data()
        .interactions
        .put_profile_card(CachedProfileCard {
            profile: profile.clone(),
            view: ProfileView::Overview,
            locale,
            last_refresh: Instant::now(),
            in_flight: false,
        })
        .await;

    let components =
        build_lol_profile_v2_components(&profile, &card_id, ProfileView::Overview, locale);
    reply_v2_deferred(ctx, components, false).await?;
    Ok(())
}

/// Link your personal Riot ID so you can run /profile lol without typing it every time
#[poise::command(slash_command)]
pub async fn link(
    ctx: Context<'_>,
    #[description = "Your Riot ID in Name#TAG format (e.g. AevaStyleLol#Hecka)"] riot_id: String,
    #[description = "Your LoL server region (defaults to bot region)"] region: Option<LolRegion>,
) -> Result<(), BotError> {
    let locale = resolve_ctx_locale(ctx).await;
    let (game_name, tag_line) = parse_riot_id(&riot_id)?;
    let target_region = region.unwrap_or_else(|| ctx.data().providers.riot.default_region());
    if let Some(wait_secs) = ctx
        .data()
        .interactions
        .check_profile_command_cooldown(ctx.author().id, PROFILE_CMD_COOLDOWN)
        .await
    {
        return Err(BotError::localized(
            format!("Подожди {wait_secs} сек. перед следующим запросом `/profile`."),
            format!("Please wait {wait_secs}s before running `/profile` again."),
        ));
    }

    ctx.defer().await?;

    // Сначала проверяем, что профиль реально существует в Riot API
    let profile = ctx
        .data()
        .providers
        .riot
        .fetch_lol_profile(&game_name, &tag_line, target_region, locale)
        .await?;

    ctx.data()
        .store
        .set_user_lol_profile(
            ctx.author().id,
            LinkedLolProfile {
                game_name: profile.game_name.clone(),
                tag_line: profile.tag_line.clone(),
                platform: target_region.platform_code().to_string(),
            },
        )
        .await?;

    let card_id = ctx
        .data()
        .interactions
        .put_profile_card(CachedProfileCard {
            profile: profile.clone(),
            view: ProfileView::Overview,
            locale,
            last_refresh: Instant::now(),
            in_flight: false,
        })
        .await;

    let components =
        build_lol_profile_v2_components(&profile, &card_id, ProfileView::Overview, locale);
    reply_v2_deferred(ctx, components, false).await?;
    Ok(())
}

/// Unlink your saved Riot ID from /profile lol
#[poise::command(slash_command)]
pub async fn unlink(ctx: Context<'_>) -> Result<(), BotError> {
    let locale = resolve_ctx_locale(ctx).await;
    let removed = ctx
        .data()
        .store
        .remove_user_lol_profile(ctx.author().id)
        .await?;

    let msg = match (locale, removed) {
        (BotLocale::Ru, true) => "✅ Привязка профиля League of Legends удалена.",
        (BotLocale::Ru, false) => "У тебя сейчас нет привязанного профиля League of Legends.",
        (BotLocale::En, true) => "✅ Your linked League of Legends profile has been removed.",
        (BotLocale::En, false) => "You don't have a linked League of Legends profile right now.",
    };

    ctx.send(poise::CreateReply::default().content(msg).ephemeral(true))
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::riot::profile::{ChallengeSummary, RecentMatch, TopChampionMastery};

    fn sample_profile() -> LolProfile {
        LolProfile {
            game_name: "AevaStyleLol".into(),
            tag_line: "Hecka".into(),
            region: LolRegion::Ru,
            summoner_level: 342,
            profile_icon_url: Some(
                "https://ddragon.leagueoflegends.com/cdn/16.24.1/img/profileicon/29.png".into(),
            ),
            solo_rank: Some(RankedEntry {
                tier: "DIAMOND".into(),
                division: "II".into(),
                lp: 64,
                wins: 84,
                losses: 71,
                hot_streak: true,
            }),
            flex_rank: None,
            total_mastery_score: Some(542),
            top_champions: vec![
                TopChampionMastery {
                    champion_id: 16,
                    name: "Сорака".into(),
                    level: 142,
                    points: 2_010_000,
                    last_play_unix: Some(1_797_600_000),
                    icon_url: Some(
                        "https://ddragon.leagueoflegends.com/cdn/16.24.1/img/champion/Soraka.png"
                            .into(),
                    ),
                    splash_url: Some(
                        "https://ddragon.leagueoflegends.com/cdn/img/champion/splash/Soraka_0.jpg"
                            .into(),
                    ),
                },
                TopChampionMastery {
                    champion_id: 498,
                    name: "Шая".into(),
                    level: 98,
                    points: 1_420_000,
                    last_play_unix: Some(1_797_500_000),
                    icon_url: Some(
                        "https://ddragon.leagueoflegends.com/cdn/16.24.1/img/champion/Xayah.png"
                            .into(),
                    ),
                    splash_url: None,
                },
            ],
            challenges: Some(ChallengeSummary {
                level: "DIAMOND".into(),
                current: 18_420,
            }),
            recent_form: Some(RecentFormStats {
                games: 6,
                wins: 4,
                losses: 2,
                winrate_pct: 67,
                avg_kills: 5.5,
                avg_deaths: 3.2,
                avg_assists: 12.8,
                kda_ratio: 5.72,
                avg_dpm: 685,
                avg_cs_per_min: 5.4,
                avg_kp_pct: 66,
                avg_vision: 48.0,
                main_role: Some("UTILITY".into()),
            }),
            recent_matches: vec![RecentMatch {
                queue_id: 420,
                queue_label: "Solo / Duo".into(),
                champion_id: 16,
                champion_name: "Сорака".into(),
                champion_icon_url: Some(
                    "https://ddragon.leagueoflegends.com/cdn/16.24.1/img/champion/Soraka.png"
                        .into(),
                ),
                win: true,
                remake: false,
                kills: 2,
                deaths: 1,
                assists: 22,
                cs: 34,
                cs_per_min: 1.1,
                dpm: 420,
                kp_pct: 74,
                vision_score: 64,
                position: "UTILITY".into(),
                duration_secs: 1860,
                end_unix: 1_797_640_000,
            }],
            dpm_url: "https://dpm.lol/AevaStyleLol-Hecka".into(),
            log_url: "https://www.leagueofgraphs.com/summoner/ru/AevaStyleLol-Hecka".into(),
            fetched_at_unix: 1_797_650_000,
        }
    }

    #[test]
    fn overview_card_contains_thumbnail_splash_form_and_tracker_links() {
        let p = sample_profile();
        let comps =
            build_lol_profile_v2_components(&p, "abc123", ProfileView::Overview, BotLocale::Ru);
        assert_eq!(comps.len(), 1);
        assert_eq!(comps[0]["type"], 17);
        assert_eq!(comps[0]["accent_color"], 0x5B9BFF);

        let inner = comps[0]["components"].as_array().unwrap();
        assert_eq!(inner[0]["type"], 9);
        assert_eq!(inner[0]["accessory"]["type"], 11);
        assert_eq!(inner[1]["type"], 12);

        let rows: Vec<_> = inner.iter().filter(|c| c["type"] == 1).collect();
        assert_eq!(rows.len(), 2);

        let nav = rows[0]["components"].as_array().unwrap();
        assert_eq!(nav.len(), 4);
        assert_eq!(nav[0]["custom_id"], "pp_prof:ov:abc123");
        assert_eq!(nav[0]["style"], 1);
        assert_eq!(nav[1]["custom_id"], "pp_prof:ch:abc123");
        assert_eq!(nav[2]["custom_id"], "pp_prof:mt:abc123");
        assert_eq!(nav[3]["custom_id"], "pp_prof:rf:abc123");

        let links = rows[1]["components"].as_array().unwrap();
        assert_eq!(links.len(), 2);
        assert_eq!(links[0]["label"], "DPM.lol");
        assert_eq!(links[1]["label"], "League of Graphs");
    }

    #[test]
    fn matches_tab_renders_section_thumbnail_per_match() {
        let p = sample_profile();
        let comps =
            build_lol_profile_v2_components(&p, "abc123", ProfileView::Matches, BotLocale::En);
        let inner = comps[0]["components"].as_array().unwrap();
        let thumb_sections: Vec<_> = inner
            .iter()
            .filter(|c| c["type"] == 9 && c["accessory"]["type"] == 11)
            .collect();
        // Header + 1 match = 2 sections with thumbnail
        assert_eq!(thumb_sections.len(), 2);
    }

    #[test]
    fn mastery_points_format_matches_locale() {
        assert_eq!(format_mastery_points(2_040_000, BotLocale::Ru), "2,0 млн");
        assert_eq!(format_mastery_points(546_200, BotLocale::Ru), "546 тыс.");
        assert_eq!(format_mastery_points(2_040_000, BotLocale::En), "2.0M");
        assert_eq!(format_mastery_points(546_200, BotLocale::En), "546K");
        assert_eq!(format_mastery_points(890, BotLocale::En), "890");
    }
}
