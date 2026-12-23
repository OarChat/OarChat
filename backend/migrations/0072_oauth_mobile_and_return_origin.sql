-- 0072: Support native mobile in-app OAuth/SSO callback redirects (`client_kind = 'mobile'`)
-- and preserve validated Web Client `return_origin` across OAuth/SSO round-trips so
-- multi-host deployments (e.g. `app.oarchat.com` vs `oarchat.com`, or `localhost` vs `127.0.0.1`)
-- always return to the exact initiating Web origin where `sessionStorage` PKCE lives.

DO $$
DECLARE
    con_name text;
BEGIN
    FOR con_name IN
        SELECT c.conname
        FROM pg_constraint c
        WHERE c.conrelid = 'oauth_login_attempts'::regclass
          AND c.contype = 'c'
          AND pg_get_constraintdef(c.oid) ILIKE '%client_kind%'
    LOOP
        EXECUTE format('ALTER TABLE oauth_login_attempts DROP CONSTRAINT IF EXISTS %I', con_name);
    END LOOP;
END $$;

ALTER TABLE oauth_login_attempts
    ADD CONSTRAINT oauth_login_attempts_client_kind_chk
        CHECK (client_kind IN ('manual', 'native', 'mobile', 'web'));

ALTER TABLE oauth_login_attempts
    ADD COLUMN IF NOT EXISTS return_origin TEXT;

ALTER TABLE sso_auth_attempts
    ADD COLUMN IF NOT EXISTS return_origin TEXT;
