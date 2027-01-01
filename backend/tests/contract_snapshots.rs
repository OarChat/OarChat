#![recursion_limit = "256"]

use chrono::{TimeZone, Utc};
use oarchat_protocol::exports::{
    CreateChannelExportRequest, CreatePersonalExportRequest, CreateSiemTokenRequest,
    CreateWorkspaceExportRequest, CreatedSiemTokenDto, ExportConsentRemindResponse,
    ExportDownloadUrlResponse, ExportJobDto, PersonalExportsResponse, SiemTokenDto,
    WorkspaceExportConsentSummaryDto, WorkspaceExportsResponse,
};
use oarchat_protocol::imports::{
    ImportChannelOverride, ImportChannelPreviewDto, ImportJobDto, ImportMemberOverride,
    ImportMemberPreviewDto, ImportPreviewResponse, ImportReportResponse, ImportSkippedItemDto,
    ImportTeamPreviewDto, PreviewImportRequest, StartImportRequest, WorkspaceImportsResponse,
};
use oarchat_protocol::issues::IssueDto;
use oarchat_protocol::notebook::{
    NotebookBlobDto, NotebookCardDto, NotebookChannelMemberKeysResponse, NotebookFolderDto,
    NotebookListResponse, NotebookMemberKeyDto, NotebookNoteDto, NotebookNoteEnvelopeDto,
    NotebookVaultDto,
};
use oarchat_protocol::support::{
    PublicSupportAgentSummaryDto, PublicSupportMessageDto, PublicSupportMessagesResponse,
    PublicSupportWidgetConfigDto, SupportAgentDto, SupportConfigDto, SupportMessageDto,
    SupportPageTrailItem, SupportRoutingMode, SupportSenderKind, SupportSessionDto,
    SupportSessionStatus, SupportSessionsResponse, SupportWidgetPosition,
};
use oarchat_protocol::{
    AnalyticsCardDto, AnalyticsOverviewPrevDto, AnalyticsOverviewResponse, AnalyticsSeriesPointDto,
    AnalyticsSiteDto,
};
use oarchat_server::billing::{
    BillingOfferDto, BillingPortalResponse, BillingSubscriptionDto, BillingUsageDto,
    CreateBillingCheckoutResponse, WorkspaceBillingDto, entitlements_for_plan,
};
use oarchat_server::models::{
    AttachmentRequest, AuthResponse, ChannelDto, ChannelLastMessagePreviewDto,
    ChannelParticipantDto, ClearChannelHistoryResponse, CompleteFileUploadRequest,
    CompleteFileUploadResponse, CreatedGuestResponse, CreatedWorkspaceInviteDto,
    EmailInviteFailureDto, FileDownloadUrlResponse, GuestChannelSummaryDto, InvitePreviewDto,
    MarkAllThreadsReadResponse, MessageBody, MessageDto, MessagePageDto,
    PasswordChangeCodeResponse, PresignFileResponse, PushDeviceDto, ReactionDto, ReactionResponse,
    ReadReceiptDto, RefreshTokenResponse, RegisterPushDeviceRequest, SearchResponse,
    SendEmailInvitesResponseDto, ThreadReadCursorDto, ThreadReadReceiptDto, ThreadSummaryDto,
    UnregisterPushDeviceRequest, UserDto, UserSessionDto, WorkspaceDto, WorkspaceGuestDto,
    WorkspaceInviteDto, WsClientMessage, WsServerEvent,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use uuid::Uuid;

fn contracts_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace root")
        .join("contracts")
}

fn assert_or_write_snapshot(file_name: &str, value: &Value) {
    let dir = contracts_dir();
    std::fs::create_dir_all(&dir).expect("create contracts dir");
    let path = dir.join(file_name);
    let rendered = format!("{}\n", serde_json::to_string_pretty(value).unwrap());

    if std::env::var("UPDATE_CONTRACTS").as_deref() == Ok("1") || !path.exists() {
        std::fs::write(&path, &rendered).expect("write contract snapshot");
    }

    let on_disk = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
    let normalized_disk = on_disk.replace("\r\n", "\n");
    assert_eq!(
        normalized_disk,
        rendered,
        "Contract snapshot {} is out of date. Run `UPDATE_CONTRACTS=1 cargo test --test contract_snapshots` and update oarchat-protocol / NSH client handlers.",
        path.display()
    );
}

fn sample_ids() -> (Uuid, Uuid, Uuid, Uuid, Uuid, Uuid) {
    (
        Uuid::parse_str("11111111-1111-4111-8111-111111111111").unwrap(), // user1
        Uuid::parse_str("22222222-2222-4222-8222-222222222222").unwrap(), // user2
        Uuid::parse_str("33333333-3333-4333-8333-333333333333").unwrap(), // workspace
        Uuid::parse_str("44444444-4444-4444-8444-444444444444").unwrap(), // channel
        Uuid::parse_str("55555555-5555-4555-8555-555555555555").unwrap(), // message
        Uuid::parse_str("66666666-6666-4666-8666-666666666666").unwrap(), // client_msg / file
    )
}

fn sample_message() -> MessageDto {
    let (user1, user2, _ws, channel, msg_id, client_id) = sample_ids();
    let ts = Utc.with_ymd_and_hms(2026, 12, 6, 12, 0, 0).unwrap();
    MessageDto {
        id: msg_id,
        channel_id: channel,
        parent_id: None,
        sender_id: user1,
        sender_name: "Alice".to_string(),
        webhook: false,
        seq: 7,
        body: json!({
            "text": "@Bob 请确认契约快照",
            "attachments": [{
                "file_id": client_id,
                "name": "spec.pdf",
                "mime": "application/pdf",
                "size": 2048
            }]
        }),
        client_msg_id: client_id,
        created_at: ts,
        edited_at: None,
        reactions: vec![ReactionDto {
            emoji: "👍".to_string(),
            count: 2,
            mine: true,
        }],
        mentions: vec![user2],
        reply_count: 1,
        rank: None,
        pinned: false,
        saved: false,
    }
}

#[test]
fn websocket_protocol_contracts_roundtrip_and_match_snapshot() {
    let (user1, user2, workspace, channel, msg_id, client_id) = sample_ids();
    let ts = Utc.with_ymd_and_hms(2026, 12, 6, 12, 0, 0).unwrap();
    let msg = sample_message();
    let mut edited_msg = msg.clone();
    edited_msg.body = json!({ "text": "已更新的契约消息" });
    edited_msg.edited_at = Some(Utc.with_ymd_and_hms(2026, 12, 6, 12, 5, 0).unwrap());
    edited_msg.reactions[0].mine = false;

    let server_events = vec![
        WsServerEvent::Hello {
            user_id: user1,
            channels: vec![channel],
        },
        WsServerEvent::MessageAck {
            client_msg_id: client_id,
            message_id: msg_id,
            channel_id: channel,
            seq: 7,
            created_at: ts,
            parent_reply_count: None,
        },
        WsServerEvent::MessageCreated {
            channel_id: channel,
            message: Box::new(msg),
            direct_mentions: vec![user2],
            parent_reply_count: None,
        },
        WsServerEvent::MessageEphemeral {
            id: msg_id,
            channel_id: channel,
            target_user_id: user1,
            sender_name: "OarChat".to_string(),
            icon_emoji: Some("⚡".to_string()),
            text: "仅你可见的临时回执".to_string(),
            card: None,
            created_at: ts,
        },
        WsServerEvent::MessageUpdated {
            channel_id: channel,
            message: Box::new(edited_msg),
        },
        WsServerEvent::MessageDeleted {
            channel_id: channel,
            message_id: msg_id,
            parent_id: None,
            parent_reply_count: None,
        },
        WsServerEvent::ReactionUpdated {
            channel_id: channel,
            message_id: msg_id,
            reactions: vec![ReactionDto {
                emoji: "👍".to_string(),
                count: 2,
                mine: false,
            }],
            user_id: user2,
            emoji: "👍".to_string(),
            active: true,
        },
        WsServerEvent::ChannelRead {
            channel_id: channel,
            user_id: user1,
            last_read_seq: 7,
        },
        WsServerEvent::ThreadRead {
            root_message_id: msg_id,
            user_id: user1,
            last_read_seq: 9,
        },
        WsServerEvent::ChannelRevoked {
            channel_id: channel,
            user_id: user1,
            target_user_id: Some(user1),
        },
        WsServerEvent::ChannelGranted {
            channel_id: Some(channel),
            workspace_id: Some(workspace),
            target_user_id: user1,
            channel_kind: None,
            notify_level: None,
        },
        WsServerEvent::WorkspaceRevoked {
            workspace_id: workspace,
            target_user_id: user1,
        },
        WsServerEvent::WorkspaceUpdated {
            workspace_id: workspace,
            workspace: WorkspaceDto {
                id: workspace,
                name: "Acme Labs".to_string(),
                slug: "acme-studio".to_string(),
                version: 2,
            },
        },
        WsServerEvent::ChannelsSync {
            workspace_id: workspace,
            target_user_id: user1,
        },
        WsServerEvent::ChannelsSynced {
            channels: vec![channel],
        },
        WsServerEvent::PresenceUpdate {
            workspace_id: workspace,
            user_id: user2,
            status: "online".to_string(),
            last_seen: ts,
        },
        WsServerEvent::UserProfileUpdated {
            workspace_id: Some(workspace),
            target_user_id: None,
            user_id: user1,
            display_name: "Alice".to_string(),
            avatar_file_id: Some(client_id),
            title: Some("Design System".to_string()),
            profile_version: 2,
        },
        WsServerEvent::SessionRevoked {
            target_user_id: Some(user1),
            min_token_version: Some(2),
            token_hash: None,
            session_id: None,
            reason: "password_changed".to_string(),
        },
        WsServerEvent::Typing {
            channel_id: channel,
            user_id: user2,
            user_name: "Bob".to_string(),
        },
        WsServerEvent::NotebookVaultUpdated {
            target_user_id: user1,
            vault_version: 2,
        },
        WsServerEvent::NotebookFoldersUpdated {
            workspace_id: workspace,
            target_user_id: user1,
        },
        WsServerEvent::NotebookNoteUpserted {
            workspace_id: workspace,
            channel_id: Some(channel),
            target_user_id: None,
            note_id: msg_id,
            version: 3,
            updated_at: ts,
        },
        WsServerEvent::NotebookNoteDeleted {
            workspace_id: workspace,
            channel_id: None,
            target_user_id: Some(user1),
            note_id: msg_id,
        },
        WsServerEvent::SupportConfigUpdated {
            workspace_id: workspace,
            enabled: true,
            target_user_id: Some(user1),
        },
        WsServerEvent::SupportSessionUpserted {
            workspace_id: workspace,
            session_id: msg_id,
            status: "open".to_string(),
            assignee_id: Some(user1),
            unread_count: 1,
            visitor_online: Some(true),
            current_page: Some("/pricing".to_string()),
            target_user_id: Some(user1),
        },
        WsServerEvent::SupportMessageCreated {
            workspace_id: workspace,
            session_id: msg_id,
            message: Box::new(SupportMessageDto {
                id: client_id,
                session_id: msg_id,
                workspace_id: workspace,
                sender_kind: SupportSenderKind::Visitor,
                agent_user_id: None,
                author_name: "Alice Visitor".to_string(),
                body: "Hello support".to_string(),
                attachments: Vec::new(),
                mentioned_user_ids: Vec::new(),
                is_internal: false,
                created_at: ts,
            }),
            target_user_id: Some(user1),
        },
        WsServerEvent::IssueUpserted {
            workspace_id: workspace,
            channel_id: Some(channel),
            issue: Box::new(IssueDto {
                id: msg_id,
                workspace_id: workspace,
                number: 1,
                key: "OAR-1".to_string(),
                title: "Sync contract snapshot".to_string(),
                description: "Ensure realtime issue events match schema".to_string(),
                status: "todo".to_string(),
                priority: "high".to_string(),
                assignee_id: Some(user1),
                assignee_name: Some("Alice".to_string()),
                creator_id: Some(user1),
                creator_name: "Alice".to_string(),
                channel_id: Some(channel),
                channel_name: Some("engineering".to_string()),
                project_id: None,
                cycle_id: None,
                cycle_name: None,
                labels: vec!["bug".to_string()],
                source_type: Some("chat".to_string()),
                source_label: Some("#engineering".to_string()),
                source_quote: None,
                source_message_id: Some(msg_id),
                source_beacon_node_id: None,
                source_support_session_id: None,
                notebook_note_id: None,
                notebook_title: None,
                git_branch: "fix/oar-1-sync-contract-snapshot".to_string(),
                git_branch_custom: false,
                pr_ref: None,
                card_message_id: None,
                snoozed_until: None,
                subtasks: Vec::new(),
                activities: Vec::new(),
                created_at: ts,
                updated_at: ts,
            }),
        },
        WsServerEvent::IssueDeleted {
            workspace_id: workspace,
            channel_id: Some(channel),
            issue_id: msg_id,
        },
        WsServerEvent::Pong,
        WsServerEvent::Error {
            code: "rate_limited".to_string(),
            message: "请求过于频繁，请稍后再试".to_string(),
            client_msg_id: Some(client_id),
        },
    ];

    let covered_types: Vec<&str> = server_events
        .iter()
        .map(WsServerEvent::event_type)
        .collect();
    assert_eq!(
        covered_types.as_slice(),
        WsServerEvent::ALL_EVENT_TYPES,
        "every WsServerEvent::ALL_EVENT_TYPES entry must have a canonical sample"
    );

    for event in &server_events {
        let raw = serde_json::to_string(event).unwrap();
        let decoded: WsServerEvent = serde_json::from_str(&raw).unwrap();
        assert_eq!(&decoded, event);
    }

    let client_messages = vec![
        WsClientMessage::MessageSend {
            client_msg_id: client_id,
            channel_id: channel,
            parent_id: None,
            body: MessageBody {
                text: "hello over ws".to_string(),
                attachments: Some(vec![AttachmentRequest {
                    file_id: client_id,
                    name: "spec.pdf".to_string(),
                    mime: "application/pdf".to_string(),
                    size: 2048,
                }]),
                blocks: None,
                mention_user_ids: Vec::new(),
                mention_all: false,
                reply_to_message_id: None,
                meeting: None,
                notebook_card: None,
                card: None,
                internal_only: false,
            },
        },
        WsClientMessage::TypingStart {
            channel_id: channel,
        },
        WsClientMessage::ChannelsSync,
        WsClientMessage::Ping,
    ];

    for client_msg in &client_messages {
        let raw = serde_json::to_string(client_msg).unwrap();
        let decoded: WsClientMessage = serde_json::from_str(&raw).unwrap();
        assert_eq!(&decoded, client_msg);
    }

    let snapshot = json!({
        "server_event_types": WsServerEvent::ALL_EVENT_TYPES,
        "server_events": server_events,
        "client_message_types": ["message.send", "typing.start", "channels.sync", "ping"],
        "client_messages": client_messages,
    });
    assert_or_write_snapshot("ws_events.json", &snapshot);
}

#[test]
fn every_ws_event_type_in_api_rs_is_registered_in_ws_server_event() {
    let api_src = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join("api.rs"),
    )
    .expect("read src/api.rs");

    let registered: BTreeSet<&str> = WsServerEvent::ALL_EVENT_TYPES.iter().copied().collect();
    for line in api_src.lines() {
        let trimmed = line.trim();
        // Match `"type": "<event>"` inside JSON literals.
        if let Some(rest) = trimmed.strip_prefix("\"type\": \"")
            && let Some(end) = rest.find('"')
        {
            let event_name = &rest[..end];
            if matches!(event_name, "server.resync" | "_ws_role_changed") {
                continue; // Internal hub-only control signals, never sent as wire frames.
            }
            assert!(
                registered.contains(event_name),
                "Unregistered WebSocket event type `{event_name}` found in src/api.rs! Add it to oarchat_protocol::WsServerEvent and oarchat_core::AppEngine."
            );
        }
    }
}

#[test]
fn http_rest_dto_contracts_match_snapshot() {
    let (user1, user2, workspace, channel, msg_id, file_id) = sample_ids();
    let ts = Utc.with_ymd_and_hms(2026, 12, 6, 12, 0, 0).unwrap();

    let user = UserDto {
        id: user1,
        email: "alice@oarchat.com".to_string(),
        display_name: "Alice".to_string(),
        email_verified: true,
        avatar_file_id: Some(file_id),
        title: Some("Principal".to_string()),
        profile_version: 2,
    };
    let ws = WorkspaceDto {
        id: workspace,
        name: "Acme Studio".to_string(),
        slug: "acme-studio".to_string(),
        version: 1,
    };
    let public_channel = ChannelDto {
        id: channel,
        workspace_id: workspace,
        name: "general".to_string(),
        topic: "团队公告与架构同步".to_string(),
        kind: "public".to_string(),
        created_by: Some(user1),
        can_manage: true,
        is_default: true,
        last_seq: 7,
        last_read_seq: 6,
        unread_count: 1,
        unread_mention_count: 1,
        pinned_count: 1,
        last_message_at: Some(ts),
        last_message_preview: Some(ChannelLastMessagePreviewDto {
            seq: 7,
            sender_id: Some(user1),
            sender_name: "Alice".to_string(),
            text: "@Bob 请确认契约快照".to_string(),
            attachment_kind: Some("file".to_string()),
            attachment_count: 1,
        }),
        participants: vec![],
        cleared_before_seq: 0,
        is_group_dm: false,
    };
    let dm_channel = ChannelDto {
        id: Uuid::parse_str("77777777-7777-4777-8777-777777777777").unwrap(),
        workspace_id: workspace,
        name: "dm-alice-bob".to_string(),
        topic: "核心研发三人组".to_string(),
        kind: "direct".to_string(),
        created_by: None,
        can_manage: false,
        is_default: false,
        last_seq: 3,
        last_read_seq: 3,
        unread_count: 0,
        unread_mention_count: 0,
        pinned_count: 0,
        last_message_at: Some(ts),
        last_message_preview: Some(ChannelLastMessagePreviewDto {
            seq: 3,
            sender_id: Some(user2),
            sender_name: "Bob".to_string(),
            text: "刚才测了下，现在后台切回来不掉线了".to_string(),
            attachment_kind: None,
            attachment_count: 0,
        }),
        participants: vec![
            ChannelParticipantDto {
                id: user1,
                display_name: "Alice".to_string(),
                online: true,
                avatar_file_id: Some(file_id),
                title: Some("Principal".to_string()),
                status: None,
                profile_version: 2,
            },
            ChannelParticipantDto {
                id: user2,
                display_name: "Bob".to_string(),
                online: false,
                avatar_file_id: None,
                title: Some("Staff Client".to_string()),
                status: Some(json!({ "emoji": "🎯", "text": "Reviewing PR" })),
                profile_version: 1,
            },
        ],
        cleared_before_seq: 0,
        is_group_dm: false,
    };
    let msg = sample_message();
    let mut search_msg = msg.clone();
    search_msg.rank = Some(0.875);

    let session_id = Uuid::parse_str("bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb").unwrap();
    let access_expires_at = Utc.with_ymd_and_hms(2026, 12, 6, 13, 0, 0).unwrap();
    let refresh_expires_at = Utc.with_ymd_and_hms(2027, 1, 5, 12, 0, 0).unwrap();
    let auth_response = AuthResponse {
        token: "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.contract.signature".to_string(),
        refresh_token: "oart_contract_refresh_token_sample_0123456789".to_string(),
        session_id,
        expires_at: access_expires_at,
        refresh_expires_at,
        user: user.clone(),
        workspaces: vec![ws.clone()],
    };
    let refresh_token_response = RefreshTokenResponse {
        token: "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.contract.refreshed".to_string(),
        refresh_token: "oart_contract_refresh_token_rotated_9876543210".to_string(),
        session_id,
        expires_at: Utc.with_ymd_and_hms(2026, 12, 6, 14, 0, 0).unwrap(),
        refresh_expires_at: Utc.with_ymd_and_hms(2027, 1, 5, 13, 0, 0).unwrap(),
    };
    let user_sessions = vec![UserSessionDto {
        id: session_id,
        device_name: "MacBook Pro · macOS".to_string(),
        platform: "macos".to_string(),
        last_ip: Some("203.0.113.10".to_string()),
        created_at: ts,
        last_used_at: ts,
        expires_at: refresh_expires_at,
        current: true,
    }];
    let message_page = MessagePageDto {
        messages: vec![msg],
        has_more: true,
    };
    let reaction_response = ReactionResponse {
        message_id: msg_id,
        channel_id: channel,
        reactions: vec![ReactionDto {
            emoji: "👍".to_string(),
            count: 2,
            mine: true,
        }],
    };
    let read_receipt = ReadReceiptDto {
        channel_id: channel,
        user_id: user1,
        last_read_seq: 7,
    };
    let presign = PresignFileResponse {
        file_id,
        upload_url: format!("/v1/files/{file_id}/content"),
        expires_at: Utc.with_ymd_and_hms(2026, 12, 6, 12, 15, 0).unwrap(),
        direct_upload_url: None,
        direct_upload_lease: None,
        direct_upload_headers: None,
        instant_reused: false,
        width: None,
        height: None,
        thumbhash: None,
        has_thumbnail: false,
    };
    let direct_lease = Uuid::parse_str("77777777-7777-4777-8777-777777777777").unwrap();
    let presign_direct = PresignFileResponse {
        file_id,
        upload_url: format!("/v1/files/{file_id}/content"),
        expires_at: Utc.with_ymd_and_hms(2026, 12, 6, 12, 15, 0).unwrap(),
        direct_upload_url: Some(format!(
            "https://s3.example.com/oarchat/{file_id}-{direct_lease}?X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-SignedHeaders=content-length%3Bhost%3Bx-amz-checksum-sha256&X-Amz-Signature=deadbeef"
        )),
        direct_upload_lease: Some(direct_lease),
        direct_upload_headers: Some(BTreeMap::from([
            ("content-type".to_string(), "image/png".to_string()),
            (
                "x-amz-checksum-sha256".to_string(),
                "47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=".to_string(),
            ),
        ])),
        instant_reused: false,
        width: None,
        height: None,
        thumbhash: None,
        has_thumbnail: false,
    };
    let complete_file_upload_request = CompleteFileUploadRequest {
        lease: direct_lease,
        width: Some(1280),
        height: Some(720),
    };
    let complete_file_upload_response = CompleteFileUploadResponse {
        ok: true,
        file_id,
        size: 1024,
        checksum: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".to_string(),
        width: Some(1280),
        height: Some(720),
        thumbhash: Some("34IBBICXmGeIh4h3iIB4h7BweA==".to_string()),
    };
    let file_download_url_direct = FileDownloadUrlResponse {
        file_id,
        fallback_url: format!("/v1/files/{file_id}"),
        direct_url: Some(format!(
            "https://oarchat-1250000000.cos.ap-guangzhou.myqcloud.com/{file_id}?X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Expires=1800&X-Amz-Signature=deadbeef"
        )),
        expires_at: Some(Utc.with_ymd_and_hms(2026, 12, 6, 12, 30, 0).unwrap()),
    };
    let file_download_url_fallback = FileDownloadUrlResponse {
        file_id,
        fallback_url: format!("/v1/files/{file_id}"),
        direct_url: None,
        expires_at: None,
    };
    let search_response = SearchResponse {
        messages: vec![search_msg],
        total: 1,
    };
    let invite_id = Uuid::parse_str("88888888-8888-4888-8888-888888888888").unwrap();
    let email_invite_id = Uuid::parse_str("99999999-9999-4999-8999-999999999999").unwrap();
    let workspace_invite = WorkspaceInviteDto {
        id: invite_id,
        role: "member".to_string(),
        created_by: user1,
        creator_name: Some("Alice".to_string()),
        created_at: ts,
        expires_at: Utc.with_ymd_and_hms(2026, 12, 13, 12, 0, 0).unwrap(),
        max_uses: 20,
        used_count: 2,
        revoked_at: None,
        code: Some("F5D2PUGT".to_string()),
        invite_url: Some("https://app.oarchat.com/invite/F5D2PUGT".to_string()),
        target_email: None,
        note: Some("Design team onboarding".to_string()),
        last_sent_at: None,
    };
    let created_workspace_invite = CreatedWorkspaceInviteDto {
        code: "F5D2PUGT".to_string(),
        invite_url: "https://app.oarchat.com/invite/F5D2PUGT".to_string(),
        invite: workspace_invite,
    };
    let invite_preview = InvitePreviewDto {
        code: "F5D2PUGT".to_string(),
        workspace_name: "Acme Studio".to_string(),
        workspace_slug: "acme-studio".to_string(),
        member_count: 5,
        inviter_name: Some("Alice".to_string()),
        role: "member".to_string(),
        expires_at: Utc.with_ymd_and_hms(2026, 12, 13, 12, 0, 0).unwrap(),
        email_restricted: false,
    };
    let send_email_invites_response = SendEmailInvitesResponseDto {
        sent: vec![WorkspaceInviteDto {
            id: email_invite_id,
            role: "member".to_string(),
            created_by: user1,
            creator_name: Some("Alice".to_string()),
            created_at: ts,
            expires_at: Utc.with_ymd_and_hms(2026, 12, 13, 12, 0, 0).unwrap(),
            max_uses: 1,
            used_count: 0,
            revoked_at: None,
            code: Some("ABCD2345".to_string()),
            invite_url: Some("https://app.oarchat.com/invite/ABCD2345".to_string()),
            target_email: Some("bob@oarchat.com".to_string()),
            note: Some("Welcome aboard".to_string()),
            last_sent_at: Some(ts),
        }],
        failed: vec![EmailInviteFailureDto {
            email: "bad-email".to_string(),
            code: "invalid_email".to_string(),
            message: "邮箱格式不正确".to_string(),
        }],
        mail_ready: true,
    };

    let billing_sub_id = Uuid::parse_str("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa").unwrap();
    let workspace_billing = WorkspaceBillingDto {
        workspace_id: workspace,
        plan_tier: "team".to_string(),
        raw_plan_tier: "team".to_string(),
        founding_lock: true,
        founding_lock_cap: 100,
        founding_lock_claimed: 12,
        founding_lock_remaining: 88,
        billing_enabled: true,
        self_hosted_unrestricted: false,
        provider: "waffo".to_string(),
        environment: "test".to_string(),
        can_manage_billing: true,
        free_storage_gb: 5,
        free_max_file_mb: 20,
        lifecycle_status: "active".to_string(),
        trial_ends_at: None,
        grace_ends_at: None,
        frozen_at: None,
        cleanup_warned_at: None,
        storage_cleaned_at: None,
        trial_invite_daily_limit: 20,
        usage: BillingUsageDto {
            active_members: 14,
            seat_limit: None,
            storage_used_bytes: 256 * 1024 * 1024,
            base_storage_quota_bytes: 100 * 1024 * 1024 * 1024,
            extra_storage_packs: 1,
            extra_storage_pack_gb: 100,
            storage_quota_bytes: 200 * 1024 * 1024 * 1024,
            max_upload_bytes: 250 * 1024 * 1024,
            active_webhooks: 4,
            webhook_limit: 50,
        },
        entitlements: entitlements_for_plan("team", None),
        subscription: Some(BillingSubscriptionDto {
            id: billing_sub_id,
            kind: "plan".to_string(),
            plan_tier: "team".to_string(),
            billing_period: "monthly".to_string(),
            status: "active".to_string(),
            waffo_order_id: "ORD_TEAM_001".to_string(),
            product_name: Some("Cloud Team (Monthly)".to_string()),
            currency: "USD".to_string(),
            amount_display: Some("29.00".to_string()),
            founding_lock: true,
            storage_packs: 0,
            current_period_start: Some(ts),
            current_period_end: Some(Utc.with_ymd_and_hms(2027, 1, 6, 12, 0, 0).unwrap()),
            canceled_at: None,
            pending_plan_tier: None,
            pending_plan_effective_at: None,
        }),
        addons: vec![],
        licenses: vec![],
        offers: vec![
            BillingOfferDto {
                code: "team_founding".to_string(),
                kind: "plan".to_string(),
                plan_tier: "team".to_string(),
                billing_period: "monthly".to_string(),
                currency: "USD".to_string(),
                price_display: "19.00".to_string(),
                monthly_equivalent_display: Some("19.00".to_string()),
                founding_lock: true,
                available: false,
                storage_gb: Some(100),
                max_file_mb: Some(250),
                storage_packs: None,
            },
            BillingOfferDto {
                code: "storage_100gb_monthly".to_string(),
                kind: "storage_addon".to_string(),
                plan_tier: "team".to_string(),
                billing_period: "monthly".to_string(),
                currency: "USD".to_string(),
                price_display: "5.00".to_string(),
                monthly_equivalent_display: Some("5.00".to_string()),
                founding_lock: false,
                available: true,
                storage_gb: Some(100),
                max_file_mb: None,
                storage_packs: Some(1),
            },
        ],
    };
    let billing_checkout_session = CreateBillingCheckoutResponse {
        session_id: "cs_contract_001".to_string(),
        checkout_url: "https://pancake.waffo.ai/store/oarchat/checkout/cs_contract_001?test=true"
            .to_string(),
        expires_at: Utc.with_ymd_and_hms(2026, 12, 7, 12, 0, 0).unwrap(),
        environment: "test".to_string(),
        plan_change: false,
    };
    let billing_portal_link = BillingPortalResponse {
        portal_url: "https://pancake.waffo.ai/consumer/portal/store/STO_CONTRACT".to_string(),
        expires_at: Utc.with_ymd_and_hms(2026, 12, 6, 13, 0, 0).unwrap(),
        environment: "test".to_string(),
    };
    let register_push_device_request = RegisterPushDeviceRequest {
        platform: "ios".to_string(),
        provider: "apns".to_string(),
        token: "a".repeat(64),
        environment: "sandbox".to_string(),
        bundle_id: "com.oarchat.app".to_string(),
        locale: "zh".to_string(),
        timezone_offset_minutes: 480,
        device_name: "iPhone".to_string(),
        app_version: "1.0.0".to_string(),
        refresh_token: None,
        endpoint: None,
        p256dh: None,
        auth_secret: None,
    };
    let unregister_push_device_request = UnregisterPushDeviceRequest {
        provider: "apns".to_string(),
        token: "a".repeat(64),
    };
    let push_device = PushDeviceDto {
        id: file_id,
        platform: "ios".to_string(),
        provider: "apns".to_string(),
        environment: "sandbox".to_string(),
        locale: "zh".to_string(),
        updated_at: ts,
        endpoint: None,
    };

    let password_change_code_response = PasswordChangeCodeResponse {
        ok: true,
        email: "alice@example.com".to_string(),
        expires_in_seconds: 600,
        cooldown_seconds: 60,
    };

    let reply_id = Uuid::parse_str("cccccccc-cccc-4ccc-8ccc-cccccccccccc").unwrap();
    let thread_summary = ThreadSummaryDto {
        parent: message_page.messages[0].clone(),
        channel_name: "general".to_string(),
        last_reply_text: "收到，已确认契约快照".to_string(),
        last_reply_sender_name: "Bob".to_string(),
        last_reply_sender_id: Some(user2),
        last_reply_attachment_kind: Some("image".to_string()),
        last_reply_seq: 8,
        last_reply_id: Some(reply_id),
        last_reply_at: ts + chrono::Duration::minutes(3),
        unread_reply_count: 1,
        following: true,
        participant_ids: vec![user1, user2],
        participant_names: vec!["Alice".to_string(), "Bob".to_string()],
    };
    let thread_read_receipt = ThreadReadReceiptDto {
        root_message_id: msg_id,
        user_id: user1,
        last_read_seq: 8,
    };

    let export_job_id = Uuid::parse_str("dddddddd-dddd-4ddd-8ddd-dddddddddddd").unwrap();
    let siem_token_id = Uuid::parse_str("eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee").unwrap();
    let sample_export_job = ExportJobDto {
        id: export_job_id,
        workspace_id: Some(workspace),
        channel_id: None,
        channel_name: None,
        requested_by: user1,
        requester_name: "Alice".to_string(),
        scope: "workspace_migration".to_string(),
        format: "oar_tar_gz".to_string(),
        status: "ready".to_string(),
        progress_pct: 100,
        progress_detail: "ready".to_string(),
        encrypted: true,
        include_attachments: true,
        range_days: None,
        max_file_bytes: Some(250 * 1024 * 1024),
        file_name: Some("acme-studio-20261206.oar.tar.gz.enc".to_string()),
        size_bytes: Some(4_096_000),
        sha256: Some("a".repeat(64)),
        message_count: 142_810,
        channel_count: 38,
        file_count: 1_940,
        consented_dm_users: 18,
        error_message: None,
        expires_at: Some(ts + chrono::Duration::hours(24)),
        created_at: ts,
        completed_at: Some(ts + chrono::Duration::minutes(2)),
    };
    let sample_siem_token = SiemTokenDto {
        id: siem_token_id,
        workspace_id: workspace,
        name: "Datadog Prod".to_string(),
        token_prefix: "oar_siem_••••84f2".to_string(),
        created_by: user1,
        creator_name: Some("Alice".to_string()),
        last_used_at: Some(ts),
        revoked_at: None,
        created_at: ts,
    };
    let workspace_exports = WorkspaceExportsResponse {
        jobs: vec![sample_export_job.clone()],
        consent: WorkspaceExportConsentSummaryDto {
            consented_members: 18,
            total_active_members: 24,
            self_consented: true,
        },
        siem_tokens: vec![sample_siem_token.clone()],
        can_workspace_migration: true,
        can_manage_siem: true,
    };
    let personal_export_job = ExportJobDto {
        id: Uuid::parse_str("dddddddd-dddd-4ddd-8ddd-dddddddddd01").unwrap(),
        workspace_id: None,
        channel_id: None,
        channel_name: None,
        scope: "personal".to_string(),
        format: "zip_html_jsonl".to_string(),
        encrypted: false,
        file_name: Some("oarchat-personal-data-20261206.zip".to_string()),
        consented_dm_users: 0,
        ..sample_export_job.clone()
    };
    let channel_export_job = ExportJobDto {
        id: Uuid::parse_str("dddddddd-dddd-4ddd-8ddd-dddddddddd02").unwrap(),
        workspace_id: Some(workspace),
        channel_id: Some(channel),
        channel_name: Some("general".to_string()),
        scope: "channel".to_string(),
        format: "html".to_string(),
        encrypted: false,
        file_name: Some("general-20261206.html".to_string()),
        channel_count: 1,
        consented_dm_users: 0,
        ..sample_export_job
    };
    let personal_exports = PersonalExportsResponse {
        jobs: vec![personal_export_job, channel_export_job],
        self_consented: true,
        next_allowed_at: Some(ts + chrono::Duration::hours(24)),
    };
    let export_download_url = ExportDownloadUrlResponse {
        job_id: export_job_id,
        file_name: "acme-studio-20261206.oar.tar.gz.enc".to_string(),
        direct_url: Some("https://r2.oarchat.example/exp-dddd?X-Amz-Expires=900".to_string()),
        fallback_url: format!("/v1/exports/{export_job_id}/download"),
        expires_at: Some(ts + chrono::Duration::minutes(15)),
        sha256: Some("a".repeat(64)),
    };
    let created_siem_token = CreatedSiemTokenDto {
        token: "oar_siem_0123456789abcdef0123456789abcdef".to_string(),
        item: sample_siem_token,
    };
    let export_consent_remind = ExportConsentRemindResponse { reminded_count: 6 };

    let import_job_id = Uuid::parse_str("eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee").unwrap();
    let import_batch_id = Uuid::parse_str("ffffffff-ffff-4fff-8fff-ffffffffffff").unwrap();
    let sample_import_job = ImportJobDto {
        id: import_job_id,
        workspace_id: workspace,
        requested_by: user1,
        requester_name: "Alice".to_string(),
        source: "slack".to_string(),
        file_name: "acme-slack-export.zip".to_string(),
        file_size_bytes: 12_582_912,
        status: "completed".to_string(),
        progress_pct: 100,
        stage: "completed".to_string(),
        progress_detail: Some("done".to_string()),
        total_channels: 12,
        imported_channels: 10,
        merged_channels: 2,
        total_users: 8,
        matched_users: 5,
        placeholder_users: 3,
        total_messages: 4_200,
        imported_messages: 4_200,
        imported_threads: 148,
        total_files: 64,
        imported_files: 64,
        skipped_files: 0,
        warnings: Vec::new(),
        error_message: None,
        can_rollback: true,
        rollback_expires_at: Some(ts + chrono::Duration::hours(24)),
        created_at: ts,
        completed_at: Some(ts + chrono::Duration::minutes(2)),
        rolled_back_at: None,
    };
    let workspace_imports = WorkspaceImportsResponse {
        jobs: vec![sample_import_job.clone()],
        can_import_external: true,
        can_import_oarchat: true,
    };
    let import_preview = ImportPreviewResponse {
        job: ImportJobDto {
            status: "previewed".to_string(),
            progress_pct: 0,
            stage: "parsing".to_string(),
            can_rollback: false,
            rollback_expires_at: None,
            completed_at: None,
            ..sample_import_job.clone()
        },
        teams: vec![ImportTeamPreviewDto {
            name: "engineering".to_string(),
            display_name: "Engineering".to_string(),
            channel_count: 6,
            message_count: 2_100,
            file_count: 32,
        }],
        channels: vec![ImportChannelPreviewDto {
            source_id: "C01GEN".to_string(),
            name: "general".to_string(),
            kind: "public".to_string(),
            category: Some("Engineering".to_string()),
            message_count: 1_200,
            file_count: 18,
            archived: false,
            conflict_channel_id: Some(channel),
            conflict_channel_name: Some("general".to_string()),
            default_selected: true,
            default_action: "merge".to_string(),
        }],
        members: vec![ImportMemberPreviewDto {
            source_id: "U01ALICE".to_string(),
            username: "alice".to_string(),
            display_name: "Alice".to_string(),
            email: Some("alice@example.com".to_string()),
            deactivated: false,
            matched_user_id: Some(user1),
            matched_display_name: Some("Alice".to_string()),
            default_action: "match".to_string(),
        }],
        total_messages: 4_200,
        total_threads: 148,
        total_files: 64,
        estimated_attachment_bytes: 8_388_608,
        has_direct_messages: true,
        encrypted: false,
        team_filter: Some("engineering".to_string()),
        zulip_topic_mode: Some("thread".to_string()),
        warnings: Vec::new(),
    };
    let import_report = ImportReportResponse {
        job: sample_import_job,
        batch_id: import_batch_id,
        created_channel_ids: vec![channel],
        merged_channel_ids: Vec::new(),
        warnings: Vec::new(),
        skipped_items: vec![ImportSkippedItemDto {
            kind: "file".to_string(),
            name: "expired-remote.png".to_string(),
            reason: "remote_url_unavailable".to_string(),
        }],
    };

    let notebook_vault = NotebookVaultDto {
        user_id: user1,
        kdf_algorithm: "argon2id-v1".to_string(),
        kdf_salt_b64: "AAAAAAAAAAAAAAAAAAAAAA==".to_string(),
        kdf_mem_kib: 65536,
        kdf_iters: 3,
        kdf_parallelism: 1,
        wrapped_master_key_b64: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
            .to_string(),
        wrapped_master_key_nonce_b64: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_string(),
        recovery_wrapped_master_key_b64: None,
        recovery_wrapped_master_key_nonce_b64: None,
        has_recovery_code: false,
        x25519_public_key_b64: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=".to_string(),
        wrapped_x25519_private_key_b64:
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_string(),
        wrapped_x25519_private_key_nonce_b64: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_string(),
        key_fingerprint: "8F2A · 1C9E · 4B7D · A03F".to_string(),
        vault_version: 1,
        updated_at: ts,
    };
    let notebook_list = NotebookListResponse {
        notes: vec![NotebookNoteDto {
            id: msg_id,
            workspace_id: workspace,
            owner_id: user1,
            scope: "channel".to_string(),
            channel_id: Some(channel),
            archived_channel_id: None,
            folder_id: Some(file_id),
            is_pinned: true,
            is_starred: true,
            is_locked: false,
            key_epoch: 1,
            cipher_alg: "xchacha20poly1305-v1".to_string(),
            ciphertext_b64: "Y2lwaGVydGV4dA==".to_string(),
            ciphertext_nonce_b64: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_string(),
            content_size_bytes: 16,
            version: 1,
            trashed_at: None,
            created_at: ts,
            updated_at: ts,
            envelope: Some(NotebookNoteEnvelopeDto {
                recipient_user_id: user1,
                ephemeral_public_key_b64: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="
                    .to_string(),
                wrapped_dek_b64: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
                    .to_string(),
                wrapped_dek_nonce_b64: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_string(),
                key_epoch: 1,
            }),
            member_count: 3,
        }],
        sync_version: 1,
        folders: vec![NotebookFolderDto {
            id: file_id,
            workspace_id: workspace,
            owner_id: user1,
            parent_folder_id: None,
            sort_order: 0,
            cipher_alg: "xchacha20poly1305-v1".to_string(),
            ciphertext_b64: "Zm9sZGVyX2NpcGhlcnRleHQ=".to_string(),
            ciphertext_nonce_b64: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_string(),
            version: 1,
            created_at: ts,
            updated_at: ts,
        }],
        has_more: Some(true),
        deleted_note_ids: vec![msg_id],
    };
    let notebook_member_keys = NotebookChannelMemberKeysResponse {
        channel_id: channel,
        members: vec![NotebookMemberKeyDto {
            user_id: user1,
            display_name: "Alice".to_string(),
            x25519_public_key_b64: "CQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=".to_string(),
            key_fingerprint: "8F2A · 1C9E · 4B7D · A03F".to_string(),
        }],
    };
    let notebook_blob = NotebookBlobDto {
        id: file_id,
        note_id: msg_id,
        workspace_id: workspace,
        kind: "original".to_string(),
        size_bytes: 131_072,
        sha256_hex: "a".repeat(64),
        width: Some(1280),
        height: Some(720),
        nonce_b64: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_string(),
        upload_url: format!("/v1/notebooks/blobs/{file_id}/content"),
        uploaded_at: Some(ts),
        created_at: ts,
    };
    let notebook_card = NotebookCardDto {
        note_id: msg_id,
        workspace_id: workspace,
        scope: "channel".to_string(),
        key_epoch: 1,
    };

    let snapshot = json!({
        "notebook_vault": notebook_vault,
        "notebook_list": notebook_list,
        "notebook_member_keys": notebook_member_keys,
        "notebook_blob": notebook_blob,
        "notebook_card": notebook_card,
        "analytics_card": AnalyticsCardDto {
            redacted: false,
            site_id: Some("oarchat-web".to_string()),
            site_name: Some("oarchat.com".to_string()),
            card_kind: "snapshot".to_string(),
            title: "oarchat.com · 7d snapshot".to_string(),
            badge: Some("Human 83.1%".to_string()),
            summary: "4,120 clean UV · 12,200 clean PV".to_string(),
            visitor_id: None,
            target_section: Some("overview".to_string()),
            period: None,
            uv: None,
            clean_pv: None,
            pv: None,
            online_now: None,
            clean_ratio_pct: None,
            risk_ratio_pct: None,
            bounce_pct: None,
            dc_count: None,
            fake_search_count: None,
            generated_at: Some(ts),
        },
        "analytics_card_redacted": AnalyticsCardDto::redacted_placeholder(),
        "analytics_site": AnalyticsSiteDto {
            id: "oarchat-web".to_string(),
            workspace_id: workspace,
            name: "oarchat.com".to_string(),
            allowed_domains: vec!["oarchat.com".to_string()],
            timezone: "UTC".to_string(),
            engaged_threshold_sec: 15,
            adguard_mode: "balanced".to_string(),
            adclient: None,
            shadow_until: Some(ts),
            shadow_days_remaining: 5,
            consent_free: false,
            linked_channel_id: Some(channel),
            push_alerts_enabled: true,
            public_share_enabled: false,
            public_share_url: None,
            public_host_configured: false,
            has_proxy_secret: true,
            proxy_token_preview: Some("prx_abc123••••••••".to_string()),
            has_data: true,
            online_now: 12,
            pv_today: 14_680,
            clean_ratio_today: 0.831,
            alert_count: 0,
            created_at: ts,
            updated_at: ts,
        },
        "analytics_overview": AnalyticsOverviewResponse {
            site_id: "oarchat-web".to_string(),
            period: "7d".to_string(),
            sampled: false,
            sample_rate_pct: None,
            uv: 4_120,
            suspect_uv: 310,
            bot_uv: 280,
            crawler_uv: 210,
            sessions: 5_100,
            pv: 14_680,
            clean_pv: 12_200,
            suspect_pv: 980,
            bot_pv: 920,
            crawler_pv: 580,
            clean_pages_per_visitor: 12_200.0 / 4_120.0,
            clean_ratio: 12_200.0 / 14_680.0,
            risk_ratio: 1_900.0 / 14_680.0,
            bounce_engaged_ratio: 0.34,
            bounce_single_page_ratio: 0.42,
            avg_engaged_ms: 84_000,
            avg_visit_ms: 84_000,
            dc_count: 1_380,
            zero_interaction_count: 720,
            fake_search_count: 180,
            search_pv: 4_390,
            conversions: 164,
            revenue_cents: 311_600,
            online_now: 12,
            rt_pv_30m: 48,
            rt_spark: vec![4, 6, 8],
            series: vec![AnalyticsSeriesPointDto {
                label: "12-06".to_string(),
                bucket_start: ts,
                pv: 14_680,
                clean_pv: 12_200,
                uv: 4_120,
                sessions: 5_100,
                risk_pv: 1_900,
                partial: false,
                prev_pv: 13_200,
                prev_clean_pv: 10_800,
                prev_uv: 3_680,
                prev_sessions: 4_540,
                prev_risk_pv: 1_650,
            }],
            prev: Some(AnalyticsOverviewPrevDto {
                uv: 3_680,
                sessions: 4_540,
                pv: 13_200,
                clean_pv: 10_800,
                clean_ratio: 10_800.0 / 13_200.0,
                bounce_engaged_ratio: 0.37,
                avg_engaged_ms: 76_000,
            }),
            geoip_attribution: None,
        },
        "auth_response": auth_response,
        "refresh_token_response": refresh_token_response,
        "password_change_code_response": password_change_code_response,
        "user_sessions": user_sessions,
        "user": user,
        "workspaces": [ws],
        "updated_workspace": WorkspaceDto {
            id: workspace,
            name: "Acme Labs".to_string(),
            slug: "acme-studio".to_string(),
            version: 2,
        },
        "channels": [public_channel, dm_channel],
        "message_page": message_page,
        "threads": [thread_summary],
        "thread_read_receipt": thread_read_receipt,
        "mark_all_threads_read_response": MarkAllThreadsReadResponse {
            marked_count: 2,
            cursors: vec![ThreadReadCursorDto {
                root_message_id: msg_id,
                last_read_seq: 8,
            }],
        },
        "reaction_response": reaction_response,
        "read_receipt": read_receipt,
        "clear_channel_history_response": ClearChannelHistoryResponse {
            ok: true,
            channel_id: dm_channel.id,
            cleared_before_seq: 3,
            last_read_seq: 3,
        },
        "presign_file_response": presign,
        "presign_direct_file_response": presign_direct,
        "complete_file_upload_request": complete_file_upload_request,
        "complete_file_upload_response": complete_file_upload_response,
        "file_download_url_direct_response": file_download_url_direct,
        "file_download_url_fallback_response": file_download_url_fallback,
        "search_response": search_response,
        "created_workspace_invite": created_workspace_invite,
        "created_guest_response": CreatedGuestResponse {
            guest: WorkspaceGuestDto {
                user_id: user2,
                email: "partner@client.example".to_string(),
                display_name: "External Partner".to_string(),
                guest_kind: "single_channel".to_string(),
                channels: vec![GuestChannelSummaryDto {
                    id: channel,
                    name: "general".to_string(),
                    kind: "public".to_string(),
                }],
                joined_at: ts,
                deactivated: false,
                pending: false,
                last_magic_link_expires_at: Some(ts),
            },
            magic_link_url: None,
            token: None,
            expires_at: ts,
            mail_queued: true,
        },
        "invite_preview": invite_preview,
        "send_email_invites_response": send_email_invites_response,
        "workspace_billing": workspace_billing,
        "billing_checkout_session": billing_checkout_session,
        "billing_portal_link": billing_portal_link,
        "register_push_device_request": register_push_device_request,
        "unregister_push_device_request": unregister_push_device_request,
        "push_device": push_device,
        "workspace_exports": workspace_exports,
        "personal_exports": personal_exports,
        "export_download_url": export_download_url,
        "created_siem_token": created_siem_token,
        "export_consent_remind": export_consent_remind,
        "create_workspace_export_request_default": CreateWorkspaceExportRequest::default(),
        "create_channel_export_request_default": CreateChannelExportRequest::default(),
        "create_personal_export_request_default": CreatePersonalExportRequest::default(),
        "create_siem_token_request_default": CreateSiemTokenRequest::default(),
        "preview_import_request": PreviewImportRequest {
            team_filter: Some("engineering".to_string()),
            zulip_topic_mode: Some("thread".to_string()),
            passphrase: None,
        },
        "start_import_request": StartImportRequest {
            team_filter: Some("engineering".to_string()),
            zulip_topic_mode: Some("thread".to_string()),
            slack_token: None,
            passphrase: None,
            include_direct_messages: false,
            preserve_threads_reactions_pins: true,
            silent_import: true,
            channel_overrides: vec![ImportChannelOverride {
                source_id: "C01GEN".to_string(),
                selected: true,
                action: "merge".to_string(),
                prefix: None,
            }],
            member_overrides: vec![ImportMemberOverride {
                source_id: "U01ALICE".to_string(),
                action: "match".to_string(),
                target_user_id: Some(user1),
            }],
        },
        "workspace_imports": workspace_imports,
        "import_preview": import_preview,
        "import_report": import_report,
        "support_config": SupportConfigDto {
            workspace_id: workspace,
            enabled: true,
            can_manage: true,
            is_agent: true,
            has_mentioned_sessions: false,
            my_duty_online: true,
            open_unread_count: 1,
            unassigned_count: 0,
            site_key: "oc_live_8f9a2c4e".to_string(),
            brand_name: "OarChat Live Support".to_string(),
            greeting: "Hello, leave your name and email to start.".to_string(),
            response_hint: "Replies in ~2 min".to_string(),
            position: SupportWidgetPosition::Right,
            require_prechat: true,
            custom_launcher: false,
            style_preset: "oarchat".to_string(),
            custom_css: String::new(),
            allowed_domains: vec!["acme.io".to_string()],
            routing_mode: SupportRoutingMode::Single,
            primary_agent_id: Some(user1),
            agents: vec![SupportAgentDto {
                user_id: user1,
                display_name: "Alice".to_string(),
                avatar_file_id: None,
                role: "owner".to_string(),
                title: Some("Product".to_string()),
                duty_online: true,
                is_primary: true,
            }],
            has_hmac_secret: true,
            hmac_secret: Some("oc_sec_demo_0123456789abcdef".to_string()),
        },
        "support_sessions": SupportSessionsResponse {
            sessions: vec![SupportSessionDto {
                id: msg_id,
                workspace_id: workspace,
                visitor_name: "Bob Visitor".to_string(),
                visitor_email: "bob@acme.io".to_string(),
                verified: false,
                status: SupportSessionStatus::Open,
                assignee_id: Some(user1),
                unread_count: 1,
                visitor_online: true,
                current_page: "/pricing".to_string(),
                page_full: "https://acme.io/pricing".to_string(),
                referrer: "google.com".to_string(),
                device: "Chrome 134".to_string(),
                location: "zh-CN".to_string(),
                tags: vec!["pricing".to_string()],
                page_trail: vec![SupportPageTrailItem {
                    path: "/pricing".to_string(),
                    time: "14:06".to_string(),
                    current: true,
                }],
                last_message_preview: "Hello support".to_string(),
                last_message_at: ts,
                created_at: ts,
            }],
            open_unread_count: 1,
            unassigned_count: 0,
        },
        "public_support_widget_config": PublicSupportWidgetConfigDto {
            enabled: true,
            brand_name: "OarChat Live Support".to_string(),
            greeting: "Hello, leave your name and email to start.".to_string(),
            response_hint: "Replies in ~2 min".to_string(),
            position: SupportWidgetPosition::Right,
            require_prechat: true,
            custom_launcher: false,
            style_preset: "oarchat".to_string(),
            custom_css: String::new(),
            any_agent_online: true,
            agents: vec![PublicSupportAgentSummaryDto {
                display_name: "Alice".to_string(),
                online: true,
            }],
        },
        "public_support_messages": PublicSupportMessagesResponse {
            session_id: msg_id,
            visitor_name: "Bob Visitor".to_string(),
            visitor_email: "bob@acme.io".to_string(),
            status: SupportSessionStatus::Open,
            messages: vec![PublicSupportMessageDto {
                id: file_id,
                session_id: msg_id,
                sender_kind: SupportSenderKind::Visitor,
                author_name: "Bob Visitor".to_string(),
                body: "Hello support".to_string(),
                attachments: Vec::new(),
                created_at: ts,
            }],
        },
        "errors": {
            "bad_request": {
                "status": 400,
                "body": { "code": "direct_channel_immutable", "message": "私信频道不可修改" }
            },
            "unauthorized": {
                "status": 401,
                "body": { "code": "unauthorized", "message": "登录已过期，请重新登录" }
            },
            "conflict": {
                "status": 409,
                "body": { "code": "channel_name_taken", "message": "这个频道名已经存在" }
            },
            "rate_limited": {
                "status": 429,
                "body": { "code": "rate_limited", "message": "请求过于频繁，请稍后再试" }
            }
        }
    });
    assert_or_write_snapshot("http_contracts.json", &snapshot);
}
