use crate::{Locale, t};

macro_rules! err_tables {
    ($code:expr, $loc:expr; keys { $($k:literal => $v:literal),* $(,)? } pairs { $($($p:literal)|+ => ($zh:literal, $en:literal)),* $(,)? }) => {{
        if let Some(k) = match $code { $($k => Some($v),)* _ => None } {
            return t($loc, k).to_string();
        }
        if let Some((zh, en)) = match $code { $($($p)|+ => Some(($zh, $en)),)* _ => None } {
            return [zh, en][($loc == Locale::En) as usize].to_string();
        }
    }};
}

pub fn api_error_text(locale: Locale, code: &str, fallback_message: Option<&str>) -> String {
    err_tables!(
        code, locale;
        keys {
            "invalid_email" => "errInvalidEmail", "password_too_short" => "errPasswordTooShort",
            "password_too_long" => "errPasswordTooLong", "password_incorrect" => "errPasswordIncorrect",
            "invalid_credentials" => "errInvalidCredentials", "login_invalid_credentials" => "errLoginInvalidCredentials",
            "password_unchanged" => "errPasswordUnchanged", "password_change_failed" => "errPasswordChangeFailed",
            "password_not_set" => "errPasswordNotSet", "email_not_verified" => "errEmailNotVerified",
            "verification_code_required" => "errVerificationCodeRequired", "verification_code_invalid" => "errVerificationCodeInvalid",
            "verification_code_expired" => "errVerificationCodeExpired", "verification_code_cooldown" => "errVerificationCodeCooldown",
            "mail_delivery_failed" => "errMailDeliveryFailed", "email_delivery_failed" => "errMailDeliveryFailed", "token_invalid" => "errTokenInvalid",
            "token_expired" => "errTokenExpired", "refresh_recently_rotated" => "errRefreshRecentlyRotated",
            "refresh_reauth_required" => "errRefreshReauthRequired", "recovery_email_required" => "errRecoveryEmailRequired",
            "recovery_email_unchanged" => "errRecoveryEmailUnchanged", "name_length" => "errNameLength",
            "email_taken" => "errEmailTaken", "email_not_registered" => "errEmailNotRegistered", "channel_name_taken" => "errChannelNameTaken",
            "invalid_channel_kind" => "errInvalidChannelKind", "not_workspace_member" => "errNotWorkspaceMember",
            "emoji_invalid" => "errEmojiInvalid", "message_empty" => "errMessageEmpty",
            "message_too_long" => "errMessageTooLong", "reply_target_invalid" => "errReplyTargetInvalid",
            "search_query_too_long" => "errSearchQueryTooLong", "search_too_many_terms" => "errSearchTooManyTerms",
            "draft_too_long" => "errDraftTooLong", "category_name_taken" => "errCategoryNameTaken",
            "category_name_length" => "errCategoryNameLength", "default_category" => "errDefaultCategory",
            "channel_not_visible" => "errChannelNotVisible", "category_save_failed" => "errCategorySaveFailed",
            "category_delete_failed" => "errCategoryDeleteFailed", "category_move_failed" => "errCategoryMoveFailed",
            "category_not_found" => "errCategoryNotFound", "category_channel_kind_mismatch" => "errCategoryChannelKindMismatch",
            "direct_participants" => "errDirectParticipants", "direct_create_failed" => "errDirectCreateFailed",
            "pin_failed" => "errPinFailed", "save_failed" => "errSaveFailed",
            "thread_depth" => "errThreadDepth", "block_limit" => "errBlockLimit",
            "block_invalid" => "errBlockInvalid", "blocks_too_large" => "errBlocksTooLarge",
            "feature_disabled" => "errFeatureDisabled", "account_deactivated" => "errAccountDeactivated",
            "cannot_leave_general" => "errCannotLeaveGeneral", "cannot_delete_general" => "errCannotDeleteGeneral",
            "cannot_rename_general" => "errCannotRenameGeneral", "cannot_make_general_private" => "errCannotMakeGeneralPrivate",
            "webhook_name_length" => "errWebhookNameLength", "webhook_limit" => "errWebhookLimit",
            "webhook_payload_invalid" => "errWebhookPayloadInvalid", "webhook_payload_empty" => "errWebhookPayloadEmpty",
            "oauth_provider_unavailable" => "errOAuthProviderUnavailable", "oauth_state_invalid" => "errOAuthStateInvalid",
            "oauth_exchange_failed" => "errOAuthExchangeFailed", "oauth_email_missing" => "errOAuthEmailMissing",
            "registration_disabled" => "errRegistrationDisabled",
            "attachment_limit" => "errAttachmentLimit", "attachment_duplicate" => "errAttachmentDuplicate",
            "attachment_missing" => "errAttachmentMissing", "attachment_not_uploaded" => "errAttachmentNotUploaded",
            "attachment_cross_workspace" => "errAttachmentCrossWorkspace", "file_empty" => "errFileEmpty",
            "invalid_download_variant" => "errInvalidDownloadVariant", "preferences_too_large" => "errPreferencesTooLarge",
            "invalid_preferences" => "errInvalidPreferences", "invalid_notify_level" => "errInvalidNotifyLevel",
            "thread_follow_failed" => "errThreadFollowFailed", "not_thread_root" => "errNotThreadRoot",
            "display_name_empty" => "errDisplayNameEmpty", "display_name_length" => "errDisplayNameLength",
            "title_length" => "errTitleLength", "title_invalid" => "errTitleInvalid",
            "workspace_name_empty" => "errWorkspaceNameEmpty", "workspace_name_length" => "errWorkspaceNameLength",
            "workspace_name_invalid" => "errWorkspaceNameInvalid",
            "not_channel_member" => "errNotChannelMember",
            "workspace_read_only_frozen" => "errWorkspaceReadOnlyFrozen",
            "trial_invite_daily_limit_exceeded" => "errTrialInviteDailyLimitExceeded",
            "demo_sandbox_upload_disabled" => "errDemoSandboxUploadDisabled",
            "demo_sandbox_invite_disabled" => "errDemoSandboxInviteDisabled",
            "sso_email_domains_required" => "errSsoEmailDomainsRequired",
            "sso_public_domain_forbidden" => "errSsoPublicDomainForbidden",
            "sso_domain_already_claimed" => "errSsoDomainAlreadyClaimed",
            "sso_cross_workspace_account_blocked" => "errSsoCrossWorkspaceAccountBlocked",
        }
        pairs {
            "invalid_url" => ("链接地址无效或暂不支持预览", "Invalid URL or unsupported preview target."),
            "url_blocked" => ("禁止预览内网或本机链接", "Private or local network URLs cannot be previewed."),
            "unfurl_timeout" => ("链接预览解析超时", "Link preview timed out."),
            "unfurl_failed" => ("无法获取该链接的预览内容", "Unable to fetch preview for this link."),
            "file_referenced" => ("文件仍被消息或头像引用，无法删除", "This file is still used by a message or avatar and cannot be deleted."),
            "file_too_large" | "payload_too_large" => ("上传文件大小超出当前允许的上限", "File exceeds the maximum allowed upload size."),
            "network_error" => ("无法连接到服务器，请检查网络后重试", "Unable to reach the server. Check your connection and try again."),
            "unauthorized" => ("登录凭据无效或已过期，请重新登录", "Your session is invalid or has expired. Please sign in again."),
            "forbidden" => ("当前账号没有执行该操作的权限", "You do not have permission to perform this action."),
            "not_found" => ("请求的资源不存在或已被移除", "The requested resource was not found or has been removed."),
            "rate_limited" | "too_many_requests" => ("操作过于频繁，请稍后再试", "Too many requests. Please wait a moment and try again."),
            "conflict" => ("数据版本冲突，请刷新后重试", "Data conflict detected. Refresh and try again."),
            "upload_incomplete" => ("文件上传尚未完成，请重试", "File upload is incomplete. Please try again."),
            "file_name_length" => ("文件名不合法，需在 1–255 个字符之间且不含路径分隔符或控制字符", "File name must be 1–255 characters without path separators or control characters."),
            "file_extension_blocked" => ("当前安全策略禁止上传该扩展名类型的文件", "This file extension is blocked by workspace security policy."),
            "file_type_unsupported" => ("不支持该文件类型", "Unsupported file type."),
            "invalid_file_purpose" => ("不支持的文件用途类型", "Unsupported file upload purpose."),
            "storage_quota_exceeded" => ("工作区存储空间已达上限，请清理旧文件或联系管理员扩容", "Workspace storage quota exceeded. Free up space or ask an admin to upgrade."),
            "too_many_pending_uploads" => ("待完成的上传任务过多，请稍后再试", "Too many pending uploads. Please wait a moment and try again."),
            "upload_spool_full" | "service_unavailable" => ("服务器上传暂存空间繁忙，请稍后重试", "The upload server is temporarily busy. Please try again shortly."),
            "upload_timeout" => ("文件上传超过最大允许时长，请检查网络后重试", "File upload timed out. Check your connection and try again."),
            "upload_expired" => ("上传链接已过期，请重新选择文件上传", "The upload link has expired. Please select the file again."),
            "upload_in_progress" => ("该文件正在上传中，请稍候", "This file is already being uploaded. Please wait."),
            "upload_lease_lost" => ("上传租约已失效，请重新上传", "Upload session expired. Please upload the file again."),
            "file_size_mismatch" => ("上传的文件大小与预期不一致，请重试", "Uploaded file size did not match the expected size. Please retry."),
            "checksum_invalid" => ("文件完整性校验失败，请重新上传", "File integrity check failed. Please upload again."),
            "invalid_upload_metadata" => ("上传文件元数据校验失败，请重试", "Invalid upload metadata. Please try again."),
            "avatar_type_unsupported" => ("头像仅支持 PNG、JPEG 或 WebP 格式", "Avatars must be PNG, JPEG, or WebP images."),
            "avatar_too_large" => ("头像文件体积超出大小限制", "Avatar image exceeds the maximum allowed size."),
            "avatar_not_uploaded" => ("头像文件尚未上传完成，请重试", "Avatar upload is not complete yet. Please try again."),
            "upload_hash_failed" => ("文件本地校验计算失败，请重试", "Failed to compute local file checksum. Please try again."),
            "file_already_uploaded" => ("该文件已完成上传，请勿重复提交", "This file has already been uploaded."),
            "untrusted_origin" => ("已拦截不受信任的上传或下载地址", "Blocked an untrusted upload or download URL."),
            "untrusted_redirect" => ("已拦截不安全的跨源重定向地址", "Blocked an unsafe redirect URL."),
            "download_empty" => ("下载的文件内容为空或不可用", "Downloaded file content is empty or unavailable."),
            "download_failed" => ("文件下载失败，请稍后重试", "Failed to download file. Please try again."),
            "web_file_too_large" => ("该文件体积过大，浏览器无法直接缓冲处理，请使用桌面端或直链下载", "This file is too large for in-browser handling; use the desktop app or direct download."),
            "export_in_progress" => ("当前已有正在进行的工作区导出任务，请等待完成后再试", "A workspace export is already in progress. Please wait for it to finish."),
            "export_too_large" => ("导出内容超过 512 MB 单包流式上限，请缩小时间范围或分批导出", "Export payload exceeded the 512 MB streaming archive ceiling. Narrow the date range or split the export."),
            "export_remind_cooldown" => ("每 24 小时仅可提醒一次未授权成员", "Consent reminders can only be sent once every 24 hours."),
            "personal_export_cooldown" => ("每 24 小时仅可发起一次个人数据包导出", "You can request a personal data archive once every 24 hours."),
            "export_not_ready" => ("导出文件尚未就绪，请稍候片刻", "This export archive is not ready yet. Please try again shortly."),
            "export_expired" => ("导出文件已超过 24 小时有效期并自动销毁", "This export archive has expired after 24 hours and was removed."),
            "invalid_export_scope" => ("不支持的导出模式", "Unsupported export scope."),
            "invalid_export_format" => ("不支持的导出文件格式", "Unsupported export file format."),
            "invalid_siem_name" => ("SIEM 令牌名称长度需在 1-64 个字符之间", "SIEM token name must be between 1 and 64 characters."),
            "siem_plan_required" => ("当前工作区套餐不支持 SIEM 审计流导出，请升级至商业版或开启对应权益", "SIEM audit log streaming requires the Business plan or an enabled entitlement."),
            "invalid_siem_cursor" => ("无效的 SIEM 游标格式", "Invalid SIEM stream cursor format."),
            "invalid_audit_category" => ("不支持的审计日志分类筛选条件", "Unknown audit log category filter."),
            "invalid_import_source" => ("不支持的导入来源平台", "Unsupported import source platform."),
            "import_archive_empty" => ("上传的归档文件为空，请检查后重试", "Uploaded import archive is empty."),
            "import_archive_too_large" => ("归档包体积、解压大小（上限 128 MB / 单文件 32 MB）或记录数超过在线导入限制，请改用大包 CLI 命令导入", "Archive size, uncompressed volume (128 MB total / 32 MB per entry), or record count exceeds online import limits. Use the CLI importer instead."),
            "import_archive_bomb" => ("归档压缩率异常（疑似 ZIP 炸弹），已拒绝解析", "Archive compression ratio exceeded safety limits and was rejected."),
            "import_path_traversal" => ("归档包含非法相对路径或绝对路径，已拦截", "Archive contains unsafe traversal paths and was blocked."),
            "import_bad_passphrase" => ("归档解密口令错误或文件已损坏", "Invalid archive passphrase or corrupted encrypted archive."),
            "import_archive_invalid" => ("无法解析该归档格式，请确认选择了正确的来源平台", "Unable to parse this archive. Verify the file and selected source platform."),
            "import_already_started" => ("该导入任务已启动或已完成，无需重复提交", "This import job has already started or completed."),
            "import_in_progress" => ("当前工作区已有正在执行的导入任务，请稍后再试", "Another workspace import is already running. Please wait for it to finish."),
            "import_cannot_cancel" => ("当前导入状态不支持中止操作", "This import job cannot be canceled in its current state."),
            "import_cannot_rollback" => ("仅已完成或中止且包含写入批次的导入支持撤回", "Only completed or interrupted imports with batch records can be rolled back."),
            "import_rollback_expired" => ("该导入任务已超过 24 小时精准撤回窗口", "The 24-hour precision rollback window for this import has expired."),
            "import_server_busy" => ("当前服务器正在解析其他大型导入归档，请稍后重试", "The server is currently parsing another large import archive. Please try again shortly."),
            "import_memory_budget_exceeded" => ("当前服务器导入解析内存预算已满，请稍后重试或改用 CLI 导入", "Import parsing memory budget is currently full. Please retry shortly or use the CLI importer."),
            "import_too_many_previews" => ("当前待确认的预检归档过多，请先完成或取消已有预检任务后再上传", "Too many pending import previews are staged. Start or cancel an existing preview first."),
            "upload_interrupted" => ("文件上传流超时或中断，请重新上传", "The upload stream timed out or was interrupted. Please upload again."),
            "demo_sandbox_push_test_disabled" => ("演示沙盒模式下禁止对外发起推送测试请求", "Push endpoint tests are disabled in the live demo sandbox."),
            "guest_plan_required" => ("外部访客免密登录需要 Cloud Team / Self-Hosted Pro 或更高方案", "External Magic Link guests require Cloud Team / Self-Hosted Pro or higher."),
            "multi_channel_guest_requires_business" => ("多频道外部访客需要 Cloud Business 或 Self-Hosted Business 方案", "Multi-channel external guests require Cloud Business or Self-Hosted Business."),
            "magic_link_invalid" | "magic_link_revoked" | "magic_link_already_used" | "magic_link_expired" => ("免密登录链接无效、已使用或已过期，请重新申请", "This Magic Link is invalid, already used, or expired."),
            "magic_link_guest_not_found" => ("未找到该邮箱对应的有效外部访客邀请，请联系工作区管理员", "No active external guest invitation was found for this email. Contact the workspace admin."),
            "oauth_email_not_verified" => ("该第三方账号邮箱尚未验证，请先通过第三方登录并验证邮箱", "This third-party account email is not verified yet. Sign in with your provider and verify it first."),
            "email_domain_blocked" => ("该邮箱域名已被安全策略限制注册，请使用常用或企业邮箱", "This email domain is restricted from registration. Please use another email address."),
            "email_domain_not_allowed" => ("当前服务仅限白名单企业邮箱域名注册", "Registration is restricted to approved organization email domains."),
            "sso_enforced" => ("该企业账号受企业 SSO 策略保护，请使用企业 SSO 登录", "This account requires Enterprise SSO sign-in."),
            "sso_not_enabled" => ("当前工作区尚未启用企业 SSO 登录", "Enterprise SSO is not enabled for this workspace."),
            "sso_state_invalid" => ("企业 SSO 登录状态无效或已过期，请重新发起登录", "Enterprise SSO session expired or is invalid. Please sign in again."),
            "sso_domain_not_allowed" => ("该邮箱域名不在工作区允许的企业 SSO 域名列表中", "This email domain is not allowed for Enterprise SSO in this workspace."),
            "sso_domain_not_verified" => ("该企业域名尚未完成所有权校验，请先在设置中验证 DNS 记录", "This organization domain has not been verified yet. Verify the DNS record first."),
            "sso_email_invalid" => ("企业 SSO 返回的邮箱格式无效", "The email address returned by your identity provider is invalid."),
            "sso_email_changed" => ("企业 SSO 身份绑定的邮箱已变更，请联系工作区管理员核验", "The email address bound to this Enterprise SSO identity changed. Contact a workspace admin."),
            "seat_limit_exceeded" | "seat_limit_exceeded_archived" => ("工作区成员席位已达上限，请升级方案或释放闲置席位", "Workspace seat limit reached. Upgrade your plan or free up unused seats."),
            "export_consent_revoked" => ("部分成员已撤回私信导出授权，请重新确认后导出", "One or more members withdrew DM export consent. Review consent status and retry."),
            "export_quota_exceeded" => ("当前工作区导出配额已达上限，请稍后再试", "Workspace export quota has been reached. Please try again later."),
            "export_server_busy" => ("当前服务器正在处理其他导出任务，请稍后重试", "The export server is currently busy. Please try again shortly."),
            "import_staging_expired" => ("导入预检暂存文件已过期，请重新上传归档", "The staged import preview has expired. Please upload the archive again."),
            "guest_cannot_create_channel" => ("外部访客账号无法创建频道", "External guest accounts cannot create channels."),
            "guest_cannot_create_dm" => ("外部访客账号无法主动发起新私信", "External guest accounts cannot start new direct messages."),
            "guest_cannot_join_channels" => ("外部访客账号无法自行加入其他频道", "External guest accounts cannot join additional channels."),
            "guest_channel_directory_forbidden" => ("外部访客账号无权浏览工作区频道目录", "External guest accounts cannot browse the workspace channel directory."),
            "guest_access_revoked" | "guest_revoked" => ("外部访客访问权限已被撤销", "External guest access has been revoked."),
            "guest_channel_invalid" => ("所选访客频道不存在或不可用于外部访客邀请", "The selected channel is invalid or cannot be assigned to an external guest."),
            "guest_channels_limit" => ("外部访客可分配的频道数量超过当前上限", "The number of assigned guest channels exceeds the allowed limit."),
            "guest_channels_required" => ("请至少为外部访客指定一个可访问频道", "Select at least one channel for the external guest."),
            "guest_email_changed" => ("该外部访客邀请对应的邮箱信息已变更，请重新发送邀请", "The email associated with this guest invitation changed. Please resend the invite."),
            "already_workspace_member" => ("该用户已是当前工作区成员", "This user is already a member of the workspace."),
            "account_platform_deactivated" => ("该账号已被平台管理员停用，无法登录或加入工作区", "This account has been deactivated by a platform administrator."),
            "account_state_changed" => ("账号状态已发生变更，请重新登录或刷新后重试", "Your account state has changed. Please sign in again or refresh."),
            "invalid_license_key" | "invalid_license_tier" => ("商业授权密钥无效或套餐等级不匹配，请检查后重试", "The license key is invalid or does not match the expected tier."),
            "waffo_unreachable" | "waffo_api_error" | "waffo_store_not_found" | "waffo_config_incomplete" => ("计费服务暂时不可用或尚未配置完成，请稍后重试", "Billing service is temporarily unavailable or not configured. Please try again shortly."),
            "session_expired" | "session_revoked" => ("当前登录会话已过期或被撤销，请重新登录", "Your session has expired or was revoked. Please sign in again."),
            "session_limit_exceeded" => ("已登录设备数量已达上限，请先退出部分旧设备后再登录", "Active session limit reached. Sign out from an older device first."),
            "password_too_weak" => ("该密码过于简单常见，请更换更安全的密码", "This password is too common. Please choose a stronger password."),
            "display_name_invalid" => ("显示名不能包含控制字符或换行", "Display name cannot contain control characters or line breaks."),
            "demo_sandbox_disabled" => ("在线演示沙盒模式已关闭此功能", "This action is disabled in the live demo sandbox."),
            "demo_sandbox_login_disabled" => ("在线演示沙盒模式请点击「免注册进入沙盒」体验", "Password sign-in is disabled in the live demo sandbox. Enter the sandbox directly instead."),
            "invite_not_found" => ("邀请码不存在", "Invite code not found."),
            "invite_revoked" => ("邀请码已撤销", "This invite has been revoked."),
            "invite_expired" => ("邀请码已过期", "This invite has expired."),
            "invite_exhausted" => ("邀请码使用次数已用尽", "This invite has reached its maximum uses."),
            "invite_email_mismatch" => ("该邀请仅限受邀邮箱账号接受", "This invite is restricted to the invited email address."),
            "invite_email_verification_required" => ("接受邮箱定向邀请前请先完成邮箱归属验证", "Verify your email address before accepting this invite."),
            "mail_queue_full" => ("邮件投递队列暂时已满，请稍后重试", "The mail delivery queue is temporarily full. Please try again shortly."),
            "integration_plan_required" => ("官方一键集成模板需要 Cloud Team / Self-Hosted Pro 或更高方案", "Official one-click integrations require Cloud Team / Self-Hosted Pro or higher."),
            "invalid_meeting_url" => ("外部会议链接必须使用安全的 https:// 协议", "External meeting links must use https://."),
            "sso_plan_required" | "scim_plan_required" => ("企业 SSO 与 SCIM 2.0 需要 Cloud Business 或 Self-Hosted Business 方案", "Enterprise SSO and SCIM 2.0 require Cloud Business or Self-Hosted Business."),
            "white_label_requires_self_hosted_business" => ("自定义白标登录页仅对 Self-Hosted Business 商业授权开放", "White-label login customization requires a Self-Hosted Business license."),
        }
    );
    match (locale, fallback_message.filter(|m| !m.trim().is_empty())) {
        (Locale::En, Some(m)) if m.chars().any(is_cjk) => {
            "Request failed. Please try again.".into()
        }
        (_, Some(m)) => m.to_string(),
        (Locale::ZhCn, None) => "请求失败，请稍后重试".into(),
        (Locale::En, None) => "Request failed. Please try again.".into(),
    }
}

fn is_cjk(ch: char) -> bool {
    matches!(ch as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x3000..=0x303F | 0xFF00..=0xFFEF)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_extended_backend_error_codes_bilingually_without_cjk_leak_in_en() {
        let codes = [
            "registration_disabled",
            "seat_limit_exceeded",
            "export_consent_revoked",
            "export_quota_exceeded",
            "export_server_busy",
            "import_staging_expired",
            "guest_cannot_create_channel",
            "guest_access_revoked",
            "already_workspace_member",
            "account_platform_deactivated",
            "account_state_changed",
            "sso_not_enabled",
            "sso_state_invalid",
            "sso_domain_not_verified",
            "invalid_license_key",
            "waffo_unreachable",
            "session_expired",
            "session_revoked",
        ];
        for code in codes {
            let zh = api_error_text(Locale::ZhCn, code, None);
            let en = api_error_text(Locale::En, code, None);
            assert_ne!(zh, "请求失败，请稍后重试", "missing zh mapping for {code}");
            assert_ne!(
                en, "Request failed. Please try again.",
                "missing en mapping for {code}"
            );
            assert!(
                !en.chars().any(is_cjk),
                "English error text leaked CJK for {code}: {en}"
            );
        }
    }
}
