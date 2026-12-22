-- Pre-registration 6-digit email OTP verification table.
-- Supports single-use, 10-minute TTL, 60-second resend cooldown, and 5-attempt
-- brute-force lockout before a user row exists in `users`.

CREATE TABLE registration_email_otps (
    id uuid PRIMARY KEY,
    email_lower text NOT NULL,
    code_hash text NOT NULL,
    expires_at timestamptz NOT NULL,
    used_at timestamptz,
    attempts integer NOT NULL DEFAULT 0,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX registration_email_otps_email_created_idx
    ON registration_email_otps (email_lower, created_at DESC);

CREATE INDEX registration_email_otps_expiry_idx
    ON registration_email_otps (expires_at);
