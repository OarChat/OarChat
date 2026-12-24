-- Unify password reset and email verification onto 6-digit single-use email OTPs
-- (`'reset_otp'` and `'verify_otp'`), while retaining `'reset'`, `'verify'`,
-- `'recovery'`, and `'password_change'` for backward compatibility and official
-- support recovery links.

ALTER TABLE email_tokens
    DROP CONSTRAINT IF EXISTS email_tokens_kind_check,
    ADD CONSTRAINT email_tokens_kind_check
        CHECK (kind IN ('verify', 'verify_otp', 'reset', 'reset_otp', 'recovery', 'password_change'));

-- Upgrade untouched legacy default link templates in persisted `platform_settings`
-- (`domain = 'mail'`) to the new 6-digit email OTP defaults so existing deployments
-- do not email link wording alongside a 6-digit code.
UPDATE platform_settings
SET config_public = jsonb_set(
    config_public,
    '{verify_body_zh}',
    to_jsonb('你好 {{display_name}}，请在应用内输入以下 6 位邮箱验证码完成验证（{{ttl_minutes}} 分钟内有效）：' || E'\n' || '{{code}}'::text),
    false
)
WHERE domain = 'mail'
  AND config_public ? 'verify_body_zh'
  AND config_public->>'verify_body_zh' IN (
      '你好 {{display_name}}，请打开以下链接验证邮箱（{{ttl_hours}} 小时内有效）：' || E'\n' || '{{action_url}}',
      'Verify your OarChat email: {{action_url}}'
  );

UPDATE platform_settings
SET config_public = jsonb_set(
    config_public,
    '{reset_body_zh}',
    to_jsonb('你正在重置 OarChat 登录密码。请在应用内输入以下 6 位邮箱验证码（{{ttl_minutes}} 分钟内有效）：' || E'\n' || '{{code}}'::text),
    false
)
WHERE domain = 'mail'
  AND config_public ? 'reset_body_zh'
  AND config_public->>'reset_body_zh' IN (
      '请在 {{ttl_minutes}} 分钟内打开以下单次链接重置密码：' || E'\n' || '{{action_url}}',
      'Reset your OarChat password: {{action_url}}'
  );
