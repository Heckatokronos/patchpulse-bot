#!/usr/bin/env bash
set -euo pipefail

APP_DIR="${APP_DIR:-/opt/patchpulse-bot}"
SERVICE_NAME="${SERVICE_NAME:-patchpulse}"
REPO="${REPO:-Heckatokronos/patchpulse-bot}"
BASE_URL="https://github.com/${REPO}/releases/download/latest"
HEALTH_URL="${HEALTH_URL:-http://127.0.0.1:8766/api/v1/public/health}"

cd "$APP_DIR"

TMP_BIN="$(mktemp "${APP_DIR}/patchpulse-bot.new.XXXXXX")"
TMP_SHA="$(mktemp "${APP_DIR}/patchpulse-bot.sha.XXXXXX")"
cleanup() { rm -f "$TMP_BIN" "$TMP_SHA"; }
trap cleanup EXIT

echo "[patchpulse-bot] Скачиваем свежий бинарник и SHA-256..."
curl -fsSL --retry 3 "${BASE_URL}/patchpulse-bot" -o "$TMP_BIN"
curl -fsSL --retry 3 "${BASE_URL}/patchpulse-bot.sha256" -o "$TMP_SHA"

EXPECTED_SHA="$(awk '{print $1}' "$TMP_SHA")"
ACTUAL_SHA="$(sha256sum "$TMP_BIN" | awk '{print $1}')"
if [[ -z "$EXPECTED_SHA" || "$EXPECTED_SHA" != "$ACTUAL_SHA" ]]; then
  echo "[patchpulse-bot] ОШИБКА: не совпала контрольная сумма SHA-256!" >&2
  exit 1
fi

chmod 0755 "$TMP_BIN"
if [[ -f "${APP_DIR}/patchpulse-bot" ]]; then
  cp -a "${APP_DIR}/patchpulse-bot" "${APP_DIR}/patchpulse-bot.prev"
fi

mv -f "$TMP_BIN" "${APP_DIR}/patchpulse-bot"

rollback() {
  echo "[patchpulse-bot] Откатываемся на предыдущую версию..." >&2
  if [[ -f "${APP_DIR}/patchpulse-bot.prev" ]]; then
    mv -f "${APP_DIR}/patchpulse-bot.prev" "${APP_DIR}/patchpulse-bot"
    systemctl restart "$SERVICE_NAME" || true
  fi
  exit 1
}

echo "[patchpulse-bot] Перезапускаем службу ${SERVICE_NAME}..."
if ! systemctl restart "$SERVICE_NAME"; then
  echo "[patchpulse-bot] ОШИБКА: systemctl restart ${SERVICE_NAME} завершился с ошибкой!" >&2
  rollback
fi

sleep 2
if ! systemctl is-active --quiet "$SERVICE_NAME"; then
  echo "[patchpulse-bot] ОШИБКА: служба ${SERVICE_NAME} не поднялась!" >&2
  rollback
fi

if grep -qE '^WEB_API_TOKEN=[^[:space:]#]+' "${APP_DIR}/.env" 2>/dev/null; then
  echo "[patchpulse-bot] Проверяем ${HEALTH_URL}..."
  ok=0
  for _ in $(seq 1 15); do
    if curl -fsS --max-time 2 "$HEALTH_URL" | grep -q '"ok":true'; then
      ok=1
      break
    fi
    sleep 1
  done
  if [[ "$ok" -ne 1 ]]; then
    echo "[patchpulse-bot] ОШИБКА: Web API не прошёл healthcheck!" >&2
    rollback
  fi
fi

echo "[patchpulse-bot] Обновление успешно!"
systemctl status "$SERVICE_NAME" --no-pager --lines=5
