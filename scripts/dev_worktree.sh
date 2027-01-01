#!/usr/bin/env bash
set -euo pipefail

# Isolated dev launcher for the current worktree (backend + macOS client).
# Usage:
#   scripts/dev_worktree.sh [start|stop|status]
#
# Optional env overrides:
#   PORT=18092 ADMIN_PORT=19092 REDIS_DB=7 POSTGRES_PORT=5433 REDIS_PORT=6380

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
ROOT_DIR="$(cd "$SCRIPT_DIR/.." && pwd -P)"
WORKTREE_NAME="$(basename "$ROOT_DIR")"
WORKTREE_SLUG="$(printf '%s' "$WORKTREE_NAME" | tr '[:upper:]-.' '[:lower:]__' | tr -cd 'a-z0-9_')"
WORKTREE_SLUG="${WORKTREE_SLUG:-default}"

STATE_DIR="$ROOT_DIR/.data/dev-worktree"
ENV_FILE="$STATE_DIR/env"
BACKEND_PID_FILE="$STATE_DIR/backend.pid"
CLIENT_PID_FILE="$STATE_DIR/client.pid"
BACKEND_LOG="$STATE_DIR/backend.log"
CLIENT_LOG="$STATE_DIR/client.log"

mkdir -p "$STATE_DIR"

POSTGRES_HOST="${POSTGRES_HOST:-127.0.0.1}"
POSTGRES_PORT="${POSTGRES_PORT:-5433}"
POSTGRES_USER="${POSTGRES_USER:-omachat}"
POSTGRES_PASSWORD="${POSTGRES_PASSWORD:-omachat}"
POSTGRES_CONTAINER="${POSTGRES_CONTAINER:-oarchat-postgres}"
DB_NAME="${DB_NAME:-omachat_${WORKTREE_SLUG}}"

if [[ ! "$DB_NAME" =~ ^[a-zA-Z_][a-zA-Z0-9_]*$ ]]; then
  echo "ERROR: Invalid DB_NAME '$DB_NAME' (must match ^[a-zA-Z_][a-zA-Z0-9_]*\$)" >&2
  exit 1
fi

REDIS_HOST="${REDIS_HOST:-127.0.0.1}"
REDIS_PORT="${REDIS_PORT:-6380}"
REDIS_DB="${REDIS_DB:-7}"

is_pid_running() {
  local pid="$1"
  [[ -n "$pid" ]] && kill -0 "$pid" 2>/dev/null
}

port_in_use() {
  local port="$1"
  if command -v lsof >/dev/null 2>&1; then
    lsof -iTCP:"$port" -sTCP:LISTEN -P -n >/dev/null 2>&1
  else
    ss -tlnH "sport = :$port" 2>/dev/null | grep -q .
  fi
}

DEV_PROC_RE='(^|/)(oarchat-server|nsh-app-oarchat-(nshm|rust)-(macos|linux|desktop)(-host)?)([[:space:]]|$)|(^|[[:space:]]|/)(nsh[[:space:]]+run[[:space:]]+apps/oarchat|cargo[[:space:]]+run[[:space:]]+-p[[:space:]]+oarchat-server)([[:space:]]|$)'
DEV_BIN_RE='(^|/)(oarchat-server|nsh-app-oarchat-(nshm|rust)-(macos|linux|desktop)(-host)?)([[:space:]]|$)'

pid_belongs_to_worktree() {
  local pid="$1"
  local cmd
  cmd="$(ps -o command= -p "$pid" 2>/dev/null || true)"
  [[ -n "$cmd" ]] || return 1
  if [[ ! "$cmd" =~ $DEV_PROC_RE ]]; then
    return 1
  fi
  if [[ "$cmd" == "$ROOT_DIR/"* ]]; then
    return 0
  fi
  local cwd=""
  if [[ -L "/proc/$pid/cwd" ]]; then
    cwd="$(readlink -f "/proc/$pid/cwd" 2>/dev/null || true)"
  elif command -v lsof >/dev/null 2>&1; then
    cwd="$(lsof -a -p "$pid" -d cwd -Fn 2>/dev/null | sed -n 's/^n//p' | head -n 1 || true)"
  fi
  if [[ "$cwd" == "$ROOT_DIR" || "$cwd" == "$ROOT_DIR/"* ]]; then
    return 0
  fi
  return 1
}

collect_descendants() {
  local pid="$1"
  local children
  children="$(pgrep -P "$pid" 2>/dev/null || true)"
  for child in $children; do
    collect_descendants "$child"
    printf '%s\n' "$child"
  done
}

terminate_pid_tree() {
  local root_pid="$1"
  if ! is_pid_running "$root_pid"; then
    return 0
  fi
  if ! pid_belongs_to_worktree "$root_pid"; then
    return 0
  fi
  local targets=()
  local child
  while IFS= read -r child; do
    [[ -n "$child" ]] && targets+=("$child")
  done < <(collect_descendants "$root_pid")
  targets+=("$root_pid")

  for p in "${targets[@]}"; do
    if is_pid_running "$p"; then
      kill -TERM "$p" 2>/dev/null || true
    fi
  done

  local i
  for i in $(seq 1 25); do
    local any_alive=0
    for p in "${targets[@]}"; do
      if is_pid_running "$p"; then
        any_alive=1
        break
      fi
    done
    if [[ "$any_alive" -eq 0 ]]; then
      return 0
    fi
    sleep 0.2
  done

  for p in "${targets[@]}"; do
    if is_pid_running "$p"; then
      kill -KILL "$p" 2>/dev/null || true
    fi
  done
}

stop_worktree() {
  local stopped=0
  for pf in "$CLIENT_PID_FILE" "$BACKEND_PID_FILE"; do
    if [[ -f "$pf" ]]; then
      local pid
      pid="$(cat "$pf" 2>/dev/null || true)"
      if [[ "$pid" =~ ^[0-9]+$ ]] && is_pid_running "$pid" && pid_belongs_to_worktree "$pid"; then
        terminate_pid_tree "$pid"
        stopped=1
      fi
      rm -f "$pf"
    fi
  done

  # Fallback: only kill lingering processes whose executable path starts with THIS worktree
  local pid cmd
  while read -r pid cmd; do
    [[ -n "$pid" ]] || continue
    if [[ "$pid" =~ ^[0-9]+$ ]] \
      && [[ "$pid" -ne "$$" ]] \
      && [[ "$pid" -ne "$PPID" ]] \
      && [[ "$cmd" == "$ROOT_DIR/"* ]] \
      && [[ "$cmd" =~ $DEV_BIN_RE ]] \
      && is_pid_running "$pid" \
      && pid_belongs_to_worktree "$pid"; then
      terminate_pid_tree "$pid"
      stopped=1
    fi
  done < <(ps -eo pid=,command= || true)

  if [[ "$stopped" -eq 1 ]]; then
    echo "Stopped previous dev processes for worktree: $WORKTREE_NAME"
  fi
}

load_saved_ports() {
  SAVED_PORT=""
  SAVED_ADMIN_PORT=""
  if [[ -f "$ENV_FILE" ]]; then
    local line
    while IFS= read -r line || [[ -n "$line" ]]; do
      if [[ "$line" =~ ^SAVED_PORT=([0-9]+)$ ]]; then
        SAVED_PORT="${BASH_REMATCH[1]}"
      elif [[ "$line" =~ ^SAVED_ADMIN_PORT=([0-9]+)$ ]]; then
        SAVED_ADMIN_PORT="${BASH_REMATCH[1]}"
      fi
    done <"$ENV_FILE"
  fi
}

validate_port() {
  local label="$1"
  local port="$2"
  if [[ ! "$port" =~ ^[1-9][0-9]*$ ]] || (( port < 1024 || port > 65535 )); then
    echo "ERROR: Invalid $label '$port' (must be an integer in 1024..=65535)" >&2
    exit 1
  fi
}

pick_ports() {
  load_saved_ports

  local api_port="${PORT:-${SAVED_PORT:-18092}}"
  local admin_port="${ADMIN_PORT:-${SAVED_ADMIN_PORT:-19092}}"

  validate_port "PORT" "$api_port"
  validate_port "ADMIN_PORT" "$admin_port"

  while port_in_use "$api_port" || port_in_use "$admin_port" || [[ "$api_port" -eq "$admin_port" ]]; do
    if port_in_use "$api_port"; then
      api_port=$((api_port + 1))
    fi
    if port_in_use "$admin_port" || [[ "$admin_port" -eq "$api_port" ]]; then
      admin_port=$((admin_port + 1))
    fi
    validate_port "PORT" "$api_port"
    validate_port "ADMIN_PORT" "$admin_port"
  done

  PORT="$api_port"
  ADMIN_PORT="$admin_port"

  cat >"$ENV_FILE" <<EOF
SAVED_PORT=$PORT
SAVED_ADMIN_PORT=$ADMIN_PORT
EOF
}

ensure_database() {
  if docker ps --format '{{.Names}}' 2>/dev/null | grep -qx "$POSTGRES_CONTAINER"; then
    if ! docker exec -i "$POSTGRES_CONTAINER" psql -v ON_ERROR_STOP=1 -v db_name="$DB_NAME" -U "$POSTGRES_USER" -d postgres -tA <<'SQL' | grep -qx 1; then
SELECT 1 FROM pg_database WHERE datname = :'db_name';
SQL
      echo "Creating isolated database: $DB_NAME"
      docker exec -i "$POSTGRES_CONTAINER" psql -v ON_ERROR_STOP=1 -v db_name="$DB_NAME" -U "$POSTGRES_USER" -d postgres <<'SQL' >/dev/null
CREATE DATABASE :"db_name";
SQL
    fi
  else
    echo "WARNING: Docker container '$POSTGRES_CONTAINER' not found; assuming Postgres is reachable at $POSTGRES_HOST:$POSTGRES_PORT/$DB_NAME" >&2
  fi
}

status_worktree() {
  load_saved_ports
  echo "Worktree: $WORKTREE_NAME ($ROOT_DIR)"
  echo "Database: $DB_NAME | Redis DB: /$REDIS_DB"
  echo "API Port: ${SAVED_PORT:-unset} | Admin Port: ${SAVED_ADMIN_PORT:-unset}"
  if [[ -f "$BACKEND_PID_FILE" ]] && is_pid_running "$(cat "$BACKEND_PID_FILE")"; then
    echo "Backend:  RUNNING (pid $(cat "$BACKEND_PID_FILE")) -> $BACKEND_LOG"
  else
    echo "Backend:  STOPPED"
  fi
  if [[ -f "$CLIENT_PID_FILE" ]] && is_pid_running "$(cat "$CLIENT_PID_FILE")"; then
    echo "Client:   RUNNING (pid $(cat "$CLIENT_PID_FILE")) -> $CLIENT_LOG"
  else
    echo "Client:   STOPPED"
  fi
}

start_worktree() {
  stop_worktree
  pick_ports
  ensure_database

  local files_dir="$ROOT_DIR/.data/files-${WORKTREE_SLUG}"
  local jwt_secret="${JWT_SECRET:-dev-${WORKTREE_NAME}-secret-key-at-least-32-chars-long}"
  mkdir -p "$files_dir"

  echo "Starting latest backend for $WORKTREE_NAME on http://127.0.0.1:$PORT (admin: 127.0.0.1:$ADMIN_PORT)..."
  (
    cd "$ROOT_DIR"
    exec nohup env \
      APP_ENV=development \
      PORT="$PORT" \
      OARCHAT_ADMIN_BIND="127.0.0.1:$ADMIN_PORT" \
      APP_BASE_URL="http://127.0.0.1:$PORT" \
      DATABASE_URL="postgres://${POSTGRES_USER}:${POSTGRES_PASSWORD}@${POSTGRES_HOST}:${POSTGRES_PORT}/${DB_NAME}" \
      REDIS_URL="redis://${REDIS_HOST}:${REDIS_PORT}/${REDIS_DB}" \
      JWT_SECRET="$jwt_secret" \
      SEED_DEMO=true \
      FILES_DIR="$files_dir" \
      cargo run -p oarchat-server --features require-ops-dist
  ) </dev/null >"$BACKEND_LOG" 2>&1 &
  echo $! >"$BACKEND_PID_FILE"

  local client_target="${CLIENT_TARGET:-$(uname -s | tr '[:upper:]' '[:lower:]' | sed 's/^darwin$/macos/')}"
  local xdg_data_home="$STATE_DIR/xdg-data"
  local xdg_cache_home="$STATE_DIR/xdg-cache"
  local pilot_runner_dir="$STATE_DIR/pilot-runner"
  mkdir -p "$xdg_data_home" "$xdg_cache_home" "$pilot_runner_dir"

  echo "Starting latest $client_target client for $WORKTREE_NAME -> http://127.0.0.1:$PORT..."
  echo "  Isolated client data: $xdg_data_home"
  echo "  Isolated pilot runner: $pilot_runner_dir"
  (
    cd "$ROOT_DIR"
    exec nohup env \
      OARCHAT_API_BASE_URL="http://127.0.0.1:$PORT" \
      OARCHAT_DATA_DIR="$xdg_data_home" \
      XDG_DATA_HOME="$xdg_data_home" \
      XDG_CACHE_HOME="$xdg_cache_home" \
      OARCHAT_RUNNER_CONFIG_DIR="$pilot_runner_dir" \
      nsh run apps/oarchat --target "$client_target"
  ) </dev/null >"$CLIENT_LOG" 2>&1 &
  echo $! >"$CLIENT_PID_FILE"

  echo ""
  echo "Launched in background:"
  echo "  Backend PID: $(cat "$BACKEND_PID_FILE")  Log: $BACKEND_LOG"
  echo "  Client  PID: $(cat "$CLIENT_PID_FILE")  Log: $CLIENT_LOG"
  echo "  API URL:     http://127.0.0.1:$PORT"
  echo "  Admin URL:   http://127.0.0.1:$ADMIN_PORT"
  echo "  Database:    $DB_NAME"
  echo "  Stop cmd:    scripts/dev_worktree.sh stop"
}

case "${1:-start}" in
  start)  start_worktree ;;
  stop)   stop_worktree ;;
  status) status_worktree ;;
  *)
    echo "Usage: $0 [start|stop|status]" >&2
    exit 1
    ;;
esac
