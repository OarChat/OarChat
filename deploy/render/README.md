# Deploy OarChat on Render (1-Click Blueprint + Managed PostgreSQL 16)

Deploy **OarChat AGPLv3 Self-Hosted ($0 forever)** on [Render](https://render.com/) using the root [`render.yaml`](../../render.yaml) Blueprint. Render pulls the official prebuilt `ghcr.io/oarchat/oarchat:latest` container image directly, provisions a managed PostgreSQL 16 database in Frankfurt (EU), and terminates TLS 1.3 HTTPS automatically with zero manual prompts on initial deploy.

[![Deploy to Render](https://render.com/images/deploy-to-render-button.svg)](https://render.com/deploy?repo=https://github.com/OarChat/OarChat)

---

## Quick Setup (~2 Minutes)

1. Click **Deploy to Render** above (or go to **New -> Blueprint** in Render and enter `https://github.com/OarChat/OarChat`).
2. Render automatically reads [`render.yaml`](../../render.yaml) and provisions:
   - `oarchat` web service pulling `ghcr.io/oarchat/oarchat:latest` with `/readyz` zero-downtime health checks
   - `oarchat-db` managed PostgreSQL 16 database wired automatically via `DATABASE_URL`
   - A cryptographically random `JWT_SECRET` (`generateValue: true`)
3. Click **Apply** and wait for `/readyz` to turn green.
4. Once Render assigns your `https://<service>.onrender.com` URL (or after attaching a custom domain like `https://chat.yourcompany.com`), set `APP_BASE_URL` and `PUBLIC_API_BASE_URL` in Render's **Environment** tab (or inside the Zero-Peek Ops Console).

## Create Your First Zero-Peek Ops Console Owner

Open **Shell** on the `oarchat` service inside the Render Dashboard and run:

```bash
printf '%s\n' '<strong-password>' | oarchat-server --create-admin \
  --email ops@yourcompany.com \
  --password-stdin \
  --name "Official Owner" \
  --role owner
```

## Persistent File Attachments: Cloudflare R2 / S3 (Recommended on Render)

Because OarChat's container runs hardened as non-root UID `10001` while Render mounts persistent disks owned by `root`, the Blueprint uses OarChat's ephemeral `/data/files` directory for initial boot and recommends **Cloudflare R2** or **AWS S3** (zero egress fees, stateless scaling) for permanent file uploads. Configure it inside Zero-Peek Ops Console or add these environment variables in Render:

```env
STORAGE_BACKEND=r2
S3_ENDPOINT=https://<account-id>.r2.cloudflarestorage.com
ALLOWED_STORAGE_ENDPOINT_HOSTS=<account-id>.r2.cloudflarestorage.com
S3_REGION=auto
S3_BUCKET=oarchat-files
S3_ACCESS_KEY_ID=<r2-access-key>
S3_SECRET_ACCESS_KEY=<r2-secret-key>
```

## Optional: Transactional Email (Resend)

```env
RESEND_API_KEY=re_xxxxxxxxx
MAIL_FROM=OarChat <noreply@yourcompany.com>
```

*(Because `DB_MANAGED_CONFIG=true` is enabled, you can also configure Resend, Google OAuth, and S3/R2 later inside the Zero-Peek Ops Console.)*
