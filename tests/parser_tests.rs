use patchpulse_bot::discord::interactions::ClashRole;
use patchpulse_bot::models::NewsCategory;
use patchpulse_bot::providers::deadlock::news::clean_snippet;
use patchpulse_bot::providers::riot::news::clean_html_text;
use patchpulse_bot::storage::BoundedHistory;

#[test]
fn riot_html_strips_boilerplate_and_formats_lists() {
    let raw = r#"
        <p>Не помните свое имя пользователя или пароль? Зайдите на страницу помощи при входе в учетную запись.</p>
        <p>Всем привет, на связи Pabro и Meddler!</p>
        <ul>
            <li>- Полный анонс состоится в январе.</li>
            <li>– Мы возвращаем Клептомантию.</li>
        </ul>
    "#;

    let cleaned = clean_html_text(raw, 900);
    assert!(!cleaned.contains("Не помните свое имя"));
    assert!(cleaned.starts_with("Всем привет, на связи Pabro и Meddler!"));
    assert!(cleaned.contains("• Полный анонс состоится в январе."));
    assert!(cleaned.contains("• Мы возвращаем Клептомантию."));
}

#[test]
fn deadlock_snippet_splits_divs_and_sub_bullets() {
    let raw = r#"
        <div>- Base gun damage increased by 4%</div>
        <div>- Mid-Boss timer changed</div>
        <div>-- Note: The different audio tracks authored are 6s and 9s.</div>
    "#;

    let cleaned = clean_snippet(raw, 1400);
    let lines: Vec<&str> = cleaned.lines().collect();
    assert_eq!(lines[0], "• Base gun damage increased by 4%");
    assert_eq!(lines[1], "• Mid-Boss timer changed");
    assert_eq!(lines[2], "  ◦ Note: The different audio tracks authored are 6s and 9s.");
}

#[test]
fn news_category_detects_patches_and_dev_blogs() {
    assert_eq!(
        NewsCategory::from_title_and_url(
            "Список изменений обновления 26.23",
            "https://www.leagueoflegends.com/ru-ru/news/game-updates/patch-26-23-notes/"
        ),
        NewsCategory::PatchNotes
    );
    assert_eq!(
        NewsCategory::from_title_and_url(
            "Release Notes for 12/8/2026",
            "https://store.steampowered.com/news/app/730/view/12345"
        ),
        NewsCategory::PatchNotes
    );
    assert_eq!(
        NewsCategory::from_title_and_url(
            "Новости разработки: Новая заря",
            "https://www.leagueoflegends.com/ru-ru/news/dev/dev-update/"
        ),
        NewsCategory::DevBlog
    );
    assert_eq!(
        NewsCategory::from_title_and_url(
            "Обзор финала Worlds 2026",
            "https://www.leagueoflegends.com/ru-ru/news/esports/worlds-2026/"
        ),
        NewsCategory::General
    );
}

#[test]
fn bounded_history_evicts_oldest_items() {
    let mut hist = BoundedHistory::default();
    for i in 0..200 {
        hist.insert(format!("url-{i}"));
    }
    assert!(!hist.contains(&"url-0".to_string()));
    assert!(!hist.contains(&"url-49".to_string()));
    assert!(hist.contains(&"url-50".to_string()));
    assert!(hist.contains(&"url-199".to_string()));
}

#[test]
fn clash_role_roundtrip() {
    for role in ClashRole::ALL {
        assert_eq!(ClashRole::from_code(role.code()), Some(role));
    }
}
