//! Автономные регрессионные проверки PatchPulse Bot.
//! Не требуют подключения к Discord, Riot API или внешнего TTS-демона.

use chrono::{Duration as Span, Utc};
use patchpulse_bot::discord::interactions::{ClashRole, InteractionStore, LfgCardState};
use patchpulse_bot::discord::publisher::{DiscordPublisher, NewsDeliveryGate};
use patchpulse_bot::discord::tts::clear_call_queue;
use patchpulse_bot::models::{ClashPhaseEvent, Game, NewsArticle, NewsCategory};
use patchpulse_bot::providers::text::{clean_rich_text, extract_steam_news_content};
use patchpulse_bot::storage::{GuildSettings, LinkedLolProfile, StateStore};
use serenity::all::{ChannelId, GuildId, MessageId, UserId};
use serenity::http::HttpBuilder;
use songbird::input::{Input, RawAdapter};
use std::io::Cursor;
use std::mem::DropGuard;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

fn cleanup_scratch_dir(dir: PathBuf) {
    let _ = std::fs::remove_dir_all(dir);
}

fn scratch_dir() -> DropGuard<PathBuf, fn(PathBuf)> {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "patchpulse-review-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&dir).unwrap();
    DropGuard::new(dir, cleanup_scratch_dir)
}

#[tokio::test]
async fn failed_setup_must_leave_previous_settings_active() {
    let tmp = scratch_dir();
    let path = tmp.join("state.json");
    let store = StateStore::load(&path).await;
    let guild = GuildId::new(1);
    let old = Some(ChannelId::new(101));
    store
        .update_guild_settings(guild, |s| s.lol_channel = old)
        .await
        .unwrap();
    // Занимаем путь временного файла каталогом, чтобы запись предсказуемо завершилась ошибкой.
    std::fs::create_dir(tmp.join("state.json.tmp")).unwrap();
    let result = store
        .update_guild_settings(guild, |s| s.lol_channel = Some(ChannelId::new(202)))
        .await;
    assert!(result.is_err());
    let on_disk = StateStore::load(&path).await;
    assert_eq!(
        on_disk.guild_settings(guild).await.unwrap().lol_channel,
        old
    );
    assert_eq!(store.guild_settings(guild).await.unwrap().lol_channel, old);
}

#[tokio::test]
async fn failed_seen_marker_must_not_become_durable_on_an_unrelated_write() {
    let tmp = scratch_dir();
    let path = tmp.join("state.json");
    let store = StateStore::load(&path).await;
    let guild = GuildId::new(1);
    std::fs::create_dir(tmp.join("state.json.tmp")).unwrap();
    assert!(store.mark_news_seen(guild, "article".into()).await.is_err());
    std::fs::remove_dir(tmp.join("state.json.tmp")).unwrap();
    store
        .set_user_voice(UserId::new(1), "ru-RU-DmitryNeural".into())
        .await
        .unwrap();
    assert!(
        !StateStore::load(&path)
            .await
            .is_news_seen(guild, "article")
            .await
    );
}

#[tokio::test]
async fn invalid_utf8_must_survive_or_be_backed_up() {
    let tmp = scratch_dir();
    let path = tmp.join("state.json");
    let raw = b"{\"guilds\":{}\xff";
    std::fs::write(&path, raw).unwrap();
    let store = StateStore::load(&path).await;
    let _ = store
        .set_user_voice(UserId::new(1), "ru-RU-DmitryNeural".into())
        .await;
    let preserved = std::fs::read_dir(&*tmp)
        .unwrap()
        .flatten()
        .any(|item| std::fs::read(item.path()).is_ok_and(|v| v == raw));
    assert!(
        preserved,
        "Исходных байтов нет ни в файле, ни в резервной копии"
    );
}

#[tokio::test]
async fn remove_guild_deletes_persisted_settings() {
    let tmp = scratch_dir();
    let path = tmp.join("state.json");
    let store = StateStore::load(&path).await;
    let guild = GuildId::new(42);
    store
        .update_guild_settings(guild, |s| s.lol_channel = Some(ChannelId::new(100)))
        .await
        .unwrap();
    assert!(store.remove_guild(guild).await.unwrap());
    assert!(store.guild_settings(guild).await.is_none());
    assert!(
        StateStore::load(&path)
            .await
            .guild_settings(guild)
            .await
            .is_none()
    );
}

#[tokio::test]
async fn article_buttons_must_show_their_own_body() {
    let cache = InteractionStore::new();
    let title = "Counter-Strike 2 Update".to_owned();
    let first = cache.put_article(title.clone(), "A".repeat(1700)).await;
    let second = cache.put_article(title, "B".repeat(1700)).await;
    assert_ne!(first, second);
    let text = cache.get_article(&second).await.unwrap().1;
    assert_eq!(&text[..1], "B", "first={first}, second={second}");
}

fn steam(text: &str) -> String {
    let (raw, _) = extract_steam_news_content(text);
    clean_rich_text(&raw, 1400, true, false)
}

#[test]
fn paragraph_boundaries_survive_steam_markup() {
    assert_eq!(steam("[p]- Alpha[/p][p]- Beta[/p]"), "• Alpha\n• Beta");
}

#[test]
fn escaped_steam_heading_is_visible() {
    assert!(steam(r"[p]\[ MAPS ][/p][p]Example[/p]").contains("MAPS"));
}

#[test]
fn inequality_keeps_the_rest_of_the_article() {
    let input = "Damage if HP < 50% reduced.\nNext line";
    assert_eq!(steam(input), input);
}

#[test]
fn ellipsis_fits_the_requested_budget() {
    let text = clean_rich_text("12345\n678", 5, false, false);
    assert!(text.chars().count() <= 5, "{text:?}");
}

#[test]
fn dev_update_is_not_a_major_patch() {
    let cat =
        NewsCategory::from_title_and_url("Dev Update", "https://example.org/news/dev/dev-update");
    assert_eq!(cat, NewsCategory::DevBlog);
    assert!(!cat.is_major_patch());
}

fn silence() -> Input {
    RawAdapter::new(Cursor::new(vec![0u8; 48_000 * 4 * 3]), 48_000, 1).into()
}

#[tokio::test]
async fn clear_call_queue_leaves_next_phrase_at_head() {
    let config = songbird::Config::default().scheduler(Default::default());
    let mut call = songbird::Call::standalone_from_config(GuildId::new(1), UserId::new(2), config);
    let _ = call.enqueue_input(silence()).await;
    let _ = call.enqueue_input(silence()).await;
    assert_eq!(call.queue().len(), 2);

    clear_call_queue(&mut call);
    tokio::time::sleep(Duration::from_millis(120)).await;
    let remaining = call.queue().len();

    let next = call.enqueue_input(silence()).await;
    let next_is_head = call
        .queue()
        .current()
        .is_some_and(|track| track.uuid() == next.uuid());
    let total = call.queue().len();
    clear_call_queue(&mut call);
    assert_eq!((remaining, total, next_is_head), (0, 1, true));
}

#[tokio::test]
async fn clash_retry_must_not_create_a_second_event() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let (sent, mut received) = mpsc::unbounded_channel();
    let local_server = tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let mut stream = BufReader::new(socket);
            let mut start = String::new();
            if stream.read_line(&mut start).await.unwrap() == 0 {
                continue;
            }
            let mut size = 0;
            loop {
                let mut line = String::new();
                if stream.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" {
                    break;
                }
                if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    size = n.trim().parse::<usize>().unwrap();
                }
            }
            let mut payload = vec![0; size];
            stream.read_exact(&mut payload).await.unwrap();
            let scheduled = start.contains("/scheduled-events ");
            sent.send(if scheduled { "event" } else { "message" })
                .unwrap();
            let (status, body) = if scheduled {
                (
                    "200 OK",
                    r#"{"id":"10","guild_id":"1","channel_id":"2","name":"Cup","scheduled_start_time":"2030-01-01T10:00:00Z","privacy_level":2,"status":1,"entity_type":2}"#,
                )
            } else {
                assert!(start.contains("/messages "));
                (
                    "503 Service Unavailable",
                    r#"{"code":0,"message":"test outage"}"#,
                )
            };
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            stream
                .get_mut()
                .write_all(response.as_bytes())
                .await
                .unwrap();
        }
    });

    let tmp = scratch_dir();
    let store = StateStore::load(tmp.join("state.json")).await;
    let guild = GuildId::new(1);
    let settings = GuildSettings {
        clash_channel: Some(ChannelId::new(3)),
        clash_voice_channel: Some(ChannelId::new(2)),
        ..Default::default()
    };
    let event = ClashPhaseEvent {
        phase_id: 42,
        cup_title: "Cup".into(),
        registration_time: Utc::now(),
        start_time: Utc::now() + Span::hours(1),
    };
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let http = HttpBuilder::new("local-fixture")
        .ratelimiter_disabled(true)
        .proxy(endpoint)
        .build();
    let publisher = DiscordPublisher::new(&http);

    for _ in 0..2 {
        let _ = tokio::time::timeout(
            Duration::from_secs(5),
            publisher.publish_clash_idempotent(guild, &settings, &store, &event),
        )
        .await
        .unwrap();
    }

    local_server.abort();
    let mut sequence = Vec::new();
    while let Ok(item) = received.try_recv() {
        sequence.push(item);
    }
    assert_eq!(sequence, ["event", "message", "message"]);
}

#[tokio::test]
async fn parallel_news_delivery_sends_single_post() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let posts = Arc::new(AtomicUsize::new(0));
    let posts_srv = Arc::clone(&posts);

    let local_server = tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let posts_srv = Arc::clone(&posts_srv);
            tokio::spawn(async move {
                let mut stream = BufReader::new(socket);
                let mut start = String::new();
                if stream.read_line(&mut start).await.unwrap() == 0 {
                    return;
                }
                let mut size = 0;
                loop {
                    let mut line = String::new();
                    if stream.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        size = n.trim().parse::<usize>().unwrap();
                    }
                }
                let mut payload = vec![0; size];
                stream.read_exact(&mut payload).await.unwrap();
                posts_srv.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(250)).await;
                let body = r#"{"id":"999","channel_id":"3","author":{"id":"1","username":"bot","discriminator":"0000"},"content":"","timestamp":"2026-12-12T10:00:00Z","tts":false,"mention_everyone":false,"mentions":[],"mention_roles":[],"attachments":[],"embeds":[],"pinned":false,"type":0}"#;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.get_mut().write_all(response.as_bytes()).await;
            });
        }
    });

    let tmp = scratch_dir();
    let store = Arc::new(StateStore::load(tmp.join("state.json")).await);
    let guild = GuildId::new(1);
    store
        .update_guild_settings(guild, |s| s.cs2_channel = Some(ChannelId::new(3)))
        .await
        .unwrap();

    let interactions = Arc::new(InteractionStore::new());
    let gate = Arc::new(NewsDeliveryGate::new());
    let articles = vec![NewsArticle {
        game: Game::CounterStrike2,
        category: NewsCategory::PatchNotes,
        url: "https://store.steampowered.com/news/app/730/view/1".into(),
        title: "CS2 Update".into(),
        description: "Patch notes".into(),
        full_description: "Patch notes".into(),
        image_url: None,
    }];

    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let http = Arc::new(
        HttpBuilder::new("local-fixture")
            .ratelimiter_disabled(true)
            .proxy(endpoint)
            .build(),
    );

    let p1 = DiscordPublisher::new(&http);
    let p2 = DiscordPublisher::new(&http);
    let (r1, r2) = tokio::join!(
        p1.deliver_news_for_guild(&store, &interactions, &gate, guild, &articles, false),
        p2.deliver_news_for_guild(&store, &interactions, &gate, guild, &articles, false),
    );
    local_server.abort();

    assert_eq!(r1.unwrap() + r2.unwrap(), 1);
    assert_eq!(posts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn lfg_v2_card_survives_restart_via_state_store() {
    let tmp = scratch_dir();
    let path = tmp.join("state.json");
    let store = StateStore::load(&path).await;
    let interactions = InteractionStore::new();
    let msg_id = MessageId::new(777_001);

    let mut card = LfgCardState {
        title: "Bandle City Cup".into(),
        ..Default::default()
    };
    InteractionStore::apply_lfg_action(&mut card.slots, "top", UserId::new(10)).unwrap();
    InteractionStore::apply_lfg_action(&mut card.slots, "mid", UserId::new(20)).unwrap();
    interactions
        .save_lfg_card_durable(&store, msg_id, card)
        .await;

    // Имитируем полный рестарт процесса: новые пустые RAM-структуры + чтение с диска
    let reloaded_store = StateStore::load(&path).await;
    let fresh_interactions = InteractionStore::new();
    let mut restored = fresh_interactions
        .load_lfg_card_durable(&reloaded_store, msg_id)
        .await
        .expect("LFG-карточка должна восстановиться из state.json после рестарта");

    assert_eq!(restored.title, "Bandle City Cup");
    assert_eq!(restored.slots.get(&ClashRole::Top), Some(&UserId::new(10)));
    assert_eq!(restored.slots.get(&ClashRole::Mid), Some(&UserId::new(20)));

    InteractionStore::apply_lfg_action(&mut restored.slots, "bot", UserId::new(30)).unwrap();
    assert_eq!(restored.slots.len(), 3);
}

#[tokio::test]
async fn per_game_reset_clears_steam_externalpost_only_for_target_game() {
    let tmp = scratch_dir();
    let store = StateStore::load(tmp.join("state.json")).await;
    let guild = GuildId::new(1);

    let cs2_url =
        "https://steamstore-a.akamaihd.net/news/externalpost/steam_community_announcements/111111";
    let dl_url =
        "https://steamstore-a.akamaihd.net/news/externalpost/steam_community_announcements/222222";

    store
        .mark_game_news_seen(guild, Game::CounterStrike2, cs2_url.into())
        .await
        .unwrap();
    store
        .mark_game_news_seen(guild, Game::Deadlock, dl_url.into())
        .await
        .unwrap();

    store
        .clear_seen_news_for_game(guild, Game::CounterStrike2, |_| false)
        .await
        .unwrap();

    assert!(
        !store
            .is_game_news_seen(guild, Game::CounterStrike2, cs2_url)
            .await
    );
    assert!(store.is_game_news_seen(guild, Game::Deadlock, dl_url).await);
}

#[tokio::test]
async fn unflushed_clash_event_prevents_duplicate_on_disk_failure() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let (sent, mut received) = mpsc::unbounded_channel();
    let local_server = tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let mut stream = BufReader::new(socket);
            let mut start = String::new();
            if stream.read_line(&mut start).await.unwrap() == 0 {
                continue;
            }
            let mut size = 0;
            loop {
                let mut line = String::new();
                if stream.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" {
                    break;
                }
                if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    size = n.trim().parse::<usize>().unwrap();
                }
            }
            let mut payload = vec![0; size];
            stream.read_exact(&mut payload).await.unwrap();
            let scheduled = start.contains("/scheduled-events ");
            sent.send(if scheduled { "event" } else { "message" })
                .unwrap();
            let (status, body) = if scheduled {
                (
                    "200 OK",
                    r#"{"id":"10","guild_id":"1","channel_id":"2","name":"Cup","scheduled_start_time":"2030-01-01T10:00:00Z","privacy_level":2,"status":1,"entity_type":2}"#,
                )
            } else {
                (
                    "503 Service Unavailable",
                    r#"{"code":0,"message":"test outage"}"#,
                )
            };
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            stream
                .get_mut()
                .write_all(response.as_bytes())
                .await
                .unwrap();
        }
    });

    let tmp = scratch_dir();
    let store = StateStore::load(tmp.join("state.json")).await;
    // Ломаем запись state.json, имитируя сбой диска сразу после создания события в Discord
    std::fs::create_dir(tmp.join("state.json.tmp")).unwrap();

    let guild = GuildId::new(1);
    let settings = GuildSettings {
        clash_channel: Some(ChannelId::new(3)),
        clash_voice_channel: Some(ChannelId::new(2)),
        ..Default::default()
    };
    let event = ClashPhaseEvent {
        phase_id: 99,
        cup_title: "DiskFailCup".into(),
        registration_time: Utc::now(),
        start_time: Utc::now() + Span::hours(1),
    };
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let http = HttpBuilder::new("local-fixture")
        .ratelimiter_disabled(true)
        .proxy(endpoint)
        .build();
    let publisher = DiscordPublisher::new(&http);

    for _ in 0..2 {
        let _ = publisher
            .publish_clash_idempotent(guild, &settings, &store, &event)
            .await;
    }

    local_server.abort();
    let mut sequence = Vec::new();
    while let Ok(item) = received.try_recv() {
        sequence.push(item);
    }
    assert_eq!(sequence, ["event", "message", "message"]);
}

#[tokio::test]
async fn linked_lol_profile_survives_restart_and_unlink() {
    let tmp = scratch_dir();
    let path = tmp.join("state.json");
    let store = StateStore::load(&path).await;
    let uid = UserId::new(123_456);

    let linked = LinkedLolProfile {
        game_name: "lolmak".into(),
        tag_line: "noFF".into(),
        platform: "ru".into(),
    };
    store
        .set_user_lol_profile(uid, linked.clone())
        .await
        .unwrap();

    let reloaded = StateStore::load(&path).await;
    assert_eq!(reloaded.get_user_lol_profile(uid).await, Some(linked));

    assert!(reloaded.remove_user_lol_profile(uid).await.unwrap());
    assert!(
        StateStore::load(&path)
            .await
            .get_user_lol_profile(uid)
            .await
            .is_none()
    );
}

#[tokio::test]
async fn clash_does_not_leak_into_lol_news_channel() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);
    let local_server = tokio::spawn(async move {
        while let Ok((_socket, _)) = listener.accept().await {
            hits_srv.fetch_add(1, Ordering::SeqCst);
        }
    });

    let tmp = scratch_dir();
    let store = StateStore::load(tmp.join("state.json")).await;
    let guild = GuildId::new(1);
    let settings = GuildSettings {
        lol_channel: Some(ChannelId::new(3)),
        clash_channel: None,
        clash_voice_channel: None,
        ..Default::default()
    };
    let event = ClashPhaseEvent {
        phase_id: 77,
        cup_title: "IsolatedCup".into(),
        registration_time: Utc::now(),
        start_time: Utc::now() + Span::hours(1),
    };
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let http = HttpBuilder::new("local-fixture")
        .ratelimiter_disabled(true)
        .proxy(endpoint)
        .build();
    let publisher = DiscordPublisher::new(&http);

    publisher
        .publish_clash_idempotent(guild, &settings, &store, &event)
        .await
        .unwrap();
    publisher
        .publish_clash_reminder(&settings, &event)
        .await
        .unwrap();

    local_server.abort();
    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "События Clash не должны отправляться в канал новостей LoL"
    );
}

#[test]
fn game_command_exposes_lol_news_and_lol_clash_subcommand_group() {
    let cmds = poise::builtins::create_application_commands(
        &patchpulse_bot::discord::commands::all_commands(),
    );
    let serialized = serde_json::to_value(&cmds).unwrap();
    let game_cmd = serialized
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "game")
        .expect("Команда /game должна существовать");
    let options = game_cmd["options"].as_array().unwrap();
    let lol_group = options
        .iter()
        .find(|o| o["name"] == "lol")
        .expect("Подгруппа /game lol должна существовать");
    // Discord ApplicationCommandOptionType::SubCommandGroup == 2
    assert_eq!(lol_group["type"], 2);
    let sub_names: Vec<&str> = lol_group["options"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|o| o["name"].as_str())
        .collect();
    assert!(
        sub_names.contains(&"news"),
        "Ожидается /game lol news: {sub_names:?}"
    );
    assert!(
        sub_names.contains(&"clash"),
        "Ожидается /game lol clash: {sub_names:?}"
    );
}
