//! Проверка потокового приёма TTS при немедленном и отложенном чтении из очереди.

pub use patchpulse_bot::{config, error, storage};

#[allow(dead_code)]
mod streamed_voice {
    include!("../src/discord/tts.rs");

    use std::io::Read;
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpListener;

    const RESPONSE_SIZE: usize = 256 * 1024;

    async fn measure(delay: Duration) -> usize {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let url = format!("http://{}/tts", listener.local_addr().unwrap());
        let cfg = Config {
            discord_token: String::new(),
            riot_api_key: String::new(),
            riot_platform: String::new(),
            news_locale: String::new(),
            state_path: String::new(),
            poll_interval_secs: 300,
            presence_rotate_secs: 45,
            news_fetch_limit: 5,
            clash_remind_mins: 35,
            edge_tts_bin: String::new(),
            tts_timeout_secs: 2,
            tts_max_chars: 500,
            tts_idle_timeout_secs: 900,
            tts_rate: "+0%".into(),
            tts_daemon_url: url,
            tts_daemon_token: None,
            web_api_bind: "127.0.0.1:8766".into(),
            web_api_token: None,
            web_demo_lol_profile: None,
            web_demo_lol_region: None,
        };
        let tracker = Arc::new(VoiceTracker::new());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let got = socket.read(&mut buf).await.unwrap();
            assert!(got > 0);
            let headers = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\nContent-Length: {RESPONSE_SIZE}\r\nConnection: close\r\n\r\n"
            );
            socket.write_all(headers.as_bytes()).await.unwrap();
            for _ in 0..(RESPONSE_SIZE / 8192) {
                socket.write_all(&[42; 8192]).await.unwrap();
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            socket.shutdown().await.unwrap();
        });
        let input = build_audio_input(&cfg, tracker, TtsVoice::DmitryRu.edge_id(), "test")
            .await
            .unwrap();
        let Input::Live(LiveInput::Raw(mut stream), _) = input else {
            panic!("Ожидается исходный аудиопоток");
        };
        tokio::time::sleep(delay).await;
        let actual = tokio::task::spawn_blocking(move || {
            let mut buf = Vec::new();
            let result = stream.input.read_to_end(&mut buf);
            assert!(result.is_ok(), "Ошибка чтения потока: {result:?}");
            buf.len()
        })
        .await
        .unwrap();
        server.await.unwrap();
        actual
    }

    #[tokio::test]
    async fn buffered_audio_immediate_control() {
        assert_eq!(measure(Duration::ZERO).await, RESPONSE_SIZE);
    }

    #[tokio::test]
    async fn buffered_audio_after_previous_track() {
        // Задержка 7с строго превышает dynamic_ms (5.06с при tts_timeout_secs=2) -
        // гарантированно ловит возврат общего HTTP-таймаута на ожидающем треке.
        assert_eq!(measure(Duration::from_secs(7)).await, RESPONSE_SIZE);
    }

    #[tokio::test]
    async fn aborted_stream_is_not_cached() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let url = format!("http://{}/tts", listener.local_addr().unwrap());
        let cfg = Config {
            discord_token: String::new(),
            riot_api_key: String::new(),
            riot_platform: String::new(),
            news_locale: String::new(),
            state_path: String::new(),
            poll_interval_secs: 300,
            presence_rotate_secs: 45,
            news_fetch_limit: 5,
            clash_remind_mins: 35,
            edge_tts_bin: String::new(),
            tts_timeout_secs: 2,
            tts_max_chars: 500,
            tts_idle_timeout_secs: 900,
            tts_rate: "+0%".into(),
            tts_daemon_url: url,
            tts_daemon_token: None,
            web_api_bind: "127.0.0.1:8766".into(),
            web_api_token: None,
            web_demo_lol_profile: None,
            web_demo_lol_region: None,
        };
        let tracker = Arc::new(VoiceTracker::new());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = socket.read(&mut buf).await.unwrap();
            // Объявляем 64 КБ, но обрываем соединение после 8 КБ
            let headers = "HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\nContent-Length: 65536\r\nConnection: close\r\n\r\n";
            socket.write_all(headers.as_bytes()).await.unwrap();
            socket.write_all(&[7u8; 8192]).await.unwrap();
            let _ = socket.shutdown().await;
        });

        let input = build_audio_input(
            &cfg,
            Arc::clone(&tracker),
            TtsVoice::DmitryRu.edge_id(),
            "aborted",
        )
        .await
        .unwrap();
        let Input::Live(LiveInput::Raw(mut stream), _) = input else {
            panic!("Ожидается исходный аудиопоток");
        };
        let _ = tokio::task::spawn_blocking(move || {
            let mut buf = Vec::new();
            let _ = stream.input.read_to_end(&mut buf);
        })
        .await;
        server.await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;

        let key = cache_key(TtsVoice::DmitryRu.edge_id(), &cfg.tts_rate, "aborted");
        assert!(
            tracker.audio_cache.read().await.get(key).is_none(),
            "Оборванный MP3 не должен попадать в AudioRamCache"
        );
    }
}
