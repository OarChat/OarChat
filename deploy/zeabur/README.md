# Deploy OarChat on Zeabur (1-Click Prebuilt Template + PostgreSQL 16)

Deploy **OarChat AGPLv3 Self-Hosted ($0 forever)** on [Zeabur](https://zeabur.com/) using [`template.yaml`](template.yaml). Zeabur pulls `ghcr.io/oarchat/oarchat:latest` directly alongside PostgreSQL 16, generates secure passwords automatically, mounts `/data/files`, and binds HTTPS to your chosen domain.

## Deploy with Zeabur CLI

```bash
npx zeabur template deploy -f deploy/zeabur/template.yaml
```

## Publish to the Zeabur Template Marketplace

```bash
npx zeabur template create -f deploy/zeabur/template.yaml
```

After creation, Zeabur returns a shareable 1-click deploy link (`https://zeabur.com/templates/<CODE>`) that you can link directly from your README, docs, and community posts.

## Create Your First Zero-Peek Ops Console Owner

Open **Command** on the `OarChat` service in the Zeabur Dashboard and run:

```bash
printf '%s\n' '<strong-password>' | oarchat-server --create-admin \
  --email ops@yourcompany.com \
  --password-stdin \
  --name "Official Owner" \
  --role owner
```
