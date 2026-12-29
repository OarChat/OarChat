#!/usr/bin/env bash
# Unified Android packaging wrapper for OarChat (`nsh package --target android`).
#
# Supports BOTH:
#   - Direct GitHub Releases signed APK (`--format apk`, retains REQUEST_INSTALL_PACKAGES)
#   - Google Play App Bundle (`--format aab`, strips REQUEST_INSTALL_PACKAGES per Play policy)
#
# Automatically bundles Firebase Cloud Messaging (`firebase-messaging` + `oarchat-fcm-bridge.aar`
# + `oarchat-google-services.aar`) whenever `--google-services <path>`,
# `ANDROID_GOOGLE_SERVICES_JSON`, or `ANDROID_GOOGLE_SERVICES_JSON_BASE64` is provided.
# Without Google config, cleanly packages a FOSS/no-GMS Android build without mutating git state.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
APP_DIR="${REPO_ROOT}/apps/oarchat"
NSH_JSON="${APP_DIR}/nsh.json"

FORMAT="apk"
APP_ID="com.omachat.omachat_app"
APP_VERSION=""
BUILD_NUMBER=""
OUT_DIR=""
KEYSTORE=""
KEY_ALIAS=""
ABI=""
GOOGLE_SERVICES="${ANDROID_GOOGLE_SERVICES_JSON:-}"
EXTRA_ARGS=()

while [[ $# -gt 0 ]]; do
  case "$1" in
    --format) FORMAT="$2"; shift 2 ;;
    --id) APP_ID="$2"; shift 2 ;;
    --app-version) APP_VERSION="$2"; shift 2 ;;
    --build) BUILD_NUMBER="$2"; shift 2 ;;
    -o|--out) OUT_DIR="$2"; shift 2 ;;
    --keystore) KEYSTORE="$2"; shift 2 ;;
    --key-alias) KEY_ALIAS="$2"; shift 2 ;;
    --abi) ABI="$2"; shift 2 ;;
    --google-services) GOOGLE_SERVICES="$2"; shift 2 ;;
    --) shift; EXTRA_ARGS+=("$@"); break ;;
    *) EXTRA_ARGS+=("$1"); shift ;;
  esac
done

if [[ "${FORMAT}" != "apk" && "${FORMAT}" != "aab" ]]; then
  echo "ERROR: --format must be 'apk' or 'aab' (got '${FORMAT}')" >&2
  exit 1
fi

abs_path() {
  python3 -c 'import os, sys; print(os.path.abspath(os.path.expanduser(sys.argv[1])))' "$1"
}
[[ -n "${OUT_DIR}" ]] && OUT_DIR="$(abs_path "${OUT_DIR}")"
[[ -n "${KEYSTORE}" ]] && KEYSTORE="$(abs_path "${KEYSTORE}")"
[[ -n "${GOOGLE_SERVICES}" ]] && GOOGLE_SERVICES="$(abs_path "${GOOGLE_SERVICES}")"

TMP_DIR="$(mktemp -d)"
BACKUP_NSH_JSON="${TMP_DIR}/nsh.json.orig"
cp "${NSH_JSON}" "${BACKUP_NSH_JSON}"
cleanup() {
  if [[ -f "${BACKUP_NSH_JSON}" ]]; then
    cp "${BACKUP_NSH_JSON}" "${NSH_JSON}"
  fi
  rm -rf "${TMP_DIR}"
}
trap cleanup EXIT

if [[ -z "${GOOGLE_SERVICES}" && -n "${ANDROID_GOOGLE_SERVICES_JSON_BASE64:-}" ]]; then
  GOOGLE_SERVICES="${TMP_DIR}/google-services.json"
  umask 077
  printf '%s' "${ANDROID_GOOGLE_SERVICES_JSON_BASE64}" | base64 -d > "${GOOGLE_SERVICES}"
fi

FCM_LIBS_JSON=""
if [[ -n "${GOOGLE_SERVICES}" ]]; then
  if [[ ! -f "${GOOGLE_SERVICES}" ]]; then
    echo "ERROR: google-services.json not found at ${GOOGLE_SERVICES}" >&2
    exit 1
  fi
  python3 "${REPO_ROOT}/scripts/android/prepare_fcm_libraries.py" \
    --google-services "${GOOGLE_SERVICES}" \
    --package-name "${APP_ID}" \
    --out-dir "${APP_DIR}/.nsh/fcm-libs"
  FCM_LIBS_JSON="${APP_DIR}/.nsh/fcm-libs/libraries.json"
fi

# Patch apps/oarchat/nsh.json temporarily for packaging (restored unconditionally on EXIT):
# - For Google Play `.aab`, strip REQUEST_INSTALL_PACKAGES per Play policy.
# - When FCM libraries were prepared, merge them into `android.libraries`.
python3 - "${NSH_JSON}" "${FORMAT}" "${FCM_LIBS_JSON}" <<'PY'
import json, sys

nsh_path, fmt, libs_json = sys.argv[1:4]
with open(nsh_path, "r", encoding="utf-8") as f:
    cfg = json.load(f)

android = cfg.setdefault("android", {})
if fmt == "aab":
    perms = android.get("permissions") or []
    perms = [p for p in perms if p != "android.permission.REQUEST_INSTALL_PACKAGES"]
    android["permissions"] = perms

if libs_json:
    with open(libs_json, "r", encoding="utf-8") as f:
        extra_libs = json.load(f).get("libraries") or []
    existing = android.get("libraries") or []
    merged = list(existing)
    for lib in extra_libs:
        if lib not in merged:
            merged.append(lib)
    android["libraries"] = merged

with open(nsh_path, "w", encoding="utf-8") as f:
    json.dump(cfg, f, indent=2, ensure_ascii=False)
    f.write("\n")
PY

if [[ -z "${ANDROID_HOME:-}" && -d "${HOME}/Library/Android/sdk" ]]; then
  export ANDROID_HOME="${HOME}/Library/Android/sdk"
fi
if [[ -z "${ANDROID_NDK_HOME:-}" && -n "${ANDROID_NDK_LATEST_HOME:-}" ]]; then
  export ANDROID_NDK_HOME="${ANDROID_NDK_LATEST_HOME}"
elif [[ -z "${ANDROID_NDK_HOME:-}" && -n "${ANDROID_HOME:-}" && -d "${ANDROID_HOME}/ndk" ]]; then
  LATEST_NDK="$(ls -1 "${ANDROID_HOME}/ndk" | sort -V | tail -n 1 || true)"
  if [[ -n "${LATEST_NDK}" ]]; then
    export ANDROID_NDK_HOME="${ANDROID_HOME}/ndk/${LATEST_NDK}"
  fi
fi

ARGS=(
  --target android
  --id "${APP_ID}"
  --format "${FORMAT}"
)
[[ -n "${APP_VERSION}" ]] && ARGS+=(--app-version "${APP_VERSION}")
[[ -n "${BUILD_NUMBER}" ]] && ARGS+=(--build "${BUILD_NUMBER}")
[[ -n "${OUT_DIR}" ]] && ARGS+=(-o "${OUT_DIR}")
[[ -n "${KEYSTORE}" ]] && ARGS+=(--keystore "${KEYSTORE}")
[[ -n "${KEY_ALIAS}" ]] && ARGS+=(--key-alias "${KEY_ALIAS}")
[[ -n "${ABI}" ]] && ARGS+=(--abi "${ABI}")
if [[ ${#EXTRA_ARGS[@]} -gt 0 ]]; then
  ARGS+=("${EXTRA_ARGS[@]}")
fi

REMAP_FLAGS="--remap-path-prefix=${HOME}=/build --remap-path-prefix=${REPO_ROOT}=/workspace"
case " ${CARGO_BUILD_RUSTFLAGS:-} " in
  *"--remap-path-prefix=${REPO_ROOT}=/workspace"*) ;;
  *) export CARGO_BUILD_RUSTFLAGS="${CARGO_BUILD_RUSTFLAGS:+${CARGO_BUILD_RUSTFLAGS} }${REMAP_FLAGS}" ;;
esac
case " ${RUSTFLAGS:-} " in
  *"--remap-path-prefix=${REPO_ROOT}=/workspace"*) ;;
  *) export RUSTFLAGS="${RUSTFLAGS:+${RUSTFLAGS} }${REMAP_FLAGS}" ;;
esac

cd "${APP_DIR}"
nsh package "${ARGS[@]}" .
