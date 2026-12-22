-- Editable user job title / role tag displayed beside names in messages,
-- member lists, profile cards, and account settings.
ALTER TABLE users
    ADD COLUMN title text;

-- Backfill the demo Acme Studio accounts so existing local dev databases keep
-- their real editable titles after removing hardcoded client demo tags.
UPDATE users u
SET title = CASE lower(u.email)
    WHEN 'demo@oarchat.com' THEN 'Principal'
    WHEN 'lin@oarchat.com' THEN 'Design System'
    WHEN 'chen@oarchat.com' THEN 'Staff Client'
    WHEN 'zhao@oarchat.com' THEN 'Product'
END
WHERE u.title IS NULL
  AND lower(u.email) IN (
      'demo@oarchat.com',
      'lin@oarchat.com',
      'chen@oarchat.com',
      'zhao@oarchat.com'
  )
  AND EXISTS (
      SELECT 1
      FROM memberships m
      JOIN workspaces w ON w.id = m.workspace_id
      WHERE m.user_id = u.id AND w.slug = 'acme-studio'
  );
