#!/usr/bin/env bash
# Package a Retina Quiet Precision macOS .dmg installer from a signed/notarized OarChat.app bundle.
#
# Uses exclusively native macOS tools (hdiutil, tiffutil, ditto, osascript, SetFile, codesign,
# xcrun notarytool/stapler, spctl) — zero external dependencies, deterministic locally and in CI.
#
# Usage:
#   scripts/package_macos_dmg.sh \
#     --app /path/to/OarChat.app \
#     --out /path/to/OarChat-1.0.1-macos-arm64.dmg \
#     [--volume-name "OarChat"] \
#     [--sign "Developer ID Application: ..."] \
#     [--notarize]

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

APP_BUNDLE=""
OUT_DMG=""
VOLUME_NAME="OarChat"
SIGN_IDENTITY=""
DO_NOTARIZE="false"
ALLOW_UNSIGNED="false"
BG_1X="${REPO_ROOT}/apps/oarchat/assets/installer/macos/dmg-background.png"
BG_2X="${REPO_ROOT}/apps/oarchat/assets/installer/macos/dmg-background@2x.png"

usage() {
  cat <<'EOF'
Usage: scripts/package_macos_dmg.sh --app <OarChat.app> --out <output.dmg> --sign <identity> [options]

Options:
  --app <path>          Path to packaged OarChat.app bundle (required)
  --out <path>          Destination .dmg path (required)
  --volume-name <name>  Mounted DMG volume title (default: "OarChat")
  --sign <identity>     Developer ID code signing identity for the .dmg (required unless --allow-unsigned)
  --allow-unsigned      Explicitly allow an unsigned local development DMG (never use for releases)
  --notarize            Submit the signed .dmg to Apple notarytool, staple, and spctl-verify
                        (uses APPLE_API_KEY_*, APPLE_NOTARY_KEYCHAIN_PROFILE, or ephemeral keychain
                        populated via notarytool store-credentials for APPLE_ID/APPLE_TEAM_ID/APPLE_APP_SPECIFIC_PASSWORD)
  --bg-1x <path>        Override @1x 660x440 background PNG
  --bg-2x <path>        Override @2x 1320x880 background PNG
EOF
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --app) APP_BUNDLE="$2"; shift 2 ;;
    --out) OUT_DMG="$2"; shift 2 ;;
    --volume-name) VOLUME_NAME="$2"; shift 2 ;;
    --sign) SIGN_IDENTITY="$2"; shift 2 ;;
    --allow-unsigned) ALLOW_UNSIGNED="true"; shift ;;
    --notarize) DO_NOTARIZE="true"; shift ;;
    --bg-1x) BG_1X="$2"; shift 2 ;;
    --bg-2x) BG_2X="$2"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Unknown option: $1" >&2; usage >&2; exit 1 ;;
  esac
done

if [ "$(uname -s)" != "Darwin" ]; then
  echo "ERROR: package_macos_dmg.sh must run on macOS." >&2
  exit 1
fi
if [ -z "${APP_BUNDLE}" ] || [ ! -d "${APP_BUNDLE}" ]; then
  echo "ERROR: --app directory not found: ${APP_BUNDLE}" >&2
  exit 1
fi
if [ -z "${OUT_DMG}" ]; then
  echo "ERROR: --out path is required." >&2
  exit 1
fi
if [ -z "${SIGN_IDENTITY}" ] || [ "${SIGN_IDENTITY}" = "-" ]; then
  if [ "${DO_NOTARIZE}" = "true" ]; then
    echo "ERROR: --notarize requires a valid Developer ID --sign identity (ad-hoc '-' is not allowed)." >&2
    exit 1
  fi
  if [ "${ALLOW_UNSIGNED}" != "true" ]; then
    echo "ERROR: --sign <Developer ID identity> is required for release DMG packaging (pass --allow-unsigned only for local development builds)." >&2
    exit 1
  fi
  echo "WARNING: --allow-unsigned explicitly set; building unsigned local development DMG." >&2
fi
if [ "${DO_NOTARIZE}" = "true" ]; then
  if ! { [ -n "${APPLE_API_KEY_BASE64:-}" ] && [ -n "${APPLE_API_KEY_ID:-}" ] && [ -n "${APPLE_API_ISSUER_ID:-}" ]; } \
    && ! [ -n "${APPLE_NOTARY_KEYCHAIN_PROFILE:-}" ] \
    && ! { [ -n "${APPLE_ID:-}" ] && [ -n "${APPLE_TEAM_ID:-}" ] && [ -n "${APPLE_APP_SPECIFIC_PASSWORD:-}" ]; }; then
    echo "ERROR: --notarize requires APPLE_API_KEY_*, APPLE_NOTARY_KEYCHAIN_PROFILE, or APPLE_ID/APPLE_TEAM_ID/APPLE_APP_SPECIFIC_PASSWORD." >&2
    exit 1
  fi
fi
if [ ! -f "${BG_1X}" ] || [ ! -f "${BG_2X}" ]; then
  echo "ERROR: Missing Retina DMG backgrounds (${BG_1X} / ${BG_2X}). Run: node scripts/generate_macos_dmg_background.mjs" >&2
  exit 1
fi

APP_NAME="$(basename "${APP_BUNDLE}")"
mkdir -p "$(dirname "${OUT_DMG}")"
OUT_DMG_ABS="$(cd "$(dirname "${OUT_DMG}")" && pwd)/$(basename "${OUT_DMG}")"

WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/oarchat-dmg.XXXXXX")"
chmod 700 "${WORK_DIR}"
STAGE_DIR="${WORK_DIR}/stage"
RW_DMG="${WORK_DIR}/rw.dmg"
MOUNT_POINT=""
ATTACHED_DEV=""
API_KEY_FILE=""
NOTARY_KEYCHAIN=""

cleanup() {
  if [ -n "${ATTACHED_DEV}" ]; then
    hdiutil detach "${ATTACHED_DEV}" -quiet >/dev/null 2>&1 \
      || hdiutil detach "${ATTACHED_DEV}" -force -quiet >/dev/null 2>&1 \
      || true
  fi
  if [ -n "${NOTARY_KEYCHAIN}" ] && [ -f "${NOTARY_KEYCHAIN}" ]; then
    security delete-keychain "${NOTARY_KEYCHAIN}" >/dev/null 2>&1 || true
  fi
  if [ -n "${API_KEY_FILE}" ] && [ -f "${API_KEY_FILE}" ]; then
    rm -f "${API_KEY_FILE}" || true
  fi
  rm -rf "${WORK_DIR}" || true
}
trap cleanup EXIT

store_ephemeral_notary_profile() {
  local keychain_path="$1"
  local profile_name="$2"
  # Create an ephemeral keychain via `security -i` stdin and store Apple ID credentials
  # via `notarytool store-credentials` over a private PTY so neither keychain password
  # nor APPLE_APP_SPECIFIC_PASSWORD ever appears in process argv.
  NOTARY_KEYCHAIN_PATH="${keychain_path}" \
  NOTARY_PROFILE_NAME="${profile_name}" \
  python3 - <<'PY'
import os, pty, secrets, select, signal, subprocess, sys, time

kc = os.environ["NOTARY_KEYCHAIN_PATH"]
profile = os.environ["NOTARY_PROFILE_NAME"]
apple_id = os.environ["APPLE_ID"]
team_id = os.environ["APPLE_TEAM_ID"]
app_pw = os.environ["APPLE_APP_SPECIFIC_PASSWORD"]

kc_pw = secrets.token_hex(24)
sec_cmds = (
    f'create-keychain -p "{kc_pw}" "{kc}"\n'
    f'set-keychain-settings -lut 3600 "{kc}"\n'
    f'unlock-keychain -p "{kc_pw}" "{kc}"\n'
)
res = subprocess.run(["security", "-i"], input=sec_cmds, text=True, capture_output=True)
if res.returncode != 0:
    sys.stderr.write(f"ERROR: failed to create ephemeral notary keychain (rc={res.returncode})\n")
    sys.exit(1)

pid, fd = pty.fork()
if pid == 0:
    os.execvp("xcrun", [
        "xcrun", "notarytool", "store-credentials", profile,
        "--apple-id", apple_id,
        "--team-id", team_id,
        "--keychain", kc,
        "--no-validate",
    ])

buf = b""
sent = False
eof = False
status = None
deadline = time.time() + 30
try:
    while time.time() < deadline:
        if not eof:
            r, _, _ = select.select([fd], [], [], 0.2)
            if r:
                try:
                    chunk = os.read(fd, 4096)
                except OSError:
                    eof = True
                    chunk = b""
                if not chunk:
                    eof = True
                else:
                    buf += chunk
                    if not sent and b"password" in buf.lower():
                        os.write(fd, (app_pw + "\n").encode("utf-8"))
                        sent = True
        else:
            time.sleep(0.05)
        wpid, st = os.waitpid(pid, os.WNOHANG)
        if wpid == pid:
            status = st
            break
    if status is None:
        wpid, st = os.waitpid(pid, os.WNOHANG)
        if wpid == pid:
            status = st
    if status is None:
        try:
            os.kill(pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        _, status = os.waitpid(pid, 0)
        sys.stderr.write("ERROR: notarytool store-credentials timed out\n")
        sys.exit(1)
finally:
    os.close(fd)

rc = os.waitstatus_to_exitcode(status)
if rc != 0:
    sys.stderr.write(f"ERROR: notarytool store-credentials failed (rc={rc})\n")
    sys.exit(1)
PY
}

mkdir -p "${STAGE_DIR}/.background"

# 1. Stage OarChat.app preserving signatures, symlinks, xattrs, and stapled notarization tickets
ditto "${APP_BUNDLE}" "${STAGE_DIR}/${APP_NAME}"
ln -s /Applications "${STAGE_DIR}/Applications"

# 2. Combine @1x + @2x PNGs into a single multi-resolution Retina TIFF for macOS Finder
tiffutil -cathidpicheck "${BG_1X}" "${BG_2X}" -out "${STAGE_DIR}/.background/background.tiff" >/dev/null

# 3. Locate app bundle .icns (copied after mount so hdiutil create -srcfolder never strips it)
VOLUME_ICNS=""
if [ -f "${APP_BUNDLE}/Contents/Resources/AppIcon.icns" ]; then
  VOLUME_ICNS="${APP_BUNDLE}/Contents/Resources/AppIcon.icns"
else
  VOLUME_ICNS="$(find "${APP_BUNDLE}/Contents/Resources" -maxdepth 1 -name '*.icns' -print -quit 2>/dev/null || true)"
fi

# 4. Create writable HFS+ staging DMG with generous headroom for .DS_Store & icon metadata
APP_KB="$(du -sk "${STAGE_DIR}" | awk '{print $1}')"
DMG_MB="$(( (APP_KB / 1024) + 36 ))"
if [ "${DMG_MB}" -lt 64 ]; then
  DMG_MB=64
fi

hdiutil create \
  -srcfolder "${STAGE_DIR}" \
  -volname "${VOLUME_NAME}" \
  -fs HFS+ \
  -fsargs "-c c=64,a=16,e=16" \
  -format UDRW \
  -size "${DMG_MB}m" \
  "${RW_DMG}" >/dev/null

# 5. Mount read-write volume under /Volumes so Finder writes canonical volume-root .DS_Store
ATTACH_PLIST="$(hdiutil attach -readwrite -noverify -noautoopen -plist "${RW_DMG}")"
read -r ATTACHED_DEV MOUNT_POINT < <(python3 -c '
import plistlib, sys
data = plistlib.loads(sys.stdin.buffer.read())
for ent in data.get("system-entities", []):
    mp = ent.get("mount-point")
    dev = ent.get("dev-entry")
    if mp and dev:
        print(f"{dev}\t{mp}")
        break
' <<< "${ATTACH_PLIST}")

if [ -z "${ATTACHED_DEV}" ] || [ -z "${MOUNT_POINT}" ] || [ ! -d "${MOUNT_POINT}" ]; then
  echo "ERROR: Failed to resolve mounted device/mount-point for ${RW_DMG}" >&2
  exit 1
fi

MOUNT_DISK_NAME="$(basename "${MOUNT_POINT}")"

chflags hidden "${MOUNT_POINT}/.background" || true

# 6. Write exact Finder window layout (.DS_Store):
#    - Content area: 660 x 440 pt (+ ~32 pt macOS titlebar => bounds {200, 120, 860, 594}, zero scrollbars)
#    - Icon view, icon size 104 pt, no toolbar/sidebar/status bar
#    - OarChat.app & Applications positioned at {185, 278} and {475, 278} so the entire icon + Finder label group (~115 pt tall) sits optically centered inside each 154x162 pt plinth (y = 214..376 pt, ~24 pt top & bottom margin)
#    - Multi-resolution Retina TIFF background (with #F4F3EE fallback color for any sub-pixel titlebar variance)
apply_finder_layout() {
  osascript - "${MOUNT_DISK_NAME}" "${MOUNT_POINT}" "${APP_NAME}" <<'APPLESCRIPT'
on run argv
  set diskName to item 1 of argv
  set mountPath to item 2 of argv
  set appName to item 3 of argv
  set bgFile to (POSIX file (mountPath & "/.background/background.tiff")) as alias

  tell application "Finder"
    tell disk diskName
      open
      delay 1
      set current view of container window to icon view
      set toolbar visible of container window to false
      set statusbar visible of container window to false
      set the bounds of container window to {200, 120, 860, 594}
      set viewOptions to the icon view options of container window
      set arrangement of viewOptions to not arranged
      set icon size of viewOptions to 104
      set text size of viewOptions to 12
      set label position of viewOptions to bottom
      set background color of viewOptions to {62708, 62451, 61166}
      set background picture of viewOptions to bgFile
      set position of item appName of container window to {185, 278}
      set position of item "Applications" of container window to {475, 278}
      update without registering applications
      delay 1
      close
      delay 0.5
      open
      delay 0.5
      close
    end tell
  end tell
end run
APPLESCRIPT
}

LAYOUT_OK="false"
for attempt in 1 2 3; do
  if apply_finder_layout; then
    LAYOUT_OK="true"
    break
  fi
  echo "Finder layout attempt ${attempt}/3 failed; retrying..." >&2
  sleep 2
done

if [ "${LAYOUT_OK}" != "true" ] || [ ! -f "${MOUNT_POINT}/.DS_Store" ]; then
  echo "ERROR: Failed to configure Finder .DS_Store layout for DMG." >&2
  exit 1
fi

# Apply custom volume icon AFTER Finder layout so Finder never resets the HFS+ custom-icon flag
if [ -n "${VOLUME_ICNS}" ] && [ -f "${VOLUME_ICNS}" ]; then
  cp "${VOLUME_ICNS}" "${MOUNT_POINT}/.VolumeIcon.icns"
  if command -v SetFile >/dev/null 2>&1; then
    SetFile -a C "${MOUNT_POINT}"
  elif xcrun -f SetFile >/dev/null 2>&1; then
    "$(xcrun -f SetFile)" -a C "${MOUNT_POINT}"
  fi
fi

# Strip unwanted Spotlight / fsevents artifacts from the read-only image
rm -rf "${MOUNT_POINT}/.fseventsd" "${MOUNT_POINT}/.Trashes" 2>/dev/null || true
sync
sleep 1

# 7. Detach writable volume cleanly (with retry for busy Finder handles)
DETACHED="false"
for attempt in 1 2 3 4 5; do
  if hdiutil detach "${ATTACHED_DEV}" -quiet >/dev/null 2>&1; then
    ATTACHED_DEV=""
    DETACHED="true"
    break
  fi
  sleep 2
done
if [ "${DETACHED}" != "true" ]; then
  hdiutil detach "${ATTACHED_DEV}" -force -quiet
  ATTACHED_DEV=""
fi

# 8. Convert to compressed read-only UDZO DMG
rm -f "${OUT_DMG_ABS}"
hdiutil convert "${RW_DMG}" \
  -format UDZO \
  -imagekey zlib-level=9 \
  -o "${OUT_DMG_ABS}" >/dev/null

# 9. Developer ID code signing + Apple notarization & stapling
if [ -n "${SIGN_IDENTITY}" ] && [ "${SIGN_IDENTITY}" != "-" ]; then
  codesign --force --sign "${SIGN_IDENTITY}" --timestamp "${OUT_DMG_ABS}"
  codesign --verify --verbose=2 "${OUT_DMG_ABS}"

  if [ "${DO_NOTARIZE}" = "true" ]; then
    if [ -n "${APPLE_API_KEY_BASE64:-}" ] && [ -n "${APPLE_API_KEY_ID:-}" ] && [ -n "${APPLE_API_ISSUER_ID:-}" ]; then
      API_KEY_FILE="${WORK_DIR}/AuthKey.p8"
      umask 077
      printf '%s' "${APPLE_API_KEY_BASE64}" | base64 -d > "${API_KEY_FILE}"
      xcrun notarytool submit "${OUT_DMG_ABS}" \
        --key "${API_KEY_FILE}" \
        --key-id "${APPLE_API_KEY_ID}" \
        --issuer "${APPLE_API_ISSUER_ID}" \
        --wait
    elif [ -n "${APPLE_NOTARY_KEYCHAIN_PROFILE:-}" ]; then
      NOTARY_ARGS=(--keychain-profile "${APPLE_NOTARY_KEYCHAIN_PROFILE}")
      if [ -n "${APPLE_NOTARY_KEYCHAIN:-}" ]; then
        NOTARY_ARGS+=(--keychain "${APPLE_NOTARY_KEYCHAIN}")
      fi
      xcrun notarytool submit "${OUT_DMG_ABS}" "${NOTARY_ARGS[@]}" --wait
    elif [ -n "${APPLE_ID:-}" ] && [ -n "${APPLE_TEAM_ID:-}" ] && [ -n "${APPLE_APP_SPECIFIC_PASSWORD:-}" ]; then
      NOTARY_KEYCHAIN="${WORK_DIR}/notary.keychain-db"
      NOTARY_PROFILE="oarchat-notary-$$"
      umask 077
      store_ephemeral_notary_profile "${NOTARY_KEYCHAIN}" "${NOTARY_PROFILE}"
      xcrun notarytool submit "${OUT_DMG_ABS}" \
        --keychain-profile "${NOTARY_PROFILE}" \
        --keychain "${NOTARY_KEYCHAIN}" \
        --wait
    else
      echo "ERROR: --notarize requires APPLE_API_KEY_*, APPLE_NOTARY_KEYCHAIN_PROFILE, or APPLE_ID/APPLE_TEAM_ID/APPLE_APP_SPECIFIC_PASSWORD." >&2
      exit 1
    fi

    xcrun stapler staple "${OUT_DMG_ABS}"
    xcrun stapler validate "${OUT_DMG_ABS}"
    spctl --assess --type open --context context:primary-signature --verbose=4 "${OUT_DMG_ABS}"
  fi
fi

echo "Created macOS DMG installer: ${OUT_DMG_ABS} ($(du -h "${OUT_DMG_ABS}" | awk '{print $1}'))"
