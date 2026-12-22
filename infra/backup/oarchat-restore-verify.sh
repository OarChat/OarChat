#!/usr/bin/env bash
# OarChat Encrypted Backup Restore & Integrity Verification Drill Script
# Usage:
#   ./oarchat-restore-verify.sh --file /var/backups/oarchat/daily/oarchat-backup-....tar.gz.enc
#   ./oarchat-restore-verify.sh --latest [--target-db postgres://...]
# Verifies SHA-256 checksum, decrypts in a private temp directory, validates tar contents and
# `pg_restore --list` integrity, and optionally restores into a target PostgreSQL database.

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
: "${BACKUP_LOCAL_DIR:=/var/backups/oarchat}"
: "${BACKUP_REMOTE_TOOL:=none}"
: "${BACKUP_S3_URI:=}"
: "${BACKUP_S3_ENDPOINT_URL:=}"
: "${BACKUP_RCLONE_REMOTE:=}"

ARCHIVE_FILE=""
USE_LATEST=0
SKIP_CHECKSUM=0
TARGET_DB=""
RESTORE_ATTACHMENTS_DIR=""
TMP_DIR=""

log() {
  printf '[%s] [%s] %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$SCRIPT_NAME" "$*" >&2
}

cleanup() {
  if [[ -n "$TMP_DIR" && -d "$TMP_DIR" ]]; then
    rm -rf "$TMP_DIR"
  fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

usage() {
  cat <<'EOF'
Usage: oarchat-restore-verify.sh [--file <path.tar.gz.enc> | --latest] [--target-db <pg_uri>] [--restore-attachments <dir>] [--skip-checksum]
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --file)
      [[ $# -ge 2 ]] || { log "Missing value for --file"; usage; exit 2; }
      ARCHIVE_FILE="$2"
      shift 2
      ;;
    --latest)
      USE_LATEST=1
      shift
      ;;
    --target-db)
      [[ $# -ge 2 ]] || { log "Missing value for --target-db"; usage; exit 2; }
      TARGET_DB="$2"
      shift 2
      ;;
    --restore-attachments)
      [[ $# -ge 2 ]] || { log "Missing value for --restore-attachments"; usage; exit 2; }
      RESTORE_ATTACHMENTS_DIR="$2"
      shift 2
      ;;
    --skip-checksum)
      SKIP_CHECKSUM=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      log "Unknown argument: $1"
      usage
      exit 2
      ;;
  esac
done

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

decrypt_file() {
  local src="$1"
  local dst="$2"
  local pass_file="$3"
  if openssl enc -d -aes-256-cbc -pbkdf2 -iter 600000 -salt -md sha256 \
      -in "$src" -out "$dst" -pass "file:${pass_file}" 2>/dev/null; then
    return 0
  fi
  openssl enc -d -aes-256-cbc -pbkdf2 -salt -md sha256 \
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

fetch_latest_archive() {
  local local_latest="${BACKUP_LOCAL_DIR}/latest.tar.gz.enc"
  if [[ -e "$local_latest" ]]; then
    ARCHIVE_FILE="$local_latest"
    return 0
  fi
  if [[ "$BACKUP_REMOTE_TOOL" == "aws" && -n "$BACKUP_S3_URI" ]]; then
    local extra=()
    [[ -n "$BACKUP_S3_ENDPOINT_URL" ]] && extra+=(--endpoint-url "$BACKUP_S3_ENDPOINT_URL")
    local latest_key
    latest_key="$(aws s3 ls "${extra[@]}" "${BACKUP_S3_URI%/}/daily/" | awk '/\.tar\.gz\.enc$/{print $4}' | sort | tail -n 1)"
    [[ -n "$latest_key" ]] || { log "No remote backups found under ${BACKUP_S3_URI%/}/daily/"; exit 1; }
    ARCHIVE_FILE="${TMP_DIR}/${latest_key}"
    aws s3 cp "${extra[@]}" "${BACKUP_S3_URI%/}/daily/${latest_key}" "$ARCHIVE_FILE" --only-show-errors
    aws s3 cp "${extra[@]}" "${BACKUP_S3_URI%/}/daily/${latest_key}.sha256" "${ARCHIVE_FILE}.sha256" --only-show-errors || true
    return 0
  fi
  if [[ "$BACKUP_REMOTE_TOOL" == "rclone" && -n "$BACKUP_RCLONE_REMOTE" ]]; then
    local latest_key
    latest_key="$(rclone lsf "${BACKUP_RCLONE_REMOTE%/}/daily" --include '*.tar.gz.enc' | sort | tail -n 1)"
    [[ -n "$latest_key" ]] || { log "No remote backups found under ${BACKUP_RCLONE_REMOTE%/}/daily"; exit 1; }
    ARCHIVE_FILE="${TMP_DIR}/${latest_key}"
    rclone copyto "${BACKUP_RCLONE_REMOTE%/}/daily/${latest_key}" "$ARCHIVE_FILE"
    rclone copyto "${BACKUP_RCLONE_REMOTE%/}/daily/${latest_key}.sha256" "${ARCHIVE_FILE}.sha256" || true
    return 0
  fi
  log "Could not locate latest backup locally or remotely"
  exit 1
}

main() {
  TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/oarchat-restore.XXXXXX")"
  chmod 700 "$TMP_DIR"

  if [[ "$USE_LATEST" -eq 1 && -z "$ARCHIVE_FILE" ]]; then
    fetch_latest_archive
  fi
  if [[ -z "$ARCHIVE_FILE" || ! -r "$ARCHIVE_FILE" ]]; then
    log "Archive file missing or unreadable: ${ARCHIVE_FILE:-<unset>}"
    usage
    exit 1
  fi

  local sha_sidecar="${ARCHIVE_FILE}.sha256"
  if [[ -L "$ARCHIVE_FILE" ]]; then
    local link_target resolved
    link_target="$(readlink "$ARCHIVE_FILE")"
    if [[ "$link_target" == /* ]]; then
      resolved="$link_target"
    else
      resolved="$(cd "$(dirname "$ARCHIVE_FILE")" && pwd)/${link_target}"
    fi
    [[ -r "${resolved}.sha256" ]] && sha_sidecar="${resolved}.sha256"
  fi
  if [[ -r "$sha_sidecar" ]]; then
    local expected actual
    expected="$(awk '{print $1}' "$sha_sidecar")"
    actual="$(sha256_file "$ARCHIVE_FILE")"
    if [[ "$expected" != "$actual" ]]; then
      log "SHA-256 mismatch! expected=${expected} actual=${actual}"
      exit 1
    fi
    log "SHA-256 verified OK (${actual})"
  elif [[ "$SKIP_CHECKSUM" -eq 1 ]]; then
    log "WARNING: sidecar .sha256 not found next to ${ARCHIVE_FILE}; continuing because --skip-checksum was explicitly passed"
  else
    log "ERROR: sidecar .sha256 not found next to ${ARCHIVE_FILE} (refusing unverified restore; pass --skip-checksum to override)"
    exit 1
  fi

  local pass_file="${TMP_DIR}/pass.key"
  resolve_passphrase_file "$pass_file"

  local dec_tar="${TMP_DIR}/decrypted.tar.gz"
  local unpack_dir="${TMP_DIR}/unpacked"
  mkdir -p "$unpack_dir"

  log "Decrypting archive..."
  decrypt_file "$ARCHIVE_FILE" "$dec_tar" "$pass_file"
  tar -xzf "$dec_tar" -C "$unpack_dir"

  if [[ -f "${unpack_dir}/database.dump" ]]; then
    log "Validating PostgreSQL custom dump via pg_restore --list..."
    local toc_file="${unpack_dir}/toc.list"
    pg_restore --list "${unpack_dir}/database.dump" > "$toc_file"
    local toc_count
    toc_count="$(grep -cv '^;' "$toc_file" || true)"
    if [[ "${toc_count:-0}" -le 0 ]]; then
      log "ERROR: pg_restore TOC contains 0 database objects; dump appears empty or corrupt"
      exit 1
    fi
    log "pg_restore TOC integrity verified (${toc_count} database objects)."
    if [[ -n "$TARGET_DB" ]]; then
      log "Restoring database dump into target database..."
      PGDATABASE="$TARGET_DB" pg_restore --clean --if-exists --no-owner --no-privileges "${unpack_dir}/database.dump"
      log "Database restore completed."
    fi
  elif [[ -f "${unpack_dir}/selftest.txt" ]]; then
    log "Verified self-test archive payload: $(cat "${unpack_dir}/selftest.txt")"
  else
    log "ERROR: Decrypted archive contains neither database.dump nor selftest.txt"
    exit 1
  fi

  if [[ -f "${unpack_dir}/attachments.tar" ]]; then
    tar -tf "${unpack_dir}/attachments.tar" >/dev/null
    log "Attachments tarball integrity verified."
    if [[ -n "$RESTORE_ATTACHMENTS_DIR" ]]; then
      mkdir -p "$RESTORE_ATTACHMENTS_DIR"
      tar -xf "${unpack_dir}/attachments.tar" -C "$RESTORE_ATTACHMENTS_DIR"
      log "Attachments restored into ${RESTORE_ATTACHMENTS_DIR}."
    fi
  fi

  log "Restore verification drill PASSED."
}

main "$@"
