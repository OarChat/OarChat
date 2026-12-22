CREATE TABLE channel_categories (
    id uuid PRIMARY KEY,
    user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name text NOT NULL,
    kind text NOT NULL DEFAULT 'custom' CHECK (kind IN ('channels', 'direct', 'custom')),
    sort_order int NOT NULL DEFAULT 0,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (user_id, workspace_id, name)
);

CREATE INDEX channel_categories_user_workspace_idx
    ON channel_categories(user_id, workspace_id, sort_order, created_at);

CREATE TABLE channel_category_items (
    category_id uuid NOT NULL REFERENCES channel_categories(id) ON DELETE CASCADE,
    channel_id uuid NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
    sort_order int NOT NULL DEFAULT 0,
    PRIMARY KEY (category_id, channel_id)
);

CREATE INDEX channel_category_items_channel_idx
    ON channel_category_items(channel_id);
