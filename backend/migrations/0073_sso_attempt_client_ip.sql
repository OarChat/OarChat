-- 0073: Attribute pending SSO login attempts to client IP for per-IP active-attempt caps
-- and fair-share capacity eviction matching `oauth_login_attempts`.

ALTER TABLE sso_auth_attempts
    ADD COLUMN IF NOT EXISTS client_ip TEXT;

CREATE INDEX IF NOT EXISTS idx_sso_auth_attempts_ip_exp
    ON sso_auth_attempts (client_ip, expires_at DESC)
    WHERE client_ip IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_sso_auth_attempts_challenge_exp
    ON sso_auth_attempts (client_challenge, expires_at DESC)
    WHERE client_challenge IS NOT NULL;
