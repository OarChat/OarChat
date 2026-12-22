-- 0070: Wave 4 Commercialization — External Guests (Magic Link), Official Integrations,
-- Enterprise OIDC / SAML 2.0 SSO + White-Label Login, and SCIM 2.0 Provisioning.

-- 1. External Guest membership role & Magic Link table (token_hash SHA-256 only, zero plaintext tokens)
ALTER TABLE memberships
    DROP CONSTRAINT IF EXISTS memberships_role_check,
    ADD CONSTRAINT memberships_role_check
        CHECK (role IN ('owner', 'admin', 'member', 'guest'));

ALTER TABLE memberships
    ADD COLUMN IF NOT EXISTS guest_kind TEXT
        CHECK (guest_kind IS NULL OR guest_kind IN ('single_channel', 'multi_channel'));

CREATE TABLE IF NOT EXISTS guest_magic_links (
    id UUID PRIMARY KEY,
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    user_id UUID REFERENCES users(id) ON DELETE CASCADE,
    email TEXT NOT NULL,
    display_name TEXT NOT NULL DEFAULT '',
    guest_kind TEXT NOT NULL CHECK (guest_kind IN ('single_channel', 'multi_channel')),
    channel_ids UUID[] NOT NULL DEFAULT '{}'::uuid[],
    token_hash TEXT NOT NULL UNIQUE,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at TIMESTAMPTZ NOT NULL,
    consumed_at TIMESTAMPTZ,
    revoked_at TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_guest_magic_links_ws_email
    ON guest_magic_links (workspace_id, lower(email), created_at DESC);

CREATE INDEX IF NOT EXISTS idx_guest_magic_links_user
    ON guest_magic_links (user_id)
    WHERE user_id IS NOT NULL;

-- Extend mail_outbox.kind to support guest_magic_link email delivery.
ALTER TABLE mail_outbox
    DROP CONSTRAINT IF EXISTS mail_outbox_kind_check,
    ADD CONSTRAINT mail_outbox_kind_check
        CHECK (kind IN (
            'password_reset',
            'verify',
            'workspace_invite',
            'password_changed_notice',
            'export_consent_reminder',
            'workspace_migration_notice',
            'billing_trial_expired',
            'billing_grace_period',
            'billing_cleanup_warning',
            'push_relay_quota_exceeded',
            'guest_magic_link'
        ));

-- 2. Official One-Click Integrations (GitHub / GitLab / Linear / Sentry) on incoming_webhooks
ALTER TABLE incoming_webhooks
    ADD COLUMN IF NOT EXISTS provider TEXT NOT NULL DEFAULT 'generic'
        CHECK (provider IN ('generic', 'github', 'gitlab', 'linear', 'sentry')),
    ADD COLUMN IF NOT EXISTS signing_secret_enc BYTEA,
    ADD COLUMN IF NOT EXISTS signing_secret_hash TEXT,
    ADD COLUMN IF NOT EXISTS config JSONB NOT NULL DEFAULT '{}'::jsonb;

-- 3. Enterprise OIDC / SAML 2.0 SSO + Self-Hosted Business White-Label Login
CREATE TABLE IF NOT EXISTS workspace_sso_configs (
    workspace_id UUID PRIMARY KEY REFERENCES workspaces(id) ON DELETE CASCADE,
    protocol TEXT NOT NULL DEFAULT 'oidc' CHECK (protocol IN ('oidc', 'saml')),
    enabled BOOLEAN NOT NULL DEFAULT FALSE,
    enforce_sso BOOLEAN NOT NULL DEFAULT FALSE,
    email_domains TEXT[] NOT NULL DEFAULT '{}'::text[],
    oidc_issuer TEXT NOT NULL DEFAULT '',
    oidc_client_id TEXT NOT NULL DEFAULT '',
    oidc_client_secret_enc BYTEA,
    oidc_authorize_url TEXT NOT NULL DEFAULT '',
    oidc_token_url TEXT NOT NULL DEFAULT '',
    oidc_userinfo_url TEXT NOT NULL DEFAULT '',
    oidc_jwks_uri TEXT NOT NULL DEFAULT '',
    oidc_jwks_json TEXT NOT NULL DEFAULT '',
    saml_idp_entity_id TEXT NOT NULL DEFAULT '',
    saml_idp_sso_url TEXT NOT NULL DEFAULT '',
    saml_idp_cert_pem TEXT NOT NULL DEFAULT '',
    saml_sp_entity_id TEXT NOT NULL DEFAULT '',
    white_label_title TEXT NOT NULL DEFAULT '',
    white_label_subtitle TEXT NOT NULL DEFAULT '',
    white_label_logo_url TEXT NOT NULL DEFAULT '',
    white_label_hide_oarchat_brand BOOLEAN NOT NULL DEFAULT FALSE,
    updated_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS sso_auth_attempts (
    id UUID PRIMARY KEY,
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    protocol TEXT NOT NULL CHECK (protocol IN ('oidc', 'saml')),
    state_token TEXT NOT NULL UNIQUE,
    nonce TEXT NOT NULL DEFAULT '',
    pkce_verifier TEXT NOT NULL DEFAULT '',
    saml_request_id TEXT,
    redirect_uri TEXT NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at TIMESTAMPTZ NOT NULL,
    consumed_at TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_sso_auth_attempts_saml_req
    ON sso_auth_attempts (saml_request_id)
    WHERE saml_request_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_sso_auth_attempts_expires
    ON sso_auth_attempts (expires_at);

CREATE TABLE IF NOT EXISTS saml_consumed_assertions (
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    assertion_id TEXT NOT NULL,
    consumed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (workspace_id, assertion_id)
);

-- 4. SCIM 2.0 Bearer Tokens & Provisioned Groups
CREATE TABLE IF NOT EXISTS workspace_scim_tokens (
    id UUID PRIMARY KEY,
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    token_prefix TEXT NOT NULL,
    token_hash TEXT NOT NULL UNIQUE,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_used_at TIMESTAMPTZ,
    revoked_at TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_workspace_scim_tokens_ws
    ON workspace_scim_tokens (workspace_id, created_at DESC);

CREATE TABLE IF NOT EXISTS workspace_scim_groups (
    id UUID PRIMARY KEY,
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    external_id TEXT,
    display_name TEXT NOT NULL,
    channel_id UUID REFERENCES channels(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (workspace_id, display_name)
);

CREATE TABLE IF NOT EXISTS workspace_scim_group_members (
    group_id UUID NOT NULL REFERENCES workspace_scim_groups(id) ON DELETE CASCADE,
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (group_id, user_id)
);
