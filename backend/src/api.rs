use crate::audit;
use crate::auth::{
    RotateSessionOutcome, bearer_token, create_session_for_state, hash_password_for_state,
    list_active_sessions, normalize_email, require_session, require_user, require_ws_session,
    revoke_other_user_sessions, revoke_session_by_refresh_token, revoke_token_with_session,
    revoke_user_session, rotate_refresh_session, session_metadata_from_request, token_sha256,
    validate_password_with_policy, verify_password_for_state,
};
use crate::error::{ApiError, ApiResult};
use crate::models::{
    AcceptInviteDto, AssignCategoryChannelsRequest, AttachmentRequest, AuditLogDto, AuditLogQuery,
    AuthProvidersResponse, AuthResponse, ChangePasswordRequest, ChannelCategoryDto,
    ChannelCategoryQuery, ChannelDirectoryItemDto, ChannelDto, ChannelMemberDto,
    ChannelNotificationPreferenceDto, ChannelNotificationPreferencesQuery,
    CompleteFileUploadRequest, CompleteFileUploadResponse, CreateChannelCategoryRequest,
    CreateChannelRequest, CreateDirectChannelRequest, CreateGuestRequest, CreateScimTokenRequest,
    CreateWebhookRequest, CreateWorkspaceInviteRequest, CreateWorkspaceRequest,
    CreatedGuestResponse, CreatedScimTokenResponse, CreatedWorkspaceInviteDto, DemoLoginRequest,
    DraftDto, DraftQuery, DraftRequest, EditMessageRequest, EmailVerifyRequest,
    FileDownloadUrlResponse, FileDto, FileListQuery, IntegrationTemplateDto, InvitePreviewDto,
    LaterItemDto, LoginRequest, LogoutRequest, MagicLinkPreviewDto, MarkAllThreadsReadRequest,
    MarkAllThreadsReadResponse, MeetingCardDto, MentionDto, MentionQuery, MessageDto,
    MessagePageDto, MessageQuery, OAuthAuthorizeQuery, OAuthCallbackQuery, OAuthExchangeRequest,
    PasswordChangeCodeResponse, PasswordResetRequest, PasswordResetSendRequest,
    PatchChannelRequest, PatchMeRequest, PatchWorkspaceRequest, PinnedMessageDto, PresenceDto,
    PresignFileRequest, PresignFileResponse, PushDeviceDto, ReactionRequest, ReadReceiptDto,
    ReadRequest, RedeemMagicLinkRequest, RefreshTokenRequest, RefreshTokenResponse,
    RegisterCodeSendRequest, RegisterCodeSendResponse, RegisterPushDeviceRequest, RegisterRequest,
    RenameChannelCategoryRequest, ReorderChannelCategoriesRequest, RequestMagicLinkRequest,
    SavedItemDto, ScimTokenDto, SearchQuery, SearchResponse, SendEmailInvitesRequest,
    SendEmailInvitesResponseDto, SendMessageRequest, SetChannelNotificationLevelRequest,
    SsoDiscoverQuery, SsoDiscoverResponse, SsoDomainVerifyResponse, SsoExchangeRequest,
    TestPushDeviceRequest, TestPushDeviceResponse, ThreadReadReceiptDto, ThreadSummaryDto,
    UnregisterPushDeviceRequest, UpdateGuestChannelsRequest, UpdateWorkspaceSsoConfigRequest,
    UploadFileThumbnailResponse, UserDto, UserSessionDto, VapidPublicKeyResponse,
    WebRefreshResponse, WebSessionCookieRequest, WebhookDto, WorkspaceDto, WorkspaceFilterQuery,
    WorkspaceGuestDto, WorkspaceInviteDto, WorkspaceMemberDto, WorkspaceRoleRequest,
    WorkspaceSsoConfigDto, WsClientMessage, WsQuery,
};
use crate::state::AppState;
use crate::{
    billing, bots, categories, db, drafts, ee, email_inboxes, email_tokens, exports, files, guests,
    imports, invites, messages, notebook, oauth, preferences, presence, push, ratelimit, realtime,
    schedules, scim, slash_commands, sso, support, support_widget, webhooks,
};
use axum::body::{Body, Bytes};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, DefaultBodyLimit, Extension, MatchedPath, Path, Query, State};
use axum::http::header::{
    ACCEPT, ACCEPT_RANGES, AUTHORIZATION, CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_LENGTH,
    CONTENT_RANGE, CONTENT_SECURITY_POLICY, CONTENT_TYPE, COOKIE, ETAG, HOST, IF_MODIFIED_SINCE,
    IF_NONE_MATCH, LOCATION, ORIGIN, RANGE, REFERER, REFERRER_POLICY, SET_COOKIE,
};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use futures_util::{SinkExt, StreamExt};
use oarchat_protocol::exports::{
    CreateChannelExportRequest, CreatePersonalExportRequest, CreateSiemTokenRequest,
    CreateWorkspaceExportRequest, CreatedSiemTokenDto, ExportConsentRemindResponse,
    ExportDownloadUrlResponse, ExportJobDto, PersonalExportsResponse, SiemTokenDto,
    WorkspaceExportsResponse,
};
use oarchat_protocol::imports::{
    ImportJobDto, ImportPreviewResponse, ImportReportResponse, PreviewImportRequest,
    StartImportRequest, WorkspaceImportsResponse,
};
use oarchat_protocol::integrations::{
    BotMessageResponse, BotPatchMessageRequest, BotPostMessageRequest, CardActionRequest,
    CardActionResponse, CardResolvedStateDto, ChannelEmailInboxDto,
    CreateCustomSlashCommandRequest, CreateScheduledMessageRequest, CreateWorkspaceBotRequest,
    CreatedCustomSlashCommandDto, CreatedWorkspaceBotDto, CustomSlashCommandDto,
    EmailMessageMetaDto, InvokeSlashCommandRequest, InvokeSlashCommandResponse,
    ScheduledMessageDto, SendEmailReplyRequest, SendEmailReplyResponse,
    SlashResponseCallbackRequest, StructuredCardDto, TestWebhookResponse,
    UpdateChannelEmailInboxRequest, UpdateCustomSlashCommandRequest, UpdateScheduledMessageRequest,
    UpdateWorkspaceBotRequest, WorkspaceBotDto,
};
use oarchat_protocol::notebook::{
    CreateNotebookBlobRequest, CreateNotebookFolderRequest, CreateNotebookNoteRequest,
    NotebookBlobDto, NotebookCardDto, NotebookChannelMemberKeysResponse, NotebookFolderDto,
    NotebookFoldersListResponse, NotebookListQuery, NotebookListResponse, NotebookNoteDto,
    NotebookVaultDto, NotebookVaultResponse, ResetNotebookVaultRequest,
    RotateNotebookPasswordRequest, SetNotebookNoteFolderRequest, SetupNotebookVaultRequest,
    ShareNotebookNoteRequest, UpdateNotebookFolderRequest, UpdateNotebookNoteRequest,
    UpdateNotebookRecoveryRequest,
};
use oarchat_protocol::support::{
    CreateSupportSessionRequest, PublicSupportMessageRequest, PublicSupportPageUpdateRequest,
    SendSupportMessageRequest, SetSupportAgentRequest, SupportAttachmentDto, SupportConfigDto,
    SupportMessageDto, SupportMessagesResponse, SupportSessionDto, SupportSessionsResponse,
    UpdateSupportConfigRequest, UpdateSupportDutyRequest, UpdateSupportSessionRequest,
};
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{RwLock, mpsc, watch};
use uuid::Uuid;

type St = State<AppState>;
type ApiJson<T = Value> = ApiResult<Json<T>>;

macro_rules! priv_items {
    ($($i:item)*) => { $($i)* };
}
macro_rules! jmap {
    ($($k:literal : $v:expr),* $(,)?) => {{
        let mut m = Map::new();
        $(m.insert(($k).to_string(), json!($v));)*
        Value::Object(m)
    }};
}
macro_rules! routes { ($app:ident; $($path:literal => $route:expr),+ $(,)?) => {{ $( $app = $app.route($path, $route); )+ }}; }
macro_rules! audit_log {
    ($st:expr, $h:expr, $ws:expr, $uid:expr, $act:expr, $tt:expr, $tid:expr, $det:expr) => {
        audit::log(
            &$st.db,
            $ws,
            $uid,
            $act,
            $tt,
            ($tid).to_string(),
            $det,
            audit::client_ip($h),
        )
        .await
    };
}
macro_rules! raw_ep {
    ($name:ident ($st:ident, $h:ident $(; $($args:tt)+)?) -> $ret:ty $body:block) => {
        async fn $name(State($st): St, $h: HeaderMap $(, $($args)+)?) -> ApiResult<$ret> $body
    };
}
macro_rules! sess_ep {
    ($name:ident ($st:ident, $sess:ident $(; $($args:tt)+)?) -> $ret:ty $body:block) => {
        async fn $name(State($st): St, headers: HeaderMap $(, $($args)+)?) -> ApiResult<$ret> {
            let $sess = require_session(&headers, &$st).await?;
            $body
        }
    };
    ($name:ident ($st:ident, $sess:ident, $h:ident $(; $($args:tt)+)?) -> $ret:ty $body:block) => {
        async fn $name(State($st): St, $h: HeaderMap $(, $($args)+)?) -> ApiResult<$ret> {
            let $sess = require_session(&$h, &$st).await?;
            $body
        }
    };
}
macro_rules! user_ep {
    ($name:ident ($st:ident, $uid:ident $(; $($args:tt)+)?) -> $ret:ty $body:block) => {
        async fn $name(State($st): St, headers: HeaderMap $(, $($args)+)?) -> ApiResult<$ret> {
            let $uid = require_user(&headers, &$st).await?;
            $body
        }
    };
    ($name:ident ($st:ident, $uid:ident, $h:ident $(; $($args:tt)+)?) -> $ret:ty $body:block) => {
        async fn $name(State($st): St, $h: HeaderMap $(, $($args)+)?) -> ApiResult<$ret> {
            let $uid = require_user(&$h, &$st).await?;
            $body
        }
    };
}

pub fn router(state: AppState) -> Router {
    let metrics_state = state.clone();
    let cors_state = state.clone();
    let allow_local_waffo_webhook = !state.is_deployed_env();
    let mut app = Router::new();
    routes! { app;
        "/" => get(landing), "/assets/app/{*path}" => get(serve_web_client_asset),
        "/invite" => get(landing), "/invite/" => get(landing),
        "/verify" => get(landing), "/verify/" => get(landing),
        "/reset" => get(landing), "/reset/" => get(landing),
        "/oauth" => get(landing), "/oauth/" => get(landing),
        "/robots.txt" => get(serve_robots_txt),
        "/healthz" => get(health), "/readyz" => get(ready), "/metrics" => get(metrics_endpoint),
        "/v1/client-config" => get(client_config), "/v1/auth/providers" => get(auth_providers),
        "/v1/auth/oauth/{provider}/authorize" => get(oauth_authorize), "/v1/auth/oauth/{provider}/exchange" => post(oauth_exchange),
        "/v1/auth/oauth/{provider}/callback" => get(oauth_callback), "/v1/auth/register/code" => post(send_register_code),
        "/v1/auth/register" => post(register), "/v1/auth/login" => post(login), "/v1/auth/demo" => post(demo_login), "/v1/auth/refresh" => post(refresh_session),
        "/v1/auth/web-session" => post(establish_web_session_cookie), "/v1/auth/web-refresh" => post(refresh_web_session_cookie),
        "/v1/auth/web-logout" => post(logout_web_session_cookie), "/v1/auth/logout" => post(logout),
        "/v1/auth/password/reset/send" => post(send_password_reset), "/v1/auth/password/reset" => post(reset_password),
        "/v1/auth/email/verify/send" => post(send_email_verification), "/v1/auth/email/verify" => post(verify_email),
        "/v1/me" => get(me).patch(update_me), "/v1/me/password/code" => post(send_password_change_code), "/v1/me/password" => post(change_password),
        "/v1/me/sessions" => get(list_my_sessions), "/v1/me/sessions/revoke-others" => post(revoke_my_other_sessions),
        "/v1/me/sessions/{session_id}" => delete(revoke_my_session), "/v1/me/preferences" => get(get_preferences).patch(patch_preferences),
        "/v1/me/channel_notification_preferences" => get(channel_notification_preferences),
        "/v1/push/vapid-public-key" => get(get_vapid_public_key),
        "/v1/me/push_devices" => get(list_my_push_devices).put(register_push_device), "/v1/me/push_devices/unregister" => post(unregister_push_device),
        "/v1/me/push_devices/test" => post(test_my_push_device),
        "/v1/channels/{channel_id}/notification_preference" => put(set_channel_notification_level),
        "/v1/workspaces" => get(workspaces).post(create_workspace), "/v1/workspaces/{workspace_id}" => patch(update_workspace),
        "/v1/workspaces/{workspace_id}/channels" => get(channels).post(create_channel),
        "/v1/workspaces/{workspace_id}/channels/directory" => get(channel_directory),
        "/v1/workspaces/{workspace_id}/members" => get(workspace_members),
        "/v1/workspaces/{workspace_id}/members/{user_id}" => post(add_workspace_member).patch(change_workspace_role).delete(remove_workspace_member),
        "/v1/workspaces/{workspace_id}/members/{user_id}/deactivate" => post(deactivate_workspace_member),
        "/v1/workspaces/{workspace_id}/members/{user_id}/reactivate" => post(reactivate_workspace_member),
        "/v1/workspaces/{workspace_id}/members/{user_id}/role" => put(change_workspace_role).patch(change_workspace_role),
        "/v1/workspaces/{workspace_id}/invites" => get(list_workspace_invites).post(create_workspace_invite),
        "/v1/workspaces/{workspace_id}/invites/email" => post(send_workspace_email_invites),
        "/v1/workspaces/{workspace_id}/invites/{invite_id}" => delete(revoke_workspace_invite),
        "/v1/workspaces/{workspace_id}/invites/{invite_id}/reset" => post(reset_workspace_invite),
        "/v1/workspaces/{workspace_id}/invites/{invite_id}/resend" => post(resend_workspace_email_invite),
        "/v1/invites/{code}/preview" => get(preview_workspace_invite), "/v1/invites/{code}/accept" => post(accept_workspace_invite),
        "/invite/{code}" => get(invite_landing_page), "/v1/workspaces/{workspace_id}/billing" => get(workspace_billing),
        "/v1/workspaces/{workspace_id}/billing/checkout" => post(create_billing_checkout),
        "/v1/workspaces/{workspace_id}/billing/portal" => post(create_billing_portal),
        "/v1/billing/webhooks/waffo" => post(receive_waffo_webhook),
        "/v1/audit_logs" => get(audit_logs), "/v1/audit_logs/export" => get(export_audit_logs),
        "/v1/workspaces/{workspace_id}/exports" => get(list_workspace_exports).post(create_workspace_export),
        "/v1/workspaces/{workspace_id}/exports/remind-consent" => post(remind_export_consent),
        "/v1/workspaces/{workspace_id}/siem-tokens" => get(list_siem_tokens).post(create_siem_token),
        "/v1/workspaces/{workspace_id}/siem-tokens/{token_id}" => delete(revoke_siem_token),
        "/v1/workspaces/{workspace_id}/audit_logs/stream" => get(stream_siem_audit_logs),
        "/v1/channels/{channel_id}/export" => post(create_channel_export),
        "/v1/me/exports" => get(list_personal_exports).post(create_personal_export),
        "/v1/exports/{job_id}" => get(get_export_job),
        "/v1/exports/{job_id}/download-url" => get(get_export_download_url),
        "/v1/exports/{job_id}/download" => get(download_export_file),
        "/v1/exports/{job_id}/cancel" => post(cancel_export_job),
        "/v1/workspaces/{workspace_id}/imports" => get(list_workspace_imports),
        "/v1/workspaces/{workspace_id}/imports/upload" => post(upload_workspace_import).layer(DefaultBodyLimit::disable()),
        "/v1/imports/{job_id}" => get(get_import_job),
        "/v1/imports/{job_id}/preview" => post(repreview_import_job),
        "/v1/imports/{job_id}/start" => post(start_import_job),
        "/v1/imports/{job_id}/report" => get(get_import_report),
        "/v1/imports/{job_id}/cancel" => post(cancel_import_job),
        "/v1/imports/{job_id}/rollback" => post(rollback_import_job),
        "/v1/workspaces/{workspace_id}/presence" => get(workspace_presence),
        "/v1/channel_categories" => get(channel_categories).post(create_channel_category),
        "/v1/channel_categories/reorder" => put(reorder_channel_categories),
        "/v1/channel_categories/{category_id}" => put(rename_channel_category).delete(delete_channel_category),
        "/v1/channel_categories/{category_id}/channels" => put(assign_channel_category),
        "/v1/channels/{channel_id}/messages" => get(messages).post(send_message_rest).layer(DefaultBodyLimit::max(512 * 1024)),
        "/v1/channels/{channel_id}" => patch(update_channel).delete(delete_channel),
        "/v1/channels/{channel_id}/join" => post(join_channel), "/v1/channels/{channel_id}/leave" => post(leave_channel),
        "/v1/channels/{channel_id}/hide" => post(hide_direct_channel),
        "/v1/channels/{channel_id}/clear-history" => post(clear_channel_history),
        "/v1/channels/{channel_id}/webhooks" => get(list_channel_webhooks).post(create_channel_webhook),
        "/v1/webhooks/{webhook_id}" => delete(revoke_channel_webhook),
        "/v1/webhooks/{webhook_id}/test" => post(test_channel_webhook),
        "/hooks/{token}" => post(receive_incoming_webhook).layer(DefaultBodyLimit::max(512 * 1024)), "/v1/hooks/{token}" => post(receive_incoming_webhook).layer(DefaultBodyLimit::max(512 * 1024)),
        // V1.0-V1.2 Integrations & Automation: Bots, Email-to-Channel, Schedules, Card Actions, Custom Slash Commands
        "/v1/workspaces/{workspace_id}/bots" => get(list_workspace_bots).post(create_workspace_bot),
        "/v1/workspaces/{workspace_id}/bots/{bot_id}" => patch(update_workspace_bot).delete(revoke_workspace_bot),
        "/v1/workspaces/{workspace_id}/bots/{bot_id}/rotate-token" => post(rotate_workspace_bot_token),
        "/v1/bot/messages" => post(bot_post_message).layer(DefaultBodyLimit::max(512 * 1024)),
        "/v1/bot/messages/{message_id}" => patch(bot_patch_message).delete(bot_delete_message).layer(DefaultBodyLimit::max(512 * 1024)),
        "/v1/bot/files" => post(bot_upload_file).layer(DefaultBodyLimit::disable()),
        "/v1/channels/{channel_id}/email-inbox" => get(get_channel_email_inbox).put(update_channel_email_inbox),
        "/v1/channels/{channel_id}/email-inbox/rotate" => post(rotate_channel_email_inbox),
        "/v1/inbound/email/{provider}" => post(receive_inbound_email).layer(DefaultBodyLimit::max(25 * 1024 * 1024)),
        "/v1/channels/{channel_id}/email-reply" => post(send_channel_email_reply).layer(DefaultBodyLimit::max(512 * 1024)),
        "/v1/workspaces/{workspace_id}/scheduled-messages" => get(list_workspace_scheduled_messages),
        "/v1/channels/{channel_id}/scheduled-messages" => post(create_channel_scheduled_message).layer(DefaultBodyLimit::max(512 * 1024)),
        "/v1/scheduled-messages/{schedule_id}" => patch(update_scheduled_message).delete(delete_scheduled_message).layer(DefaultBodyLimit::max(512 * 1024)),
        "/v1/scheduled-messages/{schedule_id}/send-now" => post(send_scheduled_message_now),
        "/v1/messages/{message_id}/card-action" => post(invoke_message_card_action),
        "/v1/workspaces/{workspace_id}/slash-commands" => get(list_workspace_slash_commands).post(create_workspace_slash_command),
        "/v1/workspaces/{workspace_id}/slash-commands/{command_id}" => patch(update_workspace_slash_command).delete(delete_workspace_slash_command),
        "/v1/workspaces/{workspace_id}/slash-commands/{command_id}/rotate-secret" => post(rotate_workspace_slash_command_secret),
        "/v1/channels/{channel_id}/slash-commands/invoke" => post(invoke_channel_slash_command),
        "/v1/slash-responses/{token}" => post(receive_slash_response_callback),
        "/v1/channels/direct" => post(create_direct_channel),
        "/v1/messages/{message_id}" => get(get_message).patch(edit_message).delete(delete_message).layer(DefaultBodyLimit::max(512 * 1024)),
        "/v1/messages/{message_id}/reactions" => post(toggle_reaction),
        "/v1/messages/{message_id}/later" => post(save_later).delete(remove_later), "/v1/later" => get(later),
        "/v1/messages/{message_id}/pin" => post(pin_message).delete(unpin_message), "/v1/channels/{channel_id}/pinned" => get(pinned_messages),
        "/v1/messages/{message_id}/save" => post(save_message).delete(unsave_message), "/v1/saved" => get(saved_messages),
        "/v1/messages/{message_id}/replies" => get(list_replies).post(send_reply).layer(DefaultBodyLimit::max(512 * 1024)),
        "/v1/messages/{message_id}/follow" => put(follow_thread).delete(unfollow_thread),
        "/v1/channels/{channel_id}/read" => put(mark_read),
        "/v1/channels/{channel_id}/draft" => put(save_draft).delete(remove_draft).layer(DefaultBodyLimit::max(512 * 1024)), "/v1/drafts" => get(list_drafts),
        "/v1/channels/{channel_id}/members" => get(channel_members),
        "/v1/channels/{channel_id}/members/{user_id}" => post(add_channel_member).delete(remove_channel_member),
        "/v1/mentions" => get(mentions), "/v1/threads" => get(threads),
        "/v1/threads/read_all" => post(mark_all_threads_read), "/v1/threads/{root_message_id}/read" => put(mark_thread_read),
        "/v1/files" => get(workspace_files), "/v1/files/presign" => post(presign_file),
        "/v1/files/{file_id}/complete" => post(complete_file_upload),
        "/v1/files/{file_id}/content" => put(upload_file).layer(DefaultBodyLimit::disable()),
        "/v1/files/{file_id}" => get(download_file).delete(delete_file),
        "/v1/files/{file_id}/download-url" => get(get_file_download_url),
        "/v1/files/{file_id}/thumbnail" => get(download_thumbnail).put(upload_file_thumbnail).layer(DefaultBodyLimit::max(files::MAX_UPLOADED_THUMBNAIL_BYTES)),
        // E2EE Notebook (Zero-Knowledge Vault, Notes, Channel Member Keys, Encrypted Blobs)
        "/v1/me/notebook/vault" => get(get_notebook_vault).put(setup_notebook_vault),
        "/v1/me/notebook/vault/password" => patch(rotate_notebook_vault_password),
        "/v1/me/notebook/vault/recovery" => put(update_notebook_vault_recovery),
        "/v1/me/notebook/vault/reset" => post(reset_notebook_vault),
        "/v1/channels/{channel_id}/notebook/member-keys" => get(list_channel_notebook_member_keys),
        "/v1/workspaces/{workspace_id}/notebooks" => get(list_workspace_notebooks).post(create_notebook_note).layer(DefaultBodyLimit::max(3 * 1024 * 1024)),
        "/v1/workspaces/{workspace_id}/notebooks/folders" => get(list_workspace_notebook_folders).post(create_notebook_folder),
        "/v1/notebooks/folders/{folder_id}" => patch(update_notebook_folder).delete(delete_notebook_folder),
        "/v1/notebooks/{note_id}/folder" => put(set_notebook_note_folder),
        "/v1/notebooks/{note_id}" => patch(update_notebook_note).delete(delete_notebook_note_forever).layer(DefaultBodyLimit::max(3 * 1024 * 1024)),
        "/v1/notebooks/{note_id}/share" => post(share_notebook_note).layer(DefaultBodyLimit::max(3 * 1024 * 1024)),
        "/v1/notebooks/{note_id}/trash" => post(trash_notebook_note),
        "/v1/notebooks/{note_id}/restore" => post(restore_notebook_note),
        "/v1/notebooks/{note_id}/blobs" => post(create_notebook_blob),
        "/v1/notebooks/blobs/{blob_id}" => delete(delete_notebook_blob),
        "/v1/notebooks/blobs/{blob_id}/content" => put(upload_notebook_blob).get(download_notebook_blob).layer(DefaultBodyLimit::disable()),
        "/v1/links/unfurl" => get(unfurl_link), "/v1/links/image" => get(proxy_link_image),
        "/v1/search" => get(search), "/v1/ws" => get(ws_handler),
        // Wave 4 (#15 External Guests & Magic Link)
        "/v1/workspaces/{workspace_id}/guests" => get(list_workspace_guests).post(create_workspace_guest),
        "/v1/workspaces/{workspace_id}/guests/{user_id}/channels" => patch(update_workspace_guest_channels),
        "/v1/workspaces/{workspace_id}/guests/{user_id}" => delete(revoke_workspace_guest),
        "/v1/auth/magic-link/preview" => post(preview_guest_magic_link),
        "/v1/auth/magic-link/redeem" => post(redeem_guest_magic_link),
        "/v1/auth/magic-link/request" => post(request_guest_magic_link),
        "/magic-link" => get(magic_link_landing_page),
        "/magic-link/" => get(magic_link_landing_page),
        "/sso" => get(sso_landing_page),
        "/sso/" => get(sso_landing_page),
        // Wave 4 (#17 Official One-Click Integrations)
        "/v1/workspaces/{workspace_id}/integrations/templates" => get(list_integration_templates),
        // Wave 4 (#18 Enterprise OIDC / SAML 2.0 SSO & White-Label Login)
        "/v1/workspaces/{workspace_id}/sso" => get(get_workspace_sso).put(update_workspace_sso),
        "/v1/workspaces/{workspace_id}/sso/verify-domains" => post(verify_workspace_sso_domains),
        "/v1/auth/sso/discover" => get(discover_workspace_sso),
        "/v1/auth/sso/exchange" => post(sso_exchange),
        "/v1/auth/sso/{workspace_slug}/oidc/authorize" => get(sso_oidc_authorize),
        "/v1/auth/sso/{workspace_slug}/oidc/callback" => get(sso_oidc_callback),
        "/v1/auth/sso/{workspace_slug}/saml/metadata.xml" => get(sso_saml_metadata),
        "/v1/auth/sso/{workspace_slug}/saml/login" => get(sso_saml_login),
        "/v1/auth/sso/{workspace_slug}/saml/acs" => post(sso_saml_acs),
        // Wave 4 (#18 SCIM 2.0 Provisioning & Offboarding Kill-Switch)
        "/v1/workspaces/{workspace_id}/scim/tokens" => get(list_workspace_scim_tokens).post(create_workspace_scim_token),
        "/v1/workspaces/{workspace_id}/scim/tokens/{token_id}" => delete(revoke_workspace_scim_token),
        "/scim/v2/ServiceProviderConfig" => get(scim_service_provider_config),
        "/scim/v2/Schemas" => get(scim_schemas),
        "/scim/v2/Users" => get(scim_list_users).post(scim_create_user),
        "/scim/v2/Users/{user_id}" => get(scim_get_user).put(scim_replace_user).patch(scim_patch_user).delete(scim_delete_user),
        "/scim/v2/Groups" => get(scim_list_groups).post(scim_create_group),
        "/scim/v2/Groups/{group_id}" => get(scim_get_group).patch(scim_patch_group).delete(scim_delete_group),
        // Live Support (workspace agent & admin APIs)
        "/v1/workspaces/{workspace_id}/support/config" => get(get_workspace_support_config_ep).put(update_workspace_support_config_ep),
        "/v1/workspaces/{workspace_id}/support/agents/{user_id}" => put(set_workspace_support_agent_ep),
        "/v1/workspaces/{workspace_id}/support/duty" => patch(update_workspace_support_duty_ep),
        "/v1/workspaces/{workspace_id}/support/sessions" => get(list_workspace_support_sessions_ep),
        "/v1/workspaces/{workspace_id}/support/sessions/{session_id}" => patch(update_workspace_support_session_ep).delete(delete_workspace_support_session_ep),
        "/v1/workspaces/{workspace_id}/support/sessions/{session_id}/messages" => get(get_workspace_support_messages_ep).post(send_workspace_support_message_ep),
        // OarChat Pulse Native Web Analytics (Strict 4-Role RBAC; Guests blocked with 403)
        "/v1/workspaces/{workspace_id}/analytics/sites" => get(crate::analytics::api::list_workspace_sites).post(crate::analytics::api::create_workspace_site),
        "/v1/workspaces/{workspace_id}/analytics/ranking" => get(crate::analytics::api::get_workspace_multisite_ranking),
        "/v1/workspaces/{workspace_id}/analytics/tokens" => get(crate::analytics::api::list_workspace_api_tokens).post(crate::analytics::api::create_workspace_api_token),
        "/v1/workspaces/{workspace_id}/analytics/tokens/{token_id}" => delete(crate::analytics::api::revoke_workspace_api_token),
        "/v1/analytics/sites/{site_id}" => patch(crate::analytics::api::update_site).delete(crate::analytics::api::delete_site),
        "/v1/analytics/sites/{site_id}/settings" => get(crate::analytics::api::get_site_settings),
        "/v1/analytics/sites/{site_id}/rotate-proxy-secret" => post(crate::analytics::api::rotate_proxy_secret),
        "/v1/analytics/sites/{site_id}/public-share" => put(crate::analytics::api::update_public_share),
        "/v1/analytics/sites/{site_id}/overview" => get(crate::analytics::api::get_site_overview),
        "/v1/analytics/sites/{site_id}/breakdown" => get(crate::analytics::api::get_site_breakdown),
        "/v1/analytics/sites/{site_id}/quality" => get(crate::analytics::api::get_site_quality),
        "/v1/analytics/sites/{site_id}/adguard" => get(crate::analytics::api::get_site_adguard),
        "/v1/analytics/sites/{site_id}/vitals" => get(crate::analytics::api::get_site_vitals),
        "/v1/analytics/sites/{site_id}/visitors" => get(crate::analytics::api::get_site_visitors),
        "/v1/analytics/sites/{site_id}/visitors/{visitor_id}" => get(crate::analytics::api::get_site_visitor_detail),
        "/v1/analytics/sites/{site_id}/funnels" => get(crate::analytics::api::list_site_funnels).post(crate::analytics::api::create_site_funnel),
        "/v1/analytics/sites/{site_id}/funnels/evaluate" => post(crate::analytics::api::evaluate_site_funnel),
        "/v1/analytics/sites/{site_id}/funnels/{funnel_id}" => delete(crate::analytics::api::delete_site_funnel),
        "/v1/analytics/sites/{site_id}/blocklist" => get(crate::analytics::api::list_site_blocklist).post(crate::analytics::api::add_site_blocklist_entry),
        "/v1/analytics/sites/{site_id}/blocklist/{entry_id}" => delete(crate::analytics::api::remove_site_blocklist_entry),
        "/v1/analytics/sites/{site_id}/self-check" => get(crate::analytics::api::get_site_self_check),
        "/v1/analytics/sites/{site_id}/share-card" => post(crate::analytics::api::share_analytics_card_to_channel),
        // OarChat Beacon Server Monitoring (Strict 4-Role RBAC; Guests blocked with 403; Outbound Agent Ingest)
        "/v1/workspaces/{workspace_id}/monitor/overview" => get(crate::monitor::api::get_fleet_overview),
        "/v1/workspaces/{workspace_id}/monitor/nodes" => post(crate::monitor::api::create_node),
        "/v1/workspaces/{workspace_id}/monitor/alerts" => get(crate::monitor::api::list_alerts),
        "/v1/workspaces/{workspace_id}/monitor/incidents/ack-all" => post(crate::monitor::api::ack_all_incidents),
        "/v1/workspaces/{workspace_id}/monitor/rules" => post(crate::monitor::api::create_alert_rule),
        "/v1/workspaces/{workspace_id}/monitor/share-card" => post(crate::monitor::api::share_monitor_card_to_channel),
        "/v1/monitor/nodes/{node_id}" => get(crate::monitor::api::get_node_detail).patch(crate::monitor::api::update_node).delete(crate::monitor::api::delete_node),
        "/v1/monitor/nodes/{node_id}/rotate-token" => post(crate::monitor::api::rotate_node_token),
        "/v1/monitor/nodes/{node_id}/probes" => post(crate::monitor::api::create_probe),
        "/v1/monitor/probes/{probe_id}" => delete(crate::monitor::api::delete_probe),
        "/v1/monitor/rules/{rule_id}" => patch(crate::monitor::api::update_alert_rule).delete(crate::monitor::api::delete_alert_rule),
        "/v1/monitor/incidents/{incident_id}/action" => post(crate::monitor::api::act_on_incident),
        "/v1/monitor/ingest" => post(crate::monitor::api::ingest_agent_telemetry),
        "/v1/monitor/install.sh" => get(crate::monitor::api::get_agent_install_script),
        // OarChat Issues (Linear-style Issue Tracking, Triage, Cycles & Projects; 4-Role RBAC)
        "/v1/workspaces/{workspace_id}/issues" => get(crate::issues::list_workspace_issues).post(crate::issues::create_issue),
        "/v1/workspaces/{workspace_id}/issues/batch" => post(crate::issues::batch_update_issues),
        "/v1/workspaces/{workspace_id}/issues/batch-delete" => post(crate::issues::batch_delete_issues),
        "/v1/workspaces/{workspace_id}/issue-projects" => post(crate::issues::create_project),
        "/v1/issue-projects/{project_id}" => patch(crate::issues::update_project).delete(crate::issues::delete_project),
        "/v1/workspaces/{workspace_id}/issue-cycles" => post(crate::issues::create_cycle),
        "/v1/workspaces/{workspace_id}/issue-labels" => get(crate::issues::list_labels).post(crate::issues::create_label),
        "/v1/issue-labels/{label_id}" => patch(crate::issues::update_label).delete(crate::issues::delete_label),
        "/v1/workspaces/{workspace_id}/issue-webhooks" => get(crate::issues::list_git_webhooks).post(crate::issues::create_git_webhook),
        "/v1/workspaces/{workspace_id}/issue-webhooks/{webhook_id}" => delete(crate::issues::revoke_git_webhook),
        "/v1/workspaces/{workspace_id}/issues/git-config" => get(crate::issues::get_git_branch_config).patch(crate::issues::update_git_branch_config),
        "/v1/issues/{issue_id}" => get(crate::issues::get_issue).patch(crate::issues::update_issue).delete(crate::issues::delete_issue),
        "/v1/issues/{issue_id}/triage" => post(crate::issues::decide_triage),
        "/v1/issues/{issue_id}/subtasks" => post(crate::issues::create_subtask),
        "/v1/issues/subtasks/{subtask_id}" => patch(crate::issues::update_subtask).delete(crate::issues::delete_subtask),
        "/v1/issues/{issue_id}/comments" => post(crate::issues::create_comment),
        "/v1/issues/{issue_id}/comments/{activity_id}" => delete(crate::issues::delete_comment),
        "/v1/issues/git-webhook/{token}" => post(crate::issues::ingest_git_webhook),
    }
    app = app.route(
        "/v1/workspaces/{workspace_id}/support/sessions/{session_id}/attachments",
        post(upload_workspace_support_attachment_ep).layer(DefaultBodyLimit::disable()),
    );
    if allow_local_waffo_webhook {
        app = app.route(
            "/v1/billing/webhooks/waffo-local",
            post(receive_waffo_local_webhook),
        );
    }
    let pulse_state = state.clone();
    let share_state = state.clone();
    let host_guard_state = state.clone();
    let authed_router = app.layer(build_cors_layer(cors_state));

    // Public Live Support widget endpoints sit outside the static `CORS_ALLOWED_ORIGINS` layer
    // and enforce dynamic per-workspace `allowed_domains` origin validation + rate limiting.
    let public_support_router = Router::new()
        .route("/widget.js", get(support_widget_loader_js_ep))
        .route("/support-widget/frame", get(support_widget_frame_html_ep))
        .route("/support-widget/frame.js", get(support_widget_frame_js_ep))
        .route(
            "/v1/support/widget/config",
            get(public_support_widget_config_ep).options(public_support_config_preflight_ep),
        )
        .route(
            "/v1/support/sessions",
            post(public_create_support_session_ep).options(public_support_sessions_preflight_ep),
        )
        .route(
            "/v1/support/sessions/{session_id}/messages",
            get(public_list_support_messages_ep)
                .post(public_send_support_message_ep)
                .options(public_support_session_preflight_ep),
        )
        .route(
            "/v1/support/sessions/{session_id}/page",
            post(public_update_support_page_ep).options(public_support_session_preflight_ep),
        )
        .route(
            "/v1/support/sessions/{session_id}/attachments",
            post(public_upload_support_attachment_ep)
                .options(public_support_session_preflight_ep)
                .layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/v1/support/sessions/{session_id}/attachments/{att_id}",
            get(download_support_attachment_ep).options(public_support_session_att_preflight_ep),
        )
        .route("/v1/support/ws", get(public_support_ws_ep));

    // Merge `authed_router` onto `public_support_router` so unmatched routes retain
    // `authed_router`'s CORS-wrapped 404 fallback, guard both against `ANALYTICS_PUBLIC_HOST`,
    // and keep IM's 256KB body limit scoped away from Pulse's own 64KB ingest limit.
    let im_router = public_support_router
        .merge(authed_router)
        .layer(DefaultBodyLimit::max(256 * 1024))
        .layer(axum::middleware::from_fn_with_state(
            host_guard_state,
            reject_public_share_host_on_im,
        ))
        .with_state(state);

    // Mount Pulse public ingest (`/_pulse/*`) and Host-isolated public share (`/p/*`)
    // OUTSIDE IM's `build_cors_layer` and 256KB body limit so external websites work on
    // single-port PaaS without weakening IM's credentialed CORS policy (P0-2 & P1-6),
    // while sharing global IP blacklist, forwarded-header sanitization, metrics, and tracing (Item #28).
    Router::new()
        .merge(crate::analytics::ingest::single_port_pulse_router(
            pulse_state,
        ))
        .merge(crate::analytics::public_share::public_share_router(
            share_state,
        ))
        .merge(im_router)
        .layer(axum::middleware::from_fn_with_state(
            metrics_state.clone(),
            enforce_global_ip_blacklist,
        ))
        .layer(axum::middleware::from_fn_with_state(
            metrics_state.clone(),
            strip_untrusted_forwarded_headers,
        ))
        .layer(axum::middleware::from_fn_with_state(
            metrics_state,
            http_metrics,
        ))
        .layer(tower_http::trace::TraceLayer::new_for_http())
}

/// Rejects any IM route request whose `Host` header OR HTTP/2 `:authority` / absolute URI host
/// matches `ANALYTICS_PUBLIC_HOST` so auth/session cookies (e.g. `oarchat_web_rt`) can NEVER be
/// issued on the isolated public analytics share origin (High #8 & Round-2 Medium #9).
async fn reject_public_share_host_on_im(
    State(state): St,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if let Some(pub_host) = state.analytics.config.public_share_host.as_deref() {
        let pub_bare = pub_host.trim_matches(['[', ']']);
        let matches_pub =
            |h: &str| !h.is_empty() && (h == pub_host || h.trim_matches(['[', ']']) == pub_bare);
        let header_host = req
            .headers()
            .get(axum::http::header::HOST)
            .and_then(|v| v.to_str().ok())
            .and_then(crate::analytics::config::normalize_authority_host);
        let uri_host = req
            .uri()
            .host()
            .map(crate::net_guard::normalize_host)
            .or_else(|| {
                req.uri()
                    .authority()
                    .map(|a| crate::net_guard::normalize_host(a.host()))
            });
        if header_host.as_deref().is_some_and(matches_pub)
            || uri_host.as_deref().is_some_and(matches_pub)
        {
            return (
                StatusCode::MISDIRECTED_REQUEST,
                "IM routes are not served on ANALYTICS_PUBLIC_HOST",
            )
                .into_response();
        }
    }
    next.run(req).await
}

fn parse_strict_origin_key(raw: &str) -> Option<(String, String, u16)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("null") {
        return None;
    }
    let parsed = reqwest::Url::parse(trimmed).ok()?;
    let scheme = parsed.scheme();
    if !matches!(scheme, "http" | "https") {
        return None;
    }
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || !matches!(parsed.path(), "" | "/")
    {
        return None;
    }
    let host = crate::net_guard::normalize_host(parsed.host_str()?);
    if host.is_empty() {
        return None;
    }
    let port = parsed.port_or_known_default()?;
    Some((scheme.to_ascii_lowercase(), host, port))
}

fn extract_url_origin_key(raw: &str) -> Option<(String, String, u16)> {
    let parsed = reqwest::Url::parse(raw.trim()).ok()?;
    let scheme = parsed.scheme();
    if !matches!(scheme, "http" | "https") {
        return None;
    }
    let host = crate::net_guard::normalize_host(parsed.host_str()?);
    if host.is_empty() {
        return None;
    }
    let port = parsed.port_or_known_default()?;
    Some((scheme.to_ascii_lowercase(), host, port))
}

fn is_loopback_origin_host(host: &str) -> bool {
    let unbracketed = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    unbracketed.eq_ignore_ascii_case("localhost")
        || unbracketed
            .parse::<std::net::IpAddr>()
            .is_ok_and(crate::net_guard::is_loopback_ip)
}

fn is_allowed_cors_origin(
    state: &AppState,
    extra_origins: &[(String, String, u16)],
    extra_hosts: &[String],
    origin_raw: &str,
) -> bool {
    let Some((scheme, host, port)) = parse_strict_origin_key(origin_raw) else {
        return false;
    };
    let deployed = state.is_deployed_env();
    if deployed && scheme != "https" {
        return false;
    }
    if extra_origins
        .iter()
        .any(|(s, h, p)| s == &scheme && h == &host && *p == port)
    {
        return true;
    }
    let snap = state.runtime.load();
    // X-63d3bfd4f0: Treat non-empty dynamic release URLs as replacing startup URLs so a
    // retired startup origin is never left trusted for credentialed CORS after migration.
    let effective_app = if snap.release.app_base_url.trim().is_empty() {
        state.app_base_url.as_str()
    } else {
        snap.release.app_base_url.as_str()
    };
    let effective_api = if snap.release.public_api_base_url.trim().is_empty() {
        state.public_api_base_url.as_str()
    } else {
        snap.release.public_api_base_url.as_str()
    };
    let configured_urls = [effective_app, effective_api];
    for candidate in configured_urls {
        if let Some((s, h, p)) = extract_url_origin_key(candidate)
            && s == scheme
            && h == host
            && p == port
        {
            return true;
        }
    }
    if extra_hosts.iter().any(|h| h == &host) && (!deployed || (scheme == "https" && port == 443)) {
        return true;
    }
    !deployed && is_loopback_origin_host(&host)
}

fn format_canonical_origin(scheme: &str, host: &str, port: u16) -> String {
    let default_port = if scheme == "https" { 443 } else { 80 };
    let host_part = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_string()
    };
    if port == default_port {
        format!("{scheme}://{host_part}")
    } else {
        format!("{scheme}://{host_part}:{port}")
    }
}

fn env_cors_allowlists() -> (Vec<(String, String, u16)>, Vec<String>) {
    let extra_origins = std::env::var("CORS_ALLOWED_ORIGINS")
        .unwrap_or_default()
        .split(',')
        .filter_map(parse_strict_origin_key)
        .collect();
    let extra_hosts = std::env::var("ALLOWED_APP_BASE_HOSTS")
        .unwrap_or_default()
        .split(',')
        .map(crate::net_guard::normalize_host)
        .filter(|h| !h.is_empty())
        .collect();
    (extra_origins, extra_hosts)
}

fn env_web_return_origins() -> Vec<(String, String, u16)> {
    std::env::var("WEB_RETURN_ORIGINS")
        .unwrap_or_default()
        .split(',')
        .filter_map(parse_strict_origin_key)
        .collect()
}

/// Strictly validates whether `origin_raw` is an allowed Web Client App return origin for
/// OAuth/SSO callback redirects. Intentionally separate from `is_allowed_cors_origin`:
/// never treats pure API domains (`public_api_base_url`) or marketing/docs CORS domains
/// (`CORS_ALLOWED_ORIGINS` / `ALLOWED_APP_BASE_HOSTS`) as valid Web App return origins
/// unless they match the configured Web App origin (`app_base_url`) or `WEB_RETURN_ORIGINS`.
fn is_allowed_web_return_origin(
    state: &AppState,
    extra_web_origins: &[(String, String, u16)],
    origin_raw: &str,
) -> bool {
    let Some((scheme, host, port)) = parse_strict_origin_key(origin_raw) else {
        return false;
    };
    let deployed = state.is_deployed_env();
    if deployed && scheme != "https" {
        return false;
    }
    if extra_web_origins
        .iter()
        .any(|(s, h, p)| s == &scheme && h == &host && *p == port)
    {
        return true;
    }
    let snap = state.runtime.load();
    // X-63d3bfd4f0: When a dynamic release app_base_url is configured, it supersedes the
    // startup app_base_url so retired origins cannot receive OAuth/SSO login handoffs.
    let effective_app = if snap.release.app_base_url.trim().is_empty() {
        state.app_base_url.as_str()
    } else {
        snap.release.app_base_url.as_str()
    };
    if let Some((s, h, p)) = extract_url_origin_key(effective_app)
        && s == scheme
        && h == host
        && p == port
    {
        return true;
    }
    !deployed && is_loopback_origin_host(&host)
}

fn resolve_trusted_web_return_origin_with_extra(
    state: &AppState,
    headers: &HeaderMap,
    query_return_origin: Option<&str>,
    extra_web_origins: &[(String, String, u16)],
) -> Option<String> {
    let check_strict = |raw: &str| -> Option<String> {
        let (scheme, host, port) = parse_strict_origin_key(raw)?;
        let canonical = format_canonical_origin(&scheme, &host, port);
        is_allowed_web_return_origin(state, extra_web_origins, &canonical).then_some(canonical)
    };
    let check_url = |raw: &str| -> Option<String> {
        let (scheme, host, port) = extract_url_origin_key(raw)?;
        let canonical = format_canonical_origin(&scheme, &host, port);
        is_allowed_web_return_origin(state, extra_web_origins, &canonical).then_some(canonical)
    };
    if let Some(raw) = query_return_origin.map(str::trim).filter(|s| !s.is_empty()) {
        return check_strict(raw);
    }
    if let Some(origin) = headers.get(ORIGIN).and_then(|v| v.to_str().ok()) {
        return check_strict(origin);
    }
    if let Some(referer) = headers.get(REFERER).and_then(|v| v.to_str().ok()) {
        return check_url(referer);
    }
    // Never guess `return_origin` from the API request's `Host` / `X-Forwarded-Proto` headers:
    // on split-host deployments with `Referrer-Policy: no-referrer`, returning `None` lets the
    // callback cleanly fall back to `effective_app_base_url`.
    None
}

fn resolve_trusted_web_return_origin(
    state: &AppState,
    headers: &HeaderMap,
    query_return_origin: Option<&str>,
) -> Option<String> {
    let extra_web_origins = env_web_return_origins();
    resolve_trusted_web_return_origin_with_extra(
        state,
        headers,
        query_return_origin,
        &extra_web_origins,
    )
}

fn resolve_callback_web_app_base_with_extra(
    state: &AppState,
    snap: &crate::dynamic_config::RuntimeSnapshot,
    stored_return_origin: Option<&str>,
    extra_web_origins: &[(String, String, u16)],
) -> String {
    if let Some(raw) = stored_return_origin
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && let Some((scheme, host, port)) = parse_strict_origin_key(raw)
    {
        let canonical = format_canonical_origin(&scheme, &host, port);
        if is_allowed_web_return_origin(state, extra_web_origins, &canonical) {
            return canonical;
        }
    }
    effective_app_base_url(state, snap).to_string()
}

fn resolve_callback_web_app_base(
    state: &AppState,
    snap: &crate::dynamic_config::RuntimeSnapshot,
    stored_return_origin: Option<&str>,
) -> String {
    let extra_web_origins = env_web_return_origins();
    resolve_callback_web_app_base_with_extra(state, snap, stored_return_origin, &extra_web_origins)
}

fn build_cors_layer(state: AppState) -> tower_http::cors::CorsLayer {
    let (raw_origins, raw_hosts) = env_cors_allowlists();
    let extra_origins: Arc<Vec<(String, String, u16)>> = Arc::new(raw_origins);
    let extra_hosts: Arc<Vec<String>> = Arc::new(raw_hosts);
    tower_http::cors::CorsLayer::new()
        .allow_origin(tower_http::cors::AllowOrigin::predicate(
            move |origin: &HeaderValue, _req| {
                origin.to_str().ok().is_some_and(|raw| {
                    is_allowed_cors_origin(&state, &extra_origins, &extra_hosts, raw)
                })
            },
        ))
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
            Method::OPTIONS,
            Method::HEAD,
        ])
        .allow_headers([
            AUTHORIZATION,
            CONTENT_TYPE,
            ACCEPT,
            ORIGIN,
            RANGE,
            IF_NONE_MATCH,
            IF_MODIFIED_SINCE,
            CACHE_CONTROL,
            HeaderName::from_static("x-requested-with"),
            HeaderName::from_static(WEB_CSRF_CUSTOM_HEADER),
            HeaderName::from_static("x-oarchat-import-passphrase"),
            HeaderName::from_static("x-oarchat-cn-route"),
            HeaderName::from_static("x-csrf-token"),
        ])
        .expose_headers([
            CONTENT_LENGTH,
            CONTENT_RANGE,
            CONTENT_DISPOSITION,
            CONTENT_TYPE,
            ACCEPT_RANGES,
            ETAG,
            HeaderName::from_static("x-oarchat-next-cursor"),
            HeaderName::from_static("x-oarchat-thumbnail"),
        ])
        .allow_credentials(true)
        .max_age(Duration::from_secs(600))
}

#[allow(dead_code)]
pub(crate) async fn finalize_login_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    found: &db::UserWithPassword,
    invite_code: Option<&str>,
) -> ApiResult<(i32, Vec<WorkspaceDto>, Option<(WorkspaceDto, bool)>)> {
    let (tv, _user, ws, accepted) =
        finalize_login_with_policy_in_tx(tx, found, invite_code, false).await?;
    Ok((tv, ws, accepted))
}

pub(crate) async fn finalize_login_with_policy_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    found: &db::UserWithPassword,
    invite_code: Option<&str>,
    require_verify_for_create_ws: bool,
) -> ApiResult<(
    i32,
    UserDto,
    Vec<WorkspaceDto>,
    Option<(WorkspaceDto, bool)>,
)> {
    finalize_login_with_policy_and_plans_in_tx(
        tx,
        found,
        invite_code,
        require_verify_for_create_ws,
        "general",
        &crate::dynamic_config::PlansDomainConfig::default(),
    )
    .await
}

pub(crate) async fn finalize_login_with_policy_and_plans_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    found: &db::UserWithPassword,
    invite_code: Option<&str>,
    require_verify_for_create_ws: bool,
    default_channel_name: &str,
    plans: &crate::dynamic_config::PlansDomainConfig,
) -> ApiResult<(
    i32,
    UserDto,
    Vec<WorkspaceDto>,
    Option<(WorkspaceDto, bool)>,
)> {
    let mut deferred_for_verification = false;
    let accepted_invite = match invite_code {
        Some(code) => {
            match invites::accept_or_defer_in_tx_with_plans(tx, code, found.user.id, plans).await? {
                invites::InviteAcceptOutcome::Accepted(ws, joined) => Some((ws, joined)),
                invites::InviteAcceptOutcome::DeferredForEmailVerification(_) => {
                    deferred_for_verification = true;
                    None
                }
                invites::InviteAcceptOutcome::DeferredForSeatQuota(_) => None,
            }
        }
        None => None,
    };
    let locked_auth = db::lock_active_user_auth_state(tx, found.user.id).await?;
    if locked_auth.token_version != found.token_version
        || locked_auth.password_hash != found.password_hash
    {
        return Err(ApiError::InvalidLogin);
    }
    let locked_user = UserDto {
        id: found.user.id,
        email: locked_auth.email,
        display_name: locked_auth.display_name,
        email_verified: locked_auth.email_verified,
        avatar_file_id: locked_auth.avatar_file_id,
        title: locked_auth.title,
        profile_version: locked_auth.profile_version,
    };
    let mut workspaces = db::workspaces_for_user(&mut **tx, locked_user.id).await?;
    let has_pending_invite = deferred_for_verification
        || (workspaces.is_empty()
            && !locked_user.email_verified
            && invites::has_active_pending_invite_in_tx(tx, locked_user.id).await?);
    if workspaces.is_empty() && !has_pending_invite {
        if !require_verify_for_create_ws || locked_user.email_verified {
            workspaces.push(
                db::create_default_workspace_with_channel_in_tx(
                    tx,
                    &locked_user,
                    default_channel_name,
                )
                .await?,
            );
        } else if !locked_auth.default_workspace_pending {
            sqlx::query("UPDATE users SET default_workspace_pending = TRUE WHERE id = $1")
                .bind(locked_user.id)
                .execute(&mut **tx)
                .await?;
        }
    }
    if let Some((ref invited_ws, _)) = accepted_invite {
        promote_workspace_first(&mut workspaces, invited_ws.id);
    }
    Ok((
        locked_auth.token_version,
        locked_user,
        workspaces,
        accepted_invite,
    ))
}

pub(crate) async fn ensure_channel_manager(
    pool: &sqlx::PgPool,
    brief: &db::ChannelBrief,
    actor_id: Uuid,
) -> ApiResult<()> {
    let Some(role) = db::workspace_role(pool, brief.workspace_id, actor_id).await? else {
        return Err(ApiError::Forbidden);
    };
    if role == "guest" {
        return Err(ApiError::Forbidden);
    }
    let allowed = match role.as_str() {
        "owner" => true,
        "admin" => {
            if brief.kind == "private" {
                db::is_channel_member(pool, brief.id, actor_id).await?
            } else {
                true
            }
        }
        _ => {
            brief.created_by == actor_id && db::is_channel_member(pool, brief.id, actor_id).await?
        }
    };
    if allowed {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

priv_items! {
fn ok_json() -> ApiJson { Ok(Json(json!({ "ok": true }))) }
fn bad_req(code: &'static str, msg: impl Into<String>) -> ApiError { ApiError::bad_request(code, msg) }
fn internal_err(e: impl Into<anyhow::Error>) -> ApiError { ApiError::Internal(e.into()) }
fn trim_non_empty(opt: Option<&str>) -> Option<&str> { opt.map(str::trim).filter(|s| !s.is_empty()) }
fn dynamic_mailer(state: &AppState) -> crate::dynamic_config::DynamicMailer {
    crate::dynamic_config::DynamicMailer { runtime: state.runtime.clone() }
}
fn build_auth_response(issued: crate::auth::IssuedSession, user: UserDto, workspaces: Vec<WorkspaceDto>) -> AuthResponse {
    AuthResponse {
        token: issued.token, refresh_token: issued.refresh_token, session_id: issued.session_id,
        expires_at: issued.expires_at, refresh_expires_at: issued.refresh_expires_at, user, workspaces,
    }
}
fn no_store_cookie_json(cookie: HeaderValue, body: impl serde::Serialize) -> Response {
    let mut resp = Json(body).into_response();
    resp.headers_mut().append(SET_COOKIE, cookie);
    resp.headers_mut().insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}
async fn revoke_channels_and_workspace_events(state: &AppState, ws_id: Uuid, target_uid: Uuid, channel_ids: Vec<Uuid>) {
    for cid in channel_ids {
        publish_event(state, json!({ "type": "channel.revoked", "channel_id": cid, "user_id": target_uid, "target_user_id": target_uid })).await;
    }
    publish_event(state, json!({ "type": "workspace.revoked", "workspace_id": ws_id, "target_user_id": target_uid })).await;
}
async fn online_and_hidden(state: &AppState, uids: &[Uuid], ctx: &'static str) -> (std::collections::HashMap<Uuid, bool>, HashSet<Uuid>) {
    let online_map = presence::are_online_batch_state(state, uids).await.unwrap_or_default();
    let hidden = hidden_online_user_ids_fail_closed(state, uids, ctx).await;
    (online_map, hidden)
}

const LOGO_BADGE_HTML: &str = r#"<span style="width:30px;height:30px;border-radius:8px;background:#141413;color:#FFFFFF;display:inline-flex;align-items:center;justify-content:center;flex-shrink:0"><svg width="20" height="20" viewBox="0 0 64 64" fill="none" aria-hidden="true"><path d="M 10.161,41.953 A 24.000 24.000 0 0 1 40.405,9.520 A 4.550 4.550 0 0 1 40.066,18.155 C 26.800,21.959 18.095,29.657 15.144,41.495 A 2.650 2.650 0 0 1 10.161,41.953 Z" fill="currentColor"/><path d="M 53.839,22.047 A 24.000 24.000 0 0 1 23.595,54.480 A 4.550 4.550 0 0 1 23.934,45.845 C 37.200,42.041 45.905,34.343 48.856,22.505 A 2.650 2.650 0 0 1 53.839,22.047 Z" fill="currentColor"/></svg></span>"#;

fn inline_script_csp(script: &str) -> String {
    use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
    use sha2::{Digest, Sha256};
    let digest = B64.encode(Sha256::digest(script.as_bytes()));
    format!("default-src 'none'; script-src 'sha256-{digest}'; style-src 'unsafe-inline'; frame-ancestors 'none'")
}

async fn serve_robots_txt() -> impl IntoResponse {
    (
        [
            (CONTENT_TYPE, "text/plain; charset=utf-8"),
            (CACHE_CONTROL, "public, max-age=3600"),
        ],
        "User-agent: *\nDisallow: /\n",
    )
}

async fn serve_web_client_asset(
    State(state): St,
    Path(path): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Some(ref bundle) = state.web_client else {
        return StatusCode::NOT_FOUND.into_response();
    };
    bundle.serve_asset(&path, &headers).await
}

async fn landing(State(state): St) -> Response {
    if let Some(ref bundle) = state.web_client {
        return bundle.serve_index(state.is_deployed_env());
    }
    legacy_token_landing().into_response()
}

fn legacy_token_landing() -> impl IntoResponse {
    let script = r#"
(function(){
  var hash = location.hash.replace(/^#/, '');
  var query = hash.includes('?') ? hash.slice(hash.indexOf('?') + 1) : '';
  var params = new URLSearchParams(query);
  var inst = document.getElementById('instruction');
  var box = document.getElementById('token');
  var openBtn = document.getElementById('open-app');
  if (hash.startsWith('/sso')) {
    var ho = (params.get('handoff') || params.get('code') || '').trim();
    var st = (params.get('state') || '').trim();
    if (ho && st) {
      var dl = 'oarchat://sso#handoff=' + encodeURIComponent(ho) + '&state=' + encodeURIComponent(st);
      inst.textContent = '点击下方按钮返回 OarChat，或复制深链粘贴回发起企业 SSO 的客户端窗口。Open OarChat or paste this deep link back into the OarChat window that started SSO.';
      box.textContent = dl;
      openBtn.href = dl;
      openBtn.style.display = 'inline-block';
      history.replaceState(null, '', location.pathname);
      return;
    }
  }
  if (hash.startsWith('/magic-link')) {
    var tok = (params.get('token') || '').trim();
    if (tok) {
      var ml = 'oarchat://magic-link#token=' + encodeURIComponent(tok) + '&server=' + encodeURIComponent(location.origin);
      inst.textContent = '点击下方按钮在 OarChat 中打开免密邀请，或复制深链粘贴至客户端登录页。Open in OarChat or paste this link into the sign-in screen.';
      box.textContent = ml;
      openBtn.href = ml;
      openBtn.style.display = 'inline-block';
      history.replaceState(null, '', location.pathname);
      return;
    }
  }
  var token = (params.get('token') || '').trim();
  var verify = hash.startsWith('/verify');
  if (token) {
    var dl = (verify ? 'oarchat://verify#token=' : 'oarchat://reset#token=') + encodeURIComponent(token) + '&server=' + encodeURIComponent(location.origin);
    openBtn.href = dl;
    openBtn.style.display = 'inline-block';
    history.replaceState(null, '', location.pathname);
  }
  inst.textContent = verify
    ? '点击下方按钮在 OarChat 中打开完成邮箱验证，或在设置 → 账号安全中获取 6 位邮箱验证码。Open in OarChat to verify your email, or request a 6-digit code in Settings.'
    : '点击下方按钮在 OarChat 中打开设置新密码，或在登录页点击「忘记密码?」通过 6 位邮箱验证码重置。Open in OarChat to set a new password, or use Forgot password in OarChat for a 6-digit email code.';
  box.textContent = token || '当前链接中没有 token。No token in this link.';
})();
"#;
    let html = format!(
        r##"<!doctype html><html lang="zh"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="robots" content="noindex,nofollow"><title>OarChat</title></head>
<body style="font-family:-apple-system,BlinkMacSystemFont,'SF Pro Text','PingFang SC',sans-serif;background:#F2F1ED;color:#141413;margin:0;padding:48px 20px;line-height:1.7">
<div style="max-width:560px;margin:0 auto;background:#FFFFFF;border:1px solid rgba(20,20,19,0.085);border-radius:14px;padding:32px;box-shadow:0 6px 24px -8px rgba(15,15,14,0.08)">
<div style="display:flex;align-items:center;gap:10px;margin-bottom:16px">{LOGO_BADGE_HTML}<h1 style="margin:0;font-size:20px;letter-spacing:-0.02em">OarChat</h1></div>
<p id="instruction" style="color:#555450;margin:0 0 16px">点击下方按钮在 OarChat 中打开，或在客户端登录页「忘记密码?」使用 6 位邮箱验证码完成操作。Open in OarChat or use a 6-digit email verification code inside the app.</p>
<p style="margin:0 0 12px"><a id="open-app" href="#" style="display:none;background:#2B5B84;color:#FFFFFF;text-decoration:none;font-weight:600;padding:10px 16px;border-radius:9px">Open in OarChat / 在 OarChat 中打开</a></p>
<p style="margin:0 0 6px;font-size:13px;color:#8A8883">Token / Link:</p>
<pre id="token" style="white-space:pre-wrap;word-break:break-all;background:#F7F6F3;border:1px solid rgba(20,20,19,0.08);padding:12px 14px;border-radius:9px;margin:0;font-family:ui-monospace,SFMono-Regular,Menlo,monospace"></pre>
</div>
<script>{script}</script></body></html>"##
    );
    let csp = inline_script_csp(script);
    html_security_response(StatusCode::OK, &csp, html)
}

async fn health() -> impl IntoResponse {
    Json(json!({ "status": "ok", "service": "oarchat-server" }))
}

async fn ready(State(state): St) -> impl IntoResponse {
    let db_ok = sqlx::query("SELECT 1").execute(&state.db).await.is_ok();
    let redis_ok = ping_redis(&state).await;
    (if db_ok && redis_ok { StatusCode::OK } else { StatusCode::SERVICE_UNAVAILABLE }, Json(json!({ "db": db_ok, "redis": redis_ok })))
}

fn constant_time_eq_secret(a: &str, b: &str) -> bool {
    use sha2::{Digest, Sha256};
    let ha = Sha256::digest(a.as_bytes());
    let hb = Sha256::digest(b.as_bytes());
    ha.iter().zip(hb.iter()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0 && a.len() == b.len()
}

fn is_loopback_host_header(headers: &HeaderMap) -> bool {
    let Some(raw) = headers
        .get(HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
    else {
        return true;
    };
    if raw.is_empty() {
        return false;
    }
    let host_part = if let Some(rest) = raw.strip_prefix('[') {
        let Some((ipv6, _)) = rest.split_once(']') else {
            return false;
        };
        ipv6
    } else {
        raw.split_once(':').map_or(raw, |(h, _)| h)
    };
    host_part.eq_ignore_ascii_case("localhost")
        || host_part
            .parse::<std::net::IpAddr>()
            .is_ok_and(crate::net_guard::is_loopback_ip)
}

async fn metrics_endpoint(
    State(state): St,
    headers: HeaderMap,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    had_proxy_hop: Option<Extension<HadProxyHopHeader>>,
) -> Response {
    if let Some(expected) = state.metrics_bearer_token.as_deref() {
        let authorized = bearer_token(&headers)
            .as_deref()
            .is_some_and(|tok| constant_time_eq_secret(tok, expected));
        if !authorized {
            return ApiError::unauthorized("metrics_unauthorized", "无效的监控采集凭证").into_response();
        }
    } else {
        if state.is_deployed_env() {
            return ApiError::forbidden(
                "metrics_token_required",
                "生产/预发环境访问 /metrics 必须配置 METRICS_BEARER_TOKEN",
            )
            .into_response();
        }
        let peer_ip = connect_info.map(|Extension(ConnectInfo(a))| a.ip());
        let client_ip = audit::client_ip(&headers).and_then(|s| s.parse::<std::net::IpAddr>().ok());
        let has_proxy_hop = had_proxy_hop.is_some_and(|Extension(HadProxyHopHeader(v))| v)
            || ["forwarded", "via", "x-forwarded-host", "x-forwarded-proto"]
                .iter()
                .any(|h| headers.contains_key(*h));
        let allowed = !has_proxy_hop
            && is_loopback_host_header(&headers)
            && match peer_ip {
                Some(peer) => {
                    crate::net_guard::is_loopback_ip(peer)
                        && client_ip.is_none_or(crate::net_guard::is_loopback_ip)
                }
                None => client_ip.is_none_or(crate::net_guard::is_loopback_ip),
            };
        if !allowed {
            return ApiError::forbidden(
                "metrics_forbidden",
                "监控指标端点仅允许本机回环地址或携带 METRICS_BEARER_TOKEN 访问",
            )
            .into_response();
        }
    }
    let mut body = state.metrics.render();
    body.push_str(&state.analytics.counters.render_prometheus());
    ([(CONTENT_TYPE, "text/plain; version=0.0.4; charset=utf-8")], body).into_response()
}

async fn http_metrics(State(state): St, req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let method = req.method().as_str().to_string();
    let path = req.extensions().get::<MatchedPath>().map(|m| m.as_str().to_string()).unwrap_or_else(|| "unmatched".to_string());
    let resp = next.run(req).await;
    state.metrics.record_http(&method, &path, resp.status().as_u16());
    resp
}

const INTERNAL_UNRESOLVED_FORWARDED_HDR: &str = "x-oarchat-unresolved-forwarded";
const INTERNAL_PEER_IP_HDR: &str = "x-oarchat-peer-ip";

#[derive(Clone, Debug)]
struct ResolvedClientIp(String);

#[derive(Clone, Copy, Debug)]
struct UnresolvedForwardedIp;

#[derive(Clone, Copy, Debug)]
struct HadProxyHopHeader(bool);

pub(crate) async fn strip_untrusted_forwarded_headers(State(state): St, mut req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    req.headers_mut().remove(INTERNAL_UNRESOLVED_FORWARDED_HDR);
    req.headers_mut().remove(INTERNAL_PEER_IP_HDR);
    let had_forwarded_ip =
        req.headers().contains_key("x-forwarded-for") || req.headers().contains_key("x-real-ip");
    let had_proxy_hop = ["forwarded", "via", "x-forwarded-host", "x-forwarded-proto"]
        .iter()
        .any(|h| req.headers().contains_key(*h));
    req.extensions_mut().insert(HadProxyHopHeader(had_proxy_hop));
    let peer_ip = req.extensions().get::<ConnectInfo<SocketAddr>>().map(|ConnectInfo(a)| a.ip());
    audit::sanitize_forwarded_headers_with_trusted_proxies(
        req.headers_mut(),
        peer_ip,
        state.trust_proxy_headers,
        &state.trusted_proxy_cidrs,
    );
    if let Some(ip) = audit::client_ip(req.headers()) {
        req.extensions_mut().insert(ResolvedClientIp(ip));
    } else {
        if had_forwarded_ip {
            req.extensions_mut().insert(UnresolvedForwardedIp);
            req.headers_mut().insert(
                INTERNAL_UNRESOLVED_FORWARDED_HDR,
                HeaderValue::from_static("1"),
            );
        }
        if let Some(p) = peer_ip
            && let Ok(v) = HeaderValue::from_str(&p.to_string())
        {
            req.headers_mut().insert(INTERNAL_PEER_IP_HDR, v);
        }
    }
    next.run(req).await
}

pub(crate) async fn enforce_global_ip_blacklist(State(state): St, req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    if matches!(req.uri().path(), "/healthz" | "/readyz" | "/metrics") {
        return next.run(req).await;
    }
    if req.extensions().get::<UnresolvedForwardedIp>().is_some() {
        if let Err(err) = check_ip_blacklist(&state, "unresolved") {
            return err.into_response();
        }
        return next.run(req).await;
    }
    let ip = req
        .extensions()
        .get::<ResolvedClientIp>()
        .map(|ResolvedClientIp(ip)| ip.clone())
        .or_else(|| audit::client_ip(req.headers()))
        .or_else(|| {
            req.extensions()
                .get::<ConnectInfo<SocketAddr>>()
                .map(|ConnectInfo(a)| a.ip().to_string())
        });
    if let Some(ip_str) = ip.as_deref()
        && let Err(err) = check_ip_blacklist(&state, ip_str)
    {
        return err.into_response();
    }
    next.run(req).await
}

fn request_ip(headers: &HeaderMap) -> String {
    audit::client_ip(headers)
        .or_else(|| {
            headers
                .get(INTERNAL_PEER_IP_HDR)
                .and_then(|v| v.to_str().ok())
                .map(|p| format!("unresolved:{p}"))
        })
        .unwrap_or_else(|| "unknown".to_string())
}

pub(crate) fn check_ip_blacklist(state: &AppState, ip: &str) -> ApiResult<()> {
    let snap = state.runtime.load();
    if ip.is_empty() || ip == "unknown" || ip.starts_with("unresolved") {
        if snap.ratelimit.ip_blacklist.is_empty() {
            return Ok(());
        }
        return Err(ApiError::forbidden(
            "ip_blocked",
            "当前网络地址已被限制访问",
        ));
    }
    if crate::dynamic_config::ip_matches_any_cidr(ip, &snap.ratelimit.ip_whitelist) {
        return Ok(());
    }
    if crate::dynamic_config::ip_matches_any_cidr(ip, &snap.ratelimit.ip_blacklist) {
        return Err(ApiError::Forbidden);
    }
    Ok(())
}

async fn client_config(State(state): St) -> Json<Value> {
    let snap = state.runtime.load();
    let mailer = dynamic_mailer(&state);
    let demo_enabled = state.demo_sandbox_mode
        || (!state.is_deployed_env()
            && sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM users u JOIN memberships m ON m.user_id = u.id JOIN workspaces w ON w.id = m.workspace_id WHERE lower(u.email) = 'demo@oarchat.com' AND w.slug = 'acme-studio' AND u.deactivated_at IS NULL AND m.deactivated_at IS NULL)",
            ).fetch_one(&state.db).await.unwrap_or(false));
    let latest_versions = jmap! {
        "macos": snap.release.macos_latest, "windows": snap.release.win_latest,
        "linux": snap.release.linux_latest, "ios": snap.release.ios_latest, "android": snap.release.android_latest,
    };
    let features = jmap! {
        "declarative_blocks_v2": snap.release.flag_declarative_blocks_v2,
        "link_unfurl_preview": snap.release.flag_link_unfurl_preview,
        "hybrid_search_rank": snap.release.flag_new_hybrid_search_rank,
    };
    let messaging_limits = jmap! {
        "max_message_chars": snap.messaging.max_message_chars,
        "max_draft_chars": snap.messaging.max_draft_chars,
        "max_attachments_per_msg": snap.messaging.max_attachments_per_msg,
    };
    Json(jmap! {
        "public_registration": snap.auth.public_registration, "require_verify_for_create_ws": snap.auth.require_verify_for_create_ws,
        "demo_enabled": demo_enabled, "demo_sandbox_mode": state.demo_sandbox_mode,
        "demo_reset_interval_hours": state.demo_reset_interval_hours,
        "mail_ready": crate::email_tokens::Mailer::is_ready(&mailer),
        "min_client_protocol": snap.release.min_client_protocol, "latest_versions": latest_versions,
        "download_cdn_base": snap.release.download_cdn_base, "tos_url": snap.release.tos_url, "privacy_url": snap.release.privacy_url,
        "features": features, "messaging_limits": messaging_limits, "drain_mode": snap.release.drain_mode,
        "maintenance_banner": snap.release.drain_mode.then(|| snap.release.maintenance_banner.clone()),
    })
}

async fn validate_registration_email_and_invite<'a>(
    state: &AppState,
    snap: &crate::dynamic_config::RuntimeSnapshot,
    raw_email: &str,
    raw_invite: Option<&'a str>,
    enforce_email_rate: bool,
) -> ApiResult<(String, Option<&'a str>)> {
    let email = normalize_email(raw_email).ok_or_else(|| bad_req("invalid_email", "请输入有效邮箱"))?;
    if enforce_email_rate {
        enforce_rate(state, "register-code-email", &email, 5, 3600).await?;
    }
    let domain = email.rsplit_once('@').map(|(_, d)| d).unwrap_or("");
    if snap.auth.blocked_domains.iter().any(|d| d.eq_ignore_ascii_case(domain)) {
        return Err(bad_req("email_domain_blocked", "该邮箱域名已被官方安全策略限制注册，请使用常用或企业邮箱"));
    }
    if !snap.auth.allowed_domains_only.is_empty() && !snap.auth.allowed_domains_only.iter().any(|d| d.eq_ignore_ascii_case(domain)) {
        return Err(bad_req("email_domain_not_allowed", "当前服务仅限白名单企业邮箱域名注册"));
    }
    let invite_code = trim_non_empty(raw_invite);
    if !snap.auth.public_registration && invite_code.is_none() {
        return Err(bad_req("registration_disabled", "当前官方服务已关闭开放注册，仅限持工作区邀请码受邀注册"));
    }
    if let Some(code) = invite_code {
        invites::validate_usable_for_email(&state.db, code, Some(&email)).await?;
    }
    Ok((email, invite_code))
}

raw_ep! { send_register_code(state, headers; Json(body): Json<RegisterCodeSendRequest>) -> Json<RegisterCodeSendResponse> {
    if state.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_disabled",
            "在线演示沙盒已关闭新账号注册，请直接点击免注册进入沙盒体验",
        ));
    }
    let ip = request_ip(&headers);
    check_ip_blacklist(&state, &ip)?;
    let snap = state.runtime.load();
    enforce_rate(&state, "register-code-ip", &ip, snap.ratelimit.register_per_ip_min.max(5), 60).await?;
    if trim_non_empty(body.invite_code.as_deref()).is_some() {
        enforce_rate(&state, "invite_preview", &format!("ip:{ip}"), 60, 3600).await?;
    }
    let (email, _) = validate_registration_email_and_invite(&state, &snap, &body.email, body.invite_code.as_deref(), true).await?;
    if db::find_user_by_email(&state.db, &email).await?.is_some() {
        return Err(ApiError::conflict("email_taken", "该邮箱已注册，请直接登录"));
    }
    let mailer = dynamic_mailer(&state);
    if !crate::email_tokens::Mailer::is_ready(&mailer) {
        return Err(bad_req("mail_delivery_failed", "邮件发送服务暂不可用，请稍后重试"));
    }
    let res = email_tokens::request_register_code(&state.db, &mailer, &email).await?;
    audit_log!(&state, &headers, None, None, "auth.register_code_sent", "email", &res.email, json!({ "expires_in_seconds": res.expires_in_seconds }));
    Ok(Json(RegisterCodeSendResponse { ok: true, email: res.email, expires_in_seconds: res.expires_in_seconds, cooldown_seconds: res.cooldown_seconds }))
} }

raw_ep! { register(state, headers; Json(body): Json<RegisterRequest>) -> (StatusCode, Json<AuthResponse>) {
    if state.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_disabled",
            "在线演示沙盒已关闭新账号注册，请直接点击免注册进入沙盒体验",
        ));
    }
    let ip = request_ip(&headers);
    check_ip_blacklist(&state, &ip)?;
    let snap = state.runtime.load();
    enforce_rate(&state, "register", &ip, snap.ratelimit.register_per_ip_min, 60).await?;
    if trim_non_empty(body.invite_code.as_deref()).is_some() {
        enforce_rate(&state, "invite_preview", &format!("ip:{ip}"), 60, 3600).await?;
    }
    let (email, invite_code) = validate_registration_email_and_invite(&state, &snap, &body.email, body.invite_code.as_deref(), false).await?;
    if db::find_user_by_email(&state.db, &email).await?.is_some() {
        return Err(ApiError::conflict("email_taken", "该邮箱已注册，请直接登录"));
    }
    if body.display_name.chars().any(char::is_control) {
        return Err(bad_req("display_name_invalid", "显示名不能包含控制字符或换行"));
    }
    let display_name = body.display_name.trim().to_string();
    validate_password_with_policy(&body.password, snap.auth.min_password_chars, snap.auth.block_weak_passwords)?;
    if display_name.is_empty() || display_name.chars().count() > 50 {
        return Err(bad_req("name_length", "名字需在 1–50 个字符之间"));
    }
    let raw_code = body
        .verification_code
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| bad_req("verification_code_required", "请先输入注册邮箱验证码"))?;
    let otp_id = email_tokens::precheck_register_otp(&state.db, &email, raw_code).await?;
    let audit_ip = audit::client_ip(&headers);
    let password_hash = hash_password_for_state(&state, &body.password).await?;

    let (user, workspaces) = if let Some(code) = invite_code {
        let mut tx = state.db.begin().await?;
        email_tokens::consume_register_otp_in_tx(&mut tx, otp_id, &email, raw_code).await?;
        let user = db::insert_user_in_tx(&mut tx, &email, &password_hash, &display_name, true).await?;
        let outcome = invites::accept_or_defer_in_tx_with_plans(&mut tx, code, user.id, &snap.plans).await?;
        tx.commit().await?;
        match outcome {
            invites::InviteAcceptOutcome::DeferredForEmailVerification(_) | invites::InviteAcceptOutcome::DeferredForSeatQuota(_) => {
                (user, Vec::new())
            }
            invites::InviteAcceptOutcome::Accepted(ws, joined) => {
                if joined {
                    invites::audit_acceptance(&state.db, ws.id, user.id, audit_ip.clone()).await;
                    broadcast_invite_grant(&state, ws.id, user.id).await;
                }
                (user, vec![ws])
            }
        }
    } else {
        let mut tx = state.db.begin().await?;
        email_tokens::consume_register_otp_in_tx(&mut tx, otp_id, &email, raw_code).await?;
        let user = db::insert_user_in_tx(&mut tx, &email, &password_hash, &display_name, true).await?;
        let ws = db::create_default_workspace_with_channel_in_tx(&mut tx, &user, &snap.auth.default_channel_name).await?;
        tx.commit().await?;
        (user, vec![ws])
    };

    let meta = session_metadata_from_request(&headers, body.device_name.as_deref(), body.platform.as_deref(), audit_ip.clone());
    let issued = create_session_for_state(&state, user.id, 0, &meta).await?;
    audit::log(&state.db, workspaces.first().map(|w| w.id), Some(user.id), "auth.register", "user", user.id.to_string(), jmap! { "email": user.email, "invited": invite_code.is_some(), "session_id": issued.session_id }, audit_ip).await;
    Ok((StatusCode::CREATED, Json(build_auth_response(issued, user, workspaces))))
} }

fn promote_workspace_first(workspaces: &mut Vec<WorkspaceDto>, preferred_id: Uuid) {
    if let Some(pos) = workspaces.iter().position(|w| w.id == preferred_id) && pos > 0 {
        let ws = workspaces.remove(pos);
        workspaces.insert(0, ws);
    }
}

async fn redeem_verified_and_merge_workspaces(state: &AppState, user_id: Uuid, workspaces: &mut Vec<WorkspaceDto>, preferred_invite: Option<&(WorkspaceDto, bool)>, audit_ip: Option<String>) {
    let Some(retried) = redeem_pending_invites_for_verified_user(state, user_id, audit_ip).await else { return };
    let Some((first_retried, _)) = retried.accepted.first() else { return };
    match db::workspaces_for_user(&state.db, user_id).await {
        Ok(reloaded) => *workspaces = reloaded,
        Err(err) => {
            tracing::warn!(%user_id, error = ?err, "workspace reload failed after redeeming pending invites");
            for (ws, _) in &retried.accepted {
                if !workspaces.iter().any(|existing| existing.id == ws.id) { workspaces.push(ws.clone()); }
            }
        }
    }
    promote_workspace_first(workspaces, preferred_invite.map(|(ws, _)| ws.id).unwrap_or(first_retried.id));
}

raw_ep! { login(state, headers; Json(body): Json<LoginRequest>) -> Json<AuthResponse> {
    if state.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_login_disabled",
            "在线演示沙盒模式请点击「免注册进入沙盒」体验，已关闭账号密码登录",
        ));
    }
    let login_ip = request_ip(&headers);
    check_ip_blacklist(&state, &login_ip)?;
    let ip = (login_ip != "unknown").then(|| login_ip.clone());
    let login_limit = state.runtime.load().ratelimit.login_per_ip_min.max(1);
    enforce_rate(&state, "login", &login_ip, login_limit, 60).await?;
    let Some(email) = crate::auth::normalize_lookup_email(&body.email) else {
        let _ = verify_password_for_state(&state, &body.password, crate::auth::dummy_password_hash()).await;
        let truncated: String = body.email.trim().chars().filter(|c| !c.is_control()).take(128).collect();
        let audit_target = if truncated.is_empty() { "invalid_email".to_string() } else { truncated.clone() };
        audit::log(&state.db, None, None, "auth.login_failed", "user", audit_target, json!({ "email": truncated, "invalid_email_format": true }), ip).await;
        return Err(ApiError::InvalidLogin);
    };
    enforce_rate(&state, "login_pair", &format!("{login_ip}:{email}"), login_limit, 60).await?;
    let acct_limit = login_limit.saturating_mul(2).max(10);
    let found = db::find_user_by_email(&state.db, &email).await?;
    // Only charge `login_account` on FAILED login attempts so legitimate logins never consume it.
    // When `login_account` is already exhausted by distributed credential stuffing, still allow the
    // account owner to log in from a recently authenticated session IP (protected by `login` and
    // `login_pair`) while blocking unknown botnet IPs BEFORE Argon2id verification.
    let acct_peek = peek_rate(&state, "login_account", &email, acct_limit, 300).await;
    if !acct_peek.allowed {
        let known_session_ip = if let Some(ref user_row) = found
            && login_ip != "unknown"
        {
            sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM user_sessions WHERE user_id = $1 AND last_ip = $2 AND created_at > now() - interval '30 days')",
            )
            .bind(user_row.user.id)
            .bind(&login_ip)
            .fetch_one(&state.db)
            .await
            .unwrap_or(false)
        } else {
            false
        };
        if !known_session_ip {
            state.memory.abuse_tracker.record_429("login_account", &email);
            return Err(ApiError::rate_limited(acct_peek.retry_after));
        }
    }
    let Some(found) = found else {
        let _ = verify_password_for_state(&state, &body.password, crate::auth::dummy_password_hash()).await;
        audit::log(&state.db, None, None, "auth.login_failed", "user", email.clone(), json!({ "email": email }), ip).await;
        enforce_rate(&state, "login_account", &email, acct_limit, 300).await?;
        return Err(ApiError::InvalidLogin);
    };
    if !verify_password_for_state(&state, &body.password, &found.password_hash).await? {
        let ws_id = db::workspaces_for_user(&state.db, found.user.id).await?.first().map(|w| w.id);
        audit::log(&state.db, ws_id, Some(found.user.id), "auth.login_failed", "user", found.user.id.to_string(), json!({ "email": email }), ip).await;
        enforce_rate(&state, "login_account", &email, acct_limit, 300).await?;
        return Err(ApiError::InvalidLogin);
    }
    if let Some((sso_slug, sso_proto)) =
        sso::workspace_enforcing_sso_for_user(&state, found.user.id, &email).await?
    {
        return Err(ApiError::forbidden(
            "sso_enforced",
            format!(
                "工作区 `{sso_slug}` 已开启强制企业单点登录（{}），请使用企业 SSO 登录",
                sso_proto.to_ascii_uppercase()
            ),
        ));
    }
    let login_invite_code = trim_non_empty(body.invite_code.as_deref());
    if login_invite_code.is_some() {
        enforce_rate(&state, "invite_accept", &format!("user:{}", found.user.id), 20, 3600).await?;
        enforce_rate(&state, "invite_accept", &format!("ip:{login_ip}"), 20, 3600).await?;
    }
    let upgraded_hash = if crate::auth::password_needs_rehash(&found.password_hash) {
        hash_password_for_state(&state, &body.password).await.ok()
    } else {
        None
    };
    let snap = state.runtime.load();
    let mut tx = state.db.begin().await?;
    let (token_version, locked_user, mut workspaces, accepted_invite) = finalize_login_with_policy_and_plans_in_tx(
        &mut tx, &found, login_invite_code,
        snap.auth.require_verify_for_create_ws, &snap.auth.default_channel_name, &snap.plans,
    ).await?;
    if let Some(ref new_hash) = upgraded_hash {
        let _ = sqlx::query(
            "UPDATE users SET password_hash = $2 WHERE id = $1 AND password_hash = $3 AND token_version = $4",
        )
        .bind(locked_user.id)
        .bind(new_hash)
        .bind(&found.password_hash)
        .bind(token_version)
        .execute(&mut *tx)
        .await;
    }
    tx.commit().await?;
    if let Some((ref ws, true)) = accepted_invite {
        invites::audit_acceptance(&state.db, ws.id, locked_user.id, ip.clone()).await;
        broadcast_invite_grant(&state, ws.id, locked_user.id).await;
    }
    if locked_user.email_verified {
        redeem_verified_and_merge_workspaces(&state, locked_user.id, &mut workspaces, accepted_invite.as_ref(), ip.clone()).await;
    }
    let meta = session_metadata_from_request(&headers, body.device_name.as_deref(), body.platform.as_deref(), ip.clone());
    let issued = create_session_for_state(&state, locked_user.id, token_version, &meta).await?;
    audit::log(&state.db, workspaces.first().map(|w| w.id), Some(locked_user.id), "auth.login", "user", locked_user.id.to_string(), jmap! { "email": locked_user.email, "session_id": issued.session_id }, ip).await;
    Ok(Json(build_auth_response(issued, locked_user, workspaces)))
} }

raw_ep! { demo_login(state, headers; body: Option<Json<DemoLoginRequest>>) -> Json<AuthResponse> {
    let client_ip = request_ip(&headers);
    check_ip_blacklist(&state, &client_ip)?;
    if !state.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_disabled",
            "当前服务未开启免注册在线演示沙盒模式",
        ));
    }
    enforce_rate(&state, "demo_login", &client_ip, 30, 60).await?;
    let _ws_id = db::ensure_demo_sandbox_seeded(&state.db)
        .await
        .map_err(ApiError::Internal)?;
    let found = db::find_user_by_email(&state.db, "demo@oarchat.com")
        .await?
        .ok_or(ApiError::NotFound)?;
    let snap = state.runtime.load();
    let mut tx = state.db.begin().await?;
    let (token_version, locked_user, workspaces, _) = finalize_login_with_policy_and_plans_in_tx(
        &mut tx, &found, None, false, &snap.auth.default_channel_name, &snap.plans,
    ).await?;
    tx.commit().await?;
    let req = body.map(|Json(b)| b).unwrap_or_default();
    // Privacy (P1): All anonymous visitors share `demo@oarchat.com`. Never persist real visitor IPs
    // or user-agent fingerprints into shared `user_sessions` / `audit_logs` tables.
    let meta = crate::auth::SessionMetadata {
        device_name: "Demo Sandbox Visitor".into(),
        platform: req.platform.unwrap_or_else(|| "web".into()),
        ip: None,
        user_agent: String::new(),
    };
    let issued = create_session_for_state(&state, locked_user.id, token_version, &meta).await?;
    audit::log(&state.db, workspaces.first().map(|w| w.id), Some(locked_user.id), "auth.demo_sandbox_login", "user", locked_user.id.to_string(), jmap! { "email": locked_user.email, "session_id": issued.session_id }, None).await;
    Ok(Json(build_auth_response(issued, locked_user, workspaces)))
} }

async fn resolve_rotated_session(state: &AppState, outcome: RotateSessionOutcome, audit_ip: Option<String>) -> ApiResult<crate::auth::IssuedSession> {
    match outcome {
        RotateSessionOutcome::Rotated { session, .. } => Ok(session),
        RotateSessionOutcome::GraceWindowConflict { .. } => Err(ApiError::conflict("refresh_recently_rotated", "登录态正在更新，请稍后重试")),
        RotateSessionOutcome::IdempotencyWindowExpired { .. } => Err(ApiError::unauthorized("refresh_reauth_required", "登录凭证同步已超时，请重新登录")),
        RotateSessionOutcome::ReuseDetected { user_id, session_id } => {
            publish_event(state, json!({ "type": "session.revoked", "target_user_id": user_id, "session_id": session_id, "reason": "refresh_token_reused" })).await;
            audit::log(&state.db, None, Some(user_id), "auth.refresh_reuse_detected", "user_session", session_id.to_string(), json!({ "session_id": session_id }), audit_ip).await;
            Err(ApiError::Unauthorized)
        }
    }
}

raw_ep! { refresh_session(state, headers; Json(body): Json<RefreshTokenRequest>) -> Json<RefreshTokenResponse> {
    let client_ip = request_ip(&headers);
    check_ip_blacklist(&state, &client_ip)?;
    enforce_rate(&state, "auth_refresh", &client_ip, 60, 60).await?;
    let (audit_ip, meta) = if state.demo_sandbox_mode {
        (
            None,
            crate::auth::SessionMetadata {
                device_name: "OarChat Demo".into(),
                platform: "web".into(),
                ip: None,
                user_agent: String::new(),
            },
        )
    } else {
        let ip = (client_ip != "unknown").then(|| client_ip.clone());
        let m = session_metadata_from_request(&headers, body.device_name.as_deref(), body.platform.as_deref(), ip.clone());
        (ip, m)
    };
    let outcome = rotate_refresh_session(&state, &body.refresh_token, body.attempt_id.as_deref(), &meta).await?;
    let s = resolve_rotated_session(&state, outcome, audit_ip).await?;
    Ok(Json(RefreshTokenResponse { token: s.token, refresh_token: s.refresh_token, session_id: s.session_id, expires_at: s.expires_at, refresh_expires_at: s.refresh_expires_at }))
} }

const WEB_REFRESH_COOKIE_NAME: &str = "oarchat_web_rt";
const WEB_CSRF_CUSTOM_HEADER: &str = "x-oarchat-web";

fn verify_web_same_origin_csrf(headers: &HeaderMap, uri: &Uri) -> ApiResult<()> {
    if headers.get(WEB_CSRF_CUSTOM_HEADER).and_then(|v| v.to_str().ok()).map(str::trim) != Some("1") {
        return Err(ApiError::Forbidden);
    }
    if headers.get("sec-fetch-site").and_then(|v| v.to_str().ok()).map(str::trim) != Some("same-origin") {
        return Err(ApiError::Forbidden);
    }
    let origin = headers.get(ORIGIN).and_then(|v| v.to_str().ok()).map(str::trim).ok_or(ApiError::Forbidden)?;
    let host = headers
        .get(HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .or_else(|| uri.authority().map(|a| a.as_str().trim()))
        .filter(|h| !h.is_empty())
        .ok_or(ApiError::Forbidden)?;
    let origin_host = origin
        .strip_prefix("https://")
        .or_else(|| origin.strip_prefix("http://"))
        .and_then(|rest| rest.split('/').next())
        .ok_or(ApiError::Forbidden)?;
    if !origin_host.eq_ignore_ascii_case(host) {
        return Err(ApiError::Forbidden);
    }
    Ok(())
}

fn extract_cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    for header_val in headers.get_all(COOKIE) {
        let Ok(raw) = header_val.to_str() else { continue };
        for part in raw.split(';') {
            if let Some((k, v)) = part.trim().split_once('=')
                && k.trim() == name
                && !v.trim().is_empty()
            {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

fn build_web_refresh_cookie(token: &str, max_age_secs: i64, is_secure: bool) -> ApiResult<HeaderValue> {
    let secure_attr = if is_secure { "; Secure" } else { "" };
    HeaderValue::from_str(&format!("{WEB_REFRESH_COOKIE_NAME}={token}; Path=/v1/auth; HttpOnly; SameSite=Strict; Max-Age={max_age_secs}{secure_attr}")).map_err(internal_err)
}

fn should_set_secure_cookie(state: &AppState, headers: &HeaderMap) -> bool {
    // X-906e4f6a1d: Always enforce the `Secure` attribute on refresh cookies in deployed
    // environments (`production` / `staging`) with no plaintext HTTP bootstrap exception.
    if state.is_deployed_env() {
        return true;
    }
    headers
        .get(ORIGIN)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|o| o.starts_with("https://"))
        || headers
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            .and_then(|raw| raw.split(',').next())
            .is_some_and(|p| p.trim().eq_ignore_ascii_case("https"))
}

async fn rotate_web_cookie_session(state: &AppState, uri: &Uri, headers: &HeaderMap, rate_scope: &str, refresh_token: Option<&str>, attempt_id: Option<&str>) -> ApiResult<Response> {
    verify_web_same_origin_csrf(headers, uri)?;
    let client_ip = request_ip(headers);
    check_ip_blacklist(state, &client_ip)?;
    enforce_rate(state, rate_scope, &client_ip, 60, 60).await?;
    let rt = match refresh_token {
        Some(t) => t.to_string(),
        None => extract_cookie_value(headers, WEB_REFRESH_COOKIE_NAME).ok_or(ApiError::Unauthorized)?,
    };
    let (audit_ip, meta) = if state.demo_sandbox_mode {
        (
            None,
            crate::auth::SessionMetadata {
                device_name: "OarChat Demo".into(),
                platform: "web".into(),
                ip: None,
                user_agent: String::new(),
            },
        )
    } else {
        let ip = (client_ip != "unknown").then(|| client_ip.clone());
        let m = session_metadata_from_request(headers, Some("OarChat Web"), Some("web"), ip.clone());
        (ip, m)
    };
    let outcome = rotate_refresh_session(state, &rt, attempt_id, &meta).await?;
    let s = resolve_rotated_session(state, outcome, audit_ip).await?;
    let ttl = (s.refresh_expires_at - Utc::now()).num_seconds().max(60);
    let cookie = build_web_refresh_cookie(&s.refresh_token, ttl, should_set_secure_cookie(state, headers))?;
    Ok(no_store_cookie_json(cookie, WebRefreshResponse { token: s.token, session_id: s.session_id, expires_at: s.expires_at, refresh_expires_at: s.refresh_expires_at }))
}

async fn establish_web_session_cookie(State(state): St, uri: Uri, headers: HeaderMap, Json(b): Json<WebSessionCookieRequest>) -> ApiResult<Response> {
    rotate_web_cookie_session(&state, &uri, &headers, "auth_web_session", Some(&b.refresh_token), b.attempt_id.as_deref()).await
}
async fn refresh_web_session_cookie(State(state): St, uri: Uri, headers: HeaderMap) -> ApiResult<Response> {
    rotate_web_cookie_session(&state, &uri, &headers, "auth_web_refresh", None, None).await
}

async fn logout_web_session_cookie(State(state): St, uri: Uri, headers: HeaderMap) -> ApiResult<Response> {
    verify_web_same_origin_csrf(&headers, &uri)?;
    let client_ip = request_ip(&headers);
    check_ip_blacklist(&state, &client_ip)?;
    enforce_rate(&state, "auth_web_logout", &client_ip, 60, 60).await?;
    let audit_ip = (client_ip != "unknown").then(|| client_ip.clone());
    if let Some(cookie_rt) = extract_cookie_value(&headers, WEB_REFRESH_COOKIE_NAME)
        && let Some((user_id, session_id)) = revoke_session_by_refresh_token(&state, &cookie_rt, None).await?
    {
        publish_event(&state, json!({ "type": "session.revoked", "target_user_id": user_id, "session_id": session_id, "reason": "logged_out" })).await;
        let ws_id = db::workspaces_for_user(&state.db, user_id).await.ok().and_then(|l| l.first().map(|w| w.id));
        audit::log(&state.db, ws_id, Some(user_id), "auth.logout", "user", user_id.to_string(), json!({ "session_id": session_id }), audit_ip).await;
    }
    let cleared = build_web_refresh_cookie("", 0, should_set_secure_cookie(&state, &headers))?;
    Ok(no_store_cookie_json(cleared, json!({ "ok": true })))
}

raw_ep! { logout(state, headers; body: Bytes) -> Json<Value> {
    enforce_rate(&state, "auth_logout", &request_ip(&headers), 60, 60).await?;
    let logout_req: LogoutRequest = if body.is_empty() { LogoutRequest::default() } else { serde_json::from_slice(&body).unwrap_or_default() };
    let bearer_user_id = match require_user(&headers, &state).await {
        Ok(uid) => Some(uid),
        Err(ApiError::Unauthorized) => None,
        Err(err) => return Err(err),
    };
    let (mut revoked_user_id, mut revoked_token_hash, mut revoked_session_id) = (bearer_user_id, None, None);
    if bearer_user_id.is_some()
        && let Some(token) = bearer_token(&headers)
        && let Some((th, sid)) = revoke_token_with_session(&state, &token).await?
    {
        revoked_token_hash = Some(th);
        revoked_session_id = sid;
    }
    if revoked_session_id.is_none()
        && let Some(ref rt) = logout_req.refresh_token
        && let Some((uid, sid)) = revoke_session_by_refresh_token(&state, rt, bearer_user_id).await?
    {
        revoked_user_id.get_or_insert(uid);
        revoked_session_id = Some(sid);
    }
    let user_id = revoked_user_id.ok_or(ApiError::Unauthorized)?;
    if revoked_token_hash.is_some() || revoked_session_id.is_some() {
        let mut event = json!({ "type": "session.revoked", "target_user_id": user_id, "reason": "logged_out" });
        if let Some(th) = revoked_token_hash {
            event["token_hash"] = Value::String(th);
        }
        if let Some(sid) = revoked_session_id {
            event["session_id"] = Value::String(sid.to_string());
        }
        publish_event(&state, event).await;
    }
    let ws_id = db::workspaces_for_user(&state.db, user_id).await?.first().map(|w| w.id);
    audit_log!(&state, &headers, ws_id, Some(user_id), "auth.logout", "user", user_id, json!({ "session_id": revoked_session_id }));
    ok_json()
} }

raw_ep! { send_password_reset(state, headers; Json(body): Json<PasswordResetSendRequest>) -> Json<Value> {
    if state.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_disabled",
            "在线演示沙盒模式已关闭密码重置功能",
        ));
    }
    let snap = state.runtime.load();
    enforce_rate(&state, "password_reset_send", &request_ip(&headers), snap.ratelimit.reset_mail_per_ip_min, 60).await?;
    let norm_email = crate::auth::normalize_lookup_email(&body.email)
        .ok_or_else(|| bad_req("invalid_email", "请输入有效邮箱"))?;
    enforce_rate(&state, "password_reset_recipient", &norm_email, 3, 300)
        .await
        .map_err(|_| bad_req("verification_code_cooldown", "重置邮件发送过于频繁，请稍后再试"))?;
    if !peek_rate(&state, "password_reset_cooldown", &norm_email, 1, 60).await.allowed {
        return Err(bad_req("verification_code_cooldown", "重置邮件发送过于频繁，请 60 秒后再试"));
    }
    let norm_email = email_tokens::preflight_password_reset_send(&state.db, &norm_email).await?;
    email_tokens::enqueue_password_reset_with_limit(&state.db, effective_app_base_raw(&state, &snap), &norm_email, snap.mail.max_pending_jobs).await?;
    let _ = enforce_rate(&state, "password_reset_cooldown", &norm_email, 1, 60).await;
    ok_json()
} }

raw_ep! { reset_password(state, headers; Json(body): Json<PasswordResetRequest>) -> Json<Value> {
    if state.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_disabled",
            "在线演示沙盒模式已关闭密码重置功能",
        ));
    }
    enforce_rate(&state, "password_reset_confirm", &request_ip(&headers), 10, 60).await?;
    let snap = state.runtime.load();
    let trimmed_email = body.email.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let looks_short_non_link = !body.token.contains("://")
        && !body.token.contains("token=")
        && body.token.trim().len() < 32;
    if trimmed_email.is_none() && email_tokens::looks_like_otp(&body.token) {
        return Err(bad_req(
            "email_required_for_otp",
            "使用 6 位邮箱验证码重置密码需要同时提供邮箱地址，请升级客户端后重试",
        ));
    }
    let use_otp = trimmed_email.is_some()
        && (email_tokens::looks_like_otp(&body.token) || looks_short_non_link);
    let (user_id, notice_method) = if let (true, Some(em)) = (use_otp, trimmed_email) {
        if let Some(norm_em) = crate::auth::normalize_lookup_email(em) {
            enforce_rate(&state, "password_reset_confirm_email", &norm_em, 10, 300).await?;
        }
        let uid = email_tokens::reset_password_with_otp_for_state(
            &state,
            em,
            &body.token,
            &body.password,
            snap.auth.min_password_chars,
            snap.auth.block_weak_passwords,
        )
        .await?;
        (uid, "password_reset_otp")
    } else {
        let uid = email_tokens::reset_password_for_state(
            &state,
            &body.token,
            &body.password,
            snap.auth.min_password_chars,
            snap.auth.block_weak_passwords,
        )
        .await?;
        (uid, "password_reset")
    };
    publish_event(&state, json!({ "type": "session.revoked", "target_user_id": user_id, "reason": "password_reset" })).await;
    let ws_id = db::workspaces_for_user(&state.db, user_id).await?.first().map(|w| w.id);
    let audit_ip = audit::client_ip(&headers);
    let device_label = format_security_notice_source(None, None, audit_ip.as_deref());
    if let Err(err) = email_tokens::enqueue_password_changed_notice(&state.db, user_id, effective_app_base_url(&state, &snap), notice_method, &device_label, snap.mail.max_pending_jobs).await {
        tracing::warn!(%user_id, ?err, "failed to enqueue password_changed_notice after reset");
    }
    audit::log(&state.db, ws_id, Some(user_id), "auth.password_reset", "user", user_id.to_string(), json!({}), audit_ip).await;
    ok_json()
} }

async fn redeem_and_ensure_verified_workspace(state: &AppState, user_id: Uuid, default_chan: &str, audit_ip: Option<String>) {
    let redeemed = redeem_pending_invites_for_verified_user(state, user_id, audit_ip).await;
    let ws_res = match redeemed {
        Some(ref r) if !r.deferred_transient => db::ensure_default_workspace_for_verified_user_with_channel(&state.db, user_id, default_chan).await,
        _ => db::ensure_pending_default_workspace_for_verified_user_with_channel(&state.db, user_id, default_chan).await,
    };
    match ws_res {
        Ok(Some(ws)) => broadcast_invite_grant(state, ws.id, user_id).await,
        Ok(None) => {}
        Err(err) => tracing::warn!(%user_id, error = ?err, "post-verification default workspace check failed"),
    }
}

user_ep! { send_email_verification(st, uid, headers) -> Json<Value> {
    let status = db::find_user_email_status(&st.db, uid).await?.ok_or(ApiError::Unauthorized)?;
    if status.is_verification_blocked() {
        return Err(bad_req("recovery_email_required", "请先联系管理员绑定新的恢复邮箱后再验证"));
    }
    let snap = st.runtime.load();
    if status.email_verified {
        redeem_and_ensure_verified_workspace(&st, uid, &snap.auth.default_channel_name, audit::client_ip(&headers)).await;
        return Ok(Json(json!({ "ok": true, "already_verified": true })));
    }
    let uid_key = uid.to_string();
    let cd_peek = peek_rate(&st, "email_verify_send", &uid_key, 1, 60).await;
    if !cd_peek.allowed {
        return Err(ApiError::rate_limited(cd_peek.retry_after));
    }
    let hr_peek = peek_rate(&st, "email_verify_send_hourly", &uid_key, 5, 3600).await;
    if !hr_peek.allowed {
        return Err(ApiError::rate_limited(hr_peek.retry_after));
    }
    email_tokens::preflight_email_verification_send(&st.db, uid).await?;
    email_tokens::enqueue_email_verification_with_limit(&st.db, effective_app_base_raw(&st, &snap), uid, snap.mail.max_pending_jobs).await?;
    let _ = enforce_rate(&st, "email_verify_send", &uid_key, 1, 60).await;
    let _ = enforce_rate(&st, "email_verify_send_hourly", &uid_key, 5, 3600).await;
    Ok(Json(json!({ "ok": true, "already_verified": false })))
} }

async fn redeem_pending_invites_for_verified_user(state: &AppState, user_id: Uuid, audit_ip: Option<String>) -> Option<invites::PendingRedeemResult> {
    let snap = state.runtime.load();
    let result = match tokio::time::timeout(Duration::from_secs(4), invites::accept_pending_for_verified_user(&state.db, user_id, &snap.plans)).await {
        Ok(Ok(res)) => res,
        Ok(Err(err)) => {
            tracing::warn!(%user_id, error = ?err, "opportunistic pending invite redemption failed");
            return None;
        }
        Err(_) => {
            tracing::warn!(%user_id, "opportunistic pending invite redemption timed out");
            return None;
        }
    };
    for (ws, joined) in &result.accepted {
        if *joined {
            invites::audit_acceptance(&state.db, ws.id, user_id, audit_ip.clone()).await;
            broadcast_invite_grant(state, ws.id, user_id).await;
        }
    }
    Some(result)
}

raw_ep! { verify_email(state, headers; Json(body): Json<EmailVerifyRequest>) -> Json<Value> {
    enforce_rate(&state, "email_verify_confirm", &request_ip(&headers), 10, 60).await?;
    let looks_short_non_link = !body.token.contains("://")
        && !body.token.contains("token=")
        && body.token.trim().len() < 32;
    let use_otp = email_tokens::looks_like_otp(&body.token)
        || (headers.get(AUTHORIZATION).is_some() && looks_short_non_link);
    let user_id = if use_otp {
        let uid = require_user(&headers, &state).await?;
        email_tokens::verify_email_otp(&state.db, uid, &body.token).await?
    } else {
        email_tokens::verify_email_token(&state.db, &body.token).await?
    };
    let default_chan = state.runtime.load().auth.default_channel_name.clone();
    redeem_and_ensure_verified_workspace(&state, user_id, &default_chan, audit::client_ip(&headers)).await;
    ok_json()
} }

user_ep! { me(st, uid, headers) -> Json<Value> {
    let user = db::find_user_by_id(&st.db, uid).await?.ok_or(ApiError::Unauthorized)?;
    if user.email_verified {
        let _ = redeem_pending_invites_for_verified_user(&st, uid, audit::client_ip(&headers)).await;
    }
    let mut workspaces = db::workspaces_for_user(&st.db, uid).await?;
    if user.email_verified && workspaces.is_empty() {
        let default_chan = st.runtime.load().auth.default_channel_name.clone();
        if let Ok(Some(ws)) = db::ensure_pending_default_workspace_for_verified_user_with_channel(&st.db, uid, &default_chan).await {
            broadcast_invite_grant(&st, ws.id, uid).await;
            workspaces.push(ws);
        }
    }
    let snap = st.runtime.load();
    let messaging_limits = json!({
        "max_message_chars": snap.messaging.max_message_chars,
        "max_draft_chars": snap.messaging.max_draft_chars,
        "max_attachments_per_msg": snap.messaging.max_attachments_per_msg,
    });
    Ok(Json(json!({ "user": user, "workspaces": workspaces, "messaging_limits": messaging_limits })))
} }

user_ep! { update_me(st, uid, headers; Json(body): Json<PatchMeRequest>) -> Json<Value> {
    let display_name = body.display_name.as_deref().map(db::normalize_display_name).transpose()?;
    let title_patch = match body.title {
        None => None,
        Some(None) => Some(None),
        Some(Some(raw)) => Some(db::normalize_title(&raw)?),
    };
    let max_avatar = st.runtime.load().storage.max_avatar_size_mb.clamp(1, 20) * 1024 * 1024;
    let user = db::update_user_profile_with_max_avatar(
        &st.db, uid, display_name.as_deref(), body.avatar_file_id, title_patch.as_ref().map(|i| i.as_deref()), max_avatar,
    ).await?;
    audit_log!(&st, &headers, None, Some(uid), "user.profile_updated", "user", uid, jmap! { "display_name": user.display_name, "avatar_file_id": user.avatar_file_id, "title": user.title });
    publish_user_profile_updated(&st, &user).await;
    Ok(Json(json!({ "user": user })))
} }

fn effective_app_base_raw<'a>(state: &'a AppState, snap: &'a crate::dynamic_config::RuntimeSnapshot) -> &'a str {
    if !snap.release.app_base_url.trim().is_empty() { &snap.release.app_base_url } else { &state.app_base_url }
}

fn effective_app_base_url<'a>(state: &'a AppState, snap: &'a crate::dynamic_config::RuntimeSnapshot) -> &'a str {
    effective_app_base_raw(state, snap).trim().trim_end_matches('/')
}

fn format_security_notice_source(device_name: Option<&str>, platform: Option<&str>, ip: Option<&str>) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(name) = trim_non_empty(device_name) {
        parts.push(name.chars().take(48).collect());
    }
    if let Some(plat) = trim_non_empty(platform) {
        let pretty = match plat.to_ascii_lowercase().as_str() {
            "ios" => "iOS", "android" => "Android", "macos" => "macOS",
            "windows" => "Windows", "linux" => "Linux", "web" => "Web", _ => plat,
        };
        if !parts.iter().any(|p| p.eq_ignore_ascii_case(pretty)) {
            parts.push(pretty.chars().take(24).collect());
        }
    }
    let device = if parts.is_empty() { "OarChat 客户端".to_string() } else { parts.join(" · ") };
    match trim_non_empty(ip) {
        Some(ip_str) => format!("{device} ({ip_str})"),
        None => device,
    }
}

sess_ep! { send_password_change_code(st, sess, headers) -> Json<PasswordChangeCodeResponse> {
    if st.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_disabled",
            "在线演示沙盒模式已关闭修改密码功能",
        ));
    }
    let uid = sess.user_id;
    enforce_rate(&st, "password-change-code", &uid.to_string(), 5, 3600).await?;
    let res = email_tokens::request_password_change_code(&st.db, &dynamic_mailer(&st), uid).await?;
    audit_log!(&st, &headers, None, Some(uid), "user.password_change_code_sent", "user", uid, json!({ "expires_in_seconds": res.expires_in_seconds }));
    Ok(Json(PasswordChangeCodeResponse { ok: true, email: res.email, expires_in_seconds: res.expires_in_seconds, cooldown_seconds: res.cooldown_seconds }))
} }

raw_ep! { change_password(state, headers; Json(body): Json<ChangePasswordRequest>) -> Json<Value> {
    if state.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_disabled",
            "在线演示沙盒模式已关闭修改密码功能",
        ));
    }
    let bearer = bearer_token(&headers).ok_or(ApiError::Unauthorized)?;
    let auth_session = require_session(&headers, &state).await?;
    let user_id = auth_session.user_id;
    enforce_rate(&state, "password-change", &user_id.to_string(), 10, 3600).await?;
    let user_state = db::user_credentials_and_email_for_change(&state.db, user_id).await?.ok_or(ApiError::Unauthorized)?;
    if user_state.token_version != auth_session.token_version {
        return Err(ApiError::Unauthorized);
    }
    if matches!(user_state.password_hash.as_str(), "!oauth" | "!recovery") {
        return Err(bad_req("password_not_set", "当前账号尚未设置本地密码，请通过「忘记密码」设置初始密码"));
    }
    if !user_state.email_verified {
        return Err(bad_req("email_not_verified", "请先验证你的邮箱后再修改密码"));
    }
    {
        let mut sso_tx = state.db.begin().await?;
        let sso_blocked = crate::sso::is_local_password_blocked_for_user_in_tx(
            &mut sso_tx,
            user_id,
            &user_state.email_lower,
            &user_state.password_hash,
        )
        .await?;
        sso_tx.commit().await?;
        if sso_blocked {
            return Err(ApiError::forbidden(
                "sso_enforced",
                "该企业账号受企业 SSO 策略保护，无法修改本地密码",
            ));
        }
    }
    let normalized_code = email_tokens::validate_otp_format(&body.verification_code)?;
    if !verify_password_for_state(&state, &body.current_password, &user_state.password_hash).await? {
        return Err(bad_req("invalid_credentials", "当前密码不正确"));
    }
    let snap = state.runtime.load();
    validate_password_with_policy(&body.new_password, snap.auth.min_password_chars, snap.auth.block_weak_passwords)?;
    if body.new_password == body.current_password {
        return Err(bad_req("password_unchanged", "新密码不能与当前密码相同"));
    }
    let otp_token_id = email_tokens::precheck_password_change_otp(&state.db, user_id, &normalized_code).await?;
    let new_hash = hash_password_for_state(&state, &body.new_password).await?;
    if crate::auth::is_token_revoked(&state, &bearer).await? {
        return Err(ApiError::Unauthorized);
    }
    let audit_ip = audit::client_ip(&headers);
    let meta = session_metadata_from_request(&headers, body.device_name.as_deref(), body.platform.as_deref(), audit_ip.clone());
    let snap = state.runtime.load();
    let (token_version, issued) = db::change_password_with_otp(
        &state.db, user_id, user_state.token_version, &user_state.password_hash, &new_hash,
        otp_token_id, &normalized_code, auth_session.session_id, &snap.active_jwt_secret,
        crate::auth::access_token_ttl_seconds(&snap), snap.auth.refresh_token_ttl_days, snap.auth.refresh_token_sliding, &meta,
    ).await?;
    let device_label = format_security_notice_source(Some(&meta.device_name), Some(&meta.platform), audit_ip.as_deref());
    if let Err(err) = email_tokens::enqueue_password_changed_notice(&state.db, user_id, effective_app_base_url(&state, &snap), "email_otp", &device_label, snap.mail.max_pending_jobs).await {
        tracing::warn!(%user_id, ?err, "failed to enqueue password_changed_notice");
    }
    publish_event(&state, json!({ "type": "session.revoked", "target_user_id": user_id, "min_token_version": token_version, "reason": "password_changed" })).await;
    audit::log(&state.db, None, Some(user_id), "user.password_changed", "user", user_id.to_string(), json!({ "session_id": issued.session_id, "verified_by": "email_otp" }), audit_ip).await;
    Ok(Json(json!(RefreshTokenResponse {
        token: issued.token, refresh_token: issued.refresh_token, session_id: issued.session_id,
        expires_at: issued.expires_at, refresh_expires_at: issued.refresh_expires_at,
    })))
} }

sess_ep! { list_my_sessions(st, s) -> Json<Vec<UserSessionDto>> {
    let mut sessions = list_active_sessions(&st.db, s.user_id, s.session_id).await?;
    if st.demo_sandbox_mode {
        sessions.retain(|item| item.current);
        for item in &mut sessions {
            item.last_ip = None;
        }
    }
    Ok(Json(sessions))
} }

sess_ep! { revoke_my_session(st, session, headers; Path(target_sid): Path<Uuid>) -> Json<Value> {
    if st.demo_sandbox_mode && session.session_id != Some(target_sid) {
        return Err(ApiError::forbidden(
            "demo_sandbox_disabled",
            "在线演示沙盒仅允许退出当前访客会话",
        ));
    }
    if !revoke_user_session(&st, session.user_id, target_sid).await? {
        return Err(ApiError::NotFound);
    }
    if session.session_id == Some(target_sid)
        && let Some(token) = bearer_token(&headers)
    {
        let _ = revoke_token_with_session(&st, &token).await?;
    }
    publish_event(&st, json!({ "type": "session.revoked", "target_user_id": session.user_id, "session_id": target_sid, "reason": "session_revoked" })).await;
    audit_log!(&st, &headers, None, Some(session.user_id), "auth.session_revoked", "user_session", target_sid, json!({ "session_id": target_sid }));
    ok_json()
} }

sess_ep! { revoke_my_other_sessions(st, session, headers) -> Json<Value> {
    if st.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_disabled",
            "在线演示沙盒已禁用批量踢出其他访客会话",
        ));
    }
    let current_sid = session.session_id.ok_or_else(|| bad_req("session_unmanaged", "当前登录凭证不支持单会话管理，请重新登录"))?;
    let revoked_ids = revoke_other_user_sessions(&st, session.user_id, current_sid).await?;
    for sid in &revoked_ids {
        publish_event(&st, json!({ "type": "session.revoked", "target_user_id": session.user_id, "session_id": sid, "reason": "session_revoked" })).await;
    }
    audit_log!(&st, &headers, None, Some(session.user_id), "auth.other_sessions_revoked", "user", session.user_id, json!({ "revoked_count": revoked_ids.len() }));
    Ok(Json(json!({ "ok": true, "revoked_count": revoked_ids.len() })))
} }

user_ep! { get_preferences(st, uid) -> Json<Value> { Ok(Json(preferences::response(preferences::get(&st.db, uid).await?))) } }

user_ep! { patch_preferences(st, uid, headers; body: Bytes) -> Json<Value> {
    let patch = preferences::parse_patch(&body)?;
    let (prev_data, prefs) = preferences::patch_returning_previous(&st.db, uid, &patch).await?;
    let (was_vis, is_vis) = (preferences::show_online_status(&prev_data), preferences::show_online_status(&prefs.data));
    let (was_cons, is_cons) = (preferences::export_dm_consent(&prev_data), preferences::export_dm_consent(&prefs.data));
    if (was_vis != is_vis || was_cons != is_cons)
        && let Ok(workspaces) = db::workspaces_for_user(&st.db, uid).await
    {
        if was_vis != is_vis {
            let ws_ids: HashSet<Uuid> = workspaces.iter().map(|w| w.id).collect();
            let online = presence::are_online_batch_state(&st, &[uid]).await.ok().and_then(|m| m.get(&uid).copied()).unwrap_or(false);
            if online {
                if !is_vis {
                    publish_presence_raw(&st, uid, &ws_ids, "offline", Utc::now()).await;
                } else {
                    publish_presence(&st, uid, &ws_ids, "online", Utc::now()).await;
                }
            }
        }
        if was_cons != is_cons {
            let act = if is_cons { "user.export_consent.enabled" } else { "user.export_consent.disabled" };
            for ws in &workspaces {
                audit_log!(&st, &headers, Some(ws.id), Some(uid), act, "user", uid, json!({ "export_dm_consent": is_cons }));
            }
            if was_cons && !is_cons
                && let Err(err) = exports::invalidate_migration_exports_for_revoked_consent(&st, uid).await
            {
                tracing::warn!(%uid, ?err, "failed to invalidate migration export archives after DM consent withdrawal");
            }
        }
    }
    Ok(Json(preferences::response(prefs)))
} }

user_ep! { channel_notification_preferences(st, uid; Query(q): Query<ChannelNotificationPreferencesQuery>) -> Json<Vec<ChannelNotificationPreferenceDto>> {
    Ok(Json(db::channel_notification_preferences(&st.db, q.workspace_id, uid).await?))
} }

user_ep! { set_channel_notification_level(st, uid; Path(channel_id): Path<Uuid>, Json(body): Json<SetChannelNotificationLevelRequest>) -> Json<Value> {
    if !db::valid_notify_level(&body.level) {
        return Err(bad_req("invalid_notify_level", "通知级别不合法"));
    }
    if !db::set_channel_notification_level(&st.db, channel_id, uid, &body.level).await? {
        return Err(ApiError::Forbidden);
    }
    Ok(Json(json!({ "channel_id": channel_id, "notify_level": body.level })))
} }

async fn get_vapid_public_key(State(st): St) -> Json<VapidPublicKeyResponse> {
    let snap = st.runtime.load();
    Json(push::vapid_public_key_response(&snap))
}

sess_ep! { list_my_push_devices(st, s) -> Json<Vec<PushDeviceDto>> {
    let kids = crate::auth::valid_jwt_kids(&st.runtime.load());
    Ok(Json(push::list_user_push_devices(&st.db, s.user_id, &kids).await?))
} }
sess_ep! { register_push_device(st, s; Json(b): Json<RegisterPushDeviceRequest>) -> Json<PushDeviceDto> {
    if st.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_disabled",
            "在线演示沙盒已禁用推送设备注册",
        ));
    }
    Ok(Json(push::register_device(&st.db, &st.runtime, &s, &b).await?))
} }
sess_ep! { unregister_push_device(st, s; Json(b): Json<UnregisterPushDeviceRequest>) -> Json<Value> {
    if st.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_disabled",
            "在线演示沙盒已禁用推送设备管理",
        ));
    }
    Ok(Json(json!({ "ok": true, "removed": push::unregister_device(&st.db, &s, &b).await? })))
} }
sess_ep! { test_my_push_device(st, s; Json(b): Json<TestPushDeviceRequest>) -> Json<TestPushDeviceResponse> {
    if st.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_push_test_disabled",
            "Push endpoint tests are disabled in the live demo sandbox",
        ));
    }
    enforce_rate(&st, "push_device_test", &s.user_id.to_string(), 10, 60).await?;
    Ok(Json(push::test_push_device(&st, &s, &b).await?))
} }

user_ep! { workspaces(st, uid, headers) -> Json<Vec<WorkspaceDto>> {
    let _ = redeem_pending_invites_for_verified_user(&st, uid, audit::client_ip(&headers)).await;
    let mut list = db::workspaces_for_user(&st.db, uid).await?;
    if list.is_empty() {
        let default_chan = st.runtime.load().auth.default_channel_name.clone();
        if let Some(ws) = db::ensure_pending_default_workspace_for_verified_user_with_channel(&st.db, uid, &default_chan).await? {
            broadcast_invite_grant(&st, ws.id, uid).await;
            list.push(ws);
        }
    }
    Ok(Json(list))
} }

user_ep! { create_workspace(st, uid, headers; Json(body): Json<CreateWorkspaceRequest>) -> (StatusCode, Json<WorkspaceDto>) {
    if st.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_disabled",
            "在线演示沙盒模式已关闭新建工作区功能",
        ));
    }
    enforce_rate(&st, "workspace_create", &uid.to_string(), 10, 300).await?;
    let snap = st.runtime.load();
    let max_free_ws = if snap.plans.is_self_hosted_unrestricted(snap.billing.enabled) {
        -1
    } else {
        snap.auth.max_free_workspaces_per_user
    };
    let require_verify = snap.auth.require_verify_for_create_ws
        || (st.is_deployed_env() && !snap.billing.enabled);
    let ws = db::create_workspace_for_user(
        &st.db, uid, &body.name, &snap.auth.default_channel_name,
        require_verify, max_free_ws,
    ).await?;
    broadcast_invite_grant(&st, ws.id, uid).await;
    audit_log!(&st, &headers, Some(ws.id), Some(uid), "workspace.create", "workspace", ws.id, json!({ "name": ws.name, "slug": ws.slug }));
    Ok((StatusCode::CREATED, Json(ws)))
} }

user_ep! { update_workspace(st, uid, headers; Path(ws_id): Path<Uuid>, Json(body): Json<PatchWorkspaceRequest>) -> Json<WorkspaceDto> {
    // Key by authenticated actor (not untrusted path workspace_id) so callers cannot
    // flood arbitrary workspace UUIDs to create unbounded rate-limit buckets before auth.
    enforce_rate(&st, "workspace_update", &uid.to_string(), 20, 60).await?;
    let (ws, prev_name) = db::rename_workspace(&st.db, ws_id, uid, body.name.as_deref(), audit::client_ip(&headers)).await?;
    if prev_name.is_some() {
        publish_event(&st, json!({ "type": "workspace.updated", "workspace_id": ws.id, "workspace": ws })).await;
    }
    Ok(Json(ws))
} }

user_ep! { channels(st, uid; Path(workspace_id): Path<Uuid>) -> Json<Vec<ChannelDto>> {
    let default_chan = st.runtime.load().auth.default_channel_name.clone();
    let mut list = db::channels_for_user_with_default(&st.db, workspace_id, uid, &default_chan).await?;
    enrich_direct_participants(&st, &mut list).await;
    Ok(Json(list))
} }

async fn enrich_direct_participants(state: &AppState, channels: &mut [ChannelDto]) {
    let ids: Vec<Uuid> = channels.iter().filter(|c| c.kind == "direct").flat_map(|c| c.participants.iter().map(|p| p.id)).collect();
    if ids.is_empty() { return; }
    let (online_map, hidden) = online_and_hidden(state, &ids, "direct_participants").await;
    for ch in channels.iter_mut().filter(|c| c.kind == "direct") {
        for p in &mut ch.participants {
            p.online = !hidden.contains(&p.id) && online_map.get(&p.id).copied().unwrap_or(false);
        }
    }
}

user_ep! { create_direct_channel(st, uid; Json(body): Json<CreateDirectChannelRequest>) -> (StatusCode, Json<ChannelDto>) {
    let max_dm = st.runtime.load().messaging.max_dm_participants;
    let mut ch = db::create_direct_channel_with_limit(&st.db, body.workspace_id, uid, &body.user_ids, max_dm).await?;
    enrich_direct_participants(&st, std::slice::from_mut(&mut ch)).await;
    for p in &ch.participants {
        publish_event(&st, json!({ "type": "channel.granted", "channel_id": ch.id, "workspace_id": ch.workspace_id, "target_user_id": p.id })).await;
    }
    Ok((StatusCode::CREATED, Json(ch)))
} }

user_ep! { messages(st, uid; Path(channel_id): Path<Uuid>, Query(q): Query<MessageQuery>) -> Json<MessagePageDto> {
    Ok(Json(messages::list_messages(&st.db, channel_id, uid, q.before_seq, q.after_seq, q.limit.unwrap_or(50)).await?))
} }

#[allow(clippy::too_many_arguments)]
fn prepare_message_content(
    snap: &crate::dynamic_config::RuntimeSnapshot,
    text: &str,
    attachments: Option<&[AttachmentRequest]>,
    blocks: Option<&[Value]>,
    mention_user_ids: &[Uuid],
    mention_all: bool,
    reply_to_message_id: Option<Uuid>,
    meeting: Option<&MeetingCardDto>,
    notebook_card: Option<&NotebookCardDto>,
    card: Option<&StructuredCardDto>,
    internal_only: bool,
) -> ApiResult<Value> {
    if blocks.is_some_and(|b| !b.is_empty()) && !snap.release.flag_declarative_blocks_v2 {
        return Err(bad_req("feature_disabled", "声明式卡片功能当前已关闭"));
    }
    let resolved_meeting = crate::models::resolve_meeting_card(text, meeting)?;
    let effective_text = resolved_meeting
        .as_ref()
        .map_or(text, |(fallback, _)| fallback.as_str());
    let mut content = crate::models::normalize_body_full_with_limits_and_card(
        effective_text,
        attachments.unwrap_or(&[]),
        blocks,
        notebook_card.is_some() || card.is_some(),
        snap.messaging.max_message_chars,
        snap.messaging.max_attachments_per_msg,
    )?;
    if let Some((_, ref card)) = resolved_meeting {
        crate::models::attach_meeting_card(&mut content, card);
    }
    if let Some(card) = notebook_card {
        if card.scope != "channel" || card.key_epoch < 1 {
            return Err(bad_req("invalid_notebook_card", "笔记卡片作用域或密钥纪元无效"));
        }
        crate::models::attach_notebook_card(&mut content, card);
    }
    if let Some(scard) = card {
        if scard
            .callback_url
            .as_deref()
            .is_some_and(|u| !u.trim().is_empty())
        {
            return Err(ApiError::forbidden(
                "card_callback_url_forbidden",
                "普通用户消息不允许设置卡片回调 URL，请通过 Bot、Webhook 或自定义斜杠命令发送",
            ));
        }
        if scard.resolved.is_some() {
            return Err(bad_req(
                "card_resolved_forbidden",
                "新发送的卡片不能预置已完成状态",
            ));
        }
        crate::models::attach_structured_card(&mut content, scard)?;
    }
    crate::models::attach_internal_only(&mut content, internal_only);
    crate::models::attach_mention_user_ids(&mut content, mention_user_ids);
    crate::models::attach_mention_all(&mut content, mention_all);
    crate::models::attach_reply_to_message_id(&mut content, reply_to_message_id);
    Ok(content)
}

fn prepare_rest_message_content(snap: &crate::dynamic_config::RuntimeSnapshot, b: &SendMessageRequest) -> ApiResult<Value> {
    prepare_message_content(
        snap, &b.text, b.attachments.as_deref(), b.blocks.as_deref(),
        &b.mention_user_ids, b.mention_all, b.reply_to_message_id, b.meeting.as_ref(),
        b.notebook_card.as_ref(), b.card.as_ref(), b.internal_only,
    )
}

async fn send_message_or_reply(
    state: &AppState,
    user_id: Uuid,
    channel_id: Uuid,
    parent_id: Option<Uuid>,
    body: SendMessageRequest,
    content: Value,
) -> ApiResult<(StatusCode, Json<MessageDto>)> {
    enforce_message_rate(state, user_id, channel_id).await?;
    if let Some(ref card) = body.notebook_card {
        notebook::validate_notebook_card_for_channel(&state.db, user_id, channel_id, card).await?;
    }
    let client_msg_id = body.client_msg_id.unwrap_or_else(Uuid::new_v4);
    let outcome = messages::create_message_detailed(&state.db, channel_id, user_id, client_msg_id, content, parent_id).await?;
    if outcome.created {
        publish_message(
            state,
            &outcome.message,
            &outcome.direct_mentions,
            outcome.parent_reply_count,
            outcome.workspace_id,
            &outcome.channel_kind,
            &outcome.unhidden_members,
            &outcome.suppressed_user_ids,
        )
        .await;
    }
    Ok((StatusCode::CREATED, Json(outcome.message)))
}

user_ep! { send_message_rest(st, uid; Path(channel_id): Path<Uuid>, Json(body): Json<SendMessageRequest>) -> (StatusCode, Json<MessageDto>) {
    let content = prepare_rest_message_content(&st.runtime.load(), &body)?;
    send_message_or_reply(&st, uid, channel_id, None, body, content).await
} }

user_ep! { mentions(st, uid; Query(q): Query<MentionQuery>) -> Json<Vec<MentionDto>> {
    Ok(Json(messages::list_mentions_in_workspace(&st.db, uid, q.unread_only.unwrap_or(false), q.workspace_id).await?))
} }

user_ep! { threads(st, uid; Query(q): Query<WorkspaceFilterQuery>) -> Json<Vec<ThreadSummaryDto>> {
    Ok(Json(messages::list_threads_in_workspace(&st.db, uid, q.workspace_id).await?))
} }

user_ep! { mark_thread_read(st, uid; Path(root_id): Path<Uuid>, Json(body): Json<ReadRequest>) -> Json<ThreadReadReceiptDto> {
    let r = messages::mark_thread_read(&st.db, root_id, uid, body.seq).await?;
    publish_event(&st, json!({
        "type": "thread.read",
        "root_message_id": r.root_message_id,
        "user_id": r.user_id,
        "last_read_seq": r.last_read_seq,
    })).await;
    Ok(Json(r))
} }

user_ep! { mark_all_threads_read(st, uid; Json(body): Json<MarkAllThreadsReadRequest>) -> Json<MarkAllThreadsReadResponse> {
    enforce_rate(&st, "threads_read_all", &uid.to_string(), 15, 60).await?;
    if body.root_message_ids.as_ref().is_some_and(|ids| ids.len() > 500) || body.cursors.as_ref().is_some_and(|cs| cs.len() > 500) {
        return Err(bad_req("too_many_thread_ids", "单次最多标记 500 个话题串为已读"));
    }
    let (res, newly_marked_cursors) = messages::mark_all_threads_read_detailed(
        &st.db, uid, body.workspace_id, body.root_message_ids.as_deref(),
        body.cursors.as_deref(), body.include_unlisted, body.unlisted_before,
    ).await?;
    // Only fan out WS events for cursors that actually advanced (`newly_marked == true`),
    // and cap per-request fan-out so a bulk read-all can never saturate `broadcast::channel(2048)`.
    const MAX_THREAD_READ_WS_FANOUT: usize = 64;
    for c in newly_marked_cursors.iter().take(MAX_THREAD_READ_WS_FANOUT) {
        publish_event(&st, json!({
            "type": "thread.read",
            "root_message_id": c.root_message_id,
            "user_id": uid,
            "last_read_seq": c.last_read_seq,
        })).await;
    }
    Ok(Json(res))
} }

user_ep! { workspace_files(st, uid; Query(q): Query<FileListQuery>) -> Json<Vec<FileDto>> {
    let ws_id = match q.workspace_id {
        Some(id) => id,
        None => files::default_workspace_for_user(&st.db, uid).await?,
    };
    let filter = files::WorkspaceFileFilter {
        channel_id: q.channel_id, uploader_id: q.uploader_id, query: q.q,
        limit: q.limit, offset: q.offset, cursor_created_at: q.cursor_created_at, cursor_id: q.cursor_id,
    };
    Ok(Json(files::list_workspace_files_filtered(&st.db, ws_id, uid, &filter).await?))
} }

user_ep! { presign_file(st, uid, headers; Json(body): Json<PresignFileRequest>) -> Json<PresignFileResponse> {
    if st.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_upload_disabled",
            "在线演示沙盒已禁用文件上传，如需体验完整附件功能请开启 14 天免费试用",
        ));
    }
    let snap = st.runtime.load();
    enforce_rate(&st, "file_presign", &uid.to_string(), snap.ratelimit.upload_per_user_min.max(30), 60).await?;
    let global_max = snap.storage.max_file_size_mb * 1024 * 1024;
    let max_avatar = snap.storage.max_avatar_size_mb.clamp(1, 20) * 1024 * 1024;
    files::validate_file_with_policy(&body.name, &body.mime, body.size, global_max, &snap.storage.blocked_extensions)?;
    let checksum = files::normalize_checksum(body.checksum.as_deref())?;
    let purpose = files::normalize_file_purpose(body.purpose.as_deref())?;
    if purpose == files::FILE_PURPOSE_AVATAR {
        let norm_mime = files::normalize_mime(&body.mime, &body.name)?;
        files::validate_avatar_metadata_with_max(&norm_mime, body.size, true, max_avatar)?;
    }
    let workspace_id = match body.workspace_id {
        Some(id) => { files::ensure_workspace_member(&st.db, id, uid).await?; id }
        None => files::default_workspace_for_user(&st.db, uid).await?,
    };
    let loc = st.upload_storage_location_for_request(&headers);
    if body.allow_instant_reuse
        && !checksum.is_empty()
        && let Ok(storage) = st.resolve_storage_for_location(&loc).await
        && let Some(reused) = files::try_instant_reuse_file_with_quota(
            &st.db,
            storage.as_ref(),
            workspace_id,
            uid,
            &body.name,
            &body.mime,
            body.size,
            &checksum,
            &snap.plans,
            global_max,
            max_avatar,
            snap.billing.extra_storage_pack_gb,
            &snap.storage.blocked_extensions,
            &loc,
            purpose,
        )
        .await?
    {
        return Ok(Json(PresignFileResponse {
            file_id: reused.file.id,
            upload_url: format!("/v1/files/{}/content", reused.file.id),
            expires_at: reused.file.presign_expires_at,
            direct_upload_url: None,
            direct_upload_lease: None,
            direct_upload_headers: None,
            instant_reused: true,
            width: reused.width,
            height: reused.height,
            thumbhash: reused.thumbhash,
            has_thumbnail: reused.has_thumbnail,
        }));
    }
    let file = files::create_file_with_quota(
        &st.db, workspace_id, uid, &body.name, &body.mime, body.size, &checksum, &snap.plans,
        global_max, max_avatar, snap.billing.extra_storage_pack_gb, &snap.storage.blocked_extensions,
        snap.storage.presign_ttl_minutes, &loc, purpose,
    ).await?;
    let (mut expires_at, mut direct_upload_url, mut direct_upload_lease, mut direct_upload_headers) =
        (file.presign_expires_at, None, None, None);
    if !file.checksum.is_empty()
        && let Ok(storage) = st.resolve_storage_for_location(&file.storage_location).await
        && storage.backend_kind() == "s3"
        && let Ok(df) = files::prepare_direct_upload_lease(&st.db, file.id, uid, snap.storage.presign_ttl_minutes).await
        && let Some(lease) = df.upload_lease
    {
        expires_at = df.presign_expires_at;
        if let Some(sup) = &df.superseded_object_key {
            let _ = storage.delete(sup).await;
            let _ = storage.delete(&files::thumbnail_object_key(sup)).await;
            files::spawn_deleted_storage_object_flush(st.clone());
        }
        let exp_secs = (df.presign_expires_at - Utc::now()).num_seconds().clamp(60, 86_400) as u64;
        let exp_size = u64::try_from(df.size.max(0)).unwrap_or(0);
        let safe_mime = crate::storage::safe_storage_content_type(&df.mime, Some(&file.name));
        match storage.presign_put(&df.object_key, exp_size, &safe_mime, &df.checksum, exp_secs) {
            Ok(Some(p)) => {
                direct_upload_url = Some(p.url);
                direct_upload_lease = Some(lease);
                if !p.headers.is_empty() {
                    direct_upload_headers = Some(p.headers);
                }
            }
            Ok(None) => {}
            Err(error) => tracing::warn!(?error, file_id = %file.id, "failed to generate presigned S3 PUT URL"),
        }
    }
    Ok(Json(PresignFileResponse {
        file_id: file.id, upload_url: format!("/v1/files/{}/content", file.id),
        expires_at, direct_upload_url, direct_upload_lease, direct_upload_headers,
        instant_reused: false, width: None, height: None, thumbhash: None, has_thumbnail: false,
    }))
} }

async fn analyze_small_raster_with_timeout(state: &AppState, source: Bytes) -> Option<files::ImageMetadata> {
    let sem = state.runtime.load().thumbnail_semaphore.clone();
    tokio::time::timeout(Duration::from_millis(500), async move {
        let permit = sem.acquire_owned().await.ok()?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            files::analyze_raster_image_metadata_fast(&source)
        }).await.ok().flatten()
    }).await.ok().flatten()
}

async fn probe_raster_dimensions_from_path_with_timeout(
    state: &AppState,
    path: std::path::PathBuf,
) -> Option<files::ImageMetadata> {
    let sem = state.runtime.load().thumbnail_semaphore.clone();
    tokio::time::timeout(Duration::from_millis(500), async move {
        let permit = sem.acquire_owned().await.ok()?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            files::probe_raster_image_dimensions_from_path(&path)
        })
        .await
        .ok()
        .flatten()
    })
    .await
    .ok()
    .flatten()
}

async fn verify_uploaded_object_checksum(
    storage: &Arc<dyn crate::storage::Storage>,
    object_key: &str,
    expected_hex: &str,
    expected_size: u64,
    prefetched: Option<&Bytes>,
) -> ApiResult<bool> {
    use sha2::Digest as _;
    let expected = expected_hex.trim();
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(false);
    }
    if let Some(bytes) = prefetched {
        if bytes.len() as u64 != expected_size {
            return Ok(false);
        }
        return Ok(files::checksum_hex(bytes).eq_ignore_ascii_case(expected));
    }
    let mut stream = storage
        .get_stream(object_key)
        .await
        .map_err(|_| bad_req("upload_incomplete", "文件尚未上传完成，请重试"))?;
    let mut hasher = sha2::Sha256::new();
    let mut total_read: u64 = 0;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(internal_err)?;
        total_read = total_read.saturating_add(chunk.len() as u64);
        if total_read > expected_size {
            return Ok(false);
        }
        hasher.update(&chunk);
    }
    if total_read != expected_size {
        return Ok(false);
    }
    let actual_hex = hex::encode(hasher.finalize());
    Ok(actual_hex.eq_ignore_ascii_case(expected))
}

user_ep! { complete_file_upload(state, user_id, headers; Path(file_id): Path<Uuid>, Json(body): Json<CompleteFileUploadRequest>) -> Json<CompleteFileUploadResponse> {
    let snap = state.runtime.load();
    let max_file_bytes = snap.storage.max_file_size_mb * 1024 * 1024;
    enforce_rate(&state, "upload", &user_id.to_string(), snap.ratelimit.upload_per_user_min, 60).await?;

    let file = match files::get_file_for_direct_complete(&state.db, file_id, user_id, body.lease).await? {
        files::DirectCompleteFile::AlreadyCompleted { file, width, height, thumbhash } => {
            return Ok(Json(CompleteFileUploadResponse { ok: true, file_id, size: file.size, checksum: file.checksum, width, height, thumbhash }));
        }
        files::DirectCompleteFile::Pending(f) => f,
    };
    let storage = state.resolve_storage_for_location(&file.storage_location).await?;
    let info = storage.head_object(&file.object_key).await.map_err(ApiError::Internal)?
        .ok_or_else(|| bad_req("upload_incomplete", "文件尚未上传完成，请重试"))?;
    if info.content_encoding.as_deref().is_some_and(|enc| !enc.eq_ignore_ascii_case("identity")) {
        let _ = storage.delete(&file.object_key).await;
        return Err(bad_req("invalid_upload_metadata", "不允许设置非常规 Content-Encoding"));
    }
    let expected_ct = crate::storage::safe_storage_content_type(&file.mime, Some(&file.name));
    if let Some(actual_ct) = info.content_type.as_deref() {
        let actual_base = actual_ct.split(';').next().unwrap_or("").trim();
        if crate::storage::is_active_web_content(actual_base, None)
            || (!actual_base.eq_ignore_ascii_case(&expected_ct)
                && !actual_base.eq_ignore_ascii_case("application/octet-stream")
                && !actual_base.eq_ignore_ascii_case("binary/octet-stream"))
        {
            let _ = storage.delete(&file.object_key).await;
            return Err(bad_req("invalid_upload_metadata", "上传对象的 Content-Type 与预签名信息不一致"));
        }
    }
    let max_allowed = u64::try_from(max_file_bytes.max(file.size).max(0)).unwrap_or(0);
    let expected_size = u64::try_from(file.size.max(0)).unwrap_or(u64::MAX);
    if info.size > max_allowed || info.size != expected_size {
        let _ = storage.delete(&file.object_key).await;
        return Err(bad_req("file_size_mismatch", "文件大小与预签名信息不一致"));
    }
    if let Some(actual_b64) = info.checksum_sha256.as_deref()
        && crate::storage::sha256_hex_to_base64(&file.checksum).ok().as_deref() != Some(actual_b64)
    {
        let _ = storage.delete(&file.object_key).await;
        return Err(bad_req("checksum_invalid", "checksum 不匹配"));
    }

    let is_raster = files::is_raster_thumbnail_mime(&file.mime);
    let mut prefetched_small: Option<Bytes> = None;
    if is_raster && file.size > 0 && file.size <= 2 * 1024 * 1024 {
        let (st_cl, key_cl) = (storage.clone(), file.object_key.clone());
        if let Ok(Ok(raw)) = tokio::time::timeout(Duration::from_millis(500), async move {
            st_cl.get(&key_cl).await
        }).await {
            prefetched_small = Some(Bytes::from(raw));
        }
    }

    // When the object store does not return `x-amz-checksum-sha256` on HEAD (e.g. COS/OSS
    // fallback omitting `x-amz-checksum-mode`), compute SHA-256 server-side before trusting
    // or decoding the uploaded payload.
    if info.checksum_sha256.is_none() && !file.checksum.is_empty() {
        let matched = verify_uploaded_object_checksum(
            &storage,
            &file.object_key,
            &file.checksum,
            expected_size,
            prefetched_small.as_ref(),
        )
        .await?;
        if !matched {
            let _ = storage.delete(&file.object_key).await;
            return Err(bad_req("checksum_invalid", "checksum 不匹配"));
        }
    }

    let image_meta = if is_raster {
        let client_dims = files::sanitize_client_image_dimensions(body.width, body.height);
        if let Some(ref shared) = prefetched_small {
            analyze_small_raster_with_timeout(&state, shared.clone())
                .await
                .or(client_dims)
        } else {
            client_dims
        }
    } else if files::is_video_thumbnail_mime(&file.mime) {
        files::sanitize_client_image_dimensions(body.width, body.height)
    } else {
        None
    };

    let finish_snap = state.runtime.load();
    let mut finish_plans = finish_snap.plans.clone();
    finish_plans.self_hosted_unrestricted = finish_snap
        .plans
        .is_self_hosted_unrestricted(finish_snap.billing.enabled);
    let finish_gmax = finish_snap.storage.max_file_size_mb * 1024 * 1024;
    if let Err(err) = files::finish_upload_with_image_meta_and_quota(
        &state.db,
        file_id,
        user_id,
        body.lease,
        file.size,
        &file.checksum,
        image_meta.as_ref(),
        Some(&finish_plans),
        finish_gmax,
        finish_snap.billing.extra_storage_pack_gb,
    )
    .await
    {
        if err.code() == "storage_quota_exceeded" {
            files::spawn_deleted_storage_object_flush(state.clone());
            return Err(err);
        }
        if let Ok(files::DirectCompleteFile::AlreadyCompleted { file: c, width, height, thumbhash }) =
            files::get_file_for_direct_complete(&state.db, file_id, user_id, body.lease).await
        {
            return Ok(Json(CompleteFileUploadResponse { ok: true, file_id, size: c.size, checksum: c.checksum, width, height, thumbhash }));
        }
        return Err(err);
    }

    if is_raster && file.size > 0 && file.size <= 64 * 1024 * 1024 {
        spawn_raster_thumbnail_prewarm(state.clone(), storage.clone(), file_id, file.object_key.clone(), file.storage_location.clone(), prefetched_small);
    }
    audit_log!(&state, &headers, Some(file.workspace_id), Some(user_id), "file.upload", "file", file_id, jmap! { "mime": file.mime, "size": file.size, "direct": true });

    let (width, height, thumbhash) = match image_meta {
        Some(m) => {
            let (w, h) = if m.width > 0 && m.height > 0 { (Some(m.width), Some(m.height)) } else { (None, None) };
            (w, h, m.thumbhash.filter(|s| !s.is_empty()))
        }
        None => (None, None, None),
    };
    Ok(Json(CompleteFileUploadResponse { ok: true, file_id, size: file.size, checksum: file.checksum, width, height, thumbhash }))
} }

struct TempSpoolGuard(std::path::PathBuf);
impl Drop for TempSpoolGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

struct AbortTaskOnDrop(tokio::task::JoinHandle<()>);
impl Drop for AbortTaskOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

user_ep! { upload_file(state, user_id, headers; Path(file_id): Path<Uuid>, request_body: Body) -> Json<Value> {
    use sha2::Digest as _;
    use std::sync::atomic::{AtomicU64, Ordering};
    use tokio::io::AsyncWriteExt as _;

    if state.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_upload_disabled",
            "在线演示沙盒已禁用文件上传，如需体验完整附件功能请开启 14 天免费试用",
        ));
    }
    let snap = state.runtime.load();
    let max_file_bytes = snap.storage.max_file_size_mb * 1024 * 1024;
    enforce_rate(&state, "upload", &user_id.to_string(), snap.ratelimit.upload_per_user_min, 60).await?;
    let file = files::claim_upload(&state.db, file_id, user_id).await?;
    // X-86facafb49: `claim_upload` transactionally enqueues any superseded direct-upload object
    // key into `deleted_storage_objects`; kick off an immediate flush BEFORE any early return
    // (storage resolution or spool reservation failure).
    if file.superseded_object_key.is_some() {
        files::spawn_deleted_storage_object_flush(state.clone());
    }
    let lease = file.upload_lease.ok_or_else(|| internal_err(anyhow::anyhow!("upload claim did not return a lease")))?;
    let storage = match state.resolve_storage_for_location(&file.storage_location).await {
        Ok(s) => s,
        Err(err) => {
            let _ = files::release_upload(&state.db, file_id, lease).await;
            return Err(err);
        }
    };
    let spool_path = state.files_dir.join(format!("upload-spool-{file_id}-{lease}.tmp"));
    let needed_spool = u64::try_from(file.size.max(0)).unwrap_or(u64::MAX);
    let Some(_spool_res) = state.spool_budget.try_reserve_for_upload(
        needed_spool,
        spool_path.clone(),
        user_id,
        file.workspace_id,
        6,
        16,
    ) else {
        let _ = files::release_upload(&state.db, file_id, lease).await;
        return Err(ApiError::service_unavailable("upload_spool_full", "当前节点上传暂存磁盘空间繁忙，请稍后重试", 3));
    };
    if let Some(sup) = &file.superseded_object_key {
        let _ = storage.delete(sup).await;
        let _ = storage.delete(&files::thumbnail_object_key(sup)).await;
    }

    let upload_deadline = Duration::from_secs(
        files::direct_upload_window_secs(file.size, snap.storage.presign_ttl_minutes.clamp(1, 60) * 60)
            .clamp(60, 1800) as u64,
    );
    let started = tokio::time::Instant::now();
    let last_progress_ms = Arc::new(AtomicU64::new(0));
    let (hb_prog, hb_db) = (last_progress_ms.clone(), state.db.clone());
    let hb_int = state.upload_lease_heartbeat_interval.max(Duration::from_millis(20));
    let _lease_hb = AbortTaskOnDrop(tokio::spawn(async move {
        let mut ticker = tokio::time::interval(hb_int);
        ticker.tick().await;
        loop {
            ticker.tick().await;
            if started.elapsed() >= upload_deadline
                || (started.elapsed().as_millis() as u64).saturating_sub(hb_prog.load(Ordering::Relaxed)) > 300_000
            {
                break;
            }
            match files::heartbeat_upload_lease(&hb_db, file_id, lease).await {
                Ok(true) => {}
                Ok(false) => break,
                Err(error) => tracing::warn!(?error, %file_id, "failed to heartbeat active upload lease"),
            }
        }
    }));

    let outcome: ApiJson = tokio::time::timeout(upload_deadline, async {
        let max_allowed = max_file_bytes.max(file.size);
        if let Some(cl) = headers.get(CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|s| s.trim().parse::<i64>().ok()) {
            if cl > max_allowed {
                return Err(ApiError::PayloadTooLarge);
            }
            if cl != file.size {
                return Err(bad_req("file_size_mismatch", "文件大小与预签名信息不一致"));
            }
        }

        tokio::fs::create_dir_all(&state.files_dir).await.map_err(internal_err)?;
        let _spool_guard = TempSpoolGuard(spool_path.clone());
        let spool_file = tokio::fs::File::create(&spool_path).await.map_err(internal_err)?;
        let mut writer = tokio::io::BufWriter::with_capacity(64 * 1024, spool_file);
        let mut hasher = sha2::Sha256::new();
        let mut received: i64 = 0;
        let mut stream = request_body.into_data_stream();

        while let Some(chunk_res) = tokio::time::timeout(Duration::from_secs(60), stream.next()).await
            .map_err(|_| bad_req("upload_interrupted", "文件上传超时中断，请重试"))?
        {
            let chunk = chunk_res.map_err(|_| bad_req("upload_interrupted", "文件上传流中断，请重试"))?;
            last_progress_ms.store(started.elapsed().as_millis() as u64, Ordering::Relaxed);
            received = received.saturating_add(chunk.len() as i64);
            if received > max_allowed {
                return Err(ApiError::PayloadTooLarge);
            }
            if received > file.size {
                return Err(bad_req("file_size_mismatch", "文件大小与预签名信息不一致"));
            }
            hasher.update(&chunk);
            writer.write_all(&chunk).await.map_err(internal_err)?;
        }
        if received != file.size {
            return Err(bad_req("file_size_mismatch", "文件大小与预签名信息不一致"));
        }
        writer.flush().await.map_err(internal_err)?;
        let inner_file = writer.into_inner();
        if storage.backend_kind() == "local" {
            inner_file.sync_all().await.map_err(internal_err)?;
        }
        drop(inner_file);

        let checksum = format!("{:x}", hasher.finalize());
        if !file.checksum.is_empty() && file.checksum != checksum {
            return Err(bad_req("checksum_invalid", "checksum 不匹配"));
        }
        if let Some(hdr_cs) = headers.get("x-checksum-sha256").and_then(|v| v.to_str().ok())
            && files::normalize_checksum(Some(hdr_cs))? != checksum
        {
            return Err(bad_req("checksum_invalid", "checksum 不匹配"));
        }

        let is_raster = files::is_raster_thumbnail_mime(&file.mime) && received > 0 && received <= 64 * 1024 * 1024;
        let fast_threshold = 2 * 1024 * 1024;
        let header_dims = if is_raster && received > fast_threshold {
            probe_raster_dimensions_from_path_with_timeout(&state, spool_path.clone()).await
        } else {
            None
        };

        last_progress_ms.store(started.elapsed().as_millis() as u64, Ordering::Relaxed);
        let prog_atom = last_progress_ms.clone();
        let on_prog: crate::storage::UploadProgressCallback = Arc::new(move |_| {
            prog_atom.store(started.elapsed().as_millis() as u64, Ordering::Relaxed);
        });
        storage.put_file_with_progress(&file.object_key, &spool_path, received as u64, &checksum, Some(on_prog)).await.map_err(ApiError::Internal)?;

        let small_source = if is_raster && received <= fast_threshold {
            match tokio::fs::read(&spool_path).await {
                Ok(b) => Some(Bytes::from(b)),
                Err(_) if storage.backend_kind() == "local" => storage.get(&file.object_key).await.ok().map(Bytes::from),
                Err(_) => None,
            }
        } else {
            None
        };
        let _ = tokio::fs::remove_file(&spool_path).await;

        let image_meta = match small_source {
            Some(ref src) => analyze_small_raster_with_timeout(&state, src.clone()).await.or_else(|| files::probe_raster_image_dimensions(src)),
            None => header_dims,
        };

        let finish_snap = state.runtime.load();
        let mut finish_plans = finish_snap.plans.clone();
        finish_plans.self_hosted_unrestricted = finish_snap
            .plans
            .is_self_hosted_unrestricted(finish_snap.billing.enabled);
        let finish_gmax = finish_snap.storage.max_file_size_mb * 1024 * 1024;
        if let Err(err) = files::finish_upload_with_image_meta_and_quota(
            &state.db,
            file_id,
            user_id,
            lease,
            received,
            &checksum,
            image_meta.as_ref(),
            Some(&finish_plans),
            finish_gmax,
            finish_snap.billing.extra_storage_pack_gb,
        )
        .await
        {
            if err.code() == "storage_quota_exceeded" {
                files::spawn_deleted_storage_object_flush(state.clone());
            }
            return Err(err);
        }
        if is_raster {
            spawn_raster_thumbnail_prewarm(state.clone(), storage.clone(), file_id, file.object_key.clone(), file.storage_location.clone(), small_source);
        }
        audit_log!(&state, &headers, Some(file.workspace_id), Some(user_id), "file.upload", "file", file_id, jmap! { "mime": file.mime, "size": received });

        let mut resp = Map::with_capacity(7);
        resp.insert("ok".to_string(), json!(true));
        resp.insert("file_id".to_string(), json!(file_id));
        resp.insert("size".to_string(), json!(received));
        resp.insert("checksum".to_string(), json!(checksum));
        if let Some(m) = image_meta {
            if m.width > 0 && m.height > 0 {
                resp.insert("width".to_string(), json!(m.width));
                resp.insert("height".to_string(), json!(m.height));
            }
            if let Some(th) = m.thumbhash.filter(|s| !s.is_empty()) {
                resp.insert("thumbhash".to_string(), json!(th));
            }
        }
        Ok(Json(Value::Object(resp)))
    })
    .await
    .unwrap_or_else(|_| Err(bad_req("upload_timeout", "文件上传超过最大允许时长，请重试")));
    drop(_lease_hb);
    if outcome.is_err() {
        let _ = files::release_upload(&state.db, file_id, lease).await;
        let _ = storage.delete(&file.object_key).await;
    }
    outcome
} }

#[derive(Debug, PartialEq, Eq)]
enum ParsedByteRange {
    Satisfiable(u64, u64),
    Unsatisfiable,
    Ignore,
}

fn parse_http_byte_range(header_value: &str, total_size: u64) -> ParsedByteRange {
    let trimmed = header_value.trim();
    let Some(spec) = trimmed.strip_prefix("bytes=").or_else(|| trimmed.strip_prefix("BYTES=")) else {
        return ParsedByteRange::Ignore;
    };
    let spec = spec.trim();
    if spec.is_empty() || spec.contains(',') {
        return ParsedByteRange::Ignore;
    }
    let Some((start_str, end_str)) = spec.split_once('-') else { return ParsedByteRange::Ignore };
    let (start_str, end_str) = (start_str.trim(), end_str.trim());
    if total_size == 0 {
        return ParsedByteRange::Unsatisfiable;
    }
    if start_str.is_empty() {
        let Ok(suffix) = end_str.parse::<u64>() else { return ParsedByteRange::Ignore };
        return if suffix == 0 {
            ParsedByteRange::Unsatisfiable
        } else {
            ParsedByteRange::Satisfiable(total_size.saturating_sub(suffix), total_size - 1)
        };
    }
    let Ok(start) = start_str.parse::<u64>() else { return ParsedByteRange::Ignore };
    if start >= total_size {
        return ParsedByteRange::Unsatisfiable;
    }
    if end_str.is_empty() {
        return ParsedByteRange::Satisfiable(start, total_size - 1);
    }
    let Ok(end) = end_str.parse::<u64>() else { return ParsedByteRange::Ignore };
    if end < start { ParsedByteRange::Ignore } else { ParsedByteRange::Satisfiable(start, end.min(total_size - 1)) }
}

user_ep! { download_file(state, user_id, headers; Path(file_id): Path<Uuid>) -> Response {
    let file = files::file_for_download(&state.db, file_id, user_id).await?;
    let storage = state.resolve_storage_for_location(&file.storage_location).await?;

    if let (Some(total), Some(range_hdr)) = (u64::try_from(file.size).ok(), headers.get(RANGE).and_then(|v| v.to_str().ok())) {
        match parse_http_byte_range(range_hdr, total) {
            ParsedByteRange::Unsatisfiable => {
                let mut resp = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
                resp.headers_mut().insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
                if let Ok(cr) = HeaderValue::from_str(&format!("bytes */{total}")) {
                    resp.headers_mut().insert(CONTENT_RANGE, cr);
                }
                return Ok(resp);
            }
            ParsedByteRange::Satisfiable(start, end) => {
                let stream = storage.get_range_stream(&file.object_key, start, end).await.map_err(|error| {
                    tracing::warn!(%file_id, object_key = %file.object_key, start, end, ?error, "stored file unavailable for range");
                    ApiError::NotFound
                })?;
                let mut resp = file_response_with_name(Body::from_stream(stream), &file.mime, None, Some(&file.name));
                *resp.status_mut() = StatusCode::PARTIAL_CONTENT;
                resp.headers_mut().insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
                if let Ok(len) = HeaderValue::from_str(&(end - start + 1).to_string()) {
                    resp.headers_mut().insert(CONTENT_LENGTH, len);
                }
                if let Ok(cr) = HeaderValue::from_str(&format!("bytes {start}-{end}/{total}")) {
                    resp.headers_mut().insert(CONTENT_RANGE, cr);
                }
                return Ok(resp);
            }
            ParsedByteRange::Ignore => {}
        }
    }

    let stream = storage.get_stream(&file.object_key).await.map_err(|error| {
        tracing::warn!(%file_id, object_key = %file.object_key, ?error, "stored file object unavailable");
        ApiError::NotFound
    })?;
    let mut resp = file_response_with_name(Body::from_stream(stream), &file.mime, None, Some(&file.name));
    resp.headers_mut().insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if file.size >= 0
        && let Ok(len) = HeaderValue::from_str(&file.size.to_string())
    {
        resp.headers_mut().insert(CONTENT_LENGTH, len);
    }
    Ok(resp)
} }

#[derive(Debug, serde::Deserialize)]
struct FileDownloadUrlQuery {
    #[serde(default)]
    variant: Option<String>,
}

const PRESIGN_GET_TTL_SECS: u64 = 30 * 60;

user_ep! { get_file_download_url(state, user_id, headers; Path(file_id): Path<Uuid>, Query(query): Query<FileDownloadUrlQuery>) -> Json<FileDownloadUrlResponse> {
    let variant = query.variant.as_deref().unwrap_or("original").trim();
    if variant != "original" && variant != "thumbnail" {
        return Err(bad_req("invalid_download_variant", "不支持的文件下载变体参数"));
    }
    let file = files::file_for_download(&state.db, file_id, user_id).await?;
    let fallback_url = if variant == "thumbnail" { format!("/v1/files/{file_id}/thumbnail") } else { format!("/v1/files/{file_id}") };
    let storage = state.resolve_storage_for_location(&file.storage_location).await?;
    let (mut direct_url, mut expires_at) = (None, None);
    if storage.backend_kind() == "s3" && state.is_same_region_storage(&headers, &file.storage_location) {
        let target_key = if variant == "thumbnail" {
            let allow_thumb = (files::is_raster_thumbnail_mime(&file.mime) && file.size <= 64 * 1024 * 1024)
                || files::is_video_thumbnail_mime(&file.mime);
            if allow_thumb {
                let tk = files::thumbnail_object_key(&file.object_key);
                storage.exists(&tk).await.unwrap_or(false).then_some(tk)
            } else {
                None
            }
        } else if crate::storage::is_active_web_content(&file.mime, Some(&file.name)) {
            // Never issue a direct object-storage URL for active/scriptable web payloads
            // (HTML, SVG, JS, XML); always stream via backend with nosniff + attachment + sandbox CSP.
            None
        } else {
            Some(file.object_key.clone())
        };
        if let Some(key) = target_key {
            let safe_ct = if variant == "thumbnail" {
                "image/webp".to_string()
            } else {
                crate::storage::safe_storage_content_type(&file.mime, Some(&file.name))
            };
            let disp_kind = if crate::storage::is_safe_inline_image_mime(&safe_ct) {
                "inline"
            } else {
                "attachment"
            };
            let disp_hdr = encode_content_disposition_str(disp_kind, &file.name)
                .unwrap_or_else(|| disp_kind.to_string());
            match storage.presign_get_with_headers(&key, PRESIGN_GET_TTL_SECS, Some(&disp_hdr), Some(&safe_ct)) {
                Ok(Some(url)) => {
                    direct_url = Some(url);
                    expires_at = Some(Utc::now() + chrono::Duration::seconds(PRESIGN_GET_TTL_SECS as i64));
                }
                Ok(None) => {}
                Err(error) => tracing::warn!(%file_id, ?error, "failed to generate presigned GET URL"),
            }
        }
    }
    Ok(Json(FileDownloadUrlResponse { file_id, fallback_url, direct_url, expires_at }))
} }

user_ep! { delete_file(st, uid, headers; Path(file_id): Path<Uuid>) -> Json<Value> {
    let file = files::delete_file(&st.db, file_id, uid).await?;
    files::spawn_deleted_storage_object_flush(st.clone());
    audit_log!(&st, &headers, Some(file.workspace_id), Some(uid), "file.delete", "file", file_id, json!({ "size": file.size }));
    ok_json()
} }

fn bytes_range_file_response(
    bytes: Bytes,
    mime: &str,
    thumbnail_mode: Option<&'static str>,
    range_hdr: Option<&str>,
    filename: Option<&str>,
) -> Response {
    let total = bytes.len() as u64;
    if let Some(hdr) = range_hdr {
        match parse_http_byte_range(hdr, total) {
            ParsedByteRange::Unsatisfiable => {
                let mut resp = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
                resp.headers_mut().insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
                if let Ok(cr) = HeaderValue::from_str(&format!("bytes */{total}")) {
                    resp.headers_mut().insert(CONTENT_RANGE, cr);
                }
                return resp;
            }
            ParsedByteRange::Satisfiable(start, end) => {
                let slice = bytes.slice(start as usize..=end as usize);
                let mut resp = file_response_with_name(slice, mime, thumbnail_mode, filename);
                *resp.status_mut() = StatusCode::PARTIAL_CONTENT;
                resp.headers_mut().insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
                if let Ok(len) = HeaderValue::from_str(&(end - start + 1).to_string()) {
                    resp.headers_mut().insert(CONTENT_LENGTH, len);
                }
                if let Ok(cr) = HeaderValue::from_str(&format!("bytes {start}-{end}/{total}")) {
                    resp.headers_mut().insert(CONTENT_RANGE, cr);
                }
                return resp;
            }
            ParsedByteRange::Ignore => {}
        }
    }
    let mut resp = file_response_with_name(bytes, mime, thumbnail_mode, filename);
    resp.headers_mut().insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if let Ok(len) = HeaderValue::from_str(&total.to_string()) {
        resp.headers_mut().insert(CONTENT_LENGTH, len);
    }
    resp
}

user_ep! { upload_file_thumbnail(state, user_id, _headers; Path(file_id): Path<Uuid>, body: Bytes) -> Json<UploadFileThumbnailResponse> {
    if state.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_upload_disabled",
            "在线演示沙盒已禁用文件上传，如需体验完整附件功能请开启 14 天免费试用",
        ));
    }
    let snap = state.runtime.load();
    enforce_rate(&state, "upload", &user_id.to_string(), snap.ratelimit.upload_per_user_min, 60).await?;
    let file = files::file_for_thumbnail_upload(&state.db, file_id, user_id).await?;
    if body.is_empty() {
        return Err(bad_req("file_empty", "缩略图不能为空"));
    }
    if body.len() > files::MAX_UPLOADED_THUMBNAIL_BYTES {
        return Err(ApiError::PayloadTooLarge);
    }
    let permit = state
        .runtime
        .load()
        .thumbnail_semaphore
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| internal_err(anyhow::anyhow!("thumbnail semaphore closed")))?;
    let analysis = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        files::analyze_raster_image_and_thumbnail(&body, files::DEFAULT_THUMBNAIL_MAX_DIM)
    })
    .await
    .map_err(|err| internal_err(anyhow::anyhow!(err)))?
    .ok_or_else(|| bad_req("invalid_thumbnail_image", "缩略图必须为有效的图片格式"))?;

    let storage = state.resolve_storage_for_location(&file.storage_location).await?;
    let thumb_key = files::thumbnail_object_key(&file.object_key);
    // Security (H3): Refuse to overwrite a shared thumbnail object when the underlying object_key
    // is referenced by another user or any non-video row, or when a thumbnail already exists,
    // and never backfill untrusted client-uploaded cover metadata onto other users' rows.
    let shared_or_non_video = files::is_object_key_shared_with_other_user_or_non_video(
        &state.db,
        &file.object_key,
        &file.storage_location,
        user_id,
    )
    .await?;
    let thumb_exists = storage
        .exists(&thumb_key)
        .await
        .map_err(ApiError::Internal)?;
    if shared_or_non_video || thumb_exists {
        return Err(ApiError::conflict(
            "thumbnail_already_exists",
            "该文件的缩略图已存在或底层对象由其他成员共享，禁止覆盖",
        ));
    }
    persist_raster_thumbnail_bytes_checked(
        &state,
        &storage,
        file_id,
        &file.storage_location,
        &thumb_key,
        &analysis.thumbnail_bytes,
    )
    .await?;
    let meta = analysis.metadata();
    // Preserve original video dimensions (`COALESCE`) and scope metadata backfill strictly to `file_id`.
    files::backfill_video_thumbnail_metadata(&state.db, file_id, &meta).await;

    let (width, height) = if analysis.width > 0 && analysis.height > 0 {
        (Some(analysis.width), Some(analysis.height))
    } else {
        (None, None)
    };
    let thumbhash = analysis.thumbhash.filter(|s| !s.is_empty());
    Ok(Json(UploadFileThumbnailResponse { ok: true, file_id, width, height, thumbhash }))
} }

user_ep! { download_thumbnail(state, user_id, headers; Path(file_id): Path<Uuid>) -> Response {
    let file = files::file_for_download(&state.db, file_id, user_id).await?;
    let storage = state.resolve_storage_for_location(&file.storage_location).await?;
    let range_hdr = headers.get(RANGE).and_then(|v| v.to_str().ok());
    if files::is_video_thumbnail_mime(&file.mime) {
        let thumb_key = files::thumbnail_object_key(&file.object_key);
        if let Ok(cached) = storage.get(&thumb_key).await {
            return Ok(bytes_range_file_response(Bytes::from(cached), "image/webp", Some("cached"), range_hdr, None));
        }
        return Err(ApiError::NotFound);
    }
    if files::is_raster_thumbnail_mime(&file.mime) && file.size <= 64 * 1024 * 1024 {
        let thumb_key = files::thumbnail_object_key(&file.object_key);
        if let Ok(cached) = storage.get(&thumb_key).await {
            return Ok(bytes_range_file_response(Bytes::from(cached), "image/webp", Some("cached"), range_hdr, None));
        }
        let permit = state.runtime.load().thumbnail_semaphore.clone()
            .acquire_owned().await.map_err(|_| internal_err(anyhow::anyhow!("thumbnail semaphore closed")))?;
        if let Ok(cached) = storage.get(&thumb_key).await {
            drop(permit);
            return Ok(bytes_range_file_response(Bytes::from(cached), "image/webp", Some("cached"), range_hdr, None));
        }
        let original = Bytes::from(storage.get(&file.object_key).await.map_err(|_| ApiError::NotFound)?);
        if let Some((bytes, mime)) = transcode_and_persist_thumbnail(&state, &storage, file_id, &file.storage_location, &thumb_key, original.clone(), permit).await {
            return Ok(bytes_range_file_response(Bytes::from(bytes), mime, Some("generated"), range_hdr, None));
        }
        return Ok(bytes_range_file_response(original, &file.mime, Some("fallback"), range_hdr, Some(&file.name)));
    }
    if let (Some(total), Some(hdr)) = (u64::try_from(file.size).ok(), range_hdr) {
        match parse_http_byte_range(hdr, total) {
            ParsedByteRange::Unsatisfiable => {
                let mut resp = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
                resp.headers_mut().insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
                if let Ok(cr) = HeaderValue::from_str(&format!("bytes */{total}")) {
                    resp.headers_mut().insert(CONTENT_RANGE, cr);
                }
                return Ok(resp);
            }
            ParsedByteRange::Satisfiable(start, end) => {
                let stream = storage.get_range_stream(&file.object_key, start, end).await.map_err(|_| ApiError::NotFound)?;
                let mut resp = file_response_with_name(Body::from_stream(stream), &file.mime, Some("passthrough"), Some(&file.name));
                *resp.status_mut() = StatusCode::PARTIAL_CONTENT;
                resp.headers_mut().insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
                if let Ok(len) = HeaderValue::from_str(&(end - start + 1).to_string()) {
                    resp.headers_mut().insert(CONTENT_LENGTH, len);
                }
                if let Ok(cr) = HeaderValue::from_str(&format!("bytes {start}-{end}/{total}")) {
                    resp.headers_mut().insert(CONTENT_RANGE, cr);
                }
                return Ok(resp);
            }
            ParsedByteRange::Ignore => {}
        }
    }
    let stream = storage.get_stream(&file.object_key).await.map_err(|_| ApiError::NotFound)?;
    let mut resp = file_response_with_name(Body::from_stream(stream), &file.mime, Some("passthrough"), Some(&file.name));
    resp.headers_mut().insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if file.size >= 0
        && let Ok(len) = HeaderValue::from_str(&file.size.to_string())
    {
        resp.headers_mut().insert(CONTENT_LENGTH, len);
    }
    Ok(resp)
} }

async fn transcode_and_persist_thumbnail(
    state: &AppState,
    storage: &Arc<dyn crate::storage::Storage>,
    file_id: Uuid,
    loc: &files::FileStorageLocation,
    thumb_key: &str,
    source: Bytes,
    permit: tokio::sync::OwnedSemaphorePermit,
) -> Option<(Vec<u8>, &'static str)> {
    let analysis = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        files::analyze_raster_image_and_thumbnail(&source, files::DEFAULT_THUMBNAIL_MAX_DIM)
    }).await.ok().flatten()?;
    let meta = analysis.metadata();
    files::backfill_image_metadata(&state.db, file_id, &meta).await;
    persist_raster_thumbnail_bytes(state, storage, file_id, loc, thumb_key, &analysis.thumbnail_bytes).await;
    Some((analysis.thumbnail_bytes, analysis.thumbnail_mime))
}

async fn persist_raster_thumbnail_bytes_checked(
    state: &AppState,
    storage: &Arc<dyn crate::storage::Storage>,
    file_id: Uuid,
    storage_location: &files::FileStorageLocation,
    thumb_key: &str,
    thumb_bytes: &[u8],
) -> ApiResult<()> {
    let base_key = thumb_key.strip_suffix("-thumb").unwrap_or(thumb_key);
    let file_exists = || async {
        sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM files WHERE id = $1)").bind(file_id).fetch_one(&state.db).await.unwrap_or(false)
    };
    let object_exists = || async {
        files::is_object_key_referenced_in_files(&state.db, base_key, storage_location)
            .await
            .unwrap_or(false)
    };
    if !file_exists().await {
        return Err(ApiError::NotFound);
    }
    let intent_id = files::enqueue_storage_object_cleanup(&state.db, file_id, thumb_key, storage_location, files::THUMBNAIL_CLEANUP_INTENT_DELAY).await?;
    storage.put(thumb_key, thumb_bytes).await.map_err(ApiError::Internal)?;
    if file_exists().await {
        let _ = files::cancel_storage_object_cleanup(&state.db, intent_id).await;
        Ok(())
    } else if object_exists().await {
        // Another deduplicated `files` row still references this shared object_key:
        // keep the thumbnail intact and cancel cleanup, while returning NotFound for the deleted row.
        let _ = files::cancel_storage_object_cleanup(&state.db, intent_id).await;
        Err(ApiError::NotFound)
    } else {
        if storage.delete(thumb_key).await.is_err() {
            let _ = files::enqueue_storage_object_cleanup(&state.db, file_id, thumb_key, storage_location, Duration::ZERO).await;
        }
        Err(ApiError::NotFound)
    }
}

async fn persist_raster_thumbnail_bytes(
    state: &AppState,
    storage: &Arc<dyn crate::storage::Storage>,
    file_id: Uuid,
    storage_location: &files::FileStorageLocation,
    thumb_key: &str,
    thumb_bytes: &[u8],
) {
    let _ = persist_raster_thumbnail_bytes_checked(
        state,
        storage,
        file_id,
        storage_location,
        thumb_key,
        thumb_bytes,
    )
    .await;
}

fn spawn_raster_thumbnail_prewarm(
    state: AppState,
    storage: Arc<dyn crate::storage::Storage>,
    file_id: Uuid,
    object_key: String,
    storage_location: files::FileStorageLocation,
    source_override: Option<Bytes>,
) {
    tokio::spawn(async move {
        let thumb_key = files::thumbnail_object_key(&object_key);
        if storage.get(&thumb_key).await.is_ok() {
            return;
        }
        let Ok(permit) = state.runtime.load().thumbnail_semaphore.clone().acquire_owned().await else { return };
        if storage.get(&thumb_key).await.is_ok() {
            return;
        }
        let source = match source_override {
            Some(b) => b,
            None => match storage.get(&object_key).await {
                Ok(b) => Bytes::from(b),
                Err(_) => return,
            },
        };
        let _ = transcode_and_persist_thumbnail(&state, &storage, file_id, &storage_location, &thumb_key, source, permit).await;
    });
}

fn encode_content_disposition_str(disposition: &str, filename: &str) -> Option<String> {
    let sanitized: String = filename.chars().filter(|ch| !ch.is_control() && *ch != '/' && *ch != '\\').collect();
    if sanitized.is_empty() {
        return None;
    }
    let ascii_fallback: String = sanitized.chars().map(|ch| if ch.is_ascii() && !matches!(ch, '"' | '\\' | ';') { ch } else { '_' }).collect();
    let mut utf8_encoded = String::with_capacity(sanitized.len());
    for &byte in sanitized.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'!' | b'#' | b'$' | b'&' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~') {
            utf8_encoded.push(byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(&mut utf8_encoded, "%{byte:02X}");
        }
    }
    Some(format!("{disposition}; filename=\"{ascii_fallback}\"; filename*=UTF-8''{utf8_encoded}"))
}

fn encode_content_disposition(disposition: &str, filename: &str) -> Option<HeaderValue> {
    encode_content_disposition_str(disposition, filename).and_then(|s| HeaderValue::from_str(&s).ok())
}

fn file_response_with_name(bytes: impl Into<Body>, mime: &str, thumbnail_mode: Option<&'static str>, filename: Option<&str>) -> Response {
    let mut resp = Response::new(bytes.into());
    let safe_mime = crate::storage::safe_storage_content_type(mime, filename);
    let ct = HeaderValue::from_str(&safe_mime).unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
    let disp = if crate::storage::is_safe_inline_image_mime(&safe_mime) { "inline" } else { "attachment" };
    let disp_hdr = filename.and_then(|n| encode_content_disposition(disp, n)).unwrap_or_else(|| HeaderValue::from_static(disp));
    let h = resp.headers_mut();
    h.insert(CONTENT_TYPE, ct);
    h.insert(CONTENT_DISPOSITION, disp_hdr);
    h.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    h.insert("content-security-policy", HeaderValue::from_static("default-src 'none'; sandbox"));
    if let Some(mode) = thumbnail_mode {
        h.insert("x-oarchat-thumbnail", HeaderValue::from_static(mode));
        h.insert("cache-control", HeaderValue::from_static("no-store"));
    }
    resp
}

#[derive(Debug, serde::Deserialize)]
struct LinkQuery {
    url: String,
}

user_ep! { unfurl_link(st, uid; Query(q): Query<LinkQuery>) -> Json<Value> {
    if !st.runtime.load().release.flag_link_unfurl_preview {
        return Ok(Json(json!({ "disabled": true, "preview": Value::Null })));
    }
    let validated = crate::links::validate_target_url(&q.url)?;
    if let Some(cached) = st.memory.link_previews.get_preview(validated.as_str()) {
        return Ok(Json(json!({ "preview": cached })));
    }
    enforce_rate(&st, "link_unfurl", &uid.to_string(), 120, 60).await?;
    Ok(Json(json!({ "preview": crate::links::unfurl_url_for_user(&st.memory.link_previews, Some(uid), validated.as_str()).await? })))
} }

user_ep! { proxy_link_image(st, uid; Query(q): Query<LinkQuery>) -> Response {
    let snap = st.runtime.load();
    if !snap.release.flag_link_unfurl_preview {
        return Err(ApiError::NotFound);
    }
    // X-1e1e077bf5: Apply rate limiting BEFORE the cache-hit fast path and serve cached
    // `Arc<Bytes>` without cloning a full Vec<u8> per request.
    enforce_rate(&st, "link_image", &uid.to_string(), 180, 60).await?;
    let validated = crate::links::validate_target_url(&q.url)?;
    let bytes = if let Some(cached) = st.memory.link_previews.get_image(validated.as_str()) {
        cached.ok_or(ApiError::NotFound)?
    } else {
        crate::links::fetch_preview_image_for_user(&st.memory.link_previews, &snap.thumbnail_semaphore, Some(uid), validated.as_str()).await?
    };
    let mut resp = Response::new(Body::from(bytes.as_ref().clone()));
    let h = resp.headers_mut();
    h.insert(CONTENT_TYPE, HeaderValue::from_static("image/webp"));
    h.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    h.insert("content-security-policy", HeaderValue::from_static("default-src 'none'; sandbox"));
    h.insert("cache-control", HeaderValue::from_static("private, max-age=1800"));
    Ok(resp)
} }

user_ep! { search(st, uid; Query(q): Query<SearchQuery>) -> Json<SearchResponse> {
    let snap = st.runtime.load();
    enforce_rate(&st, "search", &uid.to_string(), snap.ratelimit.search_per_user_min, 60).await?;
    if let Some(cid) = q.channel_id {
        let is_guest_denied = match db::channel_brief(&st.db, cid).await {
            Ok(brief) => {
                db::workspace_role(&st.db, brief.workspace_id, uid).await?.as_deref() == Some("guest")
                    && db::channel_member_workspace(&st.db, cid, uid).await?.is_none()
            }
            Err(_) => false,
        };
        if is_guest_denied {
            return Err(ApiError::NotChannelMember);
        }
    }
    Ok(Json(messages::search_messages_filtered_with_limits(
        &st.db, uid, q.workspace_id, q.channel_id, q.sender_id, &q.q,
        q.limit.unwrap_or(20), q.offset.unwrap_or(0),
        snap.messaging.search_max_query_chars, snap.messaging.search_max_terms,
    ).await?))
} }

user_ep! { mark_read(st, uid; Path(channel_id): Path<Uuid>, Json(body): Json<ReadRequest>) -> Json<ReadReceiptDto> {
    let r = db::mark_read(&st.db, channel_id, uid, body.seq).await?;
    publish_event(&st, json!({ "type": "channel.read", "channel_id": r.channel_id, "user_id": r.user_id, "last_read_seq": r.last_read_seq })).await;
    Ok(Json(r))
} }

user_ep! { channel_categories(st, uid; Query(q): Query<ChannelCategoryQuery>) -> Json<Vec<ChannelCategoryDto>> { Ok(Json(categories::list_categories(&st.db, uid, q.workspace_id).await?)) } }
user_ep! { create_channel_category(st, uid; Json(b): Json<CreateChannelCategoryRequest>) -> (StatusCode, Json<ChannelCategoryDto>) { Ok((StatusCode::CREATED, Json(categories::create_category(&st.db, uid, b.workspace_id, &b.name).await?))) } }
user_ep! { rename_channel_category(st, uid; Path(id): Path<Uuid>, Json(b): Json<RenameChannelCategoryRequest>) -> Json<Value> { categories::rename_category(&st.db, uid, id, b.name.as_deref()).await?; ok_json() } }
user_ep! { delete_channel_category(st, uid; Path(id): Path<Uuid>) -> Json<Value> { categories::delete_category(&st.db, uid, id).await?; ok_json() } }
user_ep! { assign_channel_category(st, uid; Path(id): Path<Uuid>, Json(b): Json<AssignCategoryChannelsRequest>) -> Json<Value> { categories::assign_channels(&st.db, uid, id, &b.channel_ids).await?; ok_json() } }
user_ep! { reorder_channel_categories(st, uid; Json(b): Json<ReorderChannelCategoriesRequest>) -> Json<Value> { categories::reorder_categories(&st.db, uid, b.workspace_id, &b.category_ids).await?; ok_json() } }

user_ep! { create_channel(st, uid, headers; Path(ws_id): Path<Uuid>, Json(body): Json<CreateChannelRequest>) -> (StatusCode, Json<ChannelDto>) {
    let default_chan = st.runtime.load().auth.default_channel_name.clone();
    let (ch, added_members) = db::create_channel_with_default_and_members(
        &st.db,
        ws_id,
        uid,
        &body.name,
        body.topic.as_deref().unwrap_or_default(),
        body.kind.as_deref().unwrap_or("public"),
        &default_chan,
        &body.member_ids,
    ).await?;
    publish_event(&st, json!({ "type": "channel.granted", "channel_id": ch.id, "workspace_id": ch.workspace_id, "target_user_id": uid })).await;
    for member_uid in &added_members {
        publish_event(&st, json!({ "type": "channel.granted", "channel_id": ch.id, "workspace_id": ch.workspace_id, "target_user_id": member_uid })).await;
    }
    audit_log!(&st, &headers, Some(ws_id), Some(uid), "channel.create", "channel", ch.id, json!({ "name": ch.name, "kind": ch.kind, "initial_member_count": added_members.len() }));
    for member_uid in &added_members {
        audit_log!(&st, &headers, Some(ws_id), Some(uid), "channel.member_added", "user", *member_uid, json!({ "channel_id": ch.id }));
    }
    Ok((StatusCode::CREATED, Json(ch)))
} }

user_ep! { update_channel(state, user_id, headers; Path(channel_id): Path<Uuid>, Json(body): Json<PatchChannelRequest>) -> Json<Value> {
    let brief = db::channel_brief(&state.db, channel_id).await?;
    if db::workspace_role(&state.db, brief.workspace_id, user_id).await?.is_none() {
        return Err(ApiError::Forbidden);
    }
    if brief.kind == "direct" {
        if body.kind.is_some() {
            return Err(bad_req("direct_channel_immutable", "私信频道类型不可修改"));
        }
        let title = body.name.as_deref().or(body.topic.as_deref()).ok_or_else(|| bad_req("direct_channel_immutable", "私信频道不可修改"))?;
        for pid in db::update_group_direct_title(&state.db, channel_id, user_id, title).await? {
            publish_event(&state, json!({ "type": "channels.sync", "workspace_id": brief.workspace_id, "target_user_id": pid })).await;
        }
        // Zero-Peek privacy: never write plaintext group DM titles into workspace audit logs.
        return ok_json();
    }
    if let Some(kind) = body.kind.as_deref()
        && !matches!(kind, "public" | "private")
    {
        return Err(bad_req("invalid_channel_kind", "频道类型不合法"));
    }
    let name = match body.name {
        Some(n) => {
            let n = n.trim();
            if n.is_empty() || n.chars().count() > 80 {
                return Err(bad_req("name_length", "频道名需在 1–80 个字符之间"));
            }
            Some(n.to_string())
        }
        None => None,
    };
    if body.topic.as_deref().is_some_and(|t| t.chars().count() > 200) {
        return Err(bad_req("channel_topic_too_long", "频道主题不能超过 200 个字符"));
    }
    let default_chan = state.runtime.load().auth.default_channel_name.clone();
    let members = db::update_channel_row_with_default(&state.db, channel_id, user_id, name.as_deref(), body.topic.as_deref(), body.kind.as_deref(), &default_chan).await?;
    for mid in members {
        publish_event(&state, json!({ "type": "channels.sync", "workspace_id": brief.workspace_id, "target_user_id": mid })).await;
    }
    let (action, details) = match body.kind.as_deref().filter(|&k| k != brief.kind) {
        Some(k) => ("channel.privacy_changed", json!({ "from": brief.kind, "to": k })),
        None => ("channel.updated", json!({})),
    };
    audit_log!(&state, &headers, Some(brief.workspace_id), Some(user_id), action, "channel", channel_id, details);
    ok_json()
} }

user_ep! { delete_channel(st, uid, headers; Path(channel_id): Path<Uuid>) -> Json<Value> {
    let brief = db::channel_brief(&st.db, channel_id).await?;
    if db::workspace_role(&st.db, brief.workspace_id, uid).await?.is_none() {
        return Err(ApiError::Forbidden);
    }
    if brief.kind == "direct" {
        return Err(bad_req("direct_channel_immutable", "私信频道不可删除"));
    }
    let default_chan = st.runtime.load().auth.default_channel_name.clone();
    for mid in db::delete_channel_row_with_default(&st.db, channel_id, uid, &default_chan).await? {
        publish_event(&st, json!({ "type": "channel.revoked", "channel_id": channel_id, "user_id": mid, "target_user_id": mid })).await;
    }
    files::spawn_deleted_storage_object_flush(st.clone());
    audit_log!(&st, &headers, Some(brief.workspace_id), Some(uid), "channel.delete", "channel", channel_id, json!({ "name": brief.name, "kind": brief.kind }));
    ok_json()
} }

user_ep! { add_workspace_member(st, actor_id, headers; Path((ws_id, uid)): Path<(Uuid, Uuid)>) -> Json<Value> {
    let added = db::add_workspace_member_with_plans(&st.db, ws_id, uid, actor_id, &st.runtime.load().plans).await?;
    if added { audit_log!(&st, &headers, Some(ws_id), Some(actor_id), "workspace.member_added", "user", uid, json!({})); }
    Ok(Json(json!({ "ok": true, "added": added })))
} }

user_ep! { remove_workspace_member(st, actor_id, headers; Path((ws_id, uid)): Path<(Uuid, Uuid)>) -> Json<Value> {
    let outcome = db::remove_workspace_member_with_outcome(&st.db, ws_id, uid, actor_id).await?;
    revoke_channels_and_workspace_events(&st, ws_id, uid, outcome.removed_channels).await;
    if let Some(ref u) = outcome.updated_user {
        publish_user_profile_updated(&st, u).await;
        publish_event(&st, jmap! {
            "type": "user.profile_updated", "workspace_id": ws_id, "user_id": u.id,
            "display_name": u.display_name, "avatar_file_id": u.avatar_file_id, "title": u.title, "profile_version": u.profile_version,
        }).await;
    }
    audit_log!(&st, &headers, Some(ws_id), Some(actor_id), "workspace.member_removed", "user", uid, json!({}));
    ok_json()
} }

user_ep! { change_workspace_role(st, actor_id, headers; Path((ws_id, uid)): Path<(Uuid, Uuid)>, Json(body): Json<WorkspaceRoleRequest>) -> Json<Value> {
    db::set_workspace_role(&st.db, ws_id, uid, actor_id, &body.role).await?;
    publish_event(&st, jmap! {
        "type": "_ws_role_changed",
        "workspace_id": ws_id,
        "target_user_id": uid,
        "role": body.role,
    }).await;
    audit_log!(&st, &headers, Some(ws_id), Some(actor_id), "workspace.role_changed", "user", uid, json!({ "role": body.role }));
    ok_json()
} }

fn resolve_app_base_url(state: &AppState) -> String {
    let snap = state.runtime.load();
    effective_app_base_url(state, &snap).to_string()
}

fn resolve_invite_base_url(state: &AppState) -> String {
    let snap = state.runtime.load();
    [
        snap.release.public_api_base_url.as_str(), state.public_api_base_url.as_str(),
        snap.release.app_base_url.as_str(), state.app_base_url.as_str(),
    ].into_iter().find(|s| !s.trim().is_empty()).unwrap_or("").trim().trim_end_matches('/').to_string()
}

fn html_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"), '<' => out.push_str("&lt;"), '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"), '\'' => out.push_str("&#39;"), _ => out.push(ch),
        }
    }
    out
}

user_ep! { create_workspace_invite(st, actor_id, headers; Path(ws_id): Path<Uuid>, body: Bytes) -> Json<CreatedWorkspaceInviteDto> {
    if !matches!(db::workspace_role(&st.db, ws_id, actor_id).await?.as_deref(), Some("owner" | "admin")) {
        return Err(ApiError::Forbidden);
    }
    enforce_rate(&st, "invite_create", &ws_id.to_string(), 20, 3600).await?;
    let req: CreateWorkspaceInviteRequest = if body.is_empty() {
        CreateWorkspaceInviteRequest::default()
    } else {
        serde_json::from_slice(&body).map_err(|_| bad_req("invalid_json", "请求体格式不正确"))?
    };
    let snap = st.runtime.load();
    let base_url = resolve_invite_base_url(&st);
    let (code, invite) = invites::create_with_options(&st.db, ws_id, actor_id, audit::client_ip(&headers), invites::CreateInviteOptions {
        role: req.role.as_deref().unwrap_or("member"),
        ttl_days: req.ttl_days.unwrap_or(snap.messaging.invite_default_ttl_days),
        max_uses: req.max_uses.unwrap_or(snap.messaging.invite_default_max_uses),
        note: req.note.as_deref(), target_email: None, crypto: Some(&st.config_crypto), base_url: Some(&base_url),
    }).await?;
    let invite_url = invite.invite_url.clone().unwrap_or_else(|| invites::build_invite_url(&base_url, &code));
    Ok(Json(CreatedWorkspaceInviteDto { code, invite_url, invite }))
} }

user_ep! { list_workspace_invites(st, actor_id; Path(ws_id): Path<Uuid>) -> Json<Vec<WorkspaceInviteDto>> {
    let base_url = resolve_invite_base_url(&st);
    Ok(Json(invites::list_with_crypto(&st.db, ws_id, actor_id, Some(&st.config_crypto), Some(&base_url)).await?))
} }

user_ep! { reset_workspace_invite(st, actor_id, headers; Path((ws_id, inv_id)): Path<(Uuid, Uuid)>) -> Json<CreatedWorkspaceInviteDto> {
    if !matches!(db::workspace_role(&st.db, ws_id, actor_id).await?.as_deref(), Some("owner" | "admin")) {
        return Err(ApiError::Forbidden);
    }
    enforce_rate(&st, "invite_create", &ws_id.to_string(), 20, 3600).await?;
    let base_url = resolve_invite_base_url(&st);
    let (code, invite) = invites::reset_link(&st.db, ws_id, inv_id, actor_id, audit::client_ip(&headers), &st.config_crypto, &base_url).await?;
    let invite_url = invite.invite_url.clone().unwrap_or_else(|| invites::build_invite_url(&base_url, &code));
    Ok(Json(CreatedWorkspaceInviteDto { code, invite_url, invite }))
} }

fn spawn_mail_outbox_flush_if_ready(state: &AppState, mailer: crate::dynamic_config::DynamicMailer, mail_ready: bool) {
    if mail_ready {
        let (pool, crypto) = (state.db.clone(), state.config_crypto.clone());
        tokio::spawn(async move {
            let _ = email_tokens::process_mail_outbox_batch_with_crypto(&pool, &mailer, Some(&crypto)).await;
        });
    }
}

user_ep! { send_workspace_email_invites(st, actor_id, headers; Path(ws_id): Path<Uuid>, Json(req): Json<SendEmailInvitesRequest>) -> Json<SendEmailInvitesResponseDto> {
    if st.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_invite_disabled",
            "在线演示沙盒已禁用外部邮件邀请",
        ));
    }
    if !matches!(db::workspace_role(&st.db, ws_id, actor_id).await?.as_deref(), Some("owner" | "admin")) {
        return Err(ApiError::Forbidden);
    }
    enforce_rate(&st, "invite_email", &ws_id.to_string(), 30, 3600).await?;
    let snap = st.runtime.load();
    let mailer = dynamic_mailer(&st);
    let mail_ready = crate::email_tokens::Mailer::is_ready(&mailer);
    let resp = invites::send_email_invites(
        &st.db, ws_id, actor_id, &req.emails, req.role.as_deref().unwrap_or("member"),
        req.ttl_days.unwrap_or(snap.messaging.invite_default_ttl_days), req.note.as_deref(),
        audit::client_ip(&headers), &st.config_crypto, &resolve_invite_base_url(&st), mail_ready, snap.mail.max_pending_jobs,
    ).await?;
    if !resp.sent.is_empty() {
        spawn_mail_outbox_flush_if_ready(&st, mailer, mail_ready);
    }
    Ok(Json(resp))
} }

user_ep! { resend_workspace_email_invite(st, actor_id, headers; Path((ws_id, inv_id)): Path<(Uuid, Uuid)>) -> Json<WorkspaceInviteDto> {
    if st.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_invite_disabled",
            "在线演示沙盒已禁用外部邮件邀请",
        ));
    }
    if !matches!(db::workspace_role(&st.db, ws_id, actor_id).await?.as_deref(), Some("owner" | "admin")) {
        return Err(ApiError::Forbidden);
    }
    enforce_rate(&st, "invite_email", &ws_id.to_string(), 30, 3600).await?;
    let snap = st.runtime.load();
    let mailer = dynamic_mailer(&st);
    let mail_ready = crate::email_tokens::Mailer::is_ready(&mailer);
    let dto = invites::resend_email_invite(
        &st.db, ws_id, inv_id, actor_id, audit::client_ip(&headers),
        &st.config_crypto, &resolve_invite_base_url(&st), mail_ready, snap.mail.max_pending_jobs,
    ).await?;
    spawn_mail_outbox_flush_if_ready(&st, mailer, mail_ready);
    Ok(Json(dto))
} }

raw_ep! { preview_workspace_invite(state, headers; Path(code): Path<String>) -> Json<InvitePreviewDto> {
    enforce_rate(&state, "invite_preview", &format!("ip:{}", request_ip(&headers)), 60, 3600).await?;
    Ok(Json(invites::preview(&state.db, &code).await?))
} }

const INVITE_PAGE_STYLE: &str = r#":root{color-scheme:light dark}*{box-sizing:border-box}body{margin:0;min-height:100vh;display:grid;place-items:center;padding:24px;background:#F7F6F3;color:#141413;font-family:-apple-system,BlinkMacSystemFont,"Inter","PingFang SC","Noto Sans SC",sans-serif}.card{width:100%;max-width:440px;background:#FFF;border:1px solid rgba(20,20,19,.10);border-radius:16px;padding:28px;box-shadow:0 12px 32px -12px rgba(20,20,19,.10)}.badge{display:inline-block;font-size:12px;font-weight:600;color:#2563EB;background:rgba(37,99,235,.10);padding:4px 10px;border-radius:99px;margin-bottom:14px}.badge-muted{color:#71716D;background:rgba(20,20,19,.06)}h1{margin:0 0 8px;font-size:22px;line-height:1.3;letter-spacing:-0.02em}.meta{margin:0 0 16px;font-size:14px;line-height:1.6;color:#5C5B57}.note{margin:0 0 16px;font-size:12.5px;color:#71716D}.actions{display:flex;flex-direction:column;gap:10px;margin:20px 0 18px}.btn-primary,.btn-secondary{display:block;text-align:center;text-decoration:none;border-radius:10px;padding:12px 16px;font-size:14px;font-weight:600;transition:opacity .15s}.btn-primary{background:#141413;color:#FFF}.btn-secondary{background:#F7F6F3;color:#141413;border:1px solid rgba(20,20,19,.12)}.btn-primary:hover,.btn-secondary:hover{opacity:.88}.code-box{display:flex;align-items:center;justify-content:space-between;background:#F7F6F3;border:1px solid rgba(20,20,19,.08);border-radius:10px;padding:10px 14px}.code-label{font-size:12px;color:#71716D}.code-value{font-family:ui-monospace,SFMono-Regular,Menlo,monospace;font-size:15px;font-weight:600;letter-spacing:.12em}@media (prefers-color-scheme:dark){body{background:#111112;color:#F2F2EF}.card{background:#19191B;border-color:rgba(255,255,255,.10)}.meta{color:#A8A7A2}.note,.code-label{color:#8B8A85}.btn-primary{background:#F2F2EF;color:#141413}.btn-secondary,.code-box{background:#222225;color:#F2F2EF;border-color:rgba(255,255,255,.10)}}"#;

async fn invite_landing_page(State(state): St, headers: HeaderMap, Path(code): Path<String>) -> Response {
    let normalized = invites::normalize_code(&code);
    let app_base_url = resolve_app_base_url(&state);
    let preview = match enforce_rate(&state, "invite_preview", &format!("ip:{}", request_ip(&headers)), 60, 3600).await {
        Ok(()) => invites::preview(&state.db, &normalized).await,
        Err(err) => Err(err),
    };
    let (status, body_html) = match preview {
        Ok(info) => {
            let (ws_name, inviter, code_esc) = (html_escape(&info.workspace_name), html_escape(info.inviter_name.as_deref().unwrap_or("团队成员")), html_escape(&info.code));
            let code_disp = html_escape(&invites::format_display_code(&info.code));
            let role_label = if info.role == "admin" { "管理员" } else { "成员" };
            let web_link = format!("{}/invite/#code={code_esc}", html_escape(&app_base_url));
            let restricted = if info.email_restricted { r#"<p class="note">此邀请仅限受邀邮箱账号接受。</p>"# } else { "" };
            (StatusCode::OK, format!(r#"<div class="badge">OarChat 工作区邀请</div><h1>加入「{ws_name}」</h1><p class="meta">{inviter} 邀请你以 <strong>{role_label}</strong> 身份加入 · 当前 {} 位成员</p>{restricted}<div class="actions"><a class="btn-primary" href="oarchat://invite/{code_esc}">在 OarChat 中打开</a><a class="btn-secondary" href="{web_link}">在网页端继续</a></div><div class="code-box"><span class="code-label">邀请码</span><code class="code-value">{code_disp}</code></div>"#, info.member_count))
        }
        Err(err) => {
            let (st, msg) = match &err {
                ApiError::BadRequest { message, .. } => (StatusCode::GONE, message.as_str()),
                ApiError::RateLimited { .. } => (StatusCode::TOO_MANY_REQUESTS, "请求过于频繁，请稍后再试。"),
                _ => (StatusCode::NOT_FOUND, "邀请链接无效或已失效。"),
            };
            (st, format!(r#"<div class="badge badge-muted">邀请不可用</div><h1>无法加入工作区</h1><p class="meta">{}</p><p class="note">请联系工作区管理员获取新的邀请链接或邀请码。</p>"#, html_escape(msg)))
        }
    };
    let html = format!(r#"<!doctype html><html lang="zh-CN"><head><meta charset="utf-8" /><meta name="viewport" content="width=device-width,initial-scale=1" /><title>OarChat 工作区邀请</title><style>{INVITE_PAGE_STYLE}</style></head><body><main class="card">{body_html}</main></body></html>"#);
    html_security_response(status, "default-src 'none'; style-src 'unsafe-inline'; img-src data:; frame-ancestors 'none'", html)
}

fn html_security_response(status: StatusCode, csp: &str, html: impl Into<Body>) -> Response {
    let mut resp = (
        status,
        [
            (CONTENT_TYPE, "text/html; charset=utf-8"),
            (CACHE_CONTROL, "no-store"),
            (REFERRER_POLICY, "no-referrer"),
        ],
        html.into(),
    )
        .into_response();
    if let Ok(val) = HeaderValue::from_str(csp) {
        resp.headers_mut().insert(CONTENT_SECURITY_POLICY, val);
    }
    resp
}

user_ep! { revoke_workspace_invite(st, actor_id, headers; Path((ws_id, inv_id)): Path<(Uuid, Uuid)>) -> Json<Value> {
    invites::revoke(&st.db, ws_id, inv_id, actor_id, audit::client_ip(&headers)).await?; ok_json()
} }

user_ep! { accept_workspace_invite(st, uid, headers; Path(code): Path<String>) -> Json<AcceptInviteDto> {
    enforce_rate(&st, "invite_accept", &format!("user:{uid}"), 20, 3600).await?;
    enforce_rate(&st, "invite_accept", &format!("ip:{}", request_ip(&headers)), 20, 3600).await?;
    let (workspace, joined) = invites::accept_with_plans(&st.db, &code, uid, audit::client_ip(&headers), &st.runtime.load().plans).await?;
    if joined {
        broadcast_invite_grant(&st, workspace.id, uid).await;
    }
    Ok(Json(AcceptInviteDto { workspace, joined }))
} }

async fn publish_workspace_channel_grants(state: &AppState, workspace_id: Uuid, user_id: Uuid, channel_ids: Vec<Uuid>) {
    if channel_ids.is_empty() {
        publish_event(state, json!({ "type": "channel.granted", "workspace_id": workspace_id, "target_user_id": user_id })).await;
    } else {
        for cid in channel_ids {
            publish_event(state, json!({ "type": "channel.granted", "channel_id": cid, "workspace_id": workspace_id, "target_user_id": user_id })).await;
        }
    }
}

async fn broadcast_invite_grant(state: &AppState, workspace_id: Uuid, user_id: Uuid) {
    let joined = db::workspace_channel_ids_for_user(&state.db, workspace_id, user_id).await.unwrap_or_default();
    publish_workspace_channel_grants(state, workspace_id, user_id, joined).await;
    if presence::is_online_state(state, user_id).await.unwrap_or(false) {
        let last_seen = presence::last_seen_state(state, user_id).await.ok().flatten().unwrap_or_else(Utc::now);
        publish_presence(state, user_id, &HashSet::from([workspace_id]), "online", last_seen).await;
    }
}

user_ep! { audit_logs(st, uid; Query(q): Query<AuditLogQuery>) -> Json<Vec<AuditLogDto>> {
    let filter = audit::AuditLogFilter {
        action: q.action.as_deref().filter(|v| !v.is_empty()), category: q.category.as_deref().filter(|v| !v.is_empty()),
        actor_id: q.actor_id, system_only: q.system_only.unwrap_or(false), query: q.q.as_deref().filter(|v| !v.is_empty()), since: q.since,
    };
    let mut rows = audit::list_logs_for_user_filtered(&st.db, q.workspace_id, uid, q.limit.unwrap_or(30), q.before_id, &filter).await?;
    if st.demo_sandbox_mode {
        for r in &mut rows {
            r.ip = None;
        }
    }
    Ok(Json(rows))
} }

#[derive(Debug, serde::Deserialize)]
struct AuditLogExportQuery {
    workspace_id: Uuid,
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    action: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    actor_id: Option<Uuid>,
    #[serde(default)]
    system_only: Option<bool>,
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    since: Option<DateTime<Utc>>,
}

user_ep! { export_audit_logs(st, uid, headers; Query(q): Query<AuditLogExportQuery>) -> Response {
    let fmt = q.format.as_deref().unwrap_or("csv").trim().to_ascii_lowercase();
    if !matches!(fmt.as_str(), "csv" | "jsonl") {
        return Err(bad_req("invalid_export_format", "审计日志导出仅支持 csv 或 jsonl"));
    }
    let filter = audit::AuditLogFilter {
        action: q.action.as_deref().filter(|v| !v.is_empty()), category: q.category.as_deref().filter(|v| !v.is_empty()),
        actor_id: q.actor_id, system_only: q.system_only.unwrap_or(false), query: q.q.as_deref().filter(|v| !v.is_empty()), since: q.since,
    };
    let mut logs = audit::list_logs_for_export(&st.db, q.workspace_id, uid, &filter, 10_000).await?;
    if st.demo_sandbox_mode {
        for r in &mut logs {
            r.ip = None;
        }
    }
    let date_tag = Utc::now().format("%Y%m%d");
    let (ctype, fname, body) = if fmt == "jsonl" {
        ("application/x-ndjson; charset=utf-8", format!("audit-logs-{date_tag}.jsonl"), exports::format_audit_logs_jsonl(&logs))
    } else {
        ("text/csv; charset=utf-8", format!("audit-logs-{date_tag}.csv"), exports::format_audit_logs_csv(&logs))
    };
    audit_log!(&st, &headers, Some(q.workspace_id), Some(uid), "audit.export", "workspace", q.workspace_id, json!({ "format": fmt, "count": logs.len() }));
    let mut resp = ([(CONTENT_TYPE, ctype), (CACHE_CONTROL, "no-store")], body).into_response();
    if let Ok(cd) = HeaderValue::from_str(&format!("attachment; filename=\"{fname}\"")) {
        resp.headers_mut().insert(CONTENT_DISPOSITION, cd);
    }
    Ok(resp)
} }

user_ep! { list_workspace_exports(st, uid; Path(ws_id): Path<Uuid>) -> Json<WorkspaceExportsResponse> {
    Ok(Json(exports::list_workspace_exports(&st.db, ws_id, uid).await?))
} }

user_ep! { create_workspace_export(st, uid, headers; Path(ws_id): Path<Uuid>, Json(req): Json<CreateWorkspaceExportRequest>) -> Json<ExportJobDto> {
    if st.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_disabled",
            "在线演示沙盒已禁用大体积数据导出任务",
        ));
    }
    Ok(Json(exports::create_workspace_export(st.clone(), ws_id, uid, req, audit::client_ip(&headers)).await?))
} }

user_ep! { remind_export_consent(st, uid, headers; Path(ws_id): Path<Uuid>) -> Json<ExportConsentRemindResponse> {
    if st.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_disabled",
            "在线演示沙盒已禁用外部邮件提醒",
        ));
    }
    if db::workspace_role(&st.db, ws_id, uid).await?.as_deref() != Some("owner") {
        return Err(ApiError::Forbidden);
    }
    enforce_rate(&st, "export_remind_consent", &ws_id.to_string(), 5, 3600).await?;
    Ok(Json(exports::remind_consent(&st, ws_id, uid, audit::client_ip(&headers)).await?))
} }

user_ep! { create_channel_export(st, uid, headers; Path(channel_id): Path<Uuid>, Json(req): Json<CreateChannelExportRequest>) -> Json<ExportJobDto> {
    if st.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_disabled",
            "在线演示沙盒已禁用频道导出任务",
        ));
    }
    Ok(Json(exports::create_channel_export(st.clone(), channel_id, uid, req, audit::client_ip(&headers)).await?))
} }

user_ep! { list_personal_exports(st, uid) -> Json<PersonalExportsResponse> {
    Ok(Json(exports::list_personal_exports(&st.db, uid).await?))
} }

user_ep! { create_personal_export(st, uid, headers; Json(req): Json<CreatePersonalExportRequest>) -> Json<ExportJobDto> {
    if st.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_disabled",
            "在线演示沙盒已禁用个人数据导出任务",
        ));
    }
    Ok(Json(exports::create_personal_export(st.clone(), uid, req, audit::client_ip(&headers)).await?))
} }

user_ep! { get_export_job(st, uid; Path(job_id): Path<Uuid>) -> Json<ExportJobDto> {
    Ok(Json(exports::get_authorized_export_job(&st.db, job_id, uid).await?))
} }

user_ep! { get_export_download_url(st, uid, headers; Path(job_id): Path<Uuid>) -> Json<ExportDownloadUrlResponse> {
    Ok(Json(exports::get_download_url(&st, job_id, uid, audit::client_ip(&headers)).await?))
} }

user_ep! { download_export_file(st, uid, headers; Path(job_id): Path<Uuid>) -> Response {
    let (fname, size_bytes, stream) =
        exports::open_export_download_stream(&st, job_id, uid, audit::client_ip(&headers)).await?;
    let mut resp = (
        [(CONTENT_TYPE, "application/octet-stream"), (CACHE_CONTROL, "no-store")],
        Body::from_stream(stream),
    )
        .into_response();
    let safe_name: String = fname.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')).collect();
    if let Ok(cd) = HeaderValue::from_str(&format!("attachment; filename=\"{}\"", if safe_name.is_empty() { "oarchat-export.zip".to_string() } else { safe_name })) {
        resp.headers_mut().insert(CONTENT_DISPOSITION, cd);
    }
    if let Some(sz) = size_bytes.filter(|&n| n >= 0)
        && let Ok(cl) = HeaderValue::from_str(&sz.to_string())
    {
        resp.headers_mut().insert(CONTENT_LENGTH, cl);
    }
    Ok(resp)
} }

user_ep! { cancel_export_job(st, uid, headers; Path(job_id): Path<Uuid>) -> Json<ExportJobDto> {
    Ok(Json(exports::cancel_export_job(&st, job_id, uid, audit::client_ip(&headers)).await?))
} }

user_ep! { list_siem_tokens(st, uid; Path(ws_id): Path<Uuid>) -> Json<Vec<SiemTokenDto>> {
    if !matches!(db::workspace_role(&st.db, ws_id, uid).await?.as_deref(), Some("owner" | "admin")) {
        return Err(ApiError::Forbidden);
    }
    Ok(Json(exports::list_siem_tokens(&st.db, ws_id).await?))
} }

user_ep! { create_siem_token(st, uid, headers; Path(ws_id): Path<Uuid>, Json(req): Json<CreateSiemTokenRequest>) -> Json<CreatedSiemTokenDto> {
    if st.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_disabled",
            "在线演示沙盒模式已关闭 SIEM 审计流令牌创建",
        ));
    }
    let snap = st.runtime.load();
    Ok(Json(exports::create_siem_token_with_snap(&st.db, ws_id, uid, &req.name, audit::client_ip(&headers), &snap).await?))
} }

user_ep! { revoke_siem_token(st, uid, headers; Path((ws_id, token_id)): Path<(Uuid, Uuid)>) -> Json<Value> {
    exports::revoke_siem_token(&st.db, ws_id, token_id, uid, audit::client_ip(&headers)).await?;
    Ok(Json(json!({ "ok": true })))
} }

#[derive(Debug, serde::Deserialize)]
struct SiemStreamQuery {
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    after_id: Option<i64>,
    #[serde(default)]
    limit: Option<i64>,
}

raw_ep! { stream_siem_audit_logs(st, headers; Path(ws_id): Path<Uuid>, Query(q): Query<SiemStreamQuery>) -> Response {
    if st.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_disabled",
            "在线演示沙盒模式已关闭 SIEM 审计流导出",
        ));
    }
    let client_ip = request_ip(&headers);
    enforce_rate(&st, "siem_stream_ip", &client_ip, 120, 60).await?;
    let tok = bearer_token(&headers).ok_or(ApiError::Unauthorized)?;
    let authorized = if tok.starts_with("oar_siem_") {
        exports::verify_siem_token(&st.db, ws_id, &tok).await?
    } else {
        let uid = require_user(&headers, &st).await?;
        matches!(db::workspace_role(&st.db, ws_id, uid).await?.as_deref(), Some("owner" | "admin"))
    };
    if !authorized {
        return Err(ApiError::Forbidden);
    }
    enforce_rate(&st, "siem_stream", &format!("{ws_id}:{client_ip}"), 60, 60).await?;
    // Enforce live plan entitlement `audit_export_siem` on every SIEM stream pull (including after downgrade).
    let snap = st.runtime.load();
    billing::require_audit_export_siem_for_snap(&st.db, ws_id, &snap).await?;

    if q.after_id.is_some_and(|id| id < 0) {
        return Err(ApiError::bad_request(
            "invalid_siem_cursor",
            "无效的 SIEM 游标格式",
        ));
    }
    let parsed_cursor = match q.cursor.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(audit::parse_siem_cursor_typed(raw).ok_or_else(|| {
            ApiError::bad_request("invalid_siem_cursor", "无效的 SIEM 游标格式")
        })?),
        None => None,
    };
    let (logs, next_cursor) =
        audit::list_logs_siem_stream_typed(&st.db, ws_id, parsed_cursor, q.after_id, q.limit.unwrap_or(200)).await?;
    let body = exports::format_audit_logs_jsonl(&logs);
    let mut resp = ([(CONTENT_TYPE, "application/x-ndjson; charset=utf-8"), (CACHE_CONTROL, "no-store")], body).into_response();
    if let Ok(v) = HeaderValue::from_str(&next_cursor) {
        resp.headers_mut().insert("x-oarchat-next-cursor", v);
    }
    Ok(resp)
} }

#[derive(Debug, serde::Deserialize)]
struct UploadImportQuery {
    source: String,
    #[serde(default, alias = "filename")]
    file_name: Option<String>,
    #[serde(default)]
    team_filter: Option<String>,
    #[serde(default)]
    zulip_topic_mode: Option<String>,
}

user_ep! { list_workspace_imports(st, uid; Path(ws_id): Path<Uuid>) -> Json<WorkspaceImportsResponse> {
    Ok(Json(imports::list_workspace_imports(&st.db, ws_id, uid).await?))
} }

user_ep! { upload_workspace_import(st, uid, headers; Path(ws_id): Path<Uuid>, Query(q): Query<UploadImportQuery>, request_body: Body) -> Json<ImportPreviewResponse> {
    if st.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_disabled",
            "在线演示沙盒已禁用归档上传导入",
        ));
    }
    // 1. Authenticate, check workspace import RBAC, rate-limit uploads, and check staging quota BEFORE reading body!
    let (source, _) = imports::require_import_upload_permission(&st.db, ws_id, uid, &q.source).await?;
    enforce_rate(&st, "import_upload", &uid.to_string(), 10, 3600).await?;
    let declared_len = headers
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<usize>().ok());
    if let Some(cl) = declared_len
        && cl > imports::MAX_UPLOAD_ARCHIVE_BYTES
    {
        return Err(ApiError::bad_request(
            "import_archive_too_large",
            "在线上传单包上限为 128 MB，更大归档请使用 oarchat-server CLI 导入",
        ));
    }
    imports::ensure_import_staging_quota(&st, ws_id, uid, declared_len.unwrap_or(0) as i64).await?;

    // 2. Stream body with strict cumulative 128 MB limit, 15-minute total wall-clock timeout,
    // 60-second per-chunk idle timeout, and incremental process memory budget ONLY for received bytes
    // (never reserve upfront on unverified Content-Length or hold parse semaphore across slow network I/O).
    let mut mem_guards = Vec::new();
    let mut raw_bytes = Vec::with_capacity(declared_len.unwrap_or(0).min(1024 * 1024));
    tokio::time::timeout(Duration::from_secs(900), async {
        let mut stream = request_body.into_data_stream();
        while let Some(chunk_res) = tokio::time::timeout(Duration::from_secs(60), stream.next())
            .await
            .map_err(|_| bad_req("upload_interrupted", "归档上传超时中断，请重试"))?
        {
            let chunk =
                chunk_res.map_err(|_| bad_req("upload_interrupted", "归档上传流中断，请重试"))?;
            if chunk.is_empty() {
                continue;
            }
            let next_len = raw_bytes.len().saturating_add(chunk.len());
            if next_len > imports::MAX_UPLOAD_ARCHIVE_BYTES {
                return Err(ApiError::bad_request(
                    "import_archive_too_large",
                    "在线上传单包上限为 128 MB，更大归档请使用 oarchat-server CLI 导入",
                ));
            }
            let g = st
                .import_memory_budget
                .try_reserve(chunk.len() as u64)
                .ok_or_else(|| {
                    ApiError::service_unavailable(
                        "import_memory_budget_exceeded",
                        "当前服务器导入解析内存预算已满，请稍后重试或改用 CLI 导入",
                        10,
                    )
                })?;
            mem_guards.push(g);
            raw_bytes.extend_from_slice(&chunk);
        }
        Ok::<(), ApiError>(())
    })
    .await
    .map_err(|_| bad_req("upload_interrupted", "归档上传总耗时超过 15 分钟上限，请改用 CLI 导入"))??;

    // 3. Acquire process-wide parse semaphore ONLY after body upload has completed.
    let _parse_permit = st
        .import_parse_semaphore
        .clone()
        .try_acquire_owned()
        .map_err(|_| {
            ApiError::service_unavailable(
                "import_server_busy",
                "当前服务器正在解析其他大型导入归档，请稍后重试",
                5,
            )
        })?;

    // 4. Passphrase is ONLY accepted via HTTP header (never URL query string) (#30).
    let fname = q.file_name.unwrap_or_else(|| format!("{source}-import.zip"));
    let hdr_pass = headers
        .get("x-oarchat-import-passphrase")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let allow_unencrypted_stub = hdr_pass.is_none();
    let opts = imports::ParseOptions {
        team_filter: q.team_filter,
        zulip_topic_mode: q.zulip_topic_mode,
        passphrase: hdr_pass,
        allow_encrypted_preview_without_passphrase: allow_unencrypted_stub,
        limits: imports::ArchiveReadLimits::online(st.import_memory_budget.clone()),
    };
    let res = imports::upload_and_preview_import(
        st.clone(),
        ws_id,
        uid,
        &source,
        &fname,
        std::sync::Arc::new(raw_bytes),
        opts,
        audit::client_ip(&headers),
    )
    .await?;
    drop(mem_guards);
    Ok(Json(res))
} }

user_ep! { get_import_job(st, uid; Path(job_id): Path<Uuid>) -> Json<ImportJobDto> {
    Ok(Json(imports::get_authorized_import_job(&st.db, job_id, uid).await?))
} }

user_ep! { repreview_import_job(st, uid; Path(job_id): Path<Uuid>, Json(req): Json<PreviewImportRequest>) -> Json<ImportPreviewResponse> {
    enforce_rate(&st, "import_repreview", &uid.to_string(), 20, 3600).await?;
    Ok(Json(imports::repreview_import(&st, job_id, uid, req).await?))
} }

user_ep! { start_import_job(st, uid, headers; Path(job_id): Path<Uuid>, Json(req): Json<StartImportRequest>) -> Json<ImportJobDto> {
    if st.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_disabled",
            "在线演示沙盒已禁用数据导入任务",
        ));
    }
    Ok(Json(imports::start_import_job(st.clone(), job_id, uid, req, audit::client_ip(&headers)).await?))
} }

user_ep! { get_import_report(st, uid; Path(job_id): Path<Uuid>) -> Json<ImportReportResponse> {
    Ok(Json(imports::get_import_report(&st.db, job_id, uid).await?))
} }

user_ep! { cancel_import_job(st, uid, headers; Path(job_id): Path<Uuid>) -> Json<ImportJobDto> {
    Ok(Json(imports::cancel_import_job(&st, job_id, uid, audit::client_ip(&headers)).await?))
} }

user_ep! { rollback_import_job(st, uid, headers; Path(job_id): Path<Uuid>) -> Json<ImportJobDto> {
    Ok(Json(imports::rollback_import_job(&st, job_id, uid, audit::client_ip(&headers)).await?))
} }

user_ep! { workspace_members(st, actor_id; Path(ws_id): Path<Uuid>) -> Json<Vec<WorkspaceMemberDto>> {
    let members = db::workspace_members_info(&st.db, ws_id, actor_id).await?;
    let uids: Vec<Uuid> = members.iter().map(|r| r.0).collect();
    let seen_map = presence::last_seen_batch_state(&st, &uids).await.unwrap_or_default();
    let hidden = hidden_online_user_ids_fail_closed(&st, &uids, "workspace_members").await;
    Ok(Json(members.into_iter().map(|(user_id, display_name, role, avatar_file_id, status, joined_at, deactivated, title, profile_version)| {
        let last_seen = (!hidden.contains(&user_id)).then(|| seen_map.get(&user_id).copied().flatten()).flatten();
        WorkspaceMemberDto { user_id, display_name, role, avatar_file_id, title, status, joined_at, last_seen, deactivated, profile_version }
    }).collect()))
} }

user_ep! { workspace_presence(st, actor_id; Path(ws_id): Path<Uuid>) -> Json<Vec<PresenceDto>> {
    let members = db::workspace_members_info(&st.db, ws_id, actor_id).await?;
    let uids: Vec<Uuid> = members.iter().filter(|r| !r.6).map(|r| r.0).collect();
    let (online_map, hidden) = online_and_hidden(&st, &uids, "workspace_presence").await;
    let online_ids: Vec<Uuid> = members.iter().filter(|r| !r.6 && !hidden.contains(&r.0) && online_map.get(&r.0).copied().unwrap_or(false)).map(|r| r.0).collect();
    if online_ids.is_empty() { return Ok(Json(Vec::new())); }
    let seen_map = presence::last_seen_batch_state(&st, &online_ids).await.unwrap_or_default();
    Ok(Json(members.into_iter()
        .filter(|(uid, _, _, _, _, _, deact, _, _)| !*deact && !hidden.contains(uid) && online_map.get(uid).copied().unwrap_or(false))
        .map(|(user_id, display_name, _, _, _, _, _, _, _)| PresenceDto { user_id, display_name, status: "online".to_string(), last_seen: seen_map.get(&user_id).copied().flatten() })
        .collect()))
} }

user_ep! { channel_members(st, actor_id; Path(channel_id): Path<Uuid>) -> Json<Vec<ChannelMemberDto>> {
    let members = db::channel_members_info(&st.db, channel_id, actor_id).await?;
    let uids: Vec<Uuid> = members.iter().map(|r| r.0).collect();
    let (online_map, hidden) = online_and_hidden(&st, &uids, "channel_members").await;
    Ok(Json(members.into_iter().map(|(id, display_name, role, avatar_file_id, status, title, profile_version)| {
        let online = !hidden.contains(&id) && online_map.get(&id).copied().unwrap_or(false);
        ChannelMemberDto { id, display_name, role, online, avatar_file_id, title, status, profile_version }
    }).collect()))
} }

user_ep! { add_channel_member(st, actor_id, headers; Path((cid, target_uid)): Path<(Uuid, Uuid)>) -> Json<Value> {
    let snap = st.runtime.load();
    let (added, unlinked_sites) =
        db::add_channel_member_with_analytics_unlinks_for_snap(&st.db, cid, target_uid, actor_id, Some(&snap)).await?;
    for sid in &unlinked_sites {
        st.analytics.invalidate_site_cache(sid);
    }
    if added {
        let brief = db::channel_brief(&st.db, cid).await?;
        audit_log!(&st, &headers, Some(brief.workspace_id), Some(actor_id), "channel.member_added", "user", target_uid, json!({ "channel_id": cid }));
        publish_event(&st, json!({ "type": "channel.granted", "channel_id": cid, "target_user_id": target_uid })).await;
    }
    Ok(Json(json!({ "ok": true, "added": added })))
} }

user_ep! { remove_channel_member(st, actor_id, headers; Path((cid, target_uid)): Path<(Uuid, Uuid)>) -> Json<Value> {
    db::remove_channel_member(&st.db, cid, target_uid, actor_id).await?;
    let brief = db::channel_brief(&st.db, cid).await?;
    audit_log!(&st, &headers, Some(brief.workspace_id), Some(actor_id), "channel.member_removed", "user", target_uid, json!({ "channel_id": cid }));
    publish_event(&st, json!({ "type": "channel.revoked", "channel_id": cid, "user_id": target_uid, "target_user_id": target_uid })).await;
    ok_json()
} }

user_ep! { edit_message(st, uid; Path(message_id): Path<Uuid>, Json(body): Json<EditMessageRequest>) -> Json<MessageDto> {
    let channel_id = messages::accessible_message_channel_id(&st.db, message_id, uid).await?;
    enforce_message_rate(&st, uid, channel_id).await?;
    let max_chars = st.runtime.load().messaging.max_message_chars;
    let mut content = json!({ "text": body.text });
    if let Some(map) = content.as_object_mut() {
        if let Some(ref ids) = body.mention_user_ids {
            map.insert("mention_user_ids".to_string(), Value::Array(ids.iter().take(50).map(|id| Value::String(id.to_string())).collect()));
        }
        if let Some(all) = body.mention_all {
            map.insert("mention_all".to_string(), Value::Bool(all));
        }
    }
    let edited = messages::edit_message_detailed_with_limit(&st.db, message_id, uid, content, max_chars).await?;
    let message = edited.message;
    let mut broadcast_msg = message.clone();
    broadcast_msg.saved = false;
    for r in &mut broadcast_msg.reactions {
        r.mine = false;
    }
    let mut ev = json!({ "type": "message.updated", "channel_id": message.channel_id, "message": broadcast_msg });
    if !edited.suppressed_user_ids.is_empty()
        && let Some(obj) = ev.as_object_mut()
    {
        obj.insert("_suppressed_user_ids".to_string(), json!(edited.suppressed_user_ids));
    }
    publish_event(&st, ev).await;
    Ok(Json(message))
} }

user_ep! { delete_message(st, uid, headers; Path(message_id): Path<Uuid>) -> Json<Value> {
    let out = messages::delete_message_with_files(&st.db, message_id, uid).await?;
    let deleted_file_ids: Vec<Uuid> = out.deleted_files.iter().map(|f| f.id).collect();
    if !out.deleted_files.is_empty() {
        files::spawn_deleted_storage_object_flush(st.clone());
    }
    if let Ok(brief) = db::channel_brief(&st.db, out.channel_id).await {
        audit_log!(&st, &headers, Some(brief.workspace_id), Some(uid), "message.delete", "message", message_id, jmap! { "channel_id": out.channel_id, "parent_id": out.parent_id, "deleted_file_ids": deleted_file_ids });
    }
    let mut ev = jmap! { "type": "message.deleted", "channel_id": out.channel_id, "message_id": message_id, "parent_id": out.parent_id, "deleted_file_ids": deleted_file_ids };
    if let Some(cnt) = out.parent_reply_count
        && let Some(obj) = ev.as_object_mut()
    {
        obj.insert("parent_reply_count".to_string(), json!(cnt));
    }
    if !out.suppressed_user_ids.is_empty()
        && let Some(obj) = ev.as_object_mut()
    {
        obj.insert("_suppressed_user_ids".to_string(), json!(out.suppressed_user_ids));
    }
    publish_event(&st, ev).await;
    Ok(Json(json!({ "ok": true, "deleted_file_ids": deleted_file_ids })))
} }

user_ep! { toggle_reaction(st, uid; Path(message_id): Path<Uuid>, Json(body): Json<ReactionRequest>) -> Json<crate::models::ReactionResponse> {
    let emoji = body.emoji.trim();
    if emoji.is_empty() || emoji.chars().count() > 16 {
        return Err(bad_req("emoji_invalid", "回应表情不合法"));
    }
    let channel_id = messages::accessible_message_channel_id(&st.db, message_id, uid).await?;
    enforce_message_rate(&st, uid, channel_id).await?;
    let (resp, suppressed_user_ids) = messages::toggle_reaction_detailed(&st.db, message_id, uid, emoji).await?;
    let active = resp.reactions.iter().any(|r| r.emoji == emoji && r.mine);
    let reactions: Vec<_> = resp.reactions.iter().cloned().map(|mut r| { r.mine = false; r }).collect();
    let mut ev = jmap! { "type": "reaction.updated", "channel_id": resp.channel_id, "message_id": resp.message_id, "reactions": reactions, "user_id": uid, "emoji": emoji, "active": active };
    if !suppressed_user_ids.is_empty()
        && let Some(obj) = ev.as_object_mut()
    {
        obj.insert("_suppressed_user_ids".to_string(), json!(suppressed_user_ids));
    }
    publish_event(&st, ev).await;
    Ok(Json(resp))
} }

user_ep! { get_message(st, uid; Path(id): Path<Uuid>) -> Json<MessageDto> { Ok(Json(messages::fetch_message(&st.db, id, uid).await?)) } }
user_ep! { save_later(st, uid; Path(id): Path<Uuid>) -> Json<Value> { messages::save_later(&st.db, id, uid).await?; ok_json() } }
user_ep! { remove_later(st, uid; Path(id): Path<Uuid>) -> Json<Value> { messages::remove_later(&st.db, id, uid).await?; ok_json() } }
user_ep! { later(st, uid; Query(q): Query<WorkspaceFilterQuery>) -> Json<Vec<LaterItemDto>> { Ok(Json(messages::list_later_in_workspace(&st.db, uid, q.workspace_id).await?)) } }
user_ep! { pin_message(st, uid; Path(id): Path<Uuid>) -> Json<Value> { messages::pin_message(&st.db, id, uid).await?; Ok(Json(json!({ "ok": true, "pinned": true }))) } }
user_ep! { unpin_message(st, uid; Path(id): Path<Uuid>) -> Json<Value> { messages::unpin_message(&st.db, id, uid).await?; Ok(Json(json!({ "ok": true, "pinned": false }))) } }
user_ep! { pinned_messages(st, uid; Path(cid): Path<Uuid>) -> Json<Vec<PinnedMessageDto>> { Ok(Json(messages::list_pinned(&st.db, cid, uid).await?)) } }
user_ep! { save_message(st, uid; Path(id): Path<Uuid>) -> Json<Value> { messages::save_message(&st.db, id, uid).await?; Ok(Json(json!({ "ok": true, "saved": true }))) } }
user_ep! { unsave_message(st, uid; Path(id): Path<Uuid>) -> Json<Value> { messages::unsave_message(&st.db, id, uid).await?; Ok(Json(json!({ "ok": true, "saved": false }))) } }
user_ep! { saved_messages(st, uid; Query(q): Query<WorkspaceFilterQuery>) -> Json<Vec<SavedItemDto>> { Ok(Json(messages::list_saved_in_workspace(&st.db, uid, q.workspace_id).await?)) } }
user_ep! { save_draft(st, uid; Path(cid): Path<Uuid>, Json(b): Json<DraftRequest>) -> Json<Value> {
    let saved = drafts::save_draft_with_mentions(&st.db, cid, uid, b.thread_id, &b.text, b.mentions.as_deref(), st.runtime.load().messaging.max_draft_chars).await?;
    Ok(Json(json!({ "ok": true, "deleted": !saved })))
} }
user_ep! { remove_draft(st, uid; Path(cid): Path<Uuid>, Query(q): Query<DraftQuery>) -> Json<Value> { drafts::delete_draft(&st.db, cid, uid, q.thread_id).await?; ok_json() } }
user_ep! { list_drafts(st, uid) -> Json<Vec<DraftDto>> { Ok(Json(drafts::list_drafts(&st.db, uid).await?)) } }
user_ep! { list_replies(st, uid; Path(id): Path<Uuid>) -> Json<Vec<MessageDto>> { Ok(Json(messages::list_thread_replies(&st.db, id, uid).await?)) } }
user_ep! { follow_thread(st, uid; Path(id): Path<Uuid>) -> Json<Value> { messages::follow_thread(&st.db, uid, id).await?; Ok(Json(json!({ "following": true }))) } }
user_ep! { unfollow_thread(st, uid; Path(id): Path<Uuid>) -> Json<Value> { messages::unfollow_thread(&st.db, uid, id).await?; Ok(Json(json!({ "following": false }))) } }

user_ep! { send_reply(st, uid; Path(message_id): Path<Uuid>, Json(body): Json<SendMessageRequest>) -> (StatusCode, Json<MessageDto>) {
    let content = prepare_rest_message_content(&st.runtime.load(), &body)?;
    let parent = messages::fetch_message(&st.db, message_id, uid).await?;
    send_message_or_reply(&st, uid, parent.channel_id, Some(message_id), body, content).await
} }

raw_ep! { ws_handler(state, headers; resolved_ip: Option<Extension<ResolvedClientIp>>, Query(query): Query<WsQuery>, ws: WebSocketUpgrade) -> Response {
    if query.token.as_deref().is_some_and(|v| !v.trim().is_empty()) {
        return Err(ApiError::unauthorized(
            "ws_query_token_forbidden",
            "不再支持通过 URL 查询参数传递 WebSocket 凭证，请改用 Authorization 请求头或 Sec-WebSocket-Protocol 子协议",
        ));
    }
    let mut used_subprotocol = false;
    let sub_tok = headers.get_all("sec-websocket-protocol").iter().filter_map(|v| v.to_str().ok()).find_map(|raw| {
        raw.split(',').map(str::trim).find_map(|item| item.strip_prefix("oarchat-bearer.")).filter(|t| !t.is_empty()).map(str::to_string)
    });
    let token = bearer_token(&headers)
        .or_else(|| { used_subprotocol = sub_tok.is_some(); sub_tok })
        .filter(|v| !v.is_empty())
        .ok_or(ApiError::Unauthorized)?;
    let (user_id, token_version, session_id) = require_ws_session(&token, &state).await?;
    let supports_direct_mentions = query.v.unwrap_or(1) >= 2;
    let socket_ip = resolved_ip
        .map(|Extension(ResolvedClientIp(ip))| ip)
        .or_else(|| audit::client_ip(&headers))
        .or_else(|| {
            headers
                .contains_key(INTERNAL_UNRESOLVED_FORWARDED_HDR)
                .then(|| request_ip(&headers))
        });
    let mut upgraded = ws.max_message_size(512 * 1024).max_frame_size(512 * 1024);
    if used_subprotocol {
        upgraded = upgraded.protocols(["oarchat.v2"]);
    }
    Ok(upgraded.on_upgrade(move |socket| {
        handle_socket(socket, state, user_id, token, token_version, session_id, socket_ip, supports_direct_mentions)
    }).into_response())
} }

#[derive(Default)]
struct ChannelAccess {
    channels: HashSet<Uuid>,
    version: u64,
}

impl ChannelAccess {
    fn apply_snapshot(&mut self, next: HashSet<Uuid>, version_before: u64) -> Option<Vec<Uuid>> {
        if self.version != version_before {
            return None;
        }
        let removed = self.channels.difference(&next).copied().collect();
        self.channels = next;
        self.version = self.version.wrapping_add(1);
        Some(removed)
    }

    fn revoke(&mut self, channel_id: Uuid) -> bool {
        let removed = self.channels.remove(&channel_id);
        self.version = self.version.wrapping_add(1);
        removed
    }

    fn invalidate(&mut self) {
        self.channels.clear();
        self.version = self.version.wrapping_add(1);
    }
}

#[derive(Default)]
struct WorkspaceAccess {
    workspaces: HashSet<Uuid>,
    roles: std::collections::HashMap<Uuid, String>,
    version: u64,
}

impl WorkspaceAccess {
    fn apply_role_snapshot(
        &mut self,
        next: std::collections::HashMap<Uuid, String>,
        version_before: u64,
    ) -> Option<Vec<Uuid>> {
        if self.version != version_before {
            return None;
        }
        let next_ids: HashSet<Uuid> = next.keys().copied().collect();
        let removed = self.workspaces.difference(&next_ids).copied().collect();
        self.workspaces = next_ids;
        self.roles = next;
        self.version = self.version.wrapping_add(1);
        Some(removed)
    }

    fn set_role(&mut self, workspace_id: Uuid, role: String) {
        self.workspaces.insert(workspace_id);
        self.roles.insert(workspace_id, role);
        self.version = self.version.wrapping_add(1);
    }

    fn role(&self, workspace_id: Uuid) -> Option<&str> {
        self.roles.get(&workspace_id).map(String::as_str)
    }

    fn revoke(&mut self, workspace_id: Uuid) -> bool {
        let removed = self.workspaces.remove(&workspace_id);
        self.roles.remove(&workspace_id);
        self.version = self.version.wrapping_add(1);
        removed
    }
}

const MAX_WS_CHANNEL_MISS_RETRIES: usize = 3;

async fn ensure_ws_channel_allowed(state: &AppState, allowed: &RwLock<ChannelAccess>, workspaces: &RwLock<WorkspaceAccess>, user_id: Uuid, channel_id: Uuid) -> bool {
    if allowed.read().await.channels.contains(&channel_id) {
        return true;
    }
    if enforce_rate(state, "ws_channel_miss", &user_id.to_string(), 30, 60).await.is_err() {
        return false;
    }
    resolve_ws_channel_miss(allowed, workspaces, channel_id, || db::channel_member_workspace(&state.db, channel_id, user_id)).await
}

async fn resolve_ws_channel_miss<F, Fut>(allowed: &RwLock<ChannelAccess>, workspaces: &RwLock<WorkspaceAccess>, channel_id: Uuid, mut lookup_workspace: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = ApiResult<Option<Uuid>>>,
{
    for _ in 0..MAX_WS_CHANNEL_MISS_RETRIES {
        let (ver_before, ws_ver_before) = {
            let g = allowed.read().await;
            if g.channels.contains(&channel_id) {
                return true;
            }
            (g.version, workspaces.read().await.version)
        };
        let Ok(Some(workspace_id)) = lookup_workspace().await else { return false };
        let mut g = allowed.write().await;
        let mut wg = workspaces.write().await;
        if g.version == ver_before && wg.version == ws_ver_before {
            if g.channels.insert(channel_id) {
                g.version = g.version.wrapping_add(1);
            }
            if wg.workspaces.insert(workspace_id) {
                wg.version = wg.version.wrapping_add(1);
            }
            return true;
        }
    }
    false
}

async fn allow_soft_rate(state: &AppState, scope: &str, id: &str, limit: u32, window_secs: u64) -> bool {
    if let Some(mut redis) = state.redis.clone() {
        match ratelimit::check(&mut redis, scope, id, limit, window_secs).await {
            Ok(d) => d.allowed,
            Err(error) => {
                tracing::warn!(?error, scope, "redis soft rate limiter failed; falling back to local in-memory limiter");
                state.memory.rate_limiter.check(scope, id, limit, window_secs).allowed
            }
        }
    } else {
        state.memory.rate_limiter.check(scope, id, limit, window_secs).allowed
    }
}

fn spawn_ws_membership_monitor(
    state: AppState,
    user_id: Uuid,
    allowed: Arc<RwLock<ChannelAccess>>,
    workspaces: Arc<RwLock<WorkspaceAccess>>,
    direct_tx: mpsc::Sender<String>,
    stop_on_full: watch::Sender<bool>,
    mut stop_rx: watch::Receiver<bool>,
) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(30));
        interval.tick().await;
        loop {
            tokio::select! {
                _ = stop_rx.changed() => break,
                _ = interval.tick() => {
                    let ver_before = allowed.read().await.version;
                    if let Ok(ids) = db::channel_ids_for_user(&state.db, user_id).await {
                        let removed = allowed.write().await.apply_snapshot(ids.into_iter().collect(), ver_before);
                        for cid in removed.into_iter().flatten() {
                            queue_direct(&direct_tx, &stop_on_full, json!({ "type": "channel.revoked", "channel_id": cid, "user_id": user_id, "target_user_id": user_id }).to_string());
                        }
                    }
                    let ws_ver_before = workspaces.read().await.version;
                    if let Ok(ws_roles) = db::workspace_roles_for_user(&state.db, user_id).await {
                        let removed_ws = workspaces.write().await.apply_role_snapshot(ws_roles, ws_ver_before);
                        for wid in removed_ws.into_iter().flatten() {
                            queue_direct(&direct_tx, &stop_on_full, json!({ "type": "workspace.revoked", "workspace_id": wid, "target_user_id": user_id }).to_string());
                        }
                    }
                }
            }
        }
    });
}

const WS_SESSION_REVALIDATION_MAX_INTERVAL: Duration = Duration::from_secs(120);
const WS_RECHECK_MAX_CONSECUTIVE_ERRORS: u8 = 4;

fn ws_session_revalidation_interval(configured: Duration) -> Duration {
    configured.min(WS_SESSION_REVALIDATION_MAX_INTERVAL).max(Duration::from_millis(10))
}

fn spawn_ws_auth_rechecker(state: AppState, token: String, socket_ip: Option<String>, direct_tx: mpsc::Sender<String>, auth_stop_tx: watch::Sender<bool>) {
    let mut stop_watch = auth_stop_tx.subscribe();
    tokio::spawn(async move {
        let interval = ws_session_revalidation_interval(state.ws_token_recheck_interval);
        // Spread reconnect storms across the interval with per-connection random initial jitter
        // (up to half the interval when >= 5s; skipped for sub-second test intervals).
        if interval >= Duration::from_secs(5) {
            let max_jitter_ms = (interval.as_millis() as u64 / 2).max(1);
            let jitter_ms = rand::Rng::gen_range(&mut rand::rngs::OsRng, 0..max_jitter_ms);
            tokio::select! {
                _ = stop_watch.changed() => return,
                _ = tokio::time::sleep(Duration::from_millis(jitter_ms)) => {}
            }
        }
        let mut recheck_interval = tokio::time::interval(interval);
        recheck_interval.tick().await;
        let revoke_and_stop = |reason: &str| {
            queue_direct(&direct_tx, &auth_stop_tx, json!({ "type": "session.revoked", "reason": reason }).to_string());
            let _ = auth_stop_tx.send(true);
        };
        let mut consecutive_recheck_errors: u8 = 0;
        loop {
            tokio::select! {
                _ = stop_watch.changed() => break,
                _ = recheck_interval.tick() => {
                    if socket_ip.as_deref().is_some_and(|ip| check_ip_blacklist(&state, ip).is_err()) {
                        revoke_and_stop("ip_blocked");
                        break;
                    }
                    match crate::auth::revalidate_ws_token(&state, &token).await {
                        Ok(check) => {
                            consecutive_recheck_errors = 0;
                            if let Some(reason) = check.revocation_reason() {
                                revoke_and_stop(reason);
                                break;
                            }
                        }
                        Err(error) => {
                            consecutive_recheck_errors = consecutive_recheck_errors.saturating_add(1);
                            tracing::warn!(?error, consecutive_recheck_errors, "failed to revalidate websocket session");
                            if crate::auth::decode_token_for_state(&state, &token).is_err() {
                                revoke_and_stop("session_expired");
                                break;
                            }
                            if consecutive_recheck_errors >= WS_RECHECK_MAX_CONSECUTIVE_ERRORS {
                                // Stagger resync disconnects slightly so a brief PG failover
                                // does not trigger a synchronized reconnect storm across all sockets.
                                if interval >= Duration::from_secs(5) {
                                    let stagger_ms = rand::Rng::gen_range(&mut rand::rngs::OsRng, 0..5_000);
                                    tokio::select! {
                                        _ = stop_watch.changed() => break,
                                        _ = tokio::time::sleep(Duration::from_millis(stagger_ms)) => {}
                                    }
                                }
                                queue_direct(
                                    &direct_tx,
                                    &auth_stop_tx,
                                    json!({
                                        "type": "error",
                                        "code": "realtime_resync_required",
                                        "message": "实时连接需要重新同步"
                                    })
                                    .to_string(),
                                );
                                let _ = auth_stop_tx.send(true);
                                break;
                            }
                        }
                    }
                }
            }
        }
    });
}

enum WsBroadcastDecision {
    Continue,
    Send(String),
    CloseWith(Option<String>),
}

#[allow(clippy::too_many_arguments)]
async fn evaluate_ws_broadcast_event(
    event: Value,
    state: &AppState,
    user_id: Uuid,
    token: &str,
    token_hash: &str,
    socket_token_version: i32,
    socket_session_id: Option<Uuid>,
    socket_ip: Option<&str>,
    supports_direct_mentions: bool,
    allowed: &RwLock<ChannelAccess>,
    workspaces: &RwLock<WorkspaceAccess>,
) -> WsBroadcastDecision {
    let ev_type = event.get("type").and_then(Value::as_str);
    if ev_type == Some("server.resync") {
        let payload = match crate::auth::revalidate_ws_token(state, token).await {
            Ok(check) => match check.revocation_reason() {
                Some(reason) => json!({ "type": "session.revoked", "reason": reason }),
                None => json!({ "type": "error", "code": "realtime_resync_required", "message": "实时连接需要重新同步" }),
            },
            Err(error) => {
                tracing::warn!(?error, "failed to revalidate session after redis resync");
                json!({ "type": "error", "code": "realtime_resync_required", "message": "实时连接需要重新同步" })
            }
        };
        return WsBroadcastDecision::CloseWith(Some(payload.to_string()));
    }
    if ev_type == Some("jwt.keys_changed") {
        return if crate::auth::decode_token_for_state(state, token).is_err() {
            WsBroadcastDecision::CloseWith(Some(json!({ "type": "session.revoked", "reason": "session_expired" }).to_string()))
        } else {
            WsBroadcastDecision::Continue
        };
    }
    if ev_type == Some("ip.blacklist_updated") {
        return if socket_ip.is_some_and(|ip| check_ip_blacklist(state, ip).is_err()) {
            WsBroadcastDecision::CloseWith(Some(json!({ "type": "session.revoked", "reason": "ip_blocked" }).to_string()))
        } else {
            WsBroadcastDecision::Continue
        };
    }

    let target = targeted_user_id(&event);
    if target.is_some() && target != Some(user_id) {
        return WsBroadcastDecision::Continue;
    }
    let event_ws_id = || event.get("workspace_id").and_then(Value::as_str).and_then(|v| Uuid::parse_str(v).ok());

    if event
        .get("_only_user_id")
        .and_then(Value::as_str)
        .is_some_and(|only_uid| only_uid != user_id.to_string())
    {
        return WsBroadcastDecision::Continue;
    }
    if event
        .get("_suppressed_user_ids")
        .and_then(Value::as_array)
        .is_some_and(|arr| {
            let uid_str = user_id.to_string();
            arr.iter().any(|v| v.as_str() == Some(uid_str.as_str()))
        })
    {
        return WsBroadcastDecision::Continue;
    }
    if target == Some(user_id) {
        match ev_type {
            Some("channel.revoked") => {
                if let Some(cid) = realtime::event_channel_id(&event) {
                    allowed.write().await.revoke(cid);
                }
            }
            Some("_ws_role_changed") => {
                if let Some(wid) = event_ws_id()
                    && let Some(role) = event.get("role").and_then(Value::as_str)
                {
                    workspaces.write().await.set_role(wid, role.to_string());
                }
                return WsBroadcastDecision::Continue;
            }
            Some("channel.granted") => {
                if let Some(cid) = realtime::event_channel_id(&event) {
                    match db::channel_member_workspace(&state.db, cid, user_id).await {
                        Ok(Some(wid)) => {
                            let role_opt = db::workspace_role(&state.db, wid, user_id).await.ok().flatten();
                            let (mut g, mut wg) = (allowed.write().await, workspaces.write().await);
                            if g.channels.insert(cid) { g.version = g.version.wrapping_add(1); }
                            if let Some(r) = role_opt {
                                wg.set_role(wid, r);
                            } else if wg.workspaces.insert(wid) {
                                wg.version = wg.version.wrapping_add(1);
                            }
                        }
                        Ok(None) => return WsBroadcastDecision::Continue,
                        Err(error) => {
                            tracing::warn!(?error, "failed to verify channel grant");
                            return WsBroadcastDecision::CloseWith(None);
                        }
                    }
                } else if let Some(wid) = event_ws_id() {
                    match db::workspace_role(&state.db, wid, user_id).await {
                        Ok(Some(r)) => {
                            workspaces.write().await.set_role(wid, r);
                        }
                        Ok(None) => return WsBroadcastDecision::Continue,
                        Err(error) => {
                            tracing::warn!(?error, "failed to verify workspace grant");
                            return WsBroadcastDecision::CloseWith(None);
                        }
                    }
                }
            }
            Some("workspace.revoked") => {
                if let Some(wid) = event_ws_id() {
                    let (mut g, mut wg) = (allowed.write().await, workspaces.write().await);
                    g.invalidate();
                    wg.revoke(wid);
                }
            }
            Some("session.revoked") => {
                return if should_revoke_ws_session(&event, socket_token_version, token_hash, socket_session_id) {
                    WsBroadcastDecision::CloseWith(Some(event.to_string()))
                } else {
                    WsBroadcastDecision::Continue
                };
            }
            Some("message.ephemeral") => {
                let Some(cid) = realtime::event_channel_id(&event) else {
                    return WsBroadcastDecision::Continue;
                };
                if !allowed.read().await.channels.contains(&cid) {
                    return WsBroadcastDecision::Continue;
                }
            }
            _ => {}
        }
    }

    let mut redact_analytics_for_guest = false;
    let is_issue_event = matches!(ev_type, Some("issue.upserted" | "issue.deleted"));
    if is_issue_event {
        let Some(wid) = event_ws_id() else {
            return WsBroadcastDecision::Continue;
        };
        let (in_ws, cached_role) = {
            let wg = workspaces.read().await;
            (
                wg.workspaces.contains(&wid),
                wg.role(wid).map(str::to_string),
            )
        };
        if !in_ws {
            return WsBroadcastDecision::Continue;
        }
        let role = match cached_role {
            Some(r) => r,
            None => match db::workspace_role(&state.db, wid, user_id).await {
                Ok(Some(r)) => {
                    workspaces.write().await.set_role(wid, r.clone());
                    r
                }
                _ => "guest".to_string(),
            },
        };
        let cid = realtime::event_channel_id(&event);
        if role == "guest" {
            let allowed_ch = match cid {
                Some(c) => allowed.read().await.channels.contains(&c),
                None => false,
            };
            let restricted_issue = event.get("issue").is_some_and(|iss| {
                iss.get("status").and_then(Value::as_str) == Some("triage")
                    || iss.get("source_type").and_then(Value::as_str) == Some("beacon")
            });
            if !allowed_ch || restricted_issue {
                return WsBroadcastDecision::Continue;
            }
            redact_analytics_for_guest = true;
        } else if role != "owner" && role != "admin" {
            // Regular members can receive workspace-unscoped issues and public-channel issues
            // even without joining the public channel, but private-channel issues require
            // explicit channel membership (fail closed when `_channel_kind` is absent).
            if let Some(c) = cid {
                let is_public = event.get("_channel_kind").and_then(Value::as_str) == Some("public");
                if !is_public && !allowed.read().await.channels.contains(&c) {
                    return WsBroadcastDecision::Continue;
                }
            }
        }
    } else if target == Some(user_id) {
        // Already handled above; fall through to delivery.
    } else if let Some(cid) = realtime::event_channel_id(&event) {
        if !allowed.read().await.channels.contains(&cid) {
            return WsBroadcastDecision::Continue;
        }
    } else if let Some(wid) = event_ws_id() {
        if !workspaces.read().await.workspaces.contains(&wid) {
            return WsBroadcastDecision::Continue;
        }
        if matches!(ev_type, Some("presence.update" | "user.profile_updated"))
            && let Some(subject_uid) = event
                .get("user_id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok())
            && !guests::guest_shares_channel_with(&state.db, wid, user_id, subject_uid)
                .await
                .unwrap_or(false)
        {
            return WsBroadcastDecision::Continue;
        }
    } else if target.is_none() {
        return WsBroadcastDecision::Continue;
    }

    let is_internal_only_msg = event
        .get("message")
        .and_then(|m| m.get("body"))
        .or_else(|| event.get("body"))
        .and_then(|b| b.get("internal_only"))
        .and_then(Value::as_bool)
        == Some(true);
    let has_analytics_or_monitor_card = event
        .get("message")
        .and_then(|m| m.get("body"))
        .is_some_and(|b| {
            b.get("analytics_card").is_some()
                || b.get("monitor_card").is_some()
                || b.get("issue_card").is_some()
        });
    if (is_internal_only_msg || has_analytics_or_monitor_card)
        && let Some(cid) = realtime::event_channel_id(&event)
    {
        let viewer_is_guest = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(
                SELECT 1 FROM channels c
                JOIN memberships m ON m.workspace_id = c.workspace_id
                WHERE c.id = $1 AND m.user_id = $2 AND m.role = 'guest'
            )",
        )
        .bind(cid)
        .bind(user_id)
        .fetch_one(&state.db)
        .await
        .unwrap_or(true); // Fail closed to guest if role lookup fails!
        if is_internal_only_msg && viewer_is_guest {
            return WsBroadcastDecision::Continue;
        }
        if has_analytics_or_monitor_card && viewer_is_guest {
            redact_analytics_for_guest = true;
        }
    }

    WsBroadcastDecision::Send(project_event_for_ws_client_with_role(
        &event,
        supports_direct_mentions,
        redact_analytics_for_guest,
    ))
}

async fn handle_ws_client_text(
    text: &str,
    state: &AppState,
    user_id: Uuid,
    allowed: &RwLock<ChannelAccess>,
    workspaces: &RwLock<WorkspaceAccess>,
    direct_tx: &mpsc::Sender<String>,
    auth_stop_tx: &watch::Sender<bool>,
) {
    match serde_json::from_str::<WsClientMessage>(text) {
        Ok(WsClientMessage::MessageSend { client_msg_id, channel_id, parent_id, body }) => {
            if !ensure_ws_channel_allowed(state, allowed, workspaces, user_id, channel_id).await {
                return send_error(direct_tx, auth_stop_tx, "not_channel_member", "没有访问该频道的权限", Some(client_msg_id));
            }
            if let Err(err) = enforce_message_rate(state, user_id, channel_id).await {
                return send_error(direct_tx, auth_stop_tx, err.code(), &err.message(), Some(client_msg_id));
            }
            let started = Instant::now();
            let ws_snap = state.runtime.load();
            let content = match prepare_message_content(
                &ws_snap, &body.text, body.attachments.as_deref(), body.blocks.as_deref(),
                &body.mention_user_ids, body.mention_all, body.reply_to_message_id,
                body.meeting.as_ref(), body.notebook_card.as_ref(), body.card.as_ref(),
                body.internal_only,
            ) {
                Ok(c) => c,
                Err(err) => return send_error(direct_tx, auth_stop_tx, err.code(), &err.message(), Some(client_msg_id)),
            };
            if let Some(ref card) = body.notebook_card
                && let Err(err) = notebook::validate_notebook_card_for_channel(&state.db, user_id, channel_id, card).await
            {
                return send_error(direct_tx, auth_stop_tx, err.code(), &err.message(), Some(client_msg_id));
            }
            match messages::create_message_detailed(&state.db, channel_id, user_id, client_msg_id, content, parent_id).await {
                Ok(outcome) => {
                    let msg = outcome.message;
                    let mut ack = jmap! {
                        "type": "message.ack", "client_msg_id": msg.client_msg_id, "message_id": msg.id,
                        "channel_id": msg.channel_id, "seq": msg.seq, "created_at": msg.created_at,
                    };
                    if let Some(cnt) = outcome.parent_reply_count
                        && let Some(obj) = ack.as_object_mut()
                    {
                        obj.insert("parent_reply_count".to_string(), json!(cnt));
                    }
                    queue_direct(direct_tx, auth_stop_tx, ack.to_string());
                    state.metrics.record_ack_latency_with_threshold(started.elapsed().as_secs_f64(), ws_snap.ops_self.slow_ack_threshold_ms);
                    if outcome.created {
                        publish_message(
                            state,
                            &msg,
                            &outcome.direct_mentions,
                            outcome.parent_reply_count,
                            outcome.workspace_id,
                            &outcome.channel_kind,
                            &outcome.unhidden_members,
                            &outcome.suppressed_user_ids,
                        )
                        .await;
                    }
                }
                Err(error) => {
                    tracing::warn!(?error, "ws message send failed");
                    send_error(direct_tx, auth_stop_tx, "message_send_failed", "消息发送失败，请重试", Some(client_msg_id));
                }
            }
        }
        Ok(WsClientMessage::ChannelsSync) => {
            if let Err(err) = enforce_rate(state, "ws_channels_sync", &user_id.to_string(), 20, 60).await {
                return send_error(direct_tx, auth_stop_tx, err.code(), &err.message(), None);
            }
            let (ver_before, ws_ver_before) = (allowed.read().await.version, workspaces.read().await.version);
            if let Ok(ws_roles) = db::workspace_roles_for_user(&state.db, user_id).await {
                workspaces.write().await.apply_role_snapshot(ws_roles, ws_ver_before);
            }
            match db::channel_ids_for_user(&state.db, user_id).await {
                Ok(ids) => {
                    allowed.write().await.apply_snapshot(ids.into_iter().collect(), ver_before);
                    let current = allowed.read().await.channels.clone();
                    queue_direct(direct_tx, auth_stop_tx, json!({ "type": "channels.synced", "channels": current }).to_string());
                }
                Err(error) => tracing::warn!(?error, "failed to sync ws channel membership"),
            }
        }
        Ok(WsClientMessage::TypingStart { channel_id }) => {
            if !allow_soft_rate(state, "typing", &user_id.to_string(), 60, 60).await
                || !ensure_ws_channel_allowed(state, allowed, workspaces, user_id, channel_id).await
            {
                return;
            }
            let show_typing = match db::user_privacy_flags(&state.db, user_id).await {
                Ok((_, show)) => show,
                Err(err) => {
                    tracing::warn!(%user_id, error = ?err, "failed to load privacy flags; suppressing typing indicator");
                    false
                }
            };
            if show_typing
                && let Ok(Some(user)) = db::find_user_by_id(&state.db, user_id).await
            {
                publish_event(state, json!({ "type": "typing", "channel_id": channel_id, "user_id": user_id, "user_name": user.display_name })).await;
            }
        }
        Ok(WsClientMessage::Ping) => queue_direct(direct_tx, auth_stop_tx, json!({ "type": "pong" }).to_string()),
        Err(_) => send_error(direct_tx, auth_stop_tx, "invalid_ws_message", "无法识别的消息格式", None),
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_socket(
    socket: WebSocket,
    state: AppState,
    user_id: Uuid,
    token: String,
    socket_token_version: i32,
    socket_session_id: Option<Uuid>,
    socket_ip: Option<String>,
    supports_direct_mentions: bool,
) {
    let _ws_guard = state.metrics.ws_connection();
    let (connection_id, socket_token_hash) = (Uuid::new_v4(), token_sha256(&token));
    let mut broadcast_rx = state.hub.subscribe();
    let Ok(initial_allowed_vec) = db::channel_ids_for_user(&state.db, user_id).await else { return };
    let initial_allowed: HashSet<Uuid> = initial_allowed_vec.into_iter().collect();
    let Ok(initial_ws_roles) = db::workspace_roles_for_user(&state.db, user_id).await else { return };
    let initial_workspaces: HashSet<Uuid> = initial_ws_roles.keys().copied().collect();

    let allowed = Arc::new(RwLock::new(ChannelAccess { channels: initial_allowed.clone(), version: 0 }));
    let send_workspaces = Arc::new(RwLock::new(WorkspaceAccess { workspaces: initial_workspaces.clone(), roles: initial_ws_roles, version: 0 }));

    if let Ok(last_seen) = presence::mark_online_state(&state, user_id, connection_id).await {
        publish_presence(&state, user_id, &initial_workspaces, "online", last_seen).await;
    }

    let (mut sink, mut stream) = socket.split();
    let (direct_tx, mut direct_rx) = mpsc::channel::<String>(256);
    let (auth_stop_tx, mut auth_stop_rx) = watch::channel(false);
    if direct_tx.try_send(json!({ "type": "hello", "user_id": user_id, "channels": initial_allowed }).to_string()).is_err() {
        return;
    }

    let (monitor_stop_tx, monitor_stop_rx) = watch::channel(false);
    spawn_ws_membership_monitor(state.clone(), user_id, allowed.clone(), send_workspaces.clone(), direct_tx.clone(), auth_stop_tx.clone(), monitor_stop_rx);
    spawn_ws_auth_rechecker(state.clone(), token.clone(), socket_ip.clone(), direct_tx.clone(), auth_stop_tx.clone());

    let (presence_stop_tx, mut presence_stop_rx) = watch::channel(false);
    {
        let hb_state = state.clone();
        tokio::spawn(async move {
            loop {
                let ttl = hb_state.runtime.load().messaging.presence_ttl_secs.clamp(15, 600);
                tokio::select! {
                    _ = presence_stop_rx.changed() => break,
                    () = tokio::time::sleep(Duration::from_secs((ttl as u64 / 2).max(5))) => {
                        if allow_soft_rate(&hb_state, "presence", &user_id.to_string(), 30, 60).await {
                            let _ = presence::mark_online_state(&hb_state, user_id, connection_id).await;
                        }
                    }
                }
            }
        });
    }

    let (send_stop_tx, mut send_stop_rx) = watch::channel(false);
    let (send_allowed, send_ws_task, send_state, send_token, send_ip, auth_stop_send) =
        (allowed.clone(), send_workspaces.clone(), state.clone(), token.clone(), socket_ip.clone(), auth_stop_tx.clone());
    let mut send_task = tokio::spawn(async move {
        let init_ping = send_state.runtime.load().messaging.ws_ping_interval_secs.clamp(5, 300);
        let ws_ping_sleep = tokio::time::sleep(Duration::from_secs(init_ping));
        tokio::pin!(ws_ping_sleep);
        loop {
            tokio::select! {
                biased;
                direct = direct_rx.recv() => {
                    let Some(text) = direct else { break };
                    if sink.send(Message::Text(text.into())).await.is_err() { break }
                }
                () = crate::state::wait_for_stop(&mut send_stop_rx) => {
                    while let Ok(text) = direct_rx.try_recv() {
                        if sink.send(Message::Text(text.into())).await.is_err() { break }
                    }
                    let _ = sink.close().await;
                    break;
                }
                () = &mut ws_ping_sleep => {
                    if sink.send(Message::Ping(Bytes::new())).await.is_err() { break }
                    let next_ping = send_state.runtime.load().messaging.ws_ping_interval_secs.clamp(5, 300);
                    ws_ping_sleep.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(next_ping));
                }
                ev = broadcast_rx.recv() => match ev {
                    Ok(event) => match evaluate_ws_broadcast_event(
                        event, &send_state, user_id, &send_token, &socket_token_hash,
                        socket_token_version, socket_session_id, send_ip.as_deref(),
                        supports_direct_mentions, &send_allowed, &send_ws_task,
                    ).await {
                        WsBroadcastDecision::Continue => continue,
                        WsBroadcastDecision::Send(outbound) => if sink.send(Message::Text(outbound.into())).await.is_err() { break },
                        WsBroadcastDecision::CloseWith(opt_msg) => {
                            if let Some(msg) = opt_msg {
                                let _ = sink.send(Message::Text(msg.into())).await;
                            }
                            let _ = sink.close().await;
                            break;
                        }
                    },
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        tracing::warn!(%user_id, skipped, "websocket receiver lagged");
                        let err_msg = json!({ "type": "error", "code": "realtime_resync_required", "message": "实时连接需要重新同步" }).to_string();
                        let _ = sink.send(Message::Text(err_msg.into())).await;
                        break;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        }
        let _ = auth_stop_send.send(true);
    });

    let mut shutdown_rx = state.shutdown.clone();
    while !*shutdown_rx.borrow() && !*auth_stop_rx.borrow() {
        tokio::select! {
            () = crate::state::wait_for_shutdown(&mut shutdown_rx) => break,
            () = crate::state::wait_for_stop(&mut auth_stop_rx) => break,
            next = stream.next() => {
                let Some(Ok(message)) = next else { break };
                if socket_ip.as_deref().is_some_and(|ip| check_ip_blacklist(&state, ip).is_err()) {
                    queue_direct(&direct_tx, &auth_stop_tx, json!({ "type": "session.revoked", "reason": "ip_blocked" }).to_string());
                    let _ = auth_stop_tx.send(true);
                    break;
                }
                match message {
                    Message::Text(text) => handle_ws_client_text(text.as_str(), &state, user_id, &allowed, &send_workspaces, &direct_tx, &auth_stop_tx).await,
                    Message::Close(_) => break,
                    Message::Ping(_) | Message::Pong(_) | Message::Binary(_) => {}
                }
            }
        }
    }

    drop(direct_tx);
    let _ = monitor_stop_tx.send(true);
    let _ = presence_stop_tx.send(true);
    let _ = auth_stop_tx.send(true);
    let _ = send_stop_tx.send(true);
    if tokio::time::timeout(Duration::from_millis(500), &mut send_task).await.is_err() {
        send_task.abort();
    }
    if !presence::mark_offline_state(&state, user_id, connection_id).await.unwrap_or_default() {
        let offline_ws = send_workspaces.read().await.workspaces.clone();
        publish_presence(&state, user_id, &offline_ws, "offline", Utc::now()).await;
    }
}

fn is_fail_closed_rate_scope(scope: &str) -> bool {
    matches!(
        scope,
        "login"
            | "login_account"
            | "login_pair"
            | "register"
            | "register-code-ip"
            | "register-code-email"
            | "password_reset_send"
            | "password_reset_cooldown"
            | "password_reset_recipient"
            | "password_reset_confirm"
            | "password_reset_confirm_email"
            | "password-change-code"
            | "password-change"
            | "email_verify_send"
            | "email_verify_send_hourly"
            | "email_verify_confirm"
            | "oauth_authorize"
            | "oauth_exchange"
            | "oauth_callback"
            | "magic_link_redeem"
            | "magic_link_request_ip"
            | "magic_link_request_email"
            | "sso_callback"
            | "sso_saml_acs"
            | "sso_exchange"
            | "sso_domain_verify"
    )
}

async fn peek_rate(state: &AppState, scope: &str, id: &str, limit: u32, window_secs: u64) -> ratelimit::RateLimitDecision {
    let snap = state.runtime.load();
    if crate::dynamic_config::ip_matches_any_cidr(id.strip_prefix("ip:").unwrap_or(id), &snap.ratelimit.ip_whitelist) {
        return ratelimit::RateLimitDecision { allowed: true, retry_after: 0 };
    }
    if let Some(mut redis) = state.redis.clone() {
        match ratelimit::peek(&mut redis, scope, id, limit, window_secs).await {
            Ok(d) => d,
            Err(error) => {
                let fallback_limit = if is_fail_closed_rate_scope(scope) {
                    (limit / 2).max(1)
                } else {
                    limit
                };
                tracing::warn!(?error, scope, fallback_limit, "redis rate limiter peek failed; degrading to local in-memory limiter");
                state.memory.rate_limiter.peek(scope, id, fallback_limit, window_secs)
            }
        }
    } else {
        state.memory.rate_limiter.peek(scope, id, limit, window_secs)
    }
}

pub(crate) async fn enforce_rate(state: &AppState, scope: &str, id: &str, limit: u32, window_secs: u64) -> ApiResult<()> {
    let snap = state.runtime.load();
    if crate::dynamic_config::ip_matches_any_cidr(id.strip_prefix("ip:").unwrap_or(id), &snap.ratelimit.ip_whitelist) {
        return Ok(());
    }
    let denied_retry = if let Some(mut redis) = state.redis.clone() {
        match ratelimit::check(&mut redis, scope, id, limit, window_secs).await {
            Ok(d) if !d.allowed => Some(d.retry_after),
            Ok(_) => None,
            Err(error) if is_fail_closed_rate_scope(scope) => {
                // Degrade gracefully to the bounded local in-memory limiter with a conservative
                // per-node cap instead of turning a transient Redis outage into global 503 login lockout.
                let fallback_limit = (limit / 2).max(1);
                tracing::error!(
                    ?error,
                    scope,
                    fallback_limit,
                    "redis rate limiter unavailable on sensitive auth scope; degrading to local in-memory limiter"
                );
                let d = state.memory.rate_limiter.check(scope, id, fallback_limit, window_secs);
                (!d.allowed).then_some(d.retry_after)
            }
            Err(error) => {
                tracing::warn!(?error, scope, "redis rate limiter failed; falling back to local in-memory limiter");
                let d = state.memory.rate_limiter.check(scope, id, limit, window_secs);
                (!d.allowed).then_some(d.retry_after)
            }
        }
    } else {
        let d = state.memory.rate_limiter.check(scope, id, limit, window_secs);
        (!d.allowed).then_some(d.retry_after)
    };
    if let Some(retry_after) = denied_retry {
        state.memory.abuse_tracker.record_429(scope, id);
        return Err(ApiError::rate_limited(retry_after));
    }
    Ok(())
}

pub(crate) async fn enforce_message_rate(state: &AppState, user_id: Uuid, channel_id: Uuid) -> ApiResult<()> {
    let snap = state.runtime.load();
    // F-90d3e56b7d: Only charge shared `message_channel` / `message_user_ws` buckets once
    // active workspace + channel membership is confirmed so non-members cannot drain a channel's
    // shared rate bucket before authorization runs.
    let ov_row: Option<(Uuid, Option<i32>)> = sqlx::query_as(
        "SELECT c.workspace_id, wq.msg_per_min_override
         FROM channels c
         JOIN workspaces w ON w.id = c.workspace_id AND w.suspended_at IS NULL
         JOIN memberships wm ON wm.workspace_id = c.workspace_id
           AND wm.user_id = $2
           AND wm.deactivated_at IS NULL
         JOIN channel_members cm ON cm.channel_id = c.id
           AND cm.user_id = $2
         LEFT JOIN workspace_quotas wq ON wq.workspace_id = c.workspace_id
         WHERE c.id = $1",
    )
    .bind(channel_id)
    .bind(user_id)
    .fetch_optional(&state.db)
    .await?;
    let Some((ws_id, ov)) = ov_row else {
        // Nonexistent or unauthorized channel_id: charge user bucket only so non-members and
        // random UUIDs cannot pollute or drain `message_channel`.
        return enforce_rate(state, "message_user", &user_id.to_string(), snap.ratelimit.msg_per_user_min, 60).await;
    };
    if let Some(ov) = ov.filter(|&v| v > 0) {
        let ov_u32 = ov as u32;
        enforce_rate(state, "message_user_ws", &format!("{ws_id}:{user_id}"), ov_u32, 60).await?;
        return enforce_rate(state, "message_channel", &channel_id.to_string(), snap.ratelimit.msg_per_chan_min.max(ov_u32), 60).await;
    }
    enforce_rate(state, "message_user", &user_id.to_string(), snap.ratelimit.msg_per_user_min, 60).await?;
    enforce_rate(state, "message_channel", &channel_id.to_string(), snap.ratelimit.msg_per_chan_min, 60).await
}

fn resolve_hidden_online_ids(user_ids: &[Uuid], result: ApiResult<HashSet<Uuid>>, context: &'static str) -> HashSet<Uuid> {
    match result {
        Ok(hidden) => hidden,
        Err(err) => {
            tracing::warn!(error = ?err, context, user_count = user_ids.len(), "failed to load online privacy flags; failing closed");
            user_ids.iter().copied().collect()
        }
    }
}

async fn hidden_online_user_ids_fail_closed(state: &AppState, user_ids: &[Uuid], context: &'static str) -> HashSet<Uuid> {
    if user_ids.is_empty() {
        return HashSet::new();
    }
    resolve_hidden_online_ids(user_ids, db::hidden_online_user_ids(&state.db, user_ids).await, context)
}

async fn publish_presence(state: &AppState, user_id: Uuid, workspaces: &HashSet<Uuid>, status: &str, last_seen: DateTime<Utc>) {
    let show_online = match db::user_privacy_flags(&state.db, user_id).await {
        Ok((show, _)) => show,
        Err(err) => {
            tracing::warn!(%user_id, error = ?err, "failed to load privacy flags; suppressing presence broadcast");
            false
        }
    };
    if show_online {
        publish_presence_raw(state, user_id, workspaces, status, last_seen).await;
    }
}

async fn publish_presence_raw(state: &AppState, user_id: Uuid, workspaces: &HashSet<Uuid>, status: &str, last_seen: DateTime<Utc>) {
    for ws_id in workspaces {
        publish_event(state, json!({ "type": "presence.update", "workspace_id": ws_id, "user_id": user_id, "status": status, "last_seen": last_seen })).await;
    }
}

async fn publish_user_profile_updated(state: &AppState, user: &UserDto) {
    let workspaces = db::workspaces_for_user(&state.db, user.id).await.unwrap_or_default();
    if workspaces.is_empty() {
        publish_event(state, jmap! {
            "type": "user.profile_updated", "target_user_id": user.id, "user_id": user.id,
            "display_name": user.display_name, "avatar_file_id": user.avatar_file_id, "title": user.title, "profile_version": user.profile_version,
        }).await;
        return;
    }
    for ws in workspaces {
        publish_event(state, jmap! {
            "type": "user.profile_updated", "workspace_id": ws.id, "user_id": user.id,
            "display_name": user.display_name, "avatar_file_id": user.avatar_file_id, "title": user.title, "profile_version": user.profile_version,
        }).await;
    }
}

fn targeted_user_id(event: &Value) -> Option<Uuid> {
    let parse_field = |k: &str| event.get(k).and_then(Value::as_str).and_then(|v| Uuid::parse_str(v).ok());
    parse_field("target_user_id").or_else(|| {
        matches!(event.get("type").and_then(Value::as_str), Some("channel.revoked" | "channel.read" | "thread.read")).then(|| parse_field("user_id")).flatten()
    })
}

fn should_revoke_ws_session(event: &Value, socket_token_version: i32, socket_token_hash: &str, socket_session_id: Option<Uuid>) -> bool {
    if event.get("min_token_version").and_then(Value::as_i64).is_some_and(|min_tv| i64::from(socket_token_version) >= min_tv) {
        return false;
    }
    let ev_sid = event.get("session_id").and_then(Value::as_str).and_then(|v| Uuid::parse_str(v).ok());
    let ev_hash = event.get("token_hash").and_then(Value::as_str);
    if ev_sid.is_some() || ev_hash.is_some() {
        return (ev_sid.is_some() && ev_sid == socket_session_id) || (ev_hash.is_some() && ev_hash == Some(socket_token_hash));
    }
    true
}

fn queue_direct(tx: &mpsc::Sender<String>, stop: &watch::Sender<bool>, payload: String) {
    if tx.try_send(payload).is_err() {
        let _ = stop.send(true);
    }
}

fn send_error(tx: &mpsc::Sender<String>, stop: &watch::Sender<bool>, code: &str, message: &str, client_msg_id: Option<Uuid>) {
    let mut payload = json!({ "type": "error", "code": code, "message": message });
    if let Some(id) = client_msg_id {
        payload["client_msg_id"] = json!(id);
    }
    queue_direct(tx, stop, payload.to_string());
}

#[cfg(test)]
fn project_event_for_ws_client(event: &Value, supports_direct_mentions: bool) -> String {
    project_event_for_ws_client_with_role(event, supports_direct_mentions, false)
}

fn project_event_for_ws_client_with_role(
    event: &Value,
    supports_direct_mentions: bool,
    is_guest: bool,
) -> String {
    let has_internal_meta = event.get("_suppressed_user_ids").is_some()
        || event.get("_only_user_id").is_some()
        || event.get("_channel_kind").is_some();
    let needs_legacy_mentions = !supports_direct_mentions
        && event.get("type").and_then(Value::as_str) == Some("message.created")
        && event.get("direct_mentions").is_some()
        && event.get("message").and_then(|m| m.get("mentions")) != event.get("direct_mentions");
    let needs_guest_analytics_redaction = is_guest
        && event
            .get("message")
            .and_then(|m| m.get("body"))
            .is_some_and(|b| {
                b.get("analytics_card").is_some()
                    || b.get("monitor_card").is_some()
                    || b.get("issue_card").is_some()
            });
    let needs_guest_issue_scrub = is_guest && event.get("issue").is_some();
    if has_internal_meta
        || needs_legacy_mentions
        || needs_guest_analytics_redaction
        || needs_guest_issue_scrub
    {
        let mut projected = event.clone();
        if let Some(root) = projected.as_object_mut() {
            root.remove("_suppressed_user_ids");
            root.remove("_only_user_id");
            root.remove("_channel_kind");
        }
        if needs_legacy_mentions
            && let Some(direct) = event.get("direct_mentions")
            && let Some(obj) = projected.get_mut("message").and_then(Value::as_object_mut)
        {
            obj.insert("mentions".to_string(), direct.clone());
        }
        if needs_guest_analytics_redaction
            && let Some(body) = projected
                .get_mut("message")
                .and_then(|m| m.get_mut("body"))
        {
            crate::models::redact_analytics_card_in_body(body);
            crate::models::redact_monitor_card_in_body(body);
            crate::models::redact_issue_card_in_body(body);
        }
        if needs_guest_issue_scrub
            && let Some(iss) = projected.get_mut("issue").and_then(Value::as_object_mut)
        {
            iss.remove("project_id");
            iss.remove("notebook_note_id");
            iss.remove("notebook_title");
            iss.remove("source_beacon_node_id");
        }
        return projected.to_string();
    }
    event.to_string()
}

pub(crate) async fn broadcast_server_message(state: &AppState, outcome: &messages::CreatedMessage) {
    if outcome.created {
        publish_message(
            state,
            &outcome.message,
            &outcome.direct_mentions,
            outcome.parent_reply_count,
            outcome.workspace_id,
            &outcome.channel_kind,
            &outcome.unhidden_members,
            &outcome.suppressed_user_ids,
        )
        .await;
    }
}

#[allow(clippy::too_many_arguments)]
async fn publish_message(
    state: &AppState,
    message: &MessageDto,
    direct_mentions: &[Uuid],
    parent_reply_count: Option<i64>,
    workspace_id: Option<Uuid>,
    channel_kind: &str,
    unhidden_members: &[(Uuid, String)],
    suppressed_user_ids: &[Uuid],
) {
    state.metrics.record_message(message.channel_id);
    if !unhidden_members.is_empty() {
        for (uid, notify_level) in unhidden_members {
            let mut grant = jmap! { "type": "channel.granted", "channel_id": message.channel_id, "target_user_id": uid };
            if let Some(obj) = grant.as_object_mut() {
                if let Some(ws_id) = workspace_id {
                    obj.insert("workspace_id".to_string(), json!(ws_id));
                }
                if !channel_kind.is_empty() {
                    obj.insert("channel_kind".to_string(), json!(channel_kind));
                }
                if !notify_level.is_empty() {
                    obj.insert("notify_level".to_string(), json!(notify_level));
                }
            }
            publish_event(state, grant).await;
        }
    }
    let mut event = jmap! { "type": "message.created", "channel_id": message.channel_id, "message": message, "direct_mentions": direct_mentions };
    if let Some(obj) = event.as_object_mut() {
        if let Some(cnt) = parent_reply_count {
            obj.insert("parent_reply_count".to_string(), json!(cnt));
        }
        if !suppressed_user_ids.is_empty() {
            obj.insert("_suppressed_user_ids".to_string(), json!(suppressed_user_ids));
        }
    }
    publish_event(state, event).await;
    if push::has_any_push_channel_enabled(&state.runtime.load()) {
        state.push_wakeup.notify_one();
    }
}

pub(crate) async fn publish_event(state: &AppState, event: Value) {
    if let Some(mut redis) = state.redis.clone() {
        if let Err(error) = realtime::publish(&mut redis, &event).await {
            tracing::warn!(?error, "redis publish failed; delivering to local hub");
            let _ = state.hub.send(event);
        }
    } else {
        let _ = state.hub.send(event);
    }
}

async fn ping_redis(state: &AppState) -> bool {
    if let Some(mut redis) = state.redis.clone() {
        redis::cmd("PING").query_async::<String>(&mut redis).await.map(|v| v == "PONG").unwrap_or(false)
    } else {
        true
    }
}

async fn auth_providers(State(state): St) -> Json<AuthProvidersResponse> {
    let providers = state.runtime.load().resolved_oauth.enabled_providers().into_iter().map(ToString::to_string).collect();
    Json(AuthProvidersResponse { password: true, providers })
}

#[derive(Debug, serde::Deserialize)]
struct OAuthAuthorizeHttpQuery {
    #[serde(default)]
    invite_code: Option<String>,
    #[serde(default)]
    redirect_uri: Option<String>,
    handoff_challenge: String,
    #[serde(default)]
    client_kind: Option<String>,
    #[serde(default)]
    return_origin: Option<String>,
}

raw_ep! { oauth_authorize(state, headers; Path(provider): Path<String>, Query(raw_query): Query<OAuthAuthorizeHttpQuery>) -> ([(axum::http::header::HeaderName, &'static str); 1], Json<crate::models::OAuthAuthorizeResponse>) {
    let ip = request_ip(&headers);
    enforce_rate(&state, "oauth_authorize", &ip, 20, 60).await?;
    if trim_non_empty(raw_query.invite_code.as_deref()).is_some() {
        enforce_rate(&state, "invite_preview", &format!("ip:{ip}"), 60, 3600).await?;
    }
    let return_origin = resolve_trusted_web_return_origin(&state, &headers, raw_query.return_origin.as_deref());
    let query = OAuthAuthorizeQuery {
        invite_code: raw_query.invite_code,
        redirect_uri: raw_query.redirect_uri,
        handoff_challenge: raw_query.handoff_challenge,
        client_kind: raw_query.client_kind,
    };
    Ok(([(CACHE_CONTROL, "no-store")], Json(oauth::begin_login_for_request(&state, &provider, query, Some(&ip), return_origin.as_deref()).await?)))
} }

raw_ep! { oauth_exchange(state, headers; Path(provider): Path<String>, Json(body): Json<OAuthExchangeRequest>) -> ([(axum::http::header::HeaderName, &'static str); 1], Json<AuthResponse>) {
    enforce_rate(&state, "oauth_exchange", &request_ip(&headers), 20, 60).await?;
    let audit_ip = audit::client_ip(&headers);
    let meta = session_metadata_from_request(&headers, body.device_name.as_deref(), body.platform.as_deref(), audit_ip.clone());
    let (mut auth_resp, invited) = oauth::redeem_handoff(&state, &provider, body, &meta).await?;
    if let Some((ref ws, true)) = invited {
        invites::audit_acceptance(&state.db, ws.id, auth_resp.user.id, audit_ip.clone()).await;
        broadcast_invite_grant(&state, ws.id, auth_resp.user.id).await;
    } else if !auth_resp.user.email_verified && auth_resp.workspaces.is_empty() {
        let max_jobs = state.runtime.load().mail.max_pending_jobs;
        let _ = email_tokens::enqueue_email_verification_with_limit(&state.db, &resolve_app_base_url(&state), auth_resp.user.id, max_jobs).await;
    }
    if auth_resp.user.email_verified {
        redeem_verified_and_merge_workspaces(&state, auth_resp.user.id, &mut auth_resp.workspaces, invited.as_ref(), audit_ip.clone()).await;
    }
    audit::log(&state.db, auth_resp.workspaces.first().map(|w| w.id), Some(auth_resp.user.id), "auth.oauth_login", "user", auth_resp.user.id.to_string(), json!({ "provider": provider.trim().to_ascii_lowercase(), "email": auth_resp.user.email }), audit_ip).await;
    Ok(([(CACHE_CONTROL, "no-store")], Json(auth_resp)))
} }

fn oauth_web_redirect(
    state: &AppState,
    return_origin: Option<&str>,
    provider: &str,
    id: Uuid,
    query_param: &str,
) -> ApiResult<Response> {
    let snap = state.runtime.load();
    let app_base = resolve_callback_web_app_base(state, &snap, return_origin);
    let location = format!(
        "{app_base}/#/oauth?{query_param}&state={id}&provider={}",
        provider.trim().to_ascii_lowercase()
    );
    let loc_val = HeaderValue::from_str(&location)
        .map_err(|e| internal_err(anyhow::anyhow!("invalid redirect location: {e}")))?;
    Ok((StatusCode::SEE_OTHER, [
        (LOCATION, loc_val), (CACHE_CONTROL, HeaderValue::from_static("no-store")),
        (REFERRER_POLICY, HeaderValue::from_static("no-referrer")),
        (CONTENT_SECURITY_POLICY, HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'")),
    ]).into_response())
}

fn oauth_mobile_redirect(deep_link: &str) -> ApiResult<Response> {
    let loc_val = HeaderValue::from_str(deep_link)
        .map_err(|e| internal_err(anyhow::anyhow!("invalid mobile redirect location: {e}")))?;
    Ok((StatusCode::SEE_OTHER, [
        (LOCATION, loc_val), (CACHE_CONTROL, HeaderValue::from_static("no-store")),
        (REFERRER_POLICY, HeaderValue::from_static("no-referrer")),
        (CONTENT_SECURITY_POLICY, HeaderValue::from_static("default-src 'none'; frame-ancestors 'none'")),
    ]).into_response())
}

raw_ep! { oauth_callback(state, headers; Path(provider): Path<String>, Query(query): Query<OAuthCallbackQuery>) -> Response {
    enforce_rate(&state, "oauth_callback", &request_ip(&headers), 20, 60).await?;
    let csp = "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'";
    if query.error.is_some() {
        let cancelled = match query.state {
            Some(id) => oauth::cancel_attempt(&state, &provider, id).await?,
            None => None,
        };
        if let (Some((kind, ret_origin)), Some(id)) = (cancelled, query.state) {
            if kind == "web" {
                return oauth_web_redirect(&state, ret_origin.as_deref(), &provider, id, "error=oauth_exchange_failed");
            }
            if kind == "mobile" {
                return oauth_mobile_redirect(&format!("oarchat://oauth#error=oauth_exchange_failed&state={id}"));
            }
        }
        let html = r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>OarChat sign-in cancelled</title></head><body style="font-family:system-ui,sans-serif;max-width:520px;margin:72px auto;padding:0 20px;line-height:1.6"><h1>Sign-in was cancelled</h1><p>Google authorization was cancelled or denied. You can close this tab and try again in OarChat.</p><p lang="zh-CN">第三方登录已取消或未授权，请关闭此页面并返回 OarChat 重试。</p></body></html>"#;
        return Ok(html_security_response(StatusCode::BAD_REQUEST, csp, html));
    }
    let code = query.code.as_deref().ok_or_else(|| bad_req("oauth_exchange_failed", "缺少授权码"))?;
    let id = query.state.ok_or_else(|| bad_req("oauth_state_invalid", "缺少登录状态参数"))?;
    let (handoff, client_kind, ret_origin) = oauth::authorize_handoff(&state, &provider, id, code).await?;
    if client_kind == "web" {
        return oauth_web_redirect(&state, ret_origin.as_deref(), &provider, id, &format!("handoff={handoff}"));
    }
    let deep_link = format!("oarchat://oauth#handoff={handoff}&state={id}");
    if client_kind == "mobile" {
        return oauth_mobile_redirect(&deep_link);
    }
    let auto_refresh_meta = if client_kind == "native" {
        format!(r#"<meta http-equiv="refresh" content="0;url={deep_link}">"#)
    } else {
        String::new()
    };
    let confirmation_display = if client_kind == "native" {
        deep_link.as_str()
    } else {
        handoff.as_str()
    };
    let extra_deep_link = if client_kind == "manual" {
        format!(
            r#"<p style="margin:12px 0 6px;font-size:12px;color:#8A8883">Deep Link / 深链回退：</p><pre id="deep-link-code" style="white-space:pre-wrap;word-break:break-all;background:#F7F6F3;border:1px solid rgba(20,20,19,0.08);padding:10px 12px;border-radius:9px;margin:0;font-size:12px;font-family:ui-monospace,SFMono-Regular,Menlo,monospace">{deep_link}</pre>"#
        )
    } else {
        String::new()
    };
    let html = format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><meta name="robots" content="noindex,nofollow">{auto_refresh_meta}<title>OarChat sign-in</title></head>
<body style="font-family:-apple-system,BlinkMacSystemFont,'SF Pro Text','PingFang SC',sans-serif;background:#F2F1ED;color:#141413;margin:0;padding:48px 20px;line-height:1.6">
<div style="max-width:520px;margin:0 auto;background:#FFFFFF;border:1px solid rgba(20,20,19,0.085);border-radius:14px;padding:32px;box-shadow:0 6px 24px -8px rgba(15,15,14,0.08)">
<div style="display:flex;align-items:center;gap:10px;margin-bottom:14px">{LOGO_BADGE_HTML}<h1 style="margin:0;font-size:20px;letter-spacing:-0.02em">Finish signing in to OarChat</h1></div>
<p style="color:#555450;margin:0 0 8px">Open OarChat directly or copy this confirmation code into the OarChat window where you started signing in.</p>
<p lang="zh-CN" style="color:#555450;margin:0 0 16px">点击下方按钮返回 OarChat，或复制下方确认码粘贴到发起登录的 OarChat 窗口。</p>
<p style="margin:0 0 14px"><a href="{deep_link}" style="display:inline-block;background:#2B5B84;color:#FFFFFF;text-decoration:none;font-weight:600;padding:10px 16px;border-radius:9px">Open in OarChat / 在 OarChat 中打开</a></p>
<pre id="confirmation-code" style="white-space:pre-wrap;word-break:break-all;background:#F7F6F3;border:1px solid rgba(20,20,19,0.08);padding:12px 14px;border-radius:9px;margin:0;font-family:ui-monospace,SFMono-Regular,Menlo,monospace">{confirmation_display}</pre>{extra_deep_link}
</div></body></html>"#
    );
    Ok(html_security_response(StatusCode::OK, csp, html))
} }

user_ep! { channel_directory(st, uid; Path(ws_id): Path<Uuid>) -> Json<Vec<ChannelDirectoryItemDto>> {
    Ok(Json(db::public_channel_directory(&st.db, ws_id, uid).await?))
} }

user_ep! { join_channel(st, uid, headers; Path(cid): Path<Uuid>) -> Json<ChannelDto> {
    let default_chan = st.runtime.load().auth.default_channel_name.clone();
    let (ch, joined) = db::join_public_channel_with_default(&st.db, cid, uid, &default_chan).await?;
    if joined {
        publish_event(&st, json!({ "type": "channel.granted", "channel_id": ch.id, "workspace_id": ch.workspace_id, "target_user_id": uid })).await;
        audit_log!(&st, &headers, Some(ch.workspace_id), Some(uid), "channel.self_joined", "channel", cid, json!({}));
    }
    Ok(Json(ch))
} }

user_ep! { leave_channel(st, uid, headers; Path(cid): Path<Uuid>) -> Json<Value> {
    let default_chan = st.runtime.load().auth.default_channel_name.clone();
    let outcome = db::leave_channel_detailed_with_default(&st.db, cid, uid, &default_chan).await?;
    publish_event(&st, json!({ "type": "channel.revoked", "channel_id": cid, "user_id": uid, "target_user_id": uid })).await;
    for rem_uid in outcome.remaining_dm_members {
        publish_event(&st, json!({ "type": "channels.sync", "workspace_id": outcome.workspace_id, "target_user_id": rem_uid })).await;
    }
    audit_log!(&st, &headers, Some(outcome.workspace_id), Some(uid), "channel.self_left", "channel", cid, json!({}));
    ok_json()
} }

user_ep! { hide_direct_channel(st, uid, headers; Path(cid): Path<Uuid>) -> Json<Value> {
    let ws_id = db::hide_direct_channel(&st.db, cid, uid).await?;
    publish_event(&st, json!({ "type": "channels.sync", "workspace_id": ws_id, "target_user_id": uid })).await;
    audit_log!(&st, &headers, Some(ws_id), Some(uid), "channel.direct_hidden", "channel", cid, json!({}));
    ok_json()
} }

user_ep! { clear_channel_history(st, uid, headers; Path(cid): Path<Uuid>) -> Json<crate::models::ClearChannelHistoryResponse> {
    let (ws_id, cleared_before_seq, last_read_seq) = db::clear_direct_channel_history(&st.db, cid, uid).await?;
    publish_event(&st, json!({ "type": "channels.sync", "workspace_id": ws_id, "target_user_id": uid })).await;
    audit_log!(&st, &headers, Some(ws_id), Some(uid), "channel.history_cleared", "channel", cid, json!({ "cleared_before_seq": cleared_before_seq }));
    Ok(Json(crate::models::ClearChannelHistoryResponse { ok: true, channel_id: cid, cleared_before_seq, last_read_seq }))
} }

user_ep! { deactivate_workspace_member(st, actor_id, headers; Path((ws_id, target_uid)): Path<(Uuid, Uuid)>) -> Json<Value> {
    let (bumped_tv, channel_ids) = db::deactivate_workspace_member(&st.db, ws_id, target_uid, actor_id).await?;
    revoke_channels_and_workspace_events(&st, ws_id, target_uid, channel_ids).await;
    if let Some(min_tv) = bumped_tv {
        publish_event(&st, json!({ "type": "session.revoked", "target_user_id": target_uid, "min_token_version": min_tv, "reason": "account_deactivated" })).await;
    }
    audit_log!(&st, &headers, Some(ws_id), Some(actor_id), "workspace.member_deactivated", "user", target_uid, json!({}));
    Ok(Json(json!({ "ok": true, "deactivated": true })))
} }

user_ep! { reactivate_workspace_member(st, actor_id, headers; Path((ws_id, target_uid)): Path<(Uuid, Uuid)>) -> Json<Value> {
    let (channel_ids, unlinked_sites) = db::reactivate_workspace_member_with_plans_and_analytics_unlinks(&st.db, ws_id, target_uid, actor_id, &st.runtime.load().plans).await?;
    for sid in &unlinked_sites {
        st.analytics.invalidate_site_cache(sid);
    }
    publish_workspace_channel_grants(&st, ws_id, target_uid, channel_ids).await;
    audit_log!(&st, &headers, Some(ws_id), Some(actor_id), "workspace.member_reactivated", "user", target_uid, json!({}));
    Ok(Json(json!({ "ok": true, "deactivated": false })))
} }

async fn require_webhook_channel_manager(pool: &sqlx::PgPool, channel_id: Uuid, actor_id: Uuid) -> ApiResult<db::ChannelBrief> {
    let brief = db::channel_brief(pool, channel_id).await?;
    if brief.kind == "direct" {
        return Err(bad_req("direct_channel_immutable", "私信频道不支持配置 Webhook"));
    }
    ensure_channel_manager(pool, &brief, actor_id).await?;
    Ok(brief)
}

user_ep! { list_channel_webhooks(st, actor_id; Path(cid): Path<Uuid>) -> Json<Vec<WebhookDto>> {
    require_webhook_channel_manager(&st.db, cid, actor_id).await?;
    Ok(Json(webhooks::list_webhooks(&st.db, cid).await?))
} }

user_ep! { create_channel_webhook(st, actor_id, headers; Path(cid): Path<Uuid>, Json(body): Json<CreateWebhookRequest>) -> (StatusCode, Json<crate::models::CreatedWebhookDto>) {
    enforce_rate(&st, "webhook_create", &actor_id.to_string(), 20, 3600).await?;
    let brief = require_webhook_channel_manager(&st.db, cid, actor_id).await?;
    let snap = st.runtime.load();
    let api_base = if !snap.release.public_api_base_url.trim().is_empty() { &snap.release.public_api_base_url } else { &st.public_api_base_url };
    let inst_id = (!snap.push.relay_instance_id.trim().is_empty()).then_some(snap.push.relay_instance_id.trim());
    let created = webhooks::create_webhook_with_options(
        &st.db,
        brief.workspace_id,
        cid,
        actor_id,
        &body.name,
        body.provider.as_deref(),
        body.signing_secret.as_deref(),
        Some(&st.config_crypto),
        api_base,
        &snap.plans,
        snap.billing.enabled,
        inst_id,
    ).await?;
    audit_log!(&st, &headers, Some(brief.workspace_id), Some(actor_id), "webhook.created", "webhook", created.webhook.id, json!({ "channel_id": cid, "name": created.webhook.name, "provider": created.webhook.provider.as_deref().unwrap_or("generic") }));
    Ok((StatusCode::CREATED, Json(created)))
} }

user_ep! { revoke_channel_webhook(st, actor_id, headers; Path(webhook_id): Path<Uuid>) -> Json<Value> {
    let (ws_id, cid) = webhooks::get_webhook_channel(&st.db, webhook_id).await?;
    let brief = db::channel_brief(&st.db, cid).await?;
    ensure_channel_manager(&st.db, &brief, actor_id).await?;
    webhooks::revoke_webhook(&st.db, webhook_id).await?;
    audit_log!(&st, &headers, Some(ws_id), Some(actor_id), "webhook.revoked", "webhook", webhook_id, json!({ "channel_id": cid }));
    ok_json()
} }

raw_ep! { receive_incoming_webhook(state, headers; Path(token): Path<String>, body: Bytes) -> (StatusCode, Json<Value>) {
    enforce_rate(&state, "webhook_post_ip", &request_ip(&headers), 120, 60).await?;
    let snap = state.runtime.load();
    let hook = webhooks::resolve_with_plans(&state.db, &token, &snap.plans).await?;
    // X-e521476ed6: Verify provider signature BEFORE consuming the per-token delivery bucket so
    // invalid-signature floods cannot suppress genuine signed deliveries.
    webhooks::verify_provider_webhook_signature(&hook, &headers, &body, &state.config_crypto)?;
    enforce_rate(&state, "webhook_post", &hook.id.to_string(), snap.ratelimit.webhook_per_token_min, 60).await?;
    let payload = webhooks::parse_webhook_json_bounded(&body)?;
    let mut content = webhooks::normalize_provider_webhook_payload_with_limit(
        &hook,
        &headers,
        &payload,
        snap.release.flag_declarative_blocks_v2,
        !state.is_deployed_env(),
        snap.messaging.max_message_chars,
    )?;
    if let Some(cb_url) = content
        .get("card")
        .and_then(|c| c.get("callback_url"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        slash_commands::validate_callback_url(cb_url, !state.is_deployed_env())?;
    }
    if hook.signing_secret_enc.is_some() && content.get("card").is_some() {
        content["_card_signing_source"] = json!({ "kind": "webhook", "webhook_id": hook.id });
    }
    let outcome = messages::create_webhook_message_for_webhook_detailed(&state.db, hook.id, hook.channel_id, hook.created_by, Uuid::new_v4(), content, &snap.plans).await?;
    webhooks::touch_last_used(&state.db, hook.id).await?;
    if outcome.created {
        publish_message(&state, &outcome.message, &outcome.direct_mentions, outcome.parent_reply_count, Some(hook.workspace_id), "", &[], &[]).await;
        audit_log!(&state, &headers, Some(hook.workspace_id), Some(hook.created_by), "webhook.delivered", "message", outcome.message.id, json!({ "webhook_id": hook.id, "channel_id": hook.channel_id, "provider": hook.provider }));
    }
    Ok((StatusCode::OK, Json(json!({ "ok": true, "message_id": outcome.message.id, "seq": outcome.message.seq }))))
} }

user_ep! { workspace_billing(st, uid; Path(ws_id): Path<Uuid>) -> Json<billing::WorkspaceBillingDto> {
    let snap = st.runtime.load();
    Ok(Json(billing::get_workspace_billing_overview(&st.db, ws_id, uid, &snap.plans, &snap.billing, snap.storage.max_file_size_mb * billing::BYTES_PER_MIB, snap.waffo_client.is_some()).await?))
} }

fn billing_no_store_response(body: impl serde::Serialize) -> Response {
    let mut resp = Json(body).into_response();
    resp.headers_mut().insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp.headers_mut().insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    resp
}

user_ep! { create_billing_checkout(st, actor_id, headers; Path(ws_id): Path<Uuid>, Json(body): Json<billing::CreateBillingCheckoutRequest>) -> Response {
    let role = db::workspace_role(&st.db, ws_id, actor_id).await?;
    if !matches!(role.as_deref(), Some("owner" | "admin")) {
        return Err(ApiError::Forbidden);
    }
    enforce_rate(&st, "billing_checkout_user", &actor_id.to_string(), 10, 60).await?;
    enforce_rate(&st, "billing_checkout_ws", &ws_id.to_string(), 10, 60).await?;
    let snap = st.runtime.load();
    let resp = billing::create_workspace_checkout(&st.db, ws_id, actor_id, &body, &snap.billing, snap.waffo_client.as_deref(), effective_app_base_raw(&st, &snap)).await?;
    audit_log!(&st, &headers, Some(ws_id), Some(actor_id), "billing.checkout_created", "workspace", ws_id, jmap! { "plan_code": body.plan_code, "session_id": resp.session_id, "environment": resp.environment, "plan_change": resp.plan_change });
    Ok(billing_no_store_response(resp))
} }

user_ep! { create_billing_portal(st, actor_id; Path(ws_id): Path<Uuid>) -> Response {
    let role = db::workspace_role(&st.db, ws_id, actor_id).await?;
    if !matches!(role.as_deref(), Some("owner" | "admin")) {
        return Err(ApiError::Forbidden);
    }
    enforce_rate(&st, "billing_portal_user", &actor_id.to_string(), 10, 60).await?;
    enforce_rate(&st, "billing_portal_ws", &ws_id.to_string(), 10, 60).await?;
    let snap = st.runtime.load();
    Ok(billing_no_store_response(billing::create_workspace_portal(&st.db, ws_id, actor_id, &snap.billing, snap.waffo_client.as_deref()).await?))
} }

raw_ep! { receive_waffo_webhook(state, headers; raw_body: Bytes) -> Json<Value> {
    handle_waffo_webhook_inner(&state, &headers, &raw_body, false).await
} }

raw_ep! { receive_waffo_local_webhook(state, headers; raw_body: Bytes) -> Json<Value> {
    if state.is_deployed_env() || state.runtime.load().billing.environment.eq_ignore_ascii_case("prod") {
        return Err(ApiError::NotFound);
    }
    handle_waffo_webhook_inner(&state, &headers, &raw_body, true).await
} }

async fn handle_waffo_webhook_inner(state: &AppState, headers: &HeaderMap, raw_body: &[u8], use_local_key: bool) -> ApiJson {
    enforce_rate(state, "waffo_webhook_ip", &request_ip(headers), 120, 60).await?;
    let snap = state.runtime.load();
    let sig = headers.get("x-waffo-signature").or_else(|| headers.get("x-signature")).and_then(|v| v.to_str().ok());
    let outcome = billing::process_waffo_webhook_with_options(
        &state.db,
        raw_body,
        sig,
        &snap.billing,
        use_local_key,
        Utc::now().timestamp_millis(),
        Some(effective_app_base_raw(state, &snap)),
        snap.mail.max_pending_jobs,
    ).await?;
    if matches!(outcome, billing::WebhookProcessOutcome::Processed { .. }) {
        let mailer = dynamic_mailer(state);
        let mail_ready = crate::email_tokens::Mailer::is_ready(&mailer);
        spawn_mail_outbox_flush_if_ready(state, mailer, mail_ready);
    }
    tracing::info!(?outcome, use_local_key, "handled Waffo billing webhook");
    Ok(Json(json!({ "message": "success" })))
}
}

// ============================================================================
// Wave 4 Route Handlers (#15 External Guests, #17 Official Integrations, #18 SSO & SCIM 2.0)
// ============================================================================

async fn list_workspace_guests(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(ws_id): Path<Uuid>,
) -> ApiResult<Json<Vec<WorkspaceGuestDto>>> {
    let actor_id = require_user(&headers, &st).await?;
    Ok(Json(
        guests::list_workspace_guests(&st.db, ws_id, actor_id).await?,
    ))
}

async fn create_workspace_guest(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(ws_id): Path<Uuid>,
    Json(body): Json<CreateGuestRequest>,
) -> ApiResult<(StatusCode, Json<CreatedGuestResponse>)> {
    let actor_id = require_user(&headers, &st).await?;
    if st.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_invite_disabled",
            "External guest invitations are disabled in the live demo sandbox",
        ));
    }
    // F-aef161570f: Authorize workspace admin role BEFORE trusting `ws_id` as a shared
    // rate-limit bucket key.
    let role = db::workspace_role(&st.db, ws_id, actor_id).await?;
    if !matches!(role.as_deref(), Some("owner" | "admin")) {
        return Err(ApiError::Forbidden);
    }
    enforce_rate(&st, "guest_invite", &ws_id.to_string(), 30, 3600).await?;
    let snap = st.runtime.load();
    let app_base = effective_app_base_raw(&st, &snap);
    let (created, ch_ids) =
        guests::create_or_invite_guest(&st, ws_id, actor_id, &body, app_base).await?;
    if created.mail_queued {
        let mailer = dynamic_mailer(&st);
        let mail_ready = crate::email_tokens::Mailer::is_ready(&mailer);
        spawn_mail_outbox_flush_if_ready(&st, mailer, mail_ready);
    }
    if !created.guest.pending && !ch_ids.is_empty() {
        publish_workspace_channel_grants(&st, ws_id, created.guest.user_id, ch_ids).await;
    }
    audit_log!(
        &st,
        &headers,
        Some(ws_id),
        Some(actor_id),
        "guest.invited",
        "user",
        created.guest.user_id,
        json!({ "guest_kind": created.guest.guest_kind, "channel_count": created.guest.channels.len() })
    );
    Ok((StatusCode::CREATED, Json(created)))
}

async fn update_workspace_guest_channels(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path((ws_id, target_uid)): Path<(Uuid, Uuid)>,
    Json(body): Json<UpdateGuestChannelsRequest>,
) -> ApiResult<Json<WorkspaceGuestDto>> {
    let actor_id = require_user(&headers, &st).await?;
    let (dto, added, removed) =
        guests::update_guest_channels(&st, ws_id, target_uid, actor_id, &body).await?;
    for cid in added {
        publish_event(
            &st,
            json!({ "type": "channel.granted", "channel_id": cid, "workspace_id": ws_id, "target_user_id": target_uid }),
        )
        .await;
    }
    for cid in removed {
        publish_event(
            &st,
            json!({ "type": "channel.revoked", "channel_id": cid, "user_id": target_uid, "target_user_id": target_uid }),
        )
        .await;
    }
    audit_log!(
        &st,
        &headers,
        Some(ws_id),
        Some(actor_id),
        "guest.channels_updated",
        "user",
        target_uid,
        json!({ "guest_kind": dto.guest_kind, "channel_count": dto.channels.len() })
    );
    Ok(Json(dto))
}

async fn revoke_workspace_guest(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path((ws_id, target_uid)): Path<(Uuid, Uuid)>,
) -> ApiResult<Json<Value>> {
    let actor_id = require_user(&headers, &st).await?;
    let (new_tv, removed_channels) =
        guests::revoke_guest(&st.db, ws_id, target_uid, actor_id).await?;
    for cid in removed_channels {
        publish_event(
            &st,
            json!({ "type": "channel.revoked", "channel_id": cid, "user_id": target_uid, "target_user_id": target_uid }),
        )
        .await;
    }
    publish_event(
        &st,
        json!({ "type": "workspace.revoked", "workspace_id": ws_id, "target_user_id": target_uid }),
    )
    .await;
    if let Some(min_tv) = new_tv {
        publish_event(
            &st,
            json!({ "type": "session.revoked", "target_user_id": target_uid, "min_token_version": min_tv, "reason": "guest_revoked" }),
        )
        .await;
    }
    audit_log!(
        &st,
        &headers,
        Some(ws_id),
        Some(actor_id),
        "guest.revoked",
        "user",
        target_uid,
        json!({})
    );
    Ok(Json(json!({ "ok": true, "revoked": true })))
}

#[derive(Debug, serde::Deserialize)]
struct PreviewMagicLinkRequest {
    token: String,
}

async fn preview_guest_magic_link(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<PreviewMagicLinkRequest>,
) -> ApiResult<Json<MagicLinkPreviewDto>> {
    enforce_rate(&st, "magic_link_preview", &request_ip(&headers), 60, 60).await?;
    Ok(Json(guests::preview_magic_link(&st, &body.token).await?))
}

async fn redeem_guest_magic_link(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<RedeemMagicLinkRequest>,
) -> ApiResult<Json<AuthResponse>> {
    enforce_rate(&st, "magic_link_redeem", &request_ip(&headers), 30, 60).await?;
    let meta = session_metadata_from_request(
        &headers,
        body.device_name.as_deref(),
        body.platform.as_deref(),
        audit::client_ip(&headers),
    );
    let auth = guests::redeem_magic_link(&st, &body, &meta).await?;
    Ok(Json(auth))
}

async fn request_guest_magic_link(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<RequestMagicLinkRequest>,
) -> ApiResult<Json<Value>> {
    if st.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_invite_disabled",
            "Magic Link email requests are disabled in the live demo sandbox",
        ));
    }
    enforce_rate(&st, "magic_link_request_ip", &request_ip(&headers), 15, 300).await?;
    let norm_em =
        normalize_email(&body.email).ok_or_else(|| bad_req("invalid_email", "请输入有效邮箱"))?;
    enforce_rate(&st, "magic_link_request_email", &norm_em, 3, 300)
        .await
        .map_err(|_| {
            bad_req(
                "verification_code_cooldown",
                "免密链接发送过于频繁，请稍后再试",
            )
        })?;
    let snap = st.runtime.load();
    let app_base = effective_app_base_raw(&st, &snap);
    let queued = guests::request_guest_magic_link(&st, &body, app_base).await?;
    if queued {
        let mailer = dynamic_mailer(&st);
        let mail_ready = crate::email_tokens::Mailer::is_ready(&mailer);
        spawn_mail_outbox_flush_if_ready(&st, mailer, mail_ready);
    }
    Ok(Json(json!({ "ok": true })))
}

async fn list_integration_templates(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(ws_id): Path<Uuid>,
) -> ApiResult<Json<Vec<IntegrationTemplateDto>>> {
    let actor_id = require_user(&headers, &st).await?;
    let role = db::workspace_role(&st.db, ws_id, actor_id).await?;
    if !matches!(role.as_deref(), Some("owner" | "admin")) {
        return Err(ApiError::Forbidden);
    }
    let snap = st.runtime.load();
    let caps = ee::effective_workspace_capabilities_for_snap(&st.db, ws_id, &snap, None).await?;
    Ok(Json(webhooks::official_integration_templates(
        caps.official_integrations,
    )))
}

async fn get_workspace_sso(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(ws_id): Path<Uuid>,
) -> ApiResult<Json<WorkspaceSsoConfigDto>> {
    let actor_id = require_user(&headers, &st).await?;
    Ok(Json(
        sso::get_workspace_sso_config(&st, ws_id, actor_id).await?,
    ))
}

async fn update_workspace_sso(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(ws_id): Path<Uuid>,
    Json(body): Json<UpdateWorkspaceSsoConfigRequest>,
) -> ApiResult<Json<WorkspaceSsoConfigDto>> {
    if st.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_disabled",
            "在线演示沙盒模式已关闭修改企业 SSO 配置",
        ));
    }
    let actor_id = require_user(&headers, &st).await?;
    let updated = sso::update_workspace_sso_config(&st, ws_id, actor_id, &body).await?;
    audit_log!(
        &st,
        &headers,
        Some(ws_id),
        Some(actor_id),
        "sso.config_updated",
        "workspace",
        ws_id,
        json!({ "protocol": updated.protocol, "enabled": updated.enabled, "enforce_sso": updated.enforce_sso })
    );
    Ok(Json(updated))
}

async fn discover_workspace_sso(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<SsoDiscoverQuery>,
) -> ApiResult<Json<SsoDiscoverResponse>> {
    enforce_rate(&st, "sso_discover", &request_ip(&headers), 60, 60).await?;
    Ok(Json(sso::discover_sso(&st, &q).await?))
}

async fn magic_link_landing_page(State(state): St) -> Response {
    let api_base = resolve_invite_base_url(&state);
    let script = r#"
(function(){
  var rawHash = (location.hash || '').slice(1);
  var hq = rawHash.indexOf('?') >= 0 ? rawHash.slice(rawHash.indexOf('?') + 1) : (rawHash.indexOf('=') >= 0 ? rawHash : '');
  var hp = new URLSearchParams(hq);
  var tok = (hp.get('token') || '').trim();
  var ok = tok && tok.length <= 256 && !/[\s/\\?#]|\.\./.test(tok);
  var box = document.getElementById('magic-link-code');
  var openBtn = document.getElementById('magic-open-app');
  var copyBtn = document.getElementById('magic-copy-btn');
  var statusEl = document.getElementById('magic-status');
  var server = document.body.getAttribute('data-server-origin') || location.origin;
  if (location.hash || location.search) {
    history.replaceState(null, '', location.pathname);
  }
  if (!ok) {
    statusEl.textContent = '当前链接未包含有效的免密登录凭证，请联系工作区管理员重发邮件。No valid Magic Link token found in this link.';
    box.style.display = 'none';
    copyBtn.disabled = true;
    return;
  }
  var deepLink = 'oarchat://magic-link#token=' + encodeURIComponent(tok) + '&server=' + encodeURIComponent(server);
  box.textContent = deepLink;
  openBtn.href = deepLink;
  openBtn.style.display = 'inline-block';
  copyBtn.addEventListener('click', function(){
    if (navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(deepLink).then(function(){
        copyBtn.textContent = '已复制 / Copied ✓';
      });
    }
  });
})();
"#;
    let html = format!(
        r##"<!doctype html><html lang="zh-CN"><head><meta charset="utf-8" /><meta name="viewport" content="width=device-width,initial-scale=1" /><meta name="robots" content="noindex,nofollow" /><title>OarChat 外部访客免密登录</title><style>{INVITE_PAGE_STYLE}</style></head><body data-server-origin="{server_esc}"><main class="card"><div class="badge">外部访客免密直达 · External Guest</div><h1>在 OarChat 中打开免密邀请</h1><p id="magic-status" class="meta">一次性登录凭证仅在本地浏览器读取并已从地址栏清除。点击下方按钮直接唤起 OarChat 客户端，或复制完整深链粘贴至客户端登录页。</p><pre id="magic-link-code" style="white-space:pre-wrap;word-break:break-all;background:#F7F6F3;border:1px solid rgba(20,20,19,0.08);padding:12px 14px;border-radius:9px;margin:0 0 16px;font-family:ui-monospace,SFMono-Regular,Menlo,monospace;font-size:12.5px"></pre><div class="actions"><a id="magic-open-app" class="btn-primary" href="#" style="display:none">在 OarChat 中打开 / Open in OarChat</a><button id="magic-copy-btn" type="button" class="btn-secondary">复制免密深链 / Copy Link</button></div></main><script>{script}</script></body></html>"##,
        server_esc = html_escape(&api_base),
    );
    let csp = inline_script_csp(script);
    html_security_response(StatusCode::OK, &csp, html)
}

async fn sso_landing_page(State(state): St) -> Response {
    let api_base = resolve_invite_base_url(&state);
    let script = r#"
(function(){
  var rawHash = (location.hash || '').slice(1);
  var hq = rawHash.indexOf('?') >= 0 ? rawHash.slice(rawHash.indexOf('?') + 1) : (rawHash.indexOf('=') >= 0 ? rawHash : '');
  var hp = new URLSearchParams(hq);
  var sp = new URLSearchParams(location.search || '');
  var ho = (hp.get('handoff') || hp.get('code') || sp.get('handoff') || sp.get('code') || '').trim();
  var st = (hp.get('state') || sp.get('state') || '').trim();
  var safe = function(v){ return v && v.length <= 256 && !/[\s/\\?#]|\.\./.test(v); };
  var box = document.getElementById('sso-code');
  var openBtn = document.getElementById('sso-open-app');
  var copyBtn = document.getElementById('sso-copy-btn');
  var statusEl = document.getElementById('sso-status');
  if (location.hash || location.search) {
    history.replaceState(null, '', location.pathname);
  }
  if (!safe(ho) || !safe(st)) {
    statusEl.textContent = '当前链接未包含有效的企业 SSO 交接参数，请返回 OarChat 重新发起登录。Missing valid SSO handoff parameters.';
    box.style.display = 'none';
    copyBtn.disabled = true;
    return;
  }
  var deepLink = 'oarchat://sso#handoff=' + encodeURIComponent(ho) + '&state=' + encodeURIComponent(st);
  box.textContent = deepLink;
  openBtn.href = deepLink;
  openBtn.style.display = 'inline-block';
  copyBtn.addEventListener('click', function(){
    if (navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(deepLink).then(function(){
        copyBtn.textContent = '已复制 / Copied ✓';
      });
    }
  });
})();
"#;
    let html = format!(
        r##"<!doctype html><html lang="zh-CN"><head><meta charset="utf-8" /><meta name="viewport" content="width=device-width,initial-scale=1" /><meta name="robots" content="noindex,nofollow" /><title>OarChat Enterprise SSO</title><style>{INVITE_PAGE_STYLE}</style></head><body data-server-origin="{server_esc}"><main class="card"><div class="badge">Enterprise SSO · 企业单点登录</div><h1>完成企业 SSO 登录</h1><p id="sso-status" class="meta">点击下方按钮直接返回 OarChat，或复制完整深链粘贴至发起企业 SSO 登录的 OarChat 窗口。</p><pre id="sso-code" style="white-space:pre-wrap;word-break:break-all;background:#F7F6F3;border:1px solid rgba(20,20,19,0.08);padding:12px 14px;border-radius:9px;margin:0 0 16px;font-family:ui-monospace,SFMono-Regular,Menlo,monospace;font-size:12.5px"></pre><div class="actions"><a id="sso-open-app" class="btn-primary" href="#" style="display:none">在 OarChat 中打开 / Open in OarChat</a><button id="sso-copy-btn" type="button" class="btn-secondary">复制 SSO 深链 / Copy Link</button></div></main><script>{script}</script></body></html>"##,
        server_esc = html_escape(&api_base),
    );
    let csp = inline_script_csp(script);
    html_security_response(StatusCode::OK, &csp, html)
}

async fn verify_workspace_sso_domains(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(ws_id): Path<Uuid>,
) -> ApiResult<Json<SsoDomainVerifyResponse>> {
    let actor_id = require_user(&headers, &st).await?;
    // F-aef161570f & REG-sso-owner-lockout: Require workspace `owner` role BEFORE consuming
    // the shared `sso_domain_verify` rate-limit bucket so a non-owner admin cannot exhaust it.
    let role = db::workspace_role(&st.db, ws_id, actor_id).await?;
    if role.as_deref() != Some("owner") {
        return Err(ApiError::Forbidden);
    }
    enforce_rate(&st, "sso_domain_verify", &ws_id.to_string(), 15, 300).await?;
    let res = sso::verify_workspace_sso_domains(&st, ws_id, actor_id).await?;
    audit_log!(
        &st,
        &headers,
        Some(ws_id),
        Some(actor_id),
        "sso.domains_verified",
        "workspace",
        ws_id,
        json!({
            "verified": res.verified_email_domains,
            "pending": res.pending_email_domains
        })
    );
    Ok(Json(res))
}

#[derive(Debug, serde::Deserialize, Default)]
struct SsoAuthorizeQuery {
    #[serde(default)]
    handoff_challenge: Option<String>,
    #[serde(default)]
    client_kind: Option<String>,
    #[serde(default)]
    return_origin: Option<String>,
}

fn request_accepts_html(headers: &HeaderMap) -> bool {
    headers
        .get(ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().contains("text/html"))
}

fn sso_web_redirect(
    st: &AppState,
    return_origin: Option<&str>,
    query_param: &str,
) -> ApiResult<Response> {
    let csp = "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'";
    let snap = st.runtime.load();
    let app_base = resolve_callback_web_app_base(st, &snap, return_origin);
    let location = format!("{app_base}/#/sso?{query_param}");
    let loc_val = HeaderValue::from_str(&location)
        .map_err(|e| internal_err(anyhow::anyhow!("invalid SSO redirect location: {e}")))?;
    Ok((
        StatusCode::SEE_OTHER,
        [
            (LOCATION, loc_val),
            (CACHE_CONTROL, HeaderValue::from_static("no-store")),
            (REFERRER_POLICY, HeaderValue::from_static("no-referrer")),
            (CONTENT_SECURITY_POLICY, HeaderValue::from_static(csp)),
        ],
    )
        .into_response())
}

fn sso_missing_handoff_html_response() -> Response {
    let csp = "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'";
    let html = r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="robots" content="noindex,nofollow"><title>OarChat Enterprise SSO</title></head><body style="font-family:system-ui,sans-serif;max-width:520px;margin:72px auto;padding:0 20px;line-height:1.6"><h1>Restart SSO from OarChat</h1><p>This browser SSO session is missing a PKCE handoff challenge. Please start Enterprise SSO directly from the OarChat desktop, mobile, or web app.</p><p lang="zh-CN">当前浏览器回调缺少客户端 PKCE 交接参数，请返回 OarChat 客户端重新发起企业 SSO 登录。</p></body></html>"#;
    html_security_response(StatusCode::BAD_REQUEST, csp, html)
}

fn render_sso_callback_response(
    st: &AppState,
    headers: &HeaderMap,
    outcome: sso::SsoCallbackOutcome,
) -> ApiResult<Response> {
    let csp = "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'";
    match outcome {
        sso::SsoCallbackOutcome::Handoff {
            attempt_id,
            handoff_code,
            client_kind,
            return_origin,
            ..
        } => {
            if client_kind == "web" {
                return sso_web_redirect(
                    st,
                    return_origin.as_deref(),
                    &format!("handoff={handoff_code}&state={attempt_id}"),
                );
            }
            let deep_link = format!("oarchat://sso#handoff={handoff_code}&state={attempt_id}");
            if client_kind == "mobile" {
                return oauth_mobile_redirect(&deep_link);
            }
            let auto_refresh_meta = if client_kind == "native" {
                format!(r#"<meta http-equiv="refresh" content="0;url={deep_link}">"#)
            } else {
                String::new()
            };
            let html = format!(
                r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><meta name="robots" content="noindex,nofollow">{auto_refresh_meta}<title>OarChat Enterprise SSO</title></head>
<body style="font-family:-apple-system,BlinkMacSystemFont,'SF Pro Text','PingFang SC',sans-serif;background:#F2F1ED;color:#141413;margin:0;padding:48px 20px;line-height:1.6">
<div style="max-width:520px;margin:0 auto;background:#FFFFFF;border:1px solid rgba(20,20,19,0.085);border-radius:14px;padding:32px;box-shadow:0 6px 24px -8px rgba(15,15,14,0.08)">
<div style="display:flex;align-items:center;gap:10px;margin-bottom:14px">{LOGO_BADGE_HTML}<h1 style="margin:0;font-size:20px;letter-spacing:-0.02em">Finish Enterprise SSO sign-in</h1></div>
<p style="color:#555450;margin:0 0 8px">Open OarChat directly or copy this one-time confirmation code into the OarChat window that started SSO.</p>
<p lang="zh-CN" style="color:#555450;margin:0 0 16px">点击下方按钮返回 OarChat，或复制此一次性确认码粘贴回发起企业 SSO 登录的客户端窗口。</p>
<p style="margin:0 0 14px"><a href="{deep_link}" style="display:inline-block;background:#2B5B84;color:#FFFFFF;text-decoration:none;font-weight:600;padding:10px 16px;border-radius:9px">Open in OarChat / 在 OarChat 中打开</a></p>
<pre id="confirmation-code" style="white-space:pre-wrap;word-break:break-all;background:#F7F6F3;border:1px solid rgba(20,20,19,0.08);padding:12px 14px;border-radius:9px;margin:0;font-family:ui-monospace,SFMono-Regular,Menlo,monospace">{deep_link}</pre>
</div></body></html>"#
            );
            Ok(html_security_response(StatusCode::OK, csp, html))
        }
        sso::SsoCallbackOutcome::MissingHandoffChallenge => Ok(sso_missing_handoff_html_response()),
        sso::SsoCallbackOutcome::DirectAuth(auth) => {
            // Security (P0-3): Never dump plaintext JWT/refresh_token into a browser page!
            if request_accepts_html(headers) {
                return Ok(sso_missing_handoff_html_response());
            }
            Ok((
                [
                    (CACHE_CONTROL, HeaderValue::from_static("no-store")),
                    (REFERRER_POLICY, HeaderValue::from_static("no-referrer")),
                ],
                Json(auth),
            )
                .into_response())
        }
    }
}

async fn sso_exchange(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<SsoExchangeRequest>,
) -> ApiResult<impl IntoResponse> {
    enforce_rate(&st, "sso_exchange", &request_ip(&headers), 30, 60).await?;
    let audit_ip = audit::client_ip(&headers);
    let meta = session_metadata_from_request(
        &headers,
        body.device_name.as_deref().or(Some("Enterprise SSO")),
        body.platform.as_deref(),
        audit_ip.clone(),
    );
    let auth = sso::exchange_sso_handoff(&st, &body, &meta).await?;
    audit::log(
        &st.db,
        auth.workspaces.first().map(|w| w.id),
        Some(auth.user.id),
        "auth.sso_login",
        "user",
        auth.user.id.to_string(),
        json!({ "email": auth.user.email, "session_id": auth.session_id }),
        audit_ip,
    )
    .await;
    Ok(([(CACHE_CONTROL, "no-store")], Json(auth)))
}

async fn sso_oidc_authorize(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(ws_slug): Path<String>,
    Query(q): Query<SsoAuthorizeQuery>,
) -> ApiResult<Response> {
    let ip = request_ip(&headers);
    enforce_rate(&st, "sso_authorize", &ip, 30, 60).await?;
    let return_origin =
        resolve_trusted_web_return_origin(&st, &headers, q.return_origin.as_deref());
    let (redirect_url, attempt_id, _, _) = sso::start_oidc_authorize_for_request(
        &st,
        &ws_slug,
        q.handoff_challenge.as_deref(),
        q.client_kind.as_deref(),
        Some(&ip),
        return_origin.as_deref(),
    )
    .await?;
    let mut resp = StatusCode::FOUND.into_response();
    if let Ok(hv) = HeaderValue::from_str(&redirect_url) {
        resp.headers_mut().insert(LOCATION, hv);
    }
    if let Ok(hv) = HeaderValue::from_str(&attempt_id.to_string()) {
        resp.headers_mut()
            .insert(HeaderName::from_static("x-sso-state"), hv);
    }
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(resp)
}

#[derive(Debug, serde::Deserialize)]
struct SsoOidcCallbackQuery {
    #[serde(default)]
    code: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    error_description: Option<String>,
}

async fn sso_oidc_callback(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(ws_slug): Path<String>,
    Query(q): Query<SsoOidcCallbackQuery>,
) -> ApiResult<Response> {
    enforce_rate(&st, "sso_callback", &request_ip(&headers), 30, 60).await?;
    if q.error.as_deref().is_some_and(|e| !e.trim().is_empty()) {
        let csp = "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'";
        let cancelled = if !q.state.trim().is_empty() {
            sso::cancel_oidc_attempt(&st, &ws_slug, &q.state).await?
        } else {
            None
        };
        if let Some((attempt_id, kind, ret_origin)) = cancelled {
            if kind == "web" {
                return sso_web_redirect(
                    &st,
                    ret_origin.as_deref(),
                    &format!("error=sso_exchange_failed&state={attempt_id}"),
                );
            }
            if kind == "mobile" {
                return oauth_mobile_redirect(&format!(
                    "oarchat://sso#error=sso_exchange_failed&state={attempt_id}"
                ));
            }
        }
        let html = r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="robots" content="noindex,nofollow"><title>OarChat Enterprise SSO cancelled</title></head><body style="font-family:system-ui,sans-serif;max-width:520px;margin:72px auto;padding:0 20px;line-height:1.6"><h1>Enterprise SSO sign-in was cancelled</h1><p>Identity provider authorization was cancelled or denied. You can close this tab and try again in OarChat.</p><p lang="zh-CN">企业单点登录已取消或未获授权，请关闭此页面并返回 OarChat 重试。</p></body></html>"#;
        return Ok(html_security_response(StatusCode::BAD_REQUEST, csp, html));
    }
    let meta = session_metadata_from_request(
        &headers,
        Some("Enterprise OIDC SSO"),
        Some("web"),
        audit::client_ip(&headers),
    );
    let allow_direct_auth = !request_accepts_html(&headers);
    let outcome =
        sso::complete_oidc_callback(&st, &ws_slug, &q.code, &q.state, &meta, allow_direct_auth)
            .await?;
    render_sso_callback_response(&st, &headers, outcome)
}

async fn sso_saml_metadata(
    State(st): State<AppState>,
    Path(ws_slug): Path<String>,
) -> ApiResult<Response> {
    let xml = sso::saml_sp_metadata_xml(&st, &ws_slug).await?;
    let mut resp = (StatusCode::OK, xml).into_response();
    resp.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/samlmetadata+xml; charset=utf-8"),
    );
    Ok(resp)
}

async fn sso_saml_login(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(ws_slug): Path<String>,
    Query(q): Query<SsoAuthorizeQuery>,
) -> ApiResult<Response> {
    let ip = request_ip(&headers);
    enforce_rate(&st, "sso_saml_login", &ip, 30, 60).await?;
    let return_origin =
        resolve_trusted_web_return_origin(&st, &headers, q.return_origin.as_deref());
    let (redirect_url, attempt_id, req_id, _) = sso::start_saml_login_for_request(
        &st,
        &ws_slug,
        q.handoff_challenge.as_deref(),
        q.client_kind.as_deref(),
        Some(&ip),
        return_origin.as_deref(),
    )
    .await?;
    let mut resp = StatusCode::FOUND.into_response();
    if let Ok(hv) = HeaderValue::from_str(&redirect_url) {
        resp.headers_mut().insert(LOCATION, hv);
    }
    if let Ok(hv) = HeaderValue::from_str(&req_id) {
        resp.headers_mut()
            .insert(HeaderName::from_static("x-saml-request-id"), hv);
    }
    if let Ok(hv) = HeaderValue::from_str(&attempt_id.to_string()) {
        resp.headers_mut()
            .insert(HeaderName::from_static("x-sso-state"), hv);
    }
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(resp)
}

async fn sso_saml_acs(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(ws_slug): Path<String>,
    body: Bytes,
) -> ApiResult<Response> {
    enforce_rate(&st, "sso_saml_acs", &request_ip(&headers), 30, 60).await?;
    let raw_str = std::str::from_utf8(&body).map_err(|_| {
        ApiError::bad_request("saml_response_invalid", "SAML ACS 请求体必须是 UTF-8")
    })?;
    let (saml_b64, relay_state) = if raw_str.trim_start().starts_with('{') {
        let v: Value = serde_json::from_str(raw_str).map_err(|_| {
            ApiError::bad_request("saml_response_invalid", "SAML ACS JSON 解析失败")
        })?;
        let resp = v
            .get("SAMLResponse")
            .or_else(|| v.get("saml_response"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let rs = v
            .get("RelayState")
            .or_else(|| v.get("relay_state"))
            .and_then(Value::as_str)
            .map(str::to_string);
        (resp, rs)
    } else {
        let parsed = reqwest::Url::parse(&format!("https://acs.local/?{raw_str}")).ok();
        let resp = parsed
            .as_ref()
            .and_then(|u| {
                u.query_pairs()
                    .find(|(k, _)| k == "SAMLResponse")
                    .map(|(_, v)| v.into_owned())
            })
            .unwrap_or_default();
        let rs = parsed.as_ref().and_then(|u| {
            u.query_pairs()
                .find(|(k, _)| k == "RelayState")
                .map(|(_, v)| v.into_owned())
        });
        (resp, rs)
    };
    let meta = session_metadata_from_request(
        &headers,
        Some("Enterprise SAML 2.0 SSO"),
        Some("web"),
        audit::client_ip(&headers),
    );
    let allow_direct_auth = !request_accepts_html(&headers);
    let outcome = sso::complete_saml_acs(
        &st,
        &ws_slug,
        &saml_b64,
        relay_state.as_deref(),
        &meta,
        allow_direct_auth,
    )
    .await?;
    render_sso_callback_response(&st, &headers, outcome)
}

async fn list_workspace_scim_tokens(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(ws_id): Path<Uuid>,
) -> ApiResult<Json<Vec<ScimTokenDto>>> {
    let actor_id = require_user(&headers, &st).await?;
    Ok(Json(scim::list_scim_tokens(&st, ws_id, actor_id).await?))
}

async fn create_workspace_scim_token(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(ws_id): Path<Uuid>,
    Json(body): Json<CreateScimTokenRequest>,
) -> ApiResult<(StatusCode, Json<CreatedScimTokenResponse>)> {
    if st.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_disabled",
            "在线演示沙盒模式已关闭生成 SCIM 令牌",
        ));
    }
    let actor_id = require_user(&headers, &st).await?;
    let created = scim::create_scim_token(&st, ws_id, actor_id, &body).await?;
    audit_log!(
        &st,
        &headers,
        Some(ws_id),
        Some(actor_id),
        "scim.token_created",
        "scim_token",
        created.info.id,
        json!({ "name": created.info.name })
    );
    Ok((StatusCode::CREATED, Json(created)))
}

async fn revoke_workspace_scim_token(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path((ws_id, token_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<Json<Value>> {
    let actor_id = require_user(&headers, &st).await?;
    scim::revoke_scim_token(&st, ws_id, token_id, actor_id).await?;
    audit_log!(
        &st,
        &headers,
        Some(ws_id),
        Some(actor_id),
        "scim.token_revoked",
        "scim_token",
        token_id,
        json!({})
    );
    Ok(Json(json!({ "ok": true })))
}

async fn broadcast_scim_offboard(
    st: &AppState,
    headers: &HeaderMap,
    ctx: &scim::ScimAuthContext,
    outcome: scim::ScimOffboardOutcome,
) {
    for cid in outcome.channel_ids {
        publish_event(
            st,
            json!({ "type": "channel.revoked", "channel_id": cid, "user_id": outcome.target_user_id, "target_user_id": outcome.target_user_id }),
        )
        .await;
    }
    publish_event(
        st,
        json!({ "type": "workspace.revoked", "workspace_id": ctx.workspace_id, "target_user_id": outcome.target_user_id }),
    )
    .await;
    if let Some(min_tv) = outcome.bumped_token_version {
        publish_event(
            st,
            json!({
                "type": "session.revoked",
                "target_user_id": outcome.target_user_id,
                "min_token_version": min_tv,
                "reason": "scim_deactivated"
            }),
        )
        .await;
    }
    audit_log!(
        st,
        headers,
        Some(ctx.workspace_id),
        ctx.created_by,
        "scim.user_deactivated",
        "user",
        outcome.target_user_id,
        json!({ "scim_token_id": ctx.token_id, "min_token_version": outcome.bumped_token_version })
    );
}

async fn authenticate_scim_rate_limited(
    st: &AppState,
    headers: &HeaderMap,
) -> Result<scim::ScimAuthContext, Response> {
    if enforce_rate(st, "scim_ip", &request_ip(headers), 180, 60)
        .await
        .is_err()
    {
        return Err(scim::scim_json_response(
            StatusCode::TOO_MANY_REQUESTS,
            json!({
                "schemas": ["urn:ietf:params:scim:api:messages:2.0:Error"],
                "status": "429",
                "detail": "Too many SCIM requests"
            }),
        ));
    }
    let ctx = scim::authenticate_scim_bearer(st, headers).await?;
    if enforce_rate(st, "scim_ws", &ctx.workspace_id.to_string(), 120, 60)
        .await
        .is_err()
    {
        return Err(scim::scim_json_response(
            StatusCode::TOO_MANY_REQUESTS,
            json!({
                "schemas": ["urn:ietf:params:scim:api:messages:2.0:Error"],
                "status": "429",
                "detail": "Workspace SCIM rate limit exceeded"
            }),
        ));
    }
    Ok(ctx)
}

async fn scim_service_provider_config(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = authenticate_scim_rate_limited(&st, &headers).await {
        return resp;
    }
    scim::scim_json_response(StatusCode::OK, scim::service_provider_config_json())
}

async fn scim_schemas(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = authenticate_scim_rate_limited(&st, &headers).await {
        return resp;
    }
    scim::scim_json_response(StatusCode::OK, scim::schemas_json())
}

async fn scim_list_users(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<scim::ScimListQuery>,
) -> Response {
    let ctx = match authenticate_scim_rate_limited(&st, &headers).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    match scim::list_scim_users(&st, &ctx, &q).await {
        Ok(v) => scim::scim_json_response(StatusCode::OK, v),
        Err(resp) => resp,
    }
}

async fn scim_create_user(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let ctx = match authenticate_scim_rate_limited(&st, &headers).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    match scim::create_scim_user(&st, &ctx, &body).await {
        Ok((v, offboard)) => {
            if let Some(o) = offboard {
                broadcast_scim_offboard(&st, &headers, &ctx, o).await;
            }
            scim::scim_json_response(StatusCode::CREATED, v)
        }
        Err(resp) => resp,
    }
}

async fn scim_get_user(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(uid): Path<Uuid>,
) -> Response {
    let ctx = match authenticate_scim_rate_limited(&st, &headers).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    match scim::get_scim_user(&st, &ctx, uid).await {
        Ok(v) => scim::scim_json_response(StatusCode::OK, v),
        Err(resp) => resp,
    }
}

async fn scim_replace_user(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(uid): Path<Uuid>,
    Json(body): Json<Value>,
) -> Response {
    let ctx = match authenticate_scim_rate_limited(&st, &headers).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    match scim::replace_scim_user(&st, &ctx, uid, &body).await {
        Ok((v, offboard)) => {
            if let Some(o) = offboard {
                broadcast_scim_offboard(&st, &headers, &ctx, o).await;
            }
            scim::scim_json_response(StatusCode::OK, v)
        }
        Err(resp) => resp,
    }
}

async fn scim_patch_user(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(uid): Path<Uuid>,
    Json(body): Json<Value>,
) -> Response {
    let ctx = match authenticate_scim_rate_limited(&st, &headers).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    match scim::patch_scim_user(&st, &ctx, uid, &body).await {
        Ok((v, offboard)) => {
            if let Some(o) = offboard {
                broadcast_scim_offboard(&st, &headers, &ctx, o).await;
            }
            scim::scim_json_response(StatusCode::OK, v)
        }
        Err(resp) => resp,
    }
}

async fn scim_delete_user(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(uid): Path<Uuid>,
) -> Response {
    let ctx = match authenticate_scim_rate_limited(&st, &headers).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    match scim::offboard_scim_user_for_token(
        &st.db,
        ctx.workspace_id,
        uid,
        &ctx.creator_role,
        ctx.token_id,
    )
    .await
    {
        Ok(o) => {
            broadcast_scim_offboard(&st, &headers, &ctx, o).await;
            StatusCode::NO_CONTENT.into_response()
        }
        Err(resp) => resp,
    }
}

async fn scim_list_groups(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<scim::ScimListQuery>,
) -> Response {
    let ctx = match authenticate_scim_rate_limited(&st, &headers).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    match scim::list_scim_groups(&st, &ctx, &q).await {
        Ok(v) => scim::scim_json_response(StatusCode::OK, v),
        Err(resp) => resp,
    }
}

async fn scim_create_group(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let ctx = match authenticate_scim_rate_limited(&st, &headers).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    match scim::create_scim_group(&st, &ctx, &body).await {
        Ok(v) => scim::scim_json_response(StatusCode::CREATED, v),
        Err(resp) => resp,
    }
}

async fn scim_get_group(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(gid): Path<Uuid>,
) -> Response {
    let ctx = match authenticate_scim_rate_limited(&st, &headers).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    match scim::get_scim_group(&st, &ctx, gid).await {
        Ok(v) => scim::scim_json_response(StatusCode::OK, v),
        Err(resp) => resp,
    }
}

async fn scim_patch_group(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(gid): Path<Uuid>,
    Json(body): Json<Value>,
) -> Response {
    let ctx = match authenticate_scim_rate_limited(&st, &headers).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    match scim::patch_scim_group(&st, &ctx, gid, &body).await {
        Ok(v) => scim::scim_json_response(StatusCode::OK, v),
        Err(resp) => resp,
    }
}

async fn scim_delete_group(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(gid): Path<Uuid>,
) -> Response {
    let ctx = match authenticate_scim_rate_limited(&st, &headers).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    match scim::delete_scim_group(&st, &ctx, gid).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(resp) => resp,
    }
}

/* =========================================================================
E2EE NOTEBOOK HANDLERS
========================================================================= */

user_ep! { get_notebook_vault(st, uid) -> Json<NotebookVaultResponse> {
    enforce_rate(&st, "notebook_read", &uid.to_string(), 180, 60).await?;
    let vault = notebook::get_vault(&st.db, uid).await?;
    Ok(Json(NotebookVaultResponse { vault }))
} }

user_ep! { setup_notebook_vault(st, uid, headers; Json(body): Json<SetupNotebookVaultRequest>) -> (StatusCode, Json<NotebookVaultDto>) {
    enforce_rate(&st, "notebook_vault", &uid.to_string(), 20, 60).await?;
    let vault = notebook::setup_vault(&st.db, uid, &body).await?;
    audit_log!(&st, &headers, None, Some(uid), "notebook.vault_setup", "user", uid.to_string(), json!({ "has_recovery_code": vault.has_recovery_code }));
    publish_event(&st, jmap! { "type": "notebook.vault_updated", "target_user_id": uid, "vault_version": vault.vault_version }).await;
    Ok((StatusCode::CREATED, Json(vault)))
} }

user_ep! { rotate_notebook_vault_password(st, uid, headers; Json(body): Json<RotateNotebookPasswordRequest>) -> Json<NotebookVaultDto> {
    enforce_rate(&st, "notebook_vault", &uid.to_string(), 20, 60).await?;
    let vault = notebook::rotate_vault_password(&st.db, uid, &body).await?;
    audit_log!(&st, &headers, None, Some(uid), "notebook.password_rotated", "user", uid.to_string(), json!({ "vault_version": vault.vault_version }));
    publish_event(&st, jmap! { "type": "notebook.vault_updated", "target_user_id": uid, "vault_version": vault.vault_version }).await;
    Ok(Json(vault))
} }

user_ep! { update_notebook_vault_recovery(st, uid, headers; Json(body): Json<UpdateNotebookRecoveryRequest>) -> Json<NotebookVaultDto> {
    enforce_rate(&st, "notebook_vault", &uid.to_string(), 20, 60).await?;
    let vault = notebook::update_vault_recovery(&st.db, uid, &body).await?;
    audit_log!(&st, &headers, None, Some(uid), "notebook.recovery_updated", "user", uid.to_string(), json!({ "has_recovery_code": vault.has_recovery_code }));
    publish_event(&st, jmap! { "type": "notebook.vault_updated", "target_user_id": uid, "vault_version": vault.vault_version }).await;
    Ok(Json(vault))
} }

user_ep! { reset_notebook_vault(st, uid, headers; Json(body): Json<ResetNotebookVaultRequest>) -> Json<NotebookVaultDto> {
    enforce_rate(&st, "notebook_vault_reset", &uid.to_string(), 5, 300).await?;
    let vault = notebook::reset_vault(&st.db, uid, &body).await?;
    files::spawn_deleted_storage_object_flush(st.clone());
    audit_log!(&st, &headers, None, Some(uid), "notebook.vault_reset", "user", uid.to_string(), json!({ "vault_version": vault.vault_version }));
    publish_event(&st, jmap! { "type": "notebook.vault_updated", "target_user_id": uid, "vault_version": vault.vault_version }).await;
    Ok(Json(vault))
} }

user_ep! { list_channel_notebook_member_keys(st, uid; Path(channel_id): Path<Uuid>) -> Json<NotebookChannelMemberKeysResponse> {
    enforce_rate(&st, "notebook_read", &uid.to_string(), 180, 60).await?;
    Ok(Json(notebook::list_channel_member_keys(&st.db, uid, channel_id).await?))
} }

user_ep! { list_workspace_notebooks(st, uid; Path(workspace_id): Path<Uuid>, Query(q): Query<NotebookListQuery>) -> Json<NotebookListResponse> {
    enforce_rate(&st, "notebook_read", &uid.to_string(), 180, 60).await?;
    Ok(Json(notebook::list_workspace_notes(&st.db, uid, workspace_id, &q).await?))
} }

user_ep! { list_workspace_notebook_folders(st, uid; Path(workspace_id): Path<Uuid>) -> Json<NotebookFoldersListResponse> {
    enforce_rate(&st, "notebook_read", &uid.to_string(), 180, 60).await?;
    Ok(Json(notebook::list_workspace_folders(&st.db, uid, workspace_id).await?))
} }

user_ep! { create_notebook_folder(st, uid; Path(workspace_id): Path<Uuid>, Json(body): Json<CreateNotebookFolderRequest>) -> (StatusCode, Json<NotebookFolderDto>) {
    enforce_rate(&st, "notebook_write", &uid.to_string(), 120, 60).await?;
    let folder = notebook::create_folder(&st.db, uid, workspace_id, &body).await?;
    publish_event(&st, jmap! { "type": "notebook.folders_updated", "workspace_id": workspace_id, "target_user_id": uid }).await;
    Ok((StatusCode::CREATED, Json(folder)))
} }

user_ep! { update_notebook_folder(st, uid; Path(folder_id): Path<Uuid>, Json(body): Json<UpdateNotebookFolderRequest>) -> Json<NotebookFolderDto> {
    enforce_rate(&st, "notebook_write", &uid.to_string(), 120, 60).await?;
    let folder = notebook::update_folder(&st.db, uid, folder_id, &body).await?;
    publish_event(&st, jmap! { "type": "notebook.folders_updated", "workspace_id": folder.workspace_id, "target_user_id": uid }).await;
    Ok(Json(folder))
} }

user_ep! { delete_notebook_folder(st, uid; Path(folder_id): Path<Uuid>) -> Json<Value> {
    enforce_rate(&st, "notebook_write", &uid.to_string(), 120, 60).await?;
    let workspace_id = notebook::delete_folder(&st.db, uid, folder_id).await?;
    publish_event(&st, jmap! { "type": "notebook.folders_updated", "workspace_id": workspace_id, "target_user_id": uid }).await;
    ok_json()
} }

user_ep! { set_notebook_note_folder(st, uid; Path(note_id): Path<Uuid>, Json(body): Json<SetNotebookNoteFolderRequest>) -> Json<NotebookNoteDto> {
    enforce_rate(&st, "notebook_write", &uid.to_string(), 180, 60).await?;
    let note = notebook::set_note_folder(&st.db, uid, note_id, &body).await?;
    publish_event(&st, jmap! { "type": "notebook.folders_updated", "workspace_id": note.workspace_id, "target_user_id": uid }).await;
    Ok(Json(note))
} }

async fn publish_notebook_upserted(st: &AppState, note: &NotebookNoteDto) {
    let mut ev = jmap! {
        "type": "notebook.note_upserted",
        "workspace_id": note.workspace_id,
        "note_id": note.id,
        "version": note.version,
        "updated_at": note.updated_at
    };
    if let Some(obj) = ev.as_object_mut() {
        if note.scope == "channel"
            && let Some(ch_id) = note.channel_id
        {
            obj.insert("channel_id".to_string(), json!(ch_id));
        } else {
            obj.insert("target_user_id".to_string(), json!(note.owner_id));
        }
    }
    publish_event(st, ev).await;
}

user_ep! { create_notebook_note(st, uid; Path(workspace_id): Path<Uuid>, Json(body): Json<CreateNotebookNoteRequest>) -> (StatusCode, Json<NotebookNoteDto>) {
    enforce_rate(&st, "notebook_write", &uid.to_string(), 120, 60).await?;
    let note = notebook::create_note(&st, uid, workspace_id, &body).await?;
    publish_notebook_upserted(&st, &note).await;
    Ok((StatusCode::CREATED, Json(note)))
} }

user_ep! { update_notebook_note(st, uid; Path(note_id): Path<Uuid>, Json(body): Json<UpdateNotebookNoteRequest>) -> Json<NotebookNoteDto> {
    enforce_rate(&st, "notebook_write", &uid.to_string(), 180, 60).await?;
    let note = notebook::update_note(&st, uid, note_id, &body).await?;
    publish_notebook_upserted(&st, &note).await;
    Ok(Json(note))
} }

user_ep! { share_notebook_note(st, uid; Path(note_id): Path<Uuid>, Json(body): Json<ShareNotebookNoteRequest>) -> Json<NotebookNoteDto> {
    enforce_rate(&st, "notebook_write", &uid.to_string(), 60, 60).await?;
    let (note, old_ch, suppressed_user_ids) = notebook::share_note(&st, uid, note_id, &body).await?;
    if let Some(prev_ch) = old_ch
        && note.channel_id != Some(prev_ch)
    {
        publish_event(&st, jmap! {
            "type": "notebook.note_deleted",
            "workspace_id": note.workspace_id,
            "channel_id": prev_ch,
            "note_id": note.id,
            "_suppressed_user_ids": suppressed_user_ids
        }).await;
    }
    publish_notebook_upserted(&st, &note).await;
    Ok(Json(note))
} }

user_ep! { trash_notebook_note(st, uid; Path(note_id): Path<Uuid>) -> Json<NotebookNoteDto> {
    enforce_rate(&st, "notebook_write", &uid.to_string(), 120, 60).await?;
    let note = notebook::set_note_trashed(&st.db, uid, note_id, true).await?;
    publish_notebook_upserted(&st, &note).await;
    Ok(Json(note))
} }

user_ep! { restore_notebook_note(st, uid; Path(note_id): Path<Uuid>) -> Json<NotebookNoteDto> {
    enforce_rate(&st, "notebook_write", &uid.to_string(), 120, 60).await?;
    let note = notebook::set_note_trashed(&st.db, uid, note_id, false).await?;
    publish_notebook_upserted(&st, &note).await;
    Ok(Json(note))
} }

user_ep! { delete_notebook_note_forever(st, uid; Path(note_id): Path<Uuid>) -> Json<Value> {
    enforce_rate(&st, "notebook_write", &uid.to_string(), 60, 60).await?;
    let (workspace_id, channel_id, owner_id) = notebook::delete_note_forever(&st.db, uid, note_id).await?;
    files::spawn_deleted_storage_object_flush(st.clone());
    let mut ev = jmap! {
        "type": "notebook.note_deleted",
        "workspace_id": workspace_id,
        "note_id": note_id
    };
    if let Some(obj) = ev.as_object_mut() {
        if let Some(ch_id) = channel_id {
            obj.insert("channel_id".to_string(), json!(ch_id));
        } else {
            obj.insert("target_user_id".to_string(), json!(owner_id));
        }
    }
    publish_event(&st, ev).await;
    ok_json()
} }

user_ep! { create_notebook_blob(st, uid, headers; Path(note_id): Path<Uuid>, Json(body): Json<CreateNotebookBlobRequest>) -> (StatusCode, Json<NotebookBlobDto>) {
    if st.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_upload_disabled",
            "在线演示沙盒已禁用加密图片上传，如需体验完整附件功能请开启 14 天免费试用",
        ));
    }
    enforce_rate(&st, "notebook_blob", &uid.to_string(), 60, 60).await?;
    let loc = st.upload_storage_location_for_request(&headers);
    let blob = notebook::create_blob(&st, uid, note_id, &loc, &body).await?;
    Ok((StatusCode::CREATED, Json(blob)))
} }

user_ep! { upload_notebook_blob(st, uid, headers; Path(blob_id): Path<Uuid>, request_body: Body) -> Json<NotebookBlobDto> {
    use sha2::Digest as _;
    use std::sync::atomic::{AtomicU64, Ordering};
    use tokio::io::AsyncWriteExt as _;

    if st.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_upload_disabled",
            "在线演示沙盒已禁用加密图片上传，如需体验完整附件功能请开启 14 天免费试用",
        ));
    }
    enforce_rate(&st, "notebook_blob", &uid.to_string(), 60, 60).await?;
    let prep = notebook::prepare_blob_upload(&st, uid, blob_id).await?;
    let lease = prep.upload_lease;
    if prep.superseded_object_key.is_some() {
        files::spawn_deleted_storage_object_flush(st.clone());
    }

    let storage = match st.resolve_storage_for_location(&prep.storage_location).await {
        Ok(s) => s,
        Err(err) => {
            let _ = notebook::release_blob_upload(&st.db, blob_id, lease).await;
            return Err(err);
        }
    };
    let spool_path = st.files_dir.join(format!("nb-blob-spool-{blob_id}-{lease}.tmp"));
    let needed_spool = u64::try_from(prep.size_bytes.max(0)).unwrap_or(u64::MAX);
    let Some(_spool_res) = st.spool_budget.try_reserve_for_upload(
        needed_spool,
        spool_path.clone(),
        uid,
        prep.workspace_id,
        6,
        16,
    ) else {
        let _ = notebook::release_blob_upload(&st.db, blob_id, lease).await;
        return Err(ApiError::service_unavailable(
            "upload_spool_full",
            "当前节点上传暂存磁盘空间繁忙，请稍后重试",
            3,
        ));
    };

    let remaining_presign_secs = prep.remaining_presign_secs.clamp(1, 900);
    let upload_deadline = Duration::from_secs(
        files::direct_upload_window_secs(prep.size_bytes, 60)
            .min(remaining_presign_secs)
            .clamp(5, 900) as u64,
    );
    let started = tokio::time::Instant::now();
    let last_progress_ms = Arc::new(AtomicU64::new(0));
    let (hb_prog, hb_db) = (last_progress_ms.clone(), st.db.clone());
    let hb_int = st.upload_lease_heartbeat_interval.max(Duration::from_millis(20));
    let _lease_hb = AbortTaskOnDrop(tokio::spawn(async move {
        let mut ticker = tokio::time::interval(hb_int);
        ticker.tick().await;
        loop {
            ticker.tick().await;
            if started.elapsed() >= upload_deadline
                || (started.elapsed().as_millis() as u64)
                    .saturating_sub(hb_prog.load(Ordering::Relaxed))
                    > 300_000
            {
                break;
            }
            match notebook::heartbeat_blob_upload_lease(&hb_db, blob_id, lease).await {
                Ok(true) => {}
                Ok(false) => break,
                Err(error) => {
                    tracing::warn!(?error, %blob_id, "failed to heartbeat notebook blob upload lease");
                }
            }
        }
    }));

    let mut uploaded_object = false;
    let upload_res: ApiResult<()> = tokio::time::timeout(upload_deadline, async {
        if let Some(cl) = headers
            .get(CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<i64>().ok())
        {
            if cl > notebook::MAX_NOTEBOOK_BLOB_BYTES {
                return Err(ApiError::PayloadTooLarge);
            }
            if cl != prep.size_bytes {
                return Err(bad_req("blob_size_mismatch", "上传的密文大小与声明不符"));
            }
        }

        tokio::fs::create_dir_all(&st.files_dir).await.map_err(internal_err)?;
        let _spool_guard = TempSpoolGuard(spool_path.clone());
        let spool_file = tokio::fs::File::create(&spool_path).await.map_err(internal_err)?;
        let mut writer = tokio::io::BufWriter::with_capacity(64 * 1024, spool_file);
        let mut hasher = sha2::Sha256::new();
        let mut received: i64 = 0;
        let mut stream = request_body.into_data_stream();

        while let Some(chunk_res) = tokio::time::timeout(Duration::from_secs(60), stream.next())
            .await
            .map_err(|_| bad_req("upload_interrupted", "图片密文上传超时中断，请重试"))?
        {
            let chunk = chunk_res.map_err(|_| bad_req("upload_interrupted", "图片密文上传流中断，请重试"))?;
            last_progress_ms.store(started.elapsed().as_millis() as u64, Ordering::Relaxed);
            received = received.saturating_add(chunk.len() as i64);
            if received > notebook::MAX_NOTEBOOK_BLOB_BYTES {
                return Err(ApiError::PayloadTooLarge);
            }
            if received > prep.size_bytes {
                return Err(bad_req("blob_size_mismatch", "上传的密文大小与声明不符"));
            }
            hasher.update(&chunk);
            writer.write_all(&chunk).await.map_err(internal_err)?;
        }
        if received != prep.size_bytes {
            return Err(bad_req("blob_size_mismatch", "上传的密文大小与声明不符"));
        }
        writer.flush().await.map_err(internal_err)?;
        let inner_file = writer.into_inner();
        if storage.backend_kind() == "local" {
            inner_file.sync_all().await.map_err(internal_err)?;
        }
        drop(inner_file);

        let actual_sha = hex::encode(hasher.finalize());
        if actual_sha != prep.sha256_hex {
            return Err(bad_req("blob_checksum_mismatch", "上传的密文 SHA-256 校验失败"));
        }

        uploaded_object = true;
        last_progress_ms.store(started.elapsed().as_millis() as u64, Ordering::Relaxed);
        let prog_atom = last_progress_ms.clone();
        let on_prog: crate::storage::UploadProgressCallback = Arc::new(move |_| {
            prog_atom.store(started.elapsed().as_millis() as u64, Ordering::Relaxed);
        });
        storage
            .put_file_with_progress(
                &prep.object_key,
                &spool_path,
                prep.size_bytes as u64,
                &actual_sha,
                Some(on_prog),
            )
            .await?;
        Ok(())
    })
    .await
    .unwrap_or_else(|_| Err(bad_req("upload_timeout", "图片密文上传超过最大允许时长，请重试")));

    // Commit DB state OUTSIDE `upload_deadline` so a deadline firing mid-COMMIT
    // can never race into deleting an already-committed storage object.
    let upload_succeeded = upload_res.is_ok();
    let outcome: ApiResult<Json<NotebookBlobDto>> = match upload_res {
        Ok(()) => notebook::finish_blob_upload(&st, uid, &prep).await.map(Json),
        Err(err) => Err(err),
    };

    drop(_lease_hb);
    if outcome.is_err() {
        let released_uncommitted = notebook::release_blob_upload(&st.db, blob_id, lease)
            .await
            .unwrap_or(false);
        // `prep.object_key` (`nb-{blob_id}-{lease}`) is unique to this lease.
        // Delete it whenever we know it is uncommitted:
        // - `!upload_succeeded`: `finish_blob_upload` never ran (even if DB flickered);
        // - `released_uncommitted`: this lease was still uncommitted when released;
        // - `is_blob_object_uncommitted`: closes DELETE-before-PUT TOCTOU where a
        //   concurrent delete/GC/takeover already flushed a 404 before PUT finished.
        let should_cleanup = if !uploaded_object {
            false
        } else if !upload_succeeded || released_uncommitted {
            true
        } else {
            notebook::is_blob_object_uncommitted(&st.db, blob_id, &prep.object_key)
                .await
                .unwrap_or(false)
        };
        if should_cleanup && storage.delete(&prep.object_key).await.is_err() {
            let _ = files::enqueue_storage_object_cleanup(
                &st.db,
                blob_id,
                &prep.object_key,
                &prep.storage_location,
                Duration::from_secs(0),
            )
            .await;
            files::spawn_deleted_storage_object_flush(st.clone());
        }
    }
    outcome
} }

user_ep! { download_notebook_blob(st, uid; Path(blob_id): Path<Uuid>) -> Response {
    enforce_rate(&st, "notebook_blob_download", &uid.to_string(), 180, 60).await?;
    let (stream, size_bytes) = notebook::download_blob_stream(&st, uid, blob_id).await?;
    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "application/octet-stream")
        .header(CONTENT_DISPOSITION, "attachment")
        .header("x-content-type-options", "nosniff")
        .header("content-security-policy", "default-src 'none'; sandbox")
        .header(CACHE_CONTROL, "private, max-age=31536000, immutable");
    if size_bytes >= 0 {
        builder = builder.header(CONTENT_LENGTH, size_bytes.to_string());
    }
    Ok(builder
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response()))
} }

user_ep! { delete_notebook_blob(st, uid; Path(blob_id): Path<Uuid>) -> Json<Value> {
    enforce_rate(&st, "notebook_write", &uid.to_string(), 120, 60).await?;
    notebook::delete_blob(&st.db, uid, blob_id).await?;
    files::spawn_deleted_storage_object_flush(st.clone());
    ok_json()
} }

// ============================================================================
// Live Support Endpoints (Workspace Admin / Agent + Public Website Widget)
// ============================================================================

#[derive(serde::Deserialize)]
struct SupportSessionsQuery {
    #[serde(default)]
    status: Option<String>,
}

#[derive(serde::Deserialize)]
struct SupportWidgetKeyQuery {
    #[serde(default)]
    site_key: String,
}

#[derive(serde::Deserialize)]
struct SupportVisitorWsQuery {
    session_id: Uuid,
    #[serde(default)]
    token: Option<String>,
}

fn extract_visitor_token(headers: &HeaderMap) -> Option<String> {
    if let Some(tok) = headers
        .get("x-support-visitor-token")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(tok.to_string());
    }
    bearer_token(headers)
}

fn extract_origin_header(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("null"))
}

fn extract_origin_or_referer(headers: &HeaderMap) -> Option<String> {
    headers
        .get(ORIGIN)
        .or_else(|| headers.get(REFERER))
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("null"))
        .map(str::to_string)
}

fn is_sec_fetch_same_origin(headers: &HeaderMap) -> bool {
    headers
        .get("sec-fetch-site")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("same-origin"))
}

fn cors_origin_for_domains(
    st: &AppState,
    allowed_domains: &[String],
    origin_header: Option<&str>,
) -> Option<String> {
    let srv_origins = support::server_origins_for_state(st);
    let srv_refs: Vec<&str> = srv_origins.iter().map(String::as_str).collect();
    support::authorized_cors_origin(
        allowed_domains,
        origin_header,
        &srv_refs,
        st.is_deployed_env(),
    )
}

fn allowed_app_cors_origin(st: &AppState, origin_header: Option<&str>) -> Option<String> {
    let raw = origin_header?;
    let (scheme, host, port) = parse_strict_origin_key(raw)?;
    let (extra_origins, extra_hosts) = env_cors_allowlists();
    if is_allowed_cors_origin(st, &extra_origins, &extra_hosts, raw) {
        Some(format_canonical_origin(&scheme, &host, port))
    } else {
        None
    }
}

fn with_public_cors(mut resp: Response, authorized_origin: Option<&str>) -> Response {
    support_widget::apply_widget_cors_headers(resp.headers_mut(), authorized_origin);
    resp
}

async fn read_bounded_support_upload_body(body: Body) -> ApiResult<Bytes> {
    match tokio::time::timeout(
        Duration::from_secs(60),
        axum::body::to_bytes(body, support::MAX_SUPPORT_ATTACHMENT_BYTES),
    )
    .await
    {
        Ok(Ok(bytes)) => Ok(bytes),
        Ok(Err(_)) => Err(ApiError::bad_request(
            "file_too_large",
            "附件大小超出 10 MB 限制",
        )),
        Err(_) => Err(ApiError::bad_request(
            "upload_timeout",
            "附件上传超时，请重试",
        )),
    }
}

user_ep! { get_workspace_support_config_ep(st, uid; Path(workspace_id): Path<Uuid>) -> Json<SupportConfigDto> {
    enforce_rate(&st, "support_read", &uid.to_string(), 120, 60).await?;
    Ok(Json(support::get_workspace_support_config(&st, workspace_id, uid).await?))
} }

user_ep! { update_workspace_support_config_ep(st, uid; Path(workspace_id): Path<Uuid>, Json(req): Json<UpdateSupportConfigRequest>) -> Json<SupportConfigDto> {
    enforce_rate(&st, "support_write", &uid.to_string(), 60, 60).await?;
    Ok(Json(support::update_workspace_support_config(&st, workspace_id, uid, req).await?))
} }

user_ep! { set_workspace_support_agent_ep(st, uid; Path((workspace_id, target_user_id)): Path<(Uuid, Uuid)>, Json(req): Json<SetSupportAgentRequest>) -> Json<SupportConfigDto> {
    enforce_rate(&st, "support_write", &uid.to_string(), 60, 60).await?;
    Ok(Json(support::set_workspace_support_agent(&st, workspace_id, uid, target_user_id, req).await?))
} }

user_ep! { update_workspace_support_duty_ep(st, uid; Path(workspace_id): Path<Uuid>, Json(req): Json<UpdateSupportDutyRequest>) -> Json<SupportConfigDto> {
    enforce_rate(&st, "support_write", &uid.to_string(), 60, 60).await?;
    Ok(Json(support::update_agent_duty(&st, workspace_id, uid, req.duty_online).await?))
} }

user_ep! { list_workspace_support_sessions_ep(st, uid; Path(workspace_id): Path<Uuid>, Query(q): Query<SupportSessionsQuery>) -> Json<SupportSessionsResponse> {
    enforce_rate(&st, "support_read", &uid.to_string(), 120, 60).await?;
    Ok(Json(support::list_workspace_sessions(&st.db, workspace_id, uid, q.status.as_deref()).await?))
} }

user_ep! { get_workspace_support_messages_ep(st, uid; Path((workspace_id, session_id)): Path<(Uuid, Uuid)>) -> Json<SupportMessagesResponse> {
    enforce_rate(&st, "support_read", &uid.to_string(), 180, 60).await?;
    Ok(Json(support::get_session_messages_for_agent(&st.db, workspace_id, session_id, uid).await?))
} }

user_ep! { send_workspace_support_message_ep(st, uid; Path((workspace_id, session_id)): Path<(Uuid, Uuid)>, Json(req): Json<SendSupportMessageRequest>) -> Json<SupportMessageDto> {
    enforce_rate(&st, "support_write", &uid.to_string(), 120, 60).await?;
    Ok(Json(support::send_agent_message(&st, workspace_id, session_id, uid, req).await?))
} }

user_ep! { update_workspace_support_session_ep(st, uid; Path((workspace_id, session_id)): Path<(Uuid, Uuid)>, Json(req): Json<UpdateSupportSessionRequest>) -> Json<SupportSessionDto> {
    enforce_rate(&st, "support_write", &uid.to_string(), 120, 60).await?;
    Ok(Json(support::update_session(&st, workspace_id, session_id, uid, req).await?))
} }

user_ep! { delete_workspace_support_session_ep(st, uid, headers; Path((workspace_id, session_id)): Path<(Uuid, Uuid)>) -> Json<Value> {
    enforce_rate(&st, "support_write", &uid.to_string(), 60, 60).await?;
    let purged_attachments = support::delete_session(&st, workspace_id, session_id, uid).await?;
    audit_log!(&st, &headers, Some(workspace_id), Some(uid), "support.session.deleted", "support_session", session_id, json!({ "purged_attachments": purged_attachments }));
    Ok(Json(json!({ "ok": true, "purged_attachments": purged_attachments })))
} }

async fn support_widget_loader_js_ep() -> Response {
    support_widget::serve_widget_loader_js()
}

async fn support_widget_frame_js_ep() -> Response {
    support_widget::serve_widget_frame_js()
}

async fn support_widget_frame_html_ep(
    State(st): St,
    resolved_ip: Option<Extension<ResolvedClientIp>>,
    Query(q): Query<SupportWidgetKeyQuery>,
) -> Response {
    let ip = resolved_ip
        .map(|Extension(r)| r.0)
        .unwrap_or_else(|| "unknown".to_string());
    if let Err(err) = enforce_rate(&st, "support_widget_frame", &ip, 120, 60).await {
        return err.into_response();
    }
    support_widget::serve_widget_frame_html(&st, &q.site_key).await
}

async fn public_support_config_preflight_ep(
    State(st): St,
    headers: HeaderMap,
    resolved_ip: Option<Extension<ResolvedClientIp>>,
    Query(q): Query<SupportWidgetKeyQuery>,
) -> Response {
    let ip = resolved_ip
        .map(|Extension(r)| r.0)
        .unwrap_or_else(|| "unknown".to_string());
    if let Err(err) = enforce_rate(&st, "support_preflight", &ip, 240, 60).await {
        return err.into_response();
    }
    let origin = extract_origin_header(&headers);
    let authorized = if origin.is_some()
        && let Ok(Some(cfg)) = support::load_public_site_config(&st, &q.site_key).await
        && cfg.enabled
    {
        cors_origin_for_domains(&st, &cfg.allowed_domains, origin)
    } else {
        None
    };
    with_public_cors(
        StatusCode::NO_CONTENT.into_response(),
        authorized.as_deref(),
    )
}

async fn public_support_sessions_preflight_ep(
    State(st): St,
    headers: HeaderMap,
    resolved_ip: Option<Extension<ResolvedClientIp>>,
) -> Response {
    let ip = resolved_ip
        .map(|Extension(r)| r.0)
        .unwrap_or_else(|| "unknown".to_string());
    if let Err(err) = enforce_rate(&st, "support_preflight", &ip, 240, 60).await {
        return err.into_response();
    }
    let origin = extract_origin_header(&headers);
    let mut authorized = None;
    if let Some((canonical, host)) = origin.and_then(support::parse_strict_origin) {
        let srv_origins = support::server_origins_for_state(&st);
        let is_srv = srv_origins
            .iter()
            .filter_map(|s| support::extract_host_from_origin(s))
            .any(|sh| sh == host);
        if is_srv
            || !st.is_deployed_env()
            || support::any_enabled_workspace_allows_host(&st.db, &host)
                .await
                .unwrap_or(false)
        {
            authorized = Some(canonical);
        }
    }
    with_public_cors(
        StatusCode::NO_CONTENT.into_response(),
        authorized.as_deref(),
    )
}

async fn public_support_session_preflight_ep(
    State(st): St,
    headers: HeaderMap,
    resolved_ip: Option<Extension<ResolvedClientIp>>,
    Path(session_id): Path<Uuid>,
) -> Response {
    let ip = resolved_ip
        .map(|Extension(r)| r.0)
        .unwrap_or_else(|| "unknown".to_string());
    if let Err(err) = enforce_rate(&st, "support_preflight", &ip, 240, 60).await {
        return err.into_response();
    }
    let origin = extract_origin_header(&headers);
    let authorized = if origin.is_some()
        && let Ok(Some(domains)) = support::allowed_domains_for_session(&st.db, session_id).await
    {
        cors_origin_for_domains(&st, &domains, origin)
    } else {
        None
    };
    with_public_cors(
        StatusCode::NO_CONTENT.into_response(),
        authorized.as_deref(),
    )
}

async fn public_support_session_att_preflight_ep(
    State(st): St,
    headers: HeaderMap,
    resolved_ip: Option<Extension<ResolvedClientIp>>,
    Path((session_id, _att_id)): Path<(Uuid, Uuid)>,
) -> Response {
    let ip = resolved_ip
        .map(|Extension(r)| r.0)
        .unwrap_or_else(|| "unknown".to_string());
    if let Err(err) = enforce_rate(&st, "support_preflight", &ip, 240, 60).await {
        return err.into_response();
    }
    let origin = extract_origin_header(&headers);
    // Allow split-domain Web Clients (configured via `is_allowed_cors_origin`) as well as
    // authorized visitor website origins so agent image preview & download preflights succeed.
    let authorized = allowed_app_cors_origin(&st, origin);
    let authorized = if authorized.is_some() {
        authorized
    } else if origin.is_some()
        && let Ok(Some(domains)) = support::allowed_domains_for_session(&st.db, session_id).await
    {
        cors_origin_for_domains(&st, &domains, origin)
    } else {
        None
    };
    with_public_cors(
        StatusCode::NO_CONTENT.into_response(),
        authorized.as_deref(),
    )
}

async fn public_support_widget_config_ep(
    State(st): St,
    headers: HeaderMap,
    resolved_ip: Option<Extension<ResolvedClientIp>>,
    Query(q): Query<SupportWidgetKeyQuery>,
) -> Response {
    let ip = resolved_ip
        .map(|Extension(r)| r.0)
        .unwrap_or_else(|| "unknown".to_string());
    if let Err(err) = enforce_rate(&st, "support_widget_cfg", &ip, 120, 60).await {
        return err.into_response();
    }
    let origin_header = extract_origin_header(&headers);
    let mut origin_or_ref = extract_origin_or_referer(&headers);
    let srv_origins = support::server_origins_for_state(&st);
    let srv_refs: Vec<&str> = srv_origins.iter().map(String::as_str).collect();
    if origin_or_ref.is_none() && is_sec_fetch_same_origin(&headers) {
        origin_or_ref = srv_origins.first().cloned();
    }

    let loaded = support::load_public_site_config(&st, &q.site_key).await;
    let authorized_cors = match &loaded {
        Ok(Some(cfg)) if cfg.enabled && origin_header.is_some() => support::authorized_cors_origin(
            &cfg.allowed_domains,
            origin_header,
            &srv_refs,
            st.is_deployed_env(),
        ),
        _ => None,
    };

    let body = match loaded {
        Ok(Some(cfg))
            if cfg.enabled
                && support::origin_matches_allowed_domains(
                    &cfg.allowed_domains,
                    origin_or_ref.as_deref(),
                    &srv_refs,
                    st.is_deployed_env(),
                ) =>
        {
            cfg.public_dto
        }
        Ok(_) => oarchat_protocol::support::PublicSupportWidgetConfigDto {
            enabled: false,
            brand_name: String::new(),
            greeting: String::new(),
            response_hint: String::new(),
            position: oarchat_protocol::support::SupportWidgetPosition::Right,
            require_prechat: true,
            custom_launcher: false,
            style_preset: "oarchat".to_string(),
            custom_css: String::new(),
            any_agent_online: false,
            agents: Vec::new(),
        },
        Err(err) => return with_public_cors(err.into_response(), authorized_cors.as_deref()),
    };
    let mut resp = Json(body).into_response();
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    with_public_cors(resp, authorized_cors.as_deref())
}

async fn public_create_support_session_ep(
    State(st): St,
    headers: HeaderMap,
    resolved_ip: Option<Extension<ResolvedClientIp>>,
    Json(req): Json<CreateSupportSessionRequest>,
) -> Response {
    let ip = resolved_ip
        .map(|Extension(r)| r.0)
        .unwrap_or_else(|| "unknown".to_string());
    if let Err(err) = enforce_rate(&st, "support_session_create", &ip, 20, 60).await {
        return err.into_response();
    }
    let origin_header = extract_origin_header(&headers);
    let mut origin_or_ref = extract_origin_or_referer(&headers);
    let srv_origins = support::server_origins_for_state(&st);
    if origin_or_ref.is_none() && is_sec_fetch_same_origin(&headers) {
        origin_or_ref = srv_origins.first().cloned();
    }
    let cfg = match support::load_public_site_config(&st, &req.site_key).await {
        Ok(Some(cfg)) => cfg,
        Ok(None) => return with_public_cors(ApiError::NotFound.into_response(), None),
        Err(err) => return with_public_cors(err.into_response(), None),
    };
    let pre_cors = if cfg.enabled && origin_header.is_some() {
        cors_origin_for_domains(&st, &cfg.allowed_domains, origin_header)
    } else {
        None
    };
    match support::create_public_session_with_cfg(&st, cfg, origin_or_ref.as_deref(), req).await {
        Ok((created, domains)) => {
            let auth_origin = if origin_header.is_some() {
                cors_origin_for_domains(&st, &domains, origin_header)
            } else {
                None
            };
            with_public_cors(
                (StatusCode::CREATED, Json(created)).into_response(),
                auth_origin.as_deref(),
            )
        }
        Err(err) => with_public_cors(err.into_response(), pre_cors.as_deref()),
    }
}

async fn public_list_support_messages_ep(
    State(st): St,
    headers: HeaderMap,
    resolved_ip: Option<Extension<ResolvedClientIp>>,
    Path(session_id): Path<Uuid>,
) -> Response {
    let ip = resolved_ip
        .map(|Extension(r)| r.0)
        .unwrap_or_else(|| "unknown".to_string());
    if let Err(err) = enforce_rate(&st, "support_visitor_read", &ip, 120, 60).await {
        return err.into_response();
    }
    let origin_header = extract_origin_header(&headers);
    let mut origin_or_ref = extract_origin_or_referer(&headers);
    let srv_origins = support::server_origins_for_state(&st);
    if origin_or_ref.is_none() && is_sec_fetch_same_origin(&headers) {
        origin_or_ref = srv_origins.first().cloned();
    }
    let pre_cors = if origin_header.is_some()
        && let Ok(Some(domains)) = support::allowed_domains_for_session(&st.db, session_id).await
    {
        cors_origin_for_domains(&st, &domains, origin_header)
    } else {
        None
    };
    let Some(token) = extract_visitor_token(&headers) else {
        return with_public_cors(ApiError::Unauthorized.into_response(), pre_cors.as_deref());
    };
    match support::list_public_messages(&st, session_id, &token, origin_or_ref.as_deref()).await {
        Ok((out, domains)) => {
            let auth_origin = if origin_header.is_some() {
                cors_origin_for_domains(&st, &domains, origin_header)
            } else {
                None
            };
            with_public_cors(Json(out).into_response(), auth_origin.as_deref())
        }
        Err(err) => with_public_cors(err.into_response(), pre_cors.as_deref()),
    }
}

async fn public_send_support_message_ep(
    State(st): St,
    headers: HeaderMap,
    resolved_ip: Option<Extension<ResolvedClientIp>>,
    Path(session_id): Path<Uuid>,
    Json(req): Json<PublicSupportMessageRequest>,
) -> Response {
    let ip = resolved_ip
        .map(|Extension(r)| r.0)
        .unwrap_or_else(|| "unknown".to_string());
    if let Err(err) = enforce_rate(&st, "support_visitor_msg", &ip, 40, 60).await {
        return err.into_response();
    }
    let origin_header = extract_origin_header(&headers);
    let mut origin_or_ref = extract_origin_or_referer(&headers);
    let srv_origins = support::server_origins_for_state(&st);
    if origin_or_ref.is_none() && is_sec_fetch_same_origin(&headers) {
        origin_or_ref = srv_origins.first().cloned();
    }
    let pre_cors = if origin_header.is_some()
        && let Ok(Some(domains)) = support::allowed_domains_for_session(&st.db, session_id).await
    {
        cors_origin_for_domains(&st, &domains, origin_header)
    } else {
        None
    };
    let Some(token) = extract_visitor_token(&headers) else {
        return with_public_cors(ApiError::Unauthorized.into_response(), pre_cors.as_deref());
    };
    match support::send_public_visitor_message(
        &st,
        session_id,
        &token,
        origin_or_ref.as_deref(),
        req,
    )
    .await
    {
        Ok((msg, domains)) => {
            let auth_origin = if origin_header.is_some() {
                cors_origin_for_domains(&st, &domains, origin_header)
            } else {
                None
            };
            with_public_cors(
                (StatusCode::CREATED, Json(msg)).into_response(),
                auth_origin.as_deref(),
            )
        }
        Err(err) => with_public_cors(err.into_response(), pre_cors.as_deref()),
    }
}

#[derive(serde::Deserialize)]
struct SupportAttachmentUploadQuery {
    #[serde(default)]
    file_name: String,
    #[serde(default)]
    content_type: String,
}

async fn upload_workspace_support_attachment_ep(
    State(st): St,
    headers: HeaderMap,
    Path((workspace_id, session_id)): Path<(Uuid, Uuid)>,
    Query(q): Query<SupportAttachmentUploadQuery>,
    body: Body,
) -> ApiResult<Json<SupportAttachmentDto>> {
    // Authenticate, demo-sandbox gate, rate-limit, and authorize BEFORE reading streaming body.
    let uid = require_user(&headers, &st).await?;
    if st.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_upload_disabled",
            "在线演示沙盒已禁用客服附件上传",
        ));
    }
    enforce_rate(&st, "support_upload", &uid.to_string(), 30, 60).await?;
    support::authorize_agent_support_attachment_upload(&st, workspace_id, session_id, uid).await?;

    let file_name = if !q.file_name.trim().is_empty() {
        q.file_name
    } else {
        headers
            .get("x-filename")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string()
    };
    let ct = if !q.content_type.trim().is_empty() {
        q.content_type
    } else {
        headers
            .get(axum::http::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream")
            .to_string()
    };
    let bytes = read_bounded_support_upload_body(body).await?;
    let dto = support::store_support_attachment(
        &st,
        workspace_id,
        session_id,
        "agent",
        Some(uid),
        &file_name,
        &ct,
        &bytes,
    )
    .await?;
    Ok(Json(dto))
}

async fn public_update_support_page_ep(
    State(st): St,
    headers: HeaderMap,
    resolved_ip: Option<Extension<ResolvedClientIp>>,
    Path(session_id): Path<Uuid>,
    Json(req): Json<PublicSupportPageUpdateRequest>,
) -> Response {
    let ip = resolved_ip
        .map(|Extension(r)| r.0)
        .unwrap_or_else(|| "unknown".to_string());
    if let Err(err) = enforce_rate(&st, "support_visitor_page", &ip, 60, 60).await {
        return err.into_response();
    }
    let origin_header = extract_origin_header(&headers);
    let mut origin_or_ref = extract_origin_or_referer(&headers);
    let srv_origins = support::server_origins_for_state(&st);
    if origin_or_ref.is_none() && is_sec_fetch_same_origin(&headers) {
        origin_or_ref = srv_origins.first().cloned();
    }
    let pre_cors = if origin_header.is_some()
        && let Ok(Some(domains)) = support::allowed_domains_for_session(&st.db, session_id).await
    {
        cors_origin_for_domains(&st, &domains, origin_header)
    } else {
        None
    };
    let Some(token) = extract_visitor_token(&headers) else {
        return with_public_cors(ApiError::Unauthorized.into_response(), pre_cors.as_deref());
    };
    match support::update_public_visitor_page(
        &st,
        session_id,
        &token,
        origin_or_ref.as_deref(),
        req,
    )
    .await
    {
        Ok(domains) => {
            let auth_origin = if origin_header.is_some() {
                cors_origin_for_domains(&st, &domains, origin_header)
            } else {
                None
            };
            with_public_cors(
                StatusCode::NO_CONTENT.into_response(),
                auth_origin.as_deref(),
            )
        }
        Err(err) => with_public_cors(err.into_response(), pre_cors.as_deref()),
    }
}

async fn public_upload_support_attachment_ep(
    State(st): St,
    headers: HeaderMap,
    resolved_ip: Option<Extension<ResolvedClientIp>>,
    Path(session_id): Path<Uuid>,
    Query(q): Query<SupportAttachmentUploadQuery>,
    body: Body,
) -> Response {
    let ip = resolved_ip
        .map(|Extension(r)| r.0)
        .unwrap_or_else(|| "unknown".to_string());
    if let Err(err) = enforce_rate(&st, "support_visitor_upload", &ip, 20, 60).await {
        return err.into_response();
    }
    let origin_header = extract_origin_header(&headers);
    let mut origin_or_ref = extract_origin_or_referer(&headers);
    let srv_origins = support::server_origins_for_state(&st);
    if origin_or_ref.is_none() && is_sec_fetch_same_origin(&headers) {
        origin_or_ref = srv_origins.first().cloned();
    }
    let pre_cors = if origin_header.is_some()
        && let Ok(Some(domains)) = support::allowed_domains_for_session(&st.db, session_id).await
    {
        cors_origin_for_domains(&st, &domains, origin_header)
    } else {
        None
    };
    if st.demo_sandbox_mode {
        return with_public_cors(
            ApiError::forbidden(
                "demo_sandbox_upload_disabled",
                "在线演示沙盒已禁用客服附件上传",
            )
            .into_response(),
            pre_cors.as_deref(),
        );
    }
    let Some(token) = extract_visitor_token(&headers) else {
        return with_public_cors(ApiError::Unauthorized.into_response(), pre_cors.as_deref());
    };
    let (workspace_id, domains) = match support::authorize_visitor_support_attachment_upload(
        &st,
        session_id,
        &token,
        origin_or_ref.as_deref(),
    )
    .await
    {
        Ok(v) => v,
        Err(err) => return with_public_cors(err.into_response(), pre_cors.as_deref()),
    };
    let auth_origin = if origin_header.is_some() {
        cors_origin_for_domains(&st, &domains, origin_header)
    } else {
        None
    };
    let file_name = if !q.file_name.trim().is_empty() {
        q.file_name
    } else {
        headers
            .get("x-filename")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string()
    };
    let ct = if !q.content_type.trim().is_empty() {
        q.content_type
    } else {
        headers
            .get(axum::http::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream")
            .to_string()
    };
    let bytes = match read_bounded_support_upload_body(body).await {
        Ok(b) => b,
        Err(err) => return with_public_cors(err.into_response(), auth_origin.as_deref()),
    };
    match support::store_support_attachment(
        &st,
        workspace_id,
        session_id,
        "visitor",
        None,
        &file_name,
        &ct,
        &bytes,
    )
    .await
    {
        Ok(dto) => with_public_cors(
            (StatusCode::CREATED, Json(dto)).into_response(),
            auth_origin.as_deref(),
        ),
        Err(err) => with_public_cors(err.into_response(), auth_origin.as_deref()),
    }
}

async fn download_support_attachment_ep(
    State(st): St,
    headers: HeaderMap,
    resolved_ip: Option<Extension<ResolvedClientIp>>,
    Path((session_id, att_id)): Path<(Uuid, Uuid)>,
) -> Response {
    let ip = resolved_ip
        .map(|Extension(r)| r.0)
        .unwrap_or_else(|| "unknown".to_string());
    if let Err(err) = enforce_rate(&st, "support_download", &ip, 120, 60).await {
        return err.into_response();
    }
    let origin_header = extract_origin_header(&headers);
    let mut origin_or_ref = extract_origin_or_referer(&headers);
    let srv_origins = support::server_origins_for_state(&st);
    if origin_or_ref.is_none() && is_sec_fetch_same_origin(&headers) {
        origin_or_ref = srv_origins.first().cloned();
    }
    let app_cors = allowed_app_cors_origin(&st, origin_header);
    let pre_cors = if app_cors.is_some() {
        app_cors.clone()
    } else if origin_header.is_some()
        && let Ok(Some(domains)) = support::allowed_domains_for_session(&st.db, session_id).await
    {
        cors_origin_for_domains(&st, &domains, origin_header)
    } else {
        None
    };

    // Strict header-only authentication (NEVER accept JWT or visitor_token in URL query strings).
    let visitor_tok = extract_visitor_token(&headers).filter(|s| s.starts_with("oc_vis_"));
    let authed_uid = if visitor_tok.is_none() {
        require_user(&headers, &st).await.ok()
    } else {
        None
    };

    let (dto, bytes, cors_domains) = match support::load_support_attachment(
        &st,
        session_id,
        att_id,
        visitor_tok.as_deref(),
        authed_uid,
        origin_or_ref.as_deref(),
    )
    .await
    {
        Ok(v) => v,
        Err(err) => return with_public_cors(err.into_response(), pre_cors.as_deref()),
    };
    let auth_origin = app_cors
        .or_else(|| {
            cors_domains
                .as_deref()
                .and_then(|d| cors_origin_for_domains(&st, d, origin_header))
        })
        .or(pre_cors);

    let disp_kind = if dto.is_image { "inline" } else { "attachment" };
    let disp_hdr = encode_content_disposition(disp_kind, &dto.file_name)
        .unwrap_or_else(|| HeaderValue::from_static(disp_kind));
    let mut resp = (StatusCode::OK, bytes).into_response();
    if let Ok(v) = HeaderValue::from_str(&dto.content_type) {
        resp.headers_mut()
            .insert(axum::http::header::CONTENT_TYPE, v);
    }
    resp.headers_mut()
        .insert(axum::http::header::CONTENT_DISPOSITION, disp_hdr);
    resp.headers_mut().insert(
        axum::http::header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp.headers_mut().insert(
        axum::http::header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    resp.headers_mut().insert(
        axum::http::header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    with_public_cors(resp, auth_origin.as_deref())
}

static SUPPORT_VISITOR_WS_COUNTS: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<Uuid, usize>>,
> = std::sync::OnceLock::new();

fn support_visitor_ws_count(session_id: Uuid) -> usize {
    let map = SUPPORT_VISITOR_WS_COUNTS
        .get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let guard = map.lock().unwrap_or_else(|e| e.into_inner());
    guard.get(&session_id).copied().unwrap_or(0)
}

fn support_visitor_ws_enter(session_id: Uuid) -> usize {
    let map = SUPPORT_VISITOR_WS_COUNTS
        .get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    let entry = guard.entry(session_id).or_insert(0);
    *entry += 1;
    *entry
}

fn support_visitor_ws_leave(session_id: Uuid) -> usize {
    let map = SUPPORT_VISITOR_WS_COUNTS
        .get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    match guard.get_mut(&session_id) {
        Some(c) if *c > 1 => {
            *c -= 1;
            *c
        }
        _ => {
            guard.remove(&session_id);
            0
        }
    }
}

static SUPPORT_VISITOR_PRESENCE_LOCKS: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<Uuid, std::sync::Weak<tokio::sync::Mutex<()>>>>,
> = std::sync::OnceLock::new();

fn support_visitor_presence_lock(session_id: Uuid) -> Arc<tokio::sync::Mutex<()>> {
    let map = SUPPORT_VISITOR_PRESENCE_LOCKS
        .get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = guard.get(&session_id).and_then(std::sync::Weak::upgrade) {
        return existing;
    }
    if guard.len() > 256 {
        guard.retain(|_, w| w.strong_count() > 0);
    }
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    guard.insert(session_id, Arc::downgrade(&lock));
    lock
}

/// Serializes online/offline DB writes & broadcasts per `session_id` and re-checks the
/// authoritative connection count after awaiting so rapid reconnects never leave `visitor_online = false`.
async fn sync_support_visitor_presence(state: &AppState, session_id: Uuid) {
    let lock = support_visitor_presence_lock(session_id);
    let _guard = lock.lock().await;
    let first_online = support_visitor_ws_count(session_id) > 0;
    if let Err(err) =
        support::set_visitor_online_and_broadcast(state, session_id, first_online).await
    {
        tracing::warn!(%session_id, online = first_online, ?err, "failed to sync support visitor presence");
        return;
    }
    let after_online = support_visitor_ws_count(session_id) > 0;
    if after_online != first_online
        && let Err(err) =
            support::set_visitor_online_and_broadcast(state, session_id, after_online).await
    {
        tracing::warn!(%session_id, online = after_online, ?err, "failed to reconcile support visitor presence");
    }
}

/// RAII guard guaranteeing `SUPPORT_VISITOR_WS_COUNTS` is decremented exactly once on exit,
/// cancellation, or panic, and that offline DB sync is never lost if cancelled mid-`finish()`.
struct SupportVisitorWsGuard {
    state: AppState,
    session_id: Uuid,
    left_count: bool,
    synced: bool,
}

impl SupportVisitorWsGuard {
    fn enter(state: AppState, session_id: Uuid) -> (Self, usize) {
        let count = support_visitor_ws_enter(session_id);
        (
            Self {
                state,
                session_id,
                left_count: false,
                synced: false,
            },
            count,
        )
    }

    async fn finish(mut self) {
        if !self.left_count {
            self.left_count = true;
            if support_visitor_ws_leave(self.session_id) > 0 {
                self.synced = true;
                return;
            }
        }
        // Keep `self.synced == false` across `.await` so cancellation mid-write still schedules
        // offline reconciliation in `Drop` without double-decrementing `SUPPORT_VISITOR_WS_COUNTS`.
        sync_support_visitor_presence(&self.state, self.session_id).await;
        self.synced = true;
    }
}

impl Drop for SupportVisitorWsGuard {
    fn drop(&mut self) {
        if !self.left_count {
            self.left_count = true;
            if support_visitor_ws_leave(self.session_id) > 0 {
                self.synced = true;
                return;
            }
        }
        if !self.synced {
            self.synced = true;
            let st = self.state.clone();
            let sid = self.session_id;
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    sync_support_visitor_presence(&st, sid).await;
                });
            }
        }
    }
}

enum VisitorWsCheck {
    Valid,
    TokenRotated,
    Disabled,
    IpBlocked,
}

async fn check_support_visitor_ws_valid(
    state: &AppState,
    workspace_id: Uuid,
    session_id: Uuid,
    token_hash: &str,
    socket_ip: Option<&str>,
) -> VisitorWsCheck {
    if socket_ip.is_some_and(|ip| check_ip_blacklist(state, ip).is_err()) {
        return VisitorWsCheck::IpBlocked;
    }
    let (enabled, ws_active, token_match): (bool, bool, bool) = match sqlx::query_as(
        "SELECT c.enabled, (w.suspended_at IS NULL) AS ws_active,
                (s.visitor_token_hash = $3) AS token_match
         FROM support_sessions s
         JOIN workspace_support_configs c ON c.workspace_id = s.workspace_id
         JOIN workspaces w ON w.id = s.workspace_id
         WHERE s.id = $1 AND s.workspace_id = $2",
    )
    .bind(session_id)
    .bind(workspace_id)
    .bind(token_hash)
    .fetch_optional(&state.db)
    .await
    {
        Ok(Some(r)) => r,
        Ok(None) => return VisitorWsCheck::Disabled,
        Err(err) => {
            tracing::warn!(%session_id, ?err, "visitor ws periodic DB check failed");
            return VisitorWsCheck::Valid;
        }
    };
    if !ws_active || !enabled {
        VisitorWsCheck::Disabled
    } else if !token_match {
        VisitorWsCheck::TokenRotated
    } else {
        VisitorWsCheck::Valid
    }
}

async fn public_support_ws_ep(
    State(st): St,
    headers: HeaderMap,
    resolved_ip: Option<Extension<ResolvedClientIp>>,
    Query(q): Query<SupportVisitorWsQuery>,
    ws: WebSocketUpgrade,
) -> ApiResult<Response> {
    if q.token.as_deref().is_some_and(|v| !v.trim().is_empty()) {
        return Err(ApiError::unauthorized(
            "ws_query_token_forbidden",
            "不再支持通过 URL 查询参数传递客服 WebSocket 凭证，请改用 Sec-WebSocket-Protocol 子协议或 Authorization 请求头",
        ));
    }
    let ip = resolved_ip
        .map(|Extension(r)| r.0)
        .or_else(|| audit::client_ip(&headers))
        .unwrap_or_else(|| "unknown".to_string());
    enforce_rate(&st, "support_visitor_ws", &ip, 30, 60).await?;

    let mut used_subprotocol = false;
    let sub_tok = headers
        .get_all("sec-websocket-protocol")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find_map(|raw| {
            raw.split(',')
                .map(str::trim)
                .find_map(|item| item.strip_prefix("oarchat-vis."))
                .filter(|t| !t.is_empty())
                .map(str::to_string)
        });
    let token = extract_visitor_token(&headers)
        .or_else(|| {
            used_subprotocol = sub_tok.is_some();
            sub_tok
        })
        .filter(|v| !v.is_empty())
        .ok_or(ApiError::Unauthorized)?;

    let vis = support::authenticate_visitor_session(&st.db, q.session_id, &token).await?;
    let origin_or_ref = extract_origin_or_referer(&headers);
    support::assert_public_origin_allowed(&st, &vis.allowed_domains, origin_or_ref.as_deref())?;

    let workspace_id = vis.workspace_id;
    let token_hash = vis.token_hash;
    let session_id = q.session_id;
    let state_clone = st.clone();
    let socket_ip = (ip != "unknown").then_some(ip);
    let mut upgraded = ws.max_message_size(32 * 1024).max_frame_size(16 * 1024);
    if used_subprotocol {
        upgraded = upgraded.protocols(["oarchat-support.v1"]);
    }
    Ok(upgraded.on_upgrade(move |socket| async move {
        handle_support_visitor_ws(
            socket,
            state_clone,
            workspace_id,
            session_id,
            token_hash,
            socket_ip,
        )
        .await;
    }))
}

async fn handle_support_visitor_ws(
    socket: WebSocket,
    state: AppState,
    workspace_id: Uuid,
    session_id: Uuid,
    token_hash: String,
    socket_ip: Option<String>,
) {
    let _ws_guard = state.metrics.ws_connection();

    // Subscribe BEFORE running the post-subscribe DB validation so no rotation/disable/ban
    // event occurring during handshake can slip past undetected, and DO NOT increment
    // `SUPPORT_VISITOR_WS_COUNTS` until the session validates cleanly.
    let mut rx = state.hub.subscribe();
    let mut shutdown_rx = state.shutdown.clone();
    let (mut sender, mut receiver) = socket.split();

    match check_support_visitor_ws_valid(
        &state,
        workspace_id,
        session_id,
        &token_hash,
        socket_ip.as_deref(),
    )
    .await
    {
        VisitorWsCheck::Valid => {}
        VisitorWsCheck::TokenRotated => {
            let _ = sender
                .send(Message::Text(
                    json!({ "event": "session_rotated" }).to_string().into(),
                ))
                .await;
            let _ = sender
                .send(Message::Close(Some(axum::extract::ws::CloseFrame {
                    code: 4401,
                    reason: "session_rotated".into(),
                })))
                .await;
            return;
        }
        VisitorWsCheck::Disabled => {
            let _ = sender
                .send(Message::Text(
                    json!({ "event": "support_disabled" }).to_string().into(),
                ))
                .await;
            let _ = sender
                .send(Message::Close(Some(axum::extract::ws::CloseFrame {
                    code: 4403,
                    reason: "support_disabled".into(),
                })))
                .await;
            return;
        }
        VisitorWsCheck::IpBlocked => {
            let _ = sender
                .send(Message::Close(Some(axum::extract::ws::CloseFrame {
                    code: 4403,
                    reason: "ip_blocked".into(),
                })))
                .await;
            return;
        }
    }

    let (presence_guard, active_tabs) = SupportVisitorWsGuard::enter(state.clone(), session_id);
    if active_tabs == 1 {
        sync_support_visitor_presence(&state, session_id).await;
    }

    let mut ping_iv = tokio::time::interval(Duration::from_secs(25));
    ping_iv.tick().await;
    let mut last_activity = tokio::time::Instant::now();
    let sid_str = session_id.to_string();
    let ws_str = workspace_id.to_string();

    loop {
        tokio::select! {
            () = crate::state::wait_for_shutdown(&mut shutdown_rx) => {
                let _ = sender
                    .send(Message::Close(Some(axum::extract::ws::CloseFrame {
                        code: 1001,
                        reason: "server_shutdown".into(),
                    })))
                    .await;
                break;
            }
            ev = rx.recv() => match ev {
                Ok(val) => {
                    let ev_type = val.get("type").and_then(Value::as_str);
                    if ev_type == Some("server.resync") {
                        match check_support_visitor_ws_valid(
                            &state,
                            workspace_id,
                            session_id,
                            &token_hash,
                            socket_ip.as_deref(),
                        )
                        .await
                        {
                            VisitorWsCheck::Valid => {
                                let _ = sender
                                    .send(Message::Close(Some(axum::extract::ws::CloseFrame {
                                        code: 1013,
                                        reason: "resync_required".into(),
                                    })))
                                    .await;
                                break;
                            }
                            VisitorWsCheck::TokenRotated => {
                                let _ = sender
                                    .send(Message::Text(
                                        json!({ "event": "session_rotated" }).to_string().into(),
                                    ))
                                    .await;
                                let _ = sender
                                    .send(Message::Close(Some(axum::extract::ws::CloseFrame {
                                        code: 4401,
                                        reason: "session_rotated".into(),
                                    })))
                                    .await;
                                break;
                            }
                            VisitorWsCheck::Disabled => {
                                let _ = sender
                                    .send(Message::Text(
                                        json!({ "event": "support_disabled" }).to_string().into(),
                                    ))
                                    .await;
                                let _ = sender
                                    .send(Message::Close(Some(axum::extract::ws::CloseFrame {
                                        code: 4403,
                                        reason: "support_disabled".into(),
                                    })))
                                    .await;
                                break;
                            }
                            VisitorWsCheck::IpBlocked => {
                                let _ = sender
                                    .send(Message::Close(Some(axum::extract::ws::CloseFrame {
                                        code: 4403,
                                        reason: "ip_blocked".into(),
                                    })))
                                    .await;
                                break;
                            }
                        }
                    }
                    if ev_type == Some("ip.blacklist_updated")
                        && socket_ip.as_deref().is_some_and(|ip| check_ip_blacklist(&state, ip).is_err())
                    {
                        let _ = sender
                            .send(Message::Close(Some(axum::extract::ws::CloseFrame {
                                code: 4403,
                                reason: "ip_blocked".into(),
                            })))
                            .await;
                        break;
                    }
                    if ev_type == Some("support.visitor_token_rotated")
                        && val.get("session_id").and_then(Value::as_str) == Some(sid_str.as_str())
                        && val.get("new_token_hash").and_then(Value::as_str) != Some(token_hash.as_str())
                    {
                        let _ = sender
                            .send(Message::Text(
                                json!({ "event": "session_rotated" }).to_string().into(),
                            ))
                            .await;
                        let _ = sender
                            .send(Message::Close(Some(axum::extract::ws::CloseFrame {
                                code: 4401,
                                reason: "session_rotated".into(),
                            })))
                            .await;
                        break;
                    }
                    if ev_type == Some("support.config_updated")
                        && val.get("workspace_id").and_then(Value::as_str) == Some(ws_str.as_str())
                        && val.get("enabled").and_then(Value::as_bool) == Some(false)
                    {
                        let _ = sender
                            .send(Message::Text(
                                json!({ "event": "support_disabled" }).to_string().into(),
                            ))
                            .await;
                        let _ = sender
                            .send(Message::Close(Some(axum::extract::ws::CloseFrame {
                                code: 4403,
                                reason: "support_disabled".into(),
                            })))
                            .await;
                        break;
                    }
                    let is_vis_msg = ev_type == Some("support.visitor_message");
                    let same_session = val.get("session_id").and_then(Value::as_str) == Some(sid_str.as_str());
                    let is_internal = val
                        .get("message")
                        .and_then(|m| m.get("is_internal"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    if is_vis_msg
                        && same_session
                        && !is_internal
                        && sender
                            .send(Message::Text(val.to_string().into()))
                            .await
                            .is_err()
                    {
                        break;
                    }
                }
                // On broadcast lag, disconnect cleanly so the visitor widget reconnects & fetches missed history.
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    let _ = sender
                        .send(Message::Close(Some(axum::extract::ws::CloseFrame {
                            code: 1013,
                            reason: "resync_required".into(),
                        })))
                        .await;
                    break;
                }
                Err(_) => break,
            },
            incoming = receiver.next() => match incoming {
                Some(Ok(Message::Ping(p))) => {
                    last_activity = tokio::time::Instant::now();
                    if sender.send(Message::Pong(p)).await.is_err() { break; }
                }
                Some(Ok(Message::Pong(_))) | Some(Ok(Message::Text(_))) | Some(Ok(Message::Binary(_))) => {
                    last_activity = tokio::time::Instant::now();
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
            },
            _ = ping_iv.tick() => {
                if last_activity.elapsed() > Duration::from_secs(75) {
                    let _ = sender
                        .send(Message::Close(Some(axum::extract::ws::CloseFrame {
                            code: 1001,
                            reason: "idle_timeout".into(),
                        })))
                        .await;
                    break;
                }
                match check_support_visitor_ws_valid(
                    &state,
                    workspace_id,
                    session_id,
                    &token_hash,
                    socket_ip.as_deref(),
                )
                .await
                {
                    VisitorWsCheck::Valid => {}
                    VisitorWsCheck::TokenRotated => {
                        let _ = sender
                            .send(Message::Text(
                                json!({ "event": "session_rotated" }).to_string().into(),
                            ))
                            .await;
                        let _ = sender
                            .send(Message::Close(Some(axum::extract::ws::CloseFrame {
                                code: 4401,
                                reason: "session_rotated".into(),
                            })))
                            .await;
                        break;
                    }
                    VisitorWsCheck::Disabled => {
                        let _ = sender
                            .send(Message::Text(
                                json!({ "event": "support_disabled" }).to_string().into(),
                            ))
                            .await;
                        let _ = sender
                            .send(Message::Close(Some(axum::extract::ws::CloseFrame {
                                code: 4403,
                                reason: "support_disabled".into(),
                            })))
                            .await;
                        break;
                    }
                    VisitorWsCheck::IpBlocked => {
                        let _ = sender
                            .send(Message::Close(Some(axum::extract::ws::CloseFrame {
                                code: 4403,
                                reason: "ip_blocked".into(),
                            })))
                            .await;
                        break;
                    }
                }
                if sender.send(Message::Ping(Bytes::new())).await.is_err() {
                    break;
                }
            }
        }
    }

    presence_guard.finish().await;
}

// ── V1.0–V1.2 Integrations & Automation Handlers ─────────────────────────────

#[derive(Debug, serde::Deserialize)]
struct ScheduledMessagesListQuery {
    channel_id: Option<Uuid>,
}

async fn require_workspace_admin(
    pool: &sqlx::PgPool,
    workspace_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<()> {
    let role = db::workspace_role(pool, workspace_id, actor_id).await?;
    if !matches!(role.as_deref(), Some("owner" | "admin")) {
        return Err(ApiError::Forbidden);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn publish_ephemeral_event(
    state: &AppState,
    channel_id: Uuid,
    parent_id: Option<Uuid>,
    target_user_id: Uuid,
    sender_name: &str,
    icon_emoji: Option<&str>,
    text: &str,
    card: Option<&StructuredCardDto>,
) {
    let client_card = card.map(slash_commands::sanitize_card_for_client);
    publish_event(
        state,
        json!({
            "type": "message.ephemeral",
            "id": Uuid::new_v4(),
            "channel_id": channel_id,
            "parent_id": parent_id,
            "target_user_id": target_user_id,
            "sender_name": sender_name,
            "icon_emoji": icon_emoji,
            "text": text,
            "card": client_card,
            "created_at": Utc::now(),
        }),
    )
    .await;
}

/// Resolves an active workspace member ID for server-side Bot/Email file uploads so creator
/// deactivation never breaks ongoing workspace bots or inbound email attachments.
async fn resolve_active_workspace_uploader(
    pool: &sqlx::PgPool,
    workspace_id: Uuid,
    preferred_user_id: Uuid,
) -> ApiResult<Uuid> {
    sqlx::query_scalar(
        "SELECT m.user_id
         FROM memberships m
         JOIN users u ON u.id = m.user_id
         WHERE m.workspace_id = $1
           AND m.deactivated_at IS NULL
           AND u.deactivated_at IS NULL
         ORDER BY (m.user_id = $2) DESC,
                  CASE m.role WHEN 'owner' THEN 0 WHEN 'admin' THEN 1 ELSE 2 END ASC,
                  m.joined_at ASC
         LIMIT 1",
    )
    .bind(workspace_id)
    .bind(preferred_user_id)
    .fetch_optional(pool)
    .await?
    .ok_or(ApiError::Forbidden)
}

#[allow(clippy::too_many_arguments)]
async fn store_server_side_file_bytes(
    state: &AppState,
    headers: &HeaderMap,
    workspace_id: Uuid,
    uploader_id: Uuid,
    uploaded_by_bot_id: Option<Uuid>,
    filename: &str,
    mime: &str,
    bytes: &[u8],
) -> ApiResult<AttachmentRequest> {
    let uploader_id =
        resolve_active_workspace_uploader(&state.db, workspace_id, uploader_id).await?;
    let snap = state.runtime.load();
    let global_max = snap.storage.max_file_size_mb * 1024 * 1024;
    let max_avatar = snap.storage.max_avatar_size_mb.clamp(1, 20) * 1024 * 1024;
    let size = i64::try_from(bytes.len()).unwrap_or(i64::MAX);
    files::validate_file_with_policy(
        filename,
        mime,
        size,
        global_max,
        &snap.storage.blocked_extensions,
    )?;
    let norm_mime = files::normalize_mime(mime, filename)?;
    let checksum = files::checksum_hex(bytes);
    let loc = state.upload_storage_location_for_request(headers);
    let file = files::create_integration_file_with_quota(
        &state.db,
        workspace_id,
        uploader_id,
        filename,
        &norm_mime,
        size,
        &checksum,
        &snap.plans,
        global_max,
        max_avatar,
        snap.billing.extra_storage_pack_gb,
        &snap.storage.blocked_extensions,
        snap.storage.presign_ttl_minutes,
        &loc,
        files::FILE_PURPOSE_ATTACHMENT,
        uploaded_by_bot_id,
    )
    .await?;
    let claimed = files::claim_upload(&state.db, file.id, uploader_id).await?;
    let lease = claimed.upload_lease.ok_or_else(|| {
        internal_err(anyhow::anyhow!("bot/email file upload claim missing lease"))
    })?;
    let storage = state
        .resolve_storage_for_location(&claimed.storage_location)
        .await?;
    if let Err(err) = storage
        .put_bytes(&claimed.object_key, Bytes::copy_from_slice(bytes))
        .await
    {
        let _ = files::release_upload(&state.db, file.id, lease).await;
        return Err(ApiError::Internal(err));
    }
    let image_meta =
        if files::is_raster_thumbnail_mime(&norm_mime) && bytes.len() <= 8 * 1024 * 1024 {
            files::probe_raster_image_dimensions(bytes)
        } else {
            None
        };
    let mut finish_plans = snap.plans.clone();
    finish_plans.self_hosted_unrestricted =
        snap.plans.is_self_hosted_unrestricted(snap.billing.enabled);
    if let Err(err) = files::finish_upload_with_image_meta_and_quota(
        &state.db,
        file.id,
        uploader_id,
        lease,
        size,
        &checksum,
        image_meta.as_ref(),
        Some(&finish_plans),
        global_max,
        snap.billing.extra_storage_pack_gb,
    )
    .await
    {
        if err.code() == "storage_quota_exceeded" {
            files::spawn_deleted_storage_object_flush(state.clone());
        }
        return Err(err);
    }
    Ok(AttachmentRequest {
        file_id: file.id,
        name: file.name,
        mime: norm_mime,
        size,
    })
}

async fn cleanup_orphan_server_side_files(state: &AppState, workspace_id: Uuid, file_ids: &[Uuid]) {
    if file_ids.is_empty() {
        return;
    }
    if let Ok(mut tx) = state.db.begin().await
        && let Ok(reclaimed) = files::reclaim_unreferenced_attachment_files_in_tx(
            &mut tx,
            Some(workspace_id),
            file_ids,
        )
        .await
        && tx.commit().await.is_ok()
        && reclaimed > 0
    {
        files::spawn_deleted_storage_object_flush(state.clone());
    }
}

user_ep! { test_channel_webhook(st, actor_id, headers; Path(webhook_id): Path<Uuid>) -> Json<TestWebhookResponse> {
    enforce_rate(&st, "webhook_test", &actor_id.to_string(), 15, 60).await?;
    let hook = webhooks::resolve_by_id_for_test(&st.db, webhook_id).await?;
    let brief = db::channel_brief(&st.db, hook.channel_id).await?;
    ensure_channel_manager(&st.db, &brief, actor_id).await?;
    let snap = st.runtime.load();
    let sample = json!({
        "username": hook.name,
        "icon_emoji": ":white_check_mark:",
        "text": format!("Webhook「{}」连接测试成功，Slack 兼容负载与结构化卡片已就绪。", hook.name),
        "card": {
            "template": "status_alert",
            "tone": "success",
            "title": format!("Webhook 测试 · {}", hook.name),
            "status_items": [
                { "label": "状态", "value": "已连接", "tone": "green" },
                { "label": "协议", "value": "Slack Incoming Webhook 兼容", "tone": "green" }
            ],
            "footer": "来自 OarChat 频道集成测试"
        }
    });
    let content = webhooks::normalize_slack_webhook_payload_with_flags(&sample, &hook.name, true)?;
    let outcome = messages::create_webhook_message_for_webhook_detailed(
        &st.db,
        hook.id,
        hook.channel_id,
        hook.created_by,
        Uuid::new_v4(),
        content,
        &snap.plans,
    )
    .await?;
    webhooks::touch_last_used(&st.db, hook.id).await?;
    if outcome.created {
        publish_message(
            &st,
            &outcome.message,
            &outcome.direct_mentions,
            outcome.parent_reply_count,
            Some(hook.workspace_id),
            "",
            &[],
            &[],
        )
        .await;
        audit_log!(&st, &headers, Some(hook.workspace_id), Some(actor_id), "webhook.tested", "webhook", hook.id, json!({ "channel_id": hook.channel_id, "message_id": outcome.message.id }));
    }
    Ok(Json(TestWebhookResponse {
        ok: true,
        message_id: outcome.message.id,
        seq: outcome.message.seq,
    }))
} }

user_ep! { list_workspace_bots(st, actor_id; Path(ws_id): Path<Uuid>) -> Json<Vec<WorkspaceBotDto>> {
    require_workspace_admin(&st.db, ws_id, actor_id).await?;
    Ok(Json(bots::list_workspace_bots(&st.db, ws_id).await?))
} }

user_ep! { create_workspace_bot(st, actor_id, headers; Path(ws_id): Path<Uuid>, Json(body): Json<CreateWorkspaceBotRequest>) -> (StatusCode, Json<CreatedWorkspaceBotDto>) {
    enforce_rate(&st, "bot_create", &actor_id.to_string(), 20, 3600).await?;
    require_workspace_admin(&st.db, ws_id, actor_id).await?;
    let max_avatar = st.runtime.load().storage.max_avatar_size_mb.clamp(1, 20) * 1024 * 1024;
    let created = bots::create_workspace_bot(&st.db, ws_id, actor_id, &body, &st.config_crypto, max_avatar).await?;
    audit_log!(&st, &headers, Some(ws_id), Some(actor_id), "bot.created", "bot", created.bot.id, json!({ "name": created.bot.name, "scopes": created.bot.scopes, "channel_count": created.bot.channel_ids.len() }));
    Ok((StatusCode::CREATED, Json(created)))
} }

user_ep! { update_workspace_bot(st, actor_id, headers; Path((ws_id, bot_id)): Path<(Uuid, Uuid)>, Json(body): Json<UpdateWorkspaceBotRequest>) -> Json<WorkspaceBotDto> {
    require_workspace_admin(&st.db, ws_id, actor_id).await?;
    let max_avatar = st.runtime.load().storage.max_avatar_size_mb.clamp(1, 20) * 1024 * 1024;
    let updated = bots::update_workspace_bot(&st.db, ws_id, actor_id, bot_id, &body, max_avatar).await?;
    audit_log!(&st, &headers, Some(ws_id), Some(actor_id), "bot.updated", "bot", bot_id, json!({ "enabled": updated.enabled, "channel_count": updated.channel_ids.len() }));
    Ok(Json(updated))
} }

user_ep! { rotate_workspace_bot_token(st, actor_id, headers; Path((ws_id, bot_id)): Path<(Uuid, Uuid)>) -> Json<CreatedWorkspaceBotDto> {
    enforce_rate(&st, "bot_rotate", &actor_id.to_string(), 20, 3600).await?;
    require_workspace_admin(&st.db, ws_id, actor_id).await?;
    let rotated = bots::rotate_bot_token(&st.db, ws_id, bot_id, &st.config_crypto).await?;
    audit_log!(&st, &headers, Some(ws_id), Some(actor_id), "bot.token_rotated", "bot", bot_id, json!({ "token_prefix": rotated.bot.token_prefix }));
    Ok(Json(rotated))
} }

user_ep! { revoke_workspace_bot(st, actor_id, headers; Path((ws_id, bot_id)): Path<(Uuid, Uuid)>) -> Json<Value> {
    require_workspace_admin(&st.db, ws_id, actor_id).await?;
    bots::revoke_workspace_bot(&st.db, ws_id, bot_id).await?;
    audit_log!(&st, &headers, Some(ws_id), Some(actor_id), "bot.revoked", "bot", bot_id, json!({}));
    ok_json()
} }

raw_ep! { bot_post_message(state, headers; Json(body): Json<BotPostMessageRequest>) -> (StatusCode, Json<BotMessageResponse>) {
    let raw_tok = bearer_token(&headers)
        .ok_or_else(|| ApiError::unauthorized("invalid_bot_token", "缺少 Bot Bearer Token"))?;
    let bot = bots::authenticate_bot_bearer(&state.db, &raw_tok).await?;
    enforce_rate(&state, "bot_api", &bot.id.to_string(), 120, 60).await?;
    if !bot.allows_channel(body.channel_id) {
        return Err(ApiError::forbidden("bot_channel_forbidden", "该 Bot 未获授权向目标频道发送消息"));
    }
    if body
        .card
        .as_ref()
        .is_some_and(oarchat_protocol::StructuredCardDto::requires_cards_action_scope)
        && !bot.has_scope("cards:action")
    {
        return Err(ApiError::forbidden("bot_scope_required", "该 Bot 缺少 cards:action 权限"));
    }
    if let Some(ref card) = body.card
        && let Some(cb) = card.callback_url.as_deref().filter(|s| !s.trim().is_empty())
    {
        slash_commands::validate_callback_url(cb, !state.is_deployed_env())?;
    }
    let snap = state.runtime.load();
    let allow_http_local = !state.is_deployed_env();
    if let Some(target_uid) = body.ephemeral_user_id {
        if !bot.has_scope("ephemeral:write") {
            return Err(ApiError::forbidden("bot_scope_required", "该 Bot 缺少 ephemeral:write 权限"));
        }
        billing::ensure_workspace_writable(&state.db, bot.workspace_id).await?;
        if !db::is_channel_member(&state.db, body.channel_id, target_uid).await? {
            return Err(ApiError::forbidden(
                "ephemeral_target_not_member",
                "临时消息目标用户不是该频道成员",
            ));
        }
        let trimmed_text = body.text.trim();
        let max_chars = snap.messaging.max_message_chars.clamp(1, 100_000);
        if trimmed_text.is_empty() && body.card.is_none() {
            return Err(bad_req("message_empty", "消息不能为空"));
        }
        if trimmed_text.chars().count() > max_chars {
            return Err(bad_req("message_too_long", "消息长度超过上限"));
        }
        if let Some(pid) = body.parent_id {
            messages::ensure_accessible_thread_root(&state.db, body.channel_id, pid, target_uid)
                .await?;
        }
        if let Some(ref card) = body.card {
            card.validate_with_local_http(allow_http_local)
                .map_err(|(code, msg)| bad_req(code, msg))?;
        }
        let eph_id = Uuid::new_v4();
        let client_card = body.card.as_ref().map(slash_commands::sanitize_card_for_client);
        publish_event(
            &state,
            json!({
                "type": "message.ephemeral",
                "id": eph_id,
                "channel_id": body.channel_id,
                "parent_id": body.parent_id,
                "target_user_id": target_uid,
                "sender_name": &bot.name,
                "icon_emoji": bot.icon_emoji.as_deref(),
                "text": trimmed_text,
                "card": client_card,
                "created_at": Utc::now(),
            }),
        )
        .await;
        bots::touch_bot_last_used(&state.db, bot.id).await;
        return Ok((StatusCode::OK, Json(BotMessageResponse { ok: true, message: None, ephemeral: true, ephemeral_id: Some(eph_id) })));
    }
    if !bot.has_scope("messages:write") {
        return Err(ApiError::forbidden("bot_scope_required", "该 Bot 缺少 messages:write 权限"));
    }
    let mut attachments: Vec<AttachmentRequest> = Vec::new();
    if !body.attachment_file_ids.is_empty() {
        let max_att = snap.messaging.max_attachments_per_msg.clamp(1, 10);
        if body.attachment_file_ids.len() > max_att {
            return Err(bad_req("attachment_limit", format!("单条消息最多附加 {max_att} 个文件")));
        }
        let mut seen = std::collections::HashSet::new();
        let unique_ids: Vec<Uuid> = body
            .attachment_file_ids
            .iter()
            .copied()
            .filter(|id| seen.insert(*id))
            .collect();
        let rows: Vec<(Uuid, String, String, i64)> = sqlx::query_as(
            "SELECT f.id, f.name, f.mime, f.size
             FROM files f
             WHERE f.workspace_id = $1
               AND f.id = ANY($2)
               AND f.uploaded_at IS NOT NULL
               AND f.purpose = 'attachment'
               AND (
                   f.uploaded_by_bot_id = $3
                   OR EXISTS (
                       SELECT 1
                       FROM messages m
                       WHERE m.channel_id = ANY($4::uuid[])
                         AND m.deleted_at IS NULL
                         AND ($5::bool OR COALESCE((m.body ->> 'internal_only')::boolean, false) = false)
                         AND m.body ->> 'only_visible_to_user_id' IS NULL
                         AND (m.parent_id IS NULL OR EXISTS (
                             SELECT 1 FROM messages pm
                             WHERE pm.id = m.parent_id
                               AND pm.deleted_at IS NULL
                               AND ($5::bool OR COALESCE((pm.body ->> 'internal_only')::boolean, false) = false)
                               AND pm.body ->> 'only_visible_to_user_id' IS NULL
                         ))
                         AND (m.body -> 'attachments')
                             @> jsonb_build_array(jsonb_build_object('file_id', f.id::text))
                   )
               )",
        )
        .bind(bot.workspace_id)
        .bind(&unique_ids)
        .bind(bot.id)
        .bind(&bot.channel_ids)
        .bind(body.internal_only)
        .fetch_all(&state.db)
        .await?;
        let by_id: std::collections::HashMap<Uuid, AttachmentRequest> = rows
            .into_iter()
            .map(|(id, name, mime, size)| {
                (
                    id,
                    AttachmentRequest {
                        file_id: id,
                        name,
                        mime,
                        size,
                    },
                )
            })
            .collect();
        for fid in &unique_ids {
            let Some(att) = by_id.get(fid) else {
                return Err(bad_req(
                    "attachment_missing",
                    "部分附件不存在、尚未上传完成或不属于当前工作区",
                ));
            };
            attachments.push(att.clone());
        }
    }
    let mut content = crate::models::normalize_body_full_with_limits_and_card(
        &body.text,
        &attachments,
        None,
        body.card.is_some(),
        snap.messaging.max_message_chars,
        snap.messaging.max_attachments_per_msg,
    )?;
    if let Some(ref card) = body.card {
        crate::models::attach_structured_card_with_opts(&mut content, card, !state.is_deployed_env())?;
        if card.requires_cards_action_scope() {
            content["_card_signing_source"] = json!({
                "kind": "bot",
                "bot_id": bot.id,
            });
        }
    }
    crate::models::attach_internal_only(&mut content, body.internal_only);
    content["sender_name"] = Value::String(bot.name.chars().take(50).collect());
    content["bot_id"] = Value::String(bot.id.to_string());
    if let Some(emoji) = bot.icon_emoji.as_deref().and_then(|e| bots::normalize_bot_emoji(Some(e))) {
        content["icon_emoji"] = Value::String(emoji);
    }
    if let Some(av_fid) = bot.avatar_file_id {
        content["avatar_file_id"] = Value::String(av_fid.to_string());
    }
    let outcome = messages::create_integration_message_detailed(
        &state.db,
        body.channel_id,
        bot.created_by,
        body.parent_id,
        Uuid::new_v4(),
        content,
        true,
    )
    .await?;
    bots::touch_bot_last_used(&state.db, bot.id).await;
    if outcome.created {
        publish_message(
            &state,
            &outcome.message,
            &outcome.direct_mentions,
            outcome.parent_reply_count,
            outcome.workspace_id,
            &outcome.channel_kind,
            &[],
            &outcome.suppressed_user_ids,
        )
        .await;
    }
    Ok((StatusCode::CREATED, Json(BotMessageResponse { ok: true, message: Some(outcome.message), ephemeral: false, ephemeral_id: None })))
} }

raw_ep! { bot_patch_message(state, headers; Path(message_id): Path<Uuid>, Json(body): Json<BotPatchMessageRequest>) -> Json<BotMessageResponse> {
    let raw_tok = bearer_token(&headers)
        .ok_or_else(|| ApiError::unauthorized("invalid_bot_token", "缺少 Bot Bearer Token"))?;
    let bot = bots::authenticate_bot_bearer(&state.db, &raw_tok).await?;
    if !bot.has_scope("messages:write") {
        return Err(ApiError::forbidden("bot_scope_required", "该 Bot 缺少 messages:write 权限"));
    }
    if body
        .card
        .as_ref()
        .is_some_and(oarchat_protocol::StructuredCardDto::requires_cards_action_scope)
        && !bot.has_scope("cards:action")
    {
        return Err(ApiError::forbidden("bot_scope_required", "该 Bot 缺少 cards:action 权限"));
    }
    enforce_rate(&state, "bot_api", &bot.id.to_string(), 120, 60).await?;
    if let Some(ref card) = body.card
        && let Some(cb) = card.callback_url.as_deref().filter(|s| !s.trim().is_empty())
    {
        slash_commands::validate_callback_url(cb, !state.is_deployed_env())?;
    }
    let snap = state.runtime.load();
    let (updated, suppressed_user_ids) = messages::edit_bot_message(
        &state.db,
        message_id,
        bot.id,
        &bot.channel_ids,
        body.text.as_deref(),
        body.card.as_ref(),
        snap.messaging.max_message_chars,
        !state.is_deployed_env(),
    )
    .await?;
    bots::touch_bot_last_used(&state.db, bot.id).await;
    let mut ev = json!({ "type": "message.updated", "channel_id": updated.channel_id, "message": updated });
    if !suppressed_user_ids.is_empty()
        && let Some(obj) = ev.as_object_mut()
    {
        obj.insert("_suppressed_user_ids".into(), json!(suppressed_user_ids));
    }
    publish_event(&state, ev).await;
    Ok(Json(BotMessageResponse { ok: true, message: Some(updated), ephemeral: false, ephemeral_id: None }))
} }

raw_ep! { bot_delete_message(state, headers; Path(message_id): Path<Uuid>) -> Json<Value> {
    let raw_tok = bearer_token(&headers)
        .ok_or_else(|| ApiError::unauthorized("invalid_bot_token", "缺少 Bot Bearer Token"))?;
    let bot = bots::authenticate_bot_bearer(&state.db, &raw_tok).await?;
    if !bot.has_scope("messages:write") {
        return Err(ApiError::forbidden("bot_scope_required", "该 Bot 缺少 messages:write 权限"));
    }
    enforce_rate(&state, "bot_api", &bot.id.to_string(), 120, 60).await?;
    let outcome =
        messages::delete_bot_message(&state.db, message_id, bot.id, &bot.channel_ids).await?;
    bots::touch_bot_last_used(&state.db, bot.id).await;
    if !outcome.deleted_files.is_empty() {
        files::spawn_deleted_storage_object_flush(state.clone());
    }
    let mut ev = json!({
        "type": "message.deleted",
        "channel_id": outcome.channel_id,
        "message_id": message_id,
        "parent_id": outcome.parent_id,
    });
    if let Some(obj) = ev.as_object_mut() {
        if let Some(cnt) = outcome.parent_reply_count {
            obj.insert("parent_reply_count".into(), json!(cnt));
        }
        if !outcome.suppressed_user_ids.is_empty() {
            obj.insert(
                "_suppressed_user_ids".into(),
                json!(outcome.suppressed_user_ids),
            );
        }
    }
    publish_event(&state, ev).await;
    ok_json()
} }

raw_ep! { bot_upload_file(state, headers; request_body: Body) -> (StatusCode, Json<BotMessageResponse>) {
    const MAX_BOT_UPLOAD_BODY_BYTES: usize = 32 * 1024 * 1024;
    if state.demo_sandbox_mode {
        return Err(ApiError::forbidden("demo_sandbox_upload_disabled", "在线演示沙盒已禁用文件上传"));
    }
    let raw_tok = bearer_token(&headers)
        .ok_or_else(|| ApiError::unauthorized("invalid_bot_token", "缺少 Bot Bearer Token"))?;
    let bot = bots::authenticate_bot_bearer(&state.db, &raw_tok).await?;
    if !bot.has_scope("files:write") {
        return Err(ApiError::forbidden("bot_scope_required", "该 Bot 缺少 files:write 权限"));
    }
    enforce_rate(&state, "bot_file_upload", &bot.id.to_string(), 30, 60).await?;
    let declared_len = headers
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<usize>().ok());
    if declared_len.is_some_and(|n| n > MAX_BOT_UPLOAD_BODY_BYTES) {
        return Err(ApiError::PayloadTooLarge);
    }
    let spool_path = state
        .files_dir
        .join(format!("bot-upload-{}-{}.tmp", bot.id, Uuid::new_v4()));
    let Some(mut spool_res) = state.spool_budget.try_reserve_for_upload(
        0,
        spool_path,
        bot.id,
        bot.workspace_id,
        6,
        16,
    ) else {
        return Err(ApiError::service_unavailable(
            "upload_spool_full",
            "当前节点上传暂存空间繁忙，请稍后重试",
            3,
        ));
    };

    let mut raw_buf = Vec::with_capacity(declared_len.unwrap_or(0).min(1024 * 1024));
    let mut stream = request_body.into_data_stream();
    while let Some(chunk_res) = tokio::time::timeout(Duration::from_secs(60), stream.next())
        .await
        .map_err(|_| bad_req("upload_interrupted", "Bot 文件上传超时中断，请重试"))?
    {
        let chunk = chunk_res.map_err(|_| bad_req("upload_interrupted", "Bot 文件上传流中断，请重试"))?;
        let next_len = raw_buf.len().saturating_add(chunk.len());
        if next_len > MAX_BOT_UPLOAD_BODY_BYTES {
            return Err(ApiError::PayloadTooLarge);
        }
        if !spool_res.try_grow(chunk.len() as u64) {
            return Err(ApiError::service_unavailable(
                "upload_spool_full",
                "当前节点上传暂存内存繁忙，请稍后重试",
                3,
            ));
        }
        raw_buf.extend_from_slice(&chunk);
    }

    let ct = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let parsed = bots::parse_bot_multipart(ct, &raw_buf)?;
    let channel_id = parsed
        .channel_id
        .ok_or_else(|| bad_req("missing_channel_id", "multipart 表单缺少 channel_id 字段"))?;
    if !bot.allows_channel(channel_id) {
        return Err(ApiError::forbidden("bot_channel_forbidden", "该 Bot 未获授权向目标频道上传文件"));
    }
    let file_slice = &raw_buf[parsed.file_range.clone()];
    if file_slice.is_empty() {
        return Err(bad_req("empty_file", "上传的文件内容不能为空"));
    }
    let snap = state.runtime.load();
    if parsed.text.trim().chars().count() > snap.messaging.max_message_chars.clamp(1, 100_000) {
        return Err(bad_req("message_too_long", "消息长度超过上限"));
    }
    if snap.messaging.max_attachments_per_msg < 1 {
        return Err(bad_req("too_many_attachments", "当前配置不允许发送附件"));
    }
    if let Some(pid) = parsed.parent_id {
        let valid_parent: bool = sqlx::query_scalar(
            "SELECT EXISTS (
                 SELECT 1 FROM messages
                 WHERE id = $1 AND channel_id = $2 AND deleted_at IS NULL AND parent_id IS NULL
             )",
        )
        .bind(pid)
        .bind(channel_id)
        .fetch_one(&state.db)
        .await?;
        if !valid_parent {
            return Err(ApiError::NotFound);
        }
    }
    let filename = parsed.filename.as_deref().unwrap_or("attachment.bin");
    let mime = parsed.content_type.as_deref().unwrap_or("application/octet-stream");
    let att = store_server_side_file_bytes(
        &state,
        &headers,
        bot.workspace_id,
        bot.created_by,
        Some(bot.id),
        filename,
        mime,
        file_slice,
    )
    .await?;
    let stored_file_id = att.file_id;
    drop(raw_buf);
    drop(spool_res);

    let mut content = match crate::models::normalize_body_full_with_limits_and_card(
        &parsed.text,
        &[att],
        None,
        false,
        snap.messaging.max_message_chars,
        snap.messaging.max_attachments_per_msg,
    ) {
        Ok(c) => c,
        Err(err) => {
            cleanup_orphan_server_side_files(&state, bot.workspace_id, &[stored_file_id]).await;
            return Err(err);
        }
    };
    content["sender_name"] = Value::String(bot.name.clone());
    content["bot_id"] = Value::String(bot.id.to_string());
    if let Some(ref emoji) = bot.icon_emoji {
        content["icon_emoji"] = Value::String(emoji.clone());
    }
    if let Some(av_fid) = bot.avatar_file_id {
        content["avatar_file_id"] = Value::String(av_fid.to_string());
    }
    let outcome = match messages::create_integration_message_detailed(
        &state.db,
        channel_id,
        bot.created_by,
        parsed.parent_id,
        Uuid::new_v4(),
        content,
        true,
    )
    .await
    {
        Ok(o) => o,
        Err(err) => {
            cleanup_orphan_server_side_files(&state, bot.workspace_id, &[stored_file_id]).await;
            return Err(err);
        }
    };
    bots::touch_bot_last_used(&state.db, bot.id).await;
    if outcome.created {
        publish_message(
            &state,
            &outcome.message,
            &outcome.direct_mentions,
            outcome.parent_reply_count,
            outcome.workspace_id,
            &outcome.channel_kind,
            &[],
            &outcome.suppressed_user_ids,
        )
        .await;
    }
    Ok((StatusCode::CREATED, Json(BotMessageResponse { ok: true, message: Some(outcome.message), ephemeral: false, ephemeral_id: None })))
} }

user_ep! { get_channel_email_inbox(st, actor_id; Path(cid): Path<Uuid>) -> Json<ChannelEmailInboxDto> {
    let brief = require_webhook_channel_manager(&st.db, cid, actor_id).await?;
    let snap = st.runtime.load();
    let base = effective_app_base_raw(&st, &snap);
    Ok(Json(email_inboxes::get_or_init_channel_email_inbox(&st.db, brief.workspace_id, cid, actor_id, base).await?))
} }

user_ep! { update_channel_email_inbox(st, actor_id, headers; Path(cid): Path<Uuid>, Json(body): Json<UpdateChannelEmailInboxRequest>) -> Json<ChannelEmailInboxDto> {
    let brief = require_webhook_channel_manager(&st.db, cid, actor_id).await?;
    let snap = st.runtime.load();
    let base = effective_app_base_raw(&st, &snap);
    let updated = email_inboxes::update_channel_email_inbox(&st.db, brief.workspace_id, cid, actor_id, &body, base).await?;
    audit_log!(&st, &headers, Some(brief.workspace_id), Some(actor_id), "channel_email_inbox.updated", "channel", cid, json!({ "enabled": updated.enabled, "allow_outbound_reply": updated.allow_outbound_reply }));
    Ok(Json(updated))
} }

user_ep! { rotate_channel_email_inbox(st, actor_id, headers; Path(cid): Path<Uuid>) -> Json<ChannelEmailInboxDto> {
    enforce_rate(&st, "email_inbox_rotate", &actor_id.to_string(), 10, 3600).await?;
    let brief = require_webhook_channel_manager(&st.db, cid, actor_id).await?;
    let snap = st.runtime.load();
    let base = effective_app_base_raw(&st, &snap);
    let rotated = email_inboxes::rotate_channel_email_inbox_address(&st.db, brief.workspace_id, cid, actor_id, base).await?;
    audit_log!(&st, &headers, Some(brief.workspace_id), Some(actor_id), "channel_email_inbox.rotated", "channel", cid, json!({ "address": rotated.address }));
    Ok(Json(rotated))
} }

raw_ep! { receive_inbound_email(state, headers; Path(provider): Path<String>, body: Bytes) -> (StatusCode, Json<Value>) {
    enforce_rate(&state, "inbound_email_ip", &request_ip(&headers), 120, 60).await?;
    email_inboxes::verify_inbound_email_webhook_auth(&provider, &headers, &body, state.is_deployed_env())?;
    let payload = webhooks::parse_webhook_json_bounded(&body)?;
    let parsed = email_inboxes::parse_inbound_email_payload(&provider, &payload)?;
    if parsed.is_auto_reply {
        return Ok((StatusCode::OK, Json(json!({ "ok": true, "ignored": "auto_reply_loop" }))));
    }
    let inbox = email_inboxes::resolve_inbox_by_token(&state.db, &parsed.recipient_token).await?;
    if !inbox.enabled {
        return Ok((StatusCode::OK, Json(json!({ "ok": true, "ignored": "inbox_disabled" }))));
    }
    if !email_inboxes::sender_domain_allowed(&parsed.from_email, &inbox.allowed_sender_domains) {
        return Ok((StatusCode::OK, Json(json!({ "ok": true, "ignored": "sender_domain_blocked" }))));
    }
    if !inbox.allowed_sender_domains.is_empty()
        && !email_inboxes::sender_auth_aligned_with_from(&parsed.from_email, &parsed.sender_auth)
    {
        return Ok((StatusCode::OK, Json(json!({ "ok": true, "ignored": "sender_auth_failed" }))));
    }
    let parent_id = match parsed.in_reply_to.as_deref() {
        Some(irt) => email_inboxes::find_parent_message_for_in_reply_to(&state.db, inbox.channel_id, irt).await?,
        None => None,
    };
    let snap = state.runtime.load();
    let effective_text = if parsed.cleaned_text.is_empty() {
        parsed.subject.clone()
    } else {
        parsed.cleaned_text.clone()
    };
    let max_chars = snap.messaging.max_message_chars.clamp(1, 100_000);
    if effective_text.trim().chars().count() > max_chars {
        return Err(bad_req("message_too_long", "邮件正文超过消息长度上限"));
    }
    let mut attachments = Vec::new();
    let mut stored_file_ids = Vec::new();
    if !state.demo_sandbox_mode {
        for att in parsed
            .attachments
            .iter()
            .take(snap.messaging.max_attachments_per_msg)
        {
            if let Ok(stored) = store_server_side_file_bytes(
                &state,
                &headers,
                inbox.workspace_id,
                inbox.created_by,
                None,
                &att.filename,
                &att.content_type,
                &att.bytes,
            )
            .await
            {
                stored_file_ids.push(stored.file_id);
                attachments.push(stored);
            }
        }
    }
    let mut content = match crate::models::normalize_body_full_with_limits_and_card(
        &effective_text,
        &attachments,
        None,
        true,
        max_chars,
        snap.messaging.max_attachments_per_msg,
    ) {
        Ok(c) => c,
        Err(err) => {
            cleanup_orphan_server_side_files(&state, inbox.workspace_id, &stored_file_ids).await;
            return Err(err);
        }
    };
    let display_sender = parsed
        .from_name
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(&parsed.from_email);
    content["sender_name"] = Value::String(display_sender.chars().take(50).collect());
    content["icon_emoji"] = Value::String("✉️".to_string());
    let email_meta = EmailMessageMetaDto {
        from_email: parsed.from_email.clone(),
        from_name: parsed.from_name.clone().unwrap_or_default(),
        to_address: parsed.recipient_address.clone(),
        subject: parsed.subject.clone(),
        external_message_id: Some(parsed.external_message_id.clone()),
        provider: provider.clone(),
        stripped_quotes_count: 0,
        can_reply: inbox.allow_outbound_reply,
    };
    crate::models::attach_email_meta(&mut content, &email_meta);
    let outcome = match messages::create_integration_message_detailed(
        &state.db,
        inbox.channel_id,
        inbox.created_by,
        parent_id,
        Uuid::new_v4(),
        content,
        true,
    )
    .await
    {
        Ok(o) => o,
        Err(err) => {
            cleanup_orphan_server_side_files(&state, inbox.workspace_id, &stored_file_ids).await;
            return Err(err);
        }
    };
    email_inboxes::touch_inbox_received(&state.db, inbox.id).await;
    let _ = email_inboxes::record_email_thread_mapping(
        &state.db,
        outcome.message.id,
        inbox.workspace_id,
        inbox.channel_id,
        &parsed.external_message_id,
        &parsed.from_email,
        parsed.from_name.as_deref(),
        &parsed.recipient_address,
        &parsed.subject,
    )
    .await;
    if outcome.created {
        publish_message(
            &state,
            &outcome.message,
            &outcome.direct_mentions,
            outcome.parent_reply_count,
            outcome.workspace_id,
            &outcome.channel_kind,
            &[],
            &outcome.suppressed_user_ids,
        )
        .await;
    }
    Ok((StatusCode::OK, Json(json!({ "ok": true, "message_id": outcome.message.id }))))
} }

user_ep! { send_channel_email_reply(st, actor_id, headers; Path(cid): Path<Uuid>, Json(body): Json<SendEmailReplyRequest>) -> (StatusCode, Json<SendEmailReplyResponse>) {
    if st.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_email_disabled",
            "在线演示沙盒已禁用外发邮件回复",
        ));
    }
    enforce_rate(&st, "channel_email_reply", &actor_id.to_string(), 30, 60).await?;
    if !db::is_channel_member(&st.db, cid, actor_id).await? {
        return Err(ApiError::NotChannelMember);
    }
    let brief = db::channel_brief(&st.db, cid).await?;
    let ws_role = db::workspace_role(&st.db, brief.workspace_id, actor_id).await?;
    if ws_role.is_none() || ws_role.as_deref() == Some("guest") {
        return Err(ApiError::forbidden(
            "guest_email_reply_forbidden",
            "外部访客不能通过频道向外部邮箱发送回复邮件",
        ));
    }
    let snap = st.runtime.load();
    let max_chars = snap.messaging.max_message_chars.clamp(1, 100_000);
    let reply_text = body.text.trim();
    if reply_text.is_empty() || reply_text.chars().count() > max_chars {
        return Err(bad_req(
            "invalid_reply_text",
            format!("回复邮件内容需在 1–{max_chars} 字符之间"),
        ));
    }
    let mapping = email_inboxes::get_email_thread_mapping(&st.db, cid, body.parent_message_id).await?;
    let base = effective_app_base_raw(&st, &snap);
    let inbox = email_inboxes::get_or_init_channel_email_inbox(&st.db, mapping.workspace_id, cid, actor_id, base).await?;
    if !inbox.allow_outbound_reply {
        return Err(ApiError::forbidden("email_reply_disabled", "该频道未开启直接回复邮件功能"));
    }
    let sender_name: String = sqlx::query_scalar("SELECT display_name FROM users WHERE id = $1")
        .bind(actor_id)
        .fetch_one(&st.db)
        .await?;
    let subject = if mapping.subject.to_ascii_lowercase().starts_with("re:") {
        mapping.subject.clone()
    } else {
        format!("Re: {}", mapping.subject)
    };
    let full_text = format!("✉️ 回复邮件至 {}：\n{}", mapping.from_email, reply_text);
    if full_text.chars().count() > max_chars {
        return Err(bad_req(
            "message_too_long",
            format!("回复邮件内容（含收件人前缀）超过 {max_chars} 字符上限"),
        ));
    }
    let mut content = crate::models::normalize_body_full_with_limits_and_card(
        &full_text,
        &[],
        None,
        false,
        max_chars,
        snap.messaging.max_attachments_per_msg,
    )?;
    content["email_outbound_to"] = Value::String(mapping.from_email.clone());
    let mut tx = st.db.begin().await?;
    let outcome = messages::create_message_detailed_in_tx(
        &mut tx,
        cid,
        actor_id,
        Uuid::new_v4(),
        content,
        Some(body.parent_message_id),
    )
    .await?;
    let outbox_id = email_tokens::enqueue_channel_email_reply_in_tx(
        &mut tx,
        &mapping.from_email,
        base,
        &subject,
        reply_text,
        &inbox.address,
        Some(&mapping.external_message_id),
        &sender_name,
        snap.mail.max_pending_jobs,
    )
    .await?;
    tx.commit().await?;
    let mailer = dynamic_mailer(&st);
    let mail_ready = crate::email_tokens::Mailer::is_ready(&mailer);
    spawn_mail_outbox_flush_if_ready(&st, mailer, mail_ready);
    if outcome.created {
        publish_message(
            &st,
            &outcome.message,
            &outcome.direct_mentions,
            outcome.parent_reply_count,
            outcome.workspace_id,
            &outcome.channel_kind,
            &outcome.unhidden_members,
            &outcome.suppressed_user_ids,
        )
        .await;
        audit_log!(&st, &headers, Some(mapping.workspace_id), Some(actor_id), "channel_email.replied", "message", outcome.message.id, json!({ "channel_id": cid, "to": mapping.from_email }));
    }
    Ok((StatusCode::CREATED, Json(SendEmailReplyResponse {
        ok: true,
        message: outcome.message,
        recipient_email: mapping.from_email,
        queued_outbox_id: Some(outbox_id),
    })))
} }

user_ep! { list_workspace_scheduled_messages(st, actor_id; Path(ws_id): Path<Uuid>, Query(q): Query<ScheduledMessagesListQuery>) -> Json<Vec<ScheduledMessageDto>> {
    let role = db::workspace_role(&st.db, ws_id, actor_id).await?;
    if role.is_none() {
        return Err(ApiError::Forbidden);
    }
    let is_admin = matches!(role.as_deref(), Some("owner" | "admin"));
    Ok(Json(schedules::list_scheduled_messages(&st.db, ws_id, actor_id, is_admin, q.channel_id).await?))
} }

user_ep! { create_channel_scheduled_message(st, actor_id, headers; Path(cid): Path<Uuid>, Json(body): Json<CreateScheduledMessageRequest>) -> (StatusCode, Json<ScheduledMessageDto>) {
    enforce_rate(&st, "schedule_create", &actor_id.to_string(), 30, 60).await?;
    if !db::is_channel_member(&st.db, cid, actor_id).await? {
        return Err(ApiError::NotChannelMember);
    }
    let brief = db::channel_brief(&st.db, cid).await?;
    let snap = st.runtime.load();
    let created = schedules::create_scheduled_message(
        &st.db,
        brief.workspace_id,
        cid,
        actor_id,
        &body,
        snap.messaging.max_message_chars,
    )
    .await?;
    audit_log!(&st, &headers, Some(brief.workspace_id), Some(actor_id), "scheduled_message.created", "scheduled_message", created.id, json!({ "channel_id": cid, "recurrence": created.recurrence, "next_run_at": created.next_run_at }));
    Ok((StatusCode::CREATED, Json(created)))
} }

user_ep! { update_scheduled_message(st, actor_id; Path(schedule_id): Path<Uuid>, Json(body): Json<UpdateScheduledMessageRequest>) -> Json<ScheduledMessageDto> {
    let snap = st.runtime.load();
    Ok(Json(schedules::update_scheduled_message(&st.db, schedule_id, actor_id, &body, snap.messaging.max_message_chars).await?))
} }

user_ep! { delete_scheduled_message(st, actor_id; Path(schedule_id): Path<Uuid>) -> Json<Value> {
    schedules::cancel_scheduled_message(&st.db, schedule_id, actor_id).await?;
    ok_json()
} }

user_ep! { send_scheduled_message_now(st, actor_id; Path(schedule_id): Path<Uuid>) -> Json<Value> {
    enforce_rate(&st, "schedule_send_now", &actor_id.to_string(), 20, 60).await?;
    let channel_id = schedules::scheduled_message_channel_id(&st.db, schedule_id, actor_id).await?;
    enforce_message_rate(&st, actor_id, channel_id).await?;
    let msg = schedules::send_scheduled_message_now(&st, schedule_id, actor_id).await?;
    Ok(Json(json!({ "ok": true, "message": msg })))
} }

user_ep! { invoke_message_card_action(st, actor_id, headers; Path(message_id): Path<Uuid>, Json(body): Json<CardActionRequest>) -> Json<CardActionResponse> {
    enforce_rate(&st, "card_action", &actor_id.to_string(), 30, 60).await?;
    let channel_id = messages::accessible_message_channel_id(&st.db, message_id, actor_id).await?;
    let brief = db::channel_brief(&st.db, channel_id).await?;
    let ws_role = db::workspace_role(&st.db, brief.workspace_id, actor_id).await?;
    if ws_role.is_none() || ws_role.as_deref() == Some("guest") {
        return Err(ApiError::forbidden(
            "guest_card_action_forbidden",
            "外部访客无法触发卡片动作回调",
        ));
    }
    let actor_name: String = sqlx::query_scalar("SELECT display_name FROM users WHERE id = $1")
        .bind(actor_id)
        .fetch_one(&st.db)
        .await?;

    // Atomically acquire `_pending_claim` under `FOR UPDATE` BEFORE firing any outbound callback
    // so concurrent clicks immediately receive 409 Conflict and never trigger duplicate callbacks.
    let claimed = messages::claim_message_card_action(&st.db, message_id, actor_id, &body.action_id).await?;

    let mut status_text: Option<String> = None;
    let mut ephemeral_text: Option<String> = None;
    let mut replacement_card: Option<StructuredCardDto> = None;

    if let Some(cb_url) = claimed
        .callback_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let mut resolved_secret: Option<String> = None;
        if let Some(src) = claimed.signing_source.as_ref().and_then(Value::as_object) {
            match src.get("kind").and_then(Value::as_str) {
                Some("slash_command") => {
                    let cid_opt = src
                        .get("command_id")
                        .and_then(Value::as_str)
                        .and_then(|s| Uuid::parse_str(s).ok());
                    let cname_opt = src.get("command_name").and_then(Value::as_str);
                    if let Ok(sec) = slash_commands::load_slash_command_signing_secret(
                        &st.db,
                        &st.config_crypto,
                        claimed.workspace_id,
                        cid_opt,
                        cname_opt,
                    )
                    .await
                    {
                        resolved_secret = sec;
                    }
                }
                Some("webhook") => {
                    if let Some(wid) = src
                        .get("webhook_id")
                        .and_then(Value::as_str)
                        .and_then(|s| Uuid::parse_str(s).ok())
                        && let Ok(sec) = webhooks::load_webhook_signing_secret(
                            &st.db,
                            &st.config_crypto,
                            claimed.workspace_id,
                            wid,
                        )
                        .await
                    {
                        resolved_secret = sec;
                    }
                }
                Some("bot") => {
                    if let Some(bid) = src
                        .get("bot_id")
                        .and_then(Value::as_str)
                        .and_then(|s| Uuid::parse_str(s).ok())
                        && let Ok(sec) = bots::load_bot_signing_secret(
                            &st.db,
                            &st.config_crypto,
                            claimed.workspace_id,
                            bid,
                        )
                        .await
                    {
                        resolved_secret = sec;
                    }
                }
                _ => {}
            }
        }
        let secret = resolved_secret.unwrap_or_else(|| {
            slash_commands::derive_card_action_secret(&st.jwt_secret, claimed.workspace_id, message_id)
        });
        let payload = json!({
            "event": "card_action",
            "workspace_id": claimed.workspace_id,
            "channel_id": claimed.channel_id,
            "message_id": message_id,
            "action_id": claimed.action_id,
            "action_label": claimed.action_label,
            "actor": { "id": actor_id, "display_name": actor_name },
        });
        let dispatch_res = slash_commands::dispatch_signed_callback(
            cb_url,
            &secret,
            &payload,
            !st.is_deployed_env(),
        )
        .await;
        let (status, _lat, reply) = match dispatch_res {
            Ok(tuple) if (200..300).contains(&tuple.0) => tuple,
            Ok((status, _, _)) => {
                let _ = messages::release_message_card_action_claim(&st.db, message_id, claimed.claim_id).await;
                return Err(bad_req(
                    "card_callback_failed",
                    format!("外部回调服务返回异常状态码 HTTP {status}"),
                ));
            }
            Err(err) => {
                let _ = messages::release_message_card_action_claim(&st.db, message_id, claimed.claim_id).await;
                return Err(err);
            }
        };
        let _ = status;
        if let Some(rep) = reply {
            if let Some(lbl) = rep.resolved_label.filter(|s| !s.trim().is_empty()) {
                status_text = Some(lbl.trim().chars().take(120).collect());
            }
            ephemeral_text = rep.ephemeral_text.or(rep.text);
            replacement_card = rep.card;
        }
    }

    let resolved_state = CardResolvedStateDto {
        action_id: claimed.action_id.clone(),
        action_label: claimed.action_label.clone(),
        actor_id,
        actor_name,
        status_text,
        resolved_at: Utc::now(),
    };
    let (updated, suppressed_user_ids) = messages::update_message_card_resolved(
        &st.db,
        message_id,
        actor_id,
        claimed.claim_id,
        resolved_state,
        replacement_card,
        !st.is_deployed_env(),
    )
    .await?;
    let mut ev = json!({ "type": "message.updated", "channel_id": updated.channel_id, "message": updated });
    if !suppressed_user_ids.is_empty()
        && let Some(obj) = ev.as_object_mut()
    {
        obj.insert("_suppressed_user_ids".into(), json!(suppressed_user_ids));
    }
    publish_event(&st, ev).await;
    if let Some(ref eph) = ephemeral_text {
        publish_ephemeral_event(&st, channel_id, updated.parent_id, actor_id, "OarChat", Some("✅"), eph, None).await;
    }
    audit_log!(&st, &headers, Some(brief.workspace_id), Some(actor_id), "card_action.invoked", "message", message_id, json!({ "action_id": claimed.action_id }));
    Ok(Json(CardActionResponse {
        ok: true,
        message: updated,
        ephemeral_text,
    }))
} }

user_ep! { list_workspace_slash_commands(st, actor_id; Path(ws_id): Path<Uuid>) -> Json<Vec<CustomSlashCommandDto>> {
    let Some(role) = db::workspace_role(&st.db, ws_id, actor_id).await? else {
        return Err(ApiError::Forbidden);
    };
    if role == "guest" {
        return Err(ApiError::Forbidden);
    }
    let include_sensitive = matches!(role.as_str(), "owner" | "admin");
    Ok(Json(slash_commands::list_workspace_slash_commands(&st.db, ws_id, include_sensitive).await?))
} }

user_ep! { create_workspace_slash_command(st, actor_id, headers; Path(ws_id): Path<Uuid>, Json(body): Json<CreateCustomSlashCommandRequest>) -> (StatusCode, Json<CreatedCustomSlashCommandDto>) {
    enforce_rate(&st, "slash_cmd_create", &actor_id.to_string(), 20, 3600).await?;
    require_workspace_admin(&st.db, ws_id, actor_id).await?;
    let created = slash_commands::create_workspace_slash_command(
        &st.db,
        ws_id,
        actor_id,
        &body,
        &st.config_crypto,
        !st.is_deployed_env(),
    )
    .await?;
    audit_log!(&st, &headers, Some(ws_id), Some(actor_id), "slash_command.created", "slash_command", created.command.id, json!({ "command": created.command.command }));
    Ok((StatusCode::CREATED, Json(created)))
} }

user_ep! { update_workspace_slash_command(st, actor_id, headers; Path((ws_id, command_id)): Path<(Uuid, Uuid)>, Json(body): Json<UpdateCustomSlashCommandRequest>) -> Json<CustomSlashCommandDto> {
    require_workspace_admin(&st.db, ws_id, actor_id).await?;
    let updated = slash_commands::update_workspace_slash_command(
        &st.db,
        ws_id,
        command_id,
        &body,
        !st.is_deployed_env(),
    )
    .await?;
    audit_log!(&st, &headers, Some(ws_id), Some(actor_id), "slash_command.updated", "slash_command", command_id, json!({ "enabled": updated.enabled }));
    Ok(Json(updated))
} }

user_ep! { rotate_workspace_slash_command_secret(st, actor_id, headers; Path((ws_id, command_id)): Path<(Uuid, Uuid)>) -> Json<CreatedCustomSlashCommandDto> {
    enforce_rate(&st, "slash_cmd_rotate", &actor_id.to_string(), 20, 3600).await?;
    require_workspace_admin(&st.db, ws_id, actor_id).await?;
    let rotated = slash_commands::rotate_slash_command_secret(&st.db, ws_id, command_id, &st.config_crypto).await?;
    audit_log!(&st, &headers, Some(ws_id), Some(actor_id), "slash_command.secret_rotated", "slash_command", command_id, json!({}));
    Ok(Json(rotated))
} }

user_ep! { delete_workspace_slash_command(st, actor_id, headers; Path((ws_id, command_id)): Path<(Uuid, Uuid)>) -> Json<Value> {
    require_workspace_admin(&st.db, ws_id, actor_id).await?;
    slash_commands::delete_workspace_slash_command(&st.db, ws_id, command_id).await?;
    audit_log!(&st, &headers, Some(ws_id), Some(actor_id), "slash_command.deleted", "slash_command", command_id, json!({}));
    ok_json()
} }

user_ep! { invoke_channel_slash_command(st, actor_id; Path(cid): Path<Uuid>, Json(body): Json<InvokeSlashCommandRequest>) -> Json<InvokeSlashCommandResponse> {
    enforce_rate(&st, "slash_invoke", &actor_id.to_string(), 30, 60).await?;
    if !db::is_channel_member(&st.db, cid, actor_id).await? {
        return Err(ApiError::NotChannelMember);
    }
    let brief = db::channel_brief(&st.db, cid).await?;
    let ws_role = db::workspace_role(&st.db, brief.workspace_id, actor_id).await?;
    if ws_role.is_none() || ws_role.as_deref() == Some("guest") {
        return Err(ApiError::forbidden(
            "guest_slash_command_forbidden",
            "外部访客无法调用工作区自定义斜杠命令",
        ));
    }
    billing::ensure_workspace_writable(&st.db, brief.workspace_id).await?;
    if let Some(pid) = body.parent_id {
        messages::ensure_accessible_thread_root(&st.db, cid, pid, actor_id).await?;
    }
    let cmd = slash_commands::find_active_slash_command(&st.db, brief.workspace_id, &body.command).await?;
    let secret = slash_commands::decrypt_secret(&st.config_crypto, &cmd.signing_secret_enc)?;
    let snap = st.runtime.load();
    let api_base = if !snap.release.public_api_base_url.trim().is_empty() {
        snap.release.public_api_base_url.trim_end_matches('/')
    } else {
        st.public_api_base_url.trim_end_matches('/')
    };
    let resp_token = slash_commands::issue_response_token(
        &st.db,
        brief.workspace_id,
        cid,
        body.parent_id,
        actor_id,
        &cmd.command,
        cmd.default_ephemeral,
    )
    .await?;
    let response_url = format!("{api_base}/v1/slash-responses/{resp_token}");
    let actor_name: String = sqlx::query_scalar("SELECT display_name FROM users WHERE id = $1")
        .bind(actor_id)
        .fetch_one(&st.db)
        .await?;
    let payload = json!({
        "event": "slash_command",
        "workspace_id": brief.workspace_id,
        "channel_id": cid,
        "parent_id": body.parent_id,
        "command": format!("/{}", cmd.command),
        "text": body.args.trim(),
        "user": { "id": actor_id, "display_name": actor_name },
        "response_url": response_url,
    });
    let (status, latency_ms, reply) = slash_commands::dispatch_signed_callback(
        &cmd.callback_url,
        &secret,
        &payload,
        !st.is_deployed_env(),
    )
    .await?;
    slash_commands::record_command_metrics(&st.db, cmd.id, latency_ms, i32::from(status)).await;
    if !(200..300).contains(&status) {
        let err_msg = format!("命令 /{} 回调返回 HTTP {}（{}ms）", cmd.command, status, latency_ms);
        publish_ephemeral_event(&st, cid, body.parent_id, actor_id, &format!("/{}", cmd.command), Some("⚠️"), &err_msg, None).await;
        return Ok(Json(InvokeSlashCommandResponse {
            ok: false,
            ephemeral: true,
            text: err_msg,
            card: None,
            message: None,
            deferred: false,
        }));
    }

    let sender_label = format!("/{}", cmd.command);
    if let Some(rep) = reply {
        let resp_type = rep
            .response_type
            .as_deref()
            .unwrap_or(if cmd.default_ephemeral { "ephemeral" } else { "in_channel" });
        let text = rep.text.clone().unwrap_or_default();
        if resp_type.eq_ignore_ascii_case("in_channel") && (!text.trim().is_empty() || rep.card.is_some()) {
            let mut content = crate::models::normalize_body_full_with_limits_and_card(
                &text,
                &[],
                None,
                rep.card.is_some(),
                snap.messaging.max_message_chars,
                snap.messaging.max_attachments_per_msg,
            )?;
            if let Some(ref c) = rep.card {
                if let Some(cb) = c.callback_url.as_deref().filter(|s| !s.trim().is_empty()) {
                    slash_commands::validate_callback_url(cb, !st.is_deployed_env())?;
                }
                crate::models::attach_structured_card_with_opts(&mut content, c, !st.is_deployed_env())?;
                content["_card_signing_source"] = json!({
                    "kind": "slash_command",
                    "command_id": cmd.id,
                    "command_name": cmd.command,
                });
            }
            content["sender_name"] = Value::String(sender_label);
            content["icon_emoji"] = Value::String("⚡".to_string());
            let outcome = messages::create_integration_message_detailed(
                &st.db,
                cid,
                actor_id,
                body.parent_id,
                Uuid::new_v4(),
                content,
                true,
            )
            .await?;
            if outcome.created {
                publish_message(
                    &st,
                    &outcome.message,
                    &outcome.direct_mentions,
                    outcome.parent_reply_count,
                    outcome.workspace_id,
                    &outcome.channel_kind,
                    &[],
                    &outcome.suppressed_user_ids,
                )
                .await;
            }
            return Ok(Json(InvokeSlashCommandResponse {
                ok: true,
                ephemeral: false,
                text,
                card: rep.card.as_ref().map(slash_commands::sanitize_card_for_client),
                message: Some(outcome.message),
                deferred: false,
            }));
        }
        let eph_text = if text.trim().is_empty() && rep.card.is_none() {
            format!("已执行 /{}（{}ms）", cmd.command, latency_ms)
        } else {
            text
        };
        let client_card = rep
            .card
            .as_ref()
            .filter(|c| c.validate_with_local_http(!st.is_deployed_env()).is_ok())
            .map(slash_commands::sanitize_card_for_client);
        publish_ephemeral_event(&st, cid, body.parent_id, actor_id, &sender_label, Some("⚡"), &eph_text, client_card.as_ref()).await;
        return Ok(Json(InvokeSlashCommandResponse {
            ok: true,
            ephemeral: true,
            text: eph_text,
            card: client_card,
            message: None,
            deferred: false,
        }));
    }

    let ack_text = format!("已触发 /{}，等待外部服务通过 response_url 回传结果（{}ms）", cmd.command, latency_ms);
    publish_ephemeral_event(&st, cid, body.parent_id, actor_id, &sender_label, Some("⚡"), &ack_text, None).await;
    Ok(Json(InvokeSlashCommandResponse {
        ok: true,
        ephemeral: true,
        text: ack_text,
        card: None,
        message: None,
        deferred: true,
    }))
} }

raw_ep! { receive_slash_response_callback(state, headers; Path(token): Path<String>, Json(body): Json<SlashResponseCallbackRequest>) -> Json<Value> {
    enforce_rate(&state, "slash_response_ip", &request_ip(&headers), 60, 60).await?;
    let consumed = slash_commands::consume_response_token(&state.db, &token).await?;
    let snap = state.runtime.load();
    let sender_label = format!("/{}", consumed.command_name);
    let is_ephemeral = body.ephemeral.unwrap_or(consumed.default_ephemeral);
    if !is_ephemeral {
        let mut content = crate::models::normalize_body_full_with_limits_and_card(
            &body.text,
            &[],
            None,
            body.card.is_some(),
            snap.messaging.max_message_chars,
            snap.messaging.max_attachments_per_msg,
        )?;
        if let Some(ref c) = body.card {
            if let Some(cb) = c.callback_url.as_deref().filter(|s| !s.trim().is_empty()) {
                slash_commands::validate_callback_url(cb, !state.is_deployed_env())?;
            }
            crate::models::attach_structured_card_with_opts(&mut content, c, !state.is_deployed_env())?;
            content["_card_signing_source"] = json!({
                "kind": "slash_command",
                "command_name": consumed.command_name,
            });
        }
        content["sender_name"] = Value::String(sender_label);
        content["icon_emoji"] = Value::String("⚡".to_string());
        let outcome = messages::create_integration_message_detailed(
            &state.db,
            consumed.channel_id,
            consumed.user_id,
            consumed.parent_id,
            Uuid::new_v4(),
            content,
            true,
        )
        .await?;
        if outcome.created {
            publish_message(
                &state,
                &outcome.message,
                &outcome.direct_mentions,
                outcome.parent_reply_count,
                outcome.workspace_id,
                &outcome.channel_kind,
                &[],
                &outcome.suppressed_user_ids,
            )
            .await;
        }
        return Ok(Json(json!({ "ok": true, "message_id": outcome.message.id })));
    }
    billing::ensure_workspace_writable(&state.db, consumed.workspace_id).await?;
    let trimmed_text = body.text.trim();
    let max_chars = snap.messaging.max_message_chars.clamp(1, 100_000);
    if trimmed_text.is_empty() && body.card.is_none() {
        return Err(bad_req("message_empty", "消息不能为空"));
    }
    if trimmed_text.chars().count() > max_chars {
        return Err(bad_req("message_too_long", "消息长度超过上限"));
    }
    let client_card = if let Some(ref c) = body.card {
        c.validate_with_local_http(!state.is_deployed_env())
            .map_err(|(code, msg)| bad_req(code, msg))?;
        Some(slash_commands::sanitize_card_for_client(c))
    } else {
        None
    };
    publish_ephemeral_event(
        &state,
        consumed.channel_id,
        consumed.parent_id,
        consumed.user_id,
        &sender_label,
        Some("⚡"),
        trimmed_text,
        client_card.as_ref(),
    )
    .await;
    ok_json()
} }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_revocation_without_target_user_id_uses_user_id() {
        let user_id = Uuid::new_v4();
        let event = json!({
            "type": "channel.revoked",
            "channel_id": Uuid::new_v4(),
            "user_id": user_id,
        });
        assert_eq!(targeted_user_id(&event), Some(user_id));
    }

    #[test]
    fn stale_monitor_snapshot_cannot_restore_revoked_channel() {
        let channel = Uuid::new_v4();
        let mut access = ChannelAccess {
            channels: HashSet::from([channel]),
            version: 0,
        };
        let version_before = access.version;
        // A live revocation event lands while the monitor query is in flight.
        assert!(access.revoke(channel));

        assert!(
            access
                .apply_snapshot(HashSet::from([channel]), version_before)
                .is_none()
        );
        assert!(!access.channels.contains(&channel));
    }

    #[test]
    fn revoking_uncached_channel_invalidates_stale_snapshot() {
        let channel = Uuid::new_v4();
        let mut access = ChannelAccess::default();
        let version_before = access.version;
        // Channel was not yet in the cache when revocation arrived.
        assert!(!access.revoke(channel));
        assert_ne!(access.version, version_before);

        assert!(
            access
                .apply_snapshot(HashSet::from([channel]), version_before)
                .is_none()
        );
        assert!(!access.channels.contains(&channel));
    }

    #[tokio::test]
    async fn revoking_uncached_channel_invalidates_inflight_miss_check() {
        let channel = Uuid::new_v4();
        let workspace = Uuid::new_v4();
        let allowed = Arc::new(RwLock::new(ChannelAccess::default()));
        let workspaces = Arc::new(RwLock::new(WorkspaceAccess::default()));
        let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        let ok = resolve_ws_channel_miss(&allowed, &workspaces, channel, || {
            let allowed = allowed.clone();
            let attempts = attempts.clone();
            async move {
                let attempt = attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if attempt == 0 {
                    // Simulate channel.revoked arriving while the first DB lookup
                    // is still in flight and before the channel was ever cached.
                    allowed.write().await.revoke(channel);
                    Ok(Some(workspace))
                } else {
                    // Revalidation sees the revocation committed in Postgres.
                    Ok(None)
                }
            }
        })
        .await;

        assert!(!ok);
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert!(!allowed.read().await.channels.contains(&channel));
        assert!(!workspaces.read().await.workspaces.contains(&workspace));
    }

    #[tokio::test]
    async fn workspace_revocation_invalidates_inflight_channel_miss_check() {
        let channel = Uuid::new_v4();
        let workspace = Uuid::new_v4();
        let allowed = Arc::new(RwLock::new(ChannelAccess::default()));
        let workspaces = Arc::new(RwLock::new(WorkspaceAccess::default()));
        let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        let ok = resolve_ws_channel_miss(&allowed, &workspaces, channel, || {
            let allowed = allowed.clone();
            let workspaces = workspaces.clone();
            let attempts = attempts.clone();
            async move {
                let attempt = attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if attempt == 0 {
                    let mut guard = allowed.write().await;
                    let mut ws_guard = workspaces.write().await;
                    guard.invalidate();
                    ws_guard.revoke(workspace);
                    Ok(Some(workspace))
                } else {
                    Ok(None)
                }
            }
        })
        .await;

        assert!(!ok);
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert!(!allowed.read().await.channels.contains(&channel));
        assert!(!workspaces.read().await.workspaces.contains(&workspace));
    }

    #[tokio::test]
    async fn unrelated_revocation_triggers_revalidation_and_allows_valid_member() {
        let channel = Uuid::new_v4();
        let unrelated = Uuid::new_v4();
        let workspace = Uuid::new_v4();
        let allowed = Arc::new(RwLock::new(ChannelAccess::default()));
        let workspaces = Arc::new(RwLock::new(WorkspaceAccess::default()));
        let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        let ok = resolve_ws_channel_miss(&allowed, &workspaces, channel, || {
            let allowed = allowed.clone();
            let attempts = attempts.clone();
            async move {
                let attempt = attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if attempt == 0 {
                    allowed.write().await.revoke(unrelated);
                }
                Ok(Some(workspace))
            }
        })
        .await;

        assert!(ok);
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert!(allowed.read().await.channels.contains(&channel));
        assert!(workspaces.read().await.workspaces.contains(&workspace));
    }

    #[tokio::test]
    async fn continuous_version_churn_fails_closed_without_caching() {
        let channel = Uuid::new_v4();
        let workspace = Uuid::new_v4();
        let allowed = Arc::new(RwLock::new(ChannelAccess::default()));
        let workspaces = Arc::new(RwLock::new(WorkspaceAccess::default()));
        let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        let ok = resolve_ws_channel_miss(&allowed, &workspaces, channel, || {
            let allowed = allowed.clone();
            let attempts = attempts.clone();
            async move {
                attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                allowed.write().await.revoke(channel);
                Ok(Some(workspace))
            }
        })
        .await;

        assert!(!ok);
        assert_eq!(
            attempts.load(std::sync::atomic::Ordering::SeqCst),
            MAX_WS_CHANNEL_MISS_RETRIES
        );
        assert!(!allowed.read().await.channels.contains(&channel));
        assert!(!workspaces.read().await.workspaces.contains(&workspace));
    }

    #[test]
    fn presence_user_id_is_not_a_delivery_target() {
        let event = json!({
            "type": "presence.update",
            "workspace_id": Uuid::new_v4(),
            "user_id": Uuid::new_v4(),
            "status": "online",
        });
        assert_eq!(targeted_user_id(&event), None);
    }

    #[test]
    fn ws_session_revalidation_interval_is_capped_at_120_seconds() {
        assert_eq!(
            ws_session_revalidation_interval(Duration::from_secs(300)),
            Duration::from_secs(120)
        );
        assert_eq!(
            ws_session_revalidation_interval(Duration::from_secs(60)),
            Duration::from_secs(60)
        );
        assert_eq!(
            ws_session_revalidation_interval(Duration::from_millis(50)),
            Duration::from_millis(50)
        );
    }

    #[test]
    fn content_disposition_encodes_utf8_and_strips_control_chars() {
        let header =
            encode_content_disposition("attachment", "季度报告 (2026).pdf\r\n").expect("header");
        let value = header.to_str().unwrap();
        assert!(value.starts_with("attachment; filename=\""));
        assert!(value.contains("filename*=UTF-8''"));
        assert!(!value.contains('\r'));
        assert!(!value.contains('\n'));

        let response =
            file_response_with_name(b"hello".to_vec(), "text/plain", None, Some("secret.txt"));
        let cd = response
            .headers()
            .get(CONTENT_DISPOSITION)
            .unwrap()
            .to_str()
            .unwrap();
        assert_eq!(
            cd,
            "attachment; filename=\"secret.txt\"; filename*=UTF-8''secret.txt"
        );
    }

    #[test]
    fn thumbnail_responses_must_not_be_cached_by_private_caches() {
        let file_response = |bytes: Vec<u8>, mime: &str, thumbnail_mode: Option<&'static str>| {
            file_response_with_name(bytes, mime, thumbnail_mode, None)
        };
        let response = file_response(b"thumb".to_vec(), "image/png", Some("generated"));
        assert_eq!(
            response
                .headers()
                .get("cache-control")
                .and_then(|value| value.to_str().ok()),
            Some("no-store")
        );
        assert_eq!(
            response
                .headers()
                .get("x-oarchat-thumbnail")
                .and_then(|value| value.to_str().ok()),
            Some("generated")
        );

        let passthrough = file_response(b"pdf".to_vec(), "application/pdf", None);
        assert!(passthrough.headers().get("cache-control").is_none());
    }

    #[test]
    fn session_revocation_respects_min_token_version_token_hash_and_session_id() {
        let sid_a = Uuid::new_v4();
        let sid_b = Uuid::new_v4();
        let rotated = json!({
            "type": "session.revoked",
            "min_token_version": 3,
            "reason": "password_changed",
        });
        assert!(should_revoke_ws_session(&rotated, 2, "hash-a", Some(sid_a)));
        assert!(!should_revoke_ws_session(
            &rotated,
            3,
            "hash-b",
            Some(sid_b)
        ));
        assert!(!should_revoke_ws_session(
            &rotated,
            4,
            "hash-b",
            Some(sid_b)
        ));

        let logged_out = json!({
            "type": "session.revoked",
            "token_hash": "hash-a",
            "reason": "logged_out",
        });
        assert!(should_revoke_ws_session(
            &logged_out,
            3,
            "hash-a",
            Some(sid_a)
        ));
        assert!(!should_revoke_ws_session(
            &logged_out,
            3,
            "hash-b",
            Some(sid_b)
        ));

        let single_device = json!({
            "type": "session.revoked",
            "session_id": sid_a,
            "reason": "session_revoked",
        });
        assert!(should_revoke_ws_session(
            &single_device,
            3,
            "hash-different",
            Some(sid_a)
        ));
        assert!(!should_revoke_ws_session(
            &single_device,
            3,
            "hash-b",
            Some(sid_b)
        ));
        assert!(!should_revoke_ws_session(&single_device, 3, "hash-b", None));
    }

    #[test]
    fn channel_read_event_is_targeted_to_reader_only() {
        let uid = Uuid::new_v4();
        let read_event = json!({
            "type": "channel.read",
            "channel_id": Uuid::new_v4(),
            "user_id": uid,
            "last_read_seq": 5,
        });
        assert_eq!(targeted_user_id(&read_event), Some(uid));

        let msg_event = json!({
            "type": "message.created",
            "channel_id": Uuid::new_v4(),
            "user_id": uid,
        });
        assert_eq!(targeted_user_id(&msg_event), None);
    }

    #[test]
    fn hidden_online_privacy_lookup_error_fails_closed_for_all_queried_users() {
        let u1 = Uuid::new_v4();
        let u2 = Uuid::new_v4();

        // Normal Ok result hides only the users returned by the privacy query.
        let ok_hidden =
            resolve_hidden_online_ids(&[u1, u2], Ok(HashSet::from([u1])), "workspace_members");
        assert!(ok_hidden.contains(&u1));
        assert!(!ok_hidden.contains(&u2));

        // Any DB/privacy query error must fail closed by hiding EVERY queried user.
        let err_hidden = resolve_hidden_online_ids(
            &[u1, u2],
            Err(ApiError::Internal(anyhow::anyhow!("db privacy error"))),
            "workspace_presence",
        );
        assert_eq!(err_hidden, HashSet::from([u1, u2]));

        // Empty user slice stays empty even on error.
        let empty_hidden = resolve_hidden_online_ids(
            &[],
            Err(ApiError::Internal(anyhow::anyhow!("db privacy error"))),
            "channel_members",
        );
        assert!(empty_hidden.is_empty());
    }

    #[test]
    fn http_presence_endpoints_never_bypass_fail_closed_privacy_helper() {
        let source = include_str!("api.rs");
        let prod_code = source
            .split("#[cfg(test)]")
            .next()
            .expect("api.rs must have production code before #[cfg(test)]");
        let direct_calls: Vec<&str> = prod_code
            .lines()
            .filter(|line| line.contains("db::hidden_online_user_ids("))
            .collect();
        assert_eq!(
            direct_calls.len(),
            1,
            "every HTTP presence endpoint must call hidden_online_user_ids_fail_closed, found direct calls: {direct_calls:?}"
        );
        // Ensure `patch_preferences` and all other endpoints never fall back to
        // fail-open `unwrap_or((true, ...))` on `db::user_privacy_flags`.
        assert!(
            !prod_code.contains("db::user_privacy_flags")
                || !prod_code
                    .split("db::user_privacy_flags")
                    .skip(1)
                    .any(|tail| tail
                        .chars()
                        .take(120)
                        .collect::<String>()
                        .contains("unwrap_or")),
            "db::user_privacy_flags must never fail open with unwrap_or in production code"
        );
    }

    #[test]
    fn legacy_ws_clients_receive_only_direct_mentions_on_broadcast_message_created() {
        let bob = Uuid::new_v4();
        let carol = Uuid::new_v4();
        let event = json!({
            "type": "message.created",
            "channel_id": Uuid::new_v4(),
            "message": {
                "id": Uuid::new_v4(),
                "mentions": [bob, carol],
            },
            "direct_mentions": [bob],
        });

        let legacy: Value =
            serde_json::from_str(&project_event_for_ws_client(&event, false)).unwrap();
        assert_eq!(legacy["message"]["mentions"], json!([bob]));

        let v2: Value = serde_json::from_str(&project_event_for_ws_client(&event, true)).unwrap();
        assert_eq!(v2["message"]["mentions"], json!([bob, carol]));
        assert_eq!(v2["direct_mentions"], json!([bob]));
    }

    #[test]
    fn ws_revalidation_uses_revalidate_ws_token_so_expired_jwt_never_emits_session_revoked() {
        let source = include_str!("api.rs");
        let prod_code = source
            .split("#[cfg(test)]")
            .next()
            .expect("api.rs must have production code before #[cfg(test)]");
        let direct_auth_checks: Vec<&str> = prod_code
            .lines()
            .filter(|line| line.contains("authenticated_user_id_for_state"))
            .collect();
        assert!(
            direct_auth_checks.is_empty(),
            "WS rechecks must call revalidate_ws_token so expired JWTs emit session_expired instead of session_revoked; found: {direct_auth_checks:?}"
        );
        let recheck_calls = prod_code.matches("revalidate_ws_token(").count();
        assert!(
            recheck_calls >= 2,
            "both version_interval and server.resync must call revalidate_ws_token (found {recheck_calls})"
        );
    }

    #[test]
    fn parse_http_byte_range_handles_standard_suffix_clamping_and_errors() {
        assert_eq!(
            parse_http_byte_range("bytes=0-99", 1000),
            ParsedByteRange::Satisfiable(0, 99)
        );
        assert_eq!(
            parse_http_byte_range("bytes=500-", 1000),
            ParsedByteRange::Satisfiable(500, 999)
        );
        assert_eq!(
            parse_http_byte_range("bytes=500-9999", 1000),
            ParsedByteRange::Satisfiable(500, 999)
        );
        assert_eq!(
            parse_http_byte_range("bytes=-200", 1000),
            ParsedByteRange::Satisfiable(800, 999)
        );
        assert_eq!(
            parse_http_byte_range("bytes=-5000", 1000),
            ParsedByteRange::Satisfiable(0, 999)
        );
        assert_eq!(
            parse_http_byte_range("bytes=1000-1200", 1000),
            ParsedByteRange::Unsatisfiable
        );
        assert_eq!(
            parse_http_byte_range("bytes=-0", 1000),
            ParsedByteRange::Unsatisfiable
        );
        assert_eq!(
            parse_http_byte_range("bytes=0-0", 0),
            ParsedByteRange::Unsatisfiable
        );
        assert_eq!(
            parse_http_byte_range("bytes=0-10, 20-30", 1000),
            ParsedByteRange::Ignore
        );
        assert_eq!(
            parse_http_byte_range("items=0-10", 1000),
            ParsedByteRange::Ignore
        );
        assert_eq!(
            parse_http_byte_range("bytes=50-10", 1000),
            ParsedByteRange::Ignore
        );
    }

    #[test]
    fn web_same_origin_csrf_enforces_triple_stateless_guard() {
        let uri: axum::http::Uri = "/v1/auth/web-session/refresh".parse().unwrap();
        let mut valid = HeaderMap::new();
        valid.insert(WEB_CSRF_CUSTOM_HEADER, HeaderValue::from_static("1"));
        valid.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
        valid.insert(ORIGIN, HeaderValue::from_static("https://app.oarchat.com"));
        valid.insert(HOST, HeaderValue::from_static("app.oarchat.com"));
        assert!(verify_web_same_origin_csrf(&valid, &uri).is_ok());

        // HTTP/2 requests without Host header fall back to request URI authority
        let mut h2_valid = valid.clone();
        h2_valid.remove(HOST);
        let h2_uri: axum::http::Uri = "https://app.oarchat.com/v1/auth/web-session/refresh"
            .parse()
            .unwrap();
        assert!(verify_web_same_origin_csrf(&h2_valid, &h2_uri).is_ok());

        // Multi-header Cookie extraction (HTTP/2 & HTTP/3)
        let mut multi_cookie = HeaderMap::new();
        multi_cookie.append(COOKIE, HeaderValue::from_static("theme=dark"));
        multi_cookie.append(
            COOKIE,
            HeaderValue::from_static("oarchat_rt=tok_h2; other=1"),
        );
        assert_eq!(
            extract_cookie_value(&multi_cookie, "oarchat_rt").as_deref(),
            Some("tok_h2")
        );

        // Cross-site Origin must be rejected
        let mut bad_origin = valid.clone();
        bad_origin.insert(ORIGIN, HeaderValue::from_static("https://evil.example"));
        assert!(verify_web_same_origin_csrf(&bad_origin, &uri).is_err());

        // Cross-site Sec-Fetch-Site must be rejected
        let mut bad_fetch = valid.clone();
        bad_fetch.insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
        assert!(verify_web_same_origin_csrf(&bad_fetch, &uri).is_err());

        // Missing custom header must be rejected
        let mut no_header = valid.clone();
        no_header.remove(WEB_CSRF_CUSTOM_HEADER);
        assert!(verify_web_same_origin_csrf(&no_header, &uri).is_err());

        // Cookie formatting strictly scopes to /v1/auth + HttpOnly + SameSite=Strict
        let cookie = build_web_refresh_cookie("rt_secret", 3600, true).unwrap();
        let s = cookie.to_str().unwrap();
        assert!(s.contains("Path=/v1/auth"));
        assert!(s.contains("HttpOnly"));
        assert!(s.contains("SameSite=Strict"));
        assert!(s.contains("Secure"));
    }

    #[test]
    fn loopback_host_header_rejects_public_hosts_and_malformed_values() {
        let empty_hdrs = HeaderMap::new();
        assert!(is_loopback_host_header(&empty_hdrs));

        for ok_host in [
            "127.0.0.1",
            "127.0.0.1:8080",
            "localhost",
            "LOCALHOST:3000",
            "[::1]",
            "[::1]:8080",
        ] {
            let mut h = HeaderMap::new();
            h.insert(HOST, HeaderValue::from_str(ok_host).unwrap());
            assert!(
                is_loopback_host_header(&h),
                "expected loopback host {ok_host}"
            );
        }
        for bad_host in [
            "",
            "api.oarchat.com",
            "api.oarchat.com:443",
            "10.0.0.1:8080",
            "[::1",
        ] {
            let mut h = HeaderMap::new();
            h.insert(HOST, HeaderValue::from_str(bad_host).unwrap());
            assert!(
                !is_loopback_host_header(&h),
                "expected non-loopback host {bad_host}"
            );
        }
    }

    #[test]
    fn cors_origin_policy_restricts_deployed_envs_to_https_allowlist() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let pool = rt.block_on(async {
            sqlx::postgres::PgPoolOptions::new()
                .connect_lazy("postgres://oarchat:test@127.0.0.1:5432/oarchat")
                .unwrap()
        });
        let (hub, _) = tokio::sync::broadcast::channel(4);
        let (_tx, rx) = watch::channel(false);
        let storage: Arc<dyn crate::storage::Storage> =
            Arc::new(crate::storage::LocalStorage::new(std::env::temp_dir()));

        let make_state = |env: &str, app_url: &str, api_url: &str| {
            let mut st = AppState::with_optional_redis(
                pool.clone(),
                None,
                "test-jwt-secret-0123456789abcdef".to_string(),
                hub.clone(),
                storage.clone(),
                app_url.to_string(),
                true,
                crate::oauth::OAuthConfig::default(),
                rx.clone(),
            )
            .with_public_api_base_url(api_url.to_string());
            st.app_env = env.to_string();
            st
        };

        let extra_origins = vec![
            parse_strict_origin_key("https://site.oarchat.test").unwrap(),
            parse_strict_origin_key("http://legacy.oarchat.test").unwrap(),
        ];
        let extra_hosts = vec!["docs.oarchat.test".to_string()];

        for deployed_env in ["production", "staging"] {
            let st = make_state(
                deployed_env,
                "https://app.oarchat.test",
                "https://api.oarchat.test",
            );
            assert!(is_allowed_cors_origin(
                &st,
                &extra_origins,
                &extra_hosts,
                "https://app.oarchat.test"
            ));
            assert!(is_allowed_cors_origin(
                &st,
                &extra_origins,
                &extra_hosts,
                "https://api.oarchat.test"
            ));
            assert!(is_allowed_cors_origin(
                &st,
                &extra_origins,
                &extra_hosts,
                "https://site.oarchat.test"
            ));
            assert!(is_allowed_cors_origin(
                &st,
                &extra_origins,
                &extra_hosts,
                "https://docs.oarchat.test"
            ));

            assert!(!is_allowed_cors_origin(
                &st,
                &extra_origins,
                &extra_hosts,
                "http://app.oarchat.test"
            ));
            assert!(!is_allowed_cors_origin(
                &st,
                &extra_origins,
                &extra_hosts,
                "http://legacy.oarchat.test"
            ));
            assert!(!is_allowed_cors_origin(
                &st,
                &extra_origins,
                &extra_hosts,
                "http://localhost:5173"
            ));
            assert!(!is_allowed_cors_origin(
                &st,
                &extra_origins,
                &extra_hosts,
                "https://evil.example"
            ));
            assert!(!is_allowed_cors_origin(
                &st,
                &extra_origins,
                &extra_hosts,
                "https://app.oarchat.test.evil.example"
            ));
            assert!(!is_allowed_cors_origin(
                &st,
                &extra_origins,
                &extra_hosts,
                "https://docs.oarchat.test:8443"
            ));
            assert!(!is_allowed_cors_origin(
                &st,
                &extra_origins,
                &extra_hosts,
                "https://app.oarchat.test/path"
            ));
            assert!(!is_allowed_cors_origin(
                &st,
                &extra_origins,
                &extra_hosts,
                "null"
            ));
        }

        let dev = make_state(
            "development",
            "http://127.0.0.1:8080",
            "http://127.0.0.1:8080",
        );
        assert!(is_allowed_cors_origin(
            &dev,
            &extra_origins,
            &extra_hosts,
            "http://localhost:5173"
        ));
        assert!(is_allowed_cors_origin(
            &dev,
            &extra_origins,
            &extra_hosts,
            "http://127.0.0.1:8080"
        ));
        assert!(is_allowed_cors_origin(
            &dev,
            &extra_origins,
            &extra_hosts,
            "http://[::1]:4321"
        ));
        assert!(!is_allowed_cors_origin(
            &dev,
            &extra_origins,
            &extra_hosts,
            "https://evil.example"
        ));
        assert!(!is_allowed_cors_origin(
            &dev,
            &extra_origins,
            &extra_hosts,
            "null"
        ));
    }

    #[test]
    fn project_event_strips_internal_suppressed_user_ids_before_ws_send() {
        let suppressed_uid = Uuid::new_v4();
        let ch_id = Uuid::new_v4();
        let ev = json!({
            "type": "message.created",
            "channel_id": ch_id,
            "message": { "id": Uuid::new_v4(), "mentions": [] },
            "direct_mentions": [],
            "_suppressed_user_ids": [suppressed_uid]
        });
        let wire_v2 = project_event_for_ws_client(&ev, true);
        assert!(!wire_v2.contains("_suppressed_user_ids"));
        let wire_v1 = project_event_for_ws_client(&ev, false);
        assert!(!wire_v1.contains("_suppressed_user_ids"));
    }

    #[test]
    fn ws_projection_redacts_analytics_card_for_guest_and_preserves_for_member() {
        let ev = json!({
            "type": "message.created",
            "channel_id": Uuid::new_v4(),
            "message": {
                "id": Uuid::new_v4(),
                "mentions": [],
                "body": {
                    "text": "",
                    "analytics_card": {
                        "redacted": false,
                        "site_id": "oarchat-web",
                        "site_name": "oarchat.com",
                        "card_kind": "alert",
                        "title": "Secret Traffic Surge",
                        "summary": "ASN 16509 42% IVT · Revenue $99,999"
                    }
                }
            },
            "direct_mentions": []
        });

        let member_wire: Value =
            serde_json::from_str(&project_event_for_ws_client_with_role(&ev, true, false)).unwrap();
        assert_eq!(
            member_wire["message"]["body"]["analytics_card"]["redacted"],
            json!(false)
        );
        assert_eq!(
            member_wire["message"]["body"]["analytics_card"]["title"],
            json!("Secret Traffic Surge")
        );

        let guest_wire_raw = project_event_for_ws_client_with_role(&ev, true, true);
        assert!(!guest_wire_raw.contains("Secret Traffic Surge"));
        assert!(!guest_wire_raw.contains("Revenue $99,999"));
        assert!(!guest_wire_raw.contains("oarchat-web"));
        let guest_wire: Value = serde_json::from_str(&guest_wire_raw).unwrap();
        assert_eq!(
            guest_wire["message"]["body"]["analytics_card"]["redacted"],
            json!(true)
        );
        assert_eq!(
            guest_wire["message"]["body"]["analytics_card"]["card_kind"],
            json!("redacted")
        );
    }

    #[test]
    fn ws_projection_redacts_monitor_card_for_guest_and_preserves_for_member() {
        let ev = json!({
            "type": "message.created",
            "channel_id": Uuid::new_v4(),
            "message": {
                "id": Uuid::new_v4(),
                "mentions": [],
                "body": {
                    "text": "",
                    "monitor_card": {
                        "redacted": false,
                        "node_id": "node-prod-db-01",
                        "node_name": "prod-db-tokyo-01",
                        "region": "Tokyo",
                        "card_kind": "alert",
                        "severity": "crit",
                        "title": "Primary DB Disk 92%",
                        "summary": "10.24.0.12 PostgreSQL NVMe nearly full"
                    }
                }
            },
            "direct_mentions": []
        });

        let member_wire: Value =
            serde_json::from_str(&project_event_for_ws_client_with_role(&ev, true, false)).unwrap();
        assert_eq!(
            member_wire["message"]["body"]["monitor_card"]["redacted"],
            json!(false)
        );
        assert_eq!(
            member_wire["message"]["body"]["monitor_card"]["node_name"],
            json!("prod-db-tokyo-01")
        );

        let guest_wire_raw = project_event_for_ws_client_with_role(&ev, true, true);
        assert!(!guest_wire_raw.contains("prod-db-tokyo-01"));
        assert!(!guest_wire_raw.contains("10.24.0.12"));
        assert!(!guest_wire_raw.contains("Primary DB Disk 92%"));
        let guest_wire: Value = serde_json::from_str(&guest_wire_raw).unwrap();
        assert_eq!(
            guest_wire["message"]["body"]["monitor_card"]["redacted"],
            json!(true)
        );
        assert_eq!(
            guest_wire["message"]["body"]["monitor_card"]["card_kind"],
            json!("redacted")
        );
    }

    #[test]
    fn project_event_scrubs_internal_issue_metadata_for_guest_ws_clients() {
        let ev = json!({
            "type": "issue.upserted",
            "workspace_id": Uuid::new_v4(),
            "channel_id": Uuid::new_v4(),
            "issue": {
                "id": Uuid::new_v4(),
                "key": "OAR-142",
                "title": "Fix reconnect race",
                "status": "in_progress",
                "project_id": Uuid::new_v4(),
                "notebook_note_id": Uuid::new_v4(),
                "notebook_title": "E2EE Secret Spec",
                "source_beacon_node_id": "prod-eu-01"
            }
        });
        let member_wire: Value =
            serde_json::from_str(&project_event_for_ws_client_with_role(&ev, true, false)).unwrap();
        assert_eq!(
            member_wire["issue"]["notebook_title"],
            json!("E2EE Secret Spec")
        );

        let guest_wire_raw = project_event_for_ws_client_with_role(&ev, true, true);
        assert!(!guest_wire_raw.contains("E2EE Secret Spec"));
        assert!(!guest_wire_raw.contains("prod-eu-01"));
        let guest_wire: Value = serde_json::from_str(&guest_wire_raw).unwrap();
        assert!(guest_wire["issue"].get("project_id").is_none());
        assert!(guest_wire["issue"].get("notebook_note_id").is_none());
        assert!(guest_wire["issue"].get("notebook_title").is_none());
        assert!(guest_wire["issue"].get("source_beacon_node_id").is_none());
        assert_eq!(guest_wire["issue"]["key"], json!("OAR-142"));
    }

    #[test]
    fn evaluate_ws_broadcast_routes_issue_events_by_cached_role_without_sql() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let pool = rt.block_on(async {
            sqlx::postgres::PgPoolOptions::new()
                .connect_lazy("postgres://oarchat:test@127.0.0.1:5432/oarchat")
                .unwrap()
        });
        let (hub, _) = tokio::sync::broadcast::channel(4);
        let (_tx, rx) = watch::channel(false);
        let storage: Arc<dyn crate::storage::Storage> =
            Arc::new(crate::storage::LocalStorage::new(std::env::temp_dir()));
        let st = AppState::with_optional_redis(
            pool,
            None,
            "test-jwt-secret-0123456789abcdef".to_string(),
            hub,
            storage,
            "http://127.0.0.1:3000".to_string(),
            true,
            crate::oauth::OAuthConfig::default(),
            rx,
        );
        let uid = Uuid::new_v4();
        let ws_id = Uuid::new_v4();
        let pub_ch = Uuid::new_v4();
        let priv_ch = Uuid::new_v4();

        let mk_issue_ev = |cid: Uuid, kind: &str, status: &str| {
            json!({
                "type": "issue.upserted",
                "workspace_id": ws_id,
                "channel_id": cid,
                "_channel_kind": kind,
                "issue": {
                    "id": Uuid::new_v4(),
                    "key": "OAR-9",
                    "title": "Test",
                    "status": status,
                    "notebook_title": "Internal Spec"
                }
            })
        };

        rt.block_on(async {
            // 1. Member NOT joined to public channel still receives public-channel issue & `_channel_kind` is stripped.
            let empty_ch = RwLock::new(ChannelAccess::default());
            let mut member_ws = WorkspaceAccess::default();
            member_ws.set_role(ws_id, "member".to_string());
            let member_ws = RwLock::new(member_ws);
            let dec_pub = evaluate_ws_broadcast_event(
                mk_issue_ev(pub_ch, "public", "todo"),
                &st,
                uid,
                "tok",
                "hash",
                0,
                None,
                None,
                true,
                &empty_ch,
                &member_ws,
            )
            .await;
            match dec_pub {
                WsBroadcastDecision::Send(raw) => {
                    assert!(!raw.contains("_channel_kind"));
                    assert!(raw.contains("OAR-9"));
                }
                _ => panic!("unjoined member must receive public channel issue.upserted"),
            }

            // 2. Member NOT joined to private channel is dropped.
            let dec_priv_member = evaluate_ws_broadcast_event(
                mk_issue_ev(priv_ch, "private", "todo"),
                &st,
                uid,
                "tok",
                "hash",
                0,
                None,
                None,
                true,
                &empty_ch,
                &member_ws,
            )
            .await;
            assert!(matches!(dec_priv_member, WsBroadcastDecision::Continue));

            // 3. Admin NOT joined to private channel still receives private-channel issue.
            let mut admin_ws = WorkspaceAccess::default();
            admin_ws.set_role(ws_id, "admin".to_string());
            let admin_ws = RwLock::new(admin_ws);
            let dec_priv_admin = evaluate_ws_broadcast_event(
                mk_issue_ev(priv_ch, "private", "todo"),
                &st,
                uid,
                "tok",
                "hash",
                0,
                None,
                None,
                true,
                &empty_ch,
                &admin_ws,
            )
            .await;
            assert!(matches!(dec_priv_admin, WsBroadcastDecision::Send(_)));

            // 4. Guest in allowed channel gets scrubbed normal issue, dropped on triage.
            let guest_ch = RwLock::new(ChannelAccess {
                channels: HashSet::from([pub_ch]),
                version: 1,
            });
            let mut guest_ws = WorkspaceAccess::default();
            guest_ws.set_role(ws_id, "guest".to_string());
            let guest_ws = RwLock::new(guest_ws);
            let dec_guest_ok = evaluate_ws_broadcast_event(
                mk_issue_ev(pub_ch, "public", "todo"),
                &st,
                uid,
                "tok",
                "hash",
                0,
                None,
                None,
                true,
                &guest_ch,
                &guest_ws,
            )
            .await;
            match dec_guest_ok {
                WsBroadcastDecision::Send(raw) => {
                    assert!(!raw.contains("Internal Spec"));
                }
                _ => panic!("guest in channel must receive scrubbed non-triage issue"),
            }
            let dec_guest_triage = evaluate_ws_broadcast_event(
                mk_issue_ev(pub_ch, "public", "triage"),
                &st,
                uid,
                "tok",
                "hash",
                0,
                None,
                None,
                true,
                &guest_ch,
                &guest_ws,
            )
            .await;
            assert!(matches!(dec_guest_triage, WsBroadcastDecision::Continue));
        });
    }

    #[test]
    fn web_return_origin_policy_isolates_web_app_from_api_and_cors_domains() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let pool = rt.block_on(async {
            sqlx::postgres::PgPoolOptions::new()
                .connect_lazy("postgres://oarchat:test@127.0.0.1:5432/oarchat")
                .unwrap()
        });
        let (hub, _) = tokio::sync::broadcast::channel(4);
        let (_tx, rx) = watch::channel(false);
        let storage: Arc<dyn crate::storage::Storage> =
            Arc::new(crate::storage::LocalStorage::new(std::env::temp_dir()));

        let make_state = |env: &str, app_url: &str, api_url: &str| {
            let mut st = AppState::with_optional_redis(
                pool.clone(),
                None,
                "test-jwt-secret-0123456789abcdef".to_string(),
                hub.clone(),
                storage.clone(),
                app_url.to_string(),
                true,
                crate::oauth::OAuthConfig::default(),
                rx.clone(),
            )
            .with_public_api_base_url(api_url.to_string());
            st.app_env = env.to_string();
            st
        };

        let extra_web_origins =
            vec![parse_strict_origin_key("https://cn.app.example.com").unwrap()];
        let cors_extra_origins = vec![parse_strict_origin_key("https://oarchat.example").unwrap()];
        let cors_extra_hosts = vec!["docs.example.com".to_string()];

        // Split-host deployed: app.example.com + api.example.com
        let split = make_state(
            "production",
            "https://app.example.com",
            "https://api.example.com",
        );
        // CORS still permits api/marketing/docs origins, but Web App return_origin strictly excludes them.
        assert!(is_allowed_cors_origin(
            &split,
            &cors_extra_origins,
            &cors_extra_hosts,
            "https://api.example.com"
        ));
        assert!(is_allowed_cors_origin(
            &split,
            &cors_extra_origins,
            &cors_extra_hosts,
            "https://oarchat.example"
        ));
        assert!(is_allowed_web_return_origin(
            &split,
            &extra_web_origins,
            "https://app.example.com"
        ));
        assert!(is_allowed_web_return_origin(
            &split,
            &extra_web_origins,
            "https://cn.app.example.com"
        ));
        assert!(!is_allowed_web_return_origin(
            &split,
            &extra_web_origins,
            "https://api.example.com"
        ));
        assert!(!is_allowed_web_return_origin(
            &split,
            &extra_web_origins,
            "https://oarchat.example"
        ));
        assert!(!is_allowed_web_return_origin(
            &split,
            &extra_web_origins,
            "https://docs.example.com"
        ));
        assert!(!is_allowed_web_return_origin(
            &split,
            &extra_web_origins,
            "http://app.example.com"
        ));
        assert!(!is_allowed_web_return_origin(
            &split,
            &extra_web_origins,
            "http://localhost:5173"
        ));
        assert!(!is_allowed_web_return_origin(
            &split,
            &extra_web_origins,
            "https://evil.example"
        ));

        // Single-domain self-hosting: app_base_url == public_api_base_url works seamlessly.
        let single = make_state(
            "production",
            "https://chat.acme.example",
            "https://chat.acme.example",
        );
        assert!(is_allowed_web_return_origin(
            &single,
            &[],
            "https://chat.acme.example"
        ));
        assert!(!is_allowed_web_return_origin(
            &single,
            &[],
            "https://evil.example"
        ));

        // Dev mode still allows loopback origins while rejecting untrusted remote hosts.
        let dev = make_state(
            "development",
            "http://127.0.0.1:8091",
            "http://127.0.0.1:8091",
        );
        assert!(is_allowed_web_return_origin(
            &dev,
            &[],
            "http://localhost:5173"
        ));
        assert!(!is_allowed_web_return_origin(
            &dev,
            &[],
            "https://evil.example"
        ));
    }

    #[test]
    fn resolve_trusted_web_return_origin_accepts_query_param_and_never_guesses_host() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let pool = rt.block_on(async {
            sqlx::postgres::PgPoolOptions::new()
                .connect_lazy("postgres://oarchat:test@127.0.0.1:5432/oarchat")
                .unwrap()
        });
        let (hub, _) = tokio::sync::broadcast::channel(4);
        let (_tx, rx) = watch::channel(false);
        let storage: Arc<dyn crate::storage::Storage> =
            Arc::new(crate::storage::LocalStorage::new(std::env::temp_dir()));
        let mut st = AppState::with_optional_redis(
            pool,
            None,
            "test-jwt-secret-0123456789abcdef".to_string(),
            hub,
            storage,
            "https://app.example.com".to_string(),
            true,
            crate::oauth::OAuthConfig::default(),
            rx,
        )
        .with_public_api_base_url("https://api.example.com".to_string());
        st.app_env = "production".to_string();

        // Top-level GET with Referrer-Policy: no-referrer (no Origin/Referer, only Host: api.example.com)
        let mut api_host_headers = HeaderMap::new();
        api_host_headers.insert(HOST, HeaderValue::from_static("api.example.com"));
        api_host_headers.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        assert_eq!(
            resolve_trusted_web_return_origin_with_extra(&st, &api_host_headers, None, &[]),
            None
        );

        // Explicit valid `return_origin` query param succeeds even without Origin/Referer.
        assert_eq!(
            resolve_trusted_web_return_origin_with_extra(
                &st,
                &api_host_headers,
                Some("https://app.example.com"),
                &[]
            )
            .as_deref(),
            Some("https://app.example.com")
        );

        // Pure API domain or attacker domain in `return_origin` query param is rejected.
        assert_eq!(
            resolve_trusted_web_return_origin_with_extra(
                &st,
                &api_host_headers,
                Some("https://api.example.com"),
                &[]
            ),
            None
        );
        assert_eq!(
            resolve_trusted_web_return_origin_with_extra(
                &st,
                &api_host_headers,
                Some("https://evil.example"),
                &[]
            ),
            None
        );

        // Valid Referer / Origin are accepted; API Referer is rejected.
        let mut app_ref_headers = HeaderMap::new();
        app_ref_headers.insert(
            REFERER,
            HeaderValue::from_static("https://app.example.com/#/login"),
        );
        assert_eq!(
            resolve_trusted_web_return_origin_with_extra(&st, &app_ref_headers, None, &[])
                .as_deref(),
            Some("https://app.example.com")
        );
        let mut api_ref_headers = HeaderMap::new();
        api_ref_headers.insert(
            REFERER,
            HeaderValue::from_static("https://api.example.com/"),
        );
        assert_eq!(
            resolve_trusted_web_return_origin_with_extra(&st, &api_ref_headers, None, &[]),
            None
        );
    }

    #[test]
    fn callback_web_redirects_revalidate_stored_return_origin() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let pool = rt.block_on(async {
            sqlx::postgres::PgPoolOptions::new()
                .connect_lazy("postgres://oarchat:test@127.0.0.1:5432/oarchat")
                .unwrap()
        });
        let (hub, _) = tokio::sync::broadcast::channel(4);
        let (_tx, rx) = watch::channel(false);
        let storage: Arc<dyn crate::storage::Storage> =
            Arc::new(crate::storage::LocalStorage::new(std::env::temp_dir()));
        let mut st = AppState::with_optional_redis(
            pool,
            None,
            "test-jwt-secret-0123456789abcdef".to_string(),
            hub,
            storage,
            "https://app.example.com".to_string(),
            true,
            crate::oauth::OAuthConfig::default(),
            rx,
        )
        .with_public_api_base_url("https://api.example.com".to_string());
        st.app_env = "production".to_string();

        let id = Uuid::new_v4();
        // OAuth web redirect rejects tampered/stale API or attacker return_origin from DB.
        for bad_origin in [
            Some("https://api.example.com"),
            Some("https://evil.example"),
            Some("http://app.example.com"),
        ] {
            let resp = oauth_web_redirect(&st, bad_origin, "google", id, "handoff=abc123").unwrap();
            assert_eq!(resp.status(), StatusCode::SEE_OTHER);
            let loc = resp.headers().get(LOCATION).unwrap().to_str().unwrap();
            assert!(
                loc.starts_with("https://app.example.com/#/oauth?handoff=abc123"),
                "oauth_web_redirect must fall back to effective_app_base_url, got: {loc}"
            );
        }

        // SSO web redirect also re-validates stored return_origin from DB.
        let sso_resp = render_sso_callback_response(
            &st,
            &HeaderMap::new(),
            sso::SsoCallbackOutcome::Handoff {
                attempt_id: id,
                handoff_code: "deadbeef".repeat(4),
                client_kind: "web".to_string(),
                workspace_slug: "acme".to_string(),
                return_origin: Some("https://api.example.com".to_string()),
            },
        )
        .unwrap();
        assert_eq!(sso_resp.status(), StatusCode::SEE_OTHER);
        let sso_loc = sso_resp.headers().get(LOCATION).unwrap().to_str().unwrap();
        assert!(
            sso_loc.starts_with("https://app.example.com/#/sso?handoff="),
            "render_sso_callback_response must fall back to effective_app_base_url, got: {sso_loc}"
        );

        // MissingHandoffChallenge renders 400 HTML with no-store & no-referrer without creating a user/session.
        let missing_resp = render_sso_callback_response(
            &st,
            &HeaderMap::new(),
            sso::SsoCallbackOutcome::MissingHandoffChallenge,
        )
        .unwrap();
        assert_eq!(missing_resp.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            missing_resp.headers().get(CACHE_CONTROL).unwrap(),
            "no-store"
        );
        assert_eq!(
            missing_resp.headers().get(REFERRER_POLICY).unwrap(),
            "no-referrer"
        );

        // OIDC callback query accepts IdP `error` + `error_description` without requiring `code`.
        let q: SsoOidcCallbackQuery = Query::try_from_uri(
            &"/v1/auth/sso/acme/oidc/callback?error=access_denied&error_description=User+denied&state=s1"
                .parse()
                .unwrap(),
        )
        .expect("deserialize OIDC error callback query")
        .0;
        assert_eq!(q.error.as_deref(), Some("access_denied"));
        assert_eq!(q.state, "s1");
        assert!(q.code.is_empty());

        // SSO error redirect re-validates return_origin and never leaks raw IdP descriptions.
        let err_redir = sso_web_redirect(
            &st,
            Some("https://evil.example"),
            &format!("error=sso_exchange_failed&state={id}"),
        )
        .unwrap();
        assert_eq!(err_redir.status(), StatusCode::SEE_OTHER);
        assert_eq!(
            err_redir.headers().get(LOCATION).unwrap().to_str().unwrap(),
            format!("https://app.example.com/#/sso?error=sso_exchange_failed&state={id}")
        );
    }

    #[tokio::test]
    async fn send_password_reset_checks_recipient_rate_first_and_defers_cooldown_until_enqueue() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://oarchat:test@127.0.0.1:5432/oarchat")
            .unwrap();
        let (hub, _) = tokio::sync::broadcast::channel(4);
        let (_tx, rx) = watch::channel(false);
        let storage: Arc<dyn crate::storage::Storage> =
            Arc::new(crate::storage::LocalStorage::new(std::env::temp_dir()));
        let st = AppState::with_optional_redis(
            pool,
            None,
            "test-jwt-secret-0123456789abcdef".to_string(),
            hub,
            storage,
            "http://127.0.0.1:8091".to_string(),
            false,
            crate::oauth::OAuthConfig::default(),
            rx,
        );

        // Peeking `password_reset_cooldown` multiple times must NOT burn the 60s cooldown token.
        assert!(
            peek_rate(&st, "password_reset_cooldown", "alice@example.com", 1, 60)
                .await
                .allowed
        );
        assert!(
            peek_rate(&st, "password_reset_cooldown", "alice@example.com", 1, 60)
                .await
                .allowed
        );
        // Once enqueue succeeds and cooldown is recorded, subsequent peeks are blocked.
        enforce_rate(&st, "password_reset_cooldown", "alice@example.com", 1, 60)
            .await
            .unwrap();
        assert!(
            !peek_rate(&st, "password_reset_cooldown", "alice@example.com", 1, 60)
                .await
                .allowed
        );

        // Verify ordering inside `send_password_reset`:
        // `password_reset_recipient` < `preflight_password_reset_send` < `enqueue_password_reset_with_limit` < `enforce_rate(..., "password_reset_cooldown", ...)`.
        let src = include_str!("api.rs");
        let prod = src.split("#[cfg(test)]").next().unwrap();
        let fn_body = prod
            .split("raw_ep! { send_password_reset(")
            .nth(1)
            .and_then(|s| s.split("raw_ep! { reset_password(").next())
            .expect("send_password_reset body");
        let pos_recipient = fn_body.find("\"password_reset_recipient\"").unwrap();
        let pos_preflight = fn_body.find("preflight_password_reset_send").unwrap();
        let pos_enqueue = fn_body.find("enqueue_password_reset_with_limit").unwrap();
        let pos_enforce_cd = fn_body
            .find("enforce_rate(&state, \"password_reset_cooldown\"")
            .unwrap();
        assert!(pos_recipient < pos_preflight);
        assert!(pos_preflight < pos_enqueue);
        assert!(pos_enqueue < pos_enforce_cd);
    }

    #[tokio::test]
    async fn verify_uploaded_object_checksum_validates_prefetched_and_streamed_payloads() {
        let dir = tempfile::tempdir().unwrap();
        let storage: Arc<dyn crate::storage::Storage> =
            Arc::new(crate::storage::LocalStorage::new(dir.path().to_path_buf()));
        let payload = b"direct-s3-fallback-payload-0123456789".to_vec();
        let expected_sha = files::checksum_hex(&payload);
        storage.put("obj-check-1", &payload).await.unwrap();

        // Prefetched path
        let prefetched = Bytes::from(payload.clone());
        assert!(
            verify_uploaded_object_checksum(
                &storage,
                "obj-check-1",
                &expected_sha,
                payload.len() as u64,
                Some(&prefetched)
            )
            .await
            .unwrap()
        );
        let tampered = Bytes::from(b"tampered-fallback-payload-0123456789!".to_vec());
        assert!(
            !verify_uploaded_object_checksum(
                &storage,
                "obj-check-1",
                &expected_sha,
                payload.len() as u64,
                Some(&tampered)
            )
            .await
            .unwrap()
        );

        // Streaming fallback path (no prefetched bytes)
        assert!(
            verify_uploaded_object_checksum(
                &storage,
                "obj-check-1",
                &expected_sha,
                payload.len() as u64,
                None
            )
            .await
            .unwrap()
        );
        let wrong_sha = files::checksum_hex(b"different-content");
        assert!(
            !verify_uploaded_object_checksum(
                &storage,
                "obj-check-1",
                &wrong_sha,
                payload.len() as u64,
                None
            )
            .await
            .unwrap()
        );
        // Size overflow guard rejects objects exceeding expected_size
        assert!(
            !verify_uploaded_object_checksum(
                &storage,
                "obj-check-1",
                &expected_sha,
                (payload.len() - 1) as u64,
                None
            )
            .await
            .unwrap()
        );
    }

    #[test]
    fn bytes_range_file_response_sanitizes_active_filename_on_fallback_not_transcoded_webp() {
        // Fallback path passes `Some(&file.name)` so disguised active extensions downgrade to attachment.
        let fallback = bytes_range_file_response(
            Bytes::from_static(b"<svg onload=alert(1)/>"),
            "image/png",
            Some("fallback"),
            None,
            Some("evil.svg."),
        );
        assert_eq!(
            fallback.headers().get(CONTENT_TYPE).unwrap(),
            "application/octet-stream"
        );
        assert!(
            fallback
                .headers()
                .get(CONTENT_DISPOSITION)
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("attachment;")
        );

        // Transcoded WebP thumbnails pass `None` and stay inline image/webp.
        let webp = bytes_range_file_response(
            Bytes::from_static(b"RIFF\x00\x00\x00\x00WEBP"),
            "image/webp",
            Some("generated"),
            None,
            None,
        );
        assert_eq!(webp.headers().get(CONTENT_TYPE).unwrap(), "image/webp");
        assert_eq!(webp.headers().get(CONTENT_DISPOSITION).unwrap(), "inline");
    }

    #[tokio::test]
    async fn ws_broadcast_blocks_message_ephemeral_for_unallowed_channel() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://oarchat:test@127.0.0.1:5432/oarchat")
            .unwrap();
        let (hub, _) = tokio::sync::broadcast::channel(4);
        let (_tx, rx) = watch::channel(false);
        let storage: Arc<dyn crate::storage::Storage> =
            Arc::new(crate::storage::LocalStorage::new(std::env::temp_dir()));
        let st = AppState::with_optional_redis(
            pool,
            None,
            "test-jwt-secret-0123456789abcdef".to_string(),
            hub,
            storage,
            "http://127.0.0.1:8091".to_string(),
            false,
            crate::oauth::OAuthConfig::default(),
            rx,
        );
        let uid = Uuid::new_v4();
        let allowed_ch = Uuid::new_v4();
        let foreign_ch = Uuid::new_v4();
        let allowed = RwLock::new(ChannelAccess {
            channels: HashSet::from([allowed_ch]),
            version: 1,
        });
        let workspaces = RwLock::new(WorkspaceAccess {
            workspaces: HashSet::new(),
            roles: std::collections::HashMap::new(),
            version: 1,
        });

        // Spoofed `message.ephemeral` targeting `uid` in a channel NOT in `allowed.channels` MUST be dropped (#5)
        let foreign_ev = json!({
            "type": "message.ephemeral",
            "id": Uuid::new_v4(),
            "channel_id": foreign_ch,
            "target_user_id": uid,
            "sender_name": "EvilBot",
            "text": "Cross-workspace spoof",
            "created_at": Utc::now(),
        });
        let dec = evaluate_ws_broadcast_event(
            foreign_ev,
            &st,
            uid,
            "tok",
            "hash",
            0,
            None,
            None,
            true,
            &allowed,
            &workspaces,
        )
        .await;
        assert!(matches!(dec, WsBroadcastDecision::Continue));

        // Legitimate `message.ephemeral` in an allowed channel MUST pass through
        let ok_ev = json!({
            "type": "message.ephemeral",
            "id": Uuid::new_v4(),
            "channel_id": allowed_ch,
            "target_user_id": uid,
            "sender_name": "GoodBot",
            "text": "Legitimate ephemeral",
            "created_at": Utc::now(),
        });
        let dec_ok = evaluate_ws_broadcast_event(
            ok_ev,
            &st,
            uid,
            "tok",
            "hash",
            0,
            None,
            None,
            true,
            &allowed,
            &workspaces,
        )
        .await;
        assert!(matches!(dec_ok, WsBroadcastDecision::Send(_)));
    }

    #[tokio::test]
    async fn check_ip_blacklist_fails_closed_for_unresolved_and_unknown_when_non_empty() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://oarchat:oarchat@127.0.0.1:1/oarchat")
            .unwrap();
        let (hub, _) = tokio::sync::broadcast::channel(4);
        let (_tx, rx) = watch::channel(false);
        let storage: Arc<dyn crate::storage::Storage> =
            Arc::new(crate::storage::LocalStorage::new(std::env::temp_dir()));
        let st = AppState::with_optional_redis(
            pool,
            None,
            "test-jwt-secret-0123456789abcdef".to_string(),
            hub,
            storage,
            "http://127.0.0.1:8091".to_string(),
            false,
            crate::oauth::OAuthConfig::default(),
            rx,
        );

        // With empty blacklist, unresolved/unknown IPs are allowed (preserving normal proxy traffic).
        assert!(check_ip_blacklist(&st, "unknown").is_ok());
        assert!(check_ip_blacklist(&st, "unresolved").is_ok());
        assert!(check_ip_blacklist(&st, "unresolved:10.0.0.2").is_ok());

        // Partitioned rate-limit key uses INTERNAL_PEER_IP_HDR without polluting audit::client_ip.
        let mut unresolved_hdrs = HeaderMap::new();
        unresolved_hdrs.insert(INTERNAL_PEER_IP_HDR, HeaderValue::from_static("10.0.0.2"));
        assert_eq!(audit::client_ip(&unresolved_hdrs), None);
        assert_eq!(request_ip(&unresolved_hdrs), "unresolved:10.0.0.2");

        // Once ip_blacklist is non-empty, unresolved/unknown IPs MUST fail closed with ip_blocked.
        let mut next_snap = (*st.runtime.load_full()).clone();
        next_snap.ratelimit.ip_blacklist = vec!["203.0.113.0/24".to_string()];
        st.runtime.store(Arc::new(next_snap));

        for candidate in ["unknown", "unresolved", "unresolved:127.0.0.1", ""] {
            let err = check_ip_blacklist(&st, candidate).unwrap_err();
            assert_eq!(
                err.code(),
                "ip_blocked",
                "candidate `{candidate}` must fail closed"
            );
        }
        assert!(check_ip_blacklist(&st, "198.51.100.7").is_ok());
        assert!(check_ip_blacklist(&st, "203.0.113.99").is_err());
    }
}
