#!/usr/bin/env bash
# OarChat Daily Offsite Encrypted Backup Script (PostgreSQL 16 + Optional Local Attachments)
# - Strict `set -euo pipefail`, `umask 077`, single-instance lock, and automatic temp cleanup.
# - Encrypts archives via OpenSSL AES-256-CBC + PBKDF2-SHA256 (zero secrets passed in argv).
# - Writes SHA-256 digest + JSON manifest and uploads to Cloudflare R2 (EU) / S3 via awscli or rclone.
# - Retains 30 daily snapshots + 12 monthly snapshots (1st of each month) and sends webhook/mail alert on failure.

set -euo pipefail
umask 077

SCRIPT_NAME="$(basename "$0")"
ENV_FILE="${BACKUP_ENV_FILE:-/etc/oarchat/backup.env}"
if [[ -f "$ENV_FILE" ]]; then
  # shellcheck disable=SC1090
  source "$ENV_FILE"
fi

: "${BACKUP_ENCRYPTION_KEY_FILE:=}"
: "${BACKUP_ENCRYPTION_KEY:=}"
: "${DATABASE_URL:=}"
: "${BACKUP_LOCAL_DIR:=/var/backups/oarchat}"
: "${BACKUP_ATTACHMENTS_DIR:=}"
: "${BACKUP_REMOTE_TOOL:=none}"       # none | aws | rclone
: "${BACKUP_S3_URI:=}"                # e.g. s3://oarchat-eu-backups/prod
: "${BACKUP_S3_ENDPOINT_URL:=}"       # e.g. https://<account>.eu.r2.cloudflarestorage.com
: "${BACKUP_RCLONE_REMOTE:=}"         # e.g. r2-eu:oarchat-eu-backups/prod
: "${BACKUP_DAILY_RETENTION_DAYS:=30}"
: "${BACKUP_MONTHLY_RETENTION_MONTHS:=12}"
: "${BACKUP_ALERT_WEBHOOK_URL:=}"
: "${BACKUP_ALERT_EMAIL:=}"
: "${BACKUP_LOCK_FILE:=${BACKUP_LOCAL_DIR}/.oarchat-backup.flock}"
: "${BACKUP_SKIP_PG_DUMP:=0}"         # set to 1 only for offline encryption self-tests

TMP_DIR=""
LOCK_ACQUIRED=0
LOCK_USING_FLOCK=0

log() {
  printf '[%s] [%s] %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$SCRIPT_NAME" "$*" >&2
}

send_alert() {
  local severity="$1"
  local message="$2"
  local host
  host="$(hostname -f 2>/dev/null || hostname)"

  if [[ -n "$BACKUP_ALERT_WEBHOOK_URL" ]] && command -v curl >/dev/null 2>&1; then
    local payload
    payload="$(printf '{"username":"OarChat Backup","text":"[%s] Host %s: %s"}' \
      "$severity" "$host" "${message//\"/\'}")"
    curl -fsS --max-time 10 -H 'Content-Type: application/json' \
      -d "$payload" "$BACKUP_ALERT_WEBHOOK_URL" >/dev/null 2>&1 || true
  fi

  if [[ -n "$BACKUP_ALERT_EMAIL" ]] && command -v mail >/dev/null 2>&1; then
    printf '%s\n' "$message" | mail -s "[OarChat Backup ${severity}] ${host}" "$BACKUP_ALERT_EMAIL" || true
  fi
}

cleanup() {
  local rc=$?
  if [[ -n "$TMP_DIR" && -d "$TMP_DIR" ]]; then
    rm -rf "$TMP_DIR"
  fi
  if [[ "$LOCK_ACQUIRED" -eq 1 && "$LOCK_USING_FLOCK" -eq 0 && -d "${BACKUP_LOCK_FILE}.d" ]]; then
    rm -f "${BACKUP_LOCK_FILE}.d/pid" 2>/dev/null || true
    rmdir "${BACKUP_LOCK_FILE}.d" 2>/dev/null || true
  fi
  if [[ "$rc" -ne 0 ]]; then
    log "ERROR: Backup failed with exit code ${rc}"
    send_alert "ERROR" "Daily encrypted backup failed with exit code ${rc}"
  fi
  exit "$rc"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

acquire_lock() {
  mkdir -p "$(dirname "$BACKUP_LOCK_FILE")"
  if command -v flock >/dev/null 2>&1; then
    exec 9>"$BACKUP_LOCK_FILE"
    if ! flock -n 9; then
      log "Another backup run is already active (lock: ${BACKUP_LOCK_FILE}); exiting."
      exit 1
    fi
    LOCK_USING_FLOCK=1
    LOCK_ACQUIRED=1
    return 0
  fi
  local fallback_dir="${BACKUP_LOCK_FILE}.d"
  if mkdir "$fallback_dir" 2>/dev/null; then
    printf '%s\n' "$$" > "${fallback_dir}/pid"
    LOCK_ACQUIRED=1
    return 0
  fi
  # Reclaim stale fallback lock if the owning PID no longer exists
  if [[ -f "${fallback_dir}/pid" ]]; then
    local old_pid
    old_pid="$(cat "${fallback_dir}/pid" 2>/dev/null || true)"
    if [[ -n "$old_pid" ]] && ! kill -0 "$old_pid" 2>/dev/null; then
      rm -rf "$fallback_dir"
      if mkdir "$fallback_dir" 2>/dev/null; then
        printf '%s\n' "$$" > "${fallback_dir}/pid"
        LOCK_ACQUIRED=1
        return 0
      fi
    fi
  fi
  log "Another backup run is already active (lock: ${fallback_dir}); exiting."
  exit 1
}

sha256_file() {
  local target="$1"
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$target" | awk '{print $1}'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$target" | awk '{print $1}'
  else
    openssl dgst -sha256 "$target" | awk '{print $NF}'
  fi
}

encrypt_file() {
  local src="$1"
  local dst="$2"
  local pass_file="$3"
  if openssl enc -aes-256-cbc -pbkdf2 -iter 600000 -salt -md sha256 \
      -in "$src" -out "$dst" -pass "file:${pass_file}" 2>/dev/null; then
    return 0
  fi
  # Compatibility fallback for older LibreSSL builds lacking -iter
  openssl enc -aes-256-cbc -pbkdf2 -salt -md sha256 \
    -in "$src" -out "$dst" -pass "file:${pass_file}"
}

resolve_passphrase_file() {
  local out_file="$1"
  if [[ -n "$BACKUP_ENCRYPTION_KEY_FILE" ]]; then
    if [[ ! -r "$BACKUP_ENCRYPTION_KEY_FILE" ]]; then
      log "BACKUP_ENCRYPTION_KEY_FILE is not readable: ${BACKUP_ENCRYPTION_KEY_FILE}"
      exit 1
    fi
    tr -d '\r\n' < "$BACKUP_ENCRYPTION_KEY_FILE" > "$out_file"
  elif [[ -n "$BACKUP_ENCRYPTION_KEY" ]]; then
    printf '%s' "$BACKUP_ENCRYPTION_KEY" | tr -d '\r\n' > "$out_file"
  else
    log "Missing BACKUP_ENCRYPTION_KEY_FILE or BACKUP_ENCRYPTION_KEY"
    exit 1
  fi
  chmod 600 "$out_file"
  if [[ ! -s "$out_file" ]]; then
    log "Encryption key material must not be empty"
    exit 1
  fi
}

upload_artifact() {
  local local_file="$1"
  local rel_name="$2"
  case "$BACKUP_REMOTE_TOOL" in
    none)
      return 0
      ;;
    aws)
      [[ -n "$BACKUP_S3_URI" ]] || { log "BACKUP_S3_URI required for aws upload"; exit 1; }
      local dest="${BACKUP_S3_URI%/}/${rel_name}"
      local extra=()
      if [[ -n "$BACKUP_S3_ENDPOINT_URL" ]]; then
        extra+=(--endpoint-url "$BACKUP_S3_ENDPOINT_URL")
      fi
      aws s3 cp "${extra[@]}" "$local_file" "$dest" --only-show-errors
      ;;
    rclone)
      [[ -n "$BACKUP_RCLONE_REMOTE" ]] || { log "BACKUP_RCLONE_REMOTE required for rclone upload"; exit 1; }
      rclone copyto "$local_file" "${BACKUP_RCLONE_REMOTE%/}/${rel_name}"
      ;;
    *)
      log "Unsupported BACKUP_REMOTE_TOOL: ${BACKUP_REMOTE_TOOL}"
      exit 1
      ;;
  esac
}

prune_local_tier() {
  local dir="$1"
  local keep_days="$2"
  if [[ -d "$dir" ]]; then
    find "$dir" -maxdepth 1 -type f -name 'oarchat-backup-*' -mtime "+${keep_days}" -delete || true
  fi
}

main() {
  acquire_lock

  if [[ "$BACKUP_SKIP_PG_DUMP" != "1" && -z "$DATABASE_URL" ]]; then
    log "DATABASE_URL is required unless BACKUP_SKIP_PG_DUMP=1"
    exit 1
  fi

  TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/oarchat-backup.XXXXXX")"
  chmod 700 "$TMP_DIR"

  local pass_file="${TMP_DIR}/pass.key"
  resolve_passphrase_file "$pass_file"

  local utc_ts utc_day tier
  utc_ts="$(date -u +%Y%m%dT%H%M%SZ)"
  utc_day="$(date -u +%d)"
  tier="daily"
  if [[ "$utc_day" == "01" ]]; then
    tier="monthly"
  fi

  local stage_dir="${TMP_DIR}/payload"
  mkdir -p "$stage_dir"

  local pg_dump_included="false"
  if [[ "$BACKUP_SKIP_PG_DUMP" == "1" ]]; then
    printf 'oarchat-backup-selftest-%s\n' "$utc_ts" > "${stage_dir}/selftest.txt"
  else
    log "Running pg_dump (custom format)..."
    PGDATABASE="$DATABASE_URL" pg_dump --format=custom --no-owner --no-privileges \
      --file="${stage_dir}/database.dump"
    pg_dump_included="true"
  fi

  local attachments_included="false"
  if [[ -n "$BACKUP_ATTACHMENTS_DIR" && -d "$BACKUP_ATTACHMENTS_DIR" ]]; then
    log "Archiving local attachments from ${BACKUP_ATTACHMENTS_DIR}..."
    tar -C "$BACKUP_ATTACHMENTS_DIR" -cf "${stage_dir}/attachments.tar" .
    attachments_included="true"
  fi

  local base_name="oarchat-backup-${utc_ts}"
  local raw_tar="${TMP_DIR}/${base_name}.tar.gz"
  local enc_file="${TMP_DIR}/${base_name}.tar.gz.enc"
  local sha_file="${TMP_DIR}/${base_name}.tar.gz.enc.sha256"
  local manifest_file="${TMP_DIR}/${base_name}.manifest.json"

  tar -C "$stage_dir" -czf "$raw_tar" .
  log "Encrypting archive with AES-256-CBC + PBKDF2-SHA256..."
  encrypt_file "$raw_tar" "$enc_file" "$pass_file"
  rm -f "$raw_tar"

  local digest size_bytes
  digest="$(sha256_file "$enc_file")"
  size_bytes="$(wc -c < "$enc_file" | tr -d '[:space:]')"
  printf '%s  %s.tar.gz.enc\n' "$digest" "$base_name" > "$sha_file"

  cat > "$manifest_file" <<EOF
{
  "schema_version": 1,
  "created_at_utc": "$(date -u +%Y-%m-%dT%H:%M:%SZ)",
  "tier": "${tier}",
  "archive_name": "${base_name}.tar.gz.enc",
  "sha256": "${digest}",
  "size_bytes": ${size_bytes},
  "cipher": "aes-256-cbc-pbkdf2-sha256",
  "pg_dump_included": ${pg_dump_included},
  "attachments_included": ${attachments_included}
}
EOF

  mkdir -p "${BACKUP_LOCAL_DIR}/daily" "${BACKUP_LOCAL_DIR}/monthly"
  cp "$enc_file" "${BACKUP_LOCAL_DIR}/daily/${base_name}.tar.gz.enc"
  cp "$sha_file" "${BACKUP_LOCAL_DIR}/daily/${base_name}.tar.gz.enc.sha256"
  cp "$manifest_file" "${BACKUP_LOCAL_DIR}/daily/${base_name}.manifest.json"
  ln -sfn "daily/${base_name}.tar.gz.enc" "${BACKUP_LOCAL_DIR}/latest.tar.gz.enc"

  if [[ "$tier" == "monthly" ]]; then
    cp "$enc_file" "${BACKUP_LOCAL_DIR}/monthly/${base_name}.tar.gz.enc"
    cp "$sha_file" "${BACKUP_LOCAL_DIR}/monthly/${base_name}.tar.gz.enc.sha256"
    cp "$manifest_file" "${BACKUP_LOCAL_DIR}/monthly/${base_name}.manifest.json"
  fi

  if [[ "$BACKUP_REMOTE_TOOL" != "none" ]]; then
    log "Uploading encrypted backup artifacts via ${BACKUP_REMOTE_TOOL}..."
    upload_artifact "$enc_file" "daily/${base_name}.tar.gz.enc"
    upload_artifact "$sha_file" "daily/${base_name}.tar.gz.enc.sha256"
    upload_artifact "$manifest_file" "daily/${base_name}.manifest.json"
    if [[ "$tier" == "monthly" ]]; then
      upload_artifact "$enc_file" "monthly/${base_name}.tar.gz.enc"
      upload_artifact "$sha_file" "monthly/${base_name}.tar.gz.enc.sha256"
      upload_artifact "$manifest_file" "monthly/${base_name}.manifest.json"
    fi
  fi

  prune_local_tier "${BACKUP_LOCAL_DIR}/daily" "$BACKUP_DAILY_RETENTION_DAYS"
  prune_local_tier "${BACKUP_LOCAL_DIR}/monthly" "$((BACKUP_MONTHLY_RETENTION_MONTHS * 31))"

  log "Backup complete: ${base_name}.tar.gz.enc (${size_bytes} bytes, sha256=${digest})"
}

main "$@"
