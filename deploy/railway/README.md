# Deploy OarChat on Railway (1-Click Managed PostgreSQL + Auto-HTTPS)

Deploy **OarChat AGPLv3 Self-Hosted ($0 forever)** on [Railway](https://railway.com/) with zero manual server administration—Railway automatically builds [`backend/Dockerfile`](../../backend/Dockerfile), provisions PostgreSQL 16, attaches persistent storage, and terminates TLS 1.3 HTTPS.

[![Deploy on Railway](https://railway.com/button.svg)](https://railway.com/new/github?repo=https://github.com/OarChat/OarChat)

---

## Quick Setup (2 Services, ~2 Minutes)

1. Click **Deploy on Railway** above (or create a new project from `https://github.com/OarChat/OarChat`). Railway automatically reads the root [`railway.toml`](../../railway.toml).
2. Add a **PostgreSQL** service inside the same Railway project (`+ Create -> Database -> Add PostgreSQL`).
3. On the **OarChat** service, attach a persistent **Volume** mounted at `/data/files` *(or skip the volume and configure Cloudflare R2 / S3 below)*.
4. Generate a Public Domain under **Settings -> Networking -> Generate Domain** (or attach your custom domain such as `chat.yourcompany.com`).
5. Set the required environment variables on the **OarChat** service:

| Variable | Value | Notes |
| :--- | :--- | :--- |
| `DATABASE_URL` | `${{Postgres.DATABASE_URL}}` | References the Railway PostgreSQL service directly |
| `JWT_SECRET` | `openssl rand -hex 32` | 64-character random hex secret (`>= 32` chars required) |
| `APP_ENV` | `production` | Enables production security enforcement |
| `OARCHAT_SELF_HOSTED` | `true` | Unlocks full AGPLv3 self-hosted capabilities & quotas ($0 forever) |
| `DB_MANAGED_CONFIG` | `true` | Allows clean first boot before configuring Resend/SMTP or S3 |
| `APP_BASE_URL` | `https://${{RAILWAY_PUBLIC_DOMAIN}}` | Public HTTPS workspace URL |
| `PUBLIC_API_BASE_URL` | `https://${{RAILWAY_PUBLIC_DOMAIN}}` | Same as `APP_BASE_URL` |
| `TRUST_PROXY_HEADERS` | `true` | Reads real client IP from Railway's edge proxy |
| `TRUSTED_PROXY_CIDRS` | `100.64.0.0/10,10.0.0.0/8,172.16.0.0/12,127.0.0.1/32` | Railway internal proxy ranges |
| `FILES_DIR` | `/data/files` | Matches the attached Railway Volume mount path |
| `RAILWAY_RUN_UID` | `10001` | Required when mounting a Railway Volume at `/data/files` so UID `10001` (`USER oarchat`) can write uploads |
| `OARCHAT_ADMIN_BIND` | `127.0.0.1:9091` | Keeps the Zero-Peek Ops Console isolated on loopback |

### Optional: Cloudflare R2 / S3 Object Storage (Zero Egress)

Instead of a Railway Volume, you can point uploads straight to Cloudflare R2 or AWS S3:

```env
STORAGE_BACKEND=r2
S3_ENDPOINT=https://<account-id>.r2.cloudflarestorage.com
ALLOWED_STORAGE_ENDPOINT_HOSTS=<account-id>.r2.cloudflarestorage.com
S3_REGION=auto
S3_BUCKET=oarchat-files
S3_ACCESS_KEY_ID=<r2-access-key>
S3_SECRET_ACCESS_KEY=<r2-secret-key>
```

### Optional: Transactional Email (Resend)

```env
RESEND_API_KEY=re_xxxxxxxxx
MAIL_FROM=OarChat <noreply@yourcompany.com>
```

*(Because `DB_MANAGED_CONFIG=true` is enabled, you can also configure Resend, Google OAuth, S3/R2, and optional Push Relay credentials later inside the Zero-Peek Ops Console.)*

---

## Verify Deployment & Create Your First Owner

Railway automatically probes `GET /readyz` (configured in [`railway.toml`](../../railway.toml)) and routes traffic once PostgreSQL migrations complete.

To bootstrap an initial Ops Console owner via Railway CLI (`railway run` or `railway ssh`):

```bash
railway ssh -- oarchat-server --create-admin \
  --email ops@yourcompany.com \
  --password "<strong-password>" \
  --name "Official Owner" \
  --role owner
```

## Notes on Pricing & Data Portability

- OarChat Self-Hosted is **AGPL-3.0-only ($0 forever)** with unlimited members, unlimited history, free Web Push / Android UnifiedPush, and **1,500 free monthly official ID-Only mobile push relay alerts** (optional `$9/mo` pack raises the cap to 500k/mo).
- Because Railway runs standard **PostgreSQL 16** + `/data/files` (or R2), you are never locked into Railway—export or move your database to any Hetzner VPS or private server at any time.
