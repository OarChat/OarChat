//! Cross-stack wire-contract verification between `backend` snapshots
//! (`contracts/http_contracts.json`, `contracts/ws_events.json`) and Pure Rust
//! NSH client types (`oarchat-protocol` + `oarchat-core::AppEngine`).

use oarchat_core::{
    AppEngine, EndpointRouter, EndpointRouterConfig, SessionPersistenceMode,
    store::MemoryLocalStore,
};
use oarchat_protocol::{
    AnalyticsCardDto, AnalyticsOverviewResponse, AnalyticsSiteDto, ChannelDto, CreatedSiemTokenDto,
    ExportConsentRemindResponse, ExportDownloadUrlResponse, ImportPreviewResponse,
    ImportReportResponse, NotebookBlobDto, NotebookCardDto, NotebookListResponse, NotebookVaultDto,
    PersonalExportsResponse, PublicSupportMessagesResponse, PublicSupportWidgetConfigDto,
    SendMessageRequest, SupportConfigDto, SupportSessionsResponse, WorkspaceExportsResponse,
    WorkspaceImportsResponse, WsClientMessage, WsServerEvent,
};
use serde_json::Value;

const WS_EVENTS_JSON: &str = include_str!("../../../../contracts/ws_events.json");
const HTTP_CONTRACTS_JSON: &str = include_str!("../../../../contracts/http_contracts.json");

#[test]
fn deserializes_all_ws_contract_events_and_applies_to_app_engine() {
    let root: Value = serde_json::from_str(WS_EVENTS_JSON).expect("valid ws_events.json");

    let client_msgs = root["client_messages"]
        .as_array()
        .expect("client_messages array");
    assert_eq!(client_msgs.len(), 4);
    for raw in client_msgs {
        let parsed: WsClientMessage = serde_json::from_value(raw.clone())
            .unwrap_or_else(|e| panic!("failed to decode WsClientMessage {raw}: {e}"));
        let reencoded = serde_json::to_value(&parsed).expect("re-encode WsClientMessage");
        assert_eq!(reencoded["type"], raw["type"]);
    }

    let server_events = root["server_events"]
        .as_array()
        .expect("server_events array");
    assert!(
        server_events.len() >= 19,
        "expected all 19+ WsServerEvent contract fixtures"
    );

    let mut engine = AppEngine::new(
        MemoryLocalStore::default(),
        EndpointRouter::new(EndpointRouterConfig::default(), None),
        SessionPersistenceMode::OsSecureStorage,
    );

    for raw in server_events {
        let parsed: WsServerEvent = serde_json::from_value(raw.clone())
            .unwrap_or_else(|e| panic!("failed to decode WsServerEvent {raw}: {e}"));
        assert_eq!(
            parsed.event_type(),
            raw["type"].as_str().expect("type string")
        );
        engine
            .apply_ws_event(parsed)
            .expect("AppEngine must apply every canonical WsServerEvent without error");
    }
}

#[test]
fn deserializes_http_channel_contracts_and_hydrates_app_engine() {
    let root: Value = serde_json::from_str(HTTP_CONTRACTS_JSON).expect("valid http_contracts.json");
    let channels: Vec<ChannelDto> =
        serde_json::from_value(root["channels"].clone()).expect("decode ChannelDto list");
    assert_eq!(channels.len(), 2);
    let ws_id = channels[0].workspace_id;

    let mut engine = AppEngine::new(
        MemoryLocalStore::default(),
        EndpointRouter::new(EndpointRouterConfig::default(), None),
        SessionPersistenceMode::OsSecureStorage,
    );
    engine
        .hydrate_channels(ws_id, channels)
        .expect("hydrate channels from HTTP contract fixture");
    assert_eq!(engine.snapshot().channels.len(), 2);
    assert_eq!(engine.snapshot().total_unread, 1);
    assert_eq!(engine.snapshot().total_mentions, 1);
}

#[test]
fn deserializes_http_export_and_siem_contracts() {
    let root: Value = serde_json::from_str(HTTP_CONTRACTS_JSON).expect("valid http_contracts.json");
    let ws_exp: WorkspaceExportsResponse =
        serde_json::from_value(root["workspace_exports"].clone())
            .expect("WorkspaceExportsResponse");
    assert_eq!(ws_exp.jobs.len(), 1);
    assert_eq!(ws_exp.consent.consented_members, 18);
    assert_eq!(ws_exp.siem_tokens.len(), 1);

    let p_exp: PersonalExportsResponse =
        serde_json::from_value(root["personal_exports"].clone()).expect("PersonalExportsResponse");
    assert!(p_exp.self_consented);

    let dl: ExportDownloadUrlResponse = serde_json::from_value(root["export_download_url"].clone())
        .expect("ExportDownloadUrlResponse");
    assert!(dl.fallback_url.starts_with("/v1/exports/"));

    let siem: CreatedSiemTokenDto =
        serde_json::from_value(root["created_siem_token"].clone()).expect("CreatedSiemTokenDto");
    assert!(siem.token.starts_with("oar_siem_"));

    let rem: ExportConsentRemindResponse =
        serde_json::from_value(root["export_consent_remind"].clone())
            .expect("ExportConsentRemindResponse");
    assert_eq!(rem.reminded_count, 6);

    let ws_imp: WorkspaceImportsResponse =
        serde_json::from_value(root["workspace_imports"].clone())
            .expect("WorkspaceImportsResponse");
    assert_eq!(ws_imp.jobs.len(), 1);
    assert!(ws_imp.can_import_external);
    assert!(ws_imp.can_import_oarchat);

    let imp_prev: ImportPreviewResponse =
        serde_json::from_value(root["import_preview"].clone()).expect("ImportPreviewResponse");
    assert_eq!(imp_prev.channels.len(), 1);
    assert_eq!(imp_prev.members.len(), 1);
    assert!(imp_prev.has_direct_messages);

    let imp_rpt: ImportReportResponse =
        serde_json::from_value(root["import_report"].clone()).expect("ImportReportResponse");
    assert_eq!(imp_rpt.job.imported_messages, 4_200);
    assert_eq!(imp_rpt.skipped_items.len(), 1);

    let guest_created: oarchat_protocol::models::CreatedGuestResponse =
        serde_json::from_value(root["created_guest_response"].clone())
            .expect("CreatedGuestResponse");
    assert!(
        guest_created.token.is_none() && guest_created.magic_link_url.is_none(),
        "CreatedGuestResponse contract must never include plaintext token or magic_link_url"
    );
    assert!(guest_created.mail_queued);

    let nb_vault: NotebookVaultDto =
        serde_json::from_value(root["notebook_vault"].clone()).expect("NotebookVaultDto");
    assert!(!nb_vault.has_recovery_code);
    assert_eq!(nb_vault.kdf_algorithm, "argon2id-v1");

    let nb_list: NotebookListResponse =
        serde_json::from_value(root["notebook_list"].clone()).expect("NotebookListResponse");
    assert_eq!(nb_list.notes.len(), 1);
    assert!(nb_list.notes[0].envelope.is_some());

    let nb_blob: NotebookBlobDto =
        serde_json::from_value(root["notebook_blob"].clone()).expect("NotebookBlobDto");
    assert_eq!(nb_blob.kind, "original");

    let nb_card: NotebookCardDto =
        serde_json::from_value(root["notebook_card"].clone()).expect("NotebookCardDto");
    assert_eq!(nb_card.scope, "channel");

    let sup_cfg: SupportConfigDto =
        serde_json::from_value(root["support_config"].clone()).expect("SupportConfigDto");
    assert!(sup_cfg.enabled);
    assert_eq!(sup_cfg.agents.len(), 1);

    let sup_sessions: SupportSessionsResponse =
        serde_json::from_value(root["support_sessions"].clone()).expect("SupportSessionsResponse");
    assert_eq!(sup_sessions.sessions.len(), 1);

    let pub_cfg: PublicSupportWidgetConfigDto =
        serde_json::from_value(root["public_support_widget_config"].clone())
            .expect("PublicSupportWidgetConfigDto");
    assert!(pub_cfg.enabled);

    let pub_msgs_raw = &root["public_support_messages"];
    let pub_msgs: PublicSupportMessagesResponse =
        serde_json::from_value(pub_msgs_raw.clone()).expect("PublicSupportMessagesResponse");
    assert_eq!(pub_msgs.messages.len(), 1);
    let first_msg_obj = pub_msgs_raw["messages"][0]
        .as_object()
        .expect("public message JSON object");
    for forbidden_key in [
        "workspace_id",
        "agent_user_id",
        "mentioned_user_ids",
        "is_internal",
    ] {
        assert!(
            !first_msg_obj.contains_key(forbidden_key),
            "PublicSupportMessageDto must omit internal field `{forbidden_key}`"
        );
    }

    let an_card: AnalyticsCardDto =
        serde_json::from_value(root["analytics_card"].clone()).expect("AnalyticsCardDto");
    assert!(!an_card.redacted);
    assert_eq!(an_card.site_id.as_deref(), Some("oarchat-web"));

    let an_redacted: AnalyticsCardDto =
        serde_json::from_value(root["analytics_card_redacted"].clone())
            .expect("Redacted AnalyticsCardDto");
    assert!(an_redacted.redacted);
    assert!(an_redacted.site_id.is_none());
    assert!(an_redacted.summary.is_empty());

    let an_site: AnalyticsSiteDto =
        serde_json::from_value(root["analytics_site"].clone()).expect("AnalyticsSiteDto");
    assert_eq!(an_site.id, "oarchat-web");

    let an_ov: AnalyticsOverviewResponse =
        serde_json::from_value(root["analytics_overview"].clone())
            .expect("AnalyticsOverviewResponse");
    assert_eq!(
        an_ov.clean_pv + an_ov.suspect_pv + an_ov.bot_pv + an_ov.crawler_pv,
        an_ov.pv
    );

    // P0-1 Anti-Forgery invariant: SendMessageRequest must NEVER carry analytics_card.
    let send_val = serde_json::to_value(SendMessageRequest {
        text: "hello".to_string(),
        ..Default::default()
    })
    .expect("serialize SendMessageRequest");
    assert!(send_val.get("analytics_card").is_none());
}
