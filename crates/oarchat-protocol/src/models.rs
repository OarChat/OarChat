use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use uuid::Uuid;

macro_rules! def_defaults { ($($n:ident : $t:ty = $v:expr;)*) => { $(fn $n() -> $t { $v.into() })* }; }
def_defaults! {
    default_push_environment: String = "production"; default_push_locale: String = "zh";
    default_timezone_offset_minutes: i32 = 480; default_min_client_protocol: String = "1.0.0";
    default_max_message_chars: usize = 40_000usize; default_max_draft_chars: usize = 40_000usize;
    default_max_attachments_per_msg: usize = 10usize;
}

fn is_zero_i64(v: &i64) -> bool {
    *v == 0
}

fn deserialize_string_or_int<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    match Value::deserialize(d)? {
        Value::String(s) => Ok(s),
        Value::Number(n) if n.is_i64() || n.is_u64() => Ok(n.to_string()),
        Value::Null => Ok(default_min_client_protocol()),
        _ => Err(serde::de::Error::custom(
            "expected a string, integer, or null",
        )),
    }
}

dto! {
    struct UserDto [PartialEq] { id: Uuid, email: String, display_name: String, email_verified: bool, avatar_file_id: Option<Uuid>, title: Option<String>, #[serde(default)] profile_version: i64 }
    struct ClientMessagingLimitsDto [PartialEq, Eq] {
        #[serde(default = "default_max_message_chars")] max_message_chars: usize,
        #[serde(default = "default_max_draft_chars")] max_draft_chars: usize,
        #[serde(default = "default_max_attachments_per_msg")] max_attachments_per_msg: usize,
    }
    struct WorkspaceDto [PartialEq] { id: Uuid, name: String, slug: String, #[serde(default)] version: i64 }
    struct ChannelLastMessagePreviewDto [PartialEq] {
        seq: i64, #[serde(default, skip_serializing_if = "Option::is_none")] sender_id: Option<Uuid>, sender_name: String, text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")] attachment_kind: Option<String>, #[serde(default)] attachment_count: i64,
    }
    struct ChannelDto [PartialEq] {
        id: Uuid, workspace_id: Uuid, name: String, topic: String, kind: String,
        #[serde(default, skip_serializing_if = "Option::is_none")] created_by: Option<Uuid>, #[serde(default)] can_manage: bool, #[serde(default)] is_default: bool,
        last_seq: i64, last_read_seq: i64, unread_count: i64, unread_mention_count: i64, pinned_count: i64, last_message_at: Option<DateTime<Utc>>,
        #[serde(default, skip_serializing_if = "Option::is_none")] last_message_preview: Option<ChannelLastMessagePreviewDto>, participants: Vec<ChannelParticipantDto>,
        #[serde(default, skip_serializing_if = "is_zero_i64")] cleared_before_seq: i64,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")] is_group_dm: bool,
    }
    struct ClearChannelHistoryResponse [PartialEq, Eq] { ok: bool, channel_id: Uuid, cleared_before_seq: i64, last_read_seq: i64 }
    struct ChannelDirectoryItemDto { id: Uuid, workspace_id: Uuid, name: String, topic: String, member_count: i64, joined: bool }
    struct ChannelParticipantDto [PartialEq] { id: Uuid, display_name: String, online: bool, avatar_file_id: Option<Uuid>, title: Option<String>, status: Option<Value>, #[serde(default)] profile_version: i64 }
    struct ChannelMemberDto { id: Uuid, display_name: String, role: String, online: bool, avatar_file_id: Option<Uuid>, title: Option<String>, status: Option<Value>, #[serde(default)] profile_version: i64 }
    struct ChannelNotificationPreferenceDto { channel_id: Uuid, channel_name: String, topic: String, kind: String, notify_level: String, participants: Vec<ChannelParticipantDto> }
    struct SetChannelNotificationLevelRequest { level: String }
    struct ChannelNotificationPreferencesQuery { workspace_id: Uuid }
    struct PresenceDto { user_id: Uuid, display_name: String, status: String, last_seen: Option<DateTime<Utc>> }
    struct WorkspaceMemberDto {
        user_id: Uuid, display_name: String, role: String, avatar_file_id: Option<Uuid>, title: Option<String>,
        status: Option<Value>, joined_at: DateTime<Utc>, last_seen: Option<DateTime<Utc>>, deactivated: bool, #[serde(default)] profile_version: i64,
    }
    struct WorkspaceInviteDto {
        id: Uuid, role: String, created_by: Uuid, creator_name: Option<String>, created_at: DateTime<Utc>, expires_at: DateTime<Utc>, max_uses: i32, used_count: i32, revoked_at: Option<DateTime<Utc>>,
        #[serde(skip_serializing_if = "Option::is_none")] code: Option<String>, #[serde(skip_serializing_if = "Option::is_none")] invite_url: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")] target_email: Option<String>, #[serde(skip_serializing_if = "Option::is_none")] note: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")] last_sent_at: Option<DateTime<Utc>>,
    }
    struct CreateWorkspaceInviteRequest [Default] {
        #[serde(skip_serializing_if = "Option::is_none")] role: Option<String>, #[serde(skip_serializing_if = "Option::is_none")] ttl_days: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")] max_uses: Option<i32>, #[serde(skip_serializing_if = "Option::is_none")] note: Option<String>,
    }
    struct CreatedWorkspaceInviteDto { code: String, invite_url: String, invite: WorkspaceInviteDto }
    struct SendEmailInvitesRequest {
        emails: Vec<String>, #[serde(skip_serializing_if = "Option::is_none")] role: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")] ttl_days: Option<i64>, #[serde(skip_serializing_if = "Option::is_none")] note: Option<String>,
    }
    struct EmailInviteFailureDto { email: String, code: String, message: String }
    struct SendEmailInvitesResponseDto { sent: Vec<WorkspaceInviteDto>, failed: Vec<EmailInviteFailureDto>, mail_ready: bool }
    struct InvitePreviewDto [PartialEq] { code: String, workspace_name: String, workspace_slug: String, member_count: i64, inviter_name: Option<String>, role: String, expires_at: DateTime<Utc>, email_restricted: bool }
    struct AcceptInviteDto { workspace: WorkspaceDto, joined: bool }
    struct PatchMeRequest [Default] {
        #[serde(default, skip_serializing_if = "Option::is_none")] display_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::deserialize_double_option")] avatar_file_id: Option<Option<Uuid>>,
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::deserialize_double_option")] title: Option<Option<String>>,
    }
    struct ReadReceiptDto [PartialEq] { channel_id: Uuid, user_id: Uuid, last_read_seq: i64 }
    struct ReactionDto [PartialEq] { emoji: String, count: i64, mine: bool }
    struct MessageDto [PartialEq] {
        id: Uuid, channel_id: Uuid, parent_id: Option<Uuid>, sender_id: Uuid, sender_name: String, webhook: bool, seq: i64, body: Value,
        client_msg_id: Uuid, created_at: DateTime<Utc>, edited_at: Option<DateTime<Utc>>, reactions: Vec<ReactionDto>, mentions: Vec<Uuid>,
        reply_count: i64, rank: Option<f64>, pinned: bool, saved: bool,
    }
    struct MessagePageDto [PartialEq] { messages: Vec<MessageDto>, has_more: bool }
    struct MentionDto { #[serde(flatten)] message: MessageDto, channel_name: String, unread: bool }
    struct LaterItemDto { #[serde(flatten)] message: MessageDto, channel_name: String, saved_at: DateTime<Utc> }
    struct DraftMentionDto [PartialEq, Eq] { start: crate::Utf16Offset, end: crate::Utf16Offset, user_id: String, display_name: String }
    struct DraftDto { channel_id: Uuid, thread_id: Option<Uuid>, text: String, updated_at: DateTime<Utc>, channel_name: String, #[serde(default)] mentions: Vec<DraftMentionDto> }
    struct PinnedMessageDto { #[serde(flatten)] message: MessageDto, channel_name: String, pinned_at: DateTime<Utc> }
    struct SavedItemDto { #[serde(flatten)] message: MessageDto, channel_name: String, saved_at: DateTime<Utc> }
    struct ThreadSummaryDto {
        #[serde(flatten)] parent: MessageDto, channel_name: String, last_reply_text: String, last_reply_sender_name: String,
        #[serde(skip_serializing_if = "Option::is_none")] last_reply_sender_id: Option<Uuid>, #[serde(skip_serializing_if = "Option::is_none")] last_reply_attachment_kind: Option<String>,
        #[serde(default)] last_reply_seq: i64, #[serde(default, skip_serializing_if = "Option::is_none")] last_reply_id: Option<Uuid>,
        last_reply_at: DateTime<Utc>, unread_reply_count: i64, following: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")] participant_ids: Vec<Uuid>, #[serde(default, skip_serializing_if = "Vec::is_empty")] participant_names: Vec<String>,
    }
    struct FileDto {
        id: Uuid, name: String, mime: String, size: i64, created_at: DateTime<Utc>, uploader_id: Uuid, uploader_name: String,
        #[serde(skip_serializing_if = "Option::is_none")] uploader_avatar_file_id: Option<Uuid>, #[serde(skip_serializing_if = "Option::is_none")] channel_id: Option<Uuid>,
        #[serde(skip_serializing_if = "Option::is_none")] channel_kind: Option<String>, channel_name: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")] message_id: Option<Uuid>, #[serde(skip_serializing_if = "Option::is_none")] parent_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")] width: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")] height: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")] thumbhash: Option<String>,
    }
    struct ChannelCategoryDto { id: Uuid, name: String, kind: String, name_is_default: bool, sort_order: i32, channel_ids: Vec<Uuid> }
    struct RegisterPushDeviceRequest {
        platform: String, provider: String, token: String, #[serde(default = "default_push_environment")] environment: String, #[serde(default)] bundle_id: String,
        #[serde(default = "default_push_locale")] locale: String, #[serde(default = "default_timezone_offset_minutes")] timezone_offset_minutes: i32,
        #[serde(default)] device_name: String, #[serde(default)] app_version: String,
        #[serde(default, skip_serializing_if = "Option::is_none")] refresh_token: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] endpoint: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] p256dh: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] auth_secret: Option<String>,
    }
    struct UnregisterPushDeviceRequest { provider: String, token: String }
    struct PushDeviceDto { id: Uuid, platform: String, provider: String, environment: String, locale: String, updated_at: DateTime<Utc>, #[serde(default, skip_serializing_if = "Option::is_none")] endpoint: Option<String> }
    struct VapidPublicKeyResponse [PartialEq, Eq] { enabled: bool, #[serde(default, skip_serializing_if = "Option::is_none")] public_key: Option<String>, #[serde(default)] subject: String }
    struct TestPushDeviceRequest [Default] {
        #[serde(default, skip_serializing_if = "Option::is_none")] provider: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] token: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] endpoint: Option<String>,
    }
    struct TestPushDeviceResponse [PartialEq, Eq] { ok: bool, provider: String, status: u16, detail: String }
    struct DemoLoginRequest [Default] {
        #[serde(default, skip_serializing_if = "Option::is_none")] device_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] platform: Option<String>,
    }
    struct AuditLogDto { id: i64, workspace_id: Option<Uuid>, actor_id: Option<Uuid>, actor_name: Option<String>, action: String, target_type: String, target_id: String, meta: Value, ip: Option<String>, created_at: DateTime<Utc> }
    struct ReactionResponse [PartialEq] { message_id: Uuid, channel_id: Uuid, reactions: Vec<ReactionDto> }
    struct AuthResponse [PartialEq] { token: String, refresh_token: String, session_id: Uuid, expires_at: DateTime<Utc>, refresh_expires_at: DateTime<Utc>, user: UserDto, workspaces: Vec<WorkspaceDto> }
    struct RefreshTokenRequest [PartialEq] { refresh_token: String, #[serde(default)] attempt_id: Option<String>, #[serde(default)] device_name: Option<String>, #[serde(default)] platform: Option<String> }
    struct RefreshTokenResponse [PartialEq] { token: String, refresh_token: String, session_id: Uuid, expires_at: DateTime<Utc>, refresh_expires_at: DateTime<Utc> }
    struct LogoutRequest [Default] { #[serde(default, skip_serializing_if = "Option::is_none")] refresh_token: Option<String> }
    struct UserSessionDto [PartialEq] { id: Uuid, device_name: String, platform: String, last_ip: Option<String>, created_at: DateTime<Utc>, last_used_at: DateTime<Utc>, expires_at: DateTime<Utc>, current: bool }
    struct RegisterCodeSendRequest { email: String, #[serde(default, skip_serializing_if = "Option::is_none")] invite_code: Option<String> }
    struct RegisterCodeSendResponse [PartialEq] { ok: bool, email: String, expires_in_seconds: i64, cooldown_seconds: i64 }
    struct RegisterRequest {
        email: String, password: String, display_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")] verification_code: Option<String>, #[serde(default, skip_serializing_if = "Option::is_none")] invite_code: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] device_name: Option<String>, #[serde(default, skip_serializing_if = "Option::is_none")] platform: Option<String>,
    }
    struct AuthProvidersResponse { password: bool, providers: Vec<String> }
    struct OAuthAuthorizeQuery {
        #[serde(skip_serializing_if = "Option::is_none")] invite_code: Option<String>, #[serde(skip_serializing_if = "Option::is_none")] redirect_uri: Option<String>,
        handoff_challenge: String, #[serde(default, skip_serializing_if = "Option::is_none")] client_kind: Option<String>,
    }
    struct OAuthAuthorizeResponse { authorize_url: String, state: Uuid }
    struct OAuthExchangeRequest {
        code: String, state: Uuid, verifier: String,
        #[serde(default, skip_serializing_if = "Option::is_none")] device_name: Option<String>, #[serde(default, skip_serializing_if = "Option::is_none")] platform: Option<String>,
    }
    struct OAuthCallbackQuery { code: Option<String>, state: Option<Uuid>, error: Option<String> }
    struct CreateWebhookRequest {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")] provider: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] signing_secret: Option<String>,
    }
    struct WebhookDto {
        id: Uuid, channel_id: Uuid, name: String, token_prefix: String, created_at: DateTime<Utc>, last_used_at: Option<DateTime<Utc>>,
        #[serde(default, skip_serializing_if = "Option::is_none")] provider: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")] has_signing_secret: bool,
    }
    struct CreatedWebhookDto { webhook: WebhookDto, token: String, url: String }
    struct IntegrationTemplateDto [PartialEq, Eq] {
        provider: String, name: String, description: String,
        supports_signing_secret: bool, signature_header: String,
        events: Vec<String>, entitled: bool,
    }
    struct MeetingCardDto [PartialEq, Eq] {
        url: String, title: String, provider: String,
        #[serde(default, skip_serializing_if = "Option::is_none")] host_name: Option<String>,
    }
    struct GuestChannelSummaryDto [PartialEq, Eq] { id: Uuid, name: String, kind: String }
    struct WorkspaceGuestDto [PartialEq] {
        user_id: Uuid, email: String, display_name: String, guest_kind: String,
        channels: Vec<GuestChannelSummaryDto>, joined_at: DateTime<Utc>,
        deactivated: bool,
        #[serde(default)] pending: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")] last_magic_link_expires_at: Option<DateTime<Utc>>,
    }
    struct CreateGuestRequest {
        email: String,
        #[serde(default, skip_serializing_if = "Option::is_none")] display_name: Option<String>,
        channel_ids: Vec<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")] ttl_hours: Option<i64>,
    }
    struct CreatedGuestResponse {
        guest: WorkspaceGuestDto,
        #[serde(default, skip_serializing_if = "Option::is_none")] magic_link_url: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] token: Option<String>,
        expires_at: DateTime<Utc>,
        mail_queued: bool,
    }
    struct UpdateGuestChannelsRequest { channel_ids: Vec<Uuid> }
    struct MagicLinkPreviewDto [PartialEq, Eq] {
        workspace_name: String, workspace_slug: String, email_hint: String,
        guest_kind: String, channel_names: Vec<String>,
        expires_at: DateTime<Utc>, expired: bool, consumed: bool, revoked: bool,
        hide_branding: bool,
    }
    struct RedeemMagicLinkRequest {
        token: String,
        #[serde(default, skip_serializing_if = "Option::is_none")] display_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] device_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] platform: Option<String>,
    }
    struct RequestMagicLinkRequest {
        email: String,
        #[serde(default, skip_serializing_if = "Option::is_none")] workspace_slug: Option<String>,
    }
    struct WorkspaceSsoConfigDto [PartialEq, Eq] {
        workspace_id: Uuid, protocol: String, enabled: bool, enforce_sso: bool,
        email_domains: Vec<String>,
        #[serde(default)] verified_email_domains: Vec<String>,
        #[serde(default)] domain_verification_token: String,
        oidc_issuer: String, oidc_client_id: String, oidc_has_client_secret: bool,
        oidc_authorize_url: String, oidc_token_url: String, oidc_userinfo_url: String,
        oidc_jwks_uri: String, oidc_jwks_json: String,
        saml_idp_entity_id: String, saml_idp_sso_url: String, saml_idp_cert_pem: String,
        saml_sp_entity_id: String, saml_metadata_url: String, saml_acs_url: String,
        white_label_title: String, white_label_subtitle: String, white_label_logo_url: String,
        white_label_hide_oarchat_brand: bool,
        entitled_sso: bool, entitled_white_label: bool,
    }
    struct SsoDomainVerifyResponse [PartialEq, Eq] {
        verified_email_domains: Vec<String>,
        pending_email_domains: Vec<String>,
        verification_token: String,
    }
    struct SsoExchangeRequest {
        state: Uuid,
        code: String,
        verifier: String,
        #[serde(default, skip_serializing_if = "Option::is_none")] device_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] platform: Option<String>,
    }
    struct UpdateWorkspaceSsoConfigRequest [Default] {
        protocol: String, enabled: bool, #[serde(default)] enforce_sso: bool,
        #[serde(default)] email_domains: Vec<String>,
        #[serde(default)] oidc_issuer: String, #[serde(default)] oidc_client_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")] oidc_client_secret: Option<String>,
        #[serde(default)] oidc_authorize_url: String, #[serde(default)] oidc_token_url: String,
        #[serde(default)] oidc_userinfo_url: String, #[serde(default)] oidc_jwks_uri: String,
        #[serde(default)] oidc_jwks_json: String,
        #[serde(default)] saml_idp_entity_id: String, #[serde(default)] saml_idp_sso_url: String,
        #[serde(default)] saml_idp_cert_pem: String, #[serde(default)] saml_sp_entity_id: String,
        #[serde(default)] white_label_title: String, #[serde(default)] white_label_subtitle: String,
        #[serde(default)] white_label_logo_url: String, #[serde(default)] white_label_hide_oarchat_brand: bool,
    }
    struct SsoDiscoverQuery {
        #[serde(default)] email: Option<String>,
        #[serde(default)] workspace_slug: Option<String>,
    }
    struct SsoDiscoverResponse [PartialEq, Eq] {
        sso_enabled: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")] protocol: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] workspace_slug: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] workspace_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] authorize_url: Option<String>,
        #[serde(default)] enforce_sso: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")] white_label_title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] white_label_subtitle: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] white_label_logo_url: Option<String>,
        #[serde(default)] white_label_hide_oarchat_brand: bool,
    }
    struct ScimTokenDto [PartialEq, Eq] {
        id: Uuid, workspace_id: Uuid, name: String, token_prefix: String,
        created_at: DateTime<Utc>, last_used_at: Option<DateTime<Utc>>, revoked_at: Option<DateTime<Utc>>,
    }
    struct CreateScimTokenRequest { name: String }
    struct CreatedScimTokenResponse { token: String, endpoint_url: String, info: ScimTokenDto }
    struct LoginRequest {
        email: String, password: String, #[serde(default, skip_serializing_if = "Option::is_none")] invite_code: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] device_name: Option<String>, #[serde(default, skip_serializing_if = "Option::is_none")] platform: Option<String>,
    }
    struct PasswordResetSendRequest { email: String }
    struct PasswordResetRequest {
        token: String,
        password: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        email: Option<String>,
    }
    struct ChangePasswordRequest {
        current_password: String, new_password: String, #[serde(default)] verification_code: String,
        #[serde(default, skip_serializing_if = "Option::is_none")] device_name: Option<String>, #[serde(default, skip_serializing_if = "Option::is_none")] platform: Option<String>,
    }
    struct PasswordChangeCodeResponse [PartialEq] { ok: bool, email: String, expires_in_seconds: i64, cooldown_seconds: i64 }
    struct EmailVerifyRequest {
        token: String,
    }
    struct AttachmentRequest [PartialEq] { file_id: Uuid, name: String, mime: String, size: i64 }
    struct SendMessageRequest [Default] {
        #[serde(default)] text: String, #[serde(default, skip_serializing_if = "Option::is_none")] attachments: Option<Vec<AttachmentRequest>>,
        #[serde(default, skip_serializing_if = "Option::is_none")] blocks: Option<Vec<Value>>, #[serde(default, skip_serializing_if = "Vec::is_empty")] mention_user_ids: Vec<Uuid>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")] mention_all: bool, #[serde(default, skip_serializing_if = "Option::is_none")] reply_to_message_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")] client_msg_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")] meeting: Option<MeetingCardDto>,
        #[serde(default, skip_serializing_if = "Option::is_none")] notebook_card: Option<crate::NotebookCardDto>,
        #[serde(default, skip_serializing_if = "Option::is_none")] card: Option<crate::StructuredCardDto>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")] internal_only: bool,
    }
    struct PresignFileRequest {
        name: String, mime: String, size: i64, #[serde(skip_serializing_if = "Option::is_none")] workspace_id: Option<Uuid>,
        #[serde(skip_serializing_if = "Option::is_none")] checksum: Option<String>, #[serde(default, skip_serializing_if = "Option::is_none")] purpose: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")] allow_instant_reuse: bool,
    }
    struct ThreadReadCursorDto [PartialEq, Eq] { root_message_id: Uuid, last_read_seq: i64 }
    struct ThreadReadReceiptDto [PartialEq, Eq] { root_message_id: Uuid, user_id: Uuid, last_read_seq: i64 }
    struct MarkAllThreadsReadResponse [PartialEq, Eq] { marked_count: i64, #[serde(default, skip_serializing_if = "Vec::is_empty")] cursors: Vec<ThreadReadCursorDto> }
    struct PresignFileResponse [PartialEq] {
        file_id: Uuid, upload_url: String, expires_at: DateTime<Utc>, #[serde(default, skip_serializing_if = "Option::is_none")] direct_upload_url: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] direct_upload_lease: Option<Uuid>, #[serde(default, skip_serializing_if = "Option::is_none")] direct_upload_headers: Option<BTreeMap<String, String>>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")] instant_reused: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")] width: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")] height: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")] thumbhash: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")] has_thumbnail: bool,
    }
    struct CompleteFileUploadRequest [PartialEq] { lease: Uuid, #[serde(default, skip_serializing_if = "Option::is_none")] width: Option<i32>, #[serde(default, skip_serializing_if = "Option::is_none")] height: Option<i32> }
    struct CompleteFileUploadResponse [PartialEq] {
        ok: bool, file_id: Uuid, size: i64, checksum: String, #[serde(default, skip_serializing_if = "Option::is_none")] width: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")] height: Option<i32>, #[serde(default, skip_serializing_if = "Option::is_none")] thumbhash: Option<String>,
    }
    struct UploadFileThumbnailResponse [PartialEq] {
        ok: bool, file_id: Uuid, #[serde(default, skip_serializing_if = "Option::is_none")] width: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")] height: Option<i32>, #[serde(default, skip_serializing_if = "Option::is_none")] thumbhash: Option<String>,
    }
    struct FileDownloadUrlResponse [PartialEq] {
        file_id: Uuid, fallback_url: String, #[serde(default, skip_serializing_if = "Option::is_none")] direct_url: Option<String>, #[serde(default, skip_serializing_if = "Option::is_none")] expires_at: Option<DateTime<Utc>>,
    }
    struct CreateChannelRequest { name: String, #[serde(skip_serializing_if = "Option::is_none")] topic: Option<String>, #[serde(skip_serializing_if = "Option::is_none")] kind: Option<String>, #[serde(default, skip_serializing_if = "Vec::is_empty")] member_ids: Vec<Uuid> }
    struct CreateDirectChannelRequest { workspace_id: Uuid, user_ids: Vec<Uuid> }
    struct PatchChannelRequest {
        #[serde(skip_serializing_if = "Option::is_none")] name: Option<String>, #[serde(skip_serializing_if = "Option::is_none")] topic: Option<String>, #[serde(skip_serializing_if = "Option::is_none")] kind: Option<String>,
    }
    struct CreateWorkspaceRequest { name: String }
    struct PatchWorkspaceRequest { #[serde(skip_serializing_if = "Option::is_none")] name: Option<String> }
    struct WorkspaceRoleRequest { role: String }
    struct AuditLogQuery {
        workspace_id: Uuid, limit: Option<i64>, before_id: Option<i64>, action: Option<String>, category: Option<String>,
        actor_id: Option<Uuid>, system_only: Option<bool>, q: Option<String>, since: Option<DateTime<Utc>>,
    }
    struct ChannelCategoryQuery { workspace_id: Uuid }
    struct CreateChannelCategoryRequest { workspace_id: Uuid, name: String }
    struct RenameChannelCategoryRequest { name: Option<String> }
    struct AssignCategoryChannelsRequest { channel_ids: Vec<Uuid> }
    struct ReorderChannelCategoriesRequest { workspace_id: Uuid, category_ids: Vec<Uuid> }
    struct WebSessionCookieRequest [PartialEq, Eq] { refresh_token: String, #[serde(default)] attempt_id: Option<String> }
    struct WebRefreshResponse [PartialEq, Eq] { token: String, session_id: Uuid, expires_at: DateTime<Utc>, refresh_expires_at: DateTime<Utc> }
    struct ReadRequest { seq: i64 }
    struct EditMessageRequest {
        text: String, #[serde(default, skip_serializing_if = "Option::is_none")] mention_user_ids: Option<Vec<Uuid>>, #[serde(default, skip_serializing_if = "Option::is_none")] mention_all: Option<bool>,
    }
    struct DraftRequest {
        text: String, #[serde(skip_serializing_if = "Option::is_none")] thread_id: Option<Uuid>, #[serde(default, skip_serializing_if = "Option::is_none")] mentions: Option<Vec<DraftMentionDto>>,
    }
    struct DraftQuery { thread_id: Option<Uuid> }
    struct FileListQuery { workspace_id: Option<Uuid>, channel_id: Option<Uuid>, uploader_id: Option<Uuid>, q: Option<String>, limit: Option<i64>, offset: Option<i64>, cursor_created_at: Option<DateTime<Utc>>, cursor_id: Option<Uuid> }
    struct ReactionRequest { emoji: String }
    struct UserPreferencesResponse { data: Value, #[serde(default)] updated_at: Option<DateTime<Utc>> }
    #[serde(default)] struct ClientConfigResponse [Default] {
        public_registration: bool, require_verify_for_create_ws: bool, demo_enabled: bool, mail_ready: bool,
        #[serde(default = "default_min_client_protocol", deserialize_with = "deserialize_string_or_int")] min_client_protocol: String,
        drain_mode: bool, maintenance_banner: Option<String>, tos_url: Option<String>, privacy_url: Option<String>,
        demo_sandbox_mode: bool, demo_reset_interval_hours: u64,
        #[serde(default)] messaging_limits: ClientMessagingLimitsDto,
    }
    struct SearchResponse [PartialEq] { messages: Vec<MessageDto>, total: i64 }
    struct MessageBody [PartialEq] {
        #[serde(default)] text: String, #[serde(default, skip_serializing_if = "Option::is_none")] attachments: Option<Vec<AttachmentRequest>>,
        #[serde(default, skip_serializing_if = "Option::is_none")] blocks: Option<Vec<Value>>, #[serde(default, skip_serializing_if = "Vec::is_empty")] mention_user_ids: Vec<Uuid>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")] mention_all: bool, #[serde(default, skip_serializing_if = "Option::is_none")] reply_to_message_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")] meeting: Option<MeetingCardDto>,
        #[serde(default, skip_serializing_if = "Option::is_none")] notebook_card: Option<crate::NotebookCardDto>,
        #[serde(default, skip_serializing_if = "Option::is_none")] card: Option<crate::StructuredCardDto>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")] internal_only: bool,
    }
}

dto! {
    @exact
    #[derive(Debug, Default, Deserialize, Serialize)]
    struct MarkAllThreadsReadRequest {
        #[serde(default, skip_serializing_if = "Option::is_none")] workspace_id: Option<Uuid>, #[serde(default, skip_serializing_if = "Option::is_none")] root_message_ids: Option<Vec<Uuid>>,
        #[serde(default, skip_serializing_if = "Option::is_none")] cursors: Option<Vec<ThreadReadCursorDto>>, #[serde(default)] include_unlisted: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")] unlisted_before: Option<DateTime<Utc>>,
    }
    #[derive(Debug, Deserialize)] struct MessageQuery { limit: Option<i64>, before_seq: Option<i64>, after_seq: Option<i64> }
    #[derive(Debug, Deserialize)] struct MentionQuery { unread_only: Option<bool>, workspace_id: Option<Uuid> }
    #[derive(Debug, Deserialize)] struct WorkspaceFilterQuery { workspace_id: Option<Uuid> }
    #[derive(Debug, Deserialize)] struct SearchQuery { #[serde(default)] q: String, workspace_id: Option<Uuid>, channel_id: Option<Uuid>, sender_id: Option<Uuid>, limit: Option<i64>, offset: Option<i64> }
    #[derive(Debug, Default, Deserialize)] struct WsQuery { #[serde(default)] token: Option<String>, #[serde(default)] v: Option<u8> }
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum WsClientMessage {
    #[serde(rename = "message.send")]
    MessageSend {
        client_msg_id: Uuid,
        channel_id: Uuid,
        #[serde(skip_serializing_if = "Option::is_none")]
        parent_id: Option<Uuid>,
        body: MessageBody,
    },
    #[serde(rename = "typing.start")]
    TypingStart { channel_id: Uuid },
    #[serde(rename = "channels.sync")]
    ChannelsSync,
    #[serde(rename = "ping")]
    Ping,
}

macro_rules! ws_server_events {
    (@pat $v:ident { $($f:tt)* }) => { Self::$v { .. } };
    (@pat $v:ident) => { Self::$v };
    ($( $tag:literal => $v:ident $( { $( $(#[$fm:meta])* $f:ident : $t:ty ),* $(,)? } )? ),* $(,)?) => {
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(tag = "type")]
        pub enum WsServerEvent {
            $( #[serde(rename = $tag)] $v $( { $( $(#[$fm])* $f: $t, )* } )?, )*
            #[serde(other)]
            Unknown,
        }
        impl WsServerEvent {
            pub const ALL_EVENT_TYPES: &'static [&'static str] = &[$($tag),*];
            pub fn event_type(&self) -> &'static str {
                match self {
                    $( ws_server_events!(@pat $v $( { $($f)* } )?) => $tag, )*
                    Self::Unknown => "unknown",
                }
            }
        }
    };
}

ws_server_events! {
    "hello" => Hello { user_id: Uuid, channels: Vec<Uuid> },
    "message.ack" => MessageAck { client_msg_id: Uuid, message_id: Uuid, channel_id: Uuid, seq: i64, created_at: DateTime<Utc>, #[serde(default, skip_serializing_if = "Option::is_none")] parent_reply_count: Option<i64> },
    "message.created" => MessageCreated { channel_id: Uuid, message: Box<MessageDto>, #[serde(default)] direct_mentions: Vec<Uuid>, #[serde(default, skip_serializing_if = "Option::is_none")] parent_reply_count: Option<i64> },
    "message.ephemeral" => MessageEphemeral {
        id: Uuid,
        channel_id: Uuid,
        target_user_id: Uuid,
        sender_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        icon_emoji: Option<String>,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        card: Option<Box<crate::StructuredCardDto>>,
        created_at: DateTime<Utc>,
    },
    "message.updated" => MessageUpdated { channel_id: Uuid, message: Box<MessageDto> },
    "message.deleted" => MessageDeleted { channel_id: Uuid, message_id: Uuid, parent_id: Option<Uuid>, #[serde(default, skip_serializing_if = "Option::is_none")] parent_reply_count: Option<i64> },
    "reaction.updated" => ReactionUpdated { channel_id: Uuid, message_id: Uuid, reactions: Vec<ReactionDto>, user_id: Uuid, emoji: String, active: bool },
    "channel.read" => ChannelRead { channel_id: Uuid, user_id: Uuid, last_read_seq: i64 },
    "thread.read" => ThreadRead { root_message_id: Uuid, user_id: Uuid, last_read_seq: i64 },
    "channel.revoked" => ChannelRevoked { channel_id: Uuid, user_id: Uuid, #[serde(default, skip_serializing_if = "Option::is_none")] target_user_id: Option<Uuid> },
    "channel.granted" => ChannelGranted { #[serde(default, skip_serializing_if = "Option::is_none")] channel_id: Option<Uuid>, #[serde(default, skip_serializing_if = "Option::is_none")] workspace_id: Option<Uuid>, target_user_id: Uuid, #[serde(default, skip_serializing_if = "Option::is_none")] channel_kind: Option<String>, #[serde(default, skip_serializing_if = "Option::is_none")] notify_level: Option<String> },
    "workspace.revoked" => WorkspaceRevoked { workspace_id: Uuid, target_user_id: Uuid },
    "workspace.updated" => WorkspaceUpdated { workspace_id: Uuid, workspace: WorkspaceDto },
    "channels.sync" => ChannelsSync { workspace_id: Uuid, target_user_id: Uuid },
    "channels.synced" => ChannelsSynced { channels: Vec<Uuid> },
    "presence.update" => PresenceUpdate { workspace_id: Uuid, user_id: Uuid, status: String, last_seen: DateTime<Utc> },
    "user.profile_updated" => UserProfileUpdated {
        #[serde(default, skip_serializing_if = "Option::is_none")] workspace_id: Option<Uuid>, #[serde(default, skip_serializing_if = "Option::is_none")] target_user_id: Option<Uuid>,
        user_id: Uuid, display_name: String, avatar_file_id: Option<Uuid>, title: Option<String>, #[serde(default)] profile_version: i64,
    },
    "session.revoked" => SessionRevoked {
        #[serde(default, skip_serializing_if = "Option::is_none")] target_user_id: Option<Uuid>, #[serde(default, skip_serializing_if = "Option::is_none")] min_token_version: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")] token_hash: Option<String>, #[serde(default, skip_serializing_if = "Option::is_none")] session_id: Option<Uuid>, reason: String,
    },
    "typing" => Typing { channel_id: Uuid, user_id: Uuid, user_name: String },
    "notebook.vault_updated" => NotebookVaultUpdated { target_user_id: Uuid, vault_version: i64 },
    "notebook.folders_updated" => NotebookFoldersUpdated { workspace_id: Uuid, target_user_id: Uuid },
    "notebook.note_upserted" => NotebookNoteUpserted { workspace_id: Uuid, #[serde(default, skip_serializing_if = "Option::is_none")] channel_id: Option<Uuid>, #[serde(default, skip_serializing_if = "Option::is_none")] target_user_id: Option<Uuid>, note_id: Uuid, version: i64, updated_at: DateTime<Utc> },
    "notebook.note_deleted" => NotebookNoteDeleted { workspace_id: Uuid, #[serde(default, skip_serializing_if = "Option::is_none")] channel_id: Option<Uuid>, #[serde(default, skip_serializing_if = "Option::is_none")] target_user_id: Option<Uuid>, note_id: Uuid },
    "support.config_updated" => SupportConfigUpdated { workspace_id: Uuid, enabled: bool, #[serde(default, skip_serializing_if = "Option::is_none")] target_user_id: Option<Uuid> },
    "support.session_upserted" => SupportSessionUpserted { workspace_id: Uuid, session_id: Uuid, status: String, #[serde(default, skip_serializing_if = "Option::is_none")] assignee_id: Option<Uuid>, #[serde(default)] unread_count: i32, #[serde(default, skip_serializing_if = "Option::is_none")] visitor_online: Option<bool>, #[serde(default, skip_serializing_if = "Option::is_none")] current_page: Option<String>, #[serde(default, skip_serializing_if = "Option::is_none")] target_user_id: Option<Uuid> },
    "support.message_created" => SupportMessageCreated { workspace_id: Uuid, session_id: Uuid, message: Box<crate::support::SupportMessageDto>, #[serde(default, skip_serializing_if = "Option::is_none")] target_user_id: Option<Uuid> },
    "issue.upserted" => IssueUpserted { workspace_id: Uuid, #[serde(default, skip_serializing_if = "Option::is_none")] channel_id: Option<Uuid>, issue: Box<crate::issues::IssueDto> },
    "issue.deleted" => IssueDeleted { workspace_id: Uuid, #[serde(default, skip_serializing_if = "Option::is_none")] channel_id: Option<Uuid>, issue_id: Uuid },
    "pong" => Pong,
    "error" => Error { code: String, message: String, #[serde(default, skip_serializing_if = "Option::is_none")] client_msg_id: Option<Uuid> },
}

impl Default for ClientMessagingLimitsDto {
    fn default() -> Self {
        Self {
            max_message_chars: default_max_message_chars(),
            max_draft_chars: default_max_draft_chars(),
            max_attachments_per_msg: default_max_attachments_per_msg(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_config_deserializes_string_and_integer_min_client_protocol() {
        let from_str: ClientConfigResponse = serde_json::from_str(
            r#"{"min_client_protocol":"1.0.0","drain_mode":true,"maintenance_banner":"Upgrading","messaging_limits":{"max_message_chars":60000,"max_draft_chars":50000,"max_attachments_per_msg":12}}"#,
        )
        .expect("deserialize string min_client_protocol");
        assert_eq!(from_str.min_client_protocol, "1.0.0");
        assert!(from_str.drain_mode);
        assert_eq!(from_str.maintenance_banner.as_deref(), Some("Upgrading"));
        assert_eq!(from_str.messaging_limits.max_message_chars, 60_000);
        assert_eq!(from_str.messaging_limits.max_draft_chars, 50_000);
        assert_eq!(from_str.messaging_limits.max_attachments_per_msg, 12);

        let from_int: ClientConfigResponse =
            serde_json::from_str(r#"{"min_client_protocol":2}"#).expect("deserialize int");
        assert_eq!(from_int.min_client_protocol, "2");
        assert_eq!(from_int.messaging_limits.max_message_chars, 40_000);
        assert_eq!(from_int.messaging_limits.max_draft_chars, 40_000);
        assert_eq!(from_int.messaging_limits.max_attachments_per_msg, 10);

        let from_empty: ClientConfigResponse = serde_json::from_str(r#"{}"#).expect("default");
        assert_eq!(from_empty.min_client_protocol, "1.0.0");
        assert_eq!(
            from_empty.messaging_limits,
            ClientMessagingLimitsDto::default()
        );
        assert_eq!(
            ClientConfigResponse::default()
                .messaging_limits
                .max_message_chars,
            40_000
        );
    }

    #[test]
    fn create_channel_request_preserves_v1_wire_compat_and_roundtrips_member_ids() {
        let v1_json = r#"{"name":"design","topic":"UI","kind":"private"}"#;
        let parsed: CreateChannelRequest =
            serde_json::from_str(v1_json).expect("v1 CreateChannelRequest without member_ids");
        assert_eq!(parsed.name, "design");
        assert_eq!(parsed.topic.as_deref(), Some("UI"));
        assert_eq!(parsed.kind.as_deref(), Some("private"));
        assert!(parsed.member_ids.is_empty());

        let reencoded = serde_json::to_string(&parsed).expect("serialize empty member_ids");
        assert!(
            !reencoded.contains("member_ids"),
            "empty member_ids must be omitted for v1 byte compatibility: {reencoded}"
        );

        let u1 = Uuid::new_v4();
        let u2 = Uuid::new_v4();
        let with_members = CreateChannelRequest {
            name: "finance".into(),
            topic: None,
            kind: Some("private".into()),
            member_ids: vec![u1, u2],
        };
        let encoded = serde_json::to_string(&with_members).expect("serialize with member_ids");
        let roundtrip: CreateChannelRequest =
            serde_json::from_str(&encoded).expect("roundtrip member_ids");
        assert_eq!(roundtrip.member_ids, vec![u1, u2]);
    }

    #[test]
    fn ws_server_event_deserializes_unknown_future_types_safely() {
        let ev: WsServerEvent = serde_json::from_str(
            r#"{"type":"future.event.v99","workspace_id":"00000000-0000-0000-0000-000000000001","extra":[1,2,3]}"#,
        )
        .expect("unknown future WS event must not fail deserialization");
        assert_eq!(ev, WsServerEvent::Unknown);
        assert_eq!(ev.event_type(), "unknown");
    }
}
