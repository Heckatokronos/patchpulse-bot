# PatchPulse Bot `v0.9.0`

**English** | [Русский](README.ru.md)

High-performance Discord bot written in **Rust 2024** (`rustc 1.100+`, `aws-lc-rs` post-quantum TLS) for tracking official updates across **6 games** (**League of Legends**, **VALORANT**, **Overwatch 2**, **Deadlock**, **Counter-Strike 2**, and **Dota 2**), automating **Clash** tournaments & 5-stack LFG cards, and streaming low-latency voice **TTS**.

- **Website:** [slatejournal.xyz](https://slatejournal.xyz)
- **Invite Bot:** [Add PatchPulse to your Discord server](https://discord.com/oauth2/authorize?client_id=1280789390100005015)

---

## Features

### Game Monitoring & Discord Cards
- **6 Supported Games (Zero Extra API Keys):**
  - **League of Legends & VALORANT:** official Riot Games news (`en-us` / `ru-ru`) via shared Next.js CMS parser with promo/CTA stripping, automatic 3-4 bullet highlights for long patches and `/dev` blogs, and RAM article caching.
  - **Overwatch 2:** dual-source feed combining Blizzard's official retail patch notes (`overwatch.blizzard.com/{locale}/news/patch-notes/`) and Steam Community Announcements (`appid=2357570`).
  - **Deadlock, Counter-Strike 2 & Dota 2:** unified Steam News API (`appid=1422450`, `730`, `570`) with native section headings and consecutive hero/map change grouping.
- **Interactive Discord Components v2:** compact cards with cover art, a `Read more` ephemeral modal for long changelogs, direct source links, in-place refresh buttons on `/status` and `/health`, and optional auto-threads for major patches.
- **Per-Server Localization (EN / RU):** defaults to **English** (`en-us` / `en_US`). Admins can switch any server to **Russian** (`ru-ru` / `ru_RU`) anytime via `/language` or `/setup`, dynamically switching bot replies, localized error messages, LoL / VALORANT / Overwatch 2 feeds, Riot server status translations, and Data Dragon champion names.
- **Clash Automation & LFG:** routes Clash announcements to a dedicated channel via `/game lol clash` (separate from `/game lol news`), idempotently creates, reschedules, and cancels Discord Scheduled Events for Clash phases, posts lock-in reminders, and provides persistent `/clash_lfg` 5-role signup cards that survive bot restarts.
- **Live Server Status, Champion Rotation & Player Profiles:** `/status` for active Riot incidents & maintenance notices (filtering out archived, completed, and non-public entries), `/rotation` for weekly free standard and new-player champion pools, `/profile lol` for interactive Components v2 League of Legends stat cards (Solo/Flex rank, level, challenges, DPM/KDA/KP recent form & match history via `match-v5`, top-4 mastery with portraits, plus DPM.lol & League of Graphs links and `/profile link`), and reconnect-safe rotating Rich Presence with live patch numbers.

### Low-Latency Voice TTS
- **Streaming Synthesis & Automatic Failover (`edge-tts-daemon` + `Songbird 0.6`):** local HTTP daemon streams audio chunks over IPv4 (`~1.2s` start latency) into an async RAM buffer feeding Songbird's mono voice pipeline, with concurrency guards and a fast 4-second failover + 5-minute circuit breaker to US Multilingual Neural voices (`en-US-BrianMultilingualNeural`, `en-US-EmmaMultilingualNeural`) whenever `ru-RU` voices stall.
- **Smart Language Switching & RAM Cache:** caches the latest 150 phrases in memory (never written to disk or logs) and automatically switches between English (`ChristopherNeural`, `JennyNeural`) and Russian (`DmitryNeural`, `SvetlanaNeural`) voices while preserving gender.
- **DM-to-Voice & Queue Management:** DM the bot while in voice to speak directly without cluttering text channels (announces sender nickname with 20s deduplication). Automatically leaves empty or idle channels.

- **Hardened Core & Persistence:** explicit guild permission checks on admin/voice flows, Riot API backoff/resilience, and atomic `state.json` persistence with automatic corrupt-file backup.

### Optional Read-Only Web API
- Strictly bound to loopback (`127.0.0.1` / `::1`), `GET`-only, protected by constant-time `X-Internal-Token` verification.
- Serves `/api/v1/public/health` and `/api/v1/public/overview?locale=en|ru` with sanitized public snapshots (uptime, server count, all 6 game feeds, status alerts, rotation, optional `featured_profile`, Clash schedule, and localized `changelog.json`) and **zero** Discord IDs, secrets, or TTS content.

---

## Slash Commands (14)

| Command | Access | Description |
|---|---|---|
| `/setup` | Admin | Server-wide settings: ping roles (`patch`, `clash`), TTS access role, auto-threads, and server language |
| `/game` | Admin | Per-game channel binding: `/game lol news`, `/game lol clash` (dedicated Clash text & optional voice channel), `/game valorant`, `/game overwatch`, `/game deadlock`, `/game cs2`, `/game dota2`, and `/game list` |
| `/language` | Admin | Switch server language (`English` / `Russian`) for bot UI, error messages, and localized game feeds |
| `/news` | Admin | Manually check or repost the latest updates for all games or a single game (with optional per-game cache reset) |
| `/health` | Admin | Ephemeral diagnostics: uptime, Riot API key health, Deadlock feed status, RAM cache, and `state.json` size |
| `/status` | Everyone | Live League of Legends server status with an inline Refresh button and Riot Status link |
| `/rotation` | Everyone | Weekly free League of Legends champion rotation (main pool & new-player pool) |
| `/profile` | Everyone | Interactive League of Legends profile card (`/profile lol [riot_id] [region] [user]`, `/profile link`, `/profile unlink`) |
| `/clash` | Everyone | Upcoming Clash tournament schedule with automatic Discord local timestamps |
| `/clash_lfg` | Server | Interactive 5-role Clash signup card (`Top`, `Jungle`, `Mid`, `Bot`, `Support`) |
| `/say <text>` | Server | Speak a phrase in your current voice channel |
| `/voice <preset>` | Everyone | Select your personal TTS voice (`Dmitry`, `Svetlana`, `Christopher`, `Jenny`) |
| `/stop` | Everyone | Immediately stop TTS playback and clear your queue |
| `/leave` | Server | Disconnect the bot from the voice channel |

> **Tip:** Besides `/say`, you can message the bot directly in DMs while sitting in a voice channel.

---

## Environment Variables (`.env`)

| Variable | Default | Description |
|---|---|---|
| `DISCORD_TOKEN` | *(required)* | Discord bot token |
| `RIOT_API_KEY` | *(required)* | Riot Games Developer API key (used for LoL `/status`, `/clash`, `/rotation`, and `/profile`) |
| `RIOT_PLATFORM` | `ru` | Riot platform routing region (`ru`, `euw1`, `na1`, etc.) |
| `RIOT_NEWS_LOCALE` | `en-us` | Fallback Riot news locale (`en-us`, `ru-ru`, etc.; overridden per server via `/language`) |
| `STATE_PATH` | `state.json` | Path to persistent JSON state file |
| `POLL_INTERVAL_SECS` | `300` | Background polling interval in seconds |
| `PRESENCE_ROTATE_SECS` | `45` | Bot status rotation interval in seconds |
| `NEWS_FETCH_LIMIT` | `5` | Max articles checked per game per cycle |
| `CLASH_REMIND_MINS` | `35` | Minutes before Clash start to send a reminder |
| `TTS_DAEMON_URL` | `http://127.0.0.1:8765/tts` | Local `edge-tts-daemon` HTTP endpoint |
| `TTS_DAEMON_TOKEN` | *(empty = off)* | Optional shared `X-Internal-Token` secret protecting local `edge-tts-daemon` |
| `EDGE_TTS_BIN` | `edge-tts` | Fallback CLI binary path if the daemon is unreachable |
| `TTS_RATE` | `+0%` | Speech rate adjustment |
| `TTS_TIMEOUT_SECS` | `16` | Speech synthesis timeout in seconds |
| `TTS_MAX_CHARS` | `500` | Maximum message length for TTS |
| `TTS_IDLE_TIMEOUT_SECS` | `900` | Auto-disconnect timeout for idle voice channels (seconds) |
| `WEB_API_BIND` | `127.0.0.1:8766` | Loopback bind address for optional read-only site API |
| `WEB_API_TOKEN` | *(empty = off)* | Long random secret enabling the local read-only Web API (`X-Internal-Token`) |
| `WEB_DEMO_LOL_PROFILE` | `AevaStyleLol#Hecka` | Featured LoL Riot ID (`Name#TAG`) for the site `/profile` preview (`off` to disable) |
| `WEB_DEMO_LOL_REGION` | `RIOT_PLATFORM` | Region code for `WEB_DEMO_LOL_PROFILE` (`ru`, `euw1`, `na1`, etc.) |

---

## Build & Deployment

Every push to `main` runs `cargo test --locked --all-targets` (Rust 2024 / `rustc 1.100+`) and builds a static Linux binary (`x86_64-unknown-linux-musl`) via GitHub Actions.

### VPS Setup (`/opt/patchpulse-bot`)
1. Install Python package `edge-tts` and run `deploy/tts_daemon.py` as systemd service `edge-tts-daemon` on `127.0.0.1:8765`.
2. Create `/opt/patchpulse-bot/.env` based on [`.env.example`](.env.example).
3. Update the binary and restart the service:
   ```bash
   /opt/patchpulse-bot/update.sh
   ```

---

## Legal Notice

PatchPulse Bot isn't endorsed by Riot Games and doesn't reflect the views or opinions of Riot Games or anyone officially involved in producing or managing Riot Games properties. Riot Games, League of Legends, and VALORANT are trademarks or registered trademarks of Riot Games, Inc.

Overwatch is a trademark or registered trademark of Blizzard Entertainment, Inc. Steam, Deadlock, Counter-Strike 2, and Dota 2 are trademarks or registered trademarks of Valve Corporation. PatchPulse Bot is an independent community project and is not affiliated with Riot Games, Blizzard Entertainment, Valve Corporation, or Discord Inc.
