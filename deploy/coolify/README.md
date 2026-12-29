# Deploy OarChat on Coolify (1-Click Docker Compose + Auto-HTTPS)

Deploy **OarChat AGPLv3 Self-Hosted ($0 forever)** on your own [Coolify](https://coolify.io/) server (Hetzner x86_64 or ARM64, DigitalOcean, homelab, or bare metal) with zero manual secret generation, instant prebuilt multi-arch GHCR pulls (`ghcr.io/oarchat/oarchat:latest`), and automatic Let's Encrypt HTTPS.

## 30-Second Coolify Setup

1. In your Coolify dashboard, open a project and click **+ New -> Public Repository** *(or **Docker Compose Empty** and paste [`docker-compose.yml`](docker-compose.yml) directly)*.
2. Enter the repository URL:
   ```text
   https://github.com/OarChat/OarChat
   ```
3. Configure the deployment settings:
   - **Branch**: `main`
   - **Build Pack**: `Docker Compose`
   - **Docker Compose Location**: `/deploy/coolify/docker-compose.yml`
   - *(Optional)* Pin a specific release tag by setting `OARCHAT_TAG=v1.0.4` in Environment Variables (defaults to `latest`).
4. Under **Domains** for the `oarchat` service, set your HTTPS domain (for example `https://chat.yourcompany.com:8091` — Coolify maps Traefik/Caddy TLS automatically to internal port `8091`).
5. Click **Deploy**. Coolify pulls `ghcr.io/oarchat/oarchat:latest` (`linux/amd64` + `linux/arm64`) directly with no Rust compilation on the host.

### What Coolify Auto-Provisions for You

[`deploy/coolify/docker-compose.yml`](docker-compose.yml) uses Coolify's native magic environment variables so the 2-container stack boots cleanly without typing a single secret:

- `SERVICE_URL_OARCHAT_8091` → automatically populates `APP_BASE_URL` & `PUBLIC_API_BASE_URL` with your HTTPS URL
- `SERVICE_PASSWORD_POSTGRES` → auto-generates a URL-safe PostgreSQL 16 password
- `SERVICE_PASSWORD_64_JWT` → auto-generates a 64-character cryptographic `JWT_SECRET`
- `OARCHAT_SELF_HOSTED=true` & `DB_MANAGED_CONFIG=true` → unlocks full AGPLv3 capabilities ($0 forever) and lets you configure Resend email / Cloudflare R2 / Google OAuth later inside the Zero-Peek Ops Console
- Persistent Docker volumes `oarchat-postgres` and `oarchat-files`

## Create Your First Zero-Peek Ops Console Owner

Open **Terminal** on the `oarchat` container inside Coolify (or run via SSH) and execute:

```bash
printf '%s\n' '<strong-password>' | oarchat-server --create-admin \
  --email ops@yourcompany.com \
  --password-stdin \
  --name "Official Owner" \
  --role owner
```

## Optional: Use Cloudflare R2 Instead of Local Disk

Add these variables in Coolify's **Environment Variables** tab and redeploy:

```env
STORAGE_BACKEND=r2
S3_ENDPOINT=https://<account-id>.r2.cloudflarestorage.com
S3_REGION=auto
S3_BUCKET=oarchat-files
S3_ACCESS_KEY_ID=<r2-access-key>
S3_SECRET_ACCESS_KEY=<r2-secret-key>
```

> **Coolify Official Service Catalog (`coollabsio/coolify`)**: [`deploy/coolify/docker-compose.yml`](docker-compose.yml) already uses the prebuilt multi-arch `ghcr.io/oarchat/oarchat:latest` image and Coolify catalog metadata headers (`# documentation`, `# slogan`, `# category: messaging`, `# tags`, `# port: 8091`) so it can be submitted directly as `templates/compose/oarchat.yaml`.
