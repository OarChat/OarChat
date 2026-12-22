#!/usr/bin/env bash
# Manual smoke test for notification preferences, channel overrides, and thread
# follows. Registers throwaway @test.local users and always removes them.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ENV_FILE="$SCRIPT_DIR/../.env"
if [ -f "$ENV_FILE" ]; then
  if [ -z "${DATABASE_URL:-}" ]; then
    ENV_DB_URL="$(grep -E '^DATABASE_URL=' "$ENV_FILE" | tail -n 1 | cut -d= -f2- | sed -e 's/^[[:space:]]*//' -e 's/[[:space:]]*$//' -e 's/^"//' -e 's/"$//' -e "s/^'//" -e "s/'$//" || true)"
    if [ -n "$ENV_DB_URL" ]; then
      DATABASE_URL="$ENV_DB_URL"
    fi
  fi
  if [ -z "${BASE:-}" ]; then
    ENV_PORT="$(grep -E '^PORT=' "$ENV_FILE" | tail -n 1 | cut -d= -f2- | tr -d '[:space:]"'\''' || true)"
    if [ -n "$ENV_PORT" ]; then
      BASE="http://127.0.0.1:${ENV_PORT}"
    fi
  fi
fi

BASE="${BASE:-http://127.0.0.1:8091}"
if [ -z "${DATABASE_URL:-}" ]; then
  PG_USER="${POSTGRES_USER:-omachat}"
  PG_DB="${POSTGRES_DB:-omachat}"
  PG_PASS="${POSTGRES_PASSWORD:-}"
  if [ -z "$PG_PASS" ]; then
    echo "ERROR: set DATABASE_URL or POSTGRES_PASSWORD before running smoke_notifications.sh" >&2
    exit 1
  fi
  if command -v pg_isready >/dev/null 2>&1 && pg_isready -h 127.0.0.1 -p 5433 -U "$PG_USER" -d "$PG_DB" >/dev/null 2>&1; then
    DATABASE_URL="postgres://${PG_USER}:${PG_PASS}@127.0.0.1:5433/${PG_DB}"
  else
    DATABASE_URL="postgres://${PG_USER}:${PG_PASS}@127.0.0.1:5432/${PG_DB}"
  fi
fi
PREFIX="smoke_$(date +%s)_$$"
EMAIL_A="${PREFIX}-a@test.local"
EMAIL_B="${PREFIX}-b@test.local"
PNG_FILE="$(mktemp)"
FILE_ID=""
TA=""
NEW_TOKEN=""

cleanup() {
  rm -f "$PNG_FILE"
  AUTH_TOKEN="${NEW_TOKEN:-$TA}"
  if [ -n "$FILE_ID" ] && [ -n "$AUTH_TOKEN" ]; then
    curl -sf -X DELETE "$BASE/v1/files/$FILE_ID" -H "authorization: Bearer $AUTH_TOKEN" >/dev/null 2>&1 || true
  fi
  psql "$DATABASE_URL" -v ON_ERROR_STOP=1 -q <<SQL
DELETE FROM workspaces
 WHERE created_by IN (SELECT id FROM users WHERE email LIKE '${PREFIX}%@test.local');
DELETE FROM users WHERE email LIKE '${PREFIX}%@test.local';
SQL
}
trap cleanup EXIT

printf '%s' 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAusB9Y9Z2ZkAAAAASUVORK5CYII=' | base64 -d >"$PNG_FILE"

register() {
  curl -sf -X POST "$BASE/v1/auth/register" \
    -H 'content-type: application/json' \
    -d "{\"email\":\"$1\",\"password\":\"password123\",\"display_name\":\"$2\"}"
}

RA=$(register "$EMAIL_A" "Smoke A")
RB=$(register "$EMAIL_B" "Smoke B")
TA=$(jq -r .token <<<"$RA")
TB=$(jq -r .token <<<"$RB")
UA=$(jq -r .user.id <<<"$RA")
UB=$(jq -r .user.id <<<"$RB")
WA=$(jq -r '.workspaces[0].id' <<<"$RA")

CH=$(curl -sf "$BASE/v1/workspaces/$WA/channels" -H "authorization: Bearer $TA" | jq -r '.[0].id')
curl -sf -X POST "$BASE/v1/workspaces/$WA/members/$UB" -H "authorization: Bearer $TA" >/dev/null
curl -sf -X POST "$BASE/v1/channels/$CH/members/$UB" -H "authorization: Bearer $TA" >/dev/null

# Preferences: empty default, partial merge, user isolation.
curl -sf "$BASE/v1/me/preferences" -H "authorization: Bearer $TA" | jq -e '.data == {}' >/dev/null
curl -sf -X PATCH "$BASE/v1/me/preferences" -H "authorization: Bearer $TA" \
  -H 'content-type: application/json' -d '{"theme":"dark"}' >/dev/null
curl -sf "$BASE/v1/me/preferences" -H "authorization: Bearer $TA" | jq -e '.data.theme == "dark"' >/dev/null
curl -sf "$BASE/v1/me/preferences" -H "authorization: Bearer $TB" | jq -e '.data == {}' >/dev/null

# Account profile: display name, custom status, avatar upload + visibility.
curl -sf -X PATCH "$BASE/v1/me" -H "authorization: Bearer $TA" \
  -H 'content-type: application/json' -d '{"display_name":"Smoke A2"}' \
  | jq -e '.user.display_name == "Smoke A2"' >/dev/null
BAD_NAME=$(curl -s -o /dev/null -w '%{http_code}' -X PATCH "$BASE/v1/me" \
  -H "authorization: Bearer $TA" -H 'content-type: application/json' \
  -d '{"display_name":"   "}')
[ "$BAD_NAME" = "400" ]
curl -sf -X PATCH "$BASE/v1/me/preferences" -H "authorization: Bearer $TA" \
  -H 'content-type: application/json' \
  -d '{"status":{"emoji":"💤","text":"Focus","expires_at":null}}' >/dev/null
curl -sf "$BASE/v1/me/preferences" -H "authorization: Bearer $TA" \
  | jq -e '.data.status.text == "Focus"' >/dev/null
curl -sf "$BASE/v1/workspaces/$WA/members" -H "authorization: Bearer $TA" \
  | jq -e --arg id "$UA" '.[] | select(.user_id == $id) | .status.text == "Focus"' >/dev/null

CHECKSUM=$(shasum -a 256 "$PNG_FILE" | cut -d' ' -f1)
SIZE=$(wc -c <"$PNG_FILE" | tr -d ' ')
TICKET=$(curl -sf -X POST "$BASE/v1/files/presign" -H "authorization: Bearer $TA" \
  -H 'content-type: application/json' \
  -d "{\"name\":\"avatar.png\",\"mime\":\"image/png\",\"size\":$SIZE,\"checksum\":\"$CHECKSUM\"}")
FILE_ID=$(jq -r .file_id <<<"$TICKET")
UPLOAD_URL=$(jq -r .upload_url <<<"$TICKET")
curl -sf -X PUT "$BASE$UPLOAD_URL" -H "authorization: Bearer $TA" \
  -H 'content-type: image/png' -H "x-checksum-sha256: $CHECKSUM" \
  --data-binary @"$PNG_FILE" >/dev/null
curl -sf -X PATCH "$BASE/v1/me" -H "authorization: Bearer $TA" \
  -H 'content-type: application/json' -d "{\"avatar_file_id\":\"$FILE_ID\"}" \
  | jq -e --arg id "$FILE_ID" '.user.avatar_file_id == $id' >/dev/null
curl -sf "$BASE/v1/files/$FILE_ID" -H "authorization: Bearer $TB" \
  -o /dev/null

# Channel override: set none, list it, reset to inherit.
curl -sf -X PUT "$BASE/v1/channels/$CH/notification_preference" \
  -H "authorization: Bearer $TA" -H 'content-type: application/json' \
  -d '{"level":"none"}' >/dev/null
curl -sf "$BASE/v1/me/channel_notification_preferences?workspace_id=$WA" \
  -H "authorization: Bearer $TA" | jq -e 'length == 1 and .[0].notify_level == "none"' >/dev/null
curl -sf -X PUT "$BASE/v1/channels/$CH/notification_preference" \
  -H "authorization: Bearer $TA" -H 'content-type: application/json' \
  -d '{"level":"inherit"}' >/dev/null

# Thread follow: root auto-follow + reply auto-follow.
ROOT=$(curl -sf -X POST "$BASE/v1/channels/$CH/messages" -H "authorization: Bearer $TA" \
  -H 'content-type: application/json' \
  -d "{\"text\":\"smoke root\",\"client_msg_id\":\"$(uuidgen | tr A-Z a-z)\"}" | jq -r .id)
curl -sf -X POST "$BASE/v1/messages/$ROOT/replies" -H "authorization: Bearer $TB" \
  -H 'content-type: application/json' \
  -d "{\"text\":\"smoke reply\",\"client_msg_id\":\"$(uuidgen | tr A-Z a-z)\"}" >/dev/null
curl -sf "$BASE/v1/threads" -H "authorization: Bearer $TA" | jq -e --arg id "$ROOT" '.[] | select(.id == $id) | .following == true' >/dev/null
curl -sf "$BASE/v1/threads" -H "authorization: Bearer $TB" | jq -e --arg id "$ROOT" '.[] | select(.id == $id) | .following == true' >/dev/null

# Roles: owner promotes, admin manages members, self-change and owner removal are blocked.
curl -sf -X PATCH "$BASE/v1/workspaces/$WA/members/$UB" -H "authorization: Bearer $TA" \
  -H 'content-type: application/json' -d '{"role":"admin"}' | jq -e '.ok == true' >/dev/null
curl -sf "$BASE/v1/workspaces/$WA/members" -H "authorization: Bearer $TA" \
  | jq -e --arg id "$UB" '.[] | select(.user_id == $id) | .role == "admin"' >/dev/null
SELF_BODY=$(curl -s -X PATCH "$BASE/v1/workspaces/$WA/members/$UA" \
  -H "authorization: Bearer $TA" -H 'content-type: application/json' -d '{"role":"member"}')
echo "$SELF_BODY" | jq -e '.code == "cannot_change_own_role"' >/dev/null
OWNER_CHANGE=$(curl -s -o /dev/null -w '%{http_code}' -X PATCH "$BASE/v1/workspaces/$WA/members/$UA" \
  -H "authorization: Bearer $TB" -H 'content-type: application/json' -d '{"role":"member"}')
[ "$OWNER_CHANGE" = "403" ]
curl -sf -X PATCH "$BASE/v1/workspaces/$WA/members/$UB" -H "authorization: Bearer $TA" \
  -H 'content-type: application/json' -d '{"role":"member"}' >/dev/null

# Invites: create, list without code, accept idempotently, revoke.
INVITE=$(curl -sf -X POST "$BASE/v1/workspaces/$WA/invites" -H "authorization: Bearer $TA")
CODE=$(jq -r .code <<<"$INVITE")
INVITE_ID=$(jq -r .invite.id <<<"$INVITE")
[ "$(printf %s "$CODE" | wc -c | tr -d ' ')" = "8" ]
curl -sf "$BASE/v1/workspaces/$WA/invites" -H "authorization: Bearer $TA" \
  | jq -e 'length >= 1 and (.[0] | has("code") | not)' >/dev/null
RC=$(register "$PREFIX-c@test.local" "Smoke C")
TC=$(jq -r .token <<<"$RC")
curl -sf -X POST "$BASE/v1/invites/$CODE/accept" -H "authorization: Bearer $TC" \
  | jq -e --arg id "$WA" '.joined == true and .workspace.id == $id' >/dev/null
curl -sf -X POST "$BASE/v1/invites/$CODE/accept" -H "authorization: Bearer $TC" \
  | jq -e '.joined == false' >/dev/null
curl -sf "$BASE/v1/workspaces" -H "authorization: Bearer $TC" \
  | jq -e --arg id "$WA" 'map(.id) | index($id) != null' >/dev/null
curl -sf "$BASE/v1/workspaces/$WA/channels" -H "authorization: Bearer $TC" \
  | jq -e 'length >= 1' >/dev/null
curl -sf -X DELETE "$BASE/v1/workspaces/$WA/invites/$INVITE_ID" -H "authorization: Bearer $TA" >/dev/null
RD=$(register "$PREFIX-d@test.local" "Smoke D")
TD=$(jq -r .token <<<"$RD")
REVOKED=$(curl -s -X POST "$BASE/v1/invites/$CODE/accept" -H "authorization: Bearer $TD")
echo "$REVOKED" | jq -e '.code == "invite_revoked"' >/dev/null
curl -sf "$BASE/v1/audit_logs?workspace_id=$WA" -H "authorization: Bearer $TA" \
  | jq -e 'map(.action) | (index("workspace.role_changed") != null) and (index("workspace.invite_created") != null) and (index("workspace.invite_accepted") != null) and (index("workspace.invite_revoked") != null)' >/dev/null

# Password change requires a verified email + 6-digit email OTP.
UNVERIFIED_BODY=$(curl -s -X POST "$BASE/v1/me/password" -H "authorization: Bearer $TA" \
  -H 'content-type: application/json' \
  -d '{"current_password":"password123","new_password":"newpassword123","verification_code":"000000"}')
echo "$UNVERIFIED_BODY" | jq -e '.code == "email_not_verified"' >/dev/null
echo "smoke ok: preferences, channel overrides, thread follows, profile, password verification gate, roles, invites"
# trap cleanup runs on success and on any failure.
