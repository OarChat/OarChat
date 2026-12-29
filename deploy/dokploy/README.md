# Deploy OarChat on Dokploy (1-Click Docker Compose + Auto-HTTPS)

Deploy **OarChat AGPLv3 Self-Hosted ($0 forever)** on your [Dokploy](https://dokploy.com/) server with automatic Traefik HTTPS, auto-generated cryptographic secrets, and prebuilt multi-arch GHCR images (`ghcr.io/oarchat/oarchat:latest` for `linux/amd64` and `linux/arm64`).

## Deploy via Git Repository in Dokploy

1. Open your Dokploy project and click **Create Service -> Compose**.
2. Choose **GitHub / Git** with repository `https://github.com/OarChat/OarChat`, branch `main`, and Compose Path:
   ```text
   deploy/dokploy/docker-compose.yml
   ```
3. Under **Environment**, set your domain and cryptographic secrets:
   ```env
   OARCHAT_DOMAIN=chat.yourcompany.com
   POSTGRES_PASSWORD=<48-char random hex>
   JWT_SECRET=<64-char random hex>
   ```
4. Under **Domains**, add your HTTPS domain pointing to service `oarchat` on internal port `8091`.
5. Click **Deploy**.

## Create Your First Zero-Peek Ops Console Owner

Open **Terminal** on the `oarchat` container inside Dokploy and run:

```bash
printf '%s\n' '<strong-password>' | oarchat-server --create-admin \
  --email ops@yourcompany.com \
  --password-stdin \
  --name "Official Owner" \
  --role owner
```

## Upstream `Dokploy/templates` Blueprint Readiness

This directory already matches the `Dokploy/templates` `blueprints/oarchat/` structure:

- `docker-compose.yml` (no `container_name`, no host `ports:`, uses `expose: ["8091"]`, no custom networks)
- `template.toml` (auto-provisions `${domain}`, `${password:32}`, `${password:64}`, and Traefik routing to `oarchat:8091`)
- `meta.json` and `oarchat.png` (ready to copy directly into `blueprints/oarchat/` when opening an upstream PR against `Dokploy/templates`)
