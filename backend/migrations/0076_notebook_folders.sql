-- Zero-Knowledge Encrypted Notebook Folders & Per-User Note Organization
--
-- Security & UX invariants:
-- 1. Folder names and mineral icon colors are encrypted client-side with an
--    HKDF subkey derived from the user's 256-bit Notebook Master Key; the server
--    stores only opaque XChaCha20-Poly1305 ciphertext (`notebook_folders`).
-- 2. Folder membership lives in a per-user mapping table
--    (`notebook_note_folders`) keyed by `(user_id, note_id)` so:
--      - Teammates sharing a channel note can each file it into their own
--        encrypted folders independently without conflict or DEK rotation.
--      - Deleting a folder removes ONLY the mapping (`ON DELETE CASCADE` on
--        `folder_id`); zero notes are ever deleted when removing a folder.
-- 3. Up to 3 nesting levels (root -> subfolder -> sub-subfolder) are enforced
--    transactionaly in application logic; direct child folders promote to the
--    deleted folder's parent before deletion.

CREATE TABLE IF NOT EXISTS notebook_folders (
    id uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    parent_folder_id uuid REFERENCES notebook_folders(id) ON DELETE SET NULL,
    sort_order integer NOT NULL DEFAULT 0,
    cipher_alg text NOT NULL DEFAULT 'xchacha20poly1305-v1',
    ciphertext_b64 text NOT NULL,
    ciphertext_nonce_b64 text NOT NULL,
    version bigint NOT NULL DEFAULT 1 CHECK (version >= 1),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS notebook_folders_ws_owner_idx
    ON notebook_folders (workspace_id, owner_id, sort_order ASC, created_at ASC);

CREATE INDEX IF NOT EXISTS notebook_folders_parent_idx
    ON notebook_folders (parent_folder_id)
    WHERE parent_folder_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS notebook_note_folders (
    workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    note_id uuid NOT NULL REFERENCES notebook_notes(id) ON DELETE CASCADE,
    folder_id uuid NOT NULL REFERENCES notebook_folders(id) ON DELETE CASCADE,
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, note_id)
);

CREATE INDEX IF NOT EXISTS notebook_note_folders_ws_user_folder_idx
    ON notebook_note_folders (workspace_id, user_id, folder_id);

CREATE INDEX IF NOT EXISTS notebook_note_folders_note_idx
    ON notebook_note_folders (note_id);

CREATE INDEX IF NOT EXISTS notebook_note_folders_folder_idx
    ON notebook_note_folders (folder_id);
