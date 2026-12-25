#!/usr/bin/env bash
# OarChat Daily Offsite Encrypted Backup Script (PostgreSQL 16 + Optional Local Attachments)
# - Strict `set -euo pipefail`, `umask 077`, single-instance lock, and automatic temp cleanup.
# - Encrypt-then-MAC v2: AES-256-CBC + PBKDF2-SHA256 (600k iter) + independent PBKDF2-derived
#   HMAC-SHA256 authenticating format version, archive name, salt, and ciphertext (zero secrets in argv).
# - Writes `.hmac` tag + `.sha256` digest + JSON manifest and uploads to Cloudflare R2 (EU) / S3
#   via awscli or rclone.
# - Enforces <= 30-day default retention both locally and offsite (within the 35-day deletion window)
#   and sends webhook/mail alert on failure (webhook URL passed via curl --config - over stdin).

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
: "${BACKUP_MONTHLY_RETENTION_DAYS:=30}"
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
    local payload escaped_url
    payload="$(printf '{"username":"OarChat Backup","text":"[%s] Host %s: %s"}' \
      "$severity" "$host" "${message//\"/\'}")"
    # Never expose webhook URL (which may contain a bearer token) in curl process arguments
    escaped_url="${BACKUP_ALERT_WEBHOOK_URL//[$'\r\n']/}"
    escaped_url="${escaped_url//\\/\\\\}"
    escaped_url="${escaped_url//\"/\\\"}"
    printf 'url = "%s"\n' "$escaped_url" \
      | curl -fsS --max-time 10 --config - \
          -H 'Content-Type: application/json' \
          -d "$payload" >/dev/null 2>&1 || true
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

derive_enc_passphrase_file() {
  local master_pass_file="$1"
  local enc_pass_file="$2"
  { printf 'oarchat-backup-v2-enc\n'; cat "$master_pass_file"; } \
    | openssl dgst -sha256 | awk '{print $NF}' > "$enc_pass_file"
  chmod 600 "$enc_pass_file"
  if [[ ! -s "$enc_pass_file" ]]; then
    log "Failed to derive encryption passphrase"
    exit 1
  fi
}

encrypt_file() {
  local src="$1"
  local dst="$2"
  local enc_pass_file="$3"
  # Fail closed if OpenSSL lacks PBKDF2 -iter 600000 support (no silent legacy fallback)
  openssl enc -aes-256-cbc -pbkdf2 -iter 600000 -salt -md sha256 \
    -in "$src" -out "$dst" -pass "file:${enc_pass_file}"
}

compute_hmac_v2() {
  local enc_file="$1"
  local master_pass_file="$2"
  local archive_name="$3"
  command -v python3 >/dev/null 2>&1 || {
    log "python3 is required for Encrypt-then-MAC (PBKDF2-HMAC-SHA256) authentication"
    exit 1
  }
  python3 - "$enc_file" "$master_pass_file" "$archive_name" <<'PY'
import hashlib, hmac, sys

enc_path, pass_path, archive_name = sys.argv[1], sys.argv[2], sys.argv[3]
with open(pass_path, "rb") as f:
    master_pass = f.read()
if not master_pass:
    sys.stderr.write("Empty master passphrase file\n")
    sys.exit(1)

with open(enc_path, "rb") as f:
    header = f.read(16)
    if len(header) != 16 or header[:8] != b"Salted__":
        sys.stderr.write("Invalid ciphertext header (missing OpenSSL Salted__ prefix)\n")
        sys.exit(1)
    salt = header[8:16]
    mac_key = hashlib.pbkdf2_hmac(
        "sha256",
        b"oarchat-backup-v2-mac\n" + master_pass,
        salt,
        600000,
        dklen=32,
    )
    mac = hmac.new(mac_key, digestmod="sha256")
    mac.update(b"oarchat-backup-etm-v2\x00")
    mac.update(archive_name.encode("utf-8"))
    mac.update(b"\x00")
    mac.update(header)
    total_ct = 0
    while True:
        chunk = f.read(1024 * 1024)
        if not chunk:
            break
        total_ct += len(chunk)
        mac.update(chunk)

if total_ct < 16:
    sys.stderr.write("Ciphertext truncated\n")
    sys.exit(1)

print(mac.hexdigest())
PY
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
      aws s3 cp ${extra[@]+"${extra[@]}"} "$local_file" "$dest" --only-show-errors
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

validate_retention_days() {
  local name="$1"
  local val="$2"
  if [[ ! "$val" =~ ^[0-9]+$ ]]; then
    log "${name} must be a non-negative integer (got: ${val})"
    exit 1
  fi
  if (( val > 30 )); then
    log "WARNING: ${name}=${val} exceeds the 30-day default retention window (35-day user deletion policy)"
  fi
}

prune_local_tier() {
  local dir="$1"
  local keep_days="$2"
  if [[ -d "$dir" ]]; then
    local mtime_arg="$keep_days"
    if (( keep_days > 0 )); then
      mtime_arg=$((keep_days - 1))
    fi
    find "$dir" -maxdepth 1 -type f -name 'oarchat-backup-*' -mtime "+${mtime_arg}" -delete || true
  fi
}

prune_remote_tier() {
  local tier="$1"
  local keep_days="$2"
  case "$BACKUP_REMOTE_TOOL" in
    none)
      return 0
      ;;
    aws)
      [[ -n "$BACKUP_S3_URI" ]] || return 0
      command -v python3 >/dev/null 2>&1 || { log "python3 is required for remote aws s3 pruning"; exit 1; }
      local extra=()
      if [[ -n "$BACKUP_S3_ENDPOINT_URL" ]]; then
        extra+=(--endpoint-url "$BACKUP_S3_ENDPOINT_URL")
      fi
      local prefix="${BACKUP_S3_URI%/}/${tier}/"
      local listing expired_key
      listing="$(aws s3 ls ${extra[@]+"${extra[@]}"} "$prefix" 2>/dev/null || true)"
      [[ -n "$listing" ]] || return 0
      local expired_keys
      expired_keys="$(
        printf '%s\n' "$listing" | python3 -c '
import datetime, re, sys

keep_days = int(sys.argv[1])
cutoff = datetime.datetime.now(datetime.timezone.utc) - datetime.timedelta(days=keep_days)
key_re = re.compile(r"^oarchat-backup-(\d{8}T\d{6}Z)\.(?:tar\.gz\.enc(?:\.(?:hmac|sha256))?|manifest\.json)$")
line_re = re.compile(r"^\s*\d{4}-\d{2}-\d{2}\s+\d{2}:\d{2}:\d{2}\s+\d+\s+(\S+)\s*$")

for line in sys.stdin:
    m = line_re.match(line)
    if not m:
        continue
    key = m.group(1)
    km = key_re.match(key)
    if not km:
        continue
    obj_dt = datetime.datetime.strptime(km.group(1), "%Y%m%dT%H%M%SZ").replace(tzinfo=datetime.timezone.utc)
    if obj_dt < cutoff:
        print(key)
' "$keep_days"
      )"
      while IFS= read -r expired_key; do
        [[ -n "$expired_key" ]] || continue
        log "Pruning expired remote backup (${tier}): ${expired_key}"
        aws s3 rm ${extra[@]+"${extra[@]}"} "${prefix}${expired_key}" --only-show-errors
      done <<< "$expired_keys"
      ;;
    rclone)
      [[ -n "$BACKUP_RCLONE_REMOTE" ]] || return 0
      log "Pruning expired remote backups (${tier}, >${keep_days}d) via rclone..."
      local rc=0
      rclone delete "${BACKUP_RCLONE_REMOTE%/}/${tier}" \
        --min-age "${keep_days}d" \
        --include 'oarchat-backup-*' || rc=$?
      if (( rc == 3 )); then
        log "Remote backup tier '${tier}' does not exist yet on rclone remote; skipping prune."
      elif (( rc != 0 )); then
        exit "$rc"
      fi
      ;;
    *)
      log "Unsupported BACKUP_REMOTE_TOOL: ${BACKUP_REMOTE_TOOL}"
      exit 1
      ;;
  esac
}

main() {
  acquire_lock
  if [[ -n "${BACKUP_MONTHLY_RETENTION_MONTHS:-}" ]]; then
    log "WARNING: BACKUP_MONTHLY_RETENTION_MONTHS is deprecated and ignored; configure BACKUP_MONTHLY_RETENTION_DAYS instead (current: ${BACKUP_MONTHLY_RETENTION_DAYS} days)."
  fi
  validate_retention_days "BACKUP_DAILY_RETENTION_DAYS" "$BACKUP_DAILY_RETENTION_DAYS"
  validate_retention_days "BACKUP_MONTHLY_RETENTION_DAYS" "$BACKUP_MONTHLY_RETENTION_DAYS"

  if [[ "$BACKUP_SKIP_PG_DUMP" != "1" && -z "$DATABASE_URL" ]]; then
    log "DATABASE_URL is required unless BACKUP_SKIP_PG_DUMP=1"
    exit 1
  fi

  TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/oarchat-backup.XXXXXX")"
  chmod 700 "$TMP_DIR"

  local pass_file="${TMP_DIR}/pass.key"
  local enc_pass_file="${TMP_DIR}/enc.key"
  resolve_passphrase_file "$pass_file"
  derive_enc_passphrase_file "$pass_file" "$enc_pass_file"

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
  local archive_name="${base_name}.tar.gz.enc"
  local raw_tar="${TMP_DIR}/${base_name}.tar.gz"
  local enc_file="${TMP_DIR}/${archive_name}"
  local hmac_file="${TMP_DIR}/${archive_name}.hmac"
  local sha_file="${TMP_DIR}/${archive_name}.sha256"
  local manifest_file="${TMP_DIR}/${base_name}.manifest.json"

  tar -C "$stage_dir" -czf "$raw_tar" .
  log "Encrypting archive with AES-256-CBC + PBKDF2-SHA256 (600k iter) + HMAC-SHA256 Encrypt-then-MAC..."
  encrypt_file "$raw_tar" "$enc_file" "$enc_pass_file"
  rm -f "$raw_tar"

  local mac_tag digest size_bytes
  mac_tag="$(compute_hmac_v2 "$enc_file" "$pass_file" "$archive_name")"
  printf 'v2 hmac-sha256 %s %s\n' "$mac_tag" "$archive_name" > "$hmac_file"

  digest="$(sha256_file "$enc_file")"
  size_bytes="$(wc -c < "$enc_file" | tr -d '[:space:]')"
  printf '%s  %s\n' "$digest" "$archive_name" > "$sha_file"

  cat > "$manifest_file" <<EOF
{
  "schema_version": 2,
  "created_at_utc": "$(date -u +%Y-%m-%dT%H:%M:%SZ)",
  "tier": "${tier}",
  "archive_name": "${archive_name}",
  "hmac_sidecar": "${archive_name}.hmac",
  "hmac_sha256": "${mac_tag}",
  "sha256": "${digest}",
  "size_bytes": ${size_bytes},
  "cipher": "aes-256-cbc-pbkdf2-sha256+hmac-sha256-etm",
  "pg_dump_included": ${pg_dump_included},
  "attachments_included": ${attachments_included}
}
EOF

  mkdir -p "${BACKUP_LOCAL_DIR}/daily" "${BACKUP_LOCAL_DIR}/monthly"
  cp "$enc_file" "${BACKUP_LOCAL_DIR}/daily/${archive_name}"
  cp "$hmac_file" "${BACKUP_LOCAL_DIR}/daily/${archive_name}.hmac"
  cp "$sha_file" "${BACKUP_LOCAL_DIR}/daily/${archive_name}.sha256"
  cp "$manifest_file" "${BACKUP_LOCAL_DIR}/daily/${base_name}.manifest.json"
  ln -sfn "daily/${archive_name}" "${BACKUP_LOCAL_DIR}/latest.tar.gz.enc"

  if [[ "$tier" == "monthly" ]]; then
    cp "$enc_file" "${BACKUP_LOCAL_DIR}/monthly/${archive_name}"
    cp "$hmac_file" "${BACKUP_LOCAL_DIR}/monthly/${archive_name}.hmac"
    cp "$sha_file" "${BACKUP_LOCAL_DIR}/monthly/${archive_name}.sha256"
    cp "$manifest_file" "${BACKUP_LOCAL_DIR}/monthly/${base_name}.manifest.json"
  fi

  if [[ "$BACKUP_REMOTE_TOOL" != "none" ]]; then
    log "Uploading encrypted backup artifacts via ${BACKUP_REMOTE_TOOL}..."
    upload_artifact "$enc_file" "daily/${archive_name}"
    upload_artifact "$hmac_file" "daily/${archive_name}.hmac"
    upload_artifact "$sha_file" "daily/${archive_name}.sha256"
    upload_artifact "$manifest_file" "daily/${base_name}.manifest.json"
    if [[ "$tier" == "monthly" ]]; then
      upload_artifact "$enc_file" "monthly/${archive_name}"
      upload_artifact "$hmac_file" "monthly/${archive_name}.hmac"
      upload_artifact "$sha_file" "monthly/${archive_name}.sha256"
      upload_artifact "$manifest_file" "monthly/${base_name}.manifest.json"
    fi
    prune_remote_tier "daily" "$BACKUP_DAILY_RETENTION_DAYS"
    prune_remote_tier "monthly" "$BACKUP_MONTHLY_RETENTION_DAYS"
  fi

  prune_local_tier "${BACKUP_LOCAL_DIR}/daily" "$BACKUP_DAILY_RETENTION_DAYS"
  prune_local_tier "${BACKUP_LOCAL_DIR}/monthly" "$BACKUP_MONTHLY_RETENTION_DAYS"

  log "Backup complete: ${archive_name} (${size_bytes} bytes, hmac=${mac_tag:0:16}..., sha256=${digest})"
}

main "$@"
