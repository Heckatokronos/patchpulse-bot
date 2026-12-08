# PatchPulse Bot (`patchpulse-bot`)

Асинхронный Discord-бот на Rust с динамической настройкой каналов через слэш-команду `/setup`.

## Возможности
1. **League of Legends**:
   - Статус серверов Riot Games (`status.riotgames.com/lol`)
   - Расписание турниров Clash (`/lol/clash/v1/tournaments`) с автоматическим созданием нативных мероприятий сервера (Scheduled Events) и привязкой к голосовому каналу
   - Новости и патчноуты с `leagueoflegends.com`
2. **Deadlock**:
   - Патчноуты с официального форума Valve (`forums.playdeadlock.com`)
   - Официальные объявления из Steam News API (`AppID 1422450`)

## Слэш-команды
- `/setup` — выбрать текстовые и голосовые каналы сервера для рассылок LoL, Clash и Deadlock (только для администраторов)
- `/clash` — показать ближайшие запланированные турниры Clash
- `/status` — проверить текущий статус серверов League of Legends

## Деплой на VPS

1. Скопируйте `.env.example` в `.env` и впишите `DISCORD_TOKEN` и `RIOT_API_KEY`:
   ```bash
   cp .env.example .env
   ```
2. Соберите релизный бинарник:
   ```bash
   cargo build --release
   ```
3. Запустите через `systemd`:
   ```bash
   sudo cp patchpulse.service /etc/systemd/system/
   sudo systemctl daemon-reload
   sudo systemctl enable --now patchpulse
   sudo journalctl -u patchpulse -f
   ```
4. В Discord на вашем сервере выполните `/setup` и выберите нужные каналы из выпадающего списка.
