-- Monotonic commit-ordered profile version so clients converge cleanly when
-- concurrent user.profile_updated realtime events arrive out of order.
ALTER TABLE users
    ADD COLUMN IF NOT EXISTS profile_version bigint NOT NULL DEFAULT 0;
