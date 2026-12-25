# Self-Hosting & One-Click Deploy Templates for OarChat (AGPLv3 · $0 Forever)

OarChat ships as a **2-container Pure Rust + PostgreSQL 16 stack** powered by official multi-arch prebuilt images (`linux/amd64` + `linux/arm64`) published to GitHub Container Registry with SLSA provenance attestations:

```bash
docker pull ghcr.io/oarchat/oarchat:latest
```

## Choose Your Deployment Method

| Platform | Best For | Config / Entrypoint | Guide |
| :--- | :--- | :--- | :--- |
| **1-Line Linux Installer** | Any Ubuntu/Debian/ARM64 VPS, NAS, or homelab (Caddy Auto-HTTPS or zero-port Cloudflare Tunnel) | [`scripts/install.sh`](../scripts/install.sh) (`curl -fsSL https://oarchat.com/install.sh \| sh`) | [oarchat.com/docs](https://oarchat.com/docs/) |
| **Docker Compose** | Existing Nginx / Traefik / Caddy reverse proxy | [`docker-compose.yml`](../docker-compose.yml) | [docker-compose.yml](../docker-compose.yml) |
| **Coolify** | Self-hosted PaaS on Hetzner (x86_64 or ARM64) with auto-HTTPS and auto-secrets | [`deploy/coolify/docker-compose.yml`](coolify/docker-compose.yml) | [Coolify Guide](coolify/README.md) |
| **Dokploy** | Self-hosted Docker/Swarm PaaS with Traefik HTTPS and blueprint variables | [`deploy/dokploy/docker-compose.yml`](dokploy/docker-compose.yml) | [Dokploy Guide](dokploy/README.md) |
| **Render** | Managed EU cloud PaaS with 1-click Blueprint + Managed PostgreSQL 16 | [`render.yaml`](../render.yaml) | [Render Guide](render/README.md) |
| **Railway** | Managed cloud PaaS with 1-click PostgreSQL 16 + Volume / R2 | [`railway.toml`](../railway.toml) | [Railway Guide](railway/README.md) |
| **Zeabur** | Multi-region PaaS with 1-click prebuilt template marketplace | [`deploy/zeabur/template.yaml`](zeabur/template.yaml) | [Zeabur Guide](zeabur/README.md) |

## Prebuilt Image Tags & Verification

Images are built natively on GitHub-hosted `ubuntu-24.04` (`linux/amd64`) and `ubuntu-24.04-arm` (`linux/arm64`) runners via [`.github/workflows/release-docker.yml`](../.github/workflows/release-docker.yml):

- `ghcr.io/oarchat/oarchat:latest` — latest stable `main` server image
- `ghcr.io/oarchat/oarchat:vX.Y.Z` / `:X.Y.Z` / `:X.Y` — pinned SemVer release tags
- `ghcr.io/oarchat/oarchat:sha-<commit>` — immutable commit digest tag

Verify provenance attestation with the GitHub CLI:

```bash
gh attestation verify oci://ghcr.io/oarchat/oarchat:latest --owner OarChat
```

## First-Boot Owner Bootstrap

After any deployment turns healthy on `GET /readyz`, create your initial Zero-Peek Ops Console owner inside the running server container:

```bash
oarchat-server --create-admin \
  --email ops@yourcompany.com \
  --password "<strong-password>" \
  --name "Official Owner" \
  --role owner
```

All self-hosted deployments run **AGPL-3.0-only ($0 forever)** with unlimited members, unlimited history, SSO, 6-platform lossless imports (Slack, Mattermost, Zulip, Rocket.Chat, Discord, Campfire/CSV), and **1,500 free monthly official ID-Only mobile push relay alerts**.
