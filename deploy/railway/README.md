# Deploy OarChat on Railway (1-Click Managed PostgreSQL + Auto-HTTPS)

Deploy **OarChat AGPLv3 Self-Hosted ($0 forever)** on [Railway](https://railway.com/deploy/oarchat) with zero manual server administration. Our official Railway Marketplace template pulls the prebuilt multi-arch GHCR image (`ghcr.io/oarchat/oarchat`), provisions Managed PostgreSQL over Railway's private network, attaches a persistent `/data/files` volume, generates a 64-character `JWT_SECRET`, and terminates TLS 1.3 HTTPS automatically.

[![Deploy on Railway](https://railway.com/button.svg)](https://railway.com/deploy/oarchat)

---

## Quick Setup (Official 1-Click Template, ~60 Seconds)

1. Click **Deploy on Railway** above (`https://railway.com/deploy/oarchat`) to launch the pre-wired 2-service template (OarChat + Managed PostgreSQL + `/data/files` Volume + `/readyz` healthcheck).
2. Click **Deploy Now**. Railway automatically generates `JWT_SECRET`, links `${{Postgres.DATABASE_URL}}`, mounts `/data/files`, and assigns a public HTTPS domain.
3. Optional: attach a custom domain under **Settings -> Networking**, or switch storage from the attached Railway Volume to Cloudflare R2 / S3 below.

### Manual Repo Deploy (Alternative via `railway.toml`)

If deploying directly from the GitHub repository instead of the Marketplace template, set these environment variables on the **OarChat** service:

| Variable | Value | Notes |
| :--- | :--- | :--- |
| `DATABASE_URL` | `${{Postgres.DATABASE_URL}}` | References the Railway PostgreSQL service directly |
| `JWT_SECRET` | `openssl rand -hex 32` | 64-character random hex secret (`>= 32` chars required) |
| `APP_ENV` | `production` | Enables production security enforcement |
| `OARCHAT_SELF_HOSTED` | `true` | Unlocks full AGPLv3 self-hosted capabilities & quotas ($0 forever) |
| `DB_MANAGED_CONFIG` | `true` | Allows clean first boot before configuring Resend/SMTP or S3 |
| `APP_BASE_URL` | `https://${{RAILWAY_PUBLIC_DOMAIN}}` | Public HTTPS workspace URL |
| `PUBLIC_API_BASE_URL` | `https://${{RAILWAY_PUBLIC_DOMAIN}}` | Same as `APP_BASE_URL` |
| `TRUST_PROXY_HEADERS` | `true` | Reads real client IP from Railway's edge proxy (keep OarChat in a dedicated Railway project without untrusted sibling services on the shared private network, or set `false`) |
| `TRUSTED_PROXY_CIDRS` | `100.64.0.0/10,10.0.0.0/8,127.0.0.1/32` | Railway internal proxy ranges (exclude `192.168.0.0/16` and `172.16.0.0/12`; isolate untrusted services from this private network) |
| `FILES_DIR` | `/data/files` | Matches the attached Railway Volume mount path |
| `RAILWAY_RUN_UID` | *(omit with R2/S3; `0` only for Railway Volume)* | **Security recommendation**: use Cloudflare R2 / S3 object storage (below) so the internet-facing OarChat container stays non-root (`UID 10001`) instead of permanently setting `RAILWAY_RUN_UID=0` for Railway's root-owned volume mounts |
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
printf '%s\n' '<strong-password>' | railway ssh -- oarchat-server --create-admin \
  --email ops@yourcompany.com \
  --password-stdin \
  --name "Official Owner" \
  --role owner
```

## Notes on Pricing & Data Portability

- OarChat Self-Hosted is **AGPL-3.0-only ($0 forever)** with unlimited members, unlimited history, free Web Push / Android UnifiedPush, and **1,500 free monthly official ID-Only mobile push relay alerts** (optional `$9/mo` pack raises the cap to 500k/mo).
- Because Railway runs standard **PostgreSQL 16** + `/data/files` (or R2), you are never locked into Railway—export or move your database to any Hetzner VPS or private server at any time.
