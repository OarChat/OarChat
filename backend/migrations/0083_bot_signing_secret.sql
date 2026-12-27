-- Add encrypted per-Bot HMAC-SHA256 signing secret so external Bot services
-- can verify `X-OarChat-Signature` (`v0=...`) on `action_card` button callbacks.
ALTER TABLE workspace_bots
    ADD COLUMN IF NOT EXISTS signing_secret_enc bytea,
    ADD COLUMN IF NOT EXISTS signing_secret_hash text;
