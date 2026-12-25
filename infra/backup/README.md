# OarChat Daily Offsite Encrypted Backup Infrastructure

Production-grade, zero-magic daily backup & restore-drill tooling for PostgreSQL 16 and optional local file storage, targeting **Cloudflare R2 (EU jurisdiction)** or any S3-compatible offsite vault.

## Contents

- `oarchat-backup.sh` — Runs `pg_dump --format=custom`, optionally bundles local attachments, encrypts locally with OpenSSL **AES-256-CBC + PBKDF2-SHA256 (600,000 iterations)** without exposing secrets in process arguments, generates `.sha256` + `.manifest.json`, uploads to R2/S3 via `awscli` or `rclone`, enforces 30-day daily + 30-day monthly retention (within the 35-day user deletion window), and alerts an OarChat Incoming Webhook or admin email on failure.
- `oarchat-restore-verify.sh` — Pulls the latest (or specified) encrypted archive, verifies SHA-256 integrity, decrypts inside a private `0700` temp directory, runs `pg_restore --list` integrity checks, and optionally restores into a target PostgreSQL database.
- `oarchat-backup.service` & `oarchat-backup.timer` — Hardened systemd unit firing daily at `03:00 UTC` with 15-minute randomized jitter.
- `backup.env.example` — Complete environment template.

## Deployment (Ubuntu / Debian)

```bash
sudo install -m 0750 -o root -g oarchat infra/backup/oarchat-backup.sh /usr/local/bin/oarchat-backup.sh
sudo install -m 0750 -o root -g oarchat infra/backup/oarchat-restore-verify.sh /usr/local/bin/oarchat-restore-verify.sh
sudo install -d -m 0750 -o oarchat -g oarchat /etc/oarchat /var/backups/oarchat

# Generate strong offline backup key (store a second copy in your password manager / HSM!)
openssl rand -base64 48 | sudo tee /etc/oarchat/backup.key >/dev/null
sudo chown oarchat:oarchat /etc/oarchat/backup.key
sudo chmod 0400 /etc/oarchat/backup.key

sudo cp infra/backup/backup.env.example /etc/oarchat/backup.env
sudo chown oarchat:oarchat /etc/oarchat/backup.env
sudo chmod 0600 /etc/oarchat/backup.env
# Edit /etc/oarchat/backup.env with your PostgreSQL & Cloudflare R2 EU credentials

sudo cp infra/backup/oarchat-backup.service infra/backup/oarchat-backup.timer /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now oarchat-backup.timer
```

## Cloudflare R2 (EU) Bucket Lifecycle Policy

Create a dedicated R2 bucket in the **EU jurisdiction** with **Object Lifecycle Rules** mirroring local retention:
- Prefix `daily/`: expire after `30` days.
- Prefix `monthly/`: expire after `30` days.

## Monthly Restore Verification Drill SOP

Run a non-destructive integrity verification drill against the latest snapshot:

```bash
sudo -u oarchat BACKUP_ENV_FILE=/etc/oarchat/backup.env \
  /usr/local/bin/oarchat-restore-verify.sh --latest
```

To perform a full disaster-recovery restore into a staging database:

```bash
sudo -u oarchat BACKUP_ENV_FILE=/etc/oarchat/backup.env \
  /usr/local/bin/oarchat-restore-verify.sh --latest \
  --target-db "postgres://oarchat:PASS@127.0.0.1:5432/oarchat_staging"
```
