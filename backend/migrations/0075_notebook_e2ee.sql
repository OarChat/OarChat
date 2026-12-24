-- End-to-End Encrypted Notebook (Zero-Knowledge Vault, Encrypted Notes,
-- X25519 Per-Recipient DEK Envelopes, and Encrypted Image Blobs).
--
-- Security invariants:
-- 1. Notebook Password never leaves the client; only Argon2id params and the
--    KEK-wrapped Master Key are stored in `notebook_vaults`.
-- 2. Recovery code wrap is strictly optional (`recovery_wrapped_master_key_*`
--    are nullable).
-- 3. `x25519_private_key` is stored wrapped by the 256-bit Master Key so a new
--    device unlocks both personal and shared channel notes in one step.
-- 4. `notebook_notes` stores only opaque XChaCha20-Poly1305 ciphertext; titles,
--    body blocks, tags, and image captions never appear in plaintext on server.

CREATE SEQUENCE IF NOT EXISTS notebook_sync_seq START 1;

CREATE TABLE IF NOT EXISTS notebook_vaults (
    user_id uuid PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    kdf_algorithm text NOT NULL DEFAULT 'argon2id-v1',
    kdf_salt_b64 text NOT NULL,
    kdf_mem_kib integer NOT NULL CHECK (kdf_mem_kib >= 4096 AND kdf_mem_kib <= 262144),
    kdf_iters integer NOT NULL CHECK (kdf_iters >= 1 AND kdf_iters <= 10),
    kdf_parallelism integer NOT NULL CHECK (kdf_parallelism >= 1 AND kdf_parallelism <= 4),
    wrapped_master_key_b64 text NOT NULL,
    wrapped_master_key_nonce_b64 text NOT NULL,
    recovery_wrapped_master_key_b64 text,
    recovery_wrapped_master_key_nonce_b64 text,
    x25519_public_key_b64 text NOT NULL,
    wrapped_x25519_private_key_b64 text NOT NULL,
    wrapped_x25519_private_key_nonce_b64 text NOT NULL,
    key_fingerprint text NOT NULL,
    vault_version bigint NOT NULL DEFAULT 1 CHECK (vault_version >= 1),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS notebook_notes (
    id uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    scope text NOT NULL CHECK (scope IN ('private', 'channel')),
    channel_id uuid REFERENCES channels(id) ON DELETE SET NULL,
    archived_channel_id uuid,
    is_pinned boolean NOT NULL DEFAULT false,
    is_starred boolean NOT NULL DEFAULT false,
    is_locked boolean NOT NULL DEFAULT false,
    key_epoch integer NOT NULL DEFAULT 1 CHECK (key_epoch >= 1),
    cipher_alg text NOT NULL DEFAULT 'xchacha20poly1305-v1',
    ciphertext_b64 text NOT NULL,
    ciphertext_nonce_b64 text NOT NULL,
    content_size_bytes bigint NOT NULL DEFAULT 0 CHECK (content_size_bytes >= 0),
    version bigint NOT NULL DEFAULT 1 CHECK (version >= 1),
    sync_seq bigint NOT NULL DEFAULT nextval('notebook_sync_seq'),
    trashed_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK ((scope = 'private' AND channel_id IS NULL) OR (scope = 'channel' AND channel_id IS NOT NULL))
);

CREATE INDEX IF NOT EXISTS notebook_notes_ws_owner_idx
    ON notebook_notes (workspace_id, owner_id, updated_at DESC);

CREATE INDEX IF NOT EXISTS notebook_notes_ws_sync_seq_idx
    ON notebook_notes (workspace_id, sync_seq ASC);

CREATE INDEX IF NOT EXISTS notebook_notes_channel_idx
    ON notebook_notes (channel_id, updated_at DESC)
    WHERE channel_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS notebook_notes_trashed_idx
    ON notebook_notes (trashed_at)
    WHERE trashed_at IS NOT NULL;

-- Preserve channel notes for their owner when a channel is deleted instead of
-- leaving them orphaned (`scope = 'channel'` + `channel_id IS NULL`).
CREATE OR REPLACE FUNCTION demote_notebook_notes_on_channel_delete()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    DELETE FROM notebook_note_envelopes e
     USING notebook_notes n
     WHERE e.note_id = n.id
       AND n.channel_id = OLD.id
       AND e.recipient_user_id <> n.owner_id;

    UPDATE notebook_notes
       SET scope = 'private',
           channel_id = NULL,
           archived_channel_id = OLD.id,
           version = version + 1,
           sync_seq = nextval('notebook_sync_seq'),
           updated_at = now()
     WHERE channel_id = OLD.id;

    RETURN OLD;
END;
$$;

DROP TRIGGER IF EXISTS trg_demote_notebook_notes_on_channel_delete ON channels;
CREATE TRIGGER trg_demote_notebook_notes_on_channel_delete
    BEFORE DELETE ON channels
    FOR EACH ROW
    EXECUTE FUNCTION demote_notebook_notes_on_channel_delete();

CREATE TABLE IF NOT EXISTS notebook_note_envelopes (
    note_id uuid NOT NULL REFERENCES notebook_notes(id) ON DELETE CASCADE,
    recipient_user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    ephemeral_public_key_b64 text NOT NULL,
    wrapped_dek_b64 text NOT NULL,
    wrapped_dek_nonce_b64 text NOT NULL,
    key_epoch integer NOT NULL DEFAULT 1 CHECK (key_epoch >= 1),
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (note_id, recipient_user_id)
);

CREATE INDEX IF NOT EXISTS notebook_note_envelopes_recipient_idx
    ON notebook_note_envelopes (recipient_user_id, note_id);

CREATE TABLE IF NOT EXISTS notebook_blobs (
    id uuid PRIMARY KEY,
    note_id uuid NOT NULL REFERENCES notebook_notes(id) ON DELETE CASCADE,
    workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    uploader_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    kind text NOT NULL CHECK (kind IN ('original', 'thumbnail')),
    object_key text NOT NULL UNIQUE,
    storage_backend text,
    storage_endpoint text,
    storage_bucket text,
    size_bytes bigint NOT NULL CHECK (size_bytes > 0),
    sha256_hex text NOT NULL,
    width integer,
    height integer,
    nonce_b64 text NOT NULL,
    uploaded_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS notebook_blobs_note_idx
    ON notebook_blobs (note_id, created_at DESC);

CREATE INDEX IF NOT EXISTS notebook_blobs_ws_idx
    ON notebook_blobs (workspace_id);
