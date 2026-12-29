# PatchPulse Bot `v0.9.0`

[English](README.md) | **Русский**

Высокопроизводительный Discord-бот на **Rust 2024** (`rustc 1.100+`, постквантовый TLS `aws-lc-rs`) для мониторинга официальных обновлений по **6 играм** (**League of Legends**, **VALORANT**, **Overwatch 2**, **Deadlock**, **Counter-Strike 2** и **Dota 2**), автоматизации турниров **Clash** и сбора состава, а также потоковой голосовой озвучки (TTS) с минимальной задержкой.

- **Сайт:** [slatejournal.xyz](https://slatejournal.xyz)
- **Добавить бота:** [Установить PatchPulse на свой Discord-сервер](https://discord.com/oauth2/authorize?client_id=1280789390100005015)

---

## Возможности

### Игровой мониторинг и карточки Discord
- **6 поддерживаемых игр (без лишних API-ключей):**
  - **League of Legends и VALORANT:** официальные новости Riot Games (`en-us` / `ru-ru`) через общий парсер Next.js CMS с очисткой промо-блоков, автоматической выжимкой из 3-4 пунктов для крупных патчей и `/dev`-статей и RAM-кэшем статей.
  - **Overwatch 2:** двойной источник — официальные патчноуты Blizzard (`overwatch.blizzard.com/{locale}/news/patch-notes/`) + Steam Community Announcements (`appid=2357570`).
  - **Deadlock, Counter-Strike 2 и Dota 2:** единый клиент Steam News API (`appid=1422450`, `730`, `570`) с форматированием разделов и группировкой подряд идущих правок одного героя или карты.
- **Интерактивные карточки Components v2:** компактные карточки с обложкой, приватным окном «Подробнее» для длинных списков изменений, ссылкой на оригинал, кнопкой «Обновить» в `/status` и `/health`, а также опциональными авто-ветками обсуждения.
- **Локализация под каждый сервер (EN / RU):** по умолчанию бот работает на **английском** (`en-us` / `en_US`). Администратор может в один клик переключить сервер на **русский** (`ru-ru` / `ru_RU`) через `/language` или `/setup` — динамически переключаются ответы бота, тексты ошибок, ленты новостей LoL / VALORANT / Overwatch 2, переводы статуса Riot и названия чемпионов из Data Dragon.
- **Турниры Clash и сбор состава:** отдельный текстовый канал для событий Clash через `/game lol clash` (независимо от `/game lol news`), идемпотентное создание, перенос и удаление событий Discord Scheduled Events, напоминания перед стартом и интерактивные карточки `/clash_lfg` по 5 ролям, сохраняющиеся после перезапуска бота.
- **Статус серверов, ротация и профили игроков LoL:** проверка активных инцидентов и техработ (`/status` с фильтрацией архивных, завершённых и непубличных записей), еженедельная бесплатная ротация для всех и для новичков (`/rotation`), интерактивная Components v2 карточка игрока `/profile lol` (ранг Solo/Flex, уровень, испытания, DPM/KDA/KP форма и последние матчи из `match-v5`, топ-4 чемпионов с портретами, ссылки на DPM.lol и League of Graphs + привязка `/profile link`), а также устойчивая к переподключениям WebSocket ротация статуса бота (Rich Presence).

### Голосовой модуль (Low-Latency TTS)
- **Потоковый синтез речи и быстрый failover (`edge-tts-daemon` + `Songbird 0.6`):** локальный HTTP-демон стримит аудио чанками по IPv4 (старт речи ~1.2 сек) в асинхронный RAM-буфер, подавая чистый моно-поток в Songbird без обрывов очередей, с защитой конкурентности и быстрым 4-секундным переключением (5-минутный circuit breaker) на мультиязычные голоса (`en-US-BrianMultilingualNeural`, `en-US-EmmaMultilingualNeural`) при зависании `ru-RU`.
- **Автоподбор языка и RAM-кэш:** кэш последних 150 фраз в оперативной памяти (тексты сообщений никогда не записываются на диск и в логи), автоматическое переключение между английскими (`ChristopherNeural`, `JennyNeural`) и русскими (`DmitryNeural`, `SvetlanaNeural`) голосами с сохранением пола.
- **Озвучка из ЛС и умная очередь:** напишите боту в личные сообщения, находясь в войсе — бот прочитает фразу в канале, не засоряя текстовые чаты (с озвучкой ника отправителя и подавлением повтора чаще раза в 20 секунд). Автоматически выходит из пустых или неактивных комнат.

- **Надёжность ядра и сохранность состояния:** строгая проверка прав в админ- и войс-командах, устойчивость к сбоям Riot API и атомарная запись `state.json` с резервным копированием при повреждении.

### Опциональный read-only Web API
- Слушает строго loopback (`127.0.0.1` / `::1`), принимает только `GET`, проверяет заголовок `X-Internal-Token` в постоянном времени.
- Отдаёт `/api/v1/public/health` и `/api/v1/public/overview?locale=en|ru` с публичным снимком (аптайм, число серверов, новости всех 6 игр, статус, ротация, опциональный `featured_profile`, расписание Clash и локализованный `changelog.json`) — без Discord ID, секретов и текстов TTS.

---

## Команды бота (14)

| Команда | Доступ | Описание |
|---|---|---|
| `/setup` | Админ | Общие настройки сервера: роли для пинга (`patch`, `clash`), доступ к TTS, авто-ветки под патчами и язык сервера |
| `/game` | Админ | Привязка каналов по играм: `/game lol news`, `/game lol clash` (отдельный текстовый канал Clash и опциональный войс), `/game valorant`, `/game overwatch`, `/game deadlock`, `/game cs2`, `/game dota2` и `/game list` |
| `/language` | Админ | Переключение языка сервера (`English` / `Русский`) для интерфейса бота, ошибок и локализованных лент новостей |
| `/news` | Админ | Принудительная проверка или перевыгрузка последних новостей по всем играм или по одной игре (с опциональным сбросом кэша) |
| `/health` | Админ | Приватная диагностика: аптайм, статус Riot API Key, источники Deadlock, RAM-кэш и размер `state.json` |
| `/status` | Всем | Живой статус серверов League of Legends с кнопкой «Обновить» и ссылкой на Riot Status |
| `/rotation` | Всем | Бесплатная ротация чемпионов недели в LoL (основной пул и пул для новичков) |
| `/profile` | Всем | Интерактивная карточка игрока League of Legends (`/profile lol [riot_id] [region] [user]`, `/profile link`, `/profile unlink`) |
| `/clash` | Всем | Расписание ближайших турниров Clash с автоматическим переводом времени в часовой пояс Discord |
| `/clash_lfg` | Сервер | Интерактивная карточка сбора пятёрки по ролям (`Top`, `Jungle`, `Mid`, `Bot`, `Support`) |
| `/say <текст>` | Сервер | Озвучить фразу в вашем текущем голосовом канале |
| `/voice <голос>` | Всем | Выбрать персональный голос TTS (`Дмитрий`, `Светлана`, `Christopher`, `Jenny`) |
| `/stop` | Всем | Мгновенно прервать озвучку и очистить очередь TTS |
| `/leave` | Сервер | Отключить бота от голосового канала |

> **Совет:** помимо команды `/say`, достаточно написать текст напрямую в личные сообщения боту, находясь в голосовом канале сервера.

---

## Переменные окружения (`.env`)

| Переменная | По умолчанию | Описание |
|---|---|---|
| `DISCORD_TOKEN` | *(обязательно)* | Токен Discord-бота |
| `RIOT_API_KEY` | *(обязательно)* | Ключ Riot Games Developer API (для `/status`, `/clash`, `/rotation` и `/profile` в LoL) |
| `RIOT_PLATFORM` | `ru` | Регион платформы Riot (`ru`, `euw1`, `na1` и др.) |
| `RIOT_NEWS_LOCALE` | `en-us` | Резервная локаль новостей (`en-us`, `ru-ru`; на серверах переопределяется через `/language`) |
| `STATE_PATH` | `state.json` | Путь к файлу хранения настроек серверов, LFG-карточек и голосов |
| `POLL_INTERVAL_SECS` | `300` | Интервал проверки патчей и Clash (сек) |
| `PRESENCE_ROTATE_SECS` | `45` | Интервал смены статуса бота (сек) |
| `NEWS_FETCH_LIMIT` | `5` | Количество проверяемых новостей на игру за один цикл |
| `CLASH_REMIND_MINS` | `35` | За сколько минут до старта отправлять напоминание о Clash |
| `TTS_DAEMON_URL` | `http://127.0.0.1:8765/tts` | URL локального HTTP-демона `edge-tts` |
| `TTS_DAEMON_TOKEN` | *(пусто = выкл)* | Опциональный общий токен `X-Internal-Token` для защиты локального `edge-tts-daemon` |
| `EDGE_TTS_BIN` | `edge-tts` | Путь к CLI-бинарнику (резервный фолбэк при недоступности демона) |
| `TTS_RATE` | `+0%` | Темп речи (`+0%` — естественная скорость) |
| `TTS_TIMEOUT_SECS` | `16` | Таймаут генерации речи (сек) |
| `TTS_MAX_CHARS` | `500` | Максимальная длина одного сообщения для озвучки |
| `TTS_IDLE_TIMEOUT_SECS` | `900` | Таймаут автовыхода из неактивного войс-канала (сек) |
| `WEB_API_BIND` | `127.0.0.1:8766` | Loopback-адрес опционального read-only API для сайта |
| `WEB_API_TOKEN` | *(пусто = выкл)* | Длинный случайный токен для включения локального Web API (`X-Internal-Token`) |
| `WEB_DEMO_LOL_PROFILE` | `AevaStyleLol#Hecka` | Профиль LoL (`Name#TAG`) для вкладки `/profile` на сайте (`off` — отключить) |
| `WEB_DEMO_LOL_REGION` | `RIOT_PLATFORM` | Регион для `WEB_DEMO_LOL_PROFILE` (`ru`, `euw1`, `na1` и др.) |

---

## Сборка и деплой

При пуше в ветку `main` GitHub Actions прогоняет `cargo test --locked --all-targets` (Rust 2024 / `rustc 1.100+`) и собирает статический Linux-бинарник (`x86_64-unknown-linux-musl`).

### Развёртывание на VPS (`/opt/patchpulse-bot`)
1. Установить Python-пакет `edge-tts` и запустить systemd-сервис `edge-tts-daemon` (`deploy/tts_daemon.py` на `127.0.0.1:8765`).
2. Заполнить `/opt/patchpulse-bot/.env` по шаблону [`.env.example`](.env.example).
3. Обновить бинарник и перезапустить службу:
   ```bash
   /opt/patchpulse-bot/update.sh
   ```

---

## Правовая информация

PatchPulse Bot isn't endorsed by Riot Games and doesn't reflect the views or opinions of Riot Games or anyone officially involved in producing or managing Riot Games properties. Riot Games, League of Legends, and VALORANT are trademarks or registered trademarks of Riot Games, Inc.

Overwatch is a trademark or registered trademark of Blizzard Entertainment, Inc. Steam, Deadlock, Counter-Strike 2, and Dota 2 are trademarks or registered trademarks of Valve Corporation. PatchPulse Bot is an independent community project and is not affiliated with Riot Games, Blizzard Entertainment, Valve Corporation, or Discord Inc.
