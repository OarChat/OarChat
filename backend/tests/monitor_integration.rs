//! End-to-end PostgreSQL integration tests for OarChat Beacon Server Monitoring:
//! - Migrations `0085_server_monitor.sql` + `0086_server_monitor_hardening.sql`
//! - Strict 4-Role RBAC (Owner/Admin write, Member read/triage/share, Guest 403 on ALL)
//! - Outbound-only Agent Ingest (`POST /v1/monitor/ingest`) with SHA-256 hashed Bearer tokens
//! - Double-option preservation on node mute & rule toggle (H1)
//! - Sustained duration windows, gap reset, and cooldown enforcement (H3)
//! - Independent per-rule dedup & resolution for multiple rules on same metric (H4)
//! - Pending probes, SSRF blocking, and real active probe execution (H5)
//! - Time-bucketed latest-window charts and idempotent 1m + 15m rollups (H6)
//! - Dedicated system sender identity (`OarChat Beacon`, `webhook=true`) on auto alerts (H7)
//! - Mute-expiry offline alerting (M1) and muted incident auto-unmute (M2)
//! - `container_restart` and `ssl_expiry` alert rule evaluation (M3)
//! - Safe POSIX installer script without token echo (M4)
//! - Concurrency-safe default rule seeding without resurrection after delete (M6)
//! - Dynamic report-interval offline grace window (M7)

use arc_swap::ArcSwap;
use async_trait::async_trait;
use axum::http::StatusCode;
use chrono::{Duration, Utc};
use oarchat_protocol::{
    CreateMonitorAlertRuleRequest, CreateMonitorNodeRequest, CreateMonitorNodeResponse,
    CreateMonitorProbeRequest, MessageDto, MonitorAgentIngestRequest, MonitorAgentIngestResponse,
    MonitorAlertRuleDto, MonitorAlertsResponse, MonitorContainerDto, MonitorDiskPartitionDto,
    MonitorFleetOverviewResponse, MonitorIncidentActionRequest, MonitorIncidentDto,
    MonitorNodeDetailResponse, MonitorNodeSummaryDto, MonitorProbeDto, MonitorProcessDto,
    RotateMonitorNodeTokenResponse, ShareMonitorCardRequest, UpdateMonitorAlertRuleRequest,
    UpdateMonitorNodeRequest,
};
use oarchat_server::analytics::AnalyticsRuntime;
use oarchat_server::analytics::config::AnalyticsConfig;
use oarchat_server::config::MailTransport;
use oarchat_server::dynamic_config::{BootstrapSeed, ConfigCrypto, seed_and_load_runtime};
use oarchat_server::monitor::jobs;
use oarchat_server::oauth::OAuthConfig;
use oarchat_server::state::AppState;
use oarchat_server::storage::LocalStorage;
use oarchat_server::test_db::TestDb;
use oarchat_server::{api, email_tokens};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, watch};
use uuid::Uuid;

const TEST_JWT_SECRET: &str = "beacon-integration-jwt-secret-must-be-32-chars-minimum-2026";
const TEST_MASTER_KEY: [u8; 32] = [0x6b; 32];

struct TestHarness {
    base_url: String,
    state: AppState,
    shutdown_tx: watch::Sender<bool>,
    _files_dir: tempfile::TempDir,
    server_handle: tokio::task::JoinHandle<()>,
}

async fn spawn_beacon_server(pool: sqlx::PgPool) -> TestHarness {
    let files_dir = tempfile::tempdir().unwrap();
    let storage: Arc<dyn oarchat_server::storage::Storage> =
        Arc::new(LocalStorage::new(files_dir.path().to_path_buf()));
    let (hub, _) = broadcast::channel(256);
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://{addr}");

    let crypto = ConfigCrypto::new(TEST_MASTER_KEY);
    let seed = BootstrapSeed {
        app_env: "development".into(),
        fallback_jwt_secret: TEST_JWT_SECRET.into(),
        app_base_url: base_url.clone(),
        public_api_base_url: base_url.clone(),
        mail_transport: MailTransport::Log,
        mail_from: "oarchat@localhost".into(),
        oauth: OAuthConfig::default(),
        s3: None,
        billing: None,
    };
    let runtime = Arc::new(ArcSwap::from_pointee(
        seed_and_load_runtime(&pool, &crypto, &seed).await.unwrap(),
    ));
    let (analytics_rt, _rx) =
        AnalyticsRuntime::new(AnalyticsConfig::default(), pool.clone(), pool.clone());

    let state = AppState::with_optional_redis(
        pool,
        None,
        TEST_JWT_SECRET.into(),
        hub,
        storage,
        base_url.clone(),
        false,
        OAuthConfig::default(),
        shutdown_rx,
    )
    .with_files_dir(files_dir.path().to_path_buf())
    .with_public_api_base_url(base_url.clone())
    .with_runtime(runtime, crypto, "development".into())
    .with_analytics(analytics_rt);

    let app = api::router(state.clone());
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    TestHarness {
        base_url,
        state,
        shutdown_tx,
        _files_dir: files_dir,
        server_handle,
    }
}

fn sample_ingest(
    cpu_pct: f64,
    ram_pct: f64,
    disk_pct: f64,
    report_interval_secs: Option<u32>,
    containers: Vec<MonitorContainerDto>,
) -> MonitorAgentIngestRequest {
    MonitorAgentIngestRequest {
        agent_version: "v0.1.0".into(),
        report_interval_secs,
        hostname: Some("prod-db-tokyo-01".into()),
        os_name: Some("Ubuntu 24.04 LTS".into()),
        ip_addr: Some("10.24.0.12".into()),
        cpu_model: Some("AMD EPYC 9354P".into()),
        vcpu_count: Some(16),
        ram_total_gb: Some(64.0),
        disk_total_gb: Some(1000.0),
        cpu_pct,
        ram_pct,
        ram_used_gb: 46.1,
        swap_pct: 4.2,
        disk_pct,
        disk_used_gb: disk_pct * 10.0,
        net_in_mbps: 142.0,
        net_out_mbps: 98.0,
        disk_read_mbps: 196.4,
        disk_write_mbps: 152.4,
        load_1: 6.4,
        load_5: 5.8,
        load_15: 5.1,
        temp_c: Some(59.0),
        uptime_secs: 68 * 86400,
        latency_ms: Some(9.2),
        partitions: vec![MonitorDiskPartitionDto {
            mount: "/var/lib/postgresql".into(),
            fs: "xfs".into(),
            used_gb: disk_pct * 10.0,
            total_gb: 1000.0,
            pct: disk_pct,
        }],
        containers,
        processes: vec![MonitorProcessDto {
            pid: 1842,
            user: "postgres".into(),
            command: "postgres: walwriter".into(),
            cpu_pct: 28.4,
            mem_pct: 31.2,
            rss_mb: 19900.0,
            state: "R".into(),
        }],
    }
}

async fn register_user(
    http: &reqwest::Client,
    pool: &sqlx::PgPool,
    base: &str,
    email: &str,
    display_name: &str,
) -> Value {
    struct CaptureMailer(Mutex<Option<String>>);
    #[async_trait]
    impl email_tokens::Mailer for CaptureMailer {
        async fn send(&self, _to: &str, _subject: &str, body: &str) -> anyhow::Result<()> {
            let code = body
                .split(|c: char| !c.is_ascii_digit())
                .find(|s| s.len() == 6)
                .map(str::to_string);
            *self.0.lock().unwrap() = code;
            Ok(())
        }
    }
    let mailer = CaptureMailer(Mutex::new(None));
    email_tokens::request_register_code(pool, &mailer, email)
        .await
        .expect("issue OTP");
    let code = mailer.0.lock().unwrap().clone().expect("captured OTP");
    let resp = http
        .post(format!("{base}/v1/auth/register"))
        .json(&json!({
            "email": email,
            "password": "Password123!",
            "display_name": display_name,
            "verification_code": code,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    resp.json().await.unwrap()
}

#[tokio::test]
async fn beacon_full_lifecycle_rbac_ingest_alerts_and_guest_redaction() {
    let tdb = TestDb::new().await;
    let h = spawn_beacon_server(tdb.pool.clone()).await;
    let http = reqwest::Client::new();
    let base = &h.base_url;

    // 1. Register Owner, Member, and external Guest
    let owner = register_user(&http, &tdb.pool, base, "owner-beacon@acme.dev", "Owner").await;
    let member = register_user(&http, &tdb.pool, base, "member-beacon@acme.dev", "Member").await;
    let guest = register_user(&http, &tdb.pool, base, "guest-beacon@acme.dev", "Guest").await;

    let owner_tok = owner["token"].as_str().unwrap().to_string();
    let member_tok = member["token"].as_str().unwrap().to_string();
    let guest_tok = guest["token"].as_str().unwrap().to_string();
    let member_id = Uuid::parse_str(member["user"]["id"].as_str().unwrap()).unwrap();
    let guest_id = Uuid::parse_str(guest["user"]["id"].as_str().unwrap()).unwrap();
    let ws_id = Uuid::parse_str(owner["workspaces"][0]["id"].as_str().unwrap()).unwrap();

    let general_ch_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM channels WHERE workspace_id = $1 ORDER BY created_at ASC LIMIT 1",
    )
    .bind(ws_id)
    .fetch_one(&tdb.pool)
    .await
    .unwrap();

    // Create a clean internal `#ops-alerts` channel with NO guests
    let ops_ch_resp = http
        .post(format!("{base}/v1/workspaces/{ws_id}/channels"))
        .bearer_auth(&owner_tok)
        .json(&json!({ "name": "ops-alerts", "kind": "public" }))
        .send()
        .await
        .unwrap();
    assert_eq!(ops_ch_resp.status(), StatusCode::CREATED);
    let ops_ch_json: Value = ops_ch_resp.json().await.unwrap();
    let ops_ch_id = Uuid::parse_str(ops_ch_json["id"].as_str().unwrap()).unwrap();

    // Enroll Member & Guest in workspace and `#general` (so `#general` has a Guest!)
    for (uid, role) in [(member_id, "member"), (guest_id, "guest")] {
        sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING")
            .bind(ws_id)
            .bind(uid)
            .bind(role)
            .execute(&tdb.pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING")
            .bind(general_ch_id)
            .bind(uid)
            .execute(&tdb.pool)
            .await
            .unwrap();
    }

    // 2. Guest MUST be blocked with 403 on Beacon overview & alerts
    let guest_ov = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/overview"))
        .bearer_auth(&guest_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(guest_ov.status(), StatusCode::FORBIDDEN);

    // 3. Member MUST be blocked with 403 on creating a server node
    let mem_create = http
        .post(format!("{base}/v1/workspaces/{ws_id}/monitor/nodes"))
        .bearer_auth(&member_tok)
        .json(&CreateMonitorNodeRequest {
            name: "blocked-node".into(),
            region: "Tokyo".into(),
            group_key: "prod".into(),
            alert_channel_id: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(mem_create.status(), StatusCode::FORBIDDEN);

    // 4. Owner MUST be rejected when trying to bind auto-alerts to a channel containing a Guest
    let guest_ch_bind = http
        .post(format!("{base}/v1/workspaces/{ws_id}/monitor/nodes"))
        .bearer_auth(&owner_tok)
        .json(&CreateMonitorNodeRequest {
            name: "prod-db-01".into(),
            region: "Tokyo".into(),
            group_key: "db".into(),
            alert_channel_id: Some(general_ch_id),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(guest_ch_bind.status(), StatusCode::BAD_REQUEST);

    // 5. Owner creates a server node bound to `#ops-alerts`
    let created_resp = http
        .post(format!("{base}/v1/workspaces/{ws_id}/monitor/nodes"))
        .bearer_auth(&owner_tok)
        .json(&CreateMonitorNodeRequest {
            name: "prod-db-tokyo-01".into(),
            region: "Tokyo · AP-NE1".into(),
            group_key: "db".into(),
            alert_channel_id: Some(ops_ch_id),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(created_resp.status(), StatusCode::OK);
    let created: CreateMonitorNodeResponse = created_resp.json().await.unwrap();
    assert!(created.agent_token.starts_with("ocm_live_"));
    let node_id = created.node.id.clone();

    // 6. Agent ingest rejects bogus token (401)
    let bad_ingest = http
        .post(format!("{base}/v1/monitor/ingest"))
        .bearer_auth("ocm_live_invalid_token_xyz")
        .json(&sample_ingest(10.0, 20.0, 30.0, Some(10), vec![]))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_ingest.status(), StatusCode::UNAUTHORIZED);

    // 7. H3: Single ingest with Disk 88% (> 85%, default duration_secs=60) MUST NOT trigger yet!
    let ctrs = vec![MonitorContainerDto {
        container_id: "c9a41e20".into(),
        name: "postgres-16-primary".into(),
        image: "postgres:16.4-alpine".into(),
        status: "running".into(),
        cpu_pct: 61.2,
        mem_used_mb: 39400.0,
        mem_limit_mb: 49152.0,
        net_in_mbps: 118.0,
        net_out_mbps: 82.0,
        uptime_text: "68d".into(),
        restart_count: 0,
    }];
    let first_ingest = http
        .post(format!("{base}/v1/monitor/ingest"))
        .bearer_auth(&created.agent_token)
        .json(&sample_ingest(74.5, 72.0, 88.0, Some(10), ctrs.clone()))
        .send()
        .await
        .unwrap();
    assert_eq!(first_ingest.status(), StatusCode::OK);
    let ack: MonitorAgentIngestResponse = first_ingest.json().await.unwrap();
    assert!(ack.ok);
    assert_eq!(ack.node_id, node_id);
    assert_eq!(ack.next_interval_secs, 10);

    let ov_before: MonitorFleetOverviewResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/overview"))
        .bearer_auth(&member_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        ov_before.active_incident_count, 0,
        "single sample must not trigger sustained duration_secs=60 disk rule"
    );

    // Seed continuous breaching samples spanning 70s so the next ingest satisfies duration_secs=60.
    let now = Utc::now();
    for secs_ago in [70, 60, 50, 40, 30, 20, 10] {
        sqlx::query(
            "INSERT INTO monitor_samples
             (node_id, workspace_id, granularity, recorded_at, cpu_pct, load_1, ram_pct, swap_pct,
              disk_pct, net_in_mbps, net_out_mbps, disk_read_mbps, disk_write_mbps)
             VALUES ($1, $2, 'raw', $3, 74.5, 6.4, 72.0, 4.2, 88.0, 142.0, 98.0, 196.4, 152.4)",
        )
        .bind(&node_id)
        .bind(ws_id)
        .bind(now - Duration::seconds(secs_ago))
        .execute(&tdb.pool)
        .await
        .unwrap();
    }
    let ingest_resp = http
        .post(format!("{base}/v1/monitor/ingest"))
        .bearer_auth(&created.agent_token)
        .json(&sample_ingest(74.5, 72.0, 88.0, Some(10), ctrs))
        .send()
        .await
        .unwrap();
    assert_eq!(ingest_resp.status(), StatusCode::OK);

    // 8. Member fetches fleet overview, node detail & alerts
    let ov_resp = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/overview"))
        .bearer_auth(&member_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(ov_resp.status(), StatusCode::OK);
    let ov: MonitorFleetOverviewResponse = ov_resp.json().await.unwrap();
    assert_eq!(ov.total_count, 1);
    assert_eq!(ov.online_count, 1);
    assert_eq!(ov.warn_count, 1);
    assert_eq!(ov.active_incident_count, 1);
    assert_eq!(ov.nodes[0].status, "warn");
    assert!(!ov.nodes[0].spark_cpu.is_empty());

    // H7: Verify automated alert message posted to `#ops-alerts` uses system sender identity
    //     (`OarChat Beacon`, `webhook = true`, `system_source = "beacon"`) and cannot be edited by Owner!
    let ops_msgs_body: Value = http
        .get(format!("{base}/v1/channels/{ops_ch_id}/messages"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ops_msgs: Vec<MessageDto> =
        serde_json::from_value(ops_msgs_body["messages"].clone()).unwrap();
    let alert_msg = ops_msgs
        .iter()
        .find(|m| m.body.get("monitor_card").is_some())
        .expect("automated alert card must be posted to #ops-alerts");
    assert!(
        alert_msg.webhook,
        "automated alert must be marked webhook/system"
    );
    assert_eq!(alert_msg.sender_name, "OarChat Beacon");
    assert!(
        alert_msg.sender_id.is_nil(),
        "automated system alert must not expose a real human user UUID"
    );
    assert_eq!(alert_msg.body["system_source"], json!("beacon"));
    let edit_attempt = http
        .patch(format!("{base}/v1/messages/{}", alert_msg.id))
        .bearer_auth(&owner_tok)
        .json(&json!({ "text": "tampered" }))
        .send()
        .await
        .unwrap();
    assert_eq!(edit_attempt.status(), StatusCode::FORBIDDEN);
    let del_attempt = http
        .delete(format!("{base}/v1/messages/{}", alert_msg.id))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(del_attempt.status(), StatusCode::FORBIDDEN);

    // H5: Add a probe pointing at a live local TCP listener -> starts as `pending` with empty bars,
    //     then `run_probes_once` transitions it to real `ok` status with latency & 1 bar!
    let probe_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let probe_addr = probe_listener.local_addr().unwrap();
    let accept_task = tokio::spawn(async move {
        let _ = probe_listener.accept().await;
    });
    let probe_resp = http
        .post(format!("{base}/v1/monitor/nodes/{node_id}/probes"))
        .bearer_auth(&owner_tok)
        .json(&CreateMonitorProbeRequest {
            name: "Local TCP Health".into(),
            target: format!("127.0.0.1:{}", probe_addr.port()),
            probe_kind: "tcp".into(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(probe_resp.status(), StatusCode::OK);
    let probe: MonitorProbeDto = probe_resp.json().await.unwrap();
    assert_eq!(probe.status, "pending");
    assert_eq!(probe.uptime_pct, 0.0);
    assert!(probe.bars.is_empty());

    // SSRF & unsupported probe kind rejected
    let ssrf_probe = http
        .post(format!("{base}/v1/monitor/nodes/{node_id}/probes"))
        .bearer_auth(&owner_tok)
        .json(&CreateMonitorProbeRequest {
            name: "IMDS".into(),
            target: "http://169.254.169.254/latest/meta-data/".into(),
            probe_kind: "https".into(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(ssrf_probe.status(), StatusCode::BAD_REQUEST);

    let icmp_probe = http
        .post(format!("{base}/v1/monitor/nodes/{node_id}/probes"))
        .bearer_auth(&owner_tok)
        .json(&CreateMonitorProbeRequest {
            name: "ICMP".into(),
            target: "1.1.1.1".into(),
            probe_kind: "icmp".into(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(icmp_probe.status(), StatusCode::BAD_REQUEST);

    let checked = jobs::run_probes_once(&h.state).await.unwrap();
    assert_eq!(checked, 1);
    let _ = accept_task.await;

    let det_resp = http
        .get(format!("{base}/v1/monitor/nodes/{node_id}?period=1h"))
        .bearer_auth(&member_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(det_resp.status(), StatusCode::OK);
    let det: MonitorNodeDetailResponse = det_resp.json().await.unwrap();
    assert!(!det.series.is_empty());
    assert_eq!(det.containers.len(), 1);
    assert_eq!(det.processes.len(), 1);
    assert_eq!(det.probes.len(), 1);
    assert_eq!(det.probes[0].status, "ok");
    assert_eq!(det.probes[0].bars, vec![1]);
    assert_eq!(det.probes[0].uptime_pct, 100.0);
    assert!(det.probes[0].latency_ms.is_some());

    // 9. Member acknowledges the triggered incident
    let alerts_resp = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/alerts"))
        .bearer_auth(&member_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(alerts_resp.status(), StatusCode::OK);
    let alerts: MonitorAlertsResponse = alerts_resp.json().await.unwrap();
    assert_eq!(alerts.incidents.len(), 1);
    assert_eq!(alerts.rules.len(), 7);
    let inc_id = alerts.incidents[0].id.clone();

    let ack_resp = http
        .post(format!("{base}/v1/monitor/incidents/{inc_id}/action"))
        .bearer_auth(&member_tok)
        .json(&MonitorIncidentActionRequest {
            action: "ack".into(),
            mute_minutes: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(ack_resp.status(), StatusCode::OK);
    let acked: MonitorIncidentDto = ack_resp.json().await.unwrap();
    assert_eq!(acked.status, "acked");

    // 10. Member shares node snapshot card to `#general` (which ALSO has a Guest!) ->
    //     Member sees live metrics; Guest gets airtight redacted placeholder!
    let share_resp = http
        .post(format!("{base}/v1/workspaces/{ws_id}/monitor/share-card"))
        .bearer_auth(&member_tok)
        .json(&ShareMonitorCardRequest {
            channel_id: general_ch_id,
            node_id: Some(node_id.clone()),
            card_kind: Some("snapshot".into()),
            note: Some("Checking Tokyo DB disk pressure".into()),
            lang: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(share_resp.status(), StatusCode::OK);
    let shared_msg: MessageDto = share_resp.json().await.unwrap();
    assert_eq!(shared_msg.body["monitor_card"]["redacted"], json!(false));

    let guest_msgs_resp = http
        .get(format!("{base}/v1/channels/{general_ch_id}/messages"))
        .bearer_auth(&guest_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(guest_msgs_resp.status(), StatusCode::OK);
    let guest_msgs_text = guest_msgs_resp.text().await.unwrap();
    assert!(!guest_msgs_text.contains("prod-db-tokyo-01"));
    assert!(!guest_msgs_text.contains("10.24.0.12"));
    assert!(guest_msgs_text.contains("\"redacted\":true"));

    // 11. Token rotation invalidates old agent token; M4 install script is valid POSIX sh and never prints token
    let rot_resp = http
        .post(format!("{base}/v1/monitor/nodes/{node_id}/rotate-token"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(rot_resp.status(), StatusCode::OK);
    let rot: RotateMonitorNodeTokenResponse = rot_resp.json().await.unwrap();
    assert_ne!(rot.agent_token, created.agent_token);

    let install_resp = http
        .get(format!("{base}/v1/monitor/install.sh"))
        .send()
        .await
        .unwrap();
    assert_eq!(install_resp.status(), StatusCode::OK);
    let install_text = install_resp.text().await.unwrap();
    assert!(install_text.contains("oarchat-agent.service"));
    assert!(install_text.contains("chmod 0600"));
    assert!(!install_text.contains("Run oarchat-agent with:"));
    assert!(!install_text.contains("OARCHAT_AGENT_TOKEN=\"$TOKEN\""));

    // Verify shell syntax with `sh -n`
    let sh_check = std::process::Command::new("sh")
        .arg("-n")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            use std::io::Write;
            if let Some(mut stdin) = child.stdin.take() {
                stdin.write_all(install_text.as_bytes())?;
            }
            child.wait()
        })
        .expect("run sh -n on install.sh");
    assert!(
        sh_check.success(),
        "install.sh must pass `sh -n` syntax validation"
    );

    // 12. Owner deletes node -> token revoked & fleet empty
    let del_resp = http
        .delete(format!("{base}/v1/monitor/nodes/{node_id}"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(del_resp.status(), StatusCode::NO_CONTENT);

    let _ = h.shutdown_tx.send(true);
    h.server_handle.abort();
}

#[tokio::test]
async fn beacon_hardening_regressions_h1_h3_h4_h6_m1_m2_m3_m6_m7() {
    let tdb = TestDb::new().await;
    let h = spawn_beacon_server(tdb.pool.clone()).await;
    let http = reqwest::Client::new();
    let base = &h.base_url;

    let owner = register_user(&http, &tdb.pool, base, "owner-hard@acme.dev", "Owner").await;
    let owner_tok = owner["token"].as_str().unwrap().to_string();
    let ws_id = Uuid::parse_str(owner["workspaces"][0]["id"].as_str().unwrap()).unwrap();

    let ops_ch_id: Uuid = http
        .post(format!("{base}/v1/workspaces/{ws_id}/channels"))
        .bearer_auth(&owner_tok)
        .json(&json!({ "name": "ops-hard", "kind": "public" }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["id"]
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok())
        .unwrap();

    // --- M6: Concurrent first loads never create duplicate default rules; deleting all rules does not resurrect ---
    let (r1, r2, r3) = tokio::join!(
        http.get(format!("{base}/v1/workspaces/{ws_id}/monitor/alerts"))
            .bearer_auth(&owner_tok)
            .send(),
        http.get(format!("{base}/v1/workspaces/{ws_id}/monitor/alerts"))
            .bearer_auth(&owner_tok)
            .send(),
        http.get(format!("{base}/v1/workspaces/{ws_id}/monitor/overview"))
            .bearer_auth(&owner_tok)
            .send(),
    );
    assert_eq!(r1.unwrap().status(), StatusCode::OK);
    assert_eq!(r2.unwrap().status(), StatusCode::OK);
    assert_eq!(r3.unwrap().status(), StatusCode::OK);

    let alerts_init: MonitorAlertsResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/alerts"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        alerts_init.rules.len(),
        7,
        "concurrent seeding must yield exactly 7 default rules"
    );

    // Delete all 7 rules and verify they stay deleted
    for rule in &alerts_init.rules {
        let del = http
            .delete(format!("{base}/v1/monitor/rules/{}", rule.id))
            .bearer_auth(&owner_tok)
            .send()
            .await
            .unwrap();
        assert_eq!(del.status(), StatusCode::NO_CONTENT);
    }
    let alerts_empty: MonitorAlertsResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/alerts"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        alerts_empty.rules.is_empty(),
        "deleting all rules must not resurrect defaults"
    );

    // Create node bound to `#ops-hard`
    let created: CreateMonitorNodeResponse = http
        .post(format!("{base}/v1/workspaces/{ws_id}/monitor/nodes"))
        .bearer_auth(&owner_tok)
        .json(&CreateMonitorNodeRequest {
            name: "prod-api-01".into(),
            region: "Singapore".into(),
            group_key: "prod".into(),
            alert_channel_id: Some(ops_ch_id),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let node_id = created.node.id.clone();
    let agent_tok = created.agent_token.clone();

    // --- H1: Muting node and toggling rule MUST preserve channel bindings ---
    let muted_node: MonitorNodeSummaryDto = http
        .patch(format!("{base}/v1/monitor/nodes/{node_id}"))
        .bearer_auth(&owner_tok)
        .json(&UpdateMonitorNodeRequest {
            name: None,
            region: None,
            group_key: None,
            alert_channel_id: None,
            mute_minutes: Some(60),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(muted_node.alert_channel_id, Some(ops_ch_id));
    assert!(muted_node.muted_until.is_some());

    // Unmute node for subsequent tests
    let unmuted_node: MonitorNodeSummaryDto = http
        .patch(format!("{base}/v1/monitor/nodes/{node_id}"))
        .bearer_auth(&owner_tok)
        .json(&UpdateMonitorNodeRequest {
            name: None,
            region: None,
            group_key: None,
            alert_channel_id: None,
            mute_minutes: Some(0),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(unmuted_node.alert_channel_id, Some(ops_ch_id));
    assert!(unmuted_node.muted_until.is_none());

    // Create two CPU rules (H4): 80% warn (duration=0, cooldown=600) + 95% crit (duration=0, cooldown=0)
    let cpu_warn: MonitorAlertRuleDto = http
        .post(format!("{base}/v1/workspaces/{ws_id}/monitor/rules"))
        .bearer_auth(&owner_tok)
        .json(&CreateMonitorAlertRuleRequest {
            name: "CPU Warn 80".into(),
            metric_kind: "cpu".into(),
            threshold: 80.0,
            duration_secs: 0,
            severity: "warn".into(),
            channel_id: Some(ops_ch_id),
            enabled: Some(true),
            cooldown_secs: Some(600),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // Toggle rule enabled=false -> true via typed request, verifying channel_id is NOT wiped (H1)
    let toggled_off: MonitorAlertRuleDto = http
        .patch(format!("{base}/v1/monitor/rules/{}", cpu_warn.id))
        .bearer_auth(&owner_tok)
        .json(&UpdateMonitorAlertRuleRequest {
            name: None,
            threshold: None,
            duration_secs: None,
            severity: None,
            channel_id: None,
            enabled: Some(false),
            cooldown_secs: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(toggled_off.channel_id, Some(ops_ch_id));
    assert!(!toggled_off.enabled);

    let toggled_on: MonitorAlertRuleDto = http
        .patch(format!("{base}/v1/monitor/rules/{}", cpu_warn.id))
        .bearer_auth(&owner_tok)
        .json(&UpdateMonitorAlertRuleRequest {
            name: None,
            threshold: None,
            duration_secs: None,
            severity: None,
            channel_id: None,
            enabled: Some(true),
            cooldown_secs: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(toggled_on.channel_id, Some(ops_ch_id));
    assert!(toggled_on.enabled);

    let cpu_crit: MonitorAlertRuleDto = http
        .post(format!("{base}/v1/workspaces/{ws_id}/monitor/rules"))
        .bearer_auth(&owner_tok)
        .json(&CreateMonitorAlertRuleRequest {
            name: "CPU Crit 95".into(),
            metric_kind: "cpu".into(),
            threshold: 95.0,
            duration_secs: 0,
            severity: "crit".into(),
            channel_id: Some(ops_ch_id),
            enabled: Some(true),
            cooldown_secs: Some(0),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // --- H4: Multi-rule independence on CPU ---
    // 88% -> opens CPU Warn 80 ONLY; CPU Crit 95 hysteresis (88 + 5 < 95) MUST NOT resolve Warn 80!
    http.post(format!("{base}/v1/monitor/ingest"))
        .bearer_auth(&agent_tok)
        .json(&sample_ingest(88.0, 40.0, 40.0, Some(10), vec![]))
        .send()
        .await
        .unwrap();
    let a1: MonitorAlertsResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/alerts"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(a1.incidents.len(), 1);
    assert_eq!(
        a1.incidents[0].rule_id.as_deref(),
        Some(cpu_warn.id.as_str())
    );

    // 97% -> ALSO opens CPU Crit 95 independently alongside Warn 80
    http.post(format!("{base}/v1/monitor/ingest"))
        .bearer_auth(&agent_tok)
        .json(&sample_ingest(97.0, 40.0, 40.0, Some(10), vec![]))
        .send()
        .await
        .unwrap();
    let a2: MonitorAlertsResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/alerts"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(a2.incidents.len(), 2);

    // Drop to 88% -> Crit 95 resolves (88 + 5 < 95), Warn 80 STAYS open!
    http.post(format!("{base}/v1/monitor/ingest"))
        .bearer_auth(&agent_tok)
        .json(&sample_ingest(88.0, 40.0, 40.0, Some(10), vec![]))
        .send()
        .await
        .unwrap();
    let a3: MonitorAlertsResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/alerts"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(a3.incidents.len(), 1);
    assert_eq!(
        a3.incidents[0].rule_id.as_deref(),
        Some(cpu_warn.id.as_str())
    );

    // --- M2: Muted incident automatically returns to `open` once `muted_until` expires ---
    let warn_inc_id = a3.incidents[0].id.clone();
    let muted_inc: MonitorIncidentDto = http
        .post(format!("{base}/v1/monitor/incidents/{warn_inc_id}/action"))
        .bearer_auth(&owner_tok)
        .json(&MonitorIncidentActionRequest {
            action: "mute".into(),
            mute_minutes: Some(60),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(muted_inc.status, "muted");
    sqlx::query(
        "UPDATE monitor_incidents SET muted_until = now() - interval '1 minute' WHERE id = $1",
    )
    .bind(&warn_inc_id)
    .execute(&tdb.pool)
    .await
    .unwrap();
    let after_unmute: MonitorAlertsResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/alerts"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(after_unmute.incidents[0].status, "open");
    assert!(after_unmute.incidents[0].muted_until.is_none());

    // Drop to 70% -> Warn 80 resolves; immediate spike back to 88% MUST be suppressed by cooldown=600 (H3)!
    http.post(format!("{base}/v1/monitor/ingest"))
        .bearer_auth(&agent_tok)
        .json(&sample_ingest(70.0, 40.0, 40.0, Some(10), vec![]))
        .send()
        .await
        .unwrap();
    http.post(format!("{base}/v1/monitor/ingest"))
        .bearer_auth(&agent_tok)
        .json(&sample_ingest(88.0, 40.0, 40.0, Some(10), vec![]))
        .send()
        .await
        .unwrap();
    let a4: MonitorAlertsResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/alerts"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        a4.incidents.is_empty(),
        "cooldown_secs=600 must prevent immediate re-trigger"
    );

    // H3 dip-reset regression: sustained 60s rule with a dip below threshold at t-30s MUST NOT trigger!
    let cpu_sustained: MonitorAlertRuleDto = http
        .post(format!("{base}/v1/workspaces/{ws_id}/monitor/rules"))
        .bearer_auth(&owner_tok)
        .json(&CreateMonitorAlertRuleRequest {
            name: "CPU Sustained 60s".into(),
            metric_kind: "cpu".into(),
            threshold: 85.0,
            duration_secs: 60,
            severity: "warn".into(),
            channel_id: Some(ops_ch_id),
            enabled: Some(true),
            cooldown_secs: Some(0),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    sqlx::query("DELETE FROM monitor_samples WHERE node_id = $1")
        .bind(&node_id)
        .execute(&tdb.pool)
        .await
        .unwrap();
    let t_dip = Utc::now();
    for (secs_ago, cpu_val) in [(70, 90.0), (50, 90.0), (30, 50.0), (20, 90.0), (10, 90.0)] {
        sqlx::query(
            "INSERT INTO monitor_samples
             (node_id, workspace_id, granularity, recorded_at, cpu_pct, load_1, ram_pct, swap_pct,
              disk_pct, net_in_mbps, net_out_mbps, disk_read_mbps, disk_write_mbps)
             VALUES ($1, $2, 'raw', $3, $4, 1.0, 40.0, 0.0, 40.0, 10.0, 5.0, 1.0, 1.0)",
        )
        .bind(&node_id)
        .bind(ws_id)
        .bind(t_dip - Duration::seconds(secs_ago))
        .bind(cpu_val)
        .execute(&tdb.pool)
        .await
        .unwrap();
    }
    http.post(format!("{base}/v1/monitor/ingest"))
        .bearer_auth(&agent_tok)
        .json(&sample_ingest(90.0, 40.0, 40.0, Some(10), vec![]))
        .send()
        .await
        .unwrap();
    let after_dip: MonitorAlertsResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/alerts"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        !after_dip
            .incidents
            .iter()
            .any(|i| i.rule_id.as_deref() == Some(cpu_sustained.id.as_str())),
        "a dip below threshold must reset the sustained duration window"
    );

    // Disable CPU rules before testing M3, H6, M7, M1
    for rid in [&cpu_warn.id, &cpu_crit.id, &cpu_sustained.id] {
        http.delete(format!("{base}/v1/monitor/rules/{rid}"))
            .bearer_auth(&owner_tok)
            .send()
            .await
            .unwrap();
    }

    // --- M3: container_restart (including in-place restart_count increment & ignoring clean Exited(0) stopped) + ssl_expiry ---
    let ctr_rule: MonitorAlertRuleDto = http
        .post(format!("{base}/v1/workspaces/{ws_id}/monitor/rules"))
        .bearer_auth(&owner_tok)
        .json(&CreateMonitorAlertRuleRequest {
            name: "Container Crash".into(),
            metric_kind: "container_restart".into(),
            threshold: 2.0,
            duration_secs: 600,
            severity: "crit".into(),
            channel_id: Some(ops_ch_id),
            enabled: Some(true),
            cooldown_secs: Some(0),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    // Cleanly stopped one-shot containers (status="stopped") MUST NOT false-alarm!
    let clean_ctrs = vec![
        MonitorContainerDto {
            container_id: "111111".into(),
            name: "db-migrate-1".into(),
            image: "app:v1".into(),
            status: "stopped".into(),
            cpu_pct: 0.0,
            mem_used_mb: 0.0,
            mem_limit_mb: 256.0,
            net_in_mbps: 0.0,
            net_out_mbps: 0.0,
            uptime_text: "Exited (0) 3 days ago".into(),
            restart_count: 0,
        },
        MonitorContainerDto {
            container_id: "222222".into(),
            name: "worker-1".into(),
            image: "app:v1".into(),
            status: "running".into(),
            cpu_pct: 12.0,
            mem_used_mb: 128.0,
            mem_limit_mb: 512.0,
            net_in_mbps: 1.0,
            net_out_mbps: 1.0,
            uptime_text: "Up 2 hours".into(),
            restart_count: 0,
        },
    ];
    http.post(format!("{base}/v1/monitor/ingest"))
        .bearer_auth(&agent_tok)
        .json(&sample_ingest(20.0, 30.0, 30.0, Some(10), clean_ctrs))
        .send()
        .await
        .unwrap();
    let ctr_clean_alerts: MonitorAlertsResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/alerts"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        !ctr_clean_alerts
            .incidents
            .iter()
            .any(|i| i.rule_id.as_deref() == Some(ctr_rule.id.as_str())),
        "cleanly stopped containers must not trigger container_restart alert"
    );

    // Same container_id still "running", but restart_count jumped 0 -> 2 (fast in-place restart!) -> MUST trigger!
    let restarted_in_place = vec![MonitorContainerDto {
        container_id: "222222".into(),
        name: "worker-1".into(),
        image: "app:v1".into(),
        status: "running".into(),
        cpu_pct: 15.0,
        mem_used_mb: 140.0,
        mem_limit_mb: 512.0,
        net_in_mbps: 1.0,
        net_out_mbps: 1.0,
        uptime_text: "Up 3 seconds".into(),
        restart_count: 2,
    }];
    http.post(format!("{base}/v1/monitor/ingest"))
        .bearer_auth(&agent_tok)
        .json(&sample_ingest(
            20.0,
            30.0,
            30.0,
            Some(10),
            restarted_in_place,
        ))
        .send()
        .await
        .unwrap();
    let ctr_alerts: MonitorAlertsResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/alerts"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        ctr_alerts
            .incidents
            .iter()
            .any(|i| i.rule_id.as_deref() == Some(ctr_rule.id.as_str())),
        "container_restart rule must trigger on in-place restart_count jump"
    );

    // SSL expiry rule (M3)
    let ssl_rule: MonitorAlertRuleDto = http
        .post(format!("{base}/v1/workspaces/{ws_id}/monitor/rules"))
        .bearer_auth(&owner_tok)
        .json(&CreateMonitorAlertRuleRequest {
            name: "SSL Expiring".into(),
            metric_kind: "ssl_expiry".into(),
            threshold: 14.0,
            duration_secs: 0,
            severity: "warn".into(),
            channel_id: Some(ops_ch_id),
            enabled: Some(true),
            cooldown_secs: Some(0),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ssl_probe: MonitorProbeDto = http
        .post(format!("{base}/v1/monitor/nodes/{node_id}/probes"))
        .bearer_auth(&owner_tok)
        .json(&CreateMonitorProbeRequest {
            name: "Public TLS".into(),
            target: "https://example.com/healthz".into(),
            probe_kind: "https".into(),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    sqlx::query("UPDATE monitor_probes SET ssl_days_left = 5 WHERE id = $1")
        .bind(&ssl_probe.id)
        .execute(&tdb.pool)
        .await
        .unwrap();
    jobs::evaluate_ssl_expiry_rules_for_node(&h.state, ws_id, &node_id)
        .await
        .unwrap();
    let ssl_alerts: MonitorAlertsResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/alerts"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        ssl_alerts
            .incidents
            .iter()
            .any(|i| i.rule_id.as_deref() == Some(ssl_rule.id.as_str())),
        "ssl_expiry rule must trigger when ssl_days_left <= threshold"
    );
    // Renew cert -> auto-resolves!
    sqlx::query("UPDATE monitor_probes SET ssl_days_left = 90 WHERE id = $1")
        .bind(&ssl_probe.id)
        .execute(&tdb.pool)
        .await
        .unwrap();
    jobs::evaluate_ssl_expiry_rules_for_node(&h.state, ws_id, &node_id)
        .await
        .unwrap();
    let ssl_after: MonitorAlertsResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/alerts"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        !ssl_after
            .incidents
            .iter()
            .any(|i| i.rule_id.as_deref() == Some(ssl_rule.id.as_str())),
        "ssl_expiry incident must auto-resolve once renewed"
    );

    // --- H6: 360 raw samples over 1h -> latest point is fresh (NOT 40m behind) + 15m rollups generated ---
    sqlx::query("DELETE FROM monitor_samples WHERE node_id = $1")
        .bind(&node_id)
        .execute(&tdb.pool)
        .await
        .unwrap();
    let now = Utc::now();
    for i in 0..360 {
        let ts = now - Duration::seconds((359 - i) * 10);
        sqlx::query(
            "INSERT INTO monitor_samples
             (node_id, workspace_id, granularity, recorded_at, cpu_pct, load_1, ram_pct, swap_pct,
              net_in_mbps, net_out_mbps, disk_read_mbps, disk_write_mbps)
             VALUES ($1, $2, 'raw', $3, $4, 1.0, 50.0, 0.0, 10.0, 5.0, 1.0, 1.0)",
        )
        .bind(&node_id)
        .bind(ws_id)
        .bind(ts)
        .bind((i % 100) as f64)
        .execute(&tdb.pool)
        .await
        .unwrap();
    }
    let det_1h: MonitorNodeDetailResponse = http
        .get(format!("{base}/v1/monitor/nodes/{node_id}?period=1h"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(det_1h.series.len() <= 120 && det_1h.series.len() >= 100);
    let latest_ts = det_1h.series.last().unwrap().ts;
    assert!(
        (now - latest_ts).num_seconds() <= 60,
        "1h series must cover up to now, got lag {}s",
        (now - latest_ts).num_seconds()
    );
    // Run rollup twice -> 1m AND 15m created with zero duplicates
    jobs::run_sample_rollup_and_retention(&h.state)
        .await
        .unwrap();
    let cnt_15m_first: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM monitor_samples WHERE node_id = $1 AND granularity = '15m'",
    )
    .bind(&node_id)
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    assert!(cnt_15m_first >= 3, "15m rollup rows must be generated");
    jobs::run_sample_rollup_and_retention(&h.state)
        .await
        .unwrap();
    let cnt_15m_second: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM monitor_samples WHERE node_id = $1 AND granularity = '15m'",
    )
    .bind(&node_id)
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    assert_eq!(
        cnt_15m_first, cnt_15m_second,
        "15m rollup must be idempotent"
    );

    let det_7d: MonitorNodeDetailResponse = http
        .get(format!("{base}/v1/monitor/nodes/{node_id}?period=7d"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!det_7d.series.is_empty());

    // Round-2 #4: 15m rollup lower bound MUST be aligned to a 15-minute boundary so the oldest
    // 15m bucket in the 25h lookback window is never partially overwritten by truncated 1m rows.
    let now_rollup = Utc::now();
    let floor_15m_secs = (now_rollup.timestamp() / 900) * 900;
    let floor_15m = chrono::DateTime::<Utc>::from_timestamp(floor_15m_secs, 0).unwrap();
    let oldest_15m_bucket = floor_15m - Duration::hours(25);
    let next_15m_bucket = oldest_15m_bucket + Duration::minutes(15);
    for bucket in [oldest_15m_bucket, next_15m_bucket] {
        sqlx::query(
            "INSERT INTO monitor_samples
             (node_id, workspace_id, granularity, recorded_at, cpu_pct, load_1, ram_pct, swap_pct,
              disk_pct, net_in_mbps, net_out_mbps, disk_read_mbps, disk_write_mbps)
             VALUES ($1, $2, '15m', $3, 50.0, 1.0, 50.0, 0.0, 50.0, 10.0, 5.0, 1.0, 1.0)
             ON CONFLICT (node_id, granularity, recorded_at) WHERE granularity IN ('1m', '15m')
             DO UPDATE SET cpu_pct = EXCLUDED.cpu_pct",
        )
        .bind(&node_id)
        .bind(ws_id)
        .bind(bucket)
        .execute(&tdb.pool)
        .await
        .unwrap();
        for (offset_mins, cpu_val) in [(0i64, 10.0f64), (14i64, 90.0f64)] {
            sqlx::query(
                "INSERT INTO monitor_samples
                 (node_id, workspace_id, granularity, recorded_at, cpu_pct, load_1, ram_pct, swap_pct,
                  disk_pct, net_in_mbps, net_out_mbps, disk_read_mbps, disk_write_mbps)
                 VALUES ($1, $2, '1m', $3, $4, 1.0, 50.0, 0.0, 50.0, 10.0, 5.0, 1.0, 1.0)
                 ON CONFLICT (node_id, granularity, recorded_at) WHERE granularity IN ('1m', '15m')
                 DO UPDATE SET cpu_pct = EXCLUDED.cpu_pct",
            )
            .bind(&node_id)
            .bind(ws_id)
            .bind(bucket + Duration::minutes(offset_mins))
            .bind(cpu_val)
            .execute(&tdb.pool)
            .await
            .unwrap();
        }
    }
    jobs::run_sample_rollup_and_retention(&h.state)
        .await
        .unwrap();
    for bucket in [oldest_15m_bucket, next_15m_bucket] {
        let avg_cpu: f64 = sqlx::query_scalar(
            "SELECT cpu_pct FROM monitor_samples
             WHERE node_id = $1 AND granularity = '15m' AND recorded_at = $2",
        )
        .bind(&node_id)
        .bind(bucket)
        .fetch_one(&tdb.pool)
        .await
        .unwrap();
        assert!(
            (avg_cpu - 50.0).abs() < 0.01,
            "15m bucket at {bucket} must preserve full average 50.0 (not truncated 90.0), got {avg_cpu}"
        );
    }

    // --- M7: Agent interval 120s must NOT be marked offline after 90s ---
    let ack_120: MonitorAgentIngestResponse = http
        .post(format!("{base}/v1/monitor/ingest"))
        .bearer_auth(&agent_tok)
        .json(&sample_ingest(20.0, 30.0, 30.0, Some(120), vec![]))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ack_120.next_interval_secs, 120);

    sqlx::query(
        "UPDATE monitor_nodes SET last_seen_at = now() - interval '90 seconds' WHERE id = $1",
    )
    .bind(&node_id)
    .execute(&tdb.pool)
    .await
    .unwrap();
    jobs::check_offline_nodes(&h.state).await.unwrap();
    let ov_120: MonitorFleetOverviewResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/overview"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        ov_120.nodes[0].status, "online",
        "120s-interval node must stay online at 90s since last heartbeat"
    );

    // --- M1: Node muted while going offline MUST alert once mute expires ---
    let offline_rule: MonitorAlertRuleDto = http
        .post(format!("{base}/v1/workspaces/{ws_id}/monitor/rules"))
        .bearer_auth(&owner_tok)
        .json(&CreateMonitorAlertRuleRequest {
            name: "Node Offline".into(),
            metric_kind: "offline".into(),
            threshold: 60.0,
            duration_secs: 60,
            severity: "crit".into(),
            channel_id: Some(ops_ch_id),
            enabled: Some(true),
            cooldown_secs: Some(0),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    // Mute node and push last_seen_at past dynamic grace (375s -> 420s ago)
    sqlx::query(
        "UPDATE monitor_nodes
         SET muted_until = now() + interval '1 hour',
             last_seen_at = now() - interval '420 seconds'
         WHERE id = $1",
    )
    .bind(&node_id)
    .execute(&tdb.pool)
    .await
    .unwrap();
    jobs::check_offline_nodes(&h.state).await.unwrap();
    let off_during_mute: MonitorAlertsResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/alerts"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        !off_during_mute
            .incidents
            .iter()
            .any(|i| i.rule_id.as_deref() == Some(offline_rule.id.as_str())),
        "no offline alert while node is muted"
    );
    // Mute expires while node is STILL offline -> watchdog MUST fire the offline incident now!
    sqlx::query("UPDATE monitor_nodes SET muted_until = now() - interval '1 minute' WHERE id = $1")
        .bind(&node_id)
        .execute(&tdb.pool)
        .await
        .unwrap();
    jobs::check_offline_nodes(&h.state).await.unwrap();
    let off_after_mute: MonitorAlertsResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/alerts"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        off_after_mute
            .incidents
            .iter()
            .any(|i| i.rule_id.as_deref() == Some(offline_rule.id.as_str())),
        "offline alert MUST fire once mute expires for a still-offline node"
    );

    let _ = h.shutdown_tx.send(true);
    h.server_handle.abort();
}

#[tokio::test]
async fn beacon_security_auth_oracle_channel_binding_and_guest_unbind() {
    let tdb = TestDb::new().await;
    let h = spawn_beacon_server(tdb.pool.clone()).await;
    let http = reqwest::Client::new();
    let base = &h.base_url;

    let owner = register_user(&http, &tdb.pool, base, "owner-sec@acme.dev", "Owner").await;
    let member = register_user(&http, &tdb.pool, base, "member-sec@acme.dev", "Member").await;
    let outsider =
        register_user(&http, &tdb.pool, base, "outsider-sec@other.dev", "Outsider").await;

    let owner_tok = owner["token"].as_str().unwrap().to_string();
    let member_tok = member["token"].as_str().unwrap().to_string();
    let outsider_tok = outsider["token"].as_str().unwrap().to_string();
    let member_id = Uuid::parse_str(member["user"]["id"].as_str().unwrap()).unwrap();
    let ws_id = Uuid::parse_str(owner["workspaces"][0]["id"].as_str().unwrap()).unwrap();

    // Ensure Business plan so multi-channel guest tests exercise all guest flows.
    sqlx::query(
        "INSERT INTO workspace_quotas (workspace_id, plan_tier, lifecycle_status)
         VALUES ($1, 'business', 'active')
         ON CONFLICT (workspace_id) DO UPDATE SET plan_tier = 'business', lifecycle_status = 'active'",
    )
    .bind(ws_id)
    .execute(&tdb.pool)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'member') ON CONFLICT DO NOTHING",
    )
    .bind(ws_id)
    .bind(member_id)
    .execute(&tdb.pool)
    .await
    .unwrap();

    // Helper to create public channels
    let create_ch = |tok: String, name: &'static str, kind: &'static str| {
        let http = http.clone();
        let base = base.clone();
        async move {
            let resp = http
                .post(format!("{base}/v1/workspaces/{ws_id}/channels"))
                .bearer_auth(&tok)
                .json(&json!({ "name": name, "kind": kind }))
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::CREATED);
            let body: Value = resp.json().await.unwrap();
            Uuid::parse_str(body["id"].as_str().unwrap()).unwrap()
        }
    };

    let ops_ch_1 = create_ch(owner_tok.clone(), "ops-sec-1", "public").await;
    let ops_ch_2 = create_ch(owner_tok.clone(), "ops-sec-2", "public").await;
    let ops_ch_3 = create_ch(owner_tok.clone(), "ops-sec-3", "public").await;
    // Private channel created by Member (Owner is NOT a member of it!)
    let member_private_ch = create_ch(member_tok.clone(), "member-secret", "private").await;
    // Direct DM channel between Owner and Member
    let dm_resp = http
        .post(format!("{base}/v1/channels/direct"))
        .bearer_auth(&owner_tok)
        .json(&json!({ "workspace_id": ws_id, "user_ids": [member_id] }))
        .send()
        .await
        .unwrap();
    assert!(dm_resp.status().is_success());
    let dm_json: Value = dm_resp.json().await.unwrap();
    let dm_ch_id = Uuid::parse_str(dm_json["id"].as_str().unwrap()).unwrap();

    // --- Item 17: Reject direct DM & non-member private channel on create_node / create_alert_rule ---
    let dm_node_resp = http
        .post(format!("{base}/v1/workspaces/{ws_id}/monitor/nodes"))
        .bearer_auth(&owner_tok)
        .json(&CreateMonitorNodeRequest {
            name: "dm-node".into(),
            region: "Tokyo".into(),
            group_key: "prod".into(),
            alert_channel_id: Some(dm_ch_id),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(dm_node_resp.status(), StatusCode::BAD_REQUEST);

    let priv_node_resp = http
        .post(format!("{base}/v1/workspaces/{ws_id}/monitor/nodes"))
        .bearer_auth(&owner_tok)
        .json(&CreateMonitorNodeRequest {
            name: "priv-node".into(),
            region: "Tokyo".into(),
            group_key: "prod".into(),
            alert_channel_id: Some(member_private_ch),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(priv_node_resp.status(), StatusCode::FORBIDDEN);

    let dm_rule_resp = http
        .post(format!("{base}/v1/workspaces/{ws_id}/monitor/rules"))
        .bearer_auth(&owner_tok)
        .json(&CreateMonitorAlertRuleRequest {
            name: "DM Rule".into(),
            metric_kind: "cpu".into(),
            threshold: 80.0,
            duration_secs: 0,
            severity: "warn".into(),
            channel_id: Some(dm_ch_id),
            enabled: Some(true),
            cooldown_secs: Some(0),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(dm_rule_resp.status(), StatusCode::BAD_REQUEST);

    let priv_rule_resp = http
        .post(format!("{base}/v1/workspaces/{ws_id}/monitor/rules"))
        .bearer_auth(&owner_tok)
        .json(&CreateMonitorAlertRuleRequest {
            name: "Private Rule".into(),
            metric_kind: "cpu".into(),
            threshold: 80.0,
            duration_secs: 0,
            severity: "warn".into(),
            channel_id: Some(member_private_ch),
            enabled: Some(true),
            cooldown_secs: Some(0),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(priv_rule_resp.status(), StatusCode::FORBIDDEN);

    // Create a valid node, probe, rule, and incident to test Item 19 & Item 17 update rejections
    let created: CreateMonitorNodeResponse = http
        .post(format!("{base}/v1/workspaces/{ws_id}/monitor/nodes"))
        .bearer_auth(&owner_tok)
        .json(&CreateMonitorNodeRequest {
            name: "sec-node-1".into(),
            region: "Tokyo".into(),
            group_key: "prod".into(),
            alert_channel_id: Some(ops_ch_1),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let node_id = created.node.id.clone();

    let probe: MonitorProbeDto = http
        .post(format!("{base}/v1/monitor/nodes/{node_id}/probes"))
        .bearer_auth(&owner_tok)
        .json(&CreateMonitorProbeRequest {
            name: "Health".into(),
            target: "https://example.com/health".into(),
            probe_kind: "https".into(),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let rule: MonitorAlertRuleDto = http
        .post(format!("{base}/v1/workspaces/{ws_id}/monitor/rules"))
        .bearer_auth(&owner_tok)
        .json(&CreateMonitorAlertRuleRequest {
            name: "CPU High".into(),
            metric_kind: "cpu".into(),
            threshold: 80.0,
            duration_secs: 0,
            severity: "warn".into(),
            channel_id: Some(ops_ch_1),
            enabled: Some(true),
            cooldown_secs: Some(0),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // Update node / rule with DM or non-member private channel MUST also fail
    let upd_dm_node = http
        .patch(format!("{base}/v1/monitor/nodes/{node_id}"))
        .bearer_auth(&owner_tok)
        .json(&json!({ "alert_channel_id": dm_ch_id }))
        .send()
        .await
        .unwrap();
    assert_eq!(upd_dm_node.status(), StatusCode::BAD_REQUEST);

    let upd_priv_rule = http
        .patch(format!("{base}/v1/monitor/rules/{}", rule.id))
        .bearer_auth(&owner_tok)
        .json(&json!({ "channel_id": member_private_ch }))
        .send()
        .await
        .unwrap();
    assert_eq!(upd_priv_rule.status(), StatusCode::FORBIDDEN);

    // Trigger an incident so we have a real incident ID
    let ing = http
        .post(format!("{base}/v1/monitor/ingest"))
        .bearer_auth(&created.agent_token)
        .json(&sample_ingest(92.0, 40.0, 40.0, Some(10), vec![]))
        .send()
        .await
        .unwrap();
    assert_eq!(ing.status(), StatusCode::OK);
    let alerts: MonitorAlertsResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/alerts"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let inc_id = alerts.incidents[0].id.clone();

    // --- Item 19: ALL 9 ID-based endpoints MUST return 401 when unauthenticated (even for bogus IDs!) ---
    for (method, path, body) in [
        ("GET", format!("/v1/monitor/nodes/{node_id}"), None),
        (
            "GET",
            "/v1/monitor/nodes/node-nonexistent".to_string(),
            None,
        ),
        (
            "PATCH",
            format!("/v1/monitor/nodes/{node_id}"),
            Some(json!({ "name": "x" })),
        ),
        (
            "PATCH",
            "/v1/monitor/nodes/node-nonexistent".to_string(),
            Some(json!({ "name": "x" })),
        ),
        ("DELETE", format!("/v1/monitor/nodes/{node_id}"), None),
        (
            "DELETE",
            "/v1/monitor/nodes/node-nonexistent".to_string(),
            None,
        ),
        (
            "POST",
            format!("/v1/monitor/nodes/{node_id}/rotate-token"),
            None,
        ),
        (
            "POST",
            "/v1/monitor/nodes/node-nonexistent/rotate-token".to_string(),
            None,
        ),
        (
            "POST",
            format!("/v1/monitor/nodes/{node_id}/probes"),
            Some(json!({ "name": "p", "target": "https://example.com", "probe_kind": "https" })),
        ),
        (
            "POST",
            "/v1/monitor/nodes/node-nonexistent/probes".to_string(),
            Some(json!({ "name": "p", "target": "https://example.com", "probe_kind": "https" })),
        ),
        ("DELETE", format!("/v1/monitor/probes/{}", probe.id), None),
        (
            "DELETE",
            "/v1/monitor/probes/probe-nonexistent".to_string(),
            None,
        ),
        (
            "PATCH",
            format!("/v1/monitor/rules/{}", rule.id),
            Some(json!({ "enabled": false })),
        ),
        (
            "PATCH",
            "/v1/monitor/rules/mrule-nonexistent".to_string(),
            Some(json!({ "enabled": false })),
        ),
        ("DELETE", format!("/v1/monitor/rules/{}", rule.id), None),
        (
            "DELETE",
            "/v1/monitor/rules/mrule-nonexistent".to_string(),
            None,
        ),
        (
            "POST",
            format!("/v1/monitor/incidents/{inc_id}/action"),
            Some(json!({ "action": "ack" })),
        ),
        (
            "POST",
            "/v1/monitor/incidents/inc-nonexistent/action".to_string(),
            Some(json!({ "action": "ack" })),
        ),
    ] {
        let mut req = match method {
            "GET" => http.get(format!("{base}{path}")),
            "PATCH" => http.patch(format!("{base}{path}")),
            "DELETE" => http.delete(format!("{base}{path}")),
            "POST" => http.post(format!("{base}{path}")),
            _ => unreachable!(),
        };
        if let Some(b) = body {
            req = req.json(&b);
        }
        let resp = req.send().await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::UNAUTHORIZED,
            "unauthenticated {method} {path} must return 401 before DB lookup"
        );
    }

    // Outsider (authenticated in a different workspace) MUST get 404 (not 403) on owner's IDs!
    for (method, path, body) in [
        ("GET", format!("/v1/monitor/nodes/{node_id}"), None),
        (
            "PATCH",
            format!("/v1/monitor/nodes/{node_id}"),
            Some(json!({ "name": "x" })),
        ),
        ("DELETE", format!("/v1/monitor/nodes/{node_id}"), None),
        (
            "POST",
            format!("/v1/monitor/nodes/{node_id}/rotate-token"),
            None,
        ),
        (
            "POST",
            format!("/v1/monitor/nodes/{node_id}/probes"),
            Some(json!({ "name": "p", "target": "https://example.com", "probe_kind": "https" })),
        ),
        ("DELETE", format!("/v1/monitor/probes/{}", probe.id), None),
        (
            "PATCH",
            format!("/v1/monitor/rules/{}", rule.id),
            Some(json!({ "enabled": false })),
        ),
        ("DELETE", format!("/v1/monitor/rules/{}", rule.id), None),
        (
            "POST",
            format!("/v1/monitor/incidents/{inc_id}/action"),
            Some(json!({ "action": "ack" })),
        ),
    ] {
        let mut req = match method {
            "GET" => http.get(format!("{base}{path}")),
            "PATCH" => http.patch(format!("{base}{path}")),
            "DELETE" => http.delete(format!("{base}{path}")),
            "POST" => http.post(format!("{base}{path}")),
            _ => unreachable!(),
        };
        req = req.bearer_auth(&outsider_tok);
        if let Some(b) = body {
            req = req.json(&b);
        }
        let resp = req.send().await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::NOT_FOUND,
            "cross-workspace {method} {path} must return 404 to prevent ID enumeration"
        );
    }

    // --- Item 22: Guest magic-link redemption, channel updates, re-invite, & reactivation auto-unbind Beacon channels ---
    // Bind node & rule to ops_ch_1, invite a new guest to ops_ch_1, and redeem magic link.
    let inv_resp = http
        .post(format!("{base}/v1/workspaces/{ws_id}/guests"))
        .bearer_auth(&owner_tok)
        .json(&json!({
            "email": "ext-guest-unbind@partner.dev",
            "display_name": "Partner Guest",
            "channel_ids": [ops_ch_1]
        }))
        .send()
        .await
        .unwrap();
    assert!(inv_resp.status().is_success());
    let magic_url: String = sqlx::query_scalar(
        "SELECT payload->>'magic_url' FROM mail_outbox
         WHERE kind = 'guest_magic_link' AND email = 'ext-guest-unbind@partner.dev'
         ORDER BY created_at DESC LIMIT 1",
    )
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    let magic_tok = magic_url.split_once("#token=").unwrap().1.to_string();

    let redeem_resp = http
        .post(format!("{base}/v1/auth/magic-link/redeem"))
        .json(&json!({ "token": magic_tok }))
        .send()
        .await
        .unwrap();
    assert!(redeem_resp.status().is_success());
    let redeem_json: Value = redeem_resp.json().await.unwrap();
    let guest_uid = Uuid::parse_str(redeem_json["user"]["id"].as_str().unwrap()).unwrap();

    let (n_ch, r_ch): (Option<Uuid>, Option<Uuid>) = (
        sqlx::query_scalar("SELECT alert_channel_id FROM monitor_nodes WHERE id = $1")
            .bind(&node_id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap(),
        sqlx::query_scalar("SELECT channel_id FROM monitor_alert_rules WHERE id = $1")
            .bind(&rule.id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap(),
    );
    assert_eq!(
        n_ch, None,
        "magic-link redemption must unbind monitor_nodes.alert_channel_id"
    );
    assert_eq!(
        r_ch, None,
        "magic-link redemption must unbind monitor_alert_rules.channel_id"
    );

    // Re-bind node & rule to ops_ch_2, then expand guest channels to include ops_ch_2 via PATCH /guests/{uid}/channels
    assert_eq!(
        http.patch(format!("{base}/v1/monitor/nodes/{node_id}"))
            .bearer_auth(&owner_tok)
            .json(&json!({ "alert_channel_id": ops_ch_2 }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        http.patch(format!("{base}/v1/monitor/rules/{}", rule.id))
            .bearer_auth(&owner_tok)
            .json(&json!({ "channel_id": ops_ch_2 }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let patch_guest = http
        .patch(format!(
            "{base}/v1/workspaces/{ws_id}/guests/{guest_uid}/channels"
        ))
        .bearer_auth(&owner_tok)
        .json(&json!({ "channel_ids": [ops_ch_1, ops_ch_2] }))
        .send()
        .await
        .unwrap();
    assert_eq!(patch_guest.status(), StatusCode::OK);
    let n_ch2: Option<Uuid> =
        sqlx::query_scalar("SELECT alert_channel_id FROM monitor_nodes WHERE id = $1")
            .bind(&node_id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    let r_ch2: Option<Uuid> =
        sqlx::query_scalar("SELECT channel_id FROM monitor_alert_rules WHERE id = $1")
            .bind(&rule.id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert_eq!(
        n_ch2, None,
        "update_guest_channels must unbind monitor_nodes.alert_channel_id"
    );
    assert_eq!(
        r_ch2, None,
        "update_guest_channels must unbind monitor_alert_rules.channel_id"
    );

    // Re-bind node & rule to ops_ch_3, then re-invite active guest with ops_ch_3 (hits active-guest path in guests.rs!)
    assert_eq!(
        http.patch(format!("{base}/v1/monitor/nodes/{node_id}"))
            .bearer_auth(&owner_tok)
            .json(&json!({ "alert_channel_id": ops_ch_3 }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        http.patch(format!("{base}/v1/monitor/rules/{}", rule.id))
            .bearer_auth(&owner_tok)
            .json(&json!({ "channel_id": ops_ch_3 }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let reinv_resp = http
        .post(format!("{base}/v1/workspaces/{ws_id}/guests"))
        .bearer_auth(&owner_tok)
        .json(&json!({
            "email": "ext-guest-unbind@partner.dev",
            "display_name": "Partner Guest",
            "channel_ids": [ops_ch_1, ops_ch_3]
        }))
        .send()
        .await
        .unwrap();
    assert!(reinv_resp.status().is_success());
    let n_ch3: Option<Uuid> =
        sqlx::query_scalar("SELECT alert_channel_id FROM monitor_nodes WHERE id = $1")
            .bind(&node_id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    let r_ch3: Option<Uuid> =
        sqlx::query_scalar("SELECT channel_id FROM monitor_alert_rules WHERE id = $1")
            .bind(&rule.id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert_eq!(
        n_ch3, None,
        "re-inviting active guest must unbind monitor_nodes.alert_channel_id"
    );
    assert_eq!(
        r_ch3, None,
        "re-inviting active guest must unbind monitor_alert_rules.channel_id"
    );

    // Deactivate guest -> re-bind node & rule to ops_ch_3 -> reactivate guest via HTTP -> MUST unbind!
    sqlx::query(
        "UPDATE memberships SET deactivated_at = now() WHERE workspace_id = $1 AND user_id = $2",
    )
    .bind(ws_id)
    .bind(guest_uid)
    .execute(&tdb.pool)
    .await
    .unwrap();
    assert_eq!(
        http.patch(format!("{base}/v1/monitor/nodes/{node_id}"))
            .bearer_auth(&owner_tok)
            .json(&json!({ "alert_channel_id": ops_ch_3 }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        http.patch(format!("{base}/v1/monitor/rules/{}", rule.id))
            .bearer_auth(&owner_tok)
            .json(&json!({ "channel_id": ops_ch_3 }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let react_resp = http
        .post(format!(
            "{base}/v1/workspaces/{ws_id}/members/{guest_uid}/reactivate"
        ))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap();
    assert!(react_resp.status().is_success());
    let n_ch4: Option<Uuid> =
        sqlx::query_scalar("SELECT alert_channel_id FROM monitor_nodes WHERE id = $1")
            .bind(&node_id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    let r_ch4: Option<Uuid> =
        sqlx::query_scalar("SELECT channel_id FROM monitor_alert_rules WHERE id = $1")
            .bind(&rule.id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert_eq!(
        n_ch4, None,
        "guest reactivation must unbind monitor_nodes.alert_channel_id"
    );
    assert_eq!(
        r_ch4, None,
        "guest reactivation must unbind monitor_alert_rules.channel_id"
    );

    // Dispatch-time guard: forcibly point rule at dm_ch_id in DB and confirm no alert card is posted to DM
    sqlx::query("UPDATE monitor_alert_rules SET channel_id = $2 WHERE id = $1")
        .bind(&rule.id)
        .bind(dm_ch_id)
        .execute(&tdb.pool)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE monitor_incidents SET status = 'resolved', resolved_at = now() WHERE node_id = $1",
    )
    .bind(&node_id)
    .execute(&tdb.pool)
    .await
    .unwrap();
    let dm_ing = http
        .post(format!("{base}/v1/monitor/ingest"))
        .bearer_auth(&created.agent_token)
        .json(&sample_ingest(95.0, 40.0, 40.0, Some(10), vec![]))
        .send()
        .await
        .unwrap();
    assert_eq!(dm_ing.status(), StatusCode::OK);
    let dm_msg_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM messages WHERE channel_id = $1")
            .bind(dm_ch_id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert_eq!(
        dm_msg_count, 0,
        "dispatch-time guard must refuse to post alert cards to direct DMs"
    );

    let _ = h.shutdown_tx.send(true);
    h.server_handle.abort();
}

#[tokio::test]
async fn beacon_security_ingest_sanitization_quotas_frozen_and_incident_integrity() {
    let tdb = TestDb::new().await;
    let h = spawn_beacon_server(tdb.pool.clone()).await;
    let http = reqwest::Client::new();
    let base = &h.base_url;

    let owner = register_user(&http, &tdb.pool, base, "owner-int@acme.dev", "Owner").await;
    let owner_tok = owner["token"].as_str().unwrap().to_string();
    let ws_id = Uuid::parse_str(owner["workspaces"][0]["id"].as_str().unwrap()).unwrap();

    let created: CreateMonitorNodeResponse = http
        .post(format!("{base}/v1/workspaces/{ws_id}/monitor/nodes"))
        .bearer_auth(&owner_tok)
        .json(&CreateMonitorNodeRequest {
            name: "int-node-1".into(),
            region: "Frankfurt".into(),
            group_key: "prod".into(),
            alert_channel_id: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let node_id = created.node.id.clone();
    let agent_tok = created.agent_token.clone();

    let cpu_rule: MonitorAlertRuleDto = http
        .post(format!("{base}/v1/workspaces/{ws_id}/monitor/rules"))
        .bearer_auth(&owner_tok)
        .json(&CreateMonitorAlertRuleRequest {
            name: "Instant CPU 80".into(),
            metric_kind: "cpu".into(),
            threshold: 80.0,
            duration_secs: 0,
            severity: "crit".into(),
            channel_id: None,
            enabled: Some(true),
            cooldown_secs: Some(0),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // --- Item 18: Ingest nested string sanitization & unsigned integer overflow clamping ---
    let long_dirty = format!("\x00\x1b[31m{}\x07", "A".repeat(400));
    let mut dirty_req = sample_ingest(
        91.0,
        50.0,
        50.0,
        Some(u32::MAX),
        vec![MonitorContainerDto {
            container_id: long_dirty.clone(),
            name: long_dirty.clone(),
            image: long_dirty.clone(),
            status: format!("running\x00\x1b{}", "X".repeat(100)),
            cpu_pct: -5.0,
            mem_used_mb: -12.5,
            mem_limit_mb: -3.0,
            net_in_mbps: -1.0,
            net_out_mbps: -2.0,
            uptime_text: long_dirty.clone(),
            restart_count: 0,
        }],
    );
    dirty_req.vcpu_count = Some(u32::MAX);
    dirty_req.uptime_secs = u64::MAX;
    dirty_req.partitions = (0..30)
        .map(|i| MonitorDiskPartitionDto {
            mount: format!("/mnt/{i}/{}", long_dirty),
            fs: format!("ext4\x00{}", "F".repeat(120)),
            used_gb: -10.0,
            total_gb: -1.0,
            pct: 150.0,
        })
        .collect();
    dirty_req.processes = vec![MonitorProcessDto {
        pid: 42,
        user: format!("root\x00{}", "U".repeat(120)),
        command: long_dirty.clone(),
        cpu_pct: -1.0,
        mem_pct: 200.0,
        rss_mb: -5.0,
        state: format!("R\x00{}", "S".repeat(50)),
    }];

    let ing_resp = http
        .post(format!("{base}/v1/monitor/ingest"))
        .bearer_auth(&agent_tok)
        .json(&dirty_req)
        .send()
        .await
        .unwrap();
    assert_eq!(ing_resp.status(), StatusCode::OK);
    let ing_ack: MonitorAgentIngestResponse = ing_resp.json().await.unwrap();
    assert_eq!(
        ing_ack.next_interval_secs, 300,
        "u32::MAX interval must clamp to 300, not overflow negative to 5"
    );

    let det: MonitorNodeDetailResponse = http
        .get(format!("{base}/v1/monitor/nodes/{node_id}?period=1h"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(det.node.vcpu_count, i32::MAX as u32);
    assert_eq!(det.node.uptime_secs, i64::MAX as u64);
    assert_eq!(det.partitions.len(), 24, "partitions must be capped at 24");
    assert!(det.partitions[0].mount.chars().count() <= 256);
    assert!(!det.partitions[0].mount.chars().any(|c| c.is_control()));
    assert!(det.partitions[0].fs.chars().count() <= 64);
    assert_eq!(det.partitions[0].used_gb, 0.0);
    assert_eq!(det.partitions[0].pct, 100.0);
    assert_eq!(det.containers.len(), 1);
    assert!(det.containers[0].container_id.chars().count() <= 64);
    assert!(det.containers[0].name.chars().count() <= 128);
    assert!(det.containers[0].image.chars().count() <= 256);
    assert!(det.containers[0].status.chars().count() <= 32);
    assert!(!det.containers[0].name.chars().any(|c| c.is_control()));
    assert_eq!(det.containers[0].cpu_pct, 0.0);
    assert_eq!(det.containers[0].mem_used_mb, 0.0);
    assert_eq!(det.processes.len(), 1);
    assert!(det.processes[0].user.chars().count() <= 64);
    assert!(det.processes[0].command.chars().count() <= 256);
    assert!(det.processes[0].state.chars().count() <= 16);
    assert_eq!(det.processes[0].mem_pct, 100.0);

    // --- Item 20: Partial unique index prevents duplicate active incidents per (node_id, dedup_key) ---
    let alerts: MonitorAlertsResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/alerts"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(alerts.incidents.len(), 1);
    let inc_id = alerts.incidents[0].id.clone();

    let dup_insert: Option<String> = sqlx::query_scalar(
        "INSERT INTO monitor_incidents
         (id, workspace_id, node_id, rule_id, dedup_key, severity, status, title, detail)
         VALUES ('inc-dup-race', $1, $2, $3, $4, 'crit', 'open', 'dup', 'dup')
         ON CONFLICT (node_id, dedup_key) WHERE status <> 'resolved' DO NOTHING
         RETURNING id",
    )
    .bind(ws_id)
    .bind(&node_id)
    .bind(&cpu_rule.id)
    .bind(format!("rule:{}", cpu_rule.id))
    .fetch_optional(&tdb.pool)
    .await
    .unwrap();
    assert!(
        dup_insert.is_none(),
        "unique partial index must suppress concurrent duplicate active incident"
    );

    // --- Item 23: Non-resolve action on a resolved incident returns 409 Conflict ---
    let res_resp = http
        .post(format!("{base}/v1/monitor/incidents/{inc_id}/action"))
        .bearer_auth(&owner_tok)
        .json(&MonitorIncidentActionRequest {
            action: "resolve".into(),
            mute_minutes: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(res_resp.status(), StatusCode::OK);

    for bad_action in ["ack", "unack", "mute", "unmute"] {
        let conflict_resp = http
            .post(format!("{base}/v1/monitor/incidents/{inc_id}/action"))
            .bearer_auth(&owner_tok)
            .json(&MonitorIncidentActionRequest {
                action: bad_action.into(),
                mute_minutes: Some(30),
            })
            .send()
            .await
            .unwrap();
        assert_eq!(
            conflict_resp.status(),
            StatusCode::CONFLICT,
            "{bad_action} on a resolved incident must return 409 Conflict"
        );
    }

    // --- Item 23: Soft-deleted node incidents excluded from overview count, alerts list, and incident actions ---
    let node2: CreateMonitorNodeResponse = http
        .post(format!("{base}/v1/workspaces/{ws_id}/monitor/nodes"))
        .bearer_auth(&owner_tok)
        .json(&CreateMonitorNodeRequest {
            name: "int-node-2".into(),
            region: "Frankfurt".into(),
            group_key: "prod".into(),
            alert_channel_id: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        http.post(format!("{base}/v1/monitor/ingest"))
            .bearer_auth(&node2.agent_token)
            .json(&sample_ingest(95.0, 40.0, 40.0, Some(10), vec![]))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let alerts2: MonitorAlertsResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/alerts"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(alerts2.incidents.len(), 1);
    let node2_inc_id = alerts2.incidents[0].id.clone();

    // Soft-delete node2 directly while leaving its incident status='open' to test query filtering!
    sqlx::query("UPDATE monitor_nodes SET deleted_at = now() WHERE id = $1")
        .bind(&node2.node.id)
        .execute(&tdb.pool)
        .await
        .unwrap();

    let ov_after_del: MonitorFleetOverviewResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/overview"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        ov_after_del.active_incident_count, 0,
        "overview active_incident_count must exclude soft-deleted nodes"
    );

    let alerts_after_del: MonitorAlertsResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/alerts"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        alerts_after_del.incidents.is_empty(),
        "list_alerts must exclude incidents belonging to soft-deleted nodes"
    );

    let act_deleted = http
        .post(format!("{base}/v1/monitor/incidents/{node2_inc_id}/action"))
        .bearer_auth(&owner_tok)
        .json(&MonitorIncidentActionRequest {
            action: "ack".into(),
            mute_minutes: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(
        act_deleted.status(),
        StatusCode::NOT_FOUND,
        "acting on an incident for a soft-deleted node must return 404"
    );

    // --- Item 18: Per-node probe quota (16 allowed, 17th -> 409 Conflict) ---
    for idx in 0..16 {
        let pr = http
            .post(format!("{base}/v1/monitor/nodes/{node_id}/probes"))
            .bearer_auth(&owner_tok)
            .json(&CreateMonitorProbeRequest {
                name: format!("Probe {idx}"),
                target: format!("https://example.com/p/{idx}"),
                probe_kind: "https".into(),
            })
            .send()
            .await
            .unwrap();
        assert_eq!(pr.status(), StatusCode::OK, "probe {idx} should succeed");
    }
    let probe_over = http
        .post(format!("{base}/v1/monitor/nodes/{node_id}/probes"))
        .bearer_auth(&owner_tok)
        .json(&CreateMonitorProbeRequest {
            name: "Probe 17".into(),
            target: "https://example.com/p/17".into(),
            probe_kind: "https".into(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(probe_over.status(), StatusCode::CONFLICT);

    // --- Item 18: Frozen workspace blocks ingest & admin writes with 403 ---
    sqlx::query(
        "INSERT INTO workspace_quotas (workspace_id, lifecycle_status)
         VALUES ($1, 'read_only_frozen')
         ON CONFLICT (workspace_id) DO UPDATE SET lifecycle_status = 'read_only_frozen'",
    )
    .bind(ws_id)
    .execute(&tdb.pool)
    .await
    .unwrap();

    assert_eq!(
        http.post(format!("{base}/v1/monitor/ingest"))
            .bearer_auth(&agent_tok)
            .json(&sample_ingest(20.0, 20.0, 20.0, Some(10), vec![]))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        http.post(format!("{base}/v1/workspaces/{ws_id}/monitor/nodes"))
            .bearer_auth(&owner_tok)
            .json(&CreateMonitorNodeRequest {
                name: "frozen-node".into(),
                region: "Tokyo".into(),
                group_key: "prod".into(),
                alert_channel_id: None,
            })
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        http.patch(format!("{base}/v1/monitor/nodes/{node_id}"))
            .bearer_auth(&owner_tok)
            .json(&json!({ "name": "blocked-rename" }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        http.post(format!("{base}/v1/monitor/nodes/{node_id}/rotate-token"))
            .bearer_auth(&owner_tok)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    // Round-2 #5: Watchdog (`check_offline_nodes`, `evaluate_ssl_expiry_rules_for_node`,
    // and `unmute_expired_incidents`) MUST skip `read_only_frozen` workspaces!
    let enabled_offline_rules: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM monitor_alert_rules
         WHERE workspace_id = $1 AND metric_kind = 'offline' AND enabled = TRUE",
    )
    .bind(ws_id)
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    assert!(
        enabled_offline_rules >= 1,
        "expected default offline alert rule to be enabled for frozen watchdog regression"
    );

    // Query 1: stale online node in frozen workspace must stay online and create zero offline incidents
    sqlx::query(
        "UPDATE monitor_nodes SET status = 'online', last_seen_at = now() - interval '1 hour' WHERE id = $1",
    )
    .bind(&node_id)
    .execute(&tdb.pool)
    .await
    .unwrap();
    jobs::check_offline_nodes(&h.state).await.unwrap();
    let frozen_status: String =
        sqlx::query_scalar("SELECT status FROM monitor_nodes WHERE id = $1")
            .bind(&node_id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert_eq!(
        frozen_status, "online",
        "check_offline_nodes must NOT mark stale nodes offline in read_only_frozen workspaces"
    );
    let frozen_offline_incidents: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM monitor_incidents i
         JOIN monitor_alert_rules r ON r.id = i.rule_id
         WHERE i.node_id = $1 AND r.metric_kind = 'offline' AND i.status <> 'resolved'",
    )
    .bind(&node_id)
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    assert_eq!(
        frozen_offline_incidents, 0,
        "check_offline_nodes must NOT create offline incidents for read_only_frozen workspaces"
    );

    // Query 2: even an already-offline unmuted node in a frozen workspace must NOT be alerted
    sqlx::query(
        "UPDATE monitor_nodes SET status = 'offline', last_seen_at = now() - interval '1 hour', muted_until = NULL WHERE id = $1",
    )
    .bind(&node_id)
    .execute(&tdb.pool)
    .await
    .unwrap();
    jobs::check_offline_nodes(&h.state).await.unwrap();
    let frozen_offline_incidents_q2: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM monitor_incidents i
         JOIN monitor_alert_rules r ON r.id = i.rule_id
         WHERE i.node_id = $1 AND r.metric_kind = 'offline' AND i.status <> 'resolved'",
    )
    .bind(&node_id)
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    assert_eq!(
        frozen_offline_incidents_q2, 0,
        "check_offline_nodes Query 2 must NOT alert already-offline nodes in read_only_frozen workspaces"
    );

    // `evaluate_ssl_expiry_rules_for_node` must also skip `read_only_frozen` workspaces
    sqlx::query(
        "UPDATE monitor_alert_rules SET enabled = TRUE
         WHERE workspace_id = $1 AND metric_kind = 'ssl_expiry'",
    )
    .bind(ws_id)
    .execute(&tdb.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE monitor_probes SET ssl_days_left = 1 WHERE node_id = $1")
        .bind(&node_id)
        .execute(&tdb.pool)
        .await
        .unwrap();
    jobs::evaluate_ssl_expiry_rules_for_node(&h.state, ws_id, &node_id)
        .await
        .unwrap();
    let frozen_ssl_incidents: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM monitor_incidents i
         JOIN monitor_alert_rules r ON r.id = i.rule_id
         WHERE i.node_id = $1 AND r.metric_kind = 'ssl_expiry' AND i.status <> 'resolved'",
    )
    .bind(&node_id)
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    assert_eq!(
        frozen_ssl_incidents, 0,
        "evaluate_ssl_expiry_rules_for_node must skip read_only_frozen workspaces"
    );
    sqlx::query("UPDATE monitor_probes SET ssl_days_left = NULL WHERE node_id = $1")
        .bind(&node_id)
        .execute(&tdb.pool)
        .await
        .unwrap();

    // `unmute_expired_incidents` (also invoked on GET /monitor/alerts) must skip `read_only_frozen`
    sqlx::query(
        "INSERT INTO monitor_incidents
         (id, workspace_id, node_id, rule_id, dedup_key, severity, status, title, detail, muted_until)
         VALUES ('inc-frozen-muted', $1, $2, $3, 'frozen-mute-test', 'warn', 'muted', 'Frozen muted', 'detail', now() - interval '5 minutes')",
    )
    .bind(ws_id)
    .bind(&node_id)
    .bind(&cpu_rule.id)
    .execute(&tdb.pool)
    .await
    .unwrap();
    let frozen_alerts: MonitorAlertsResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/alerts"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let muted_row = frozen_alerts
        .incidents
        .iter()
        .find(|i| i.id == "inc-frozen-muted")
        .expect("muted incident should remain visible on read-only frozen workspace");
    assert_eq!(
        muted_row.status, "muted",
        "unmute_expired_incidents must NOT mutate incidents in read_only_frozen workspaces"
    );
    sqlx::query("DELETE FROM monitor_incidents WHERE id = 'inc-frozen-muted'")
        .execute(&tdb.pool)
        .await
        .unwrap();

    // Unfreeze, then suspend workspace -> ingest rejected & offline watchdog skips suspended workspace
    sqlx::query("UPDATE workspace_quotas SET lifecycle_status = 'active' WHERE workspace_id = $1")
        .bind(ws_id)
        .execute(&tdb.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE workspaces SET suspended_at = now() WHERE id = $1")
        .bind(ws_id)
        .execute(&tdb.pool)
        .await
        .unwrap();
    assert_eq!(
        http.post(format!("{base}/v1/monitor/ingest"))
            .bearer_auth(&agent_tok)
            .json(&sample_ingest(20.0, 20.0, 20.0, Some(10), vec![]))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    sqlx::query("UPDATE monitor_nodes SET status = 'online', last_seen_at = now() - interval '1 hour' WHERE id = $1")
        .bind(&node_id)
        .execute(&tdb.pool)
        .await
        .unwrap();
    jobs::check_offline_nodes(&h.state).await.unwrap();
    let suspended_status: String =
        sqlx::query_scalar("SELECT status FROM monitor_nodes WHERE id = $1")
            .bind(&node_id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert_eq!(
        suspended_status, "online",
        "check_offline_nodes must skip suspended workspaces"
    );

    // Unsuspend and verify per-node ingest rate limit (30/min -> 429 on burst)
    sqlx::query("UPDATE workspaces SET suspended_at = NULL WHERE id = $1")
        .bind(ws_id)
        .execute(&tdb.pool)
        .await
        .unwrap();
    let mut hit_429 = false;
    for _ in 0..35 {
        let resp = http
            .post(format!("{base}/v1/monitor/ingest"))
            .bearer_auth(&agent_tok)
            .json(&sample_ingest(20.0, 20.0, 20.0, Some(10), vec![]))
            .send()
            .await
            .unwrap();
        if resp.status() == StatusCode::TOO_MANY_REQUESTS {
            hit_429 = true;
            break;
        }
        assert_eq!(resp.status(), StatusCode::OK);
    }
    assert!(
        hit_429,
        "per-node ingest rate limit must return 429 on excessive bursts"
    );

    let _ = h.shutdown_tx.send(true);
    h.server_handle.abort();
}

#[tokio::test]
async fn beacon_audit_fixes_probe_down_ssl_flap_df_timeout_rule_lifecycle_and_threshold_bounds() {
    let tdb = TestDb::new().await;
    let h = spawn_beacon_server(tdb.pool.clone()).await;
    let http = reqwest::Client::new();
    let base = &h.base_url;

    let owner = register_user(&http, &tdb.pool, base, "owner-audit@acme.dev", "Owner").await;
    let owner_tok = owner["token"].as_str().unwrap().to_string();
    let ws_id = Uuid::parse_str(owner["workspaces"][0]["id"].as_str().unwrap()).unwrap();

    let ops_ch: Value = http
        .post(format!("{base}/v1/workspaces/{ws_id}/channels"))
        .bearer_auth(&owner_tok)
        .json(&json!({ "name": "beacon-audit-ops", "kind": "public" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ops_ch_id = Uuid::parse_str(ops_ch["id"].as_str().unwrap()).unwrap();

    let created: CreateMonitorNodeResponse = http
        .post(format!("{base}/v1/workspaces/{ws_id}/monitor/nodes"))
        .bearer_auth(&owner_tok)
        .json(&CreateMonitorNodeRequest {
            name: "prod-audit-01".into(),
            region: "Tokyo".into(),
            group_key: "prod".into(),
            alert_channel_id: Some(ops_ch_id),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let node_id = created.node.id.clone();

    // 1. Threshold validation rejects > 100% on percentage rules and supports <= 5.0% hysteresis
    let over_100 = http
        .post(format!("{base}/v1/workspaces/{ws_id}/monitor/rules"))
        .bearer_auth(&owner_tok)
        .json(&CreateMonitorAlertRuleRequest {
            name: "Invalid 150% CPU".into(),
            metric_kind: "cpu".into(),
            threshold: 150.0,
            duration_secs: 0,
            severity: "warn".into(),
            channel_id: None,
            enabled: Some(true),
            cooldown_secs: Some(0),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(over_100.status(), StatusCode::BAD_REQUEST);

    let low_cpu_rule: MonitorAlertRuleDto = http
        .post(format!("{base}/v1/workspaces/{ws_id}/monitor/rules"))
        .bearer_auth(&owner_tok)
        .json(&CreateMonitorAlertRuleRequest {
            name: "Low Threshold CPU 4%".into(),
            metric_kind: "cpu".into(),
            threshold: 4.0,
            duration_secs: 0,
            severity: "info".into(),
            channel_id: Some(ops_ch_id),
            enabled: Some(true),
            cooldown_secs: Some(0),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // Trigger low-threshold info rule + disk 90% alert
    let now = Utc::now();
    for secs_ago in [70, 50, 30, 10] {
        sqlx::query(
            "INSERT INTO monitor_samples
             (node_id, workspace_id, granularity, recorded_at, cpu_pct, load_1, ram_pct, swap_pct,
              disk_pct, net_in_mbps, net_out_mbps, disk_read_mbps, disk_write_mbps)
             VALUES ($1, $2, 'raw', $3, 10.0, 1.0, 30.0, 0.0, 90.0, 10.0, 10.0, 1.0, 1.0)",
        )
        .bind(&node_id)
        .bind(ws_id)
        .bind(now - Duration::seconds(secs_ago))
        .execute(&tdb.pool)
        .await
        .unwrap();
    }
    let _ = http
        .post(format!("{base}/v1/monitor/ingest"))
        .bearer_auth(&created.agent_token)
        .json(&sample_ingest(10.0, 30.0, 90.0, Some(10), vec![]))
        .send()
        .await
        .unwrap();

    let alerts_after_breach: MonitorAlertsResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/alerts"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        alerts_after_breach
            .incidents
            .iter()
            .any(|i| i.rule_id.as_deref() == Some(low_cpu_rule.id.as_str()) && i.severity == "info"),
        "info-severity low-threshold CPU rule must fire"
    );
    assert!(
        alerts_after_breach
            .incidents
            .iter()
            .any(|i| i.title.contains("Disk")),
        "disk 90% alert must fire"
    );

    // 2. Simulate `df -kP` timeout (disk_total_gb = Some(0.0), disk_pct = 0.0, partitions = [])
    //    AND CPU dropping to 1.0% (< 4.0 * 0.8 = 3.2%):
    //    - Low-threshold CPU incident MUST auto-resolve!
    //    - Disk incident MUST NOT falsely auto-resolve, and disk_total_gb MUST remain 1000 GB!
    let mut df_timeout_payload = sample_ingest(1.0, 30.0, 0.0, Some(10), vec![]);
    df_timeout_payload.disk_total_gb = Some(0.0);
    df_timeout_payload.disk_used_gb = 0.0;
    df_timeout_payload.partitions.clear();
    let _ = http
        .post(format!("{base}/v1/monitor/ingest"))
        .bearer_auth(&created.agent_token)
        .json(&df_timeout_payload)
        .send()
        .await
        .unwrap();

    let alerts_after_df_timeout: MonitorAlertsResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/alerts"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        !alerts_after_df_timeout
            .incidents
            .iter()
            .any(|i| i.rule_id.as_deref() == Some(low_cpu_rule.id.as_str())),
        "threshold <= 5.0 rule must auto-resolve when metric drops below 80% of threshold"
    );
    assert!(
        alerts_after_df_timeout
            .incidents
            .iter()
            .any(|i| i.title.contains("Disk")),
        "df timeout reporting 0% with empty partitions must NOT falsely resolve active disk alert"
    );
    let ov_after_df_timeout: MonitorFleetOverviewResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/overview"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ov_after_df_timeout.nodes[0].disk_total_gb, 1000.0);
    assert_eq!(ov_after_df_timeout.nodes[0].disk_pct, 90.0);

    // 3. Disabling the disk rule auto-resolves its active incident (no deadlocked alerts)
    let disk_rule_id = alerts_after_df_timeout
        .rules
        .iter()
        .find(|r| r.metric_kind == "disk")
        .unwrap()
        .id
        .clone();
    let disable_resp = http
        .patch(format!("{base}/v1/monitor/rules/{disk_rule_id}"))
        .bearer_auth(&owner_tok)
        .json(&UpdateMonitorAlertRuleRequest {
            name: None,
            threshold: None,
            duration_secs: None,
            severity: None,
            channel_id: None,
            enabled: Some(false),
            cooldown_secs: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(disable_resp.status(), StatusCode::OK);

    let alerts_after_disable: MonitorAlertsResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/alerts"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        !alerts_after_disable
            .incidents
            .iter()
            .any(|i| i.rule_id.as_deref() == Some(disk_rule_id.as_str())),
        "disabling an alert rule must auto-resolve its active incident"
    );

    // 4. Probe outage triggers `probe_down` alert + marks node `warn`; SSL expiry survives
    //    transient probe timeout without false resolve; deleting broken probe resolves incident!
    sqlx::query("UPDATE monitor_alert_rules SET enabled = TRUE WHERE workspace_id = $1 AND metric_kind = 'ssl_expiry'")
        .bind(ws_id)
        .execute(&tdb.pool)
        .await
        .unwrap();
    // Keep CPU below `low_cpu_rule` (4%) so Step 4 only evaluates probe_down + ssl_expiry incidents.
    let _ = http
        .post(format!("{base}/v1/monitor/ingest"))
        .bearer_auth(&created.agent_token)
        .json(&sample_ingest(2.0, 25.0, 30.0, Some(10), vec![]))
        .send()
        .await
        .unwrap();

    // Closed TCP port probe -> `run_probes_once` marks it `down` -> fires `probe_down` incident + node `warn`
    let closed_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed_port = closed_listener.local_addr().unwrap().port();
    drop(closed_listener);

    let tcp_probe: MonitorProbeDto = http
        .post(format!("{base}/v1/monitor/nodes/{node_id}/probes"))
        .bearer_auth(&owner_tok)
        .json(&CreateMonitorProbeRequest {
            name: "Dead Service Port".into(),
            target: format!("127.0.0.1:{closed_port}"),
            probe_kind: "tcp".into(),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // HTTPS probe with ssl_days_left = 5 that then hits a transient network timeout
    let https_probe: MonitorProbeDto = http
        .post(format!("{base}/v1/monitor/nodes/{node_id}/probes"))
        .bearer_auth(&owner_tok)
        .json(&CreateMonitorProbeRequest {
            name: "Expiring HTTPS".into(),
            target: format!("https://127.0.0.1:{closed_port}/healthz"),
            probe_kind: "https".into(),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    sqlx::query("UPDATE monitor_probes SET ssl_days_left = 5 WHERE id = $1")
        .bind(&https_probe.id)
        .execute(&tdb.pool)
        .await
        .unwrap();
    jobs::evaluate_probe_rules_for_node(&h.state, ws_id, &node_id)
        .await
        .unwrap();

    // Now run live probes: both probes fail to connect (`outcome.ssl_days_left == None`).
    // `https_probe` MUST preserve `ssl_days_left = 5` and keep SSL incident open, while `probe_down` fires!
    jobs::run_probes_once(&h.state).await.unwrap();

    let ov_probe_down: MonitorFleetOverviewResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/overview"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        ov_probe_down.nodes[0].status, "warn",
        "node with a down probe must surface warn status even when CPU/RAM/Disk are low"
    );

    let alerts_probe_down: MonitorAlertsResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/alerts"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        alerts_probe_down
            .incidents
            .iter()
            .any(|i| i.title.contains("probe")),
        "probe_down rule must trigger when active probe fails: {:?}",
        alerts_probe_down.incidents
    );
    assert!(
        alerts_probe_down
            .incidents
            .iter()
            .any(|i| i.title.contains("SSL")),
        "transient probe connection failure must NOT falsely resolve active SSL expiry incident"
    );

    // Delete both failing probes -> both probe_down and ssl_expiry incidents auto-resolve!
    for pid in [&tcp_probe.id, &https_probe.id] {
        let del_p = http
            .delete(format!("{base}/v1/monitor/probes/{pid}"))
            .bearer_auth(&owner_tok)
            .send()
            .await
            .unwrap();
        assert_eq!(del_p.status(), StatusCode::NO_CONTENT);
    }
    let alerts_after_probe_del: MonitorAlertsResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/alerts"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        alerts_after_probe_del.incidents.is_empty(),
        "deleting failing probes must auto-resolve associated probe/SSL incidents: {:?}",
        alerts_after_probe_del.incidents
    );

    // 5. Pre-0088 workspace backfill: simulate a workspace seeded before `probe_down` existed
    //    (`probe_down_rule_seeded_at IS NULL` + 6 original rules). Next `GET /alerts` backfills
    //    `Endpoint Probe Down` once, and deleting it afterward never resurrects it!
    let probe_down_rule_id = format!("mrule-def-{}-probe_down", ws_id.simple());
    sqlx::query("DELETE FROM monitor_alert_rules WHERE id = $1")
        .bind(&probe_down_rule_id)
        .execute(&tdb.pool)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE monitor_workspace_state SET probe_down_rule_seeded_at = NULL WHERE workspace_id = $1",
    )
    .bind(ws_id)
    .execute(&tdb.pool)
    .await
    .unwrap();

    let backfilled_alerts: MonitorAlertsResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/alerts"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        backfilled_alerts
            .rules
            .iter()
            .any(|r| r.id == probe_down_rule_id && r.metric_kind == "probe_down"),
        "pre-0088 workspace must get one-time backfill of default probe_down rule"
    );

    let del_backfilled = http
        .delete(format!("{base}/v1/monitor/rules/{probe_down_rule_id}"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(del_backfilled.status(), StatusCode::NO_CONTENT);

    let after_del_backfilled: MonitorAlertsResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/monitor/alerts"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        !after_del_backfilled
            .rules
            .iter()
            .any(|r| r.metric_kind == "probe_down"),
        "deleting backfilled probe_down rule must never resurrect it on subsequent GETs"
    );

    let _ = h.shutdown_tx.send(true);
    h.server_handle.abort();
}
