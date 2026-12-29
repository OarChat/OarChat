#!/usr/bin/env sh
# OarChat Official One-Line Self-Hosting Installer (AGPL-3.0-only · $0 Forever)
# Usage:
#   curl -fsSL https://oarchat.com/install.sh | sh
#
# Supports 3 exposure modes out of the box:
#   1) caddy  — Automatic HTTPS (Let's Encrypt TLS 1.3) via Caddy reverse proxy
#   2) tunnel — Cloudflare Tunnel (cloudflared) with zero open inbound ports
#   3) local  — Plain 2-container stack on 127.0.0.1:8091 (existing proxy / eval)
#
# Non-interactive examples:
#   curl -fsSL https://oarchat.com/install.sh | sh -s -- \
#     --mode caddy --domain chat.example.com --non-interactive
#   curl -fsSL https://oarchat.com/install.sh | OARCHAT_TUNNEL_TOKEN="<CF_TOKEN>" sh -s -- \
#     --mode tunnel --domain chat.example.com --non-interactive
#   # Or supply secrets from private (chmod 600) files via --tunnel-token-file / --resend-key-file / --admin-password-file
#
# Source & Docs: https://oarchat.com/docs/ · https://github.com/OarChat/OarChat

set -eu

NL='
'
CR="$(printf '\r')"

REPO_URL="${OARCHAT_REPO_URL:-https://github.com/OarChat/OarChat.git}"
REPO_BRANCH="${OARCHAT_BRANCH:-main}"
OARCHAT_IMAGE_EXPLICIT=0
if [ -n "${OARCHAT_IMAGE:-}" ]; then
  OARCHAT_IMAGE_EXPLICIT=1
fi
OARCHAT_IMAGE="${OARCHAT_IMAGE:-ghcr.io/oarchat/oarchat:latest}"
BUILD_FROM_SOURCE="${OARCHAT_BUILD_FROM_SOURCE:-0}"
INSTALL_DIR="${OARCHAT_DIR:-}"
MODE="${OARCHAT_MODE:-}"
DOMAIN="${OARCHAT_DOMAIN:-}"
TUNNEL_TOKEN="${OARCHAT_TUNNEL_TOKEN:-}"
RESEND_KEY="${OARCHAT_RESEND_API_KEY:-}"
MAIL_FROM="${OARCHAT_MAIL_FROM:-}"
ADMIN_EMAIL="${OARCHAT_ADMIN_EMAIL:-}"
ADMIN_PASSWORD="${OARCHAT_ADMIN_PASSWORD:-}"
ADMIN_NAME="${OARCHAT_ADMIN_NAME:-Workspace Owner}"
NON_INTERACTIVE="${OARCHAT_NON_INTERACTIVE:-0}"
DRY_RUN="${OARCHAT_DRY_RUN:-0}"
SKIP_CLONE="${OARCHAT_SKIP_CLONE:-0}"
PROXY_SUBNET="${OARCHAT_PROXY_SUBNET:-172.30.240.0/28}"
PROXY_IP="${OARCHAT_PROXY_IP:-}"
BACKEND_PROXY_IP="${OARCHAT_BACKEND_PROXY_IP:-}"
PROXY_GATEWAY=""

CADDY_IMAGE="${OARCHAT_CADDY_IMAGE:-caddy:2.10.0-alpine}"
CLOUDFLARED_IMAGE="${OARCHAT_CLOUDFLARED_IMAGE:-cloudflare/cloudflared:2025.4.2}"

# --- Output helpers ----------------------------------------------------------

if [ -t 1 ]; then
  C_RESET="$(printf '\033[0m')"
  C_BOLD="$(printf '\033[1m')"
  C_BLUE="$(printf '\033[34m')"
  C_GREEN="$(printf '\033[32m')"
  C_YELLOW="$(printf '\033[33m')"
  C_RED="$(printf '\033[31m')"
else
  C_RESET=""
  C_BOLD=""
  C_BLUE=""
  C_GREEN=""
  C_YELLOW=""
  C_RED=""
fi

info()  { printf '%s[oarchat]%s %s\n' "$C_BLUE$C_BOLD" "$C_RESET" "$*"; }
ok()    { printf '%s[  ok   ]%s %s\n' "$C_GREEN$C_BOLD" "$C_RESET" "$*"; }
warn()  { printf '%s[ warn  ]%s %s\n' "$C_YELLOW$C_BOLD" "$C_RESET" "$*" >&2; }
die()   { printf '%s[ error ]%s %s\n' "$C_RED$C_BOLD" "$C_RESET" "$*" >&2; exit 1; }

has_crlf() {
  case "$1" in
    *"$NL"*|*"$CR"*) return 0 ;;
    *) return 1 ;;
  esac
}

has_ctrl() {
  if has_crlf "$1"; then
    return 0
  fi
  _hc_clean="$(printf '%s' "$1" | tr -d '\001-\037\177')"
  [ "$_hc_clean" != "$1" ]
}

validate_single_line() {
  _vsl_name="$1"
  _vsl_val="$2"
  if has_crlf "$_vsl_val"; then
    die "$_vsl_name must not contain newline or carriage return characters."
  fi
}

read_secret_file() {
  _rsf_flag="$1"
  _rsf_path="$2"
  [ -n "$_rsf_path" ] || die "$_rsf_flag requires a file path"
  if [ "$_rsf_path" = "-" ]; then
    _rsf_raw="$(cat; printf 'x')"
  else
    [ -f "$_rsf_path" ] && [ -r "$_rsf_path" ] || die "$_rsf_flag: unreadable file '$_rsf_path'"
    _rsf_raw="$(cat "$_rsf_path"; printf 'x')"
  fi
  _rsf_raw="${_rsf_raw%x}"
  # Strip a single trailing LF or CRLF
  _rsf_raw="${_rsf_raw%"$NL"}"
  _rsf_raw="${_rsf_raw%"$CR"}"
  if has_crlf "$_rsf_raw"; then
    die "$_rsf_flag: secret value must be a single line without embedded newlines."
  fi
  _SECRET_VALUE="$_rsf_raw"
}

usage() {
  cat <<'EOF'
OarChat One-Line Self-Hosting Installer (AGPLv3 · $0 Forever)

Usage:
  curl -fsSL https://oarchat.com/install.sh | sh
  sh install.sh [OPTIONS]

Options:
  --dir <path>                    Target install directory (default: /opt/oarchat if root, else ./oarchat)
  --mode <caddy|tunnel|local>     Exposure mode:
                                    caddy  = Automatic Let's Encrypt HTTPS via Caddy (ports 80/443)
                                    tunnel = Cloudflare Tunnel via cloudflared (zero open inbound ports)
                                    local  = 2-container stack on 127.0.0.1:8091 (existing proxy or eval)
  --domain <host>                 Public domain without scheme (e.g. chat.example.com)
  --tunnel-token-file <path>      Read Cloudflare Tunnel token from a private file or '-' for stdin
                                  (or set OARCHAT_TUNNEL_TOKEN env var / use interactive masked prompt)
  --resend-key-file <path>        Read optional Resend API key from a private file or '-' for stdin
                                  (or set OARCHAT_RESEND_API_KEY env var / use interactive masked prompt)
  --mail-from <addr>              Optional sender header (e.g. "OarChat <noreply@example.com>")
  --admin-email <email>           Optional initial Ops Console owner email to bootstrap
  --admin-password-file <path>    Read initial Ops Console owner password (min 12 chars) from a private
                                  file or '-' for stdin (or set OARCHAT_ADMIN_PASSWORD env var)
  --admin-name <name>             Optional initial Ops Console owner display name
  --branch <name>                 Git branch to clone (default: main)
  --image <ref>                   Prebuilt container image to pull (default: ghcr.io/oarchat/oarchat:latest)
  --build-from-source             Build backend/Dockerfile locally instead of pulling the prebuilt GHCR image
  --skip-clone                    Use existing repository inside --dir without git clone/pull
  --non-interactive               Fail instead of prompting if required values are missing
  --dry-run                       Generate .env / Caddyfile / override compose & validate config without starting containers
  -h, --help                      Show this help message
EOF
}

while [ $# -gt 0 ]; do
  case "$1" in
    --dir)                 [ $# -ge 2 ] || die "--dir requires a value"; INSTALL_DIR="$2"; shift 2 ;;
    --mode)                [ $# -ge 2 ] || die "--mode requires a value"; MODE="$2"; shift 2 ;;
    --domain)              [ $# -ge 2 ] || die "--domain requires a value"; DOMAIN="$2"; shift 2 ;;
    --tunnel-token|--tunnel-token=*)
                           die "--tunnel-token is not accepted on the command line (argv leaks secrets to ps / /proc). Use --tunnel-token-file <path>, the OARCHAT_TUNNEL_TOKEN environment variable, or the interactive masked prompt." ;;
    --tunnel-token-file)   [ $# -ge 2 ] || die "--tunnel-token-file requires a path"; read_secret_file --tunnel-token-file "$2"; TUNNEL_TOKEN="$_SECRET_VALUE"; shift 2 ;;
    --resend-key|--resend-key=*)
                           die "--resend-key is not accepted on the command line (argv leaks secrets to ps / /proc). Use --resend-key-file <path>, the OARCHAT_RESEND_API_KEY environment variable, or the interactive masked prompt." ;;
    --resend-key-file)     [ $# -ge 2 ] || die "--resend-key-file requires a path"; read_secret_file --resend-key-file "$2"; RESEND_KEY="$_SECRET_VALUE"; shift 2 ;;
    --mail-from)           [ $# -ge 2 ] || die "--mail-from requires a value"; MAIL_FROM="$2"; shift 2 ;;
    --admin-email)         [ $# -ge 2 ] || die "--admin-email requires a value"; ADMIN_EMAIL="$2"; shift 2 ;;
    --admin-password|--admin-password=*)
                           die "--admin-password is not accepted on the command line (argv leaks secrets to ps / /proc). Use --admin-password-file <path> or the OARCHAT_ADMIN_PASSWORD environment variable." ;;
    --admin-password-file) [ $# -ge 2 ] || die "--admin-password-file requires a path"; read_secret_file --admin-password-file "$2"; ADMIN_PASSWORD="$_SECRET_VALUE"; shift 2 ;;
    --admin-name)          [ $# -ge 2 ] || die "--admin-name requires a value"; ADMIN_NAME="$2"; shift 2 ;;
    --branch)              [ $# -ge 2 ] || die "--branch requires a value"; REPO_BRANCH="$2"; shift 2 ;;
    --image)               [ $# -ge 2 ] || die "--image requires a value"; OARCHAT_IMAGE="$2"; OARCHAT_IMAGE_EXPLICIT=1; shift 2 ;;
    --build-from-source)   BUILD_FROM_SOURCE=1; shift ;;
    --skip-clone)          SKIP_CLONE=1; shift ;;
    --non-interactive)     NON_INTERACTIVE=1; shift ;;
    --dry-run)             DRY_RUN=1; shift ;;
    -h|--help)             usage; exit 0 ;;
    *)                     die "Unknown option: $1 (run with --help for usage)" ;;
  esac
done

# --- Utility functions -------------------------------------------------------

has_cmd() { command -v "$1" >/dev/null 2>&1; }

can_prompt() {
  [ "$NON_INTERACTIVE" = "0" ] && ( : </dev/tty >/dev/tty ) 2>/dev/null
}

prompt_read() {
  # $1 = prompt text, $2 = default value, output on stdout
  _pr_msg="$1"
  _pr_def="${2:-}"
  if ! can_prompt; then
    printf '%s' "$_pr_def"
    return 0
  fi
  if [ -n "$_pr_def" ]; then
    printf '%s [%s]: ' "$_pr_msg" "$_pr_def" >/dev/tty
  else
    printf '%s: ' "$_pr_msg" >/dev/tty
  fi
  IFS= read -r _pr_ans </dev/tty || _pr_ans=""
  if [ -z "$_pr_ans" ]; then
    printf '%s' "$_pr_def"
  else
    printf '%s' "$_pr_ans"
  fi
}

prompt_secret() {
  _ps_msg="$1"
  if ! can_prompt; then
    printf ''
    return 0
  fi
  printf '%s: ' "$_ps_msg" >/dev/tty
  if has_cmd stty; then
    _ps_old_stty="$(stty -g </dev/tty 2>/dev/null || true)"
    stty -echo </dev/tty 2>/dev/null || true
    IFS= read -r _ps_ans </dev/tty || _ps_ans=""
    if [ -n "$_ps_old_stty" ]; then
      stty "$_ps_old_stty" </dev/tty 2>/dev/null || stty echo </dev/tty 2>/dev/null || true
    else
      stty echo </dev/tty 2>/dev/null || true
    fi
    printf '\n' >/dev/tty
  else
    IFS= read -r _ps_ans </dev/tty || _ps_ans=""
  fi
  printf '%s' "$_ps_ans"
}

gen_hex() {
  # $1 = byte count (outputs 2*N lowercase hex chars, URL-safe)
  _n="$1"
  if has_cmd openssl; then
    openssl rand -hex "$_n"
  elif [ -r /dev/urandom ] && has_cmd od; then
    od -An -tx1 -N "$_n" /dev/urandom | tr -d ' \n\r\t'
  elif has_cmd python3; then
    python3 -c "import secrets; print(secrets.token_hex($_n))"
  else
    die "Need openssl, python3, or /dev/urandom + od to generate cryptographic secrets."
  fi
}

strip_scheme() {
  # Normalize "https://chat.example.com/" -> "chat.example.com" (POSIX sed compatible)
  printf '%s' "$1" | sed -e 's#^[Hh][Tt][Tt][Pp][Ss]://##' -e 's#^[Hh][Tt][Tt][Pp]://##' -e 's#/.*$##' -e 's#[[:space:]]##g'
}

validate_domain() {
  _d="$1"
  # Reject empty values, CR/LF, whitespace, Caddy/env metacharacters, and invalid labels
  if has_crlf "$_d"; then
    return 1
  fi
  case "$_d" in
    ""|.*|*.|*..*|-*|*-|*.-*|*-.*)
      return 1
      ;;
  esac
  # Ensure single-line strict hostname characters only: [A-Za-z0-9.-]
  if [ "$(printf '%s\n' "$_d" | wc -l | tr -d '[:space:]')" != "1" ]; then
    return 1
  fi
  case "$_d" in
    *[!A-Za-z0-9.-]*)
      return 1
      ;;
  esac
  case "$_d" in
    *.*)
      [ "${#_d}" -le 253 ] || return 1
      return 0
      ;;
    *)
      return 1
      ;;
  esac
}

validate_ipv4() {
  _ip="$1"
  if has_crlf "$_ip"; then
    return 1
  fi
  case "$_ip" in
    *[!0-9.]*|""|.*|*.|*..*) return 1 ;;
  esac
  _old_ifs="$IFS"
  IFS='.'
  # shellcheck disable=SC2086
  set -- $_ip
  IFS="$_old_ifs"
  [ $# -eq 4 ] || return 1
  for _oct in "$1" "$2" "$3" "$4"; do
    [ -n "$_oct" ] || return 1
    [ "${#_oct}" -le 3 ] || return 1
    case "$_oct" in
      0?*) return 1 ;;
    esac
    [ "$_oct" -ge 0 ] && [ "$_oct" -le 255 ] || return 1
  done
  return 0
}

validate_ipv4_cidr() {
  _cidr="$1"
  if has_crlf "$_cidr"; then
    return 1
  fi
  case "$_cidr" in
    */*/*) return 1 ;;
    */*) ;;
    *) return 1 ;;
  esac
  _c_ip="${_cidr%/*}"
  _c_pfx="${_cidr#*/}"
  validate_ipv4 "$_c_ip" || return 1
  case "$_c_pfx" in
    ""|*[!0-9]*|0?*) return 1 ;;
  esac
  [ "$_c_pfx" -ge 0 ] && [ "$_c_pfx" -le 32 ] || return 1
  return 0
}

ipv4_to_hilo() {
  # Splits a validated IPv4 address into two 16-bit integers (_IPV4_HI, _IPV4_LO)
  # so subnet arithmetic never overflows 32-bit POSIX shells.
  _old_ifs="$IFS"
  IFS='.'
  # shellcheck disable=SC2086
  set -- $1
  IFS="$_old_ifs"
  _IPV4_HI=$(( ($1 * 256) + $2 ))
  _IPV4_LO=$(( ($3 * 256) + $4 ))
}

hilo_to_ipv4() {
  printf '%d.%d.%d.%d' $(( $1 >> 8 )) $(( $1 & 255 )) $(( $2 >> 8 )) $(( $2 & 255 ))
}

resolve_proxy_network_ips() {
  validate_ipv4_cidr "$PROXY_SUBNET" || die "Invalid OARCHAT_PROXY_SUBNET: '$PROXY_SUBNET'"
  _net_ip="${PROXY_SUBNET%/*}"
  _net_pfx="${PROXY_SUBNET#*/}"
  if [ "$_net_pfx" -lt 1 ] || [ "$_net_pfx" -gt 29 ]; then
    die "OARCHAT_PROXY_SUBNET prefix must be between /1 and /29 to fit gateway, proxy, and backend IPs (got '$PROXY_SUBNET')."
  fi

  if [ "$_net_pfx" -le 16 ]; then
    _hi_inv=$(( (1 << (16 - _net_pfx)) - 1 ))
    _hi_mask=$(( 65535 - _hi_inv ))
    _lo_inv=65535
    _lo_mask=0
  else
    _hi_inv=0
    _hi_mask=65535
    _lo_inv=$(( (1 << (32 - _net_pfx)) - 1 ))
    _lo_mask=$(( 65535 - _lo_inv ))
  fi

  ipv4_to_hilo "$_net_ip"
  _sub_hi=$(( _IPV4_HI & _hi_mask ))
  _sub_lo=$(( _IPV4_LO & _lo_mask ))
  if [ "$_IPV4_HI" -ne "$_sub_hi" ] || [ "$_IPV4_LO" -ne "$_sub_lo" ]; then
    die "OARCHAT_PROXY_SUBNET must use a canonical network address (expected '$(hilo_to_ipv4 "$_sub_hi" "$_sub_lo")/$_net_pfx', got '$PROXY_SUBNET')."
  fi

  _bcast_hi=$(( _sub_hi | _hi_inv ))
  _bcast_lo=$(( _sub_lo | _lo_inv ))
  PROXY_GATEWAY="$(hilo_to_ipv4 "$_sub_hi" $(( _sub_lo + 1 )))"
  _host2_ip="$(hilo_to_ipv4 "$_sub_hi" $(( _sub_lo + 2 )))"
  _host3_ip="$(hilo_to_ipv4 "$_sub_hi" $(( _sub_lo + 3 )))"

  if [ -z "$PROXY_IP" ]; then
    PROXY_IP="$_host2_ip"
  fi
  validate_ipv4 "$PROXY_IP" || die "Invalid OARCHAT_PROXY_IP: '$PROXY_IP'"
  ipv4_to_hilo "$PROXY_IP"
  if [ $(( _IPV4_HI & _hi_mask )) -ne "$_sub_hi" ] || [ $(( _IPV4_LO & _lo_mask )) -ne "$_sub_lo" ]; then
    die "OARCHAT_PROXY_IP ('$PROXY_IP') is outside OARCHAT_PROXY_SUBNET ('$PROXY_SUBNET')."
  fi
  if { [ "$_IPV4_HI" -eq "$_sub_hi" ] && [ "$_IPV4_LO" -eq "$_sub_lo" ]; } \
    || { [ "$_IPV4_HI" -eq "$_bcast_hi" ] && [ "$_IPV4_LO" -eq "$_bcast_lo" ]; } \
    || [ "$PROXY_IP" = "$PROXY_GATEWAY" ]; then
    die "OARCHAT_PROXY_IP ('$PROXY_IP') must be a usable host IP distinct from network, broadcast, and gateway ('$PROXY_GATEWAY')."
  fi

  if [ -z "$BACKEND_PROXY_IP" ]; then
    if [ "$PROXY_IP" != "$_host2_ip" ]; then
      BACKEND_PROXY_IP="$_host2_ip"
    else
      BACKEND_PROXY_IP="$_host3_ip"
    fi
  fi
  validate_ipv4 "$BACKEND_PROXY_IP" || die "Invalid OARCHAT_BACKEND_PROXY_IP: '$BACKEND_PROXY_IP'"
  ipv4_to_hilo "$BACKEND_PROXY_IP"
  if [ $(( _IPV4_HI & _hi_mask )) -ne "$_sub_hi" ] || [ $(( _IPV4_LO & _lo_mask )) -ne "$_sub_lo" ]; then
    die "OARCHAT_BACKEND_PROXY_IP ('$BACKEND_PROXY_IP') is outside OARCHAT_PROXY_SUBNET ('$PROXY_SUBNET')."
  fi
  if { [ "$_IPV4_HI" -eq "$_sub_hi" ] && [ "$_IPV4_LO" -eq "$_sub_lo" ]; } \
    || { [ "$_IPV4_HI" -eq "$_bcast_hi" ] && [ "$_IPV4_LO" -eq "$_bcast_lo" ]; } \
    || [ "$BACKEND_PROXY_IP" = "$PROXY_GATEWAY" ]; then
    die "OARCHAT_BACKEND_PROXY_IP ('$BACKEND_PROXY_IP') must be a usable host IP distinct from network, broadcast, and gateway ('$PROXY_GATEWAY')."
  fi
  if [ "$BACKEND_PROXY_IP" = "$PROXY_IP" ]; then
    die "OARCHAT_BACKEND_PROXY_IP ('$BACKEND_PROXY_IP') must be distinct from OARCHAT_PROXY_IP ('$PROXY_IP')."
  fi
}

validate_image_ref() {
  _img="$1"
  if [ -z "$_img" ] || has_crlf "$_img"; then
    return 1
  fi
  if [ "$(printf '%s\n' "$_img" | wc -l | tr -d '[:space:]')" != "1" ]; then
    return 1
  fi
  case "$_img" in
    *[!A-Za-z0-9._:@/-]*|-*)
      return 1
      ;;
  esac
  return 0
}

is_placeholder_secret() {
  case "$1" in
    ""|CHANGE_ME*|change_me*|REPLACE_ME*|\<*\>)
      return 0
      ;;
    *)
      return 1
      ;;
  esac
}

read_existing_env() {
  # $1 = .env path, $2 = key (strips optional surrounding double quotes)
  if [ -f "$1" ]; then
    sed -n "s/^$2=//p" "$1" | tail -n 1 | sed -e 's/^"//' -e 's/"$//'
  fi
}

quote_env_val() {
  # Reject CR/LF and control characters to prevent .env line injection;
  # escape backslashes and double quotes for safe .env double-quoted values.
  if has_ctrl "$1"; then
    die "Refusing to write control or newline characters (CR/LF) into .env."
  fi
  printf '%s' "$1" | tr -d '\r\n' | sed -e 's/\\/\\\\/g' -e 's/"/\\"/g'
}

# --- Banner & prerequisite check ---------------------------------------------

printf '\n'
printf '%sOarChat Self-Hosted Installer%s  (AGPLv3 · $0 Forever · 2-Container Rust + PostgreSQL 16)\n' "$C_BOLD" "$C_RESET"
printf 'Docs: https://oarchat.com/docs/  |  Repo: %s\n\n' "$REPO_URL"

if [ "$DRY_RUN" = "0" ]; then
  has_cmd docker || die "Docker is not installed. Install Docker first: https://docs.docker.com/engine/install/"
  docker compose version >/dev/null 2>&1 || die "Docker Compose v2 plugin ('docker compose') is required."
  docker info >/dev/null 2>&1 || die "Cannot talk to the Docker daemon. Start Docker or run with sudo/docker group access."
  ok "Docker and Docker Compose v2 detected."
else
  info "Running in --dry-run mode (files will be generated without starting containers)."
fi

# --- Resolve install directory -----------------------------------------------

if [ -z "$INSTALL_DIR" ]; then
  if [ -f "./docker-compose.yml" ] && [ -f "./backend/Dockerfile" ]; then
    INSTALL_DIR="$(pwd)"
    SKIP_CLONE=1
  elif [ "$(id -u)" = "0" ]; then
    INSTALL_DIR="/opt/oarchat"
  else
    INSTALL_DIR="./oarchat"
  fi
fi

# --- Choose exposure mode ----------------------------------------------------

if [ -z "$MODE" ]; then
  if can_prompt; then
    printf '%sChoose how to expose OarChat:%s\n' "$C_BOLD" "$C_RESET" >/dev/tty
    printf '  1) Auto-HTTPS via Caddy (Let'\''s Encrypt TLS 1.3 on ports 80/443 — recommended for VPS)\n' >/dev/tty
    printf '  2) Cloudflare Tunnel (cloudflared — zero open inbound ports, great for home/NAS/firewalled VPS)\n' >/dev/tty
    printf '  3) Local / Existing Reverse Proxy (bind 127.0.0.1:8091 only — Nginx, Traefik, or local eval)\n' >/dev/tty
    _choice="$(prompt_read "Select mode [1/2/3]" "1")"
    case "$_choice" in
      1|caddy)  MODE="caddy" ;;
      2|tunnel) MODE="tunnel" ;;
      3|local)  MODE="local" ;;
      *)        die "Invalid choice: $_choice (expected 1, 2, or 3)" ;;
    esac
  else
    MODE="local"
  fi
fi

case "$MODE" in
  caddy|tunnel|local) ;;
  *) die "Invalid --mode '$MODE' (expected: caddy, tunnel, or local)" ;;
esac

# --- Gather domain / tunnel token / optional mail ----------------------------

if [ -n "$DOMAIN" ]; then
  validate_single_line "DOMAIN" "$DOMAIN"
  DOMAIN="$(strip_scheme "$DOMAIN")"
  validate_domain "$DOMAIN" || die "Invalid domain '$DOMAIN' (expected a valid hostname such as chat.example.com)."
fi

if [ "$MODE" = "caddy" ] || [ "$MODE" = "tunnel" ]; then
  if [ -z "$DOMAIN" ]; then
    _raw_domain="$(prompt_read "Public domain (e.g. chat.example.com)" "")"
    validate_single_line "DOMAIN" "$_raw_domain"
    DOMAIN="$(strip_scheme "$_raw_domain")"
  fi
  validate_domain "$DOMAIN" || die "A valid public domain (e.g. chat.example.com) is required for --mode $MODE."
fi

if [ "$MODE" = "tunnel" ]; then
  if [ -z "$TUNNEL_TOKEN" ]; then
    printf '\n' >/dev/tty 2>/dev/null || true
    info "In Cloudflare Zero Trust -> Networks -> Tunnels -> Create a Tunnel:"
    info "  1) Copy the tunnel token (eyJh...)"
    info "  2) Add a Public Hostname: https://$DOMAIN -> Service: http://omachat:8091"
    TUNNEL_TOKEN="$(prompt_secret "Cloudflare Tunnel token")"
  fi
  [ -n "$TUNNEL_TOKEN" ] || die "A Cloudflare Tunnel token is required for --mode tunnel (use --tunnel-token-file <path>, OARCHAT_TUNNEL_TOKEN, or interactive prompt)."
fi

if [ "$MODE" = "local" ] && [ -z "$DOMAIN" ] && can_prompt; then
  _raw_domain="$(prompt_read "Public HTTPS domain if behind an existing reverse proxy (leave blank for local http://127.0.0.1:8091)" "")"
  if [ -n "$_raw_domain" ]; then
    validate_single_line "DOMAIN" "$_raw_domain"
    DOMAIN="$(strip_scheme "$_raw_domain")"
    validate_domain "$DOMAIN" || die "Invalid domain: $DOMAIN"
  fi
fi

if [ -z "$RESEND_KEY" ] && can_prompt && [ "$MODE" != "local" ]; then
  RESEND_KEY="$(prompt_secret "Optional Resend API key for email verification/Magic Links (press Enter to configure later in Ops Console)")"
  if [ -n "$RESEND_KEY" ] && [ -z "$MAIL_FROM" ]; then
    MAIL_FROM="$(prompt_read "Sender address (MAIL_FROM)" "OarChat <noreply@$DOMAIN>")"
  fi
fi

if [ -n "$ADMIN_EMAIL" ] && [ -z "$ADMIN_PASSWORD" ]; then
  if can_prompt; then
    ADMIN_PASSWORD="$(prompt_secret "Initial Ops Console owner password for $ADMIN_EMAIL (min 12 chars)")"
  else
    die "--admin-email requires --admin-password-file <path> or OARCHAT_ADMIN_PASSWORD in non-interactive mode."
  fi
fi
if [ -n "$ADMIN_EMAIL" ]; then
  [ -n "$ADMIN_PASSWORD" ] || die "An initial Ops Console owner password is required when --admin-email is set (use --admin-password-file <path>, OARCHAT_ADMIN_PASSWORD, or interactive prompt)."
  [ "${#ADMIN_PASSWORD}" -ge 12 ] || die "Admin password must be at least 12 characters."
fi

# --- Clone or locate repository ----------------------------------------------

if [ "$SKIP_CLONE" = "0" ]; then
  if [ -d "$INSTALL_DIR/.git" ]; then
    info "Updating existing OarChat repository in $INSTALL_DIR..."
    git -C "$INSTALL_DIR" pull --ff-only origin "$REPO_BRANCH" || warn "git pull skipped (local modifications or detached HEAD); continuing with existing checkout."
  elif [ -f "$INSTALL_DIR/docker-compose.yml" ] && [ -f "$INSTALL_DIR/backend/Dockerfile" ]; then
    info "Using existing OarChat source directory: $INSTALL_DIR"
  else
    has_cmd git || die "git is required to clone OarChat. Install git or run from an extracted OarChat directory with --skip-clone."
    info "Cloning OarChat ($REPO_BRANCH) into $INSTALL_DIR..."
    git clone --depth 1 --branch "$REPO_BRANCH" "$REPO_URL" "$INSTALL_DIR"
  fi
else
  mkdir -p "$INSTALL_DIR"
fi

cd "$INSTALL_DIR"
INSTALL_DIR="$(pwd)"

if [ ! -f "$INSTALL_DIR/docker-compose.yml" ]; then
  die "docker-compose.yml not found in $INSTALL_DIR. Pass --dir pointing to an OarChat checkout."
fi

# --- Generate or preserve secrets & write .env -------------------------------

ENV_FILE="$INSTALL_DIR/.env"
EXISTING_PG_PW="$(read_existing_env "$ENV_FILE" "POSTGRES_PASSWORD")"
EXISTING_JWT="$(read_existing_env "$ENV_FILE" "JWT_SECRET")"
EXISTING_RESEND="$(read_existing_env "$ENV_FILE" "RESEND_API_KEY")"
EXISTING_MAIL_FROM="$(read_existing_env "$ENV_FILE" "MAIL_FROM")"
EXISTING_IMAGE="$(read_existing_env "$ENV_FILE" "OARCHAT_IMAGE")"

if [ "$OARCHAT_IMAGE_EXPLICIT" = "0" ] && [ -n "$EXISTING_IMAGE" ]; then
  OARCHAT_IMAGE="$EXISTING_IMAGE"
fi
validate_image_ref "$OARCHAT_IMAGE" || die "Invalid --image reference: '$OARCHAT_IMAGE' (allowed characters: A-Z a-z 0-9 . _ : @ / -)"
validate_image_ref "$CADDY_IMAGE" || die "Invalid OARCHAT_CADDY_IMAGE reference: '$CADDY_IMAGE' (allowed characters: A-Z a-z 0-9 . _ : @ / -)"
validate_image_ref "$CLOUDFLARED_IMAGE" || die "Invalid OARCHAT_CLOUDFLARED_IMAGE reference: '$CLOUDFLARED_IMAGE' (allowed characters: A-Z a-z 0-9 . _ : @ / -)"

if is_placeholder_secret "$EXISTING_PG_PW"; then
  EXISTING_PG_PW=""
fi
if is_placeholder_secret "$EXISTING_JWT"; then
  EXISTING_JWT=""
fi

POSTGRES_PASSWORD="${EXISTING_PG_PW:-$(gen_hex 24)}"
JWT_SECRET="${EXISTING_JWT:-$(gen_hex 32)}"
RESEND_KEY="${RESEND_KEY:-$EXISTING_RESEND}"
MAIL_FROM="${MAIL_FROM:-$EXISTING_MAIL_FROM}"

if [ -n "$RESEND_KEY" ] && [ -z "$MAIL_FROM" ]; then
  if [ -n "$DOMAIN" ]; then
    MAIL_FROM="OarChat <noreply@$DOMAIN>"
  else
    die "--mail-from is required when a Resend API key is configured without --domain (e.g. --mail-from 'OarChat <noreply@example.com>')."
  fi
fi

if [ -n "$EXISTING_PG_PW" ] || [ -n "$EXISTING_JWT" ]; then
  info "Preserving existing POSTGRES_PASSWORD and JWT_SECRET from $ENV_FILE."
else
  ok "Generated fresh cryptographic POSTGRES_PASSWORD (48 hex) and JWT_SECRET (64 hex)."
fi

if [ -n "$DOMAIN" ]; then
  validate_domain "$DOMAIN" || die "Invalid domain '$DOMAIN'."
  APP_ENV="production"
  APP_BASE_URL="https://$DOMAIN"
else
  APP_ENV="development"
  APP_BASE_URL="http://127.0.0.1:8091"
fi

if [ "$MODE" = "caddy" ] || [ "$MODE" = "tunnel" ]; then
  resolve_proxy_network_ips
  TRUST_PROXY_HEADERS="true"
  # Trust ONLY the single pinned /32 IP of the Caddy or cloudflared sidecar container on the
  # dedicated oarchat-proxy Docker network (port 8091 is not published to the host in proxy modes).
  TRUSTED_PROXY_CIDRS="${PROXY_IP}/32"
else
  TRUST_PROXY_HEADERS="false"
  TRUSTED_PROXY_CIDRS=""
fi

# Strictly validate every value destined for .env to block CR/LF or control-char injection
for _env_check in \
  "APP_ENV:$APP_ENV" \
  "OARCHAT_IMAGE:$OARCHAT_IMAGE" \
  "POSTGRES_PASSWORD:$POSTGRES_PASSWORD" \
  "JWT_SECRET:$JWT_SECRET" \
  "APP_BASE_URL:$APP_BASE_URL" \
  "TRUST_PROXY_HEADERS:$TRUST_PROXY_HEADERS" \
  "TRUSTED_PROXY_CIDRS:$TRUSTED_PROXY_CIDRS" \
  "RESEND_API_KEY:$RESEND_KEY" \
  "MAIL_FROM:$MAIL_FROM" \
  "CLOUDFLARE_TUNNEL_TOKEN:$TUNNEL_TOKEN" \
  "ADMIN_EMAIL:$ADMIN_EMAIL" \
  "ADMIN_NAME:$ADMIN_NAME" \
  "ADMIN_PASSWORD:$ADMIN_PASSWORD"
do
  _chk_name="${_env_check%%:*}"
  _chk_val="${_env_check#*:}"
  if has_ctrl "$_chk_val"; then
    die "$_chk_name must not contain newline, carriage return, or control characters."
  fi
done

case "$RESEND_KEY" in
  *[[:space:]]*) die "RESEND_API_KEY must not contain whitespace." ;;
esac
case "$TUNNEL_TOKEN" in
  *[[:space:]]*) die "CLOUDFLARE_TUNNEL_TOKEN must not contain whitespace." ;;
esac

QUOTED_MAIL_FROM="$(quote_env_val "$MAIL_FROM")" || exit 1

_old_umask="$(umask)"
umask 077
ENV_TMP=""
cleanup_env_tmp() {
  if [ -n "${ENV_TMP:-}" ] && [ -f "$ENV_TMP" ]; then
    rm -f "$ENV_TMP"
  fi
}
trap cleanup_env_tmp EXIT
trap 'cleanup_env_tmp; exit 129' HUP
trap 'cleanup_env_tmp; exit 130' INT
trap 'cleanup_env_tmp; exit 143' TERM
if has_cmd mktemp; then
  ENV_TMP="$(mktemp "$INSTALL_DIR/.env.tmp.XXXXXX")"
else
  ENV_TMP="$INSTALL_DIR/.env.tmp.$$"
  rm -f "$ENV_TMP"
  (set -C; : > "$ENV_TMP")
fi
chmod 600 "$ENV_TMP"

cat > "$ENV_TMP" <<EOF
# Generated by OarChat install.sh (AGPLv3 Self-Hosted · \$0 Forever)
# Keep this file private (chmod 600). Back up POSTGRES_PASSWORD and JWT_SECRET safely.

APP_ENV=$APP_ENV
OARCHAT_SELF_HOSTED=true
DB_MANAGED_CONFIG=true
OARCHAT_IMAGE=$OARCHAT_IMAGE

POSTGRES_USER=omachat
POSTGRES_PASSWORD=$POSTGRES_PASSWORD
POSTGRES_DB=omachat
JWT_SECRET=$JWT_SECRET

APP_BASE_URL=$APP_BASE_URL
PUBLIC_API_BASE_URL=$APP_BASE_URL
OARCHAT_BIND=127.0.0.1
PORT=8091
OARCHAT_ADMIN_BIND=127.0.0.1:9091

TRUST_PROXY_HEADERS=$TRUST_PROXY_HEADERS
TRUSTED_PROXY_CIDRS=$TRUSTED_PROXY_CIDRS

STORAGE_BACKEND=local
RESEND_API_KEY=$RESEND_KEY
MAIL_FROM="$QUOTED_MAIL_FROM"
EOF

if [ "$MODE" = "tunnel" ]; then
  printf 'CLOUDFLARE_TUNNEL_TOKEN=%s\n' "$TUNNEL_TOKEN" >> "$ENV_TMP"
fi
chmod 600 "$ENV_TMP"
mv -f "$ENV_TMP" "$ENV_FILE"
ENV_TMP=""
trap - EXIT HUP INT TERM
chmod 600 "$ENV_FILE"
umask "$_old_umask"
ok "Wrote $ENV_FILE atomically (mode 600)."

# --- Write mode-specific overlay (Caddy / Cloudflare Tunnel / clean local) ---

OVERRIDE_FILE="$INSTALL_DIR/docker-compose.override.yml"
CADDY_FILE="$INSTALL_DIR/Caddyfile"

if [ "$MODE" = "caddy" ]; then
  cat > "$CADDY_FILE" <<EOF
# Managed by OarChat install.sh — Automatic Let's Encrypt HTTPS + WebSocket reverse proxy
$DOMAIN {
    encode zstd gzip
    header {
        Strict-Transport-Security "max-age=63072000; includeSubDomains; preload"
        X-Content-Type-Options "nosniff"
        Referrer-Policy "strict-origin-when-cross-origin"
        -Server
    }
    reverse_proxy omachat:8091
}
EOF

  cat > "$OVERRIDE_FILE" <<EOF
# Generated by OarChat install.sh (--mode caddy)
# Backend port 8091 is NOT published on the host; traffic enters solely through the pinned Caddy sidecar ($PROXY_IP).
services:
  omachat:
    ports: !reset []
    networks:
      default: {}
      oarchat-proxy:
        ipv4_address: $BACKEND_PROXY_IP

  caddy:
    image: $CADDY_IMAGE
    restart: unless-stopped
    depends_on:
      - omachat
    ports:
      - "80:80"
      - "443:443"
      - "443:443/udp"
    volumes:
      - ./Caddyfile:/etc/caddy/Caddyfile:ro
      - oarchat-caddy-data:/data
      - oarchat-caddy-config:/config
    networks:
      oarchat-proxy:
        ipv4_address: $PROXY_IP

networks:
  oarchat-proxy:
    driver: bridge
    ipam:
      config:
        - subnet: $PROXY_SUBNET
          gateway: $PROXY_GATEWAY

volumes:
  oarchat-caddy-data:
  oarchat-caddy-config:
EOF
  ok "Configured Caddy automatic HTTPS ($CADDY_FILE + $OVERRIDE_FILE, pinned proxy IP $PROXY_IP/32, backend IP $BACKEND_PROXY_IP)."

elif [ "$MODE" = "tunnel" ]; then
  rm -f "$CADDY_FILE"
  cat > "$OVERRIDE_FILE" <<EOF
# Generated by OarChat install.sh (--mode tunnel)
# Zero open inbound ports — backend port 8091 is NOT published on the host; traffic enters solely
# through the pinned cloudflared sidecar ($PROXY_IP) targeting http://omachat:8091.
services:
  omachat:
    ports: !reset []
    networks:
      default: {}
      oarchat-proxy:
        ipv4_address: $BACKEND_PROXY_IP

  cloudflared:
    image: $CLOUDFLARED_IMAGE
    restart: unless-stopped
    depends_on:
      - omachat
    environment:
      TUNNEL_TOKEN: \${CLOUDFLARE_TUNNEL_TOKEN}
    command: tunnel --no-autoupdate run
    networks:
      oarchat-proxy:
        ipv4_address: $PROXY_IP

networks:
  oarchat-proxy:
    driver: bridge
    ipam:
      config:
        - subnet: $PROXY_SUBNET
          gateway: $PROXY_GATEWAY
EOF
  ok "Configured Cloudflare Tunnel sidecar ($OVERRIDE_FILE — zero open inbound ports, pinned proxy IP $PROXY_IP/32, backend IP $BACKEND_PROXY_IP)."

else
  rm -f "$OVERRIDE_FILE" "$CADDY_FILE"
  ok "Configured clean 2-container local stack (127.0.0.1:8091)."
fi

# --- Dry-run validation or live launch ---------------------------------------

if [ "$DRY_RUN" = "1" ]; then
  if has_cmd docker && docker compose version >/dev/null 2>&1; then
    docker compose config >/dev/null
    ok "Dry-run complete: docker compose config validated cleanly."
  else
    ok "Dry-run complete: generated configuration files in $INSTALL_DIR."
  fi
  exit 0
fi

if [ "$BUILD_FROM_SOURCE" = "1" ]; then
  info "Building and starting OarChat containers from source (first Rust build takes ~2-4 minutes)..."
  docker compose up -d --build
else
  info "Pulling prebuilt multi-arch OarChat image ($OARCHAT_IMAGE)..."
  if docker compose pull omachat; then
    ok "Prebuilt image pulled — starting OarChat without local Rust compilation."
    docker compose up -d --no-build
  else
    warn "Prebuilt image pull failed for $OARCHAT_IMAGE; falling back to local source build (~2-4 minutes)..."
    docker compose up -d --build
  fi
fi

info "Waiting for OarChat readiness probe (/readyz)..."
_ready=0
_i=0
while [ "$_i" -lt 60 ]; do
  if docker compose exec -T omachat curl -fsS http://127.0.0.1:8091/readyz >/dev/null 2>&1; then
    _ready=1
    break
  fi
  _i=$((_i + 1))
  sleep 2
done

if [ "$_ready" = "1" ]; then
  ok "OarChat is healthy and ready!"
else
  warn "OarChat containers started, but /readyz did not respond within 120s. Check logs: docker compose logs -f omachat"
fi

# --- Optional initial Ops Console owner bootstrap ----------------------------

ADMIN_CREATED=0
if [ -n "$ADMIN_EMAIL" ] && [ -n "$ADMIN_PASSWORD" ]; then
  info "Bootstrapping initial Ops Console owner ($ADMIN_EMAIL)..."
  if ADMIN_BOOTSTRAP_PASSWORD="$ADMIN_PASSWORD" \
    docker compose exec -T -e ADMIN_BOOTSTRAP_PASSWORD omachat oarchat-server --create-admin \
      --email "$ADMIN_EMAIL" \
      --name "$ADMIN_NAME" \
      --role owner; then
    ADMIN_CREATED=1
    ok "Created Ops Console owner: $ADMIN_EMAIL"
  else
    warn "Admin bootstrap returned non-zero (account may already exist)."
  fi
fi

# --- Final summary -----------------------------------------------------------

printf '\n%s====================================================================%s\n' "$C_GREEN$C_BOLD" "$C_RESET"
printf '%sOarChat Self-Hosted (AGPLv3 · $0 Forever) is up!%s\n' "$C_GREEN$C_BOLD" "$C_RESET"
printf '%s====================================================================%s\n' "$C_GREEN$C_BOLD" "$C_RESET"
printf '  Workspace URL : %s%s%s\n' "$C_BOLD" "$APP_BASE_URL" "$C_RESET"
printf '  Install Dir   : %s\n' "$INSTALL_DIR"
printf '  Exposure Mode : %s\n' "$MODE"
if [ "$MODE" = "local" ]; then
  printf '  Health Check  : http://127.0.0.1:8091/healthz\n'
else
  printf '  Health Check  : docker compose exec -T omachat curl -fsS http://127.0.0.1:8091/healthz\n'
fi
printf '  Ops Console   : Container loopback 127.0.0.1:9091 (Zero-Peek isolated; publish via OARCHAT_ADMIN_BIND=0.0.0.0:9091 + ADMIN_ALLOWED_CIDRS or tunnel into container)\n'
printf '  Push Relay    : 1,500/mo free official ID-Only mobile push enabled by default (optional $9/mo 500k/mo pack)\n'
printf '  R2 / S3 Tip   : Set ALLOWED_STORAGE_ENDPOINT_HOSTS in .env before configuring R2/S3 in Ops Console\n\n'

if [ "$MODE" = "tunnel" ]; then
  printf '%sCloudflare Tunnel checklist:%s\n' "$C_BOLD" "$C_RESET"
  printf '  Verify your Cloudflare Tunnel Public Hostname maps:\n'
  printf '    https://%s  ->  http://omachat:8091\n\n' "$DOMAIN"
fi

if [ "$ADMIN_CREATED" != "1" ]; then
  printf '%sNext step — create your first Zero-Peek Ops Console owner:%s\n' "$C_BOLD" "$C_RESET"
  printf '  cd %s && stty -echo && printf "Admin password: " && IFS= read -r ADMIN_BOOTSTRAP_PASSWORD && stty echo && echo && \\\n' "$INSTALL_DIR"
  printf '    ADMIN_BOOTSTRAP_PASSWORD="$ADMIN_BOOTSTRAP_PASSWORD" \\\n'
  printf '    docker compose exec -e ADMIN_BOOTSTRAP_PASSWORD omachat oarchat-server --create-admin \\\n'
  printf '    --email ops@%s --name "Official Owner" --role owner\n\n' "${DOMAIN:-example.com}"
fi

printf '%sUseful commands:%s\n' "$C_BOLD" "$C_RESET"
printf '  Logs    : cd %s && docker compose logs -f\n' "$INSTALL_DIR"
printf '  Upgrade : cd %s && docker compose pull && docker compose up -d --no-build\n' "$INSTALL_DIR"
printf '  Build   : cd %s && git pull && docker compose up -d --build  (source-build alternative)\n' "$INSTALL_DIR"
printf '  Backup  : cd %s && docker compose exec -T postgres pg_dump -U omachat omachat > backup.sql\n' "$INSTALL_DIR"
printf '  Docs    : https://oarchat.com/docs/\n\n'
