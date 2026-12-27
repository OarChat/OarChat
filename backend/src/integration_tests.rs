use crate::db;
use crate::drafts;
use crate::error::ApiError;
use crate::files;
use crate::invites;
use crate::messages;
use crate::storage::{LocalStorage, Storage};
use chrono::{Duration, Utc};
use serde_json::json;
use sqlx::{PgPool, Row};
use tokio::task::JoinSet;
use uuid::Uuid;

struct Fixture {
    user1: Uuid,
    user2: Uuid,
    workspace: Uuid,
    channel: Uuid,
}

fn ws_bearer_req(
    addr: std::net::SocketAddr,
    token: &str,
) -> tokio_tungstenite::tungstenite::http::Request<()> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
    let mut req = format!("ws://{addr}/v1/ws")
        .into_client_request()
        .expect("valid ws url");
    req.headers_mut().insert(
        "authorization",
        format!("Bearer {token}").parse().expect("valid bearer"),
    );
    req
}

/// Waits until PostgreSQL's cluster-wide `pg_snapshot_xmin(pg_current_snapshot())`
/// advances strictly past `target_xid`. Required in parallel integration suites where
/// sibling `TestDb` databases share the same PostgreSQL cluster and may momentarily
/// hold open transactions with smaller xids that pin cluster-wide `xmin`.
async fn wait_for_siem_xmin_past(pool: &PgPool, target_xid: i64) {
    if target_xid <= 0 {
        return;
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        let xmin: i64 =
            sqlx::query_scalar("SELECT pg_snapshot_xmin(pg_current_snapshot())::text::bigint")
                .fetch_one(pool)
                .await
                .unwrap();
        if xmin > target_xid {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for pg_snapshot_xmin ({xmin}) > target_xid ({target_xid})"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

async fn seed_unverified_user_session(
    state: &crate::state::AppState,
    email: &str,
    password: &str,
    display_name: &str,
    invite_code: Option<&str>,
) -> (Uuid, String, Vec<crate::models::WorkspaceDto>) {
    let snap = state.runtime.load();
    let hash = crate::auth::hash_password(password).unwrap();
    let (user, workspaces) = if let Some(code) = invite_code {
        let mut tx = state.db.begin().await.unwrap();
        let user = db::insert_user_in_tx(&mut tx, email, &hash, display_name, false)
            .await
            .unwrap();
        let outcome =
            invites::accept_or_defer_in_tx_with_plans(&mut tx, code, user.id, &snap.plans)
                .await
                .unwrap();
        tx.commit().await.unwrap();
        let ws = match outcome {
            invites::InviteAcceptOutcome::Accepted(ws, _) => vec![ws],
            _ => Vec::new(),
        };
        (user, ws)
    } else {
        db::register_user_with_hashed_password_and_policy(
            &state.db,
            email,
            &hash,
            display_name,
            snap.auth.require_verify_for_create_ws,
            &snap.auth.default_channel_name,
        )
        .await
        .unwrap()
    };
    let meta = crate::auth::SessionMetadata {
        device_name: "Test".into(),
        platform: "test".into(),
        user_agent: "oarchat-test".into(),
        ip: Some("127.0.0.1".into()),
    };
    let issued = crate::auth::create_session_for_state(state, user.id, 0, &meta)
        .await
        .unwrap();
    (user.id, issued.token, workspaces)
}

async fn setup(pool: &PgPool, user2_is_channel_member: bool) -> Fixture {
    let user1 = Uuid::new_v4();
    let user2 = Uuid::new_v4();
    let workspace = Uuid::new_v4();
    let channel = Uuid::new_v4();

    for (id, name) in [(user1, "Alice"), (user2, "Bob")] {
        sqlx::query(
            "INSERT INTO users (id, email, display_name, password_hash)
             VALUES ($1, $2, $3, 'test-only')",
        )
        .bind(id)
        .bind(format!("{id}@test.local"))
        .bind(name)
        .execute(pool)
        .await
        .unwrap();
    }

    sqlx::query(
        "INSERT INTO workspaces (id, name, slug, created_by)
         VALUES ($1, 'Test Workspace', $2, $3)",
    )
    .bind(workspace)
    .bind(format!("test-{}", &workspace.simple().to_string()[..8]))
    .bind(user1)
    .execute(pool)
    .await
    .unwrap();

    for (user, role) in [(user1, "owner"), (user2, "member")] {
        sqlx::query(
            "INSERT INTO memberships (workspace_id, user_id, role)
             VALUES ($1, $2, $3)",
        )
        .bind(workspace)
        .bind(user)
        .bind(role)
        .execute(pool)
        .await
        .unwrap();
    }

    sqlx::query(
        "INSERT INTO channels (id, workspace_id, name, topic, kind, created_by)
         VALUES ($1, $2, 'general', 'test channel', 'public', $3)",
    )
    .bind(channel)
    .bind(workspace)
    .bind(user1)
    .execute(pool)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO channel_members (channel_id, user_id)
         VALUES ($1, $2)",
    )
    .bind(channel)
    .bind(user1)
    .execute(pool)
    .await
    .unwrap();

    if user2_is_channel_member {
        sqlx::query(
            "INSERT INTO channel_members (channel_id, user_id)
             VALUES ($1, $2)",
        )
        .bind(channel)
        .bind(user2)
        .execute(pool)
        .await
        .unwrap();
    }

    Fixture {
        user1,
        user2,
        workspace,
        channel,
    }
}

async fn last_seq(pool: &PgPool, channel: Uuid) -> i64 {
    let (seq,): (i64,) = sqlx::query_as("SELECT last_seq FROM channels WHERE id = $1")
        .bind(channel)
        .fetch_one(pool)
        .await
        .unwrap();
    seq
}

#[tokio::test]
async fn postgres_session_revocation_survives_a_new_app_state() {
    use crate::auth::{issue_token, require_user, require_ws_user, revoke_token};
    use axum::http::{HeaderMap, header::AUTHORIZATION};

    let test_db = crate::test_db::TestDb::new().await;
    let fx = setup(&test_db.pool, true).await;
    let dir = tempfile::tempdir().unwrap();
    let secret = "integration-test-jwt-secret-32chars!!";
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let fresh_state = || {
        let (hub, _) = tokio::sync::broadcast::channel(16);
        crate::state::AppState::with_optional_redis(
            test_db.pool.clone(),
            None,
            secret.to_owned(),
            hub,
            std::sync::Arc::new(LocalStorage::new(dir.path().to_path_buf())),
            "http://127.0.0.1:8091".to_owned(),
            false,
            crate::oauth::OAuthConfig::default(),
            shutdown_rx.clone(),
        )
    };

    let token = issue_token(secret, fx.user1, 0).unwrap();
    let other_device = issue_token(secret, fx.user1, 0).unwrap();
    assert_ne!(token, other_device);
    let mut headers = HeaderMap::new();
    headers.insert(AUTHORIZATION, format!("Bearer {token}").parse().unwrap());
    let original = fresh_state();
    assert_eq!(require_user(&headers, &original).await.unwrap(), fx.user1);
    revoke_token(&original, &token).await.unwrap().unwrap();
    drop(original);

    let restarted = fresh_state();
    assert!(matches!(
        require_user(&headers, &restarted).await,
        Err(ApiError::Unauthorized)
    ));
    assert!(matches!(
        require_ws_user(&token, &restarted).await,
        Err(ApiError::Unauthorized)
    ));
    assert_eq!(
        require_ws_user(&other_device, &restarted).await.unwrap(),
        (fx.user1, 0)
    );
}

#[tokio::test]
async fn identical_client_msg_id_is_idempotent() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, false).await;
    let client_id = Uuid::new_v4();
    let body = json!({ "text": "only once" });

    let (first, created_first) =
        messages::create_message(&pool, fx.channel, fx.user1, client_id, body.clone(), None)
            .await
            .unwrap();
    let (second, created_second) =
        messages::create_message(&pool, fx.channel, fx.user1, client_id, body, None)
            .await
            .unwrap();

    assert!(created_first);
    assert!(!created_second);
    assert_eq!(first.id, second.id);
    assert_eq!(first.seq, 1);
    assert_eq!(last_seq(&pool, fx.channel).await, 1);
}

#[tokio::test]
async fn concurrent_sends_produce_a_gapless_sequence() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, false).await;
    let mut tasks = JoinSet::new();

    for index in 0..20 {
        let pool = pool.clone();
        tasks.spawn(async move {
            let (message, _) = messages::create_message(
                &pool,
                fx.channel,
                fx.user1,
                Uuid::new_v4(),
                json!({ "text": format!("message {index}") }),
                None,
            )
            .await
            .unwrap();
            message.seq
        });
    }

    let mut seqs = Vec::new();
    while let Some(result) = tasks.join_next().await {
        seqs.push(result.unwrap());
    }
    seqs.sort_unstable();

    assert_eq!(seqs, (1..=20).collect::<Vec<_>>());
    assert_eq!(last_seq(&pool, fx.channel).await, 20);
}

#[tokio::test]
async fn stale_channel_event_seq_does_not_block_sends() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, false).await;
    // Simulate a deleted test message whose event row survived: the event log
    // owns seq 1 while the message table is empty and last_seq is 0.
    sqlx::query(
        "INSERT INTO channel_events (channel_id, seq, event_type, payload)
         VALUES ($1, 1, 'message.created', $2)",
    )
    .bind(fx.channel)
    .bind(json!({
        "message_id": Uuid::new_v4(),
        "sender_id": fx.user1,
        "body": { "text": "deleted test message" },
    }))
    .execute(&pool)
    .await
    .unwrap();

    let (message, created) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "send must survive the stale event" }),
        None,
    )
    .await
    .unwrap();

    assert!(created);
    assert_eq!(message.seq, 2);
    assert_eq!(last_seq(&pool, fx.channel).await, 2);
}

#[tokio::test]
async fn non_members_cannot_read_send_react_or_reply() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, false).await;
    let (message, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "private" }),
        None,
    )
    .await
    .unwrap();

    let read = messages::list_messages(&pool, fx.channel, fx.user2, None, None, 50).await;
    assert!(matches!(read, Err(ApiError::NotChannelMember)));

    let send = messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "nope" }),
        None,
    )
    .await;
    assert!(matches!(send, Err(ApiError::NotChannelMember)));

    let reaction = messages::toggle_reaction(&pool, message.id, fx.user2, "👍").await;
    assert!(matches!(reaction, Err(ApiError::NotFound)));

    let reply = messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "nope" }),
        Some(message.id),
    )
    .await;
    assert!(matches!(reply, Err(ApiError::NotChannelMember)));
}

#[tokio::test]
async fn threads_are_one_level_deep() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let (parent, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "parent" }),
        None,
    )
    .await
    .unwrap();
    let (reply, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "reply" }),
        Some(parent.id),
    )
    .await
    .unwrap();

    let nested = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "nested" }),
        Some(reply.id),
    )
    .await;
    assert!(matches!(nested, Err(ApiError::BadRequest { .. })));
}

#[tokio::test]
async fn cannot_edit_or_delete_someone_elses_message() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let (message, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "mine" }),
        None,
    )
    .await
    .unwrap();

    let edit =
        messages::edit_message(&pool, message.id, fx.user2, json!({ "text": "hijack" })).await;
    assert!(matches!(edit, Err(ApiError::Forbidden)));
    let delete = messages::delete_message(&pool, message.id, fx.user2).await;
    assert!(matches!(delete, Err(ApiError::Forbidden)));
}

#[tokio::test]
async fn deleted_messages_cannot_be_edited_or_reacted_to() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, false).await;
    let (message, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "temporary" }),
        None,
    )
    .await
    .unwrap();
    messages::delete_message(&pool, message.id, fx.user1)
        .await
        .unwrap();

    let edit =
        messages::edit_message(&pool, message.id, fx.user1, json!({ "text": "edited" })).await;
    assert!(matches!(edit, Err(ApiError::NotFound)));
    let reaction = messages::toggle_reaction(&pool, message.id, fx.user1, "👍").await;
    assert!(matches!(reaction, Err(ApiError::NotFound)));
}

#[tokio::test]
async fn unread_count_tracks_other_peoples_messages() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    for text in ["one", "two", "three"] {
        messages::create_message(
            &pool,
            fx.channel,
            fx.user2,
            Uuid::new_v4(),
            json!({ "text": text }),
            None,
        )
        .await
        .unwrap();
    }

    let channels = db::channels_for_user(&pool, fx.workspace, fx.user1)
        .await
        .unwrap();
    let channel = channels.iter().find(|item| item.id == fx.channel).unwrap();
    assert_eq!(channel.unread_count, 3);

    db::mark_read(&pool, fx.channel, fx.user1, 2).await.unwrap();
    let channels = db::channels_for_user(&pool, fx.workspace, fx.user1)
        .await
        .unwrap();
    let channel = channels.iter().find(|item| item.id == fx.channel).unwrap();
    assert_eq!(channel.last_read_seq, 2);
    assert_eq!(channel.unread_count, 1);
}

#[tokio::test]
async fn revoked_member_loses_rest_access() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let (message, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "still here" }),
        None,
    )
    .await
    .unwrap();
    assert!(
        messages::list_messages(&pool, fx.channel, fx.user2, None, None, 50)
            .await
            .is_ok()
    );

    let unauthorized = db::remove_channel_member(&pool, fx.channel, fx.user1, fx.user2).await;
    assert!(matches!(unauthorized, Err(ApiError::Forbidden)));

    db::remove_channel_member(&pool, fx.channel, fx.user2, fx.user1)
        .await
        .unwrap();

    let read = messages::list_messages(&pool, fx.channel, fx.user2, None, None, 50).await;
    assert!(matches!(read, Err(ApiError::NotChannelMember)));
    let edit = messages::edit_message(&pool, message.id, fx.user2, json!({ "text": "no" })).await;
    assert!(matches!(edit, Err(ApiError::NotFound)));
}

#[tokio::test]
async fn channel_members_can_be_added_idempotently_and_listed() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, false).await;

    let unauthorized = db::add_channel_member(&pool, fx.channel, fx.user2, fx.user2).await;
    assert!(matches!(unauthorized, Err(ApiError::Forbidden)));

    let added = db::add_channel_member(&pool, fx.channel, fx.user2, fx.user1)
        .await
        .unwrap();
    assert!(added);
    let added_again = db::add_channel_member(&pool, fx.channel, fx.user2, fx.user1)
        .await
        .unwrap();
    assert!(!added_again);

    let members = db::channel_members_info(&pool, fx.channel, fx.user1)
        .await
        .unwrap();
    assert_eq!(members.len(), 2);
    assert!(
        members
            .iter()
            .any(|(id, _, role, _, _, _, _)| *id == fx.user2 && role == "member")
    );
}

#[tokio::test]
async fn workspace_members_can_create_public_and_private_channels() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, false).await;
    let private = db::create_channel(
        &pool,
        fx.workspace,
        fx.user2,
        "secret-room",
        "only invited",
        "private",
    )
    .await
    .unwrap();
    assert_eq!(private.kind, "private");
    assert_eq!(private.name, "secret-room");

    let members = db::channel_members_info(&pool, private.id, fx.user2)
        .await
        .unwrap();
    assert_eq!(members.len(), 1);
    assert_eq!(members[0].0, fx.user2);

    let duplicate =
        db::create_channel(&pool, fx.workspace, fx.user2, "secret-room", "", "private").await;
    assert!(matches!(duplicate, Err(ApiError::Conflict { .. })));

    let outsider = Uuid::new_v4();
    let forbidden =
        db::create_channel(&pool, fx.workspace, outsider, "not-allowed", "", "public").await;
    assert!(matches!(forbidden, Err(ApiError::Forbidden)));
}

#[tokio::test]
async fn only_channel_members_can_list_members() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, false).await;
    let denied = db::channel_members_info(&pool, fx.channel, fx.user2).await;
    assert!(matches!(denied, Err(ApiError::NotChannelMember)));
}

#[tokio::test]
async fn mentions_are_parsed_and_scoped_to_the_authenticated_user() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let (message, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "@Bob please review this @Ghost and @Bobby" }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(message.mentions, vec![fx.user2]);

    let count: (i64,) = sqlx::query_as("SELECT count(*) FROM mentions WHERE message_id = $1")
        .bind(message.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count.0, 1);

    let bob_mentions = messages::list_mentions(&pool, fx.user2, false)
        .await
        .unwrap();
    assert_eq!(bob_mentions.len(), 1);
    assert_eq!(bob_mentions[0].channel_name, "general");
    assert!(bob_mentions[0].unread);

    let not_mentioned = messages::list_mentions(&pool, fx.user1, false)
        .await
        .unwrap();
    assert!(not_mentioned.is_empty());

    db::mark_read(&pool, fx.channel, fx.user2, 1).await.unwrap();
    let unread = messages::list_mentions(&pool, fx.user2, true)
        .await
        .unwrap();
    assert!(unread.is_empty());
}

#[tokio::test]
async fn mentioning_yourself_creates_a_mention() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let (message, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "note to @Alice" }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(message.mentions, vec![fx.user1]);
    let mentions = messages::list_mentions(&pool, fx.user1, false)
        .await
        .unwrap();
    assert_eq!(mentions.len(), 1);
    assert_eq!(mentions[0].message.id, message.id);
}

#[tokio::test]
async fn later_items_are_private_and_removable() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let (message, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "read this later" }),
        None,
    )
    .await
    .unwrap();

    messages::save_later(&pool, message.id, fx.user1)
        .await
        .unwrap();
    messages::save_later(&pool, message.id, fx.user1)
        .await
        .unwrap();

    let saved = messages::list_later(&pool, fx.user1).await.unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].message.id, message.id);
    assert_eq!(saved[0].channel_name, "general");
    assert!(
        messages::list_later(&pool, fx.user2)
            .await
            .unwrap()
            .is_empty()
    );

    messages::remove_later(&pool, message.id, fx.user1)
        .await
        .unwrap();
    assert!(
        messages::list_later(&pool, fx.user1)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn non_members_cannot_save_later_and_deleted_messages_disappear() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, false).await;
    let (message, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "members only" }),
        None,
    )
    .await
    .unwrap();

    let forbidden = messages::save_later(&pool, message.id, fx.user2).await;
    assert!(matches!(forbidden, Err(ApiError::NotFound)));

    messages::save_later(&pool, message.id, fx.user1)
        .await
        .unwrap();
    messages::delete_message(&pool, message.id, fx.user1)
        .await
        .unwrap();
    assert!(
        messages::list_later(&pool, fx.user1)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn attachments_must_be_uploaded_and_in_the_channel_workspace() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let file_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO files
         (id, workspace_id, uploader_id, object_key, name, mime, size, checksum, uploaded_at)
         VALUES ($1, $2, $3, $4, 'design.png', 'image/png', 12, 'abc', now())",
    )
    .bind(file_id)
    .bind(fx.workspace)
    .bind(fx.user1)
    .bind(file_id.to_string())
    .execute(&pool)
    .await
    .unwrap();

    let (message, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": "see attached",
            "attachments": [{
                "file_id": file_id,
                "name": "design.png",
                "mime": "image/png",
                "size": 12
            }]
        }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        message.body["attachments"][0]["file_id"],
        file_id.to_string()
    );

    let other_workspace = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO workspaces (id, name, slug, created_by)
         VALUES ($1, 'Other', $2, $3)",
    )
    .bind(other_workspace)
    .bind(format!(
        "other-{}",
        &other_workspace.simple().to_string()[..8]
    ))
    .bind(fx.user1)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO memberships (workspace_id, user_id, role)
         VALUES ($1, $2, 'member')",
    )
    .bind(other_workspace)
    .bind(fx.user1)
    .execute(&pool)
    .await
    .unwrap();
    let foreign_file = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO files
         (id, workspace_id, uploader_id, object_key, name, mime, size, checksum, uploaded_at)
         VALUES ($1, $2, $3, $4, 'other.txt', 'text/plain', 5, 'abc', now())",
    )
    .bind(foreign_file)
    .bind(other_workspace)
    .bind(fx.user1)
    .bind(foreign_file.to_string())
    .execute(&pool)
    .await
    .unwrap();

    let cross_workspace = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": "",
            "attachments": [{
                "file_id": foreign_file,
                "name": "other.txt",
                "mime": "text/plain",
                "size": 5
            }]
        }),
        None,
    )
    .await;
    assert!(matches!(cross_workspace, Err(ApiError::BadRequest { .. })));

    let pending_file = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO files
         (id, workspace_id, uploader_id, object_key, name, mime, size, checksum)
         VALUES ($1, $2, $3, $4, 'pending.txt', 'text/plain', 5, '')",
    )
    .bind(pending_file)
    .bind(fx.workspace)
    .bind(fx.user1)
    .bind(pending_file.to_string())
    .execute(&pool)
    .await
    .unwrap();
    let not_uploaded = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": "",
            "attachments": [{
                "file_id": pending_file,
                "name": "pending.txt",
                "mime": "text/plain",
                "size": 5
            }]
        }),
        None,
    )
    .await;
    assert!(matches!(not_uploaded, Err(ApiError::BadRequest { .. })));
}

#[tokio::test]
async fn file_access_follows_attachment_channel_membership() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let file_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO files
         (id, workspace_id, uploader_id, object_key, name, mime, size, checksum, uploaded_at)
         VALUES ($1, $2, $3, $4, 'doc.pdf', 'application/pdf', 10, 'abc', now())",
    )
    .bind(file_id)
    .bind(fx.workspace)
    .bind(fx.user1)
    .bind(file_id.to_string())
    .execute(&pool)
    .await
    .unwrap();

    // Unattached uploads are only visible to their uploader.
    assert!(
        files::file_for_download(&pool, file_id, fx.user1)
            .await
            .is_ok()
    );
    assert!(matches!(
        files::file_for_download(&pool, file_id, fx.user2).await,
        Err(ApiError::Forbidden)
    ));
    let not_uploader = files::claim_upload(&pool, file_id, fx.user2).await;
    assert!(matches!(not_uploader, Err(ApiError::Forbidden)));

    messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": "see attached",
            "attachments": [{
                "file_id": file_id,
                "name": "doc.pdf",
                "mime": "application/pdf",
                "size": 10
            }]
        }),
        None,
    )
    .await
    .unwrap();
    assert!(
        files::file_for_download(&pool, file_id, fx.user2)
            .await
            .is_ok()
    );

    sqlx::query("DELETE FROM channel_members WHERE channel_id = $1 AND user_id = $2")
        .bind(fx.channel)
        .bind(fx.user2)
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        files::file_for_download(&pool, file_id, fx.user2).await,
        Err(ApiError::Forbidden)
    ));

    let outsider = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, email, display_name, password_hash)
         VALUES ($1, $2, 'Outsider', 'test-only')",
    )
    .bind(outsider)
    .bind(format!("{outsider}@test.local"))
    .execute(&pool)
    .await
    .unwrap();
    let denied = files::file_for_download(&pool, file_id, outsider).await;
    assert!(matches!(denied, Err(ApiError::Forbidden)));
}

#[tokio::test]
async fn search_returns_rank_total_and_supports_pagination() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    for (sender, text) in [
        (fx.user1, "设计规范 v1.2 对齐"),
        (fx.user2, "设计 token 需要再检查"),
        (fx.user1, "前端性能优化"),
    ] {
        messages::create_message(
            &pool,
            fx.channel,
            sender,
            Uuid::new_v4(),
            json!({ "text": text }),
            None,
        )
        .await
        .unwrap();
    }

    let first = messages::search_messages(&pool, fx.user1, Some(fx.workspace), None, "设计", 10, 0)
        .await
        .unwrap();
    assert_eq!(first.total, 2);
    assert_eq!(first.messages.len(), 2);
    assert!(first.messages.iter().all(|message| message.rank.is_some()));
    assert!(
        first
            .messages
            .iter()
            .all(|message| message.body["text"].as_str().unwrap().contains("设计"))
    );

    let page = messages::search_messages(
        &pool,
        fx.user1,
        Some(fx.workspace),
        Some(fx.channel),
        "设计",
        1,
        1,
    )
    .await
    .unwrap();
    assert_eq!(page.total, 2);
    assert_eq!(page.messages.len(), 1);

    let other_channel = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO channels (id, workspace_id, name, topic, kind, created_by)
         VALUES ($1, $2, 'other', '', 'public', $3)",
    )
    .bind(other_channel)
    .bind(fx.workspace)
    .bind(fx.user1)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2)")
        .bind(other_channel)
        .bind(fx.user1)
        .execute(&pool)
        .await
        .unwrap();
    messages::create_message(
        &pool,
        other_channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "设计 其他频道" }),
        None,
    )
    .await
    .unwrap();

    let filtered = messages::search_messages(
        &pool,
        fx.user1,
        Some(fx.workspace),
        Some(fx.channel),
        "设计",
        10,
        0,
    )
    .await
    .unwrap();
    assert_eq!(filtered.total, 2);
    assert!(
        filtered
            .messages
            .iter()
            .all(|message| message.channel_id == fx.channel)
    );

    // Filter-only browse (empty query) with sender_id / channel_id works and respects channel ACLs.
    let empty_unfiltered = messages::search_messages_filtered(
        &pool,
        fx.user1,
        Some(fx.workspace),
        None,
        None,
        "   ",
        10,
        0,
    )
    .await
    .unwrap();
    assert_eq!(empty_unfiltered.total, 0);
    assert!(empty_unfiltered.messages.is_empty());

    let user1_in_primary = messages::search_messages_filtered(
        &pool,
        fx.user1,
        Some(fx.workspace),
        Some(fx.channel),
        Some(fx.user1),
        "",
        10,
        0,
    )
    .await
    .unwrap();
    assert_eq!(user1_in_primary.total, 2);
    assert!(
        user1_in_primary
            .messages
            .iter()
            .all(|m| m.channel_id == fx.channel && m.sender_id == fx.user1)
    );

    let channel_only = messages::search_messages_filtered(
        &pool,
        fx.user1,
        Some(fx.workspace),
        Some(fx.channel),
        None,
        "",
        10,
        0,
    )
    .await
    .unwrap();
    assert_eq!(channel_only.total, 3);
    assert!(
        channel_only
            .messages
            .iter()
            .all(|m| m.channel_id == fx.channel)
    );

    let user1_across_ws = messages::search_messages_filtered(
        &pool,
        fx.user1,
        Some(fx.workspace),
        None,
        Some(fx.user1),
        "",
        10,
        0,
    )
    .await
    .unwrap();
    assert_eq!(user1_across_ws.total, 3);

    // user2 is not a member of `other_channel`, so browsing user1's messages must exclude it.
    let user2_view = messages::search_messages_filtered(
        &pool,
        fx.user2,
        Some(fx.workspace),
        None,
        Some(fx.user1),
        "",
        10,
        0,
    )
    .await
    .unwrap();
    assert_eq!(user2_view.total, 2);
    assert!(
        user2_view
            .messages
            .iter()
            .all(|m| m.channel_id == fx.channel && m.sender_id == fx.user1)
    );
}

#[tokio::test]
async fn message_history_pages_report_has_more() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    for index in 1..=5 {
        messages::create_message(
            &pool,
            fx.channel,
            fx.user1,
            Uuid::new_v4(),
            json!({ "text": format!("message {index}") }),
            None,
        )
        .await
        .unwrap();
    }

    let latest = messages::list_messages(&pool, fx.channel, fx.user1, None, None, 2)
        .await
        .unwrap();
    assert!(latest.has_more);
    assert_eq!(
        latest
            .messages
            .iter()
            .map(|message| message.seq)
            .collect::<Vec<_>>(),
        vec![4, 5]
    );

    let older = messages::list_messages(&pool, fx.channel, fx.user1, Some(4), None, 2)
        .await
        .unwrap();
    assert!(older.has_more);
    assert_eq!(
        older
            .messages
            .iter()
            .map(|message| message.seq)
            .collect::<Vec<_>>(),
        vec![2, 3]
    );

    let oldest = messages::list_messages(&pool, fx.channel, fx.user1, Some(2), None, 2)
        .await
        .unwrap();
    assert!(!oldest.has_more);
    assert_eq!(
        oldest
            .messages
            .iter()
            .map(|message| message.seq)
            .collect::<Vec<_>>(),
        vec![1]
    );
}

#[tokio::test]
async fn drafts_upsert_by_channel_and_thread() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let (parent, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "thread parent" }),
        None,
    )
    .await
    .unwrap();

    assert!(
        drafts::save_draft(&pool, fx.channel, fx.user1, None, "first draft")
            .await
            .unwrap()
    );
    assert!(
        drafts::save_draft(&pool, fx.channel, fx.user1, None, "second draft")
            .await
            .unwrap()
    );
    assert!(
        drafts::save_draft(&pool, fx.channel, fx.user1, Some(parent.id), "thread draft")
            .await
            .unwrap()
    );

    let drafts_list = drafts::list_drafts(&pool, fx.user1).await.unwrap();
    assert_eq!(drafts_list.len(), 2);
    assert_eq!(
        drafts_list
            .iter()
            .find(|draft| draft.thread_id.is_none())
            .unwrap()
            .text,
        "second draft"
    );
    assert_eq!(
        drafts_list
            .iter()
            .find(|draft| draft.thread_id == Some(parent.id))
            .unwrap()
            .channel_name,
        "general"
    );

    let count: (i64,) =
        sqlx::query_as("SELECT count(*) FROM drafts WHERE user_id = $1 AND channel_id = $2")
            .bind(fx.user1)
            .bind(fx.channel)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count.0, 2);

    drafts::delete_draft(&pool, fx.channel, fx.user1, Some(parent.id))
        .await
        .unwrap();
    assert!(
        drafts::save_draft(&pool, fx.channel, fx.user1, None, "   ")
            .await
            .map(|saved| !saved)
            .unwrap()
    );
    assert!(
        drafts::list_drafts(&pool, fx.user1)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn drafts_require_channel_membership_and_matching_thread() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, false).await;
    let (parent, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "parent" }),
        None,
    )
    .await
    .unwrap();

    let denied = drafts::save_draft(&pool, fx.channel, fx.user2, None, "nope").await;
    assert!(matches!(denied, Err(ApiError::NotChannelMember)));

    let other_channel = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO channels (id, workspace_id, name, topic, kind, created_by)
         VALUES ($1, $2, 'other', '', 'public', $3)",
    )
    .bind(other_channel)
    .bind(fx.workspace)
    .bind(fx.user1)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2)")
        .bind(other_channel)
        .bind(fx.user1)
        .execute(&pool)
        .await
        .unwrap();

    let wrong_channel =
        drafts::save_draft(&pool, other_channel, fx.user1, Some(parent.id), "wrong").await;
    assert!(matches!(wrong_channel, Err(ApiError::NotFound)));
}

#[tokio::test]
async fn pins_require_membership_are_idempotent_and_visible_in_dtos() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, false).await;
    let (message, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "pin me" }),
        None,
    )
    .await
    .unwrap();

    let denied = messages::pin_message(&pool, message.id, fx.user2).await;
    assert!(matches!(denied, Err(ApiError::NotFound)));

    messages::pin_message(&pool, message.id, fx.user1)
        .await
        .unwrap();
    messages::pin_message(&pool, message.id, fx.user1)
        .await
        .unwrap();

    let count: (i64,) =
        sqlx::query_as("SELECT count(*) FROM pinned_messages WHERE message_id = $1")
            .bind(message.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count.0, 1);

    let pinned = messages::list_pinned(&pool, fx.channel, fx.user1)
        .await
        .unwrap();
    assert_eq!(pinned.len(), 1);
    assert_eq!(pinned[0].message.id, message.id);
    assert!(pinned[0].message.pinned);
    assert_eq!(pinned[0].channel_name, "general");

    let channel = db::channels_for_user(&pool, fx.workspace, fx.user1)
        .await
        .unwrap()
        .into_iter()
        .find(|item| item.id == fx.channel)
        .unwrap();
    assert_eq!(channel.pinned_count, 1);

    messages::unpin_message(&pool, message.id, fx.user1)
        .await
        .unwrap();
    assert!(
        messages::list_pinned(&pool, fx.channel, fx.user1)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn saved_messages_are_per_user() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let (message, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "save me" }),
        None,
    )
    .await
    .unwrap();

    messages::save_message(&pool, message.id, fx.user1)
        .await
        .unwrap();
    messages::save_message(&pool, message.id, fx.user1)
        .await
        .unwrap();

    let saved = messages::list_saved(&pool, fx.user1).await.unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].message.id, message.id);
    assert!(saved[0].message.saved);
    assert_eq!(saved[0].channel_name, "general");
    assert!(
        messages::list_saved(&pool, fx.user2)
            .await
            .unwrap()
            .is_empty()
    );

    let fetched = messages::fetch_message(&pool, message.id, fx.user1)
        .await
        .unwrap();
    assert!(fetched.saved);
    let fetched_for_bob = messages::fetch_message(&pool, message.id, fx.user2)
        .await
        .unwrap();
    assert!(!fetched_for_bob.saved);

    messages::unsave_message(&pool, message.id, fx.user1)
        .await
        .unwrap();
    assert!(
        messages::list_saved(&pool, fx.user1)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn deleting_a_message_clears_pins_and_saves() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let (message, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "temporary pin" }),
        None,
    )
    .await
    .unwrap();
    messages::pin_message(&pool, message.id, fx.user1)
        .await
        .unwrap();
    messages::save_message(&pool, message.id, fx.user1)
        .await
        .unwrap();

    messages::delete_message(&pool, message.id, fx.user1)
        .await
        .unwrap();

    let pins: (i64,) = sqlx::query_as("SELECT count(*) FROM pinned_messages WHERE message_id = $1")
        .bind(message.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let saves: (i64,) = sqlx::query_as("SELECT count(*) FROM saved_messages WHERE message_id = $1")
        .bind(message.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(pins.0, 0);
    assert_eq!(saves.0, 0);
    assert!(
        messages::list_pinned(&pool, fx.channel, fx.user1)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        messages::list_saved(&pool, fx.user1)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn threads_list_parents_with_last_reply_and_unread_counts() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let (parent, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "parent topic" }),
        None,
    )
    .await
    .unwrap();
    messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "first reply" }),
        Some(parent.id),
    )
    .await
    .unwrap();
    messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "last reply" }),
        Some(parent.id),
    )
    .await
    .unwrap();

    let threads = messages::list_threads(&pool, fx.user1).await.unwrap();
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].parent.id, parent.id);
    assert_eq!(threads[0].channel_name, "general");
    assert_eq!(threads[0].parent.reply_count, 2);
    assert_eq!(threads[0].last_reply_text, "last reply");
    assert_eq!(threads[0].last_reply_sender_name, "Bob");
    assert_eq!(threads[0].unread_reply_count, 2);

    db::mark_read(&pool, fx.channel, fx.user1, 3).await.unwrap();
    let read = messages::list_threads(&pool, fx.user1).await.unwrap();
    assert_eq!(read[0].unread_reply_count, 0);

    // A channel the user is not a member of never shows up.
    let outsider_threads = messages::list_threads(&pool, Uuid::new_v4()).await.unwrap();
    assert!(outsider_threads.is_empty());
}

#[tokio::test]
async fn workspace_files_list_uploader_and_channel() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let file_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO files
         (id, workspace_id, uploader_id, object_key, name, mime, size, checksum, uploaded_at)
         VALUES ($1, $2, $3, $4, 'spec.pdf', 'application/pdf', 42, 'abc', now())",
    )
    .bind(file_id)
    .bind(fx.workspace)
    .bind(fx.user1)
    .bind(file_id.to_string())
    .execute(&pool)
    .await
    .unwrap();

    messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": "attached",
            "attachments": [{
                "file_id": file_id,
                "name": "spec.pdf",
                "mime": "application/pdf",
                "size": 42
            }]
        }),
        None,
    )
    .await
    .unwrap();

    let files = files::list_workspace_files(&pool, fx.workspace, fx.user2)
        .await
        .unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].id, file_id);
    assert_eq!(files[0].name, "spec.pdf");
    assert_eq!(files[0].size, 42);
    assert_eq!(files[0].uploader_name, "Alice");
    assert_eq!(files[0].channel_name.as_deref(), Some("general"));

    let outsider = Uuid::new_v4();
    let denied = files::list_workspace_files(&pool, fx.workspace, outsider).await;
    assert!(matches!(denied, Err(ApiError::Forbidden)));
}

#[tokio::test]
async fn workspace_files_channel_filter_finds_older_cross_channel_reference() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let channel_b = db::create_channel(&pool, fx.workspace, fx.user1, "dev", "", "public")
        .await
        .unwrap();
    let file_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO files
         (id, workspace_id, uploader_id, object_key, name, mime, size, checksum, uploaded_at)
         VALUES ($1, $2, $3, $4, 'shared.png', 'image/png', 42, 'abc', now())",
    )
    .bind(file_id)
    .bind(fx.workspace)
    .bind(fx.user1)
    .bind(file_id.to_string())
    .execute(&pool)
    .await
    .unwrap();

    // The same file is referenced first in channel A, then later in channel B.
    let (message_a, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": "older reference",
            "attachments": [{ "file_id": file_id.to_string() }],
        }),
        None,
    )
    .await
    .unwrap();
    sqlx::query("UPDATE messages SET created_at = now() - interval '1 hour' WHERE id = $1")
        .bind(message_a.id)
        .execute(&pool)
        .await
        .unwrap();
    messages::create_message(
        &pool,
        channel_b.id,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": "newer reference",
            "attachments": [{ "file_id": file_id.to_string() }],
        }),
        None,
    )
    .await
    .unwrap();

    // Filtering channel A must still find the file even though the newest
    // reference lives in channel B.
    let filter_a = files::WorkspaceFileFilter {
        channel_id: Some(fx.channel),
        ..Default::default()
    };
    let listed_a = files::list_workspace_files_filtered(&pool, fx.workspace, fx.user1, &filter_a)
        .await
        .unwrap();
    assert_eq!(listed_a.len(), 1);
    assert_eq!(listed_a[0].id, file_id);
    assert_eq!(listed_a[0].channel_id, Some(fx.channel));

    let filter_b = files::WorkspaceFileFilter {
        channel_id: Some(channel_b.id),
        ..Default::default()
    };
    let listed_b = files::list_workspace_files_filtered(&pool, fx.workspace, fx.user1, &filter_b)
        .await
        .unwrap();
    assert_eq!(listed_b.len(), 1);
    assert_eq!(listed_b[0].channel_id, Some(channel_b.id));
}

#[tokio::test]
async fn workspace_files_cursor_pagination_does_not_skip_after_loaded_row_deleted() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;

    // Newest to oldest: page 1 is [0, 1], the next page must start at [2].
    let base = Utc::now();
    let mut ids = Vec::new();
    for index in 0..5 {
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO files
             (id, workspace_id, uploader_id, object_key, name, mime, size, checksum,
              uploaded_at, created_at)
             VALUES ($1, $2, $3, $4, $5, 'image/png', 10, 'abc', now(), $6)",
        )
        .bind(id)
        .bind(fx.workspace)
        .bind(fx.user1)
        .bind(id.to_string())
        .bind(format!("page-{index}.png"))
        .bind(base - Duration::minutes(index))
        .execute(&pool)
        .await
        .unwrap();
        ids.push(id);
    }

    let page_one = files::list_workspace_files_filtered(
        &pool,
        fx.workspace,
        fx.user1,
        &files::WorkspaceFileFilter {
            limit: Some(2),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        page_one.iter().map(|file| file.id).collect::<Vec<_>>(),
        vec![ids[0], ids[1]]
    );

    // Deleting an already-loaded row would shift an OFFSET-based page and skip
    // the file that moved up. The keyset cursor must keep returning it.
    sqlx::query("DELETE FROM files WHERE id = $1")
        .bind(ids[0])
        .execute(&pool)
        .await
        .unwrap();
    let cursor = page_one.last().unwrap();
    let page_two = files::list_workspace_files_filtered(
        &pool,
        fx.workspace,
        fx.user1,
        &files::WorkspaceFileFilter {
            limit: Some(2),
            cursor_created_at: Some(cursor.created_at),
            cursor_id: Some(cursor.id),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        page_two.iter().map(|file| file.id).collect::<Vec<_>>(),
        vec![ids[2], ids[3]]
    );
}

#[tokio::test]
async fn channel_categories_create_defaults_and_group_channels() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    use crate::categories;

    let fx = setup(&pool, true).await;
    let defaults = categories::list_categories(&pool, fx.user1, fx.workspace)
        .await
        .unwrap();
    assert_eq!(defaults.len(), 2);
    assert_eq!(defaults[0].kind, "channels");
    assert_eq!(defaults[0].name, "频道");
    assert_eq!(defaults[1].kind, "direct");
    assert_eq!(defaults[1].name, "私信");
    assert_eq!(defaults[0].channel_ids, vec![fx.channel]);

    // Calling GET twice is idempotent and does not duplicate defaults.
    let again = categories::list_categories(&pool, fx.user1, fx.workspace)
        .await
        .unwrap();
    assert_eq!(again.len(), 2);

    let custom = categories::create_category(&pool, fx.user1, fx.workspace, "项目 A")
        .await
        .unwrap();
    assert_eq!(custom.kind, "custom");
    categories::assign_channels(&pool, fx.user1, custom.id, &[fx.channel])
        .await
        .unwrap();

    let grouped = categories::list_categories(&pool, fx.user1, fx.workspace)
        .await
        .unwrap();
    let custom = grouped.iter().find(|item| item.id == custom.id).unwrap();
    assert_eq!(custom.channel_ids, vec![fx.channel]);
    let default = grouped.iter().find(|item| item.kind == "channels").unwrap();
    assert!(default.channel_ids.is_empty());

    categories::delete_category(&pool, fx.user1, custom.id)
        .await
        .unwrap();
    let after_delete = categories::list_categories(&pool, fx.user1, fx.workspace)
        .await
        .unwrap();
    let default = after_delete
        .iter()
        .find(|item| item.kind == "channels")
        .unwrap();
    assert_eq!(default.channel_ids, vec![fx.channel]);
    assert!(after_delete.iter().all(|item| item.id != custom.id));

    // Default categories cannot be deleted.
    let denied = categories::delete_category(&pool, fx.user1, default.id).await;
    assert!(matches!(denied, Err(ApiError::BadRequest { .. })));
}

#[tokio::test]
async fn channel_categories_keep_direct_at_bottom_support_reorder_and_enforce_kind_isolation() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    use crate::categories;

    let fx = setup(&pool, true).await;
    let ch2 = db::create_channel(&pool, fx.workspace, fx.user1, "dev", "", "public")
        .await
        .unwrap();
    let dm = db::create_direct_channel(&pool, fx.workspace, fx.user1, &[fx.user2])
        .await
        .unwrap();

    let custom_a = categories::create_category(&pool, fx.user1, fx.workspace, "测试")
        .await
        .unwrap();
    let custom_b = categories::create_category(&pool, fx.user1, fx.workspace, "项目 B")
        .await
        .unwrap();

    // Newly created custom categories must always appear above the direct category.
    let listed = categories::list_categories(&pool, fx.user1, fx.workspace)
        .await
        .unwrap();
    let kinds: Vec<&str> = listed.iter().map(|c| c.kind.as_str()).collect();
    assert_eq!(kinds, vec!["channels", "custom", "custom", "direct"]);
    assert_eq!(listed[1].id, custom_a.id);
    assert_eq!(listed[2].id, custom_b.id);
    assert_eq!(listed.last().unwrap().kind, "direct");

    let channels_cat_id = listed[0].id;
    let direct_cat_id = listed.last().unwrap().id;

    // Reordering categories persists order and keeps `direct` pinned at the bottom
    // even if the caller passes `direct` first.
    categories::reorder_categories(
        &pool,
        fx.user1,
        fx.workspace,
        &[direct_cat_id, custom_b.id, custom_a.id, channels_cat_id],
    )
    .await
    .unwrap();
    let reordered = categories::list_categories(&pool, fx.user1, fx.workspace)
        .await
        .unwrap();
    let ids: Vec<Uuid> = reordered.iter().map(|c| c.id).collect();
    assert_eq!(
        ids,
        vec![custom_b.id, custom_a.id, channels_cat_id, direct_cat_id]
    );

    // Channel reordering within and across regular categories works.
    categories::assign_channels(&pool, fx.user1, channels_cat_id, &[ch2.id, fx.channel])
        .await
        .unwrap();
    let after_channel_reorder = categories::list_categories(&pool, fx.user1, fx.workspace)
        .await
        .unwrap();
    let default_cat = after_channel_reorder
        .iter()
        .find(|c| c.id == channels_cat_id)
        .unwrap();
    assert_eq!(default_cat.channel_ids, vec![ch2.id, fx.channel]);

    // Regular channels cannot be placed into direct, and direct channels cannot be
    // placed into non-direct categories.
    let err_regular_in_direct =
        categories::assign_channels(&pool, fx.user1, direct_cat_id, &[fx.channel]).await;
    assert!(matches!(
        err_regular_in_direct,
        Err(ApiError::BadRequest {
            code: "category_channel_kind_mismatch",
            ..
        })
    ));
    let err_direct_in_custom =
        categories::assign_channels(&pool, fx.user1, custom_a.id, &[dm.id]).await;
    assert!(matches!(
        err_direct_in_custom,
        Err(ApiError::BadRequest {
            code: "category_channel_kind_mismatch",
            ..
        })
    ));

    // Legacy mismatched assignments in DB are healed automatically on list.
    sqlx::query("DELETE FROM channel_category_items WHERE channel_id = $1")
        .bind(fx.channel)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO channel_category_items (category_id, channel_id, sort_order)
         VALUES ($1, $2, 99)",
    )
    .bind(direct_cat_id)
    .bind(fx.channel)
    .execute(&pool)
    .await
    .unwrap();
    let healed = categories::list_categories(&pool, fx.user1, fx.workspace)
        .await
        .unwrap();
    let healed_direct = healed.iter().find(|c| c.id == direct_cat_id).unwrap();
    assert!(!healed_direct.channel_ids.contains(&fx.channel));
    assert!(healed_direct.channel_ids.contains(&dm.id));
    let healed_channels = healed.iter().find(|c| c.id == channels_cat_id).unwrap();
    assert!(healed_channels.channel_ids.contains(&fx.channel));
}

#[tokio::test]
async fn channel_categories_are_private_and_workspace_scoped() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    use crate::categories;

    let fx = setup(&pool, true).await;
    let outsider = Uuid::new_v4();
    let denied = categories::list_categories(&pool, outsider, fx.workspace).await;
    assert!(matches!(denied, Err(ApiError::Forbidden)));

    let bob_defaults = categories::list_categories(&pool, fx.user2, fx.workspace)
        .await
        .unwrap();
    assert_eq!(bob_defaults.len(), 2);
    let alice_defaults = categories::list_categories(&pool, fx.user1, fx.workspace)
        .await
        .unwrap();
    assert_eq!(alice_defaults.len(), 2);
    assert_ne!(bob_defaults[0].id, alice_defaults[0].id);

    let bob_category = categories::create_category(&pool, fx.user2, fx.workspace, "Bob")
        .await
        .unwrap();
    let stolen =
        categories::rename_category(&pool, fx.user1, bob_category.id, Some("stolen")).await;
    assert!(matches!(stolen, Err(ApiError::NotFound)));

    // Channels from another workspace cannot be assigned.
    let other_workspace = Uuid::new_v4();
    let other_channel = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO workspaces (id, name, slug, created_by)
         VALUES ($1, 'Other', $2, $3)",
    )
    .bind(other_workspace)
    .bind(format!(
        "other-{}",
        &other_workspace.simple().to_string()[..8]
    ))
    .bind(fx.user1)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO channels (id, workspace_id, name, topic, kind, created_by)
         VALUES ($1, $2, 'elsewhere', '', 'public', $3)",
    )
    .bind(other_channel)
    .bind(other_workspace)
    .bind(fx.user1)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2)")
        .bind(other_channel)
        .bind(fx.user1)
        .execute(&pool)
        .await
        .unwrap();
    let invalid =
        categories::assign_channels(&pool, fx.user1, alice_defaults[0].id, &[other_channel]).await;
    assert!(matches!(invalid, Err(ApiError::BadRequest { .. })));
}

async fn add_workspace_user(pool: &PgPool, workspace: Uuid, name: &str) -> Uuid {
    let user_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, email, display_name, password_hash)
         VALUES ($1, $2, $3, 'test-only')",
    )
    .bind(user_id)
    .bind(format!("{user_id}@test.local"))
    .bind(name)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO memberships (workspace_id, user_id, role)
         VALUES ($1, $2, 'member')",
    )
    .bind(workspace)
    .bind(user_id)
    .execute(pool)
    .await
    .unwrap();
    user_id
}

#[tokio::test]
async fn direct_channels_are_idempotent_and_have_participants() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let first = db::create_direct_channel(&pool, fx.workspace, fx.user1, &[fx.user2])
        .await
        .unwrap();
    assert_eq!(first.kind, "direct");
    assert_eq!(first.participants.len(), 2);
    assert!(
        first
            .participants
            .iter()
            .any(|participant| participant.id == fx.user2)
    );

    let second = db::create_direct_channel(&pool, fx.workspace, fx.user2, &[fx.user1])
        .await
        .unwrap();
    assert_eq!(first.id, second.id);
    assert_eq!(second.last_read_seq, 0);

    let channels = db::channels_for_user(&pool, fx.workspace, fx.user1)
        .await
        .unwrap();
    let direct = channels
        .iter()
        .find(|channel| channel.id == first.id)
        .unwrap();
    assert_eq!(direct.participants.len(), 2);

    // The automatic "私信" category picks up the direct channel.
    let categories = crate::categories::list_categories(&pool, fx.user1, fx.workspace)
        .await
        .unwrap();
    let dm_category = categories
        .iter()
        .find(|item| item.kind == "direct")
        .unwrap();
    assert!(dm_category.channel_ids.contains(&first.id));
}

#[tokio::test]
async fn direct_channels_require_workspace_membership() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let outsider = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, email, display_name, password_hash)
         VALUES ($1, $2, 'Outsider', 'test-only')",
    )
    .bind(outsider)
    .bind(format!("{outsider}@test.local"))
    .execute(&pool)
    .await
    .unwrap();

    let denied = db::create_direct_channel(&pool, fx.workspace, fx.user1, &[outsider]).await;
    assert!(matches!(denied, Err(ApiError::Forbidden)));

    let only_self = db::create_direct_channel(&pool, fx.workspace, fx.user1, &[fx.user1]).await;
    assert!(matches!(
        only_self,
        Err(ApiError::BadRequest { code, .. }) if code == "direct_participants"
    ));
}

#[tokio::test]
async fn group_direct_channels_are_readable_only_by_participants() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let third = add_workspace_user(&pool, fx.workspace, "Carol").await;
    let fourth = add_workspace_user(&pool, fx.workspace, "Dave").await;

    let group = db::create_direct_channel(&pool, fx.workspace, fx.user1, &[fx.user2, third])
        .await
        .unwrap();
    assert_eq!(group.participants.len(), 3);

    for participant in [fx.user1, fx.user2, third] {
        assert!(
            messages::list_messages(&pool, group.id, participant, None, None, 50)
                .await
                .is_ok()
        );
    }
    let outsider_read = messages::list_messages(&pool, group.id, fourth, None, None, 50).await;
    assert!(matches!(outsider_read, Err(ApiError::NotChannelMember)));

    messages::create_message(
        &pool,
        group.id,
        third,
        Uuid::new_v4(),
        json!({ "text": "hello group" }),
        None,
    )
    .await
    .unwrap();
    let page = messages::list_messages(&pool, group.id, fx.user1, None, None, 50)
        .await
        .unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].body["text"], "hello group");
}

#[tokio::test]
async fn audit_logs_are_admin_only_and_filterable() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    use crate::audit;

    let fx = setup(&pool, true).await;
    audit::log(
        &pool,
        Some(fx.workspace),
        Some(fx.user1),
        "channel.create",
        "channel",
        "channel-1",
        json!({ "name": "general" }),
        Some("127.0.0.1".to_string()),
    )
    .await;
    audit::log(
        &pool,
        Some(fx.workspace),
        Some(fx.user2),
        "message.delete",
        "message",
        "message-1",
        json!({ "channel_id": fx.channel }),
        Some("10.0.0.2".to_string()),
    )
    .await;

    let denied = audit::list_logs_for_user(&pool, fx.workspace, fx.user2, 30, None, None).await;
    assert!(matches!(denied, Err(ApiError::Forbidden)));

    let logs = audit::list_logs_for_user(&pool, fx.workspace, fx.user1, 30, None, None)
        .await
        .unwrap();
    assert_eq!(logs.len(), 2);
    assert_eq!(logs[0].action, "message.delete");
    assert_eq!(logs[0].actor_name.as_deref(), Some("Bob"));
    assert_eq!(logs[1].action, "channel.create");
    assert_eq!(logs[1].actor_name.as_deref(), Some("Alice"));
    assert_eq!(logs[1].ip.as_deref(), Some("127.0.0.1"));
    assert_eq!(logs[1].meta["name"], "general");

    let filtered = audit::list_logs_for_user(
        &pool,
        fx.workspace,
        fx.user1,
        30,
        None,
        Some("channel.create"),
    )
    .await
    .unwrap();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].action, "channel.create");

    let before =
        audit::list_logs_for_user(&pool, fx.workspace, fx.user1, 30, Some(logs[0].id), None)
            .await
            .unwrap();
    assert_eq!(before.len(), 1);
    assert_eq!(before[0].action, "channel.create");
}

#[derive(Default)]
struct RecordingMailer {
    messages: std::sync::Mutex<Vec<(String, String, String)>>,
}

#[async_trait::async_trait]
impl crate::email_tokens::Mailer for RecordingMailer {
    async fn send(&self, to: &str, subject: &str, body: &str) -> anyhow::Result<()> {
        self.messages
            .lock()
            .unwrap()
            .push((to.to_string(), subject.to_string(), body.to_string()));
        Ok(())
    }
}

struct FailingMailer;

#[async_trait::async_trait]
impl crate::email_tokens::Mailer for FailingMailer {
    async fn send(&self, _to: &str, _subject: &str, _body: &str) -> anyhow::Result<()> {
        anyhow::bail!("mail provider unavailable")
    }
}

#[derive(Default)]
struct BlockingMailer {
    started: tokio::sync::Notify,
    release: tokio::sync::Notify,
    messages: std::sync::Mutex<Vec<(String, String, String)>>,
}

#[async_trait::async_trait]
impl crate::email_tokens::Mailer for BlockingMailer {
    async fn send(&self, to: &str, subject: &str, body: &str) -> anyhow::Result<()> {
        self.started.notify_one();
        self.release.notified().await;
        self.messages
            .lock()
            .unwrap()
            .push((to.to_string(), subject.to_string(), body.to_string()));
        Ok(())
    }
}

#[tokio::test]
async fn password_reset_tokens_are_single_use_and_change_the_password() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    use crate::email_tokens;

    let fx = setup(&pool, true).await;
    let old_hash = crate::auth::hash_password("old-password-123").unwrap();
    sqlx::query("UPDATE users SET password_hash = $2 WHERE id = $1")
        .bind(fx.user1)
        .bind(&old_hash)
        .execute(&pool)
        .await
        .unwrap();

    let (token, _) = email_tokens::create_token(
        &pool,
        fx.user1,
        "reset",
        chrono::Duration::minutes(email_tokens::RESET_TTL_MINUTES),
    )
    .await
    .unwrap();
    email_tokens::reset_password(&pool, &token, "new-password-456")
        .await
        .unwrap();

    let hash: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id = $1")
        .bind(fx.user1)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(!crate::auth::verify_password("old-password-123", &hash));
    assert!(crate::auth::verify_password("new-password-456", &hash));

    let second_use = email_tokens::reset_password(&pool, &token, "another-password").await;
    assert!(matches!(
        second_use,
        Err(ApiError::BadRequest { code, .. }) if code == "token_invalid"
    ));
}

#[tokio::test]
async fn expired_and_weak_password_tokens_are_rejected() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    use crate::email_tokens;

    let fx = setup(&pool, true).await;
    let (token, _) =
        email_tokens::create_token(&pool, fx.user1, "reset", chrono::Duration::minutes(30))
            .await
            .unwrap();

    let weak = email_tokens::reset_password(&pool, &token, "short").await;
    assert!(matches!(
        weak,
        Err(ApiError::BadRequest { code, .. }) if code == "password_too_short"
    ));

    sqlx::query(
        "UPDATE email_tokens SET expires_at = now() - interval '1 minute'
         WHERE user_id = $1 AND kind = 'reset'",
    )
    .bind(fx.user1)
    .execute(&pool)
    .await
    .unwrap();
    let expired = email_tokens::reset_password(&pool, &token, "valid-password").await;
    assert!(matches!(
        expired,
        Err(ApiError::BadRequest { code, .. }) if code == "token_expired"
    ));
}

#[tokio::test]
async fn reset_send_does_not_leak_unknown_emails() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    use crate::email_tokens;

    let fx = setup(&pool, true).await;
    let mailer = RecordingMailer::default();
    email_tokens::request_password_reset(
        &pool,
        &mailer,
        "http://127.0.0.1:8091",
        "ghost@test.local",
    )
    .await
    .unwrap();
    assert!(mailer.messages.lock().unwrap().is_empty());

    let email = format!("{}@test.local", fx.user1);
    email_tokens::request_password_reset(&pool, &mailer, "http://127.0.0.1:8091", &email)
        .await
        .unwrap();
    let otp = {
        let messages = mailer.messages.lock().unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].0, email);
        extract_six_digit_otp(&messages[0].2)
    };
    assert_eq!(otp.len(), 6);

    let count: (i64,) = sqlx::query_as(
        "SELECT count(*) FROM email_tokens WHERE user_id = $1 AND kind = 'reset_otp'",
    )
    .bind(fx.user1)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count.0, 1);

    // Wrong 6-digit OTP is rejected; correct 6-digit OTP resets password and cannot be reused.
    let bad_otp = if otp == "000000" { "111111" } else { "000000" };
    let wrong_err =
        email_tokens::reset_password_with_otp(&pool, &email, bad_otp, "new-otp-pass-123")
            .await
            .unwrap_err();
    assert_eq!(wrong_err.code(), "verification_code_invalid");
    email_tokens::reset_password_with_otp(&pool, &email, &otp, "new-otp-pass-123")
        .await
        .unwrap();
    let reuse_err = email_tokens::reset_password_with_otp(&pool, &email, &otp, "another-pass-456")
        .await
        .unwrap_err();
    assert_eq!(reuse_err.code(), "verification_code_invalid");
}

fn extract_six_digit_otp(body: &str) -> String {
    body.split(|c: char| !c.is_ascii_digit())
        .find(|seg| seg.len() == 6)
        .unwrap_or_else(|| panic!("expected a 6-digit OTP in email body, got: {body}"))
        .to_string()
}

#[tokio::test]
async fn email_verification_sets_flag_and_cannot_be_reused() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    use crate::email_tokens;

    let fx = setup(&pool, true).await;
    let mailer = RecordingMailer::default();
    let already =
        email_tokens::request_email_verification(&pool, &mailer, "http://127.0.0.1:8091", fx.user1)
            .await
            .unwrap();
    assert!(!already);
    assert_eq!(mailer.messages.lock().unwrap().len(), 1);

    let otp = extract_six_digit_otp(&mailer.messages.lock().unwrap()[0].2);
    email_tokens::verify_email_otp(&pool, fx.user1, &otp)
        .await
        .unwrap();
    let verified: bool = sqlx::query_scalar("SELECT email_verified FROM users WHERE id = $1")
        .bind(fx.user1)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(verified);

    let reused = email_tokens::verify_email_otp(&pool, fx.user1, &otp).await;
    assert!(matches!(
        reused,
        Err(ApiError::BadRequest { code, .. }) if code == "verification_code_invalid"
    ));

    let already =
        email_tokens::request_email_verification(&pool, &mailer, "http://127.0.0.1:8091", fx.user1)
            .await
            .unwrap();
    assert!(already);
    assert_eq!(mailer.messages.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn password_reset_invalidates_existing_jwt_tokens() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    use crate::auth;
    use crate::email_tokens;

    let fx = setup(&pool, true).await;
    let secret = "test-secret";
    let token = auth::issue_token(secret, fx.user1, 0).unwrap();
    assert_eq!(
        auth::authenticated_user_id(&pool, secret, &token)
            .await
            .unwrap(),
        fx.user1
    );

    let (reset_token, _) =
        email_tokens::create_token(&pool, fx.user1, "reset", chrono::Duration::minutes(30))
            .await
            .unwrap();
    email_tokens::reset_password(&pool, &reset_token, "new-password-789")
        .await
        .unwrap();

    let denied = auth::authenticated_user_id(&pool, secret, &token).await;
    assert!(matches!(denied, Err(ApiError::Unauthorized)));

    let version: i32 = sqlx::query_scalar("SELECT token_version FROM users WHERE id = $1")
        .bind(fx.user1)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(version, 1);
    let fresh = auth::issue_token(secret, fx.user1, version).unwrap();
    assert_eq!(
        auth::authenticated_user_id(&pool, secret, &fresh)
            .await
            .unwrap(),
        fx.user1
    );
}

#[tokio::test]
async fn direct_channel_participants_cannot_be_mutated_as_channel_members() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let channel = db::create_direct_channel(&pool, fx.workspace, fx.user1, &[fx.user2])
        .await
        .unwrap();

    let added = db::add_channel_member(&pool, channel.id, fx.user1, fx.user1).await;
    assert!(matches!(
        added,
        Err(ApiError::BadRequest { code, .. }) if code == "direct_channel_membership_immutable"
    ));
    let removed = db::remove_channel_member(&pool, channel.id, fx.user2, fx.user1).await;
    assert!(matches!(
        removed,
        Err(ApiError::BadRequest { code, .. }) if code == "direct_channel_membership_immutable"
    ));
}

#[tokio::test]
async fn removed_channel_creator_loses_channel_management_and_editing() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let channel = db::create_channel(&pool, fx.workspace, fx.user2, "owned-by-bob", "", "public")
        .await
        .unwrap();
    let message = messages::create_message(
        &pool,
        channel.id,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "before removal" }),
        None,
    )
    .await
    .unwrap()
    .0;

    let removed = db::remove_workspace_member(&pool, fx.workspace, fx.user2, fx.user1)
        .await
        .unwrap();
    assert!(removed.contains(&channel.id));
    assert!(removed.contains(&fx.channel));

    let brief = db::channel_brief(&pool, channel.id).await.unwrap();
    let manager = crate::api::ensure_channel_manager(&pool, &brief, fx.user2).await;
    assert!(matches!(manager, Err(ApiError::Forbidden)));

    let edit =
        messages::edit_message(&pool, message.id, fx.user2, json!({ "text": "edited" })).await;
    assert!(matches!(edit, Err(ApiError::NotFound)));
}

#[tokio::test]
async fn upload_links_expire_and_cannot_be_reused() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let file = files::create_file(
        &pool,
        fx.workspace,
        fx.user1,
        "spec.pdf",
        "application/pdf",
        10,
        "",
    )
    .await
    .unwrap();
    let first = files::claim_upload(&pool, file.id, fx.user1).await.unwrap();
    files::release_upload(&pool, file.id, first.upload_lease.unwrap())
        .await
        .unwrap();

    sqlx::query("UPDATE files SET presign_expires_at = now() - interval '1 minute' WHERE id = $1")
        .bind(file.id)
        .execute(&pool)
        .await
        .unwrap();
    let expired = files::claim_upload(&pool, file.id, fx.user1).await;
    assert!(matches!(
        expired,
        Err(ApiError::BadRequest { code, .. }) if code == "upload_expired"
    ));

    sqlx::query("UPDATE files SET presign_expires_at = now() + interval '1 minute' WHERE id = $1")
        .bind(file.id)
        .execute(&pool)
        .await
        .unwrap();
    let second = files::claim_upload(&pool, file.id, fx.user1).await.unwrap();
    files::finish_upload(
        &pool,
        file.id,
        fx.user1,
        second.upload_lease.unwrap(),
        10,
        "abc",
    )
    .await
    .unwrap();
    let reused = files::claim_upload(&pool, file.id, fx.user1).await;
    assert!(matches!(
        reused,
        Err(ApiError::BadRequest { code, .. }) if code == "file_already_uploaded"
    ));
}

#[tokio::test]
async fn an_upload_ticket_can_only_be_claimed_once_at_a_time() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let file = files::create_file(
        &pool,
        fx.workspace,
        fx.user1,
        "spec.pdf",
        "application/pdf",
        10,
        "",
    )
    .await
    .unwrap();

    let first = files::claim_upload(&pool, file.id, fx.user1).await.unwrap();
    let concurrent = files::claim_upload(&pool, file.id, fx.user1).await;
    assert!(matches!(
        concurrent,
        Err(ApiError::BadRequest { code, .. }) if code == "upload_in_progress"
    ));

    files::release_upload(&pool, file.id, first.upload_lease.unwrap())
        .await
        .unwrap();
    assert!(files::claim_upload(&pool, file.id, fx.user1).await.is_ok());
}

#[tokio::test]
async fn concurrent_dm_reopen_cannot_restore_revoked_membership() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let dm = db::create_direct_channel(&pool, fx.workspace, fx.user1, &[fx.user2])
        .await
        .unwrap();

    // Simulate the critical window in remove_workspace_member: the target
    // membership and channel rows are deleted but the transaction has not
    // committed yet.
    let mut tx = pool.begin().await.unwrap();
    sqlx::query(
        "SELECT 1 FROM memberships
         WHERE workspace_id = $1 AND user_id = $2
         FOR UPDATE",
    )
    .bind(fx.workspace)
    .bind(fx.user2)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "DELETE FROM channel_members
         WHERE user_id = $1
           AND channel_id IN (SELECT id FROM channels WHERE workspace_id = $2)",
    )
    .bind(fx.user2)
    .bind(fx.workspace)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query("DELETE FROM memberships WHERE workspace_id = $1 AND user_id = $2")
        .bind(fx.workspace)
        .bind(fx.user2)
        .execute(&mut *tx)
        .await
        .unwrap();

    let task_pool = pool.clone();
    let workspace_id = fx.workspace;
    let creator_id = fx.user1;
    let target_id = fx.user2;
    let reopen = tokio::spawn(async move {
        db::create_direct_channel(&task_pool, workspace_id, creator_id, &[target_id]).await
    });
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    assert!(
        !reopen.is_finished(),
        "DM reopen must wait for the workspace membership lock"
    );

    tx.commit().await.unwrap();
    let result = reopen.await.unwrap();
    assert!(matches!(result, Err(ApiError::Forbidden)));
    let restored: Option<(i32,)> =
        sqlx::query_as("SELECT 1 FROM channel_members WHERE channel_id = $1 AND user_id = $2")
            .bind(dm.id)
            .bind(fx.user2)
            .fetch_optional(&pool)
            .await
            .unwrap();
    assert!(restored.is_none());
}

#[tokio::test]
async fn workspace_membership_is_checked_for_claim_and_finish() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let claimed = files::create_file(
        &pool,
        fx.workspace,
        fx.user2,
        "claimed.pdf",
        "application/pdf",
        10,
        "",
    )
    .await
    .unwrap();
    let fresh = files::create_file(
        &pool,
        fx.workspace,
        fx.user2,
        "fresh.pdf",
        "application/pdf",
        10,
        "",
    )
    .await
    .unwrap();
    let claim = files::claim_upload(&pool, claimed.id, fx.user2)
        .await
        .unwrap();
    let lease = claim.upload_lease.unwrap();

    db::remove_workspace_member(&pool, fx.workspace, fx.user2, fx.user1)
        .await
        .unwrap();

    let finish = files::finish_upload(&pool, claimed.id, fx.user2, lease, 10, "abc").await;
    assert!(matches!(finish, Err(ApiError::Forbidden)));
    let still_pending: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT uploaded_at FROM files WHERE id = $1")
            .bind(claimed.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(still_pending.is_none());

    let denied_claim = files::claim_upload(&pool, fresh.id, fx.user2).await;
    assert!(matches!(denied_claim, Err(ApiError::Forbidden)));
}

#[tokio::test]
async fn an_expired_lease_cannot_finish_or_release_a_newer_lease() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let file = files::create_file(
        &pool,
        fx.workspace,
        fx.user1,
        "lease.pdf",
        "application/pdf",
        10,
        "",
    )
    .await
    .unwrap();

    let first = files::claim_upload(&pool, file.id, fx.user1).await.unwrap();
    let stale_lease = first.upload_lease.unwrap();
    sqlx::query("UPDATE files SET upload_started_at = now() - interval '6 minutes' WHERE id = $1")
        .bind(file.id)
        .execute(&pool)
        .await
        .unwrap();

    let second = files::claim_upload(&pool, file.id, fx.user1).await.unwrap();
    let current_lease = second.upload_lease.unwrap();
    assert_ne!(stale_lease, current_lease);
    assert_ne!(first.object_key, second.object_key);
    assert_eq!(
        second.superseded_object_key.as_deref(),
        Some(first.object_key.as_str())
    );

    files::release_upload(&pool, file.id, stale_lease)
        .await
        .unwrap();
    let still_claimed = files::claim_upload(&pool, file.id, fx.user1).await;
    assert!(matches!(
        still_claimed,
        Err(ApiError::BadRequest { code, .. }) if code == "upload_in_progress"
    ));

    let stale_finish = files::finish_upload(&pool, file.id, fx.user1, stale_lease, 10, "abc").await;
    assert!(matches!(
        stale_finish,
        Err(ApiError::BadRequest { code, .. }) if code == "upload_lease_lost"
    ));
    files::finish_upload(&pool, file.id, fx.user1, current_lease, 10, "abc")
        .await
        .unwrap();
}

#[tokio::test]
async fn startup_reconciliation_restores_objects_that_were_hidden_by_migration() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let directory = tempfile::tempdir().unwrap();
    let storage = LocalStorage::new(directory.path().to_path_buf());
    let content = b"hello";
    let checksum = files::checksum_hex(content);
    let present = files::create_file(
        &pool,
        fx.workspace,
        fx.user1,
        "present.txt",
        "text/plain",
        content.len() as i64,
        &checksum,
    )
    .await
    .unwrap();
    let missing = files::create_file(
        &pool,
        fx.workspace,
        fx.user1,
        "missing.txt",
        "text/plain",
        content.len() as i64,
        &checksum,
    )
    .await
    .unwrap();
    storage.put(&present.object_key, content).await.unwrap();
    sqlx::query(
        "UPDATE files
         SET needs_upload_reconcile = true,
             presign_expires_at = now() + interval '1 hour'
         WHERE id = ANY($1)",
    )
    .bind(vec![present.id, missing.id])
    .execute(&pool)
    .await
    .unwrap();

    let restored = files::reconcile_uploaded_files(&pool, &storage)
        .await
        .unwrap();
    assert_eq!(restored, 1);

    let present_uploaded: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT uploaded_at FROM files WHERE id = $1")
            .bind(present.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let missing_uploaded: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT uploaded_at FROM files WHERE id = $1")
            .bind(missing.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(present_uploaded.is_some());
    assert!(missing_uploaded.is_none());
    let pending_markers: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM files WHERE id = ANY($1) AND needs_upload_reconcile",
    )
    .bind(vec![present.id, missing.id])
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(pending_markers, 0);

    let listed = files::list_workspace_files(&pool, fx.workspace, fx.user1)
        .await
        .unwrap();
    assert!(listed.iter().any(|file| file.id == present.id));
    assert!(!listed.iter().any(|file| file.id == missing.id));
}

#[tokio::test]
async fn expired_upload_leases_are_reclaimed_from_storage() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let directory = tempfile::tempdir().unwrap();
    let storage = LocalStorage::new(directory.path().to_path_buf());
    let file = files::create_file(
        &pool,
        fx.workspace,
        fx.user1,
        "partial.txt",
        "text/plain",
        7,
        "",
    )
    .await
    .unwrap();
    let claim = files::claim_upload(&pool, file.id, fx.user1).await.unwrap();
    storage.put(&claim.object_key, b"partial").await.unwrap();
    sqlx::query("UPDATE files SET upload_started_at = now() - interval '6 minutes' WHERE id = $1")
        .bind(file.id)
        .execute(&pool)
        .await
        .unwrap();

    let reclaimed = files::cleanup_stale_uploads(&pool, &storage).await.unwrap();
    assert_eq!(reclaimed, 1);
    assert!(!storage.exists(&claim.object_key).await.unwrap());
    let lease: Option<Uuid> = sqlx::query_scalar("SELECT upload_lease FROM files WHERE id = $1")
        .bind(file.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(lease.is_none());
    assert!(files::claim_upload(&pool, file.id, fx.user1).await.is_ok());
}

#[tokio::test]
async fn mail_outbox_persists_coalesces_and_retries() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    use crate::email_tokens;

    let fx = setup(&pool, true).await;
    let base = "http://127.0.0.1:8091";
    let email = format!("{}@test.local", fx.user1);
    email_tokens::enqueue_password_reset(&pool, base, &email)
        .await
        .unwrap();
    email_tokens::enqueue_password_reset(&pool, base, &email)
        .await
        .unwrap();
    let pending: (i64,) = sqlx::query_as(
        "SELECT count(*) FROM mail_outbox WHERE sent_at IS NULL AND abandoned_at IS NULL",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(pending.0, 1);

    let mailer = RecordingMailer::default();
    let processed = email_tokens::process_mail_outbox_batch(&pool, &mailer)
        .await
        .unwrap();
    assert_eq!(processed, 1);
    assert_eq!(mailer.messages.lock().unwrap().len(), 1);
    let sent: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT sent_at FROM mail_outbox")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(sent.is_some());

    // Unknown addresses complete silently without revealing whether the user exists or polluting mail_outbox (F-f46255ddcb).
    email_tokens::enqueue_password_reset(&pool, base, "ghost@test.local")
        .await
        .unwrap();
    email_tokens::process_mail_outbox_batch(&pool, &mailer)
        .await
        .unwrap();
    assert_eq!(mailer.messages.lock().unwrap().len(), 1);
    let ghost_row: Option<Option<chrono::DateTime<chrono::Utc>>> =
        sqlx::query_scalar("SELECT sent_at FROM mail_outbox WHERE email = 'ghost@test.local'")
            .fetch_optional(&pool)
            .await
            .unwrap();
    assert!(ghost_row.is_none());

    // Provider failures stay queued with backoff and can be retried.
    let second_email = format!("{}@test.local", fx.user2);
    email_tokens::enqueue_password_reset(&pool, base, &second_email)
        .await
        .unwrap();
    let failing = FailingMailer;
    email_tokens::process_mail_outbox_batch(&pool, &failing)
        .await
        .unwrap();
    let failed: (i32, Option<chrono::DateTime<chrono::Utc>>, Option<String>) =
        sqlx::query_as("SELECT attempts, sent_at, last_error FROM mail_outbox WHERE email = $1")
            .bind(&second_email)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(failed.0, 1);
    assert!(failed.1.is_none());
    assert!(failed.2.is_some());

    sqlx::query("UPDATE mail_outbox SET next_attempt_at = now() WHERE email = $1")
        .bind(&second_email)
        .execute(&pool)
        .await
        .unwrap();
    email_tokens::process_mail_outbox_batch(&pool, &mailer)
        .await
        .unwrap();
    assert_eq!(mailer.messages.lock().unwrap().len(), 2);
    let retried_sent: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT sent_at FROM mail_outbox WHERE email = $1")
            .bind(&second_email)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(retried_sent.is_some());
}

#[tokio::test]
async fn cleanup_never_deletes_a_completed_upload() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let directory = tempfile::tempdir().unwrap();
    let storage = LocalStorage::new(directory.path().to_path_buf());
    let file = files::create_file(
        &pool,
        fx.workspace,
        fx.user1,
        "done.txt",
        "text/plain",
        4,
        "",
    )
    .await
    .unwrap();
    let claim = files::claim_upload(&pool, file.id, fx.user1).await.unwrap();
    storage.put(&claim.object_key, b"done").await.unwrap();
    files::finish_upload(
        &pool,
        file.id,
        fx.user1,
        claim.upload_lease.unwrap(),
        4,
        &files::checksum_hex(b"done"),
    )
    .await
    .unwrap();
    // Simulate the old timestamp being observed just before finish committed.
    sqlx::query("UPDATE files SET upload_started_at = now() - interval '6 minutes' WHERE id = $1")
        .bind(file.id)
        .execute(&pool)
        .await
        .unwrap();

    let reclaimed = files::cleanup_stale_uploads(&pool, &storage).await.unwrap();
    assert_eq!(reclaimed, 0);
    assert!(storage.exists(&claim.object_key).await.unwrap());
}

#[tokio::test]
async fn a_slow_delivery_cannot_be_claimed_by_a_second_worker() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    use crate::email_tokens;

    let fx = setup(&pool, true).await;
    let email = format!("{}@test.local", fx.user1);
    email_tokens::enqueue_password_reset(&pool, "http://127.0.0.1:8091", &email)
        .await
        .unwrap();

    let mailer = std::sync::Arc::new(BlockingMailer::default());
    let task_pool = pool.clone();
    let task_mailer = mailer.clone();
    let task = tokio::spawn(async move {
        email_tokens::process_mail_outbox_batch(&task_pool, task_mailer.as_ref())
            .await
            .unwrap()
    });
    mailer.started.notified().await;

    let second = email_tokens::process_mail_outbox_batch(&pool, &RecordingMailer::default())
        .await
        .unwrap();
    assert_eq!(second, 0);

    // A duplicate request must not replace the in-flight delivery.
    email_tokens::enqueue_password_reset(&pool, "http://127.0.0.1:8091", &email)
        .await
        .unwrap();
    let in_flight: (i64,) = sqlx::query_as(
        "SELECT count(*) FROM mail_outbox
         WHERE email = $1 AND sent_at IS NULL AND abandoned_at IS NULL",
    )
    .bind(&email)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(in_flight.0, 1);

    mailer.release.notify_one();
    let processed = task.await.unwrap();
    assert_eq!(processed, 1);
    assert_eq!(mailer.messages.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn mail_outbox_rejects_invalid_input_and_prunes_terminal_rows() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    use crate::email_tokens;

    email_tokens::enqueue_password_reset(&pool, "http://127.0.0.1:8091", "not-an-email")
        .await
        .unwrap();
    let invalid: (i64,) = sqlx::query_as("SELECT count(*) FROM mail_outbox")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(invalid.0, 0);

    let fx = setup(&pool, true).await;
    let email = format!("{}@test.local", fx.user1);
    email_tokens::enqueue_password_reset(&pool, "http://127.0.0.1:8091", &email)
        .await
        .unwrap();
    email_tokens::process_mail_outbox_batch(&pool, &RecordingMailer::default())
        .await
        .unwrap();
    sqlx::query("UPDATE mail_outbox SET sent_at = now() - interval '8 days'")
        .execute(&pool)
        .await
        .unwrap();
    email_tokens::enqueue_password_reset(&pool, "http://127.0.0.1:8091", &email)
        .await
        .unwrap();

    let rows: (i64,) = sqlx::query_as("SELECT count(*) FROM mail_outbox")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows.0, 1);
    let pending: (i64,) = sqlx::query_as(
        "SELECT count(*) FROM mail_outbox WHERE sent_at IS NULL AND abandoned_at IS NULL",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(pending.0, 1);
}

struct ReviewCleanupGate {
    started: tokio::sync::Notify,
    resume: tokio::sync::Notify,
}

#[async_trait::async_trait]
impl Storage for ReviewCleanupGate {
    async fn put(&self, _key: &str, _bytes: &[u8]) -> anyhow::Result<()> {
        Ok(())
    }
    async fn get(&self, _key: &str) -> anyhow::Result<Vec<u8>> {
        Ok(vec![])
    }
    async fn delete(&self, _key: &str) -> anyhow::Result<()> {
        self.started.notify_one();
        self.resume.notified().await;
        anyhow::bail!("temporarily unavailable storage");
    }
}

#[tokio::test]
async fn cleanup_failure_does_not_restore_an_obsolete_lease() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let file = files::create_file(
        &pool,
        fx.workspace,
        fx.user1,
        "report.txt",
        "text/plain",
        4,
        "",
    )
    .await
    .unwrap();
    let first = files::claim_upload(&pool, file.id, fx.user1).await.unwrap();
    sqlx::query("UPDATE files SET upload_started_at = now() - interval '6 minutes' WHERE id = $1")
        .bind(file.id)
        .execute(&pool)
        .await
        .unwrap();
    let gate = std::sync::Arc::new(ReviewCleanupGate {
        started: tokio::sync::Notify::new(),
        resume: tokio::sync::Notify::new(),
    });
    let task_pool = pool.clone();
    let task_gate = gate.clone();
    let cleanup = tokio::spawn(async move {
        files::cleanup_stale_uploads(&task_pool, task_gate.as_ref())
            .await
            .unwrap()
    });
    tokio::time::timeout(std::time::Duration::from_secs(2), gate.started.notified())
        .await
        .unwrap();
    let second = files::claim_upload(&pool, file.id, fx.user1).await.unwrap();
    assert_ne!(first.object_key, second.object_key);
    files::release_upload(&pool, file.id, second.upload_lease.unwrap())
        .await
        .unwrap();
    gate.resume.notify_one();
    cleanup.await.unwrap();
    let current: (Option<Uuid>, String) =
        sqlx::query_as("SELECT upload_lease, object_key FROM files WHERE id = $1")
            .bind(file.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(current.1, second.object_key);
    assert!(
        current.0.is_none(),
        "cleanup restored an obsolete lease on the replacement key"
    );
}

struct ReviewReadFailure {
    storage: LocalStorage,
    fail_next: std::sync::atomic::AtomicBool,
}

#[async_trait::async_trait]
impl Storage for ReviewReadFailure {
    async fn put(&self, key: &str, bytes: &[u8]) -> anyhow::Result<()> {
        self.storage.put(key, bytes).await
    }
    async fn get(&self, key: &str) -> anyhow::Result<Vec<u8>> {
        if self
            .fail_next
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            anyhow::bail!("transient read error");
        }
        self.storage.get(key).await
    }
    async fn delete(&self, key: &str) -> anyhow::Result<()> {
        self.storage.delete(key).await
    }
    async fn exists(&self, key: &str) -> anyhow::Result<bool> {
        self.storage.exists(key).await
    }
}

#[tokio::test]
async fn history_recovery_retries_a_transient_storage_error() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let dir = tempfile::tempdir().unwrap();
    let storage = ReviewReadFailure {
        storage: LocalStorage::new(dir.path().to_path_buf()),
        fail_next: std::sync::atomic::AtomicBool::new(true),
    };
    let bytes = b"test content";
    let file = files::create_file(
        &pool,
        fx.workspace,
        fx.user1,
        "legacy.txt",
        "text/plain",
        bytes.len() as i64,
        &files::checksum_hex(bytes),
    )
    .await
    .unwrap();
    storage.put(&file.object_key, bytes).await.unwrap();
    sqlx::query("UPDATE files SET needs_upload_reconcile = true WHERE id = $1")
        .bind(file.id)
        .execute(&pool)
        .await
        .unwrap();
    let _ = files::reconcile_uploaded_files(&pool, &storage).await;
    let restored = files::reconcile_uploaded_files(&pool, &storage)
        .await
        .unwrap();
    assert_eq!(
        restored, 1,
        "an existing historical file should be restored after the storage retry"
    );
}

#[tokio::test]
async fn concurrent_reset_tokens_serialize_on_the_user_row() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    use crate::email_tokens;

    let fx = setup(&pool, true).await;
    let first = email_tokens::create_token(&pool, fx.user1, "reset", chrono::Duration::minutes(30))
        .await
        .unwrap()
        .0;
    let second =
        email_tokens::create_token(&pool, fx.user1, "reset", chrono::Duration::minutes(30))
            .await
            .unwrap()
            .0;

    let (first_result, second_result) = tokio::join!(
        email_tokens::reset_password(&pool, &first, "password-one"),
        email_tokens::reset_password(&pool, &second, "password-two"),
    );
    let successes = usize::from(first_result.is_ok()) + usize::from(second_result.is_ok());
    assert_eq!(successes, 1);
    let rejected = if first_result.is_err() {
        first_result
    } else {
        second_result
    };
    assert!(matches!(
        rejected,
        Err(ApiError::BadRequest { code, .. }) if code == "token_invalid"
    ));

    let version: i32 = sqlx::query_scalar("SELECT token_version FROM users WHERE id = $1")
        .bind(fx.user1)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(version, 1);
    let hash: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id = $1")
        .bind(fx.user1)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(
        crate::auth::verify_password("password-one", &hash)
            || crate::auth::verify_password("password-two", &hash)
    );
}

#[tokio::test]
async fn concurrent_duplicate_mail_enqueues_merge_atomically() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    use crate::email_tokens;

    let fx = setup(&pool, true).await;
    let email = format!("{}@test.local", fx.user1);
    let (first, second) = tokio::join!(
        email_tokens::enqueue_password_reset(&pool, "http://127.0.0.1:8091", &email),
        email_tokens::enqueue_password_reset(&pool, "http://127.0.0.1:8091", &email),
    );
    assert!(first.is_ok());
    assert!(second.is_ok());
    let pending: (i64,) = sqlx::query_as(
        "SELECT count(*) FROM mail_outbox
         WHERE email = $1 AND sent_at IS NULL AND abandoned_at IS NULL",
    )
    .bind(&email)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(pending.0, 1);
}

#[tokio::test]
async fn an_expired_mail_lease_cannot_dispatch_after_takeover() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    use crate::email_tokens;

    let fx = setup(&pool, true).await;
    let email = format!("{}@test.local", fx.user1);
    email_tokens::enqueue_password_reset(&pool, "http://127.0.0.1:8091", &email)
        .await
        .unwrap();
    let first = email_tokens::claim_mail_job(&pool)
        .await
        .unwrap()
        .expect("first claim");
    let id: Uuid = first.get("id");
    let first_lease: Uuid = first.get("claim_lease");
    sqlx::query(
        "UPDATE mail_outbox SET next_attempt_at = now() - interval '1 second' WHERE id = $1",
    )
    .bind(id)
    .execute(&pool)
    .await
    .unwrap();
    let second = email_tokens::claim_mail_job(&pool)
        .await
        .unwrap()
        .expect("second claim");
    let second_lease: Uuid = second.get("claim_lease");
    assert_ne!(first_lease, second_lease);
    assert!(
        !email_tokens::renew_mail_lease(&pool, id, first_lease)
            .await
            .unwrap()
    );
    assert!(
        email_tokens::renew_mail_lease(&pool, id, second_lease)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn user_preferences_defaults() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, false).await;

    let preferences = crate::preferences::get(&pool, fx.user1).await.unwrap();
    assert_eq!(preferences.data, json!({}));
    assert!(preferences.updated_at.is_none());
}

#[tokio::test]
async fn user_preferences_patch_merges() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, false).await;

    let first = crate::preferences::patch(
        &pool,
        fx.user1,
        &json!({
            "notify_level": "all",
            "dnd": { "enabled": true, "start": "18:00" }
        }),
    )
    .await
    .unwrap();
    assert_eq!(first.data["notify_level"], "all");
    assert!(first.updated_at.is_some());

    let second = crate::preferences::patch(
        &pool,
        fx.user1,
        &json!({
            "dnd": { "start": "19:00" },
            "thread_auto_follow": false
        }),
    )
    .await
    .unwrap();
    assert_eq!(second.data["notify_level"], "all");
    assert_eq!(second.data["dnd"]["enabled"], true);
    assert_eq!(second.data["dnd"]["start"], "19:00");
    assert_eq!(second.data["thread_auto_follow"], false);

    let fetched = crate::preferences::get(&pool, fx.user1).await.unwrap();
    assert_eq!(fetched.data, second.data);
}

#[tokio::test]
async fn user_preferences_are_isolated() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, false).await;

    crate::preferences::patch(
        &pool,
        fx.user1,
        &json!({ "theme": "dark", "notify_level": "all" }),
    )
    .await
    .unwrap();

    let other = crate::preferences::get(&pool, fx.user2).await.unwrap();
    assert_eq!(other.data, json!({}));
    assert!(other.updated_at.is_none());
}

#[tokio::test]
async fn user_preferences_reject_oversized_body() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, false).await;

    let oversized = vec![b' '; crate::preferences::MAX_PREFERENCES_BYTES + 1];
    let error = crate::preferences::parse_patch(&oversized).unwrap_err();
    assert_eq!(error.code(), "preferences_too_large");

    let non_object = crate::preferences::parse_patch(br#"["not","an","object"]"#).unwrap_err();
    assert_eq!(non_object.code(), "invalid_preferences");

    // The user still has no row after rejected requests.
    let preferences = crate::preferences::get(&pool, fx.user1).await.unwrap();
    assert_eq!(preferences.data, json!({}));
}

#[tokio::test]
async fn channel_notification_set_requires_membership() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, false).await;

    let outsider = db::set_channel_notification_level(&pool, fx.channel, fx.user2, "none")
        .await
        .unwrap();
    assert!(!outsider);

    let member = db::set_channel_notification_level(&pool, fx.channel, fx.user1, "none")
        .await
        .unwrap();
    assert!(member);
}

#[tokio::test]
async fn channel_notification_none_persists_and_lists() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, false).await;

    let inherited = db::channel_notification_preferences(&pool, fx.workspace, fx.user1)
        .await
        .unwrap();
    assert!(inherited.is_empty());

    db::set_channel_notification_level(&pool, fx.channel, fx.user1, "none")
        .await
        .unwrap();
    let overrides = db::channel_notification_preferences(&pool, fx.workspace, fx.user1)
        .await
        .unwrap();
    assert_eq!(overrides.len(), 1);
    assert_eq!(overrides[0].channel_id, fx.channel);
    assert_eq!(overrides[0].channel_name, "general");
    assert_eq!(overrides[0].kind, "public");
    assert_eq!(overrides[0].notify_level, "none");

    // Setting the default removes the row from the override list.
    db::set_channel_notification_level(&pool, fx.channel, fx.user1, "inherit")
        .await
        .unwrap();
    let reset = db::channel_notification_preferences(&pool, fx.workspace, fx.user1)
        .await
        .unwrap();
    assert!(reset.is_empty());
}

#[tokio::test]
async fn channel_notification_invalid_level_is_rejected() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, false).await;

    for level in ["all", "mentions", "none", "inherit"] {
        assert!(db::valid_notify_level(level), "{level} should be valid");
    }
    assert!(!db::valid_notify_level("none-ish"));
    assert!(!db::valid_notify_level(""));
    assert!(!db::valid_notify_level("ALL"));

    // A rejected request must not create an override row.
    let overrides = db::channel_notification_preferences(&pool, fx.workspace, fx.user1)
        .await
        .unwrap();
    assert!(overrides.is_empty());
}

#[tokio::test]
async fn channel_notification_is_isolated() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    db::set_channel_notification_level(&pool, fx.channel, fx.user1, "all")
        .await
        .unwrap();

    let other = db::channel_notification_preferences(&pool, fx.workspace, fx.user2)
        .await
        .unwrap();
    assert!(other.is_empty());

    let mine = db::channel_notification_preferences(&pool, fx.workspace, fx.user1)
        .await
        .unwrap();
    assert_eq!(mine.len(), 1);
    assert_eq!(mine[0].notify_level, "all");
}

#[tokio::test]
async fn create_channel_defaults_creator_notify_level_to_all() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, false).await;

    let public_ch = db::create_channel(&pool, fx.workspace, fx.user1, "ops-pub", "", "public")
        .await
        .unwrap();
    let private_ch = db::create_channel(&pool, fx.workspace, fx.user1, "ops-priv", "", "private")
        .await
        .unwrap();

    let creator_prefs = db::channel_notification_preferences(&pool, fx.workspace, fx.user1)
        .await
        .unwrap();
    let pub_pref = creator_prefs
        .iter()
        .find(|p| p.channel_id == public_ch.id)
        .expect("public channel should default to explicit all override");
    let priv_pref = creator_prefs
        .iter()
        .find(|p| p.channel_id == private_ch.id)
        .expect("private channel should default to explicit all override");
    assert_eq!(pub_pref.notify_level, "all");
    assert_eq!(priv_pref.notify_level, "all");

    // Other members joining or added later still inherit their own preference.
    db::join_public_channel(&pool, public_ch.id, fx.user2)
        .await
        .unwrap();
    db::add_channel_member(&pool, private_ch.id, fx.user2, fx.user1)
        .await
        .unwrap();
    let other_prefs = db::channel_notification_preferences(&pool, fx.workspace, fx.user2)
        .await
        .unwrap();
    assert!(other_prefs.is_empty());

    // Creator can still change or reset the newly created channel's notify level.
    assert!(
        db::set_channel_notification_level(&pool, public_ch.id, fx.user1, "none")
            .await
            .unwrap()
    );
    assert!(
        db::set_channel_notification_level(&pool, private_ch.id, fx.user1, "inherit")
            .await
            .unwrap()
    );
    let updated = db::channel_notification_preferences(&pool, fx.workspace, fx.user1)
        .await
        .unwrap();
    assert_eq!(updated.len(), 1);
    assert_eq!(updated[0].channel_id, public_ch.id);
    assert_eq!(updated[0].notify_level, "none");
}

#[tokio::test]
async fn default_workspace_channel_defaults_creator_notify_level_to_all() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();

    let (user, workspace) =
        db::create_user_with_workspace(&pool, "starter@test.local", "password123", "Starter")
            .await
            .unwrap();
    let channels = db::channels_for_user(&pool, workspace.id, user.id)
        .await
        .unwrap();
    let general = channels
        .iter()
        .find(|ch| ch.name == "general")
        .expect("default workspace should create general channel");

    let prefs = db::channel_notification_preferences(&pool, workspace.id, user.id)
        .await
        .unwrap();
    let general_pref = prefs
        .iter()
        .find(|p| p.channel_id == general.id)
        .expect("default workspace channel should default creator notify_level to all");
    assert_eq!(general_pref.notify_level, "all");
}

#[tokio::test]
async fn thread_follow_is_idempotent() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let (root, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({"text": "root"}),
        None,
    )
    .await
    .unwrap();

    messages::follow_thread(&pool, fx.user2, root.id)
        .await
        .unwrap();
    messages::follow_thread(&pool, fx.user2, root.id)
        .await
        .unwrap();
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM thread_follows WHERE user_id = $1 AND root_message_id = $2",
    )
    .bind(fx.user2)
    .bind(root.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count, 1);
    assert!(
        messages::is_thread_followed(&pool, fx.user2, root.id)
            .await
            .unwrap()
    );

    messages::unfollow_thread(&pool, fx.user2, root.id)
        .await
        .unwrap();
    messages::unfollow_thread(&pool, fx.user2, root.id)
        .await
        .unwrap();
    assert!(
        !messages::is_thread_followed(&pool, fx.user2, root.id)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn thread_auto_follows_root_reply_and_mentions() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let (root, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({"text": "kickoff"}),
        None,
    )
    .await
    .unwrap();
    assert!(
        messages::is_thread_followed(&pool, fx.user1, root.id)
            .await
            .unwrap(),
        "root sender auto-follows"
    );

    messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({"text": "replying"}),
        Some(root.id),
    )
    .await
    .unwrap();
    assert!(
        messages::is_thread_followed(&pool, fx.user2, root.id)
            .await
            .unwrap(),
        "replier auto-follows"
    );

    // A mention in a new root auto-follows the mentioned user even without a
    // reply yet.
    let (mentioned_root, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({"text": "@Bob please review"}),
        None,
    )
    .await
    .unwrap();
    assert!(
        messages::is_thread_followed(&pool, fx.user2, mentioned_root.id)
            .await
            .unwrap(),
        "mentioned user auto-follows"
    );
}

#[tokio::test]
async fn thread_auto_follow_can_be_disabled() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    crate::preferences::patch(&pool, fx.user1, &json!({ "thread_auto_follow": false }))
        .await
        .unwrap();

    let (root, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({"text": "root without follow"}),
        None,
    )
    .await
    .unwrap();
    assert!(
        !messages::is_thread_followed(&pool, fx.user1, root.id)
            .await
            .unwrap()
    );

    messages::follow_thread(&pool, fx.user1, root.id)
        .await
        .unwrap();
    assert!(
        messages::is_thread_followed(&pool, fx.user1, root.id)
            .await
            .unwrap(),
        "manual follow still works"
    );
}

#[tokio::test]
async fn thread_follow_requires_membership_and_root() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, false).await;
    let (root, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({"text": "root"}),
        None,
    )
    .await
    .unwrap();

    let outsider = messages::follow_thread(&pool, fx.user2, root.id)
        .await
        .unwrap_err();
    assert_eq!(outsider.code(), "not_found");

    let (reply, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({"text": "reply"}),
        Some(root.id),
    )
    .await
    .unwrap();
    let not_root = messages::follow_thread(&pool, fx.user1, reply.id)
        .await
        .unwrap_err();
    assert_eq!(not_root.code(), "not_thread_root");
}

#[tokio::test]
async fn thread_summaries_report_following() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let (root, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({"text": "root"}),
        None,
    )
    .await
    .unwrap();
    messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({"text": "reply"}),
        Some(root.id),
    )
    .await
    .unwrap();

    // The root sender auto-followed; unfollow to observe both states.
    messages::unfollow_thread(&pool, fx.user1, root.id)
        .await
        .unwrap();
    let unfollowed = messages::list_threads(&pool, fx.user1).await.unwrap();
    assert_eq!(unfollowed.len(), 1);
    assert!(!unfollowed[0].following);

    messages::follow_thread(&pool, fx.user1, root.id)
        .await
        .unwrap();
    let followed = messages::list_threads(&pool, fx.user1).await.unwrap();
    assert_eq!(followed.len(), 1);
    assert!(followed[0].following);
}

#[tokio::test]
async fn user_profile_display_name_updates() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, false).await;

    assert_eq!(db::normalize_display_name("  Alice  ").unwrap(), "Alice");
    assert_eq!(
        db::normalize_display_name("").unwrap_err().code(),
        "display_name_empty"
    );
    assert_eq!(
        db::normalize_display_name("   ").unwrap_err().code(),
        "display_name_empty"
    );
    assert_eq!(
        db::normalize_display_name(&"x".repeat(41))
            .unwrap_err()
            .code(),
        "display_name_length"
    );

    let updated = db::update_user_profile(&pool, fx.user1, Some("Alice Updated"), None)
        .await
        .unwrap();
    assert_eq!(updated.display_name, "Alice Updated");
    assert!(updated.avatar_file_id.is_none());
    assert!(updated.title.is_none());

    // Setting a title persists and is preserved when a subsequent update omits title.
    let with_title = db::update_user_profile_with_max_avatar(
        &pool,
        fx.user1,
        None,
        None,
        Some(Some("Design System")),
        2 * 1024 * 1024,
    )
    .await
    .unwrap();
    assert_eq!(with_title.title.as_deref(), Some("Design System"));

    let renamed = db::update_user_profile(&pool, fx.user1, Some("Alice Again"), None)
        .await
        .unwrap();
    assert_eq!(renamed.display_name, "Alice Again");
    assert_eq!(renamed.title.as_deref(), Some("Design System"));

    let cleared = db::update_user_profile_with_max_avatar(
        &pool,
        fx.user1,
        None,
        None,
        Some(None),
        2 * 1024 * 1024,
    )
    .await
    .unwrap();
    assert!(cleared.title.is_none());
}

#[tokio::test]
async fn avatar_metadata_and_visibility() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, false).await;

    assert!(files::validate_avatar_metadata("image/png", 1024, true).is_ok());
    assert_eq!(
        files::validate_avatar_metadata("image/png", 1024, false)
            .unwrap_err()
            .code(),
        "avatar_not_uploaded"
    );
    assert_eq!(
        files::validate_avatar_metadata("image/gif", 1024, true)
            .unwrap_err()
            .code(),
        "avatar_type_unsupported"
    );
    assert_eq!(
        files::validate_avatar_metadata("image/png", files::MAX_AVATAR_SIZE + 1, true)
            .unwrap_err()
            .code(),
        "avatar_too_large"
    );

    let avatar = files::create_file(
        &pool,
        fx.workspace,
        fx.user1,
        "avatar.png",
        "image/png",
        1024,
        "",
    )
    .await
    .unwrap();
    sqlx::query("UPDATE files SET uploaded_at = now() WHERE id = $1")
        .bind(avatar.id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE users SET avatar_file_id = $2 WHERE id = $1")
        .bind(fx.user1)
        .bind(avatar.id)
        .execute(&pool)
        .await
        .unwrap();

    // Owner can always read their own avatar.
    let self_downloaded = files::file_for_download(&pool, avatar.id, fx.user1)
        .await
        .unwrap();
    assert_eq!(self_downloaded.id, avatar.id);

    // user2 is a workspace member (not a channel member), so user1's avatar is readable,
    // while unshared workspace attachments remain forbidden.
    let member_downloaded = files::file_for_download(&pool, avatar.id, fx.user2)
        .await
        .unwrap();
    assert_eq!(member_downloaded.id, avatar.id);

    let attachment = files::create_file(
        &pool,
        fx.workspace,
        fx.user1,
        "doc.txt",
        "text/plain",
        4,
        "",
    )
    .await
    .unwrap();
    sqlx::query("UPDATE files SET uploaded_at = now() WHERE id = $1")
        .bind(attachment.id)
        .execute(&pool)
        .await
        .unwrap();
    let denied = files::file_for_download(&pool, attachment.id, fx.user2).await;
    assert_eq!(denied.unwrap_err().code(), "forbidden");

    // A genuinely unrelated tenant user (shares ZERO workspaces with user1) MUST be denied!
    let outsider = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, email, display_name, password_hash)
         VALUES ($1, $2, 'Outsider', 'hash')",
    )
    .bind(outsider)
    .bind(format!("outsider-{outsider}@example.com"))
    .execute(&pool)
    .await
    .unwrap();
    let outsider_denied = files::file_for_download(&pool, avatar.id, outsider).await;
    assert_eq!(outsider_denied.unwrap_err().code(), "forbidden");

    // Once user1 and outsider share another active workspace `shared_ws` (even though outsider
    // is STILL NOT a member of `fx.workspace` where `avatar.png` was uploaded), outsider CAN
    // read user1's avatar, while ordinary attachments in `fx.workspace` remain strictly forbidden.
    let shared_ws =
        db::create_workspace_for_user(&pool, fx.user1, "Shared Team", "general", false, 10)
            .await
            .unwrap();
    db::add_workspace_member(&pool, shared_ws.id, outsider, fx.user1)
        .await
        .unwrap();
    let cross_ws_downloaded = files::file_for_download(&pool, avatar.id, outsider)
        .await
        .unwrap();
    assert_eq!(cross_ws_downloaded.id, avatar.id);
    let cross_ws_attach_denied = files::file_for_download(&pool, attachment.id, outsider).await;
    assert_eq!(cross_ws_attach_denied.unwrap_err().code(), "forbidden");

    // After outsider is deactivated in the only shared workspace, avatar access is immediately revoked.
    db::deactivate_workspace_member(&pool, shared_ws.id, outsider, fx.user1)
        .await
        .unwrap();
    let revoked_denied = files::file_for_download(&pool, avatar.id, outsider).await;
    assert_eq!(revoked_denied.unwrap_err().code(), "forbidden");
}

#[tokio::test]
async fn revoked_workspace_member_cannot_promote_download_or_delete_workspace_avatar() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;

    // Member uploads two <=2MB images in the workspace: one active avatar, one
    // confidential image they might try to promote after removal.
    let active_avatar = files::create_file(
        &pool,
        fx.workspace,
        fx.user2,
        "me.png",
        "image/png",
        512,
        "",
    )
    .await
    .unwrap();
    let secret_img = files::create_file(
        &pool,
        fx.workspace,
        fx.user2,
        "board-slide.png",
        "image/png",
        1024,
        "",
    )
    .await
    .unwrap();
    sqlx::query("UPDATE files SET uploaded_at = now() WHERE id = ANY($1)")
        .bind(vec![active_avatar.id, secret_img.id])
        .execute(&pool)
        .await
        .unwrap();

    files::avatar_file_for_user(&pool, active_avatar.id, fx.user2)
        .await
        .unwrap();
    db::update_user_profile(&pool, fx.user2, None, Some(active_avatar.id))
        .await
        .unwrap();

    // Owner removes user2 from the workspace.
    db::remove_workspace_member(&pool, fx.workspace, fx.user2, fx.user1)
        .await
        .unwrap();

    // Active avatar tied to the former workspace is cleared automatically.
    let user2 = db::find_user_by_id(&pool, fx.user2).await.unwrap().unwrap();
    assert_eq!(user2.avatar_file_id, None);

    // Former member cannot promote, download, or delete either workspace file.
    assert!(matches!(
        files::avatar_file_for_user(&pool, secret_img.id, fx.user2).await,
        Err(ApiError::Forbidden)
    ));
    assert!(matches!(
        files::file_for_download(&pool, secret_img.id, fx.user2).await,
        Err(ApiError::Forbidden)
    ));
    assert!(matches!(
        files::delete_file(&pool, secret_img.id, fx.user2).await,
        Err(ApiError::Forbidden)
    ));
    assert!(matches!(
        files::delete_file(&pool, active_avatar.id, fx.user2).await,
        Err(ApiError::Forbidden)
    ));
}

#[test]
fn password_validation_enforces_char_min_and_byte_max() {
    // 3 CJK chars = 9 UTF-8 bytes; must still be rejected as < 8 characters.
    assert_eq!(
        crate::auth::validate_new_password("密码一")
            .unwrap_err()
            .code(),
        "password_too_short"
    );
    let oversized = "a".repeat(crate::auth::MAX_PASSWORD_BYTES + 1);
    assert_eq!(
        crate::auth::validate_new_password(&oversized)
            .unwrap_err()
            .code(),
        "password_too_long"
    );
    assert!(!crate::auth::verify_password(
        &oversized,
        "$argon2id$v=19$invalid"
    ));
}

#[tokio::test]
async fn member_status_is_exposed() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    crate::preferences::patch(
        &pool,
        fx.user1,
        &json!({"status": {"emoji": "💤", "text": "Focus", "expires_at": null}}),
    )
    .await
    .unwrap();

    let members = db::workspace_members_info(&pool, fx.workspace, fx.user1)
        .await
        .unwrap();
    let member = members.iter().find(|row| row.0 == fx.user1).unwrap();
    assert_eq!(
        member
            .4
            .as_ref()
            .and_then(|status| status.get("text"))
            .and_then(serde_json::Value::as_str),
        Some("Focus")
    );

    let participants = db::channel_participants(&pool, fx.channel).await.unwrap();
    let participant = participants.iter().find(|row| row.id == fx.user1).unwrap();
    assert_eq!(
        participant
            .status
            .as_ref()
            .and_then(|status| status.get("text"))
            .and_then(serde_json::Value::as_str),
        Some("Focus")
    );
}

#[tokio::test]
async fn change_password_bumps_token_version() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    use crate::auth::{authenticated_user_id, hash_password, issue_token};

    let fx = setup(&pool, false).await;
    let old_hash = hash_password("old-password").unwrap();
    sqlx::query("UPDATE users SET password_hash = $2 WHERE id = $1")
        .bind(fx.user1)
        .bind(&old_hash)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        db::password_hash_for_user(&pool, fx.user1)
            .await
            .unwrap()
            .as_deref(),
        Some(old_hash.as_str())
    );

    let secret = "test-secret";
    let old_token = issue_token(secret, fx.user1, 0).unwrap();
    let new_hash = hash_password("new-password").unwrap();
    let (version, _issued) = db::change_password(
        &pool,
        fx.user1,
        0,
        &old_hash,
        &new_hash,
        None,
        secret,
        3600,
        30,
        true,
        &crate::auth::SessionMetadata::default(),
    )
    .await
    .unwrap();
    assert_eq!(version, 1);

    assert!(
        authenticated_user_id(&pool, secret, &old_token)
            .await
            .is_err(),
        "old token must be invalid after a password change"
    );
    let new_token = issue_token(secret, fx.user1, version).unwrap();
    assert_eq!(
        authenticated_user_id(&pool, secret, &new_token)
            .await
            .unwrap(),
        fx.user1
    );
}

/// Adds a throwaway member to a workspace and returns its user id.
async fn add_test_member(pool: &PgPool, workspace: Uuid, role: &str) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, email, display_name, password_hash)
         VALUES ($1, $2, $3, 'test-only')",
    )
    .bind(id)
    .bind(format!("{id}@test.local"))
    .bind(format!("Member {role}"))
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO memberships (workspace_id, user_id, role)
         VALUES ($1, $2, $3)",
    )
    .bind(workspace)
    .bind(id)
    .bind(role)
    .execute(pool)
    .await
    .unwrap();
    id
}

#[tokio::test]
async fn workspace_role_permissions_follow_owner_admin_member_matrix() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let third = add_test_member(&pool, fx.workspace, "member").await;

    // A member cannot change anyone.
    let denied = db::set_workspace_role(&pool, fx.workspace, fx.user2, third, "admin").await;
    assert!(matches!(denied, Err(ApiError::Forbidden)));

    // Owner promotes a member to admin.
    db::set_workspace_role(&pool, fx.workspace, third, fx.user1, "admin")
        .await
        .unwrap();
    assert_eq!(
        db::workspace_role(&pool, fx.workspace, third)
            .await
            .unwrap(),
        Some("admin".to_string())
    );

    // Admin may promote a member.
    let fourth = add_test_member(&pool, fx.workspace, "member").await;
    db::set_workspace_role(&pool, fx.workspace, fourth, third, "admin")
        .await
        .unwrap();

    // Admin cannot touch the owner or another admin.
    assert!(matches!(
        db::set_workspace_role(&pool, fx.workspace, fx.user1, third, "member").await,
        Err(ApiError::Forbidden)
    ));
    db::set_workspace_role(&pool, fx.workspace, fourth, fx.user1, "admin")
        .await
        .unwrap();
    assert!(matches!(
        db::set_workspace_role(&pool, fx.workspace, fourth, third, "member").await,
        Err(ApiError::Forbidden)
    ));

    // Nobody can change their own role.
    assert!(matches!(
        db::set_workspace_role(&pool, fx.workspace, fx.user1, fx.user1, "admin").await,
        Err(ApiError::BadRequest { code, .. }) if code == "cannot_change_own_role"
    ));
}

#[tokio::test]
async fn last_owner_can_only_be_demoted_while_another_owner_remains() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let second_owner = add_test_member(&pool, fx.workspace, "owner").await;

    // With two owners the first may demote the second.
    db::set_workspace_role(&pool, fx.workspace, second_owner, fx.user1, "admin")
        .await
        .unwrap();
    assert_eq!(
        db::workspace_role(&pool, fx.workspace, second_owner)
            .await
            .unwrap(),
        Some("admin".to_string())
    );

    // The remaining owner cannot demote themselves, which also guarantees a
    // workspace never ends up with zero owners.
    let last = db::set_workspace_role(&pool, fx.workspace, fx.user1, fx.user1, "member").await;
    assert!(matches!(
        last,
        Err(ApiError::BadRequest { code, .. }) if code == "cannot_change_own_role"
    ));

    // And an owner can never be removed.
    let removed = db::remove_workspace_member(&pool, fx.workspace, fx.user1, second_owner).await;
    assert!(matches!(
        removed,
        Err(ApiError::BadRequest { code, .. }) if code == "owner_immutable"
    ));
}

#[tokio::test]
async fn owners_and_admins_can_remove_members_but_members_cannot() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let third = add_test_member(&pool, fx.workspace, "member").await;

    // A regular member cannot remove anyone.
    let denied = db::remove_workspace_member(&pool, fx.workspace, third, fx.user2).await;
    assert!(matches!(denied, Err(ApiError::Forbidden)));

    // Owner removes a member.
    db::remove_workspace_member(&pool, fx.workspace, fx.user2, fx.user1)
        .await
        .unwrap();
    assert_eq!(
        db::workspace_role(&pool, fx.workspace, fx.user2)
            .await
            .unwrap(),
        None
    );

    // Admin removes a member.
    let fourth = add_test_member(&pool, fx.workspace, "member").await;
    let admin = add_test_member(&pool, fx.workspace, "admin").await;
    let removed = db::remove_workspace_member(&pool, fx.workspace, fourth, admin).await;
    assert!(removed.is_ok());
}

async fn add_test_user(pool: &PgPool) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, email, display_name, password_hash)
         VALUES ($1, $2, $3, 'test-only')",
    )
    .bind(id)
    .bind(format!("{id}@test.local"))
    .bind(format!("User {}", &id.simple().to_string()[..6]))
    .execute(pool)
    .await
    .unwrap();
    id
}

#[tokio::test]
async fn workspace_invites_store_hashes_and_require_management_role() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let (code, invite) = invites::create(&pool, fx.workspace, fx.user1, None)
        .await
        .unwrap();
    assert_eq!(code.len(), invites::INVITE_CODE_LEN);
    assert_eq!(
        code.len(),
        8,
        "invite code must be a crisp 8-char unambiguous short code"
    );
    assert!(
        code.chars()
            .all(|value| b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789".contains(&(value as u8))),
        "code must avoid ambiguous characters: {code}"
    );
    // Dashed/spaced display form (XXXX-XXXX) must normalize cleanly to the canonical hash.
    let formatted = invites::format_display_code(&code);
    assert_eq!(formatted.len(), 9);
    assert_eq!(invites::normalize_code(&formatted), code);
    assert_eq!(invites::code_hash(&formatted), invites::code_hash(&code));

    let row: (String, i32, i32) = sqlx::query_as(
        "SELECT code_hash, used_count, max_uses FROM workspace_invites WHERE id = $1",
    )
    .bind(invite.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_ne!(row.0, code);
    assert_eq!(row.0.len(), 64);
    assert_eq!(row.1, 0);
    assert_eq!(row.2, 20);

    let listed = invites::list(&pool, fx.workspace, fx.user1).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, invite.id);
    assert_eq!(listed[0].creator_name.as_deref(), Some("Alice"));

    // Members cannot create or list invites.
    assert!(matches!(
        invites::create(&pool, fx.workspace, fx.user2, None).await,
        Err(ApiError::Forbidden)
    ));
    assert!(matches!(
        invites::list(&pool, fx.workspace, fx.user2).await,
        Err(ApiError::Forbidden)
    ));
}

#[tokio::test]
async fn workspace_invite_accept_is_idempotent_and_adds_public_channels() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let outsider = add_test_user(&pool).await;
    let (code, invite) = invites::create(&pool, fx.workspace, fx.user1, None)
        .await
        .unwrap();

    let (workspace, joined) = invites::accept(&pool, &code, outsider, None).await.unwrap();
    assert!(joined);
    assert_eq!(workspace.id, fx.workspace);
    assert_eq!(
        db::workspace_role(&pool, fx.workspace, outsider)
            .await
            .unwrap(),
        Some("member".to_string())
    );
    let channels: (i64,) =
        sqlx::query_as("SELECT count(*) FROM channel_members WHERE user_id = $1")
            .bind(outsider)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(channels.0, 1, "invite accept joins public channels");

    // Accepting again is a no-op and does not consume another use.
    let (_, joined_again) = invites::accept(&pool, &code, outsider, None).await.unwrap();
    assert!(!joined_again);
    let used: (i32,) = sqlx::query_as("SELECT used_count FROM workspace_invites WHERE id = $1")
        .bind(invite.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(used.0, 1);

    let actions: Vec<(String,)> =
        sqlx::query_as("SELECT action FROM audit_logs WHERE workspace_id = $1 ORDER BY id")
            .bind(fx.workspace)
            .fetch_all(&pool)
            .await
            .unwrap();
    let actions: Vec<&str> = actions.iter().map(|row| row.0.as_str()).collect();
    assert!(actions.contains(&"workspace.invite_created"));
    assert!(actions.contains(&"workspace.invite_accepted"));
}

#[tokio::test]
async fn workspace_invite_errors_cover_expired_revoked_exhausted_and_missing() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let outsider = add_test_user(&pool).await;

    let (expired_code, expired) = invites::create(&pool, fx.workspace, fx.user1, None)
        .await
        .unwrap();
    invites::set_expiry_for_test(&pool, expired.id, Utc::now() - Duration::hours(1))
        .await
        .unwrap();
    assert!(matches!(
        invites::accept(&pool, &expired_code, outsider, None).await,
        Err(ApiError::BadRequest { code, .. }) if code == "invite_expired"
    ));

    let (revoked_code, revoked) = invites::create(&pool, fx.workspace, fx.user1, None)
        .await
        .unwrap();
    invites::revoke(&pool, fx.workspace, revoked.id, fx.user1, None)
        .await
        .unwrap();
    assert!(matches!(
        invites::accept(&pool, &revoked_code, outsider, None).await,
        Err(ApiError::BadRequest { code, .. }) if code == "invite_revoked"
    ));
    assert!(matches!(
        invites::revoke(&pool, fx.workspace, Uuid::new_v4(), fx.user1, None).await,
        Err(ApiError::BadRequest { code, .. }) if code == "invite_not_found"
    ));

    let (exhausted_code, exhausted) = invites::create(&pool, fx.workspace, fx.user1, None)
        .await
        .unwrap();
    sqlx::query("UPDATE workspace_invites SET max_uses = 1, used_count = 1 WHERE id = $1")
        .bind(exhausted.id)
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        invites::accept(&pool, &exhausted_code, outsider, None).await,
        Err(ApiError::BadRequest { code, .. }) if code == "invite_exhausted"
    ));

    assert!(matches!(
        invites::accept(&pool, "ZZZZZZZZ", outsider, None).await,
        Err(ApiError::BadRequest { code, .. }) if code == "invite_not_found"
    ));

    let actions: Vec<(String,)> =
        sqlx::query_as("SELECT action FROM audit_logs WHERE workspace_id = $1 ORDER BY id")
            .bind(fx.workspace)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert!(
        actions
            .iter()
            .any(|row| row.0 == "workspace.invite_revoked")
    );
}

#[tokio::test]
async fn kicked_creator_loses_private_channel_management_and_direct_channels_are_immutable() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let secret = db::create_channel(
        &pool,
        fx.workspace,
        fx.user2,
        "secret-ops",
        "confidential",
        "private",
    )
    .await
    .unwrap();
    db::add_channel_member(&pool, secret.id, fx.user1, fx.user2)
        .await
        .unwrap();

    // Workspace owner removes the creator from the private channel while the
    // creator remains a workspace member.
    db::remove_channel_member(&pool, secret.id, fx.user2, fx.user1)
        .await
        .unwrap();

    let brief = db::channel_brief(&pool, secret.id).await.unwrap();
    assert!(matches!(
        crate::api::ensure_channel_manager(&pool, &brief, fx.user2).await,
        Err(ApiError::Forbidden)
    ));
    assert!(matches!(
        db::add_channel_member(&pool, secret.id, fx.user2, fx.user2).await,
        Err(ApiError::Forbidden)
    ));
    assert!(matches!(
        db::remove_channel_member(&pool, secret.id, fx.user1, fx.user2).await,
        Err(ApiError::Forbidden)
    ));

    // Deleting the channel returns its former members so `channel.revoked` can be sent.
    let former_members = db::delete_channel_row(&pool, secret.id, fx.user1)
        .await
        .unwrap();
    assert_eq!(former_members, vec![fx.user1]);

    // Direct channels are immutable for both PATCH and DELETE.
    let dm = db::create_direct_channel(&pool, fx.workspace, fx.user1, &[fx.user2])
        .await
        .unwrap();
    assert!(matches!(
        db::update_channel_row(&pool, dm.id, fx.user1, Some("renamed"), Some("topic"), None).await,
        Err(ApiError::BadRequest { code, .. }) if code == "direct_channel_immutable"
    ));
    assert!(matches!(
        db::delete_channel_row(&pool, dm.id, fx.user1).await,
        Err(ApiError::BadRequest { code, .. }) if code == "direct_channel_immutable"
    ));
}

#[tokio::test]
async fn workspace_member_removal_serializes_avatar_and_enforces_admin_hierarchy() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let admin_a = add_test_member(&pool, fx.workspace, "admin").await;
    let admin_b = add_test_member(&pool, fx.workspace, "admin").await;

    // Admins cannot remove peer admins, themselves, or owners.
    assert!(matches!(
        db::remove_workspace_member(&pool, fx.workspace, admin_b, admin_a).await,
        Err(ApiError::Forbidden)
    ));
    assert!(matches!(
        db::remove_workspace_member(&pool, fx.workspace, admin_a, admin_a).await,
        Err(ApiError::Forbidden)
    ));
    assert!(matches!(
        db::remove_workspace_member(&pool, fx.workspace, fx.user1, admin_a).await,
        Err(ApiError::BadRequest { code, .. }) if code == "owner_immutable"
    ));

    // Two owners concurrently demoting each other must serialize without a 40P01 deadlock.
    let second_owner = add_test_member(&pool, fx.workspace, "owner").await;
    let (demote_first, demote_second) = tokio::join!(
        db::set_workspace_role(&pool, fx.workspace, second_owner, fx.user1, "admin"),
        db::set_workspace_role(&pool, fx.workspace, fx.user1, second_owner, "admin"),
    );
    let successes = usize::from(demote_first.is_ok()) + usize::from(demote_second.is_ok());
    assert_eq!(successes, 1, "exactly one owner demotion must succeed");
    assert!(
        !matches!(demote_first, Err(ApiError::Internal(_)))
            && !matches!(demote_second, Err(ApiError::Internal(_))),
        "concurrent owner demotions must not fail with an internal deadlock"
    );

    // Concurrent avatar promotion and workspace member removal serialize on `memberships`.
    let avatar = files::create_file(
        &pool,
        fx.workspace,
        fx.user2,
        "avatar.png",
        "image/png",
        512,
        "",
    )
    .await
    .unwrap();
    sqlx::query("UPDATE files SET uploaded_at = now() WHERE id = $1")
        .bind(avatar.id)
        .execute(&pool)
        .await
        .unwrap();

    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM memberships WHERE workspace_id = $1 AND user_id = $2 FOR UPDATE")
        .bind(fx.workspace)
        .bind(fx.user2)
        .execute(&mut *tx)
        .await
        .unwrap();

    let task_pool = pool.clone();
    let user2 = fx.user2;
    let avatar_id = avatar.id;
    let promote_task = tokio::spawn(async move {
        db::update_user_profile(&task_pool, user2, None, Some(avatar_id)).await
    });
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert!(
        !promote_task.is_finished(),
        "avatar update must wait on the locked workspace membership row"
    );

    sqlx::query("DELETE FROM memberships WHERE workspace_id = $1 AND user_id = $2")
        .bind(fx.workspace)
        .bind(fx.user2)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let promote_res = promote_task.await.unwrap();
    assert!(matches!(promote_res, Err(ApiError::Forbidden)));
    let stored = db::find_user_by_id(&pool, fx.user2).await.unwrap().unwrap();
    assert_eq!(stored.avatar_file_id, None);
}

#[tokio::test]
async fn non_boolean_thread_auto_follow_preference_defaults_safely() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    for invalid in [
        json!("yes"),
        json!(1),
        json!({ "nested": true }),
        json!(null),
    ] {
        crate::preferences::patch(&pool, fx.user1, &json!({ "thread_auto_follow": invalid }))
            .await
            .unwrap();
        let (msg, created) = messages::create_message(
            &pool,
            fx.channel,
            fx.user1,
            Uuid::new_v4(),
            json!({ "text": "survives non-boolean preference" }),
            None,
        )
        .await
        .unwrap();
        assert!(created);
        assert!(
            messages::is_thread_followed(&pool, fx.user1, msg.id)
                .await
                .unwrap()
        );
    }
}

#[tokio::test]
async fn concurrent_invite_accepts_only_increment_used_count_when_membership_created() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let outsider = add_test_user(&pool).await;
    let (code_a, invite_a) = invites::create(&pool, fx.workspace, fx.user1, None)
        .await
        .unwrap();
    let (code_b, invite_b) = invites::create(&pool, fx.workspace, fx.user1, None)
        .await
        .unwrap();

    let (res_a, res_b) = tokio::join!(
        invites::accept(&pool, &code_a, outsider, None),
        invites::accept(&pool, &code_b, outsider, None),
    );
    let (_, joined_a) = res_a.unwrap();
    let (_, joined_b) = res_b.unwrap();
    assert_eq!(
        usize::from(joined_a) + usize::from(joined_b),
        1,
        "exactly one concurrent invite accept may report joined=true"
    );

    let (total_used,): (i64,) = sqlx::query_as(
        "SELECT COALESCE(SUM(used_count), 0) FROM workspace_invites WHERE id = ANY($1)",
    )
    .bind(vec![invite_a.id, invite_b.id])
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(total_used, 1, "only one invite use may be consumed");
}

#[tokio::test]
async fn merged_preferences_enforce_total_size_cap() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, false).await;
    let chunk = "x".repeat(15 * 1024);
    for idx in 0..4 {
        crate::preferences::patch(&pool, fx.user1, &json!({ format!("k{idx}"): chunk }))
            .await
            .unwrap();
    }
    let overflow = crate::preferences::patch(&pool, fx.user1, &json!({ "k4": chunk })).await;
    assert!(matches!(
        overflow,
        Err(ApiError::BadRequest { code, .. }) if code == "preferences_too_large"
    ));

    let current = crate::preferences::get(&pool, fx.user1).await.unwrap();
    assert!(current.data.get("k4").is_none());
}

#[tokio::test]
async fn password_change_invalidates_reset_tokens_and_categories_dedup_deterministically() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let (reset_token, _) = crate::email_tokens::create_token(
        &pool,
        fx.user1,
        "reset",
        Duration::minutes(crate::email_tokens::RESET_TTL_MINUTES),
    )
    .await
    .unwrap();
    let (old_tv, old_hash) = db::user_credentials_for_change(&pool, fx.user1)
        .await
        .unwrap()
        .unwrap();
    let new_hash = crate::auth::hash_password("changed-pass-123").unwrap();
    db::change_password(
        &pool,
        fx.user1,
        old_tv,
        &old_hash,
        &new_hash,
        None,
        "test-secret",
        3600,
        30,
        true,
        &crate::auth::SessionMetadata::default(),
    )
    .await
    .unwrap();

    let stale_reset =
        crate::email_tokens::reset_password(&pool, &reset_token, "another-pass-456").await;
    assert!(matches!(
        stale_reset,
        Err(ApiError::BadRequest { code, .. }) if code == "token_invalid"
    ));

    // Create additional channels and verify category assignment + deduplication.
    let ch_b = db::create_channel(&pool, fx.workspace, fx.user1, "beta", "", "public")
        .await
        .unwrap();
    let ch_c = db::create_channel(&pool, fx.workspace, fx.user1, "gamma", "", "public")
        .await
        .unwrap();
    let custom = crate::categories::create_category(&pool, fx.user1, fx.workspace, "Custom")
        .await
        .unwrap();
    let initial = crate::categories::list_categories(&pool, fx.user1, fx.workspace)
        .await
        .unwrap();
    let default_cat = initial.iter().find(|c| c.kind == "channels").unwrap();
    assert_eq!(default_cat.channel_ids, vec![fx.channel, ch_b.id, ch_c.id]);

    // Simulate a duplicate assignment row across two categories and ensure list_categories heals it.
    sqlx::query(
        "INSERT INTO channel_category_items (category_id, channel_id, sort_order)
         VALUES ($1, $2, 0)",
    )
    .bind(custom.id)
    .bind(ch_b.id)
    .execute(&pool)
    .await
    .unwrap();

    let healed = crate::categories::list_categories(&pool, fx.user1, fx.workspace)
        .await
        .unwrap();
    let occurrences: usize = healed
        .iter()
        .flat_map(|cat| cat.channel_ids.iter())
        .filter(|&&id| id == ch_b.id)
        .count();
    assert_eq!(occurrences, 1, "channel must appear in only one category");
}

#[tokio::test]
async fn messages_security_idempotency_attachments_search_and_fetch_membership() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, false).await;
    let client_id = Uuid::new_v4();

    // Create message as user1; user2 is not yet a channel member.
    let (msg, created) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        client_id,
        json!({ "text": "100% done at C:\\logs\\app\\ foo_bar" }),
        None,
    )
    .await
    .unwrap();
    assert!(created);

    // Same-workspace non-channel-member and cross-workspace outsiders both receive uniform `NotFound` (F-3b5a67535f).
    assert!(matches!(
        messages::fetch_message(&pool, msg.id, fx.user2).await,
        Err(ApiError::NotFound)
    ));
    let outsider_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, email, password_hash, display_name) VALUES ($1, 'outsider-l25@example.com', 'pw', 'Outsider')",
    )
    .bind(outsider_id)
    .execute(&pool)
    .await
    .unwrap();
    assert!(matches!(
        messages::fetch_message(&pool, msg.id, outsider_id).await,
        Err(ApiError::NotFound)
    ));

    // Add user2 to the channel and verify M09 cross-user client_msg_id collision is rejected.
    db::add_channel_member(&pool, fx.channel, fx.user2, fx.user1)
        .await
        .unwrap();
    let spoofed_replay = messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        client_id,
        json!({ "text": "hijack" }),
        None,
    )
    .await;
    assert!(matches!(
        spoofed_replay,
        Err(ApiError::Conflict { code, .. }) if code == "client_msg_id_conflict"
    ));

    // M11: ILIKE wildcard escaping & max search query length.
    messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "1000 done fooXbar" }),
        None,
    )
    .await
    .unwrap();

    let pct_hits =
        messages::search_messages(&pool, fx.user1, Some(fx.workspace), None, "100%", 10, 0)
            .await
            .unwrap();
    assert_eq!(pct_hits.total, 1);
    assert_eq!(pct_hits.messages[0].id, msg.id);

    let underscore_hits =
        messages::search_messages(&pool, fx.user1, Some(fx.workspace), None, "foo_bar", 10, 0)
            .await
            .unwrap();
    assert_eq!(underscore_hits.total, 1);
    assert_eq!(underscore_hits.messages[0].id, msg.id);

    let backslash_hits = messages::search_messages(
        &pool,
        fx.user1,
        Some(fx.workspace),
        None,
        "C:\\logs\\app\\",
        10,
        0,
    )
    .await
    .unwrap();
    assert_eq!(backslash_hits.total, 1);
    assert_eq!(backslash_hits.messages[0].id, msg.id);

    let too_long = "q".repeat(messages::MAX_SEARCH_QUERY_CHARS + 1);
    assert!(matches!(
        messages::search_messages(&pool, fx.user1, Some(fx.workspace), None, &too_long, 10, 0).await,
        Err(ApiError::BadRequest { code, .. }) if code == "search_query_too_long"
    ));

    // M09: Soft-deleting the message still allows idempotent replay by the original sender.
    messages::delete_message(&pool, msg.id, fx.user1)
        .await
        .unwrap();
    let (replayed, replayed_created) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        client_id,
        json!({ "text": "100% done at C:\\logs\\app\\ foo_bar" }),
        None,
    )
    .await
    .unwrap();
    assert!(!replayed_created);
    assert_eq!(replayed.id, msg.id);

    // M10: Authoritative attachment metadata from `files` overwrites spoofed client fields.
    let file_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO files
         (id, workspace_id, uploader_id, object_key, name, mime, size, checksum, uploaded_at)
         VALUES ($1, $2, $3, $4, 'report.txt', 'text/plain', 42, 'abc', now())",
    )
    .bind(file_id)
    .bind(fx.workspace)
    .bind(fx.user1)
    .bind(file_id.to_string())
    .execute(&pool)
    .await
    .unwrap();

    let (with_attachment, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": "attached",
            "attachments": [{
                "file_id": file_id,
                "name": "spoofed.png",
                "mime": "image/png",
                "size": 999999
            }]
        }),
        None,
    )
    .await
    .unwrap();
    let att = &with_attachment.body["attachments"][0];
    assert_eq!(att["name"], "report.txt");
    assert_eq!(att["mime"], "text/plain");
    assert_eq!(att["size"], 42);
}

#[tokio::test]
async fn http_and_ws_realtime_fixes_end_to_end() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message as WsMsg;

    let fx = setup(&pool, true).await;
    let redis_url =
        std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6379".to_string());
    let live_redis = if let Ok(redis_client) = redis::Client::open(redis_url.clone()) {
        tokio::time::timeout(
            std::time::Duration::from_millis(500),
            redis::aio::ConnectionManager::new(redis_client),
        )
        .await
        .ok()
        .and_then(Result::ok)
    } else {
        None
    };

    // M08: Fractional token bucket produces sub-window retry_after instead of truncating to 0.
    if let Some(mut redis) = live_redis.clone() {
        let rl_scope = format!("test_frac_{}", Uuid::new_v4());
        let first_rl = crate::ratelimit::check(&mut redis, &rl_scope, "u1", 1, 60)
            .await
            .unwrap();
        assert!(first_rl.allowed);
        let rl_key = format!("rate:{rl_scope}:u1");
        redis::cmd("HSET")
            .arg(&rl_key)
            .arg("tokens")
            .arg("0.75")
            .query_async::<()>(&mut redis)
            .await
            .unwrap();
        let second_rl = crate::ratelimit::check(&mut redis, &rl_scope, "u1", 1, 60)
            .await
            .unwrap();
        assert!(!second_rl.allowed);
        assert!(
            second_rl.retry_after <= 20,
            "fractional tokens=0.75 on 60s window must yield ~15s retry_after, got {}",
            second_rl.retry_after
        );
    }

    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let (hub, _) = tokio::sync::broadcast::channel(256);
    if live_redis.is_some() {
        crate::realtime::spawn_redis_subscriber_with_shutdown(
            redis_url,
            hub.clone(),
            shutdown_rx.clone(),
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    let dir = tempfile::tempdir().unwrap();
    let storage = std::sync::Arc::new(LocalStorage::new(dir.path().to_path_buf()));
    let secret = "integration-test-jwt-secret-32chars!!".to_string();
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        live_redis,
        secret.clone(),
        hub,
        storage,
        "http://127.0.0.1:8091".to_string(),
        true,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let app = crate::api::router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });

    // M01: Revoked token TTL includes 60s JWT validation leeway.
    let token_u1 = crate::auth::issue_token(&secret, fx.user1, 0).unwrap();
    let outsider = add_test_user(&pool).await;
    let token_outsider = crate::auth::issue_token(&secret, outsider, 0).unwrap();

    // Connect outsider over WebSocket before accepting workspace invite (H05).
    let (mut ws, _) = tokio_tungstenite::connect_async(ws_bearer_req(addr, &token_outsider))
        .await
        .unwrap();
    let hello_raw = ws.next().await.unwrap().unwrap().into_text().unwrap();
    let hello: serde_json::Value = serde_json::from_str(&hello_raw).unwrap();
    assert_eq!(hello["type"], "hello");

    let (invite_code, _) = invites::create(&pool, fx.workspace, fx.user1, None)
        .await
        .unwrap();
    let http = reqwest::Client::new();
    let accept_resp = http
        .post(format!("http://{addr}/v1/invites/{invite_code}/accept"))
        .bearer_auth(&token_outsider)
        .send()
        .await
        .unwrap();
    assert_eq!(accept_resp.status(), 200);

    // Outsider's existing WS must immediately receive `channel.granted` and be able to send!
    let mut saw_grant = false;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Some(Ok(WsMsg::Text(frame)))) =
            tokio::time::timeout(std::time::Duration::from_millis(400), ws.next()).await
        {
            let event: serde_json::Value = serde_json::from_str(&frame).unwrap();
            if event["type"] == "channel.granted" && event["channel_id"] == fx.channel.to_string() {
                saw_grant = true;
                break;
            }
        }
    }
    assert!(
        saw_grant,
        "invite accept must push channel.granted to active WS"
    );

    // Verify the active WS also receives workspace-scoped presence updates for the newly joined workspace!
    let mut saw_presence = false;
    state
        .hub
        .send(json!({
            "type": "presence.update",
            "workspace_id": fx.workspace,
            "user_id": fx.user1,
            "status": "online",
            "last_seen": Utc::now(),
        }))
        .unwrap();
    while tokio::time::Instant::now() < deadline {
        if let Ok(Some(Ok(WsMsg::Text(frame)))) =
            tokio::time::timeout(std::time::Duration::from_millis(400), ws.next()).await
        {
            let event: serde_json::Value = serde_json::from_str(&frame).unwrap();
            if event["type"] == "presence.update"
                && event["workspace_id"] == fx.workspace.to_string()
            {
                saw_presence = true;
                break;
            }
        }
    }
    assert!(
        saw_presence,
        "active WS must dynamically subscribe to newly joined workspace presence"
    );

    // C02 HTTP: Direct channel PATCH and DELETE return 400 direct_channel_immutable;
    // deleting a normal channel broadcasts channel.revoked to former members.
    let dm = db::create_direct_channel(&pool, fx.workspace, fx.user1, &[outsider])
        .await
        .unwrap();
    let patch_dm = http
        .patch(format!("http://{addr}/v1/channels/{}", dm.id))
        .bearer_auth(&token_u1)
        .json(&json!({ "topic": "mutate dm" }))
        .send()
        .await
        .unwrap();
    assert_eq!(patch_dm.status(), 400);
    let patch_dm_body: serde_json::Value = patch_dm.json().await.unwrap();
    assert_eq!(patch_dm_body["code"], "direct_channel_immutable");

    let del_dm = http
        .delete(format!("http://{addr}/v1/channels/{}", dm.id))
        .bearer_auth(&token_u1)
        .send()
        .await
        .unwrap();
    assert_eq!(del_dm.status(), 400);
    let del_dm_body: serde_json::Value = del_dm.json().await.unwrap();
    assert_eq!(del_dm_body["code"], "direct_channel_immutable");

    // Default `#general` cannot be deleted, renamed, or made private, though its topic can be edited.
    let del_general = http
        .delete(format!("http://{addr}/v1/channels/{}", fx.channel))
        .bearer_auth(&token_u1)
        .send()
        .await
        .unwrap();
    assert_eq!(del_general.status(), 400);
    let del_general_body: serde_json::Value = del_general.json().await.unwrap();
    assert_eq!(del_general_body["code"], "cannot_delete_general");

    let rename_general = http
        .patch(format!("http://{addr}/v1/channels/{}", fx.channel))
        .bearer_auth(&token_u1)
        .json(&json!({ "name": "general-renamed" }))
        .send()
        .await
        .unwrap();
    assert_eq!(rename_general.status(), 400);
    assert_eq!(
        rename_general.json::<serde_json::Value>().await.unwrap()["code"],
        "cannot_rename_general"
    );

    let priv_general = http
        .patch(format!("http://{addr}/v1/channels/{}", fx.channel))
        .bearer_auth(&token_u1)
        .json(&json!({ "kind": "private" }))
        .send()
        .await
        .unwrap();
    assert_eq!(priv_general.status(), 400);
    assert_eq!(
        priv_general.json::<serde_json::Value>().await.unwrap()["code"],
        "cannot_make_general_private"
    );

    let topic_general = http
        .patch(format!("http://{addr}/v1/channels/{}", fx.channel))
        .bearer_auth(&token_u1)
        .json(&json!({ "topic": "Updated workspace announcement topic" }))
        .send()
        .await
        .unwrap();
    assert_eq!(topic_general.status(), 200);

    // Deleting a non-default channel succeeds and broadcasts `channel.revoked` to former members.
    let deletable = db::create_channel(
        &pool,
        fx.workspace,
        fx.user1,
        "temp-deletable",
        "temporary topic",
        "public",
    )
    .await
    .unwrap();
    db::add_channel_member(&pool, deletable.id, outsider, fx.user1)
        .await
        .unwrap();

    let del_ch = http
        .delete(format!("http://{addr}/v1/channels/{}", deletable.id))
        .bearer_auth(&token_u1)
        .send()
        .await
        .unwrap();
    assert_eq!(del_ch.status(), 200);
    let mut saw_revoked = false;
    let revoke_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    while tokio::time::Instant::now() < revoke_deadline {
        if let Ok(Some(Ok(WsMsg::Text(frame)))) =
            tokio::time::timeout(std::time::Duration::from_millis(400), ws.next()).await
        {
            let event: serde_json::Value = serde_json::from_str(&frame).unwrap();
            if event["type"] == "channel.revoked" && event["channel_id"] == deletable.id.to_string()
            {
                saw_revoked = true;
                break;
            }
        }
    }
    assert!(
        saw_revoked,
        "deleting a channel must broadcast channel.revoked"
    );

    // M02 HTTP: Password reset writes `auth.password_reset` audit log.
    let (reset_tok, _) = crate::email_tokens::create_token(
        &pool,
        fx.user1,
        "reset",
        Duration::minutes(crate::email_tokens::RESET_TTL_MINUTES),
    )
    .await
    .unwrap();
    let reset_resp = http
        .post(format!("http://{addr}/v1/auth/password/reset"))
        .json(&json!({ "token": reset_tok, "password": "reset-password-999" }))
        .send()
        .await
        .unwrap();
    assert_eq!(reset_resp.status(), 200);
    let (reset_logged, reset_ip): (i64, Option<String>) = sqlx::query_as(
        "SELECT count(*), max(ip) FROM audit_logs WHERE actor_id = $1 AND action = 'auth.password_reset'",
    )
    .bind(fx.user1)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(reset_logged, 1);
    assert_eq!(
        reset_ip.as_deref(),
        Some("127.0.0.1"),
        "trust_proxy_headers=true preserves direct trusted peer_ip when no forwarding headers are sent"
    );

    // H01 R2 HTTP: Merged non-UTF-8 client prefix + valid rightmost proxy IP in X-Forwarded-For
    // records the proxy's real client IP, while malformed X-Forwarded-For records NULL instead of peer_ip.
    let fresh_token_u1 = crate::auth::issue_token(&secret, fx.user1, 1).unwrap();
    let xff_merged = reqwest::header::HeaderValue::from_bytes(b"\xff\xfe, 203.0.113.9").unwrap();
    let profile_ok = http
        .patch(format!("http://{addr}/v1/me"))
        .bearer_auth(&fresh_token_u1)
        .header("x-forwarded-for", xff_merged)
        .json(&json!({ "display_name": "Alice Proxy" }))
        .send()
        .await
        .unwrap();
    assert_eq!(profile_ok.status(), 200);

    let xff_bad = reqwest::header::HeaderValue::from_bytes(b"198.51.100.1, \xff\xfe").unwrap();
    let profile_bad_xff = http
        .patch(format!("http://{addr}/v1/me"))
        .bearer_auth(&fresh_token_u1)
        .header("x-forwarded-for", xff_bad)
        .header("x-real-ip", "9.9.9.9")
        .json(&json!({ "display_name": "Alice Malformed" }))
        .send()
        .await
        .unwrap();
    assert_eq!(profile_bad_xff.status(), 200);

    let profile_ips: Vec<(Option<String>,)> = sqlx::query_as(
        "SELECT ip FROM audit_logs WHERE actor_id = $1 AND action = 'user.profile_updated' ORDER BY id",
    )
    .bind(fx.user1)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        profile_ips,
        vec![(Some("203.0.113.9".to_string()),), (None,)],
    );

    let _ = ws.send(WsMsg::Close(None)).await;
    let _ = shutdown_tx.send(true);
    server.abort();
}

#[tokio::test]
async fn workspace_deactivation_preserves_memberships_for_reactivation_and_filters_aggregates() {
    let test_db = crate::test_db::TestDb::new().await;
    let pool = &test_db.pool;
    let suspended = setup(pool, true).await;
    let active = setup(pool, false).await;
    db::add_workspace_member(pool, active.workspace, suspended.user2, active.user1)
        .await
        .unwrap();
    db::add_channel_member(pool, active.channel, suspended.user2, active.user1)
        .await
        .unwrap();
    db::set_workspace_role(
        pool,
        suspended.workspace,
        suspended.user2,
        suspended.user1,
        "admin",
    )
    .await
    .unwrap();

    for (workspace, channel, author) in [
        (suspended.workspace, suspended.channel, suspended.user1),
        (active.workspace, active.channel, active.user1),
    ] {
        let (root, _) = messages::create_message(
            pool,
            channel,
            author,
            Uuid::new_v4(),
            json!({ "text": "@Bob review marker" }),
            None,
        )
        .await
        .unwrap();
        messages::create_message(
            pool,
            channel,
            author,
            Uuid::new_v4(),
            json!({ "text": "thread reply" }),
            Some(root.id),
        )
        .await
        .unwrap();
        messages::save_message(pool, root.id, suspended.user2)
            .await
            .unwrap();
        messages::save_later(pool, root.id, suspended.user2)
            .await
            .unwrap();
        drafts::save_draft(pool, channel, suspended.user2, None, "draft")
            .await
            .unwrap();
        db::set_channel_notification_level(pool, channel, suspended.user2, "none")
            .await
            .unwrap();
        files::create_file(
            pool,
            workspace,
            suspended.user2,
            "test.txt",
            "text/plain",
            3,
            "",
        )
        .await
        .unwrap();
    }

    let (bumped, retained_channels) = db::deactivate_workspace_member(
        pool,
        suspended.workspace,
        suspended.user2,
        suspended.user1,
    )
    .await
    .unwrap();
    assert_eq!(bumped, None);
    assert_eq!(retained_channels, [suspended.channel]);
    let user = suspended.user2;
    assert_eq!(
        db::workspace_ids_for_user(pool, user).await.unwrap(),
        [active.workspace]
    );
    assert_eq!(
        db::channel_ids_for_user(pool, user).await.unwrap(),
        [active.channel]
    );
    assert_eq!(
        files::default_workspace_for_user(pool, user).await.unwrap(),
        active.workspace
    );
    assert!(matches!(
        files::list_workspace_files(pool, suspended.workspace, user).await,
        Err(ApiError::Forbidden)
    ));
    assert!(matches!(
        crate::categories::list_categories(pool, user, suspended.workspace).await,
        Err(ApiError::Forbidden)
    ));
    assert!(
        db::channel_notification_preferences(pool, suspended.workspace, user)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        db::channel_notification_preferences(pool, active.workspace, user)
            .await
            .unwrap()[0]
            .channel_id,
        active.channel
    );
    assert!(matches!(
        db::create_channel(pool, suspended.workspace, user, "another", "", "public").await,
        Err(ApiError::Forbidden)
    ));
    let search = messages::search_messages(pool, user, None, None, "review marker", 50, 0)
        .await
        .unwrap();
    assert_eq!(search.total, 1);
    assert_eq!(search.messages[0].channel_id, active.channel);
    let drafts = drafts::list_drafts(pool, user).await.unwrap();
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0].channel_id, active.channel);
    let mentions = messages::list_mentions(pool, user, false).await.unwrap();
    assert_eq!(mentions.len(), 1);
    assert_eq!(mentions[0].message.channel_id, active.channel);
    let later = messages::list_later(pool, user).await.unwrap();
    assert_eq!(later.len(), 1);
    assert_eq!(later[0].message.channel_id, active.channel);
    let saved = messages::list_saved(pool, user).await.unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].message.channel_id, active.channel);
    let threads = messages::list_threads(pool, user).await.unwrap();
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].parent.channel_id, active.channel);

    db::reactivate_workspace_member(pool, suspended.workspace, user, suspended.user1)
        .await
        .unwrap();
    assert!(
        db::is_channel_member(pool, suspended.channel, user)
            .await
            .unwrap()
    );
    assert_eq!(drafts::list_drafts(pool, user).await.unwrap().len(), 2);
    let search = messages::search_messages(pool, user, None, None, "review marker", 50, 0)
        .await
        .unwrap();
    assert_eq!(search.total, 2);
}

#[tokio::test]
async fn concurrent_final_workspace_deactivation_bumps_account_version_once() {
    let test_db = crate::test_db::TestDb::new().await;
    let pool = &test_db.pool;
    let first = setup(pool, true).await;
    let second = setup(pool, false).await;
    db::add_workspace_member(pool, second.workspace, first.user2, second.user1)
        .await
        .unwrap();

    let (first_update, second_update) = tokio::join!(
        db::deactivate_workspace_member(pool, first.workspace, first.user2, first.user1),
        db::deactivate_workspace_member(pool, second.workspace, first.user2, second.user1),
    );
    let versions: Vec<_> = [first_update.unwrap().0, second_update.unwrap().0]
        .into_iter()
        .flatten()
        .collect();
    assert_eq!(versions, [1]);
    let account: (bool, i32) =
        sqlx::query_as("SELECT deactivated_at IS NOT NULL, token_version FROM users WHERE id = $1")
            .bind(first.user2)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(account, (true, 1));
    assert_eq!(
        db::deactivate_workspace_member(pool, second.workspace, first.user2, second.user1)
            .await
            .unwrap()
            .0,
        None
    );
    db::reactivate_workspace_member(pool, second.workspace, first.user2, second.user1)
        .await
        .unwrap();
    let status: (bool, i32) =
        sqlx::query_as("SELECT deactivated_at IS NOT NULL, token_version FROM users WHERE id = $1")
            .bind(first.user2)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(status, (false, 1));
    assert_eq!(
        db::workspace_ids_for_user(pool, first.user2).await.unwrap(),
        [second.workspace]
    );
}

#[tokio::test]
async fn joining_waits_for_the_channel_privacy_update() {
    let test_db = crate::test_db::TestDb::new().await;
    let pool = &test_db.pool;
    let fx = setup(pool, false).await;
    let mut privacy_change = pool.begin().await.unwrap();
    sqlx::query("UPDATE channels SET kind = 'private' WHERE id = $1")
        .bind(fx.channel)
        .execute(&mut *privacy_change)
        .await
        .unwrap();
    let join = db::join_public_channel(pool, fx.channel, fx.user2);
    tokio::pin!(join);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(100), &mut join)
            .await
            .is_err()
    );
    privacy_change.commit().await.unwrap();
    assert!(matches!(join.await, Err(ApiError::Forbidden)));
    assert!(
        !db::is_channel_member(pool, fx.channel, fx.user2)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn editing_text_preserves_blocks_attribution_and_rebuilds_search() {
    let test_db = crate::test_db::TestDb::new().await;
    let pool = &test_db.pool;
    let fx = setup(pool, true).await;
    let content = crate::webhooks::normalize_slack_webhook_payload(
        &json!({
            "username": "Build pipeline",
            "text": "obsolete",
            "attachments": [{"title": "@Bob release artifact"}],
        }),
        "Build",
    )
    .unwrap();
    let (original, _) =
        messages::create_message(pool, fx.channel, fx.user1, Uuid::new_v4(), content, None)
            .await
            .unwrap();
    let edited = messages::edit_message(pool, original.id, fx.user1, json!({ "text": "updated" }))
        .await
        .unwrap();
    assert_eq!(edited.body["blocks"], original.body["blocks"]);
    assert_eq!(edited.sender_name, "Build pipeline");
    assert_eq!(edited.mentions, [fx.user2]);
    let matching = messages::search_messages(pool, fx.user1, None, None, "updated artifact", 50, 0)
        .await
        .unwrap();
    assert_eq!(matching.total, 1);
    assert_eq!(matching.messages[0].id, original.id);
    let stale = messages::search_messages(pool, fx.user1, None, None, "obsolete", 50, 0)
        .await
        .unwrap();
    assert_eq!(stale.total, 0);
}

#[tokio::test]
async fn search_covers_thread_replies_multi_terms_and_blocks() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let (parent, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "关于桌面端渲染排期的讨论" }),
        None,
    )
    .await
    .unwrap();

    let (reply, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "夜间修复了 Roboto 导致的字体混排发虚问题" }),
        Some(parent.id),
    )
    .await
    .unwrap();

    // Thread reply is discoverable via multi-keyword whitespace query.
    let multi = messages::search_messages(
        &pool,
        fx.user1,
        Some(fx.workspace),
        None,
        "字体 发虚",
        10,
        0,
    )
    .await
    .unwrap();
    assert_eq!(multi.total, 1);
    assert_eq!(multi.messages[0].id, reply.id);
    assert_eq!(multi.messages[0].parent_id, Some(parent.id));

    // Structured `blocks` message is stored and searchable via extracted search_text.
    let blocks_body = crate::models::normalize_body_full(
        "部署审批",
        &[],
        Some(&[json!({
            "type": "approval",
            "title": "Production Release v1.4.0",
            "fields": [{ "label": "Commit", "value": "9f82a1c" }]
        })]),
    )
    .unwrap();
    let (card_msg, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        blocks_body,
        None,
    )
    .await
    .unwrap();

    let block_hits = messages::search_messages(
        &pool,
        fx.user1,
        Some(fx.workspace),
        None,
        "v1.4.0 9f82a1c",
        10,
        0,
    )
    .await
    .unwrap();
    assert_eq!(block_hits.total, 1);
    assert_eq!(block_hits.messages[0].id, card_msg.id);
    assert_eq!(block_hits.messages[0].body["blocks"][0]["type"], "approval");

    // Deleting the parent hides orphaned thread replies from search.
    messages::delete_message(&pool, parent.id, fx.user1)
        .await
        .unwrap();
    let after_parent_delete = messages::search_messages(
        &pool,
        fx.user1,
        Some(fx.workspace),
        None,
        "字体 发虚",
        10,
        0,
    )
    .await
    .unwrap();
    assert_eq!(after_parent_delete.total, 0);
}

#[tokio::test]
async fn v1_closure_memory_mode_webhooks_directory_group_dm_deactivation_and_oauth() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    use axum::routing::{get, post};
    use axum::{Form, Json, Router};
    use futures_util::StreamExt;
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::Message as WsMsg;

    let fx = setup(&pool, true).await;
    let (_user3, _ws3) =
        db::create_user_with_workspace(&pool, "charlie@oarchat.com", "password123", "Charlie")
            .await
            .unwrap();
    let charlie_id = db::find_user_by_email(&pool, "charlie@oarchat.com")
        .await
        .unwrap()
        .unwrap()
        .user
        .id;
    db::add_workspace_member(&pool, fx.workspace, charlie_id, fx.user1)
        .await
        .unwrap();

    // Stand up a mock Google OAuth server for deterministic PKCE + code-exchange verification.
    let expected_provider_challenge =
        std::sync::Arc::new(std::sync::Mutex::new(Option::<String>::None));
    let token_challenge = expected_provider_challenge.clone();
    let oauth_mock = Router::new()
        .route(
            "/token",
            post(
                move |Form(body): Form<std::collections::HashMap<String, String>>| {
                    let token_challenge = token_challenge.clone();
                    async move {
                        assert_eq!(body["grant_type"], "authorization_code");
                        assert_eq!(body["code"], "google-auth-code-123");
                        let verifier = body
                            .get("code_verifier")
                            .expect("token exchange must include S256 PKCE code_verifier");
                        use base64::Engine as _;
                        use sha2::Digest as _;
                        let computed = base64::engine::general_purpose::URL_SAFE_NO_PAD
                            .encode(sha2::Sha256::digest(verifier.as_bytes()));
                        let expected = token_challenge
                            .lock()
                            .unwrap()
                            .clone()
                            .expect("authorize must have issued a code_challenge");
                        assert_eq!(computed, expected);
                        Json(json!({
                            "access_token": "mock-google-token",
                            "token_type": "bearer"
                        }))
                    }
                },
            ),
        )
        .route(
            "/userinfo",
            get(|| async {
                Json(json!({
                    "sub": "google-sub-424242",
                    "name": "Dana Dev",
                    "email": "dana@oarchat.com",
                    "email_verified": true,
                    "hd": "oarchat.com"
                }))
            }),
        );
    let mock_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_addr = mock_listener.local_addr().unwrap();
    let mock_task = tokio::spawn(async move {
        let _ = axum::serve(mock_listener, oauth_mock).await;
    });

    let oauth_cfg = crate::oauth::OAuthConfig {
        google: Some(crate::oauth::OAuthProviderConfig {
            client_id: "google-client-id".to_string(),
            client_secret: "google-client-secret".to_string(),
            authorize_url: format!("http://{mock_addr}/authorize"),
            token_url: format!("http://{mock_addr}/token"),
            userinfo_url: format!("http://{mock_addr}/userinfo"),
        }),
    };

    // Boot API server in zero-Redis in-memory mode (`redis: None`).
    let secret = "5d9fad840274762a0719b0d6974f16e50580234e0ea064759c4cc34d1ea1ec4f".to_string();
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let (hub, _) = tokio::sync::broadcast::channel(256);
    let temp = tempfile::tempdir().unwrap();
    let storage: std::sync::Arc<dyn crate::storage::Storage> =
        std::sync::Arc::new(crate::storage::LocalStorage::new(temp.path().to_path_buf()));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret.clone(),
        hub,
        storage,
        format!("http://{addr}"),
        false,
        oauth_cfg,
        shutdown_rx,
    );
    let app = crate::api::router(state.clone());
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    let http = reqwest::Client::new();
    let ready_resp = http
        .get(format!("http://{addr}/readyz"))
        .send()
        .await
        .unwrap();
    assert_eq!(ready_resp.status(), 200);

    let token_u1 = crate::auth::issue_token(&secret, fx.user1, 0).unwrap();
    let token_u2 = crate::auth::issue_token(&secret, fx.user2, 0).unwrap();

    // Connect u2 over WebSocket (backed by in-memory hub + in-memory presence).
    let (mut ws_u2, _) = tokio_tungstenite::connect_async(ws_bearer_req(addr, &token_u2))
        .await
        .unwrap();
    let _hello = ws_u2.next().await.unwrap().unwrap();

    // 1. Incoming Webhook (Slack attachment + @mention) -> live WS + unread_mention_count + sender search.
    let hook_resp = http
        .post(format!("http://{addr}/v1/channels/{}/webhooks", fx.channel))
        .bearer_auth(&token_u1)
        .json(&json!({ "name": "GitHub CI" }))
        .send()
        .await
        .unwrap();
    assert_eq!(hook_resp.status(), 201);
    let hook_json: serde_json::Value = hook_resp.json().await.unwrap();
    let hook_id = hook_json["webhook"]["id"].as_str().unwrap().to_string();
    let hook_url = hook_json["url"].as_str().unwrap().to_string();

    let post_hook = http
        .post(&hook_url)
        .json(&json!({
            "username": "Sentry Bot",
            "text": "@Bob 线上告警 <https://sentry.io/issues/1|Issue #1>",
            "attachments": [
                {
                    "color": "danger",
                    "title": "Database pool exhausted",
                    "fields": [{ "title": "Service", "value": "api-gateway" }]
                }
            ]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(post_hook.status(), 200);

    let mut saw_webhook_ws = false;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Some(Ok(WsMsg::Text(frame)))) =
            tokio::time::timeout(std::time::Duration::from_millis(300), ws_u2.next()).await
        {
            let event: serde_json::Value = serde_json::from_str(&frame).unwrap();
            if event["type"] == "message.created" && event["message"]["sender_name"] == "Sentry Bot"
            {
                assert_eq!(
                    event["message"]["webhook"], true,
                    "webhook messages must be marked explicitly for clients"
                );
                saw_webhook_ws = true;
                break;
            }
        }
    }
    assert!(saw_webhook_ws, "webhook must fan out over in-memory WS hub");

    // The creator is not the sender: their own webhook post still counts as
    // unread, matching the Flutter client's own-message exclusion.
    let u1_channels = db::channels_for_user(&pool, fx.workspace, fx.user1)
        .await
        .unwrap();
    let u1_ch = u1_channels.iter().find(|c| c.id == fx.channel).unwrap();
    assert_eq!(u1_ch.unread_count, 1);

    let u2_channels = db::channels_for_user(&pool, fx.workspace, fx.user2)
        .await
        .unwrap();
    let u2_ch = u2_channels.iter().find(|c| c.id == fx.channel).unwrap();
    assert_eq!(u2_ch.unread_count, 1);
    assert_eq!(u2_ch.unread_mention_count, 1);

    // Search filtered by sender_id.
    let search_by_u1: serde_json::Value = http
        .get(format!(
            "http://{addr}/v1/search?q=Database%20pool&workspace_id={}&sender_id={}",
            fx.workspace, fx.user1
        ))
        .bearer_auth(&token_u2)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(search_by_u1["total"], 1);

    let search_by_u2: serde_json::Value = http
        .get(format!(
            "http://{addr}/v1/search?q=Database%20pool&workspace_id={}&sender_id={}",
            fx.workspace, fx.user2
        ))
        .bearer_auth(&token_u2)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(search_by_u2["total"], 0);

    // Revoking webhook disables future posts.
    let del_hook = http
        .delete(format!("http://{addr}/v1/webhooks/{hook_id}"))
        .bearer_auth(&token_u1)
        .send()
        .await
        .unwrap();
    assert_eq!(del_hook.status(), 200);
    let post_revoked = http
        .post(&hook_url)
        .json(&json!({ "text": "after revoke" }))
        .send()
        .await
        .unwrap();
    assert_eq!(post_revoked.status(), 404);

    // 2. Public channel directory + self-join + self-leave.
    let ops_ch = db::create_channel(
        &pool,
        fx.workspace,
        fx.user1,
        "ops-alerts",
        "运维",
        "public",
    )
    .await
    .unwrap();
    let dir: Vec<serde_json::Value> = http
        .get(format!(
            "http://{addr}/v1/workspaces/{}/channels/directory",
            fx.workspace
        ))
        .bearer_auth(&token_u2)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ops_entry = dir
        .iter()
        .find(|item| item["name"] == "ops-alerts")
        .unwrap();
    assert_eq!(ops_entry["joined"], false);

    let join_resp = http
        .post(format!("http://{addr}/v1/channels/{}/join", ops_ch.id))
        .bearer_auth(&token_u2)
        .send()
        .await
        .unwrap();
    assert_eq!(join_resp.status(), 200);

    let leave_resp = http
        .post(format!("http://{addr}/v1/channels/{}/leave", ops_ch.id))
        .bearer_auth(&token_u2)
        .send()
        .await
        .unwrap();
    assert_eq!(leave_resp.status(), 200);

    // 3. 3-person Group DM custom rename works, while 2-person DM stays immutable.
    let group_dm =
        db::create_direct_channel(&pool, fx.workspace, fx.user1, &[fx.user2, charlie_id])
            .await
            .unwrap();
    let rename_group = http
        .patch(format!("http://{addr}/v1/channels/{}", group_dm.id))
        .bearer_auth(&token_u2)
        .json(&json!({ "name": "核心研发三人组" }))
        .send()
        .await
        .unwrap();
    assert_eq!(rename_group.status(), 200);
    let refreshed_group = db::channels_for_user(&pool, fx.workspace, fx.user1)
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.id == group_dm.id)
        .unwrap();
    assert_eq!(refreshed_group.topic, "核心研发三人组");

    // A failed invited registration leaves the email available for a retry.
    let (invite_code, _) = crate::invites::create(&pool, fx.workspace, fx.user1, None)
        .await
        .unwrap();
    let reg_otp =
        crate::email_tokens::seed_register_otp_for_test(&pool, "invited@oarchat.com").await;
    let register = |code: &str| {
        http.post(format!("http://{addr}/v1/auth/register"))
            .json(&json!({
                "email": "invited@oarchat.com",
                "display_name": "Invited",
                "password": "test-registration-password",
                "invite_code": code,
                "verification_code": reg_otp,
            }))
            .send()
    };
    let invalid = register("INVALID-INVITE").await.unwrap();
    assert_eq!(invalid.status(), 400);
    assert_eq!(
        invalid.json::<serde_json::Value>().await.unwrap()["code"],
        "invite_not_found"
    );
    assert!(
        db::find_user_by_email(&pool, "invited@oarchat.com")
            .await
            .unwrap()
            .is_none()
    );
    let accepted = register(&invite_code).await.unwrap();
    assert_eq!(accepted.status(), 201);
    assert_eq!(
        accepted.json::<serde_json::Value>().await.unwrap()["workspaces"][0]["id"],
        fx.workspace.to_string()
    );

    // 4. OAuth (Google) + invite link onboarding via unified PKCE + handoff flow.
    let providers_resp: serde_json::Value = http
        .get(format!("http://{addr}/v1/auth/providers"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(providers_resp["providers"], json!(["google"]));

    let pkce_s256 = |verifier: &str| {
        use base64::Engine as _;
        use sha2::Digest as _;
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(sha2::Sha256::digest(verifier.as_bytes()))
    };
    let no_redirect_http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();

    // 4a. Negative authorize checks: removed GitHub provider, invalid handoff_challenge, invalid client_kind, mismatched redirect_uri, invalid invite_code.
    let verifier_manual = "manual-pkce-verifier-with-rfc7636-chars-0123456789._~-xyz";
    let challenge_manual = pkce_s256(verifier_manual);
    let github_removed_resp = http
        .get(format!(
            "http://{addr}/v1/auth/oauth/github/authorize?handoff_challenge={challenge_manual}"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(github_removed_resp.status(), 400);
    assert_eq!(
        github_removed_resp
            .json::<serde_json::Value>()
            .await
            .unwrap()["code"],
        "oauth_provider_unavailable"
    );

    let bad_challenge_resp = http
        .get(format!(
            "http://{addr}/v1/auth/oauth/google/authorize?handoff_challenge=too-short"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_challenge_resp.status(), 400);

    let bad_kind_resp = http
        .get(format!(
            "http://{addr}/v1/auth/oauth/google/authorize?handoff_challenge={challenge_manual}&client_kind=evil"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_kind_resp.status(), 400);

    let bad_redirect_resp = http
        .get(format!(
            "http://{addr}/v1/auth/oauth/google/authorize?handoff_challenge={challenge_manual}&redirect_uri=https://evil.example/cb"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_redirect_resp.status(), 400);

    let bad_invite_oauth_resp = http
        .get(format!(
            "http://{addr}/v1/auth/oauth/google/authorize?invite_code=NO-SUCH-CODE&handoff_challenge={challenge_manual}"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_invite_oauth_resp.status(), 400);
    assert_eq!(
        bad_invite_oauth_resp
            .json::<serde_json::Value>()
            .await
            .unwrap()["code"],
        "invite_not_found"
    );

    // 4b. Manual (desktop) flow: /authorize -> /callback (HTML confirmation code) -> /exchange.
    let authz_http_resp = http
        .get(format!(
            "http://{addr}/v1/auth/oauth/google/authorize?invite_code={invite_code}&handoff_challenge={challenge_manual}"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(authz_http_resp.status(), 200);
    assert_eq!(
        authz_http_resp
            .headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    let authz_resp: serde_json::Value = authz_http_resp.json().await.unwrap();
    let state_param = authz_resp["state"].as_str().unwrap().to_string();
    let authz_url = reqwest::Url::parse(authz_resp["authorize_url"].as_str().unwrap()).unwrap();
    let provider_challenge = authz_url
        .query_pairs()
        .find(|(k, _)| k == "code_challenge")
        .map(|(_, v)| v.into_owned())
        .expect("authorize_url must carry S256 code_challenge");
    assert_eq!(
        authz_url
            .query_pairs()
            .find(|(k, _)| k == "code_challenge_method")
            .map(|(_, v)| v.into_owned())
            .as_deref(),
        Some("S256")
    );
    *expected_provider_challenge.lock().unwrap() = Some(provider_challenge);

    let cb_resp = no_redirect_http
        .get(format!(
            "http://{addr}/v1/auth/oauth/google/callback?code=google-auth-code-123&state={state_param}"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(cb_resp.status(), 200);
    assert_eq!(
        cb_resp
            .headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    assert_eq!(
        cb_resp
            .headers()
            .get("referrer-policy")
            .and_then(|v| v.to_str().ok()),
        Some("no-referrer")
    );
    assert!(cb_resp.headers().contains_key("content-security-policy"));
    let cb_html = cb_resp.text().await.unwrap();
    assert!(!cb_html.contains("<script"));
    let marker = r#"id="confirmation-code""#;
    let start_idx = cb_html
        .find(marker)
        .and_then(|idx| cb_html[idx..].find('>').map(|off| idx + off + 1))
        .expect("callback HTML must render #confirmation-code");
    let end_idx = cb_html[start_idx..]
        .find("</pre>")
        .map(|off| start_idx + off)
        .expect("callback HTML must close </pre>");
    let handoff_code = cb_html[start_idx..end_idx].trim().to_string();
    assert_eq!(handoff_code.len(), 32);

    // Replaying the callback with the same state must fail.
    let cb_replay = no_redirect_http
        .get(format!(
            "http://{addr}/v1/auth/oauth/google/callback?code=google-auth-code-123&state={state_param}"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(cb_replay.status(), 400);

    // Wrong verifier fails once without locking out on attempt 1, then right verifier succeeds.
    let wrong_verifier = "wrong-pkce-verifier-with-rfc7636-chars-0123456789._~-zzz";
    let bad_exchange = http
        .post(format!("http://{addr}/v1/auth/oauth/google/exchange"))
        .json(&json!({
            "code": handoff_code,
            "state": state_param,
            "verifier": wrong_verifier,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_exchange.status(), 400);

    let exchange_resp = http
        .post(format!("http://{addr}/v1/auth/oauth/google/exchange"))
        .json(&json!({
            "code": handoff_code,
            "state": state_param,
            "verifier": verifier_manual,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(exchange_resp.status(), 200);
    let oauth_auth: serde_json::Value = exchange_resp.json().await.unwrap();
    assert_eq!(oauth_auth["user"]["email"], "dana@oarchat.com");
    assert_eq!(oauth_auth["user"]["email_verified"], true);
    assert_eq!(oauth_auth["workspaces"][0]["id"], fx.workspace.to_string());

    // 4c. Web flow: client_kind=web -> /callback returns 303 redirect to /#/oauth?handoff=...&state=...&provider=google.
    let verifier_web = "web-pkce-verifier-with-rfc7636-chars-0123456789._~-abcdef";
    let challenge_web = pkce_s256(verifier_web);
    let web_authz: serde_json::Value = http
        .get(format!(
            "http://{addr}/v1/auth/oauth/google/authorize?handoff_challenge={challenge_web}&client_kind=web"
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let web_state = web_authz["state"].as_str().unwrap().to_string();
    let web_authz_url = reqwest::Url::parse(web_authz["authorize_url"].as_str().unwrap()).unwrap();
    let web_provider_challenge = web_authz_url
        .query_pairs()
        .find(|(k, _)| k == "code_challenge")
        .map(|(_, v)| v.into_owned())
        .unwrap();
    *expected_provider_challenge.lock().unwrap() = Some(web_provider_challenge);

    let web_cb = no_redirect_http
        .get(format!(
            "http://{addr}/v1/auth/oauth/google/callback?code=google-auth-code-123&state={web_state}"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(web_cb.status(), 303);
    assert_eq!(
        web_cb
            .headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    assert_eq!(
        web_cb
            .headers()
            .get("referrer-policy")
            .and_then(|v| v.to_str().ok()),
        Some("no-referrer")
    );
    let location = web_cb
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .expect("web callback must include Location header");
    let expected_prefix = format!("http://{addr}/#/oauth?handoff=");
    assert!(
        location.starts_with(&expected_prefix),
        "unexpected redirect location: {location}"
    );
    let frag_query = location.split_once('?').unwrap().1;
    let parsed_frag = reqwest::Url::parse(&format!("http://localhost/?{frag_query}")).unwrap();
    let frag_params: std::collections::HashMap<String, String> = parsed_frag
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    assert_eq!(
        frag_params.get("state").map(String::as_str),
        Some(web_state.as_str())
    );
    assert_eq!(
        frag_params.get("provider").map(String::as_str),
        Some("google")
    );
    let web_handoff = frag_params.get("handoff").unwrap().clone();
    let web_exchange = http
        .post(format!("http://{addr}/v1/auth/oauth/google/exchange"))
        .json(&json!({
            "code": web_handoff,
            "state": web_state,
            "verifier": verifier_web,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(web_exchange.status(), 200);

    // 4c-cancel. Cancelled Web OAuth redirects back to /#/oauth?error=... and clears the attempt.
    let cancel_authz: serde_json::Value = http
        .get(format!(
            "http://{addr}/v1/auth/oauth/google/authorize?handoff_challenge={challenge_web}&client_kind=web"
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let cancel_state = cancel_authz["state"].as_str().unwrap().to_string();
    let cancel_cb = no_redirect_http
        .get(format!(
            "http://{addr}/v1/auth/oauth/google/callback?error=access_denied&state={cancel_state}"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(cancel_cb.status(), 303);
    let cancel_loc = cancel_cb
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .unwrap();
    assert!(
        cancel_loc.contains(&format!(
            "/#/oauth?error=oauth_exchange_failed&state={cancel_state}&provider=google"
        )),
        "unexpected cancel redirect: {cancel_loc}"
    );

    // 4c-mobile. Mobile in-app auth flow (`ASWebAuthenticationSession` / Chrome Custom Tabs):
    // `client_kind=mobile` -> `/callback` returns 303 See Other to `oarchat://oauth#handoff=...&state=...`
    // and cancelled mobile login returns 303 See Other to `oarchat://oauth#error=oauth_exchange_failed&state=...`.
    let verifier_mobile = "mobile-pkce-verifier-rfc7636-chars-0123456789._~-ios-android";
    let challenge_mobile = pkce_s256(verifier_mobile);
    let mobile_authz: serde_json::Value = http
        .get(format!(
            "http://{addr}/v1/auth/oauth/google/authorize?handoff_challenge={challenge_mobile}&client_kind=mobile"
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let mobile_state = mobile_authz["state"].as_str().unwrap().to_string();
    let mobile_url = reqwest::Url::parse(mobile_authz["authorize_url"].as_str().unwrap()).unwrap();
    *expected_provider_challenge.lock().unwrap() = mobile_url
        .query_pairs()
        .find(|(k, _)| k == "code_challenge")
        .map(|(_, v)| v.into_owned());
    let mobile_cb = no_redirect_http
        .get(format!(
            "http://{addr}/v1/auth/oauth/google/callback?code=google-auth-code-123&state={mobile_state}"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(mobile_cb.status(), 303);
    let mobile_loc = mobile_cb
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .expect("mobile callback must include oarchat:// Location header");
    assert!(
        mobile_loc.starts_with("oarchat://oauth#handoff=")
            && mobile_loc.ends_with(&format!("&state={mobile_state}")),
        "unexpected mobile callback Location: {mobile_loc}"
    );
    let mobile_handoff = mobile_loc
        .strip_prefix("oarchat://oauth#handoff=")
        .unwrap()
        .split('&')
        .next()
        .unwrap()
        .to_string();
    let mobile_exchange = http
        .post(format!("http://{addr}/v1/auth/oauth/google/exchange"))
        .json(&json!({
            "code": mobile_handoff,
            "state": mobile_state,
            "verifier": verifier_mobile,
            "platform": "ios",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(mobile_exchange.status(), 200);

    let mobile_cancel_authz: serde_json::Value = http
        .get(format!(
            "http://{addr}/v1/auth/oauth/google/authorize?handoff_challenge={challenge_mobile}&client_kind=mobile"
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let mobile_cancel_state = mobile_cancel_authz["state"].as_str().unwrap().to_string();
    let mobile_cancel_cb = no_redirect_http
        .get(format!(
            "http://{addr}/v1/auth/oauth/google/callback?error=access_denied&state={mobile_cancel_state}"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(mobile_cancel_cb.status(), 303);
    assert_eq!(
        mobile_cancel_cb
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok()),
        Some(
            format!("oarchat://oauth#error=oauth_exchange_failed&state={mobile_cancel_state}")
                .as_str()
        )
    );

    // 4c-native. Desktop `client_kind=native` callback auto-triggers `oarchat://` via CSP-safe meta refresh (zero JS).
    let verifier_native = "native-pkce-verifier-rfc7636-chars-0123456789._~-desktop";
    let challenge_native = pkce_s256(verifier_native);
    let native_authz: serde_json::Value = http
        .get(format!(
            "http://{addr}/v1/auth/oauth/google/authorize?handoff_challenge={challenge_native}&client_kind=native"
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let native_state = native_authz["state"].as_str().unwrap().to_string();
    let native_url = reqwest::Url::parse(native_authz["authorize_url"].as_str().unwrap()).unwrap();
    *expected_provider_challenge.lock().unwrap() = native_url
        .query_pairs()
        .find(|(k, _)| k == "code_challenge")
        .map(|(_, v)| v.into_owned());
    let native_cb_resp = no_redirect_http
        .get(format!(
            "http://{addr}/v1/auth/oauth/google/callback?code=google-auth-code-123&state={native_state}"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(native_cb_resp.status(), 200);
    let native_cb_html = native_cb_resp.text().await.unwrap();
    assert!(
        native_cb_html
            .contains(r#"<meta http-equiv="refresh" content="0;url=oarchat://oauth#handoff="#),
        "native callback must include CSP-safe meta refresh to oarchat://: {native_cb_html}"
    );
    assert!(
        !native_cb_html.contains("<script"),
        "native callback HTML must not contain inline scripts"
    );

    // 4c-return-origin. Web flow preserves trusted Origin (e.g. localhost vs 127.0.0.1) and
    // rejects untrusted attacker Origins without open redirect.
    let verifier_ret = "return-origin-pkce-verifier-rfc7636-0123456789._~-trusted";
    let challenge_ret = pkce_s256(verifier_ret);
    let trusted_authz: serde_json::Value = http
        .get(format!(
            "http://{addr}/v1/auth/oauth/google/authorize?handoff_challenge={challenge_ret}&client_kind=web"
        ))
        .header("origin", "http://localhost:5173")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let trusted_state = trusted_authz["state"].as_str().unwrap().to_string();
    let trusted_url =
        reqwest::Url::parse(trusted_authz["authorize_url"].as_str().unwrap()).unwrap();
    *expected_provider_challenge.lock().unwrap() = trusted_url
        .query_pairs()
        .find(|(k, _)| k == "code_challenge")
        .map(|(_, v)| v.into_owned());
    let trusted_cb = no_redirect_http
        .get(format!(
            "http://{addr}/v1/auth/oauth/google/callback?code=google-auth-code-123&state={trusted_state}"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(trusted_cb.status(), 303);
    let trusted_loc = trusted_cb
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .unwrap();
    assert!(
        trusted_loc.starts_with("http://localhost:5173/#/oauth?handoff="),
        "trusted Web return_origin must be preserved: {trusted_loc}"
    );

    let evil_authz: serde_json::Value = http
        .get(format!(
            "http://{addr}/v1/auth/oauth/google/authorize?handoff_challenge={challenge_ret}&client_kind=web"
        ))
        .header("origin", "https://evil.attacker.example")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let evil_state = evil_authz["state"].as_str().unwrap().to_string();
    let evil_url = reqwest::Url::parse(evil_authz["authorize_url"].as_str().unwrap()).unwrap();
    *expected_provider_challenge.lock().unwrap() = evil_url
        .query_pairs()
        .find(|(k, _)| k == "code_challenge")
        .map(|(_, v)| v.into_owned());
    let evil_cb = no_redirect_http
        .get(format!(
            "http://{addr}/v1/auth/oauth/google/callback?code=google-auth-code-123&state={evil_state}"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(evil_cb.status(), 303);
    let evil_loc = evil_cb
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .unwrap();
    assert!(
        evil_loc.starts_with(&format!("http://{addr}/#/oauth?handoff=")),
        "untrusted Origin must NEVER be used as OAuth redirect target: {evil_loc}"
    );

    // 4d. 5 failed redeem attempts invalidate the OAuth attempt permanently.
    let verifier_lockout = "lockout-pkce-verifier-rfc7636-chars-0123456789._~-999999";
    let challenge_lockout = pkce_s256(verifier_lockout);
    let lockout_authz: serde_json::Value = http
        .get(format!(
            "http://{addr}/v1/auth/oauth/google/authorize?handoff_challenge={challenge_lockout}"
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let lockout_state = lockout_authz["state"].as_str().unwrap().to_string();
    let lockout_url =
        reqwest::Url::parse(lockout_authz["authorize_url"].as_str().unwrap()).unwrap();
    *expected_provider_challenge.lock().unwrap() = lockout_url
        .query_pairs()
        .find(|(k, _)| k == "code_challenge")
        .map(|(_, v)| v.into_owned());
    let lockout_cb_html = no_redirect_http
        .get(format!(
            "http://{addr}/v1/auth/oauth/google/callback?code=google-auth-code-123&state={lockout_state}"
        ))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let l_start = lockout_cb_html
        .find(marker)
        .and_then(|idx| lockout_cb_html[idx..].find('>').map(|off| idx + off + 1))
        .unwrap();
    let l_end = lockout_cb_html[l_start..]
        .find("</pre>")
        .map(|off| l_start + off)
        .unwrap();
    let lockout_handoff = lockout_cb_html[l_start..l_end].trim().to_string();
    for _ in 0..5 {
        let fail_resp = http
            .post(format!("http://{addr}/v1/auth/oauth/google/exchange"))
            .json(&json!({
                "code": lockout_handoff,
                "state": lockout_state,
                "verifier": wrong_verifier,
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(fail_resp.status(), 400);
    }
    let locked_out = http
        .post(format!("http://{addr}/v1/auth/oauth/google/exchange"))
        .json(&json!({
            "code": lockout_handoff,
            "state": lockout_state,
            "verifier": verifier_lockout,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(locked_out.status(), 400);

    // 5. Deactivating a departing colleague blocks their JWT & login while keeping message history.
    db::join_public_channel(&pool, fx.channel, charlie_id)
        .await
        .unwrap();
    messages::create_message(
        &pool,
        fx.channel,
        charlie_id,
        Uuid::new_v4(),
        json!({ "text": "离职前交付的架构备忘" }),
        None,
    )
    .await
    .unwrap();
    let token_charlie = crate::auth::issue_token(&secret, charlie_id, 0).unwrap();

    // Charlie only belongs to his personal workspace + fx.workspace; deactivate both or test single-workspace user Dana:
    let dana_id = Uuid::parse_str(oauth_auth["user"]["id"].as_str().unwrap()).unwrap();
    let dana_token = oauth_auth["token"].as_str().unwrap();
    let deact_resp = http
        .post(format!(
            "http://{addr}/v1/workspaces/{}/members/{dana_id}/deactivate",
            fx.workspace
        ))
        .bearer_auth(&token_u1)
        .send()
        .await
        .unwrap();
    assert_eq!(deact_resp.status(), 200);

    let dana_me = http
        .get(format!("http://{addr}/v1/me"))
        .bearer_auth(dana_token)
        .send()
        .await
        .unwrap();
    assert_eq!(dana_me.status(), 401);

    // Also deactivate Charlie in fx.workspace and verify Charlie's historical message remains visible.
    let deact_charlie = http
        .post(format!(
            "http://{addr}/v1/workspaces/{}/members/{charlie_id}/deactivate",
            fx.workspace
        ))
        .bearer_auth(&token_u1)
        .send()
        .await
        .unwrap();
    assert_eq!(deact_charlie.status(), 200);
    let charlie_ch_try = http
        .get(format!(
            "http://{addr}/v1/workspaces/{}/channels",
            fx.workspace
        ))
        .bearer_auth(&token_charlie)
        .send()
        .await
        .unwrap();
    assert_eq!(charlie_ch_try.status(), 403);
    let charlie_rejoin = http
        .post(format!("http://{addr}/v1/invites/{invite_code}/accept"))
        .bearer_auth(&token_charlie)
        .send()
        .await
        .unwrap();
    assert_eq!(charlie_rejoin.status(), 403);

    let page = messages::list_messages(&pool, fx.channel, fx.user1, None, None, 20)
        .await
        .unwrap();
    assert!(
        page.messages
            .iter()
            .any(|m| m.sender_name == "Charlie" && m.body["text"] == "离职前交付的架构备忘")
    );

    // Reactivating Dana restores her access.
    let react_resp = http
        .post(format!(
            "http://{addr}/v1/workspaces/{}/members/{dana_id}/reactivate",
            fx.workspace
        ))
        .bearer_auth(&token_u1)
        .send()
        .await
        .unwrap();
    assert_eq!(react_resp.status(), 200);

    let _ = shutdown_tx.send(true);
    server_task.abort();
    mock_task.abort();
}

#[tokio::test]
async fn webhook_blocks_deactivated_or_kicked_creator_and_message_edge_cases() {
    let test_db = crate::test_db::TestDb::new().await;
    let pool = &test_db.pool;
    let fx = setup(pool, true).await;

    // Member-created channel + webhook: removing the member from the channel blocks webhook resolution.
    let ch = db::create_channel(pool, fx.workspace, fx.user2, "ci-bot", "", "public")
        .await
        .unwrap();
    db::add_channel_member(pool, ch.id, fx.user1, fx.user2)
        .await
        .unwrap();
    let hook = crate::webhooks::create_webhook(
        pool,
        fx.workspace,
        ch.id,
        fx.user2,
        "CI",
        "https://api.example.com",
    )
    .await
    .unwrap();
    assert!(crate::webhooks::resolve(pool, &hook.token).await.is_ok());
    db::remove_channel_member(pool, ch.id, fx.user2, fx.user1)
        .await
        .unwrap();
    assert!(matches!(
        crate::webhooks::resolve(pool, &hook.token).await,
        Err(ApiError::NotFound)
    ));

    // Re-add user2 to channel -> webhook works again; deactivate user2 in workspace -> blocked.
    db::add_channel_member(pool, ch.id, fx.user2, fx.user1)
        .await
        .unwrap();
    assert!(crate::webhooks::resolve(pool, &hook.token).await.is_ok());
    db::deactivate_workspace_member(pool, fx.workspace, fx.user2, fx.user1)
        .await
        .unwrap();
    assert!(matches!(
        crate::webhooks::resolve(pool, &hook.token).await,
        Err(ApiError::NotFound)
    ));
    db::reactivate_workspace_member(pool, fx.workspace, fx.user2, fx.user1)
        .await
        .unwrap();
    assert!(crate::webhooks::resolve(pool, &hook.token).await.is_ok());

    // Edit allows empty text on a message with blocks, rejects empty text on plain text message.
    let block_body = crate::models::normalize_body_full(
        "initial caption",
        &[],
        Some(&[json!({ "type": "section", "text": "block payload @Bob" })]),
    )
    .unwrap();
    let (block_msg, _) =
        messages::create_message(pool, fx.channel, fx.user1, Uuid::new_v4(), block_body, None)
            .await
            .unwrap();
    assert_eq!(block_msg.mentions, vec![fx.user2]);
    let cleared = messages::edit_message(pool, block_msg.id, fx.user1, json!({ "text": "" }))
        .await
        .unwrap();
    assert_eq!(cleared.body["text"], "");
    assert_eq!(cleared.body["blocks"], block_msg.body["blocks"]);
    assert_eq!(cleared.mentions, vec![fx.user2]);

    let (plain_msg, _) = messages::create_message(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "hello" }),
        None,
    )
    .await
    .unwrap();
    assert!(matches!(
        messages::edit_message(pool, plain_msg.id, fx.user1, json!({ "text": "   " })).await,
        Err(ApiError::BadRequest { code, .. }) if code == "message_empty"
    ));

    // Search deduplicates repeated terms and rejects > 12 distinct terms.
    let dedup_query =
        "hello hello HELLO hello hello hello hello hello hello hello hello hello hello";
    let dedup_res = messages::search_messages(pool, fx.user1, None, None, dedup_query, 20, 0)
        .await
        .unwrap();
    assert_eq!(dedup_res.total, 1);
    let too_many = "t1 t2 t3 t4 t5 t6 t7 t8 t9 t10 t11 t12 t13";
    assert!(matches!(
        messages::search_messages(pool, fx.user1, None, None, too_many, 20, 0).await,
        Err(ApiError::BadRequest { code, .. }) if code == "search_too_many_terms"
    ));

    // list_threads falls back to search_text for blocks-only replies and preserves sender_name.
    let mut reply_body = crate::models::normalize_body_full(
        "",
        &[],
        Some(&[json!({ "type": "section", "text": "Deploy succeeded v42" })]),
    )
    .unwrap();
    reply_body["sender_name"] = json!("Deploy Bot");
    messages::create_message(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        reply_body,
        Some(plain_msg.id),
    )
    .await
    .unwrap();
    let threads = messages::list_threads(pool, fx.user1).await.unwrap();
    let thread = threads
        .iter()
        .find(|t| t.parent.id == plain_msg.id)
        .expect("thread summary should exist");
    assert_eq!(thread.last_reply_text, "Deploy succeeded v42");
    assert_eq!(thread.last_reply_sender_name, "Deploy Bot");
}

#[tokio::test]
async fn triage_lists_scope_to_workspace_format_dm_names_and_hide_avatars() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = &_test_db.pool;
    let fx = setup(pool, true).await;

    // Create a second workspace for fx.user1 and fx.user2.
    let ws2 = Uuid::new_v4();
    let ch2 = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO workspaces (id, name, slug, created_by)
         VALUES ($1, 'Other WS', 'other-ws', $2)",
    )
    .bind(ws2)
    .bind(fx.user1)
    .execute(pool)
    .await
    .unwrap();
    for (uid, role) in [(fx.user1, "owner"), (fx.user2, "member")] {
        sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, $3)")
            .bind(ws2)
            .bind(uid)
            .bind(role)
            .execute(pool)
            .await
            .unwrap();
    }
    sqlx::query(
        "INSERT INTO channels (id, workspace_id, name, topic, kind, created_by)
         VALUES ($1, $2, 'ws2-only', '', 'public', $3)",
    )
    .bind(ch2)
    .bind(ws2)
    .bind(fx.user1)
    .execute(pool)
    .await
    .unwrap();
    for uid in [fx.user1, fx.user2] {
        sqlx::query("INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2)")
            .bind(ch2)
            .bind(uid)
            .execute(pool)
            .await
            .unwrap();
    }

    // Create a 1:1 DM in Workspace A between Alice (user1) and Bob (user2).
    let dm = db::create_direct_channel(pool, fx.workspace, fx.user1, &[fx.user2])
        .await
        .unwrap();
    assert!(dm.name.starts_with("dm-"));

    // Upload a real attachment in Workspace A AND an avatar file for Alice.
    let dm_file_id = Uuid::new_v4();
    let avatar_file_id = Uuid::new_v4();
    for (fid, name, mime) in [
        (dm_file_id, "roadmap.pdf", "application/pdf"),
        (avatar_file_id, "avatar.png", "image/png"),
    ] {
        sqlx::query(
            "INSERT INTO files
             (id, workspace_id, uploader_id, object_key, name, mime, size, checksum, uploaded_at)
             VALUES ($1, $2, $3, $4, $5, $6, 128, 'abc', now())",
        )
        .bind(fid)
        .bind(fx.workspace)
        .bind(fx.user1)
        .bind(fid.to_string())
        .bind(name)
        .bind(mime)
        .execute(pool)
        .await
        .unwrap();
    }
    sqlx::query("UPDATE users SET avatar_file_id = $2 WHERE id = $1")
        .bind(fx.user1)
        .bind(avatar_file_id)
        .execute(pool)
        .await
        .unwrap();

    // Post a DM message with attachment & mention, plus a thread with Alice's own reply and Bob's reply.
    let (dm_msg, _) = messages::create_message(
        pool,
        dm.id,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": "Hey @Bob check roadmap",
            "attachments": [{
                "file_id": dm_file_id,
                "name": "roadmap.pdf",
                "mime": "application/pdf",
                "size": 128
            }]
        }),
        None,
    )
    .await
    .unwrap();
    messages::create_message(
        pool,
        dm.id,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "Alice self reply" }),
        Some(dm_msg.id),
    )
    .await
    .unwrap();
    let (bob_dm_reply, _) = messages::create_message(
        pool,
        dm.id,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "@Alice looks great" }),
        Some(dm_msg.id),
    )
    .await
    .unwrap();
    messages::save_later(pool, bob_dm_reply.id, fx.user1)
        .await
        .unwrap();
    messages::save_message(pool, bob_dm_reply.id, fx.user1)
        .await
        .unwrap();

    // Post noise in Workspace B (mention, thread, later, saved).
    let (ws2_root, _) = messages::create_message(
        pool,
        ch2,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "@Alice in workspace 2" }),
        None,
    )
    .await
    .unwrap();
    messages::create_message(
        pool,
        ch2,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "ws2 reply" }),
        Some(ws2_root.id),
    )
    .await
    .unwrap();
    messages::save_later(pool, ws2_root.id, fx.user1)
        .await
        .unwrap();
    messages::save_message(pool, ws2_root.id, fx.user1)
        .await
        .unwrap();

    // Every list scoped to Workspace A must ONLY contain Workspace A items and display "Bob" (not "dm-...").
    let ws_a_mentions =
        messages::list_mentions_in_workspace(pool, fx.user1, false, Some(fx.workspace))
            .await
            .unwrap();
    assert_eq!(ws_a_mentions.len(), 1);
    assert_eq!(ws_a_mentions[0].message.id, bob_dm_reply.id);
    assert_eq!(ws_a_mentions[0].channel_name, "Bob");

    let ws_a_threads = messages::list_threads_in_workspace(pool, fx.user1, Some(fx.workspace))
        .await
        .unwrap();
    assert_eq!(ws_a_threads.len(), 1);
    assert_eq!(ws_a_threads[0].parent.id, dm_msg.id);
    assert_eq!(ws_a_threads[0].channel_name, "Bob");
    // Only Bob's reply counts as unread for Alice; Alice's own reply is excluded!
    assert_eq!(ws_a_threads[0].unread_reply_count, 1);

    let ws_a_later = messages::list_later_in_workspace(pool, fx.user1, Some(fx.workspace))
        .await
        .unwrap();
    assert_eq!(ws_a_later.len(), 1);
    assert_eq!(ws_a_later[0].message.id, bob_dm_reply.id);
    assert_eq!(ws_a_later[0].channel_name, "Bob");

    let ws_a_saved = messages::list_saved_in_workspace(pool, fx.user1, Some(fx.workspace))
        .await
        .unwrap();
    assert_eq!(ws_a_saved.len(), 1);
    assert_eq!(ws_a_saved[0].message.id, bob_dm_reply.id);
    assert_eq!(ws_a_saved[0].channel_name, "Bob");

    // Workspace files exclude Alice's avatar and resolve DM title + channel_id.
    let ws_a_files = files::list_workspace_files(pool, fx.workspace, fx.user1)
        .await
        .unwrap();
    assert_eq!(ws_a_files.len(), 1);
    assert_eq!(ws_a_files[0].id, dm_file_id);
    assert_eq!(ws_a_files[0].channel_name.as_deref(), Some("Bob"));
    assert_eq!(ws_a_files[0].channel_id, Some(dm.id));
}

#[tokio::test]
async fn deleting_thread_root_hides_orphaned_replies_from_triage_and_unreads() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = &_test_db.pool;
    let fx = setup(pool, true).await;

    let (root, _) = messages::create_message(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "thread root" }),
        None,
    )
    .await
    .unwrap();
    let (reply, _) = messages::create_message(
        pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "@Alice reply in thread" }),
        Some(root.id),
    )
    .await
    .unwrap();
    messages::save_later(pool, root.id, fx.user1).await.unwrap();
    messages::save_later(pool, reply.id, fx.user1)
        .await
        .unwrap();
    messages::save_message(pool, reply.id, fx.user1)
        .await
        .unwrap();

    // Before deleting root, Alice sees the mention, later items, saved item, reply via fetch_message, and unread_mention_count == 1.
    let fetched_before = messages::fetch_message(pool, reply.id, fx.user1)
        .await
        .unwrap();
    assert_eq!(fetched_before.id, reply.id);
    let channels_before = db::channels_for_user(pool, fx.workspace, fx.user1)
        .await
        .unwrap();
    assert_eq!(channels_before[0].unread_mention_count, 1);

    // Delete root message.
    messages::delete_message(pool, root.id, fx.user1)
        .await
        .unwrap();

    // Single-message fetch and edit both return 404 for replies under a deleted root,
    // and edit_message must NOT commit body/edited_at mutations before failing.
    assert!(matches!(
        messages::fetch_message(pool, reply.id, fx.user1).await,
        Err(ApiError::NotFound)
    ));
    assert!(matches!(
        messages::edit_message(
            pool,
            reply.id,
            fx.user2,
            json!({ "text": "mutated orphan" })
        )
        .await,
        Err(ApiError::NotFound)
    ));
    let (reply_text, reply_edited): (String, Option<chrono::DateTime<chrono::Utc>>) =
        sqlx::query_as("SELECT body ->> 'text', edited_at FROM messages WHERE id = $1")
            .bind(reply.id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(reply_text, "@Alice reply in thread");
    assert!(reply_edited.is_none());

    // Direct later row for root is deleted too.
    let root_later: (i64,) =
        sqlx::query_as("SELECT count(*) FROM later_items WHERE message_id = $1")
            .bind(root.id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(root_later.0, 0);

    // Orphaned reply no longer leaks into mentions, later, saved, or unread_mention_count!
    assert!(
        messages::list_mentions_in_workspace(pool, fx.user1, false, Some(fx.workspace))
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        messages::list_later_in_workspace(pool, fx.user1, Some(fx.workspace))
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        messages::list_saved_in_workspace(pool, fx.user1, Some(fx.workspace))
            .await
            .unwrap()
            .is_empty()
    );
    let channels_after = db::channels_for_user(pool, fx.workspace, fx.user1)
        .await
        .unwrap();
    assert_eq!(channels_after[0].unread_mention_count, 0);
}

#[tokio::test]
async fn concurrent_reply_edit_and_root_delete_never_commits_then_returns_not_found() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = &_test_db.pool;
    let fx = setup(pool, true).await;

    for i in 0..16 {
        let (root, _) = messages::create_message(
            pool,
            fx.channel,
            fx.user1,
            Uuid::new_v4(),
            json!({ "text": format!("root {i}") }),
            None,
        )
        .await
        .unwrap();
        let (reply, _) = messages::create_message(
            pool,
            fx.channel,
            fx.user2,
            Uuid::new_v4(),
            json!({ "text": "original reply" }),
            Some(root.id),
        )
        .await
        .unwrap();
        messages::toggle_reaction(pool, reply.id, fx.user1, "thumbsup")
            .await
            .unwrap();
        messages::save_message(pool, reply.id, fx.user2)
            .await
            .unwrap();

        let (edit_res, delete_res) = tokio::join!(
            messages::edit_message(
                pool,
                reply.id,
                fx.user2,
                json!({ "text": "@Alice edited reply" }),
            ),
            messages::delete_message(pool, root.id, fx.user1),
        );
        delete_res.unwrap();

        let (db_text, db_edited): (String, Option<chrono::DateTime<chrono::Utc>>) =
            sqlx::query_as("SELECT body ->> 'text', edited_at FROM messages WHERE id = $1")
                .bind(reply.id)
                .fetch_one(pool)
                .await
                .unwrap();

        match edit_res {
            Ok(edited) => {
                assert_eq!(edited.body["text"], "@Alice edited reply");
                assert!(edited.edited_at.is_some());
                assert!(edited.mentions.contains(&fx.user1));
                assert!(edited.saved);
                assert_eq!(edited.reactions.len(), 1);
                assert_eq!(db_text, "@Alice edited reply");
                assert!(db_edited.is_some());
            }
            Err(ApiError::NotFound) => {
                assert_eq!(db_text, "original reply");
                assert!(db_edited.is_none());
            }
            Err(other) => panic!("unexpected edit_message error: {other:?}"),
        }
    }
}

#[tokio::test]
async fn concurrent_thread_reply_and_root_delete_never_orphans_reply_attachments() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = &_test_db.pool;
    let fx = setup(pool, true).await;

    for i in 0..16 {
        let (root, _) = messages::create_message(
            pool,
            fx.channel,
            fx.user1,
            Uuid::new_v4(),
            json!({ "text": format!("root {i}") }),
            None,
        )
        .await
        .unwrap();
        let attachment = files::create_file(
            pool,
            fx.workspace,
            fx.user1,
            "racing-reply.png",
            "image/png",
            1024,
            "",
        )
        .await
        .unwrap();
        sqlx::query("UPDATE files SET uploaded_at = now() WHERE id = $1")
            .bind(attachment.id)
            .execute(pool)
            .await
            .unwrap();

        let (send_res, delete_res) = tokio::join!(
            messages::create_message(
                pool,
                fx.channel,
                fx.user1,
                Uuid::new_v4(),
                json!({
                    "text": "racing reply",
                    "attachments": [{ "file_id": attachment.id.to_string() }],
                }),
                Some(root.id),
            ),
            messages::delete_message(pool, root.id, fx.user1),
        );
        delete_res.unwrap();

        let file_still_exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM files WHERE id = $1)")
                .bind(attachment.id)
                .fetch_one(pool)
                .await
                .unwrap();
        match send_res {
            Ok((reply, _)) => {
                // A reply that committed before the root deletion must be part
                // of the cascade, otherwise its attachment stays orphaned in
                // Files Center while the reply is hidden by the deleted root.
                assert!(
                    !file_still_exists,
                    "root deletion must cascade the racing reply's attachment"
                );
                let reply_alive: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM messages WHERE id = $1 AND deleted_at IS NULL",
                )
                .bind(reply.id)
                .fetch_one(pool)
                .await
                .unwrap();
                assert_eq!(reply_alive, 1);
            }
            Err(ApiError::NotFound) => {
                // The root deletion won the race; the send never attached the
                // file, so the upload remains a deletable draft.
                assert!(
                    file_still_exists,
                    "a rejected reply must not delete its draft attachment"
                );
            }
            Err(other) => panic!("unexpected create_message error: {other:?}"),
        }
    }
}

#[tokio::test]
async fn direct_channel_display_names_are_resolved_across_all_views() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = &_test_db.pool;
    let fx = setup(pool, true).await;
    let carol = add_workspace_user(pool, fx.workspace, "Carol").await;

    // 1. 1v1 DM between Alice and Bob: every aggregated view must resolve the
    // peer's display name rather than leaking the internal `dm-<uuid>` name.
    let dm = db::create_direct_channel(pool, fx.workspace, fx.user1, &[fx.user2])
        .await
        .unwrap();
    assert!(dm.name.starts_with("dm-"));

    let uploaded = files::create_file(
        pool,
        fx.workspace,
        fx.user1,
        "dm-spec.txt",
        "text/plain",
        12,
        &files::checksum_hex(b"hello direct"),
    )
    .await
    .unwrap();
    let claimed = files::claim_upload(pool, uploaded.id, fx.user1)
        .await
        .unwrap();
    files::finish_upload(
        pool,
        uploaded.id,
        fx.user1,
        claimed.upload_lease.unwrap(),
        12,
        &files::checksum_hex(b"hello direct"),
    )
    .await
    .unwrap();

    let (root_msg, _) = messages::create_message(
        pool,
        dm.id,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": "@Bob 请看私信文档",
            "attachments": [{
                "file_id": uploaded.id,
                "name": "dm-spec.txt",
                "mime": "text/plain",
                "size": 12
            }]
        }),
        None,
    )
    .await
    .unwrap();
    messages::create_message(
        pool,
        dm.id,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "收到，我来跟进" }),
        Some(root_msg.id),
    )
    .await
    .unwrap();
    messages::pin_message(pool, root_msg.id, fx.user1)
        .await
        .unwrap();
    messages::save_later(pool, root_msg.id, fx.user2)
        .await
        .unwrap();
    messages::save_message(pool, root_msg.id, fx.user2)
        .await
        .unwrap();
    drafts::save_draft(pool, dm.id, fx.user2, None, "私信草稿")
        .await
        .unwrap();

    let bob_mentions = messages::list_mentions(pool, fx.user2, false)
        .await
        .unwrap();
    assert_eq!(bob_mentions[0].channel_name, "Alice");

    let bob_later = messages::list_later(pool, fx.user2).await.unwrap();
    assert_eq!(bob_later[0].channel_name, "Alice");

    let bob_saved = messages::list_saved(pool, fx.user2).await.unwrap();
    assert_eq!(bob_saved[0].channel_name, "Alice");

    let alice_pinned = messages::list_pinned(pool, dm.id, fx.user1).await.unwrap();
    assert_eq!(alice_pinned[0].channel_name, "Bob");
    let bob_pinned = messages::list_pinned(pool, dm.id, fx.user2).await.unwrap();
    assert_eq!(bob_pinned[0].channel_name, "Alice");

    let alice_threads = messages::list_threads(pool, fx.user1).await.unwrap();
    let dm_thread_alice = alice_threads
        .iter()
        .find(|t| t.parent.id == root_msg.id)
        .unwrap();
    assert_eq!(dm_thread_alice.channel_name, "Bob");

    let bob_threads = messages::list_threads(pool, fx.user2).await.unwrap();
    let dm_thread_bob = bob_threads
        .iter()
        .find(|t| t.parent.id == root_msg.id)
        .unwrap();
    assert_eq!(dm_thread_bob.channel_name, "Alice");

    let bob_drafts = drafts::list_drafts(pool, fx.user2).await.unwrap();
    assert_eq!(bob_drafts[0].channel_name, "Alice");

    let alice_files = files::list_workspace_files(pool, fx.workspace, fx.user1)
        .await
        .unwrap();
    assert_eq!(alice_files[0].channel_id, Some(dm.id));
    assert_eq!(alice_files[0].channel_kind.as_deref(), Some("direct"));
    assert_eq!(alice_files[0].channel_name.as_deref(), Some("Bob"));

    let bob_files = files::list_workspace_files(pool, fx.workspace, fx.user2)
        .await
        .unwrap();
    assert_eq!(bob_files[0].channel_id, Some(dm.id));
    assert_eq!(bob_files[0].channel_kind.as_deref(), Some("direct"));
    assert_eq!(bob_files[0].channel_name.as_deref(), Some("Alice"));

    // 2. 3-person Group DM: uses joined member names by default, switches to
    // custom group title once renamed, and propagates `topic` to notification
    // preference overrides.
    let group_dm = db::create_direct_channel(pool, fx.workspace, fx.user1, &[fx.user2, carol])
        .await
        .unwrap();
    let (group_msg, _) = messages::create_message(
        pool,
        group_dm.id,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "@Bob 群聊讨论" }),
        None,
    )
    .await
    .unwrap();
    messages::pin_message(pool, group_msg.id, fx.user1)
        .await
        .unwrap();
    db::set_channel_notification_level(pool, group_dm.id, fx.user1, "mentions")
        .await
        .unwrap();

    let default_pinned = messages::list_pinned(pool, group_dm.id, fx.user1)
        .await
        .unwrap();
    assert_eq!(default_pinned[0].channel_name, "Bob、Carol");

    db::update_group_direct_title(pool, group_dm.id, fx.user1, "发布作战室")
        .await
        .unwrap();
    let renamed_pinned = messages::list_pinned(pool, group_dm.id, fx.user1)
        .await
        .unwrap();
    assert_eq!(renamed_pinned[0].channel_name, "发布作战室");

    let prefs = db::channel_notification_preferences(pool, fx.workspace, fx.user1)
        .await
        .unwrap();
    let group_pref = prefs
        .iter()
        .find(|p| p.channel_id == group_dm.id)
        .expect("group DM override should exist");
    assert_eq!(group_pref.topic, "发布作战室");
}

#[tokio::test]
async fn duplicate_display_name_mentions_respect_explicit_user_ids() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = &_test_db.pool;
    let fx = setup(pool, true).await;
    let second_bob = add_workspace_user(pool, fx.workspace, "Bob").await;
    db::add_channel_member(pool, fx.channel, second_bob, fx.user1)
        .await
        .unwrap();

    // Picking the second "Bob" via mention_user_ids must notify ONLY second_bob.
    let (targeted, _) = messages::create_message(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": "@Bob 请确认发布单",
            "mention_user_ids": [second_bob],
        }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(targeted.mentions, vec![second_bob]);
    assert!(targeted.body.get("mention_user_ids").is_none());

    // Repeating @Bob in the same message when only second_bob was selected must
    // not spill over to the first Bob.
    let (repeated, _) = messages::create_message(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": "@Bob 再提醒一下 @Bob",
            "mention_user_ids": [second_bob],
        }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(repeated.mentions, vec![second_bob]);

    // Selecting both same-named members notifies both when mentioned twice.
    let (both, _) = messages::create_message(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": "@Bob 和 @Bob 一起评审",
            "mention_user_ids": [second_bob, fx.user2],
        }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(both.mentions, vec![second_bob, fx.user2]);

    // Removing @Bob from text must not mention anyone even if mention_user_ids was sent.
    let (removed, _) = messages::create_message(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": "已经改掉了",
            "mention_user_ids": [second_bob],
        }),
        None,
    )
    .await
    .unwrap();
    assert!(removed.mentions.is_empty());

    // Verify mentions list only shows the targeted Bob, not the first Bob.
    let first_bob_mentions =
        messages::list_mentions_in_workspace(pool, fx.user2, false, Some(fx.workspace))
            .await
            .unwrap();
    let second_bob_mentions =
        messages::list_mentions_in_workspace(pool, second_bob, false, Some(fx.workspace))
            .await
            .unwrap();
    assert!(
        !first_bob_mentions
            .iter()
            .any(|m| m.message.id == targeted.id || m.message.id == repeated.id)
    );
    assert!(
        second_bob_mentions
            .iter()
            .any(|m| m.message.id == targeted.id)
    );
    assert!(
        second_bob_mentions
            .iter()
            .any(|m| m.message.id == repeated.id)
    );
}

#[tokio::test]
async fn broadcast_mentions_expand_for_channels_group_dms_edits_and_webhooks() {
    use std::collections::HashSet;

    let _test_db = crate::test_db::TestDb::new().await;
    let pool = &_test_db.pool;
    let fx = setup(pool, true).await;
    let carol = add_workspace_user(pool, fx.workspace, "Carol").await;
    let deactivated = add_workspace_user(pool, fx.workspace, "Gone").await;
    let longer_name = add_workspace_user(pool, fx.workspace, "所有人测试").await;
    for member in [carol, deactivated, longer_name] {
        db::add_channel_member(pool, fx.channel, member, fx.user1)
            .await
            .unwrap();
    }
    db::deactivate_workspace_member(pool, fx.workspace, deactivated, fx.user1)
        .await
        .unwrap();

    // 1. @所有人 in a channel mentions every active member except the sender.
    let (zh_all, _) = messages::create_message(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "@所有人 下午三点同步进度" }),
        None,
    )
    .await
    .unwrap();
    let expected_others: HashSet<Uuid> = [fx.user2, carol, longer_name].into_iter().collect();
    assert_eq!(
        zh_all.mentions.iter().copied().collect::<HashSet<_>>(),
        expected_others
    );
    assert!(!zh_all.mentions.contains(&fx.user1));
    assert!(!zh_all.mentions.contains(&deactivated));
    // Broadcast @所有人 must NOT auto-follow recipients into the thread.
    for recipient in [fx.user2, carol, longer_name] {
        assert!(
            !messages::is_thread_followed(pool, recipient, zh_all.id)
                .await
                .unwrap(),
            "broadcast mention must not auto-follow {recipient}"
        );
    }

    // 1b. Combining @所有人 with a direct @Carol auto-follows ONLY Carol.
    let combined = messages::create_message_detailed(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "@所有人 @Carol 请重点确认" }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        combined
            .message
            .mentions
            .iter()
            .copied()
            .collect::<HashSet<_>>(),
        expected_others
    );
    assert_eq!(combined.direct_mentions, vec![carol]);
    assert!(
        messages::is_thread_followed(pool, carol, combined.message.id)
            .await
            .unwrap()
    );
    assert!(
        !messages::is_thread_followed(pool, fx.user2, combined.message.id)
            .await
            .unwrap()
    );

    // Recipients see it in /v1/mentions, sender does not.
    let carol_mentions =
        messages::list_mentions_in_workspace(pool, carol, false, Some(fx.workspace))
            .await
            .unwrap();
    assert!(carol_mentions.iter().any(|m| m.message.id == zh_all.id));
    let sender_mentions =
        messages::list_mentions_in_workspace(pool, fx.user1, false, Some(fx.workspace))
            .await
            .unwrap();
    assert!(!sender_mentions.iter().any(|m| m.message.id == zh_all.id));

    // 2. @all and @EVERYONE expand case-insensitively, while email/prefix words do not.
    let (en_all, _) = messages::create_message(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "Heads up @all!" }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        en_all.mentions.iter().copied().collect::<HashSet<_>>(),
        expected_others
    );

    let (en_everyone, _) = messages::create_message(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "@EVERYONE please review" }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        en_everyone.mentions.iter().copied().collect::<HashSet<_>>(),
        expected_others
    );

    let (no_false_positive, _) = messages::create_message(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "mail user@all.com or @allen or @everyone_else" }),
        None,
    )
    .await
    .unwrap();
    assert!(no_false_positive.mentions.is_empty());

    // 3. A member whose display name is strictly longer than "所有人" is targeted individually.
    let (specific_longer, _) = messages::create_message(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "@所有人测试 请单独确认" }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(specific_longer.mentions, vec![longer_name]);

    // 4. Editing a message to add/remove @所有人 updates mentions accordingly.
    let (plain, _) = messages::create_message(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "普通消息" }),
        None,
    )
    .await
    .unwrap();
    assert!(plain.mentions.is_empty());

    let edited_add = messages::edit_message(
        pool,
        plain.id,
        fx.user1,
        json!({ "text": "@所有人 更新后的通知" }),
    )
    .await
    .unwrap();
    assert_eq!(
        edited_add.mentions.iter().copied().collect::<HashSet<_>>(),
        expected_others
    );
    let edited_remove =
        messages::edit_message(pool, plain.id, fx.user1, json!({ "text": "取消全体通知" }))
            .await
            .unwrap();
    assert!(edited_remove.mentions.is_empty());

    // 5. Webhook @所有人 notifies all active members including the webhook creator,
    // without auto-following them into the thread unless directly mentioned.
    let webhook_outcome = messages::create_webhook_message_detailed(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "sender_name": "CI Bot", "text": "@所有人 构建完成" }),
    )
    .await
    .unwrap();
    let webhook_msg = webhook_outcome.message;
    let expected_all: HashSet<Uuid> = [fx.user1, fx.user2, carol, longer_name]
        .into_iter()
        .collect();
    assert_eq!(
        webhook_msg.mentions.iter().copied().collect::<HashSet<_>>(),
        expected_all
    );
    assert!(webhook_outcome.direct_mentions.is_empty());
    for member in [fx.user1, fx.user2, carol, longer_name] {
        assert!(
            !messages::is_thread_followed(pool, member, webhook_msg.id)
                .await
                .unwrap()
        );
    }

    let webhook_direct = messages::create_webhook_message_detailed(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "sender_name": "CI Bot", "text": "@所有人 @Carol 请检查日志" }),
    )
    .await
    .unwrap();
    assert_eq!(webhook_direct.direct_mentions, vec![carol]);
    assert!(
        messages::is_thread_followed(pool, carol, webhook_direct.message.id)
            .await
            .unwrap()
    );
    assert!(
        !messages::is_thread_followed(pool, fx.user2, webhook_direct.message.id)
            .await
            .unwrap()
    );

    // 6. Group DM (>= 3 members) supports @所有人; 1v1 DM does not broadcast.
    let group_dm = db::create_direct_channel(pool, fx.workspace, fx.user1, &[fx.user2, carol])
        .await
        .unwrap();
    let (group_all, _) = messages::create_message(
        pool,
        group_dm.id,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "@所有人 群聊同步" }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        group_all.mentions.iter().copied().collect::<HashSet<_>>(),
        [fx.user2, carol].into_iter().collect::<HashSet<_>>()
    );

    // 6b. Deactivating one member of a 3-person Group DM keeps @所有人 working
    // for the remaining active members (matching client `participants.length >= 3`).
    db::deactivate_workspace_member(pool, fx.workspace, carol, fx.user1)
        .await
        .unwrap();
    let (group_all_after_deactivate, _) = messages::create_message(
        pool,
        group_dm.id,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "@所有人 成员停用后继续同步" }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(group_all_after_deactivate.mentions, vec![fx.user2]);
    assert!(
        !messages::is_thread_followed(pool, fx.user2, group_all_after_deactivate.id)
            .await
            .unwrap()
    );

    let dm_1v1 = db::create_direct_channel(pool, fx.workspace, fx.user1, &[fx.user2])
        .await
        .unwrap();
    let (dm_all, _) = messages::create_message(
        pool,
        dm_1v1.id,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "@所有人 你好" }),
        None,
    )
    .await
    .unwrap();
    assert!(dm_all.mentions.is_empty());

    // 7. Editing a message that explicitly targeted a member named `all` must
    // preserve the personal mention (never turn it into a channel broadcast),
    // and editing a message with both member `all` + broadcast `@all` preserves both.
    let member_all = add_workspace_user(pool, fx.workspace, "all").await;
    db::add_channel_member(pool, fx.channel, member_all, fx.user1)
        .await
        .unwrap();

    let personal_all_created = messages::create_message_detailed(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": "@all 请确认",
            "mention_user_ids": [member_all],
        }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(personal_all_created.message.mentions, vec![member_all]);
    assert_eq!(personal_all_created.direct_mentions, vec![member_all]);
    assert!(
        personal_all_created
            .message
            .body
            .get("mention_all")
            .is_none()
    );

    let personal_all_edited = messages::edit_message(
        pool,
        personal_all_created.message.id,
        fx.user1,
        json!({ "text": "@all 请今天下班前确认" }),
    )
    .await
    .unwrap();
    assert_eq!(
        personal_all_edited.mentions,
        vec![member_all],
        "editing a personal @all mention must not expand into a broadcast"
    );

    // Simultaneous selection of member `all` + broadcast `@all` (`mention_all: true`)
    // notifies everyone while keeping `member_all` as direct mention, across edits too.
    let both_created = messages::create_message_detailed(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": "@all @all please review",
            "mention_user_ids": [member_all],
            "mention_all": true,
        }),
        None,
    )
    .await
    .unwrap();
    let expected_with_member_all: HashSet<Uuid> =
        [fx.user2, longer_name, member_all].into_iter().collect();
    assert_eq!(
        both_created
            .message
            .mentions
            .iter()
            .copied()
            .collect::<HashSet<_>>(),
        expected_with_member_all
    );
    assert_eq!(both_created.direct_mentions, vec![member_all]);
    assert!(both_created.message.body.get("mention_all").is_none());

    let both_edited = messages::edit_message(
        pool,
        both_created.message.id,
        fx.user1,
        json!({ "text": "@all @all updated schedule" }),
    )
    .await
    .unwrap();
    assert_eq!(
        both_edited.mentions.iter().copied().collect::<HashSet<_>>(),
        expected_with_member_all
    );

    // Duplicate display name disambiguation is also preserved across edits.
    let bob_dup = add_workspace_user(pool, fx.workspace, "Bob").await;
    db::add_channel_member(pool, fx.channel, bob_dup, fx.user1)
        .await
        .unwrap();
    let dup_created = messages::create_message_detailed(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": "@Bob 请跟进",
            "mention_user_ids": [bob_dup],
        }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(dup_created.message.mentions, vec![bob_dup]);
    let dup_edited = messages::edit_message(
        pool,
        dup_created.message.id,
        fx.user1,
        json!({ "text": "@Bob 请今天跟进" }),
    )
    .await
    .unwrap();
    assert_eq!(dup_edited.mentions, vec![bob_dup]);

    // 8. Longer member name `all hands` must not hijack explicit `mention_all: true`
    // in `@all hands on deck`, and stays broadcast across subsequent edits.
    let all_hands = add_workspace_user(pool, fx.workspace, "all hands").await;
    db::add_channel_member(pool, fx.channel, all_hands, fx.user1)
        .await
        .unwrap();
    let hands_broadcast = messages::create_message_detailed(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": "@all hands on deck",
            "mention_all": true,
        }),
        None,
    )
    .await
    .unwrap();
    let expected_all_hands_broadcast: HashSet<Uuid> =
        [fx.user2, longer_name, member_all, bob_dup, all_hands]
            .into_iter()
            .collect();
    assert_eq!(
        hands_broadcast
            .message
            .mentions
            .iter()
            .copied()
            .collect::<HashSet<_>>(),
        expected_all_hands_broadcast
    );
    assert!(hands_broadcast.direct_mentions.is_empty());

    let hands_broadcast_edited = messages::edit_message(
        pool,
        hands_broadcast.message.id,
        fx.user1,
        json!({ "text": "@all hands on deck ASAP" }),
    )
    .await
    .unwrap();
    assert_eq!(
        hands_broadcast_edited
            .mentions
            .iter()
            .copied()
            .collect::<HashSet<_>>(),
        expected_all_hands_broadcast
    );

    // 8b. P2 regression: selecting shorter member `all` and typing `@all hands are needed`
    // must mention ONLY `member_all` (NOT the longer-named `all hands` member).
    let short_selected_over_longer = messages::create_message_detailed(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": "@all hands are needed",
            "mention_user_ids": [member_all],
        }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        short_selected_over_longer.message.mentions,
        vec![member_all]
    );
    assert_eq!(short_selected_over_longer.direct_mentions, vec![member_all]);
    let short_selected_edited = messages::edit_message(
        pool,
        short_selected_over_longer.message.id,
        fx.user1,
        json!({ "text": "@all hands are needed today" }),
    )
    .await
    .unwrap();
    assert_eq!(short_selected_edited.mentions, vec![member_all]);

    // 8c. P1 regression: if member `all` renames to `Avery` between autocomplete
    // selection and send, the request's valid `mention_user_ids: [member_all]`
    // must notify ONLY `member_all` and NEVER broadcast to other channel members.
    sqlx::query("UPDATE users SET display_name = 'Avery' WHERE id = $1")
        .bind(member_all)
        .execute(pool)
        .await
        .unwrap();
    let renamed_send = messages::create_message_detailed(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": "@all please check after rename",
            "mention_user_ids": [member_all],
        }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        renamed_send.message.mentions,
        vec![member_all],
        "renamed member `all` -> `Avery` must not broadcast to other members"
    );
    assert_eq!(renamed_send.direct_mentions, vec![member_all]);
    let renamed_edit_1 = messages::edit_message(
        pool,
        renamed_send.message.id,
        fx.user1,
        json!({ "text": "@all please check after rename v2" }),
    )
    .await
    .unwrap();
    assert_eq!(renamed_edit_1.mentions, vec![member_all]);
    let renamed_edit_2 = messages::edit_message(
        pool,
        renamed_send.message.id,
        fx.user1,
        json!({ "text": "@all please check after rename v3" }),
    )
    .await
    .unwrap();
    assert_eq!(renamed_edit_2.mentions, vec![member_all]);

    // 8d. P1 regression: `member_all` renamed to `Avery` — the SAME display name
    // as another explicitly selected member `avery` in `@all please coordinate with @Avery`.
    // Must notify ONLY `{member_all, avery}` (no broadcast to unrelated members),
    // and remain personal across subsequent edits (even if `@Avery` is removed).
    let avery = add_workspace_user(pool, fx.workspace, "Avery").await;
    db::add_channel_member(pool, fx.channel, avery, fx.user1)
        .await
        .unwrap();
    let collision_send = messages::create_message_detailed(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": "@all please coordinate with @Avery",
            "mention_user_ids": [member_all, avery],
        }),
        None,
    )
    .await
    .unwrap();
    let expected_collision: HashSet<Uuid> = [member_all, avery].into_iter().collect();
    assert_eq!(
        collision_send
            .message
            .mentions
            .iter()
            .copied()
            .collect::<HashSet<_>>(),
        expected_collision,
        "member `all` renamed to another selected member's name `Avery` must not broadcast"
    );
    assert_eq!(
        collision_send
            .direct_mentions
            .iter()
            .copied()
            .collect::<HashSet<_>>(),
        expected_collision
    );
    let collision_edited = messages::edit_message(
        pool,
        collision_send.message.id,
        fx.user1,
        json!({ "text": "@all please coordinate with @Avery today" }),
    )
    .await
    .unwrap();
    assert_eq!(
        collision_edited
            .mentions
            .iter()
            .copied()
            .collect::<HashSet<_>>(),
        expected_collision
    );
    let collision_removed_avery = messages::edit_message(
        pool,
        collision_send.message.id,
        fx.user1,
        json!({ "text": "@all please coordinate" }),
    )
    .await
    .unwrap();
    assert_eq!(
        collision_removed_avery.mentions.len(),
        1,
        "removing `@Avery` while keeping personal `@all` must not broadcast: {:?}",
        collision_removed_avery.mentions
    );
    assert!(expected_collision.contains(&collision_removed_avery.mentions[0]));

    // Restore display name `all` for the remaining draft & departure assertions.
    sqlx::query("UPDATE users SET display_name = 'all' WHERE id = $1")
        .bind(member_all)
        .execute(pool)
        .await
        .unwrap();

    // 8e. P2 regression: unrelated member `Bea` renames to `Beatrice` before send
    // in `@Bea please review.\n@all schedule updated` with explicit `mention_all: true`.
    // `bea` must NOT swallow the explicit `@all` broadcast.
    let bea = add_workspace_user(pool, fx.workspace, "Bea").await;
    db::add_channel_member(pool, fx.channel, bea, fx.user1)
        .await
        .unwrap();
    sqlx::query("UPDATE users SET display_name = 'Beatrice' WHERE id = $1")
        .bind(bea)
        .execute(pool)
        .await
        .unwrap();
    let bea_broadcast = messages::create_message_detailed(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": "@Bea please review.\n@all schedule updated",
            "mention_user_ids": [bea],
            "mention_all": true,
        }),
        None,
    )
    .await
    .unwrap();
    let expected_with_avery_bea: HashSet<Uuid> = [
        fx.user2,
        longer_name,
        member_all,
        bob_dup,
        all_hands,
        avery,
        bea,
    ]
    .into_iter()
    .collect();
    assert_eq!(bea_broadcast.direct_mentions, vec![bea]);
    assert_eq!(
        bea_broadcast
            .message
            .mentions
            .iter()
            .copied()
            .collect::<HashSet<_>>(),
        expected_with_avery_bea,
        "renamed unrelated member `Bea` -> `Beatrice` must not swallow explicit `@all` broadcast"
    );

    // 8f. P1 regression: editing a message to remove a broadcast `@all` line while
    // keeping two personal `@all hands` mentions must NOT expand the second
    // `@all hands` into a broadcast.
    let broadcast_and_two_hands = messages::create_message_detailed(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": "@all update\n@all hands first\n@all hands second",
            "mention_user_ids": [all_hands],
            "mention_all": true,
        }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(broadcast_and_two_hands.direct_mentions, vec![all_hands]);
    assert_eq!(
        broadcast_and_two_hands
            .message
            .mentions
            .iter()
            .copied()
            .collect::<HashSet<_>>(),
        expected_with_avery_bea
    );
    let edited_removed_broadcast = messages::edit_message(
        pool,
        broadcast_and_two_hands.message.id,
        fx.user1,
        json!({ "text": "@all hands first\n@all hands second" }),
    )
    .await
    .unwrap();
    assert_eq!(
        edited_removed_broadcast.mentions,
        vec![all_hands],
        "deleting broadcast `@all` while keeping repeated `@all hands` must not broadcast"
    );
    let edited_removed_broadcast_twice = messages::edit_message(
        pool,
        broadcast_and_two_hands.message.id,
        fx.user1,
        json!({ "text": "@all hands first\n@all hands second today" }),
    )
    .await
    .unwrap();
    assert_eq!(edited_removed_broadcast_twice.mentions, vec![all_hands]);

    // 9. Drafts persist per-span mention metadata (`DraftMentionDto`) in Postgres,
    //    and legacy clients omitting `mentions` preserve/reconcile saved targets.
    let saved_mentions = vec![crate::models::DraftMentionDto {
        start: crate::models::Utf16Offset(0),
        end: crate::models::Utf16Offset(4),
        user_id: member_all.to_string(),
        display_name: "all".to_string(),
    }];
    crate::drafts::save_draft_with_mentions(
        pool,
        fx.channel,
        fx.user1,
        None,
        "@all please check",
        Some(&saved_mentions),
        4000,
    )
    .await
    .unwrap();
    let listed_drafts = crate::drafts::list_drafts(pool, fx.user1).await.unwrap();
    let restored_draft = listed_drafts
        .iter()
        .find(|d| d.channel_id == fx.channel && d.thread_id.is_none())
        .expect("saved draft must be returned");
    assert_eq!(restored_draft.mentions, saved_mentions);

    // 9a. Legacy client appends text without sending `mentions` -> personal `@all` survives.
    crate::drafts::save_draft_with_mentions(
        pool,
        fx.channel,
        fx.user1,
        None,
        "@all please check asap",
        None,
        4000,
    )
    .await
    .unwrap();
    let after_legacy_append = crate::drafts::list_drafts(pool, fx.user1)
        .await
        .unwrap()
        .into_iter()
        .find(|d| d.channel_id == fx.channel && d.thread_id.is_none())
        .expect("draft after legacy append");
    assert_eq!(after_legacy_append.text, "@all please check asap");
    assert_eq!(after_legacy_append.mentions, saved_mentions);

    // Sending from the reopened draft keeps personal target only (no broadcast expansion).
    let reopened_explicit: Vec<Uuid> = after_legacy_append
        .mentions
        .iter()
        .filter_map(|m| Uuid::parse_str(&m.user_id).ok())
        .collect();
    let reopened_broadcast = after_legacy_append
        .mentions
        .iter()
        .any(|m| m.user_id == "__all__");
    let sent_from_draft = messages::create_message_detailed(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": after_legacy_append.text,
            "mention_user_ids": reopened_explicit,
            "mention_all": reopened_broadcast,
        }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(sent_from_draft.message.mentions, vec![member_all]);
    assert_eq!(sent_from_draft.direct_mentions, vec![member_all]);

    // 9b. Legacy client prepends UTF-16 surrogate emoji + text -> offsets shift accurately.
    crate::drafts::save_draft_with_mentions(
        pool,
        fx.channel,
        fx.user1,
        None,
        "🚀 @all please check asap",
        None,
        4000,
    )
    .await
    .unwrap();
    let after_legacy_prepend = crate::drafts::list_drafts(pool, fx.user1)
        .await
        .unwrap()
        .into_iter()
        .find(|d| d.channel_id == fx.channel && d.thread_id.is_none())
        .expect("draft after legacy prepend");
    assert_eq!(
        after_legacy_prepend.mentions,
        vec![crate::models::DraftMentionDto {
            start: crate::models::Utf16Offset(3), // '🚀' is 2 UTF-16 code units + ' ' is 1
            end: crate::models::Utf16Offset(7),
            user_id: member_all.to_string(),
            display_name: "all".to_string(),
        }]
    );

    // 9c. Legacy client deletes `@all` -> stale mention target is dropped.
    crate::drafts::save_draft_with_mentions(
        pool,
        fx.channel,
        fx.user1,
        None,
        "🚀 please check asap",
        None,
        4000,
    )
    .await
    .unwrap();
    let after_legacy_delete = crate::drafts::list_drafts(pool, fx.user1)
        .await
        .unwrap()
        .into_iter()
        .find(|d| d.channel_id == fx.channel && d.thread_id.is_none())
        .expect("draft after legacy delete");
    assert!(after_legacy_delete.mentions.is_empty());

    // 9d. New client explicitly sending `Some(&[])` clears saved mentions.
    crate::drafts::save_draft_with_mentions(
        pool,
        fx.channel,
        fx.user1,
        None,
        "@all fresh",
        Some(&saved_mentions),
        4000,
    )
    .await
    .unwrap();
    crate::drafts::save_draft_with_mentions(
        pool,
        fx.channel,
        fx.user1,
        None,
        "@all fresh",
        Some(&[]),
        4000,
    )
    .await
    .unwrap();
    let after_explicit_clear = crate::drafts::list_drafts(pool, fx.user1)
        .await
        .unwrap()
        .into_iter()
        .find(|d| d.channel_id == fx.channel && d.thread_id.is_none())
        .expect("draft after explicit clear");
    assert!(after_explicit_clear.mentions.is_empty());

    // 9e. P1 regression: draft starts with broadcast `@all` sentence followed by
    //     personal member `all` sentence; legacy client deletes the first sentence.
    //     Reconcile must drop `__all__`, keep personal `member_all` at 0..4, and
    //     sending must NOT notify unrelated channel members.
    let broadcast_then_personal = vec![
        crate::models::DraftMentionDto {
            start: crate::models::Utf16Offset(0),
            end: crate::models::Utf16Offset(4),
            user_id: "__all__".to_string(),
            display_name: "all".to_string(),
        },
        crate::models::DraftMentionDto {
            start: crate::models::Utf16Offset(18),
            end: crate::models::Utf16Offset(22),
            user_id: member_all.to_string(),
            display_name: "all".to_string(),
        },
    ];
    crate::drafts::save_draft_with_mentions(
        pool,
        fx.channel,
        fx.user1,
        None,
        "@all please check\n@all review this",
        Some(&broadcast_then_personal),
        4000,
    )
    .await
    .unwrap();
    crate::drafts::save_draft_with_mentions(
        pool,
        fx.channel,
        fx.user1,
        None,
        "@all review this",
        None,
        4000,
    )
    .await
    .unwrap();
    let after_delete_broadcast = crate::drafts::list_drafts(pool, fx.user1)
        .await
        .unwrap()
        .into_iter()
        .find(|d| d.channel_id == fx.channel && d.thread_id.is_none())
        .expect("draft after legacy deleted broadcast sentence");
    assert_eq!(after_delete_broadcast.text, "@all review this");
    assert_eq!(
        after_delete_broadcast.mentions,
        vec![crate::models::DraftMentionDto {
            start: crate::models::Utf16Offset(0),
            end: crate::models::Utf16Offset(4),
            user_id: member_all.to_string(),
            display_name: "all".to_string(),
        }]
    );
    let sent_personal_only = messages::create_message_detailed(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": after_delete_broadcast.text,
            "mention_user_ids": after_delete_broadcast
                .mentions
                .iter()
                .filter_map(|m| Uuid::parse_str(&m.user_id).ok())
                .collect::<Vec<_>>(),
            "mention_all": after_delete_broadcast
                .mentions
                .iter()
                .any(|m| m.user_id == "__all__"),
        }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(sent_personal_only.message.mentions, vec![member_all]);
    assert_eq!(sent_personal_only.direct_mentions, vec![member_all]);

    // 9f. P1 regression: colon after `@all` (`@all: Broadcast update. @all: Review privately`)
    //     and prepended code block example (` ```\n@all review\n``` `) must keep personal target.
    let colon_mentions = vec![
        crate::models::DraftMentionDto {
            start: crate::models::Utf16Offset(0),
            end: crate::models::Utf16Offset(4),
            user_id: "__all__".to_string(),
            display_name: "all".to_string(),
        },
        crate::models::DraftMentionDto {
            start: crate::models::Utf16Offset(24),
            end: crate::models::Utf16Offset(28),
            user_id: member_all.to_string(),
            display_name: "all".to_string(),
        },
    ];
    crate::drafts::save_draft_with_mentions(
        pool,
        fx.channel,
        fx.user1,
        None,
        "@all: Broadcast update. @all: Review privately",
        Some(&colon_mentions),
        4000,
    )
    .await
    .unwrap();
    crate::drafts::save_draft_with_mentions(
        pool,
        fx.channel,
        fx.user1,
        None,
        "@all: Review privately",
        None,
        4000,
    )
    .await
    .unwrap();
    let after_colon_delete = crate::drafts::list_drafts(pool, fx.user1)
        .await
        .unwrap()
        .into_iter()
        .find(|d| d.channel_id == fx.channel && d.thread_id.is_none())
        .expect("draft after deleting colon broadcast sentence");
    assert_eq!(
        after_colon_delete.mentions,
        vec![crate::models::DraftMentionDto {
            start: crate::models::Utf16Offset(0),
            end: crate::models::Utf16Offset(4),
            user_id: member_all.to_string(),
            display_name: "all".to_string(),
        }]
    );

    // Prepend a fenced code block containing identical text and append to the body.
    let with_code_block = "```\n@all: Review privately\n```\n@all: Review privately asap";
    let body_at = with_code_block.rfind("@all").unwrap();
    crate::drafts::save_draft_with_mentions(
        pool,
        fx.channel,
        fx.user1,
        None,
        with_code_block,
        None,
        4000,
    )
    .await
    .unwrap();
    let after_code_prepend = crate::drafts::list_drafts(pool, fx.user1)
        .await
        .unwrap()
        .into_iter()
        .find(|d| d.channel_id == fx.channel && d.thread_id.is_none())
        .expect("draft after prepending code block");
    assert_eq!(
        after_code_prepend.mentions,
        vec![crate::models::DraftMentionDto {
            start: crate::models::Utf16Offset(body_at as u32),
            end: crate::models::Utf16Offset((body_at + 4) as u32),
            user_id: member_all.to_string(),
            display_name: "all".to_string(),
        }]
    );
    let sent_with_code = messages::create_message_detailed(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": after_code_prepend.text,
            "mention_user_ids": after_code_prepend
                .mentions
                .iter()
                .filter_map(|m| Uuid::parse_str(&m.user_id).ok())
                .collect::<Vec<_>>(),
            "mention_all": after_code_prepend
                .mentions
                .iter()
                .any(|m| m.user_id == "__all__"),
        }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(sent_with_code.message.mentions, vec![member_all]);
    assert_eq!(sent_with_code.direct_mentions, vec![member_all]);

    // 9g. P1 regressions:
    //   (a) Two paragraphs both starting with `@all: Quick note.` — deleting the
    //       broadcast paragraph via a legacy draft save must drop `__all__` and
    //       keep only `member_all`.
    let shared_quick_note =
        "@all: Quick note. Broadcast update.\n\n@all: Quick note. Review privately.";
    let shared_quick_note_second = shared_quick_note.rfind("@all").unwrap();
    let shared_quick_note_mentions = vec![
        crate::models::DraftMentionDto {
            start: crate::models::Utf16Offset(0),
            end: crate::models::Utf16Offset(4),
            user_id: "__all__".to_string(),
            display_name: "all".to_string(),
        },
        crate::models::DraftMentionDto {
            start: crate::models::Utf16Offset(shared_quick_note_second as u32),
            end: crate::models::Utf16Offset((shared_quick_note_second + 4) as u32),
            user_id: member_all.to_string(),
            display_name: "all".to_string(),
        },
    ];
    crate::drafts::save_draft_with_mentions(
        pool,
        fx.channel,
        fx.user1,
        None,
        shared_quick_note,
        Some(&shared_quick_note_mentions),
        4000,
    )
    .await
    .unwrap();
    crate::drafts::save_draft_with_mentions(
        pool,
        fx.channel,
        fx.user1,
        None,
        "@all: Quick note. Review privately.",
        None,
        4000,
    )
    .await
    .unwrap();
    let after_quick_note_delete = crate::drafts::list_drafts(pool, fx.user1)
        .await
        .unwrap()
        .into_iter()
        .find(|d| d.channel_id == fx.channel && d.thread_id.is_none())
        .expect("draft after deleting shared quick-note broadcast");
    assert_eq!(
        after_quick_note_delete.mentions,
        vec![crate::models::DraftMentionDto {
            start: crate::models::Utf16Offset(0),
            end: crate::models::Utf16Offset(4),
            user_id: member_all.to_string(),
            display_name: "all".to_string(),
        }]
    );
    let sent_quick_note = messages::create_message_detailed(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": after_quick_note_delete.text,
            "mention_user_ids": after_quick_note_delete
                .mentions
                .iter()
                .filter_map(|m| Uuid::parse_str(&m.user_id).ok())
                .collect::<Vec<_>>(),
            "mention_all": after_quick_note_delete
                .mentions
                .iter()
                .any(|m| m.user_id == "__all__"),
        }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(sent_quick_note.message.mentions, vec![member_all]);
    assert_eq!(sent_quick_note.direct_mentions, vec![member_all]);

    //   (b) 160 lines of `@all hands` + deleted `@all broadcast` + `@all review privately`
    //       must NOT re-attach deleted `__all__` onto any `@all hands` line.
    let prefix_160 = "@all hands\n".repeat(160);
    let old_160 = format!("{prefix_160}@all broadcast\n@all review privately");
    let bcast_160_pos = prefix_160.len();
    let personal_160_pos = old_160.rfind("@all").unwrap();
    let mentions_160 = vec![
        crate::models::DraftMentionDto {
            start: crate::models::Utf16Offset(bcast_160_pos as u32),
            end: crate::models::Utf16Offset((bcast_160_pos + 4) as u32),
            user_id: "__all__".to_string(),
            display_name: "all".to_string(),
        },
        crate::models::DraftMentionDto {
            start: crate::models::Utf16Offset(personal_160_pos as u32),
            end: crate::models::Utf16Offset((personal_160_pos + 4) as u32),
            user_id: member_all.to_string(),
            display_name: "all".to_string(),
        },
    ];
    crate::drafts::save_draft_with_mentions(
        pool,
        fx.channel,
        fx.user1,
        None,
        &old_160,
        Some(&mentions_160),
        4000,
    )
    .await
    .unwrap();
    let new_160 = format!("{prefix_160}@all review privately");
    let expected_160_pos = new_160.rfind("@all").unwrap();
    crate::drafts::save_draft_with_mentions(pool, fx.channel, fx.user1, None, &new_160, None, 4000)
        .await
        .unwrap();
    let after_160_delete = crate::drafts::list_drafts(pool, fx.user1)
        .await
        .unwrap()
        .into_iter()
        .find(|d| d.channel_id == fx.channel && d.thread_id.is_none())
        .expect("draft after deleting broadcast with 160 `@all hands` lines");
    assert_eq!(
        after_160_delete.mentions,
        vec![crate::models::DraftMentionDto {
            start: crate::models::Utf16Offset(expected_160_pos as u32),
            end: crate::models::Utf16Offset((expected_160_pos + 4) as u32),
            user_id: member_all.to_string(),
            display_name: "all".to_string(),
        }]
    );
    let sent_160 = messages::create_message_detailed(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": after_160_delete.text,
            "mention_user_ids": after_160_delete
                .mentions
                .iter()
                .filter_map(|m| Uuid::parse_str(&m.user_id).ok())
                .collect::<Vec<_>>(),
            "mention_all": after_160_delete
                .mentions
                .iter()
                .any(|m| m.user_id == "__all__"),
        }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        sent_160.message.mentions,
        vec![member_all],
        "deleted broadcast alongside 160 `@all hands` lines must not mention unrelated members"
    );
    assert_eq!(sent_160.direct_mentions, vec![member_all]);

    //   (c) Legacy client deletes broadcast `@all announce launch` and appends
    //       untracked `@all hands are needed`. `__all__` must be dropped and
    //       sending must mention ONLY `member_all` (and `all_hands` if parsed,
    //       never unrelated channel members via broadcast).
    let replace_bcast_old = "@all announce launch\n@all review privately";
    let replace_bcast_mentions = vec![
        crate::models::DraftMentionDto {
            start: crate::models::Utf16Offset(0),
            end: crate::models::Utf16Offset(4),
            user_id: "__all__".to_string(),
            display_name: "all".to_string(),
        },
        crate::models::DraftMentionDto {
            start: crate::models::Utf16Offset(21),
            end: crate::models::Utf16Offset(25),
            user_id: member_all.to_string(),
            display_name: "all".to_string(),
        },
    ];
    crate::drafts::save_draft_with_mentions(
        pool,
        fx.channel,
        fx.user1,
        None,
        replace_bcast_old,
        Some(&replace_bcast_mentions),
        4000,
    )
    .await
    .unwrap();
    crate::drafts::save_draft_with_mentions(
        pool,
        fx.channel,
        fx.user1,
        None,
        "@all review privately\n@all hands are needed",
        None,
        4000,
    )
    .await
    .unwrap();
    let after_replace_bcast = crate::drafts::list_drafts(pool, fx.user1)
        .await
        .unwrap()
        .into_iter()
        .find(|d| d.channel_id == fx.channel && d.thread_id.is_none())
        .expect("draft after deleting broadcast and appending `@all hands are needed`");
    assert_eq!(
        after_replace_bcast.mentions,
        vec![crate::models::DraftMentionDto {
            start: crate::models::Utf16Offset(0),
            end: crate::models::Utf16Offset(4),
            user_id: member_all.to_string(),
            display_name: "all".to_string(),
        }]
    );
    let sent_after_replace_bcast = messages::create_message_detailed(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": after_replace_bcast.text,
            "mention_user_ids": after_replace_bcast
                .mentions
                .iter()
                .filter_map(|m| Uuid::parse_str(&m.user_id).ok())
                .collect::<Vec<_>>(),
            "mention_all": after_replace_bcast
                .mentions
                .iter()
                .any(|m| m.user_id == "__all__"),
        }),
        None,
    )
    .await
    .unwrap();
    assert!(
        !sent_after_replace_bcast
            .message
            .mentions
            .contains(&fx.user2),
        "deleted broadcast replaced by `@all hands are needed` must not broadcast to unrelated members: {:?}",
        sent_after_replace_bcast.message.mentions
    );
    assert!(
        sent_after_replace_bcast
            .direct_mentions
            .contains(&member_all)
    );

    // 10. P1 regression: if member `all` leaves the channel before send (or before edit),
    //     explicitly mentioning `member_all` must NOT fall back to broadcasting `@all`
    //     to every other channel member — even across a 2nd or 3rd subsequent edit.
    sqlx::query("DELETE FROM channel_members WHERE channel_id = $1 AND user_id = $2")
        .bind(fx.channel)
        .bind(member_all)
        .execute(pool)
        .await
        .unwrap();

    let after_depart_send = messages::create_message_detailed(
        pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": "@all please check",
            "mention_user_ids": [member_all],
        }),
        None,
    )
    .await
    .unwrap();
    assert!(
        after_depart_send.message.mentions.is_empty(),
        "departed member `all` must not expand `@all` to other members: {:?}",
        after_depart_send.message.mentions
    );
    assert!(after_depart_send.direct_mentions.is_empty());

    // Editing the message that was already sent after `member_all` departed
    // must also preserve the suppressed personal target (still no broadcast).
    let after_depart_send_edited = messages::edit_message(
        pool,
        after_depart_send.message.id,
        fx.user1,
        json!({ "text": "@all please check again" }),
    )
    .await
    .unwrap();
    assert!(
        after_depart_send_edited.mentions.is_empty(),
        "editing a message sent after member `all` left must not broadcast: {:?}",
        after_depart_send_edited.mentions
    );

    // Editing an earlier message that personally mentioned `member_all` after
    // they left must not expand into a broadcast on the 1st OR 2nd edit.
    let after_depart_edit = messages::edit_message(
        pool,
        sent_personal_only.message.id,
        fx.user1,
        json!({ "text": "@all review this updated" }),
    )
    .await
    .unwrap();
    assert!(
        after_depart_edit.mentions.is_empty(),
        "1st edit of personal `@all` after member left must not broadcast: {:?}",
        after_depart_edit.mentions
    );

    let after_depart_second_edit = messages::edit_message(
        pool,
        sent_personal_only.message.id,
        fx.user1,
        json!({ "text": "@all review this updated a second time" }),
    )
    .await
    .unwrap();
    assert!(
        after_depart_second_edit.mentions.is_empty(),
        "2nd edit of personal `@all` after member left must not broadcast: {:?}",
        after_depart_second_edit.mentions
    );

    // Conversely, replacing an unrelated personal mention (`@Bob`) with `@all`
    // on edit drops the removed `bob_dup` target and broadcasts normally.
    let replaced_with_broadcast = messages::edit_message(
        pool,
        dup_created.message.id,
        fx.user1,
        json!({ "text": "@all everyone check this" }),
    )
    .await
    .unwrap();
    let expected_after_depart: HashSet<Uuid> =
        [fx.user2, longer_name, bob_dup, all_hands, avery, bea]
            .into_iter()
            .collect();
    assert_eq!(
        replaced_with_broadcast
            .mentions
            .iter()
            .copied()
            .collect::<HashSet<_>>(),
        expected_after_depart
    );
}

#[tokio::test]
async fn auth_register_login_and_deactivation_security_invariants() {
    use tokio::net::TcpListener;

    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let fx = setup(&pool, true).await;

    let secret = "5d9fad840274762a0719b0d6974f16e50580234e0ea064759c4cc34d1ea1ec4f".to_string();
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let (hub, _) = tokio::sync::broadcast::channel(64);
    let temp = tempfile::tempdir().unwrap();
    let storage: std::sync::Arc<dyn crate::storage::Storage> =
        std::sync::Arc::new(crate::storage::LocalStorage::new(temp.path().to_path_buf()));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret,
        hub,
        storage,
        format!("http://{addr}"),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let app = crate::api::router(state.clone());
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });
    let http = reqwest::Client::new();

    // 1. Strict email validation rejects malformed addresses with `@`.
    for bad_email in [
        "@",
        "a@",
        "@b.com",
        "a@b",
        "a@b@c.com",
        "foo bar@example.com",
        "a@.com",
    ] {
        let resp = http
            .post(format!("http://{addr}/v1/auth/register"))
            .json(&json!({
                "email": bad_email,
                "password": "valid-password-123",
                "display_name": "Tester",
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            400,
            "expected 400 for bad email `{bad_email}`"
        );
        let body: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(body["code"], "invalid_email");
    }

    // 2. Register an existing user, then log in with an invite code to join fx.workspace.
    let existing_otp =
        crate::email_tokens::seed_register_otp_for_test(&pool, "Existing.User@Omachat.Dev").await;
    let reg = http
        .post(format!("http://{addr}/v1/auth/register"))
        .json(&json!({
            "email": "Existing.User@Omachat.Dev",
            "password": "password-1234",
            "display_name": "Existing User",
            "verification_code": existing_otp,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(reg.status(), 201);
    let reg_json: serde_json::Value = reg.json().await.unwrap();
    assert_eq!(reg_json["user"]["email"], "existing.user@omachat.dev");

    // Wrong password returns 401 with `login_invalid_credentials` (never `unauthorized`).
    let wrong_pw = http
        .post(format!("http://{addr}/v1/auth/login"))
        .json(&json!({
            "email": "existing.user@omachat.dev",
            "password": "wrong-password",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_pw.status(), 401);
    assert_eq!(
        wrong_pw.json::<serde_json::Value>().await.unwrap()["code"],
        "login_invalid_credentials"
    );

    // Login with invite_code joins fx.workspace and places it first.
    let (invite_code, _) = crate::invites::create(&pool, fx.workspace, fx.user1, None)
        .await
        .unwrap();
    let invited_login = http
        .post(format!("http://{addr}/v1/auth/login"))
        .json(&json!({
            "email": "existing.user@omachat.dev",
            "password": "password-1234",
            "invite_code": invite_code,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(invited_login.status(), 200);
    let invited_login_json: serde_json::Value = invited_login.json().await.unwrap();
    assert_eq!(
        invited_login_json["workspaces"][0]["id"],
        fx.workspace.to_string()
    );

    // 3. Invited-only user removed from their sole workspace gets a default workspace on next login.
    let sole_otp =
        crate::email_tokens::seed_register_otp_for_test(&pool, "sole-invite@omachat.dev").await;
    let invited_reg = http
        .post(format!("http://{addr}/v1/auth/register"))
        .json(&json!({
            "email": "sole-invite@omachat.dev",
            "password": "password-1234",
            "display_name": "Sole Invite",
            "invite_code": invite_code,
            "verification_code": sole_otp,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(invited_reg.status(), 201);
    let sole_id = Uuid::parse_str(
        invited_reg.json::<serde_json::Value>().await.unwrap()["user"]["id"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    db::remove_workspace_member(&pool, fx.workspace, sole_id, fx.user1)
        .await
        .unwrap();
    let recovered_login = http
        .post(format!("http://{addr}/v1/auth/login"))
        .json(&json!({
            "email": "sole-invite@omachat.dev",
            "password": "password-1234",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(recovered_login.status(), 200);
    let recovered_json: serde_json::Value = recovered_login.json().await.unwrap();
    assert_eq!(recovered_json["workspaces"].as_array().unwrap().len(), 1);

    // 4. Deactivated account does NOT leak deactivation status on wrong password,
    //    returns `account_deactivated` only on valid password, and rejects reset/verify tokens.
    let departing_otp =
        crate::email_tokens::seed_register_otp_for_test(&pool, "departing@omachat.dev").await;
    let invited_deact_reg = http
        .post(format!("http://{addr}/v1/auth/register"))
        .json(&json!({
            "email": "departing@omachat.dev",
            "password": "password-1234",
            "display_name": "Departing",
            "invite_code": invite_code,
            "verification_code": departing_otp,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(invited_deact_reg.status(), 201);
    let departing_id = Uuid::parse_str(
        invited_deact_reg.json::<serde_json::Value>().await.unwrap()["user"]["id"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let (pre_deact_reset, _) =
        crate::email_tokens::create_token(&pool, departing_id, "reset", Duration::minutes(30))
            .await
            .unwrap();
    db::deactivate_workspace_member(&pool, fx.workspace, departing_id, fx.user1)
        .await
        .unwrap();

    let wrong_pw_deact = http
        .post(format!("http://{addr}/v1/auth/login"))
        .json(&json!({
            "email": "departing@omachat.dev",
            "password": "totally-wrong-password",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_pw_deact.status(), 401);
    assert_eq!(
        wrong_pw_deact.json::<serde_json::Value>().await.unwrap()["code"],
        "login_invalid_credentials"
    );

    let right_pw_deact = http
        .post(format!("http://{addr}/v1/auth/login"))
        .json(&json!({
            "email": "departing@omachat.dev",
            "password": "password-1234",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(right_pw_deact.status(), 400);
    assert_eq!(
        right_pw_deact.json::<serde_json::Value>().await.unwrap()["code"],
        "account_deactivated"
    );

    // Password reset request skips deactivated accounts silently, and existing reset token is rejected.
    let mailer = RecordingMailer::default();
    crate::email_tokens::request_password_reset(
        &pool,
        &mailer,
        "http://127.0.0.1:8091",
        "departing@omachat.dev",
    )
    .await
    .unwrap();
    assert!(mailer.messages.lock().unwrap().is_empty());
    let reset_err =
        crate::email_tokens::reset_password(&pool, &pre_deact_reset, "new-password-5678")
            .await
            .unwrap_err();
    assert_eq!(reset_err.code(), "token_invalid");

    // 5. Concurrent password reset between password verification and login tx commit
    //    must reject login AND roll back any uncommitted invite acceptance.
    let (race_user, _race_ws) = db::create_user_with_workspace(
        &pool,
        "race-reset@omachat.dev",
        "old-password-1234",
        "Race User",
    )
    .await
    .unwrap();
    let stale_snapshot = db::find_user_by_email(&pool, "race-reset@omachat.dev")
        .await
        .unwrap()
        .unwrap();
    let (race_invite_code, race_invite) =
        crate::invites::create(&pool, fx.workspace, fx.user1, None)
            .await
            .unwrap();

    // Simulate a password reset committing right after `verify_password_limited` succeeded.
    let (reset_tok, _) =
        crate::email_tokens::create_token(&pool, race_user.id, "reset", Duration::minutes(30))
            .await
            .unwrap();
    crate::email_tokens::reset_password(&pool, &reset_tok, "new-password-9999")
        .await
        .unwrap();

    let mut race_tx = pool.begin().await.unwrap();
    let race_err =
        crate::api::finalize_login_in_tx(&mut race_tx, &stale_snapshot, Some(&race_invite_code))
            .await
            .unwrap_err();
    drop(race_tx);
    assert_eq!(race_err.code(), "login_invalid_credentials");
    let used_count: i32 =
        sqlx::query_scalar("SELECT used_count FROM workspace_invites WHERE id = $1")
            .bind(race_invite.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(used_count, 0, "rolled-back login must not consume invite");
    assert!(
        db::workspace_role(&pool, fx.workspace, race_user.id)
            .await
            .unwrap()
            .is_none(),
        "rolled-back login must not add membership"
    );

    // 6. Concurrent invited login and workspace deactivation on the same user must not deadlock.
    let (lock_user, _) = db::create_user_with_workspace(
        &pool,
        "lock-order@omachat.dev",
        "password-1234",
        "Lock User",
    )
    .await
    .unwrap();
    db::add_workspace_member(&pool, fx.workspace, lock_user.id, fx.user1)
        .await
        .unwrap();
    let lock_snapshot = db::find_user_by_email(&pool, "lock-order@omachat.dev")
        .await
        .unwrap()
        .unwrap();
    let pool_a = pool.clone();
    let pool_b = pool.clone();
    let code_a = race_invite_code.clone();
    let (login_res, deact_res) = tokio::join!(
        async move {
            let mut tx = pool_a.begin().await.unwrap();
            let res =
                crate::api::finalize_login_in_tx(&mut tx, &lock_snapshot, Some(&code_a)).await;
            if res.is_ok() {
                tx.commit().await.unwrap();
            }
            res
        },
        db::deactivate_workspace_member(&pool_b, fx.workspace, lock_user.id, fx.user1),
    );
    deact_res.expect("deactivation must succeed without deadlock");
    // Login either committed cleanly before deactivation or failed cleanly with Forbidden
    // (never a PostgreSQL 40P01 deadlock Internal error).
    if let Err(err) = login_res {
        assert_ne!(
            err.code(),
            "internal",
            "concurrent invited login + deactivation must not deadlock: {err:?}"
        );
    }

    // 7. Legacy accounts with dotless internal email domains still receive password reset mail.
    let mut legacy_tx = pool.begin().await.unwrap();
    let legacy_hash = crate::auth::hash_password("legacy-pass-1234").unwrap();
    let legacy_internal =
        db::insert_user_in_tx(&mut legacy_tx, "ops@internal", &legacy_hash, "Ops", false)
            .await
            .unwrap();
    legacy_tx.commit().await.unwrap();
    crate::email_tokens::enqueue_password_reset(&pool, "http://127.0.0.1:8091", "ops@internal")
        .await
        .unwrap();
    let legacy_mailer = RecordingMailer::default();
    let sent_count = crate::email_tokens::process_mail_outbox_batch(&pool, &legacy_mailer)
        .await
        .unwrap();
    assert_eq!(sent_count, 1);
    {
        let sent_msgs = legacy_mailer.messages.lock().unwrap();
        assert_eq!(sent_msgs.len(), 1);
        assert_eq!(sent_msgs[0].0, legacy_internal.email);
        assert_eq!(extract_six_digit_otp(&sent_msgs[0].2).len(), 6);
    }

    // 8. Unverified passwordless legacy GitHub-only accounts cannot be taken over
    //    via public password reset or self-service `reset` tokens; only operator-issued
    //    `recovery` tokens can attach a password after independent ownership verification.
    let mut gh_tx = pool.begin().await.unwrap();
    let legacy_gh = db::insert_user_in_tx(
        &mut gh_tx,
        "reassigned@acme.example",
        "!oauth",
        "Former Employee",
        false,
    )
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO oauth_identities (provider, provider_user_id, user_id, email)
         VALUES ('github', 'gh-former-1', $1, $2)",
    )
    .bind(legacy_gh.id)
    .bind(&legacy_gh.email)
    .execute(&mut *gh_tx)
    .await
    .unwrap();
    gh_tx.commit().await.unwrap();

    let gh_mailer = RecordingMailer::default();
    crate::email_tokens::request_password_reset(
        &pool,
        &gh_mailer,
        "http://127.0.0.1:8091",
        "reassigned@acme.example",
    )
    .await
    .unwrap();
    assert!(
        gh_mailer.messages.lock().unwrap().is_empty(),
        "public password reset must not email reset tokens for unverified legacy GitHub accounts"
    );

    // Even a pre-existing self-service `reset` token is rejected at redemption time.
    let (stale_reset_tok, _) =
        crate::email_tokens::create_token(&pool, legacy_gh.id, "reset", Duration::minutes(30))
            .await
            .unwrap();
    let stale_reset_err =
        crate::email_tokens::reset_password(&pool, &stale_reset_tok, "hijack-pass-1234")
            .await
            .unwrap_err();
    assert_eq!(stale_reset_err.code(), "token_invalid");

    // Pre-existing verify token tied to the untrusted email is invalidated by recovery.
    let (stale_verify_tok, _) =
        crate::email_tokens::create_token(&pool, legacy_gh.id, "verify", Duration::hours(24))
            .await
            .unwrap();

    // Operator-issued `recovery` token succeeds and sets a usable password.
    let (recovery_tok, _) = crate::email_tokens::create_recovery_token(&pool, legacy_gh.id)
        .await
        .unwrap();
    let recovered_id =
        crate::email_tokens::reset_password(&pool, &recovery_tok, "recovered-pass-1234")
            .await
            .unwrap();
    assert_eq!(recovered_id, legacy_gh.id);
    let recovered_hash = db::password_hash_for_user(&pool, legacy_gh.id)
        .await
        .unwrap()
        .unwrap();
    assert!(crate::auth::verify_password(
        "recovered-pass-1234",
        &recovered_hash
    ));
    assert_eq!(
        crate::email_tokens::verify_email_token(&pool, &stale_verify_tok)
            .await
            .unwrap_err()
            .code(),
        "token_invalid"
    );

    // After operator recovery sets a password WITHOUT replacing the untrusted
    // email, verifying the original email MUST NOT send mail, verify the account,
    // or clear `email_reset_blocked`.
    let post_recovery_mailer = RecordingMailer::default();
    crate::email_tokens::request_password_reset(
        &pool,
        &post_recovery_mailer,
        "http://127.0.0.1:8091",
        "reassigned@acme.example",
    )
    .await
    .unwrap();
    assert!(
        post_recovery_mailer.messages.lock().unwrap().is_empty(),
        "reassigned corporate email must not regain password reset permission after recovery sets a password"
    );
    assert!(
        !crate::email_tokens::request_email_verification(
            &pool,
            &post_recovery_mailer,
            "http://127.0.0.1:8091",
            legacy_gh.id,
        )
        .await
        .unwrap()
    );
    assert!(
        post_recovery_mailer.messages.lock().unwrap().is_empty(),
        "verification mail must not be sent to an unapproved blocked legacy email"
    );
    let recovered_login = http
        .post(format!("http://{addr}/v1/auth/login"))
        .json(&json!({
            "email": "reassigned@acme.example",
            "password": "recovered-pass-1234",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(recovered_login.status(), 200);
    let recovered_jwt = recovered_login.json::<serde_json::Value>().await.unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();
    let blocked_verify_send = http
        .post(format!("http://{addr}/v1/auth/email/verify/send"))
        .bearer_auth(&recovered_jwt)
        .send()
        .await
        .unwrap();
    assert_eq!(blocked_verify_send.status(), 400);
    assert_eq!(
        blocked_verify_send
            .json::<serde_json::Value>()
            .await
            .unwrap()["code"],
        "recovery_email_required"
    );
    // Even if a verify token exists for the untrusted old email, redeeming it is
    // rejected and cannot lift `email_reset_blocked`.
    let (old_email_verify_tok, _) =
        crate::email_tokens::create_token(&pool, legacy_gh.id, "verify", Duration::hours(24))
            .await
            .unwrap();
    assert_eq!(
        crate::email_tokens::verify_email_token(&pool, &old_email_verify_tok)
            .await
            .unwrap_err()
            .code(),
        "token_invalid"
    );
    assert!(
        !db::find_user_by_id(&pool, legacy_gh.id)
            .await
            .unwrap()
            .unwrap()
            .email_verified
    );
    // Passing the same untrusted email as the replacement recovery email is rejected.
    assert_eq!(
        db::set_recovery_email(&pool, legacy_gh.id, "reassigned@acme.example")
            .await
            .unwrap_err()
            .code(),
        "recovery_email_unchanged"
    );
    let (post_recovery_reset_tok, _) =
        crate::email_tokens::create_token(&pool, legacy_gh.id, "reset", Duration::minutes(30))
            .await
            .unwrap();
    assert_eq!(
        crate::email_tokens::reset_password(&pool, &post_recovery_reset_tok, "hijack-pass-5678")
            .await
            .unwrap_err()
            .code(),
        "token_invalid"
    );

    // Operator binds a trusted replacement email: reset remains blocked until verified.
    let rebound = db::set_recovery_email(&pool, legacy_gh.id, "alice@personal.example")
        .await
        .unwrap();
    assert_eq!(rebound.email, "alice@personal.example");
    assert!(!rebound.email_verified);
    crate::email_tokens::request_password_reset(
        &pool,
        &post_recovery_mailer,
        "http://127.0.0.1:8091",
        "alice@personal.example",
    )
    .await
    .unwrap();
    assert!(
        post_recovery_mailer.messages.lock().unwrap().is_empty(),
        "self-service reset stays blocked until the replacement email is verified"
    );

    // Simulate a racing verification token minted for the previous email/version
    // and inserted after `set_recovery_email` committed: it MUST NOT verify the
    // replacement address.
    let (raced_old_verify_tok, _) = crate::email_tokens::create_token_for_email(
        &pool,
        legacy_gh.id,
        "verify",
        Duration::hours(24),
        "reassigned@acme.example",
        1,
    )
    .await
    .unwrap();
    assert_eq!(
        crate::email_tokens::verify_email_token(&pool, &raced_old_verify_tok)
            .await
            .unwrap_err()
            .code(),
        "token_invalid"
    );
    let (stale_version_verify_tok, _) = crate::email_tokens::create_token_for_email(
        &pool,
        legacy_gh.id,
        "verify",
        Duration::hours(24),
        "alice@personal.example",
        1,
    )
    .await
    .unwrap();
    assert_eq!(
        crate::email_tokens::verify_email_token(&pool, &stale_version_verify_tok)
            .await
            .unwrap_err()
            .code(),
        "token_invalid"
    );
    assert!(
        !db::find_user_by_id(&pool, legacy_gh.id)
            .await
            .unwrap()
            .unwrap()
            .email_verified
    );

    // Once the owner requests & verifies the operator-designated replacement
    // email, verification succeeds and self-service password reset is re-enabled.
    let verify_new_mailer = RecordingMailer::default();
    assert!(
        !crate::email_tokens::request_email_verification(
            &pool,
            &verify_new_mailer,
            "http://127.0.0.1:8091",
            legacy_gh.id,
        )
        .await
        .unwrap()
    );
    let verify_new_otp = {
        let sent = verify_new_mailer.messages.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "alice@personal.example");
        extract_six_digit_otp(&sent[0].2)
    };
    assert_eq!(
        crate::email_tokens::verify_email_otp(&pool, legacy_gh.id, &verify_new_otp)
            .await
            .unwrap(),
        legacy_gh.id
    );
    let verified_user = db::find_user_by_id(&pool, legacy_gh.id)
        .await
        .unwrap()
        .unwrap();
    assert!(verified_user.email_verified);
    // Even after verification lifts `email_reset_blocked`, a stale reset token
    // bound to the old email/version cannot reset the account.
    let (stale_old_reset_tok, _) = crate::email_tokens::create_token_for_email(
        &pool,
        legacy_gh.id,
        "reset",
        Duration::minutes(30),
        "reassigned@acme.example",
        1,
    )
    .await
    .unwrap();
    // Backdate the stale token past the L16 60s reset cooldown so subsequent legitimate reset can send.
    sqlx::query("UPDATE email_tokens SET created_at = now() - interval '5 minutes' WHERE user_id = $1 AND kind = 'reset'")
        .bind(legacy_gh.id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        crate::email_tokens::reset_password(&pool, &stale_old_reset_tok, "hijack-pass-9999")
            .await
            .unwrap_err()
            .code(),
        "token_invalid"
    );
    crate::email_tokens::request_password_reset(
        &pool,
        &post_recovery_mailer,
        "http://127.0.0.1:8091",
        "alice@personal.example",
    )
    .await
    .unwrap();
    {
        let sent = post_recovery_mailer.messages.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "alice@personal.example");
        assert_eq!(extract_six_digit_otp(&sent[0].2).len(), 6);
    }

    // 9. Rebinding recovery email revokes prior `recovery` tokens atomically and
    //    rejects stale-version recovery tokens; non-ASCII case variants of the
    //    existing email are caught using PostgreSQL `lower()` consistently.
    let mut non_ascii_tx = pool.begin().await.unwrap();
    let unicode_gh = db::insert_user_in_tx(
        &mut non_ascii_tx,
        "üser@acme.example",
        "!oauth",
        "Unicode User",
        false,
    )
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO oauth_identities (provider, provider_user_id, user_id, email)
         VALUES ('github', 'gh-unicode-1', $1, $2)",
    )
    .bind(unicode_gh.id)
    .bind(&unicode_gh.email)
    .execute(&mut *non_ascii_tx)
    .await
    .unwrap();
    non_ascii_tx.commit().await.unwrap();

    // Non-ASCII case variant (`Ü` vs `ü`) must be treated as the same address
    // by PostgreSQL `lower()` and rejected as a replacement recovery email.
    let pg_lower_matches: bool =
        sqlx::query_scalar("SELECT lower('Üser@acme.example') = lower('üser@acme.example')")
            .fetch_one(&pool)
            .await
            .unwrap();
    if pg_lower_matches {
        assert_eq!(
            db::set_recovery_email(&pool, unicode_gh.id, "Üser@acme.example")
                .await
                .unwrap_err()
                .code(),
            "recovery_email_unchanged"
        );
        let status = db::find_user_email_status(&pool, unicode_gh.id)
            .await
            .unwrap()
            .unwrap();
        assert!(status.is_verification_blocked());
        assert!(status.recovery_email_lower.is_none());
    }

    // Issue recovery token #1 without rebinding, then atomically rebind & issue #2.
    let (_, rec_tok_1, _, _) =
        crate::email_tokens::issue_recovery_token(&pool, unicode_gh.id, None)
            .await
            .unwrap();
    let (_, rec_tok_2, _, _) = crate::email_tokens::issue_recovery_token(
        &pool,
        unicode_gh.id,
        Some("wrong-dest@personal.example"),
    )
    .await
    .unwrap();
    assert_eq!(
        crate::email_tokens::reset_password(&pool, &rec_tok_1, "stale-rec-1-pass")
            .await
            .unwrap_err()
            .code(),
        "token_invalid"
    );

    // Operator discovers wrong delivery address and atomically corrects it + issues #3.
    let (corrected_user, rec_tok_3, _, corrected_status) =
        crate::email_tokens::issue_recovery_token(
            &pool,
            unicode_gh.id,
            Some("right-dest@personal.example"),
        )
        .await
        .unwrap();
    assert_eq!(corrected_user.email, "right-dest@personal.example");
    assert!(!corrected_status.is_verification_blocked());
    assert_eq!(
        crate::email_tokens::reset_password(&pool, &rec_tok_2, "stale-rec-2-pass")
            .await
            .unwrap_err()
            .code(),
        "token_invalid"
    );

    // Even an un-revoked stale recovery token minted for an earlier email/version
    // is rejected at redemption time.
    let (stale_ver_rec_tok, _) = crate::email_tokens::create_token_for_email(
        &pool,
        unicode_gh.id,
        "recovery",
        Duration::minutes(30),
        "wrong-dest@personal.example",
        2,
    )
    .await
    .unwrap();
    assert_eq!(
        crate::email_tokens::reset_password(&pool, &stale_ver_rec_tok, "stale-ver-pass")
            .await
            .unwrap_err()
            .code(),
        "token_invalid"
    );

    // The latest recovery token (#3) succeeds.
    assert_eq!(
        crate::email_tokens::reset_password(&pool, &rec_tok_3, "final-rec-3-pass")
            .await
            .unwrap(),
        unicode_gh.id
    );

    // Standalone `set_recovery_email` also revokes any pending `recovery` token.
    let (standalone_rec_tok, _) = crate::email_tokens::create_recovery_token(&pool, unicode_gh.id)
        .await
        .unwrap();
    db::set_recovery_email(&pool, unicode_gh.id, "updated-dest@personal.example")
        .await
        .unwrap();
    assert_eq!(
        crate::email_tokens::reset_password(&pool, &standalone_rec_tok, "revoked-by-rebind")
            .await
            .unwrap_err()
            .code(),
        "token_invalid"
    );

    // 10. A change_password request that verified credentials BEFORE an operator
    //     recovery / password reset committed must fail with 401 and MUST NOT
    //     overwrite the recovered password or mint a newer token version.
    let (pre_recovery_tv, pre_recovery_hash) =
        db::user_credentials_for_change(&pool, unicode_gh.id)
            .await
            .unwrap()
            .unwrap();
    let (rec_override_tok, _) = crate::email_tokens::create_recovery_token(&pool, unicode_gh.id)
        .await
        .unwrap();
    crate::email_tokens::reset_password(&pool, &rec_override_tok, "operator-recovered-pass")
        .await
        .unwrap();
    let stale_attacker_hash = crate::auth::hash_password("attacker-overwrite-pass").unwrap();
    let stale_change = db::change_password(
        &pool,
        unicode_gh.id,
        pre_recovery_tv,
        &pre_recovery_hash,
        &stale_attacker_hash,
        None,
        "test-secret",
        3600,
        30,
        true,
        &crate::auth::SessionMetadata::default(),
    )
    .await;
    assert!(matches!(stale_change, Err(ApiError::Unauthorized)));
    let current_hash = db::password_hash_for_user(&pool, unicode_gh.id)
        .await
        .unwrap()
        .unwrap();
    assert!(
        crate::auth::verify_password("operator-recovered-pass", &current_hash),
        "stale change_password must not overwrite password set by operator recovery"
    );

    // 11. Historically verified legacy GitHub-only accounts MUST also be blocked
    //     from public password reset and remain blocked after recovery until an
    //     operator binds and the owner verifies a replacement email.
    let mut verified_gh_tx = pool.begin().await.unwrap();
    let verified_gh = db::insert_user_in_tx(
        &mut verified_gh_tx,
        "verified-gh@acme.example",
        "!oauth",
        "Verified Legacy GH",
        true,
    )
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO oauth_identities (provider, provider_user_id, user_id, email)
         VALUES ('github', 'gh-verified-1', $1, $2)",
    )
    .bind(verified_gh.id)
    .bind(&verified_gh.email)
    .execute(&mut *verified_gh_tx)
    .await
    .unwrap();
    verified_gh_tx.commit().await.unwrap();

    let vgh_mailer = RecordingMailer::default();
    crate::email_tokens::request_password_reset(
        &pool,
        &vgh_mailer,
        "http://127.0.0.1:8091",
        "verified-gh@acme.example",
    )
    .await
    .unwrap();
    assert!(
        vgh_mailer.messages.lock().unwrap().is_empty(),
        "historically verified GitHub-only account must not receive public password reset mail"
    );
    let (vgh_reset_tok, _) =
        crate::email_tokens::create_token(&pool, verified_gh.id, "reset", Duration::minutes(30))
            .await
            .unwrap();
    assert_eq!(
        crate::email_tokens::reset_password(&pool, &vgh_reset_tok, "hijack-vgh-1234")
            .await
            .unwrap_err()
            .code(),
        "token_invalid"
    );
    let (_, vgh_rec_tok, _, _) =
        crate::email_tokens::issue_recovery_token(&pool, verified_gh.id, None)
            .await
            .unwrap();
    crate::email_tokens::reset_password(&pool, &vgh_rec_tok, "recovered-vgh-1234")
        .await
        .unwrap();
    // Even after recovery sets a password, self-service reset stays blocked.
    crate::email_tokens::request_password_reset(
        &pool,
        &vgh_mailer,
        "http://127.0.0.1:8091",
        "verified-gh@acme.example",
    )
    .await
    .unwrap();
    assert!(
        vgh_mailer.messages.lock().unwrap().is_empty(),
        "historically verified GitHub-only account must remain reset-blocked after recovery without --new-email"
    );
    let vgh_login = http
        .post(format!("http://{addr}/v1/auth/login"))
        .json(&json!({
            "email": "verified-gh@acme.example",
            "password": "recovered-vgh-1234",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(vgh_login.status(), 200);
    let vgh_jwt = vgh_login.json::<serde_json::Value>().await.unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();
    let vgh_verify_send = http
        .post(format!("http://{addr}/v1/auth/email/verify/send"))
        .bearer_auth(&vgh_jwt)
        .send()
        .await
        .unwrap();
    assert_eq!(vgh_verify_send.status(), 400);
    assert_eq!(
        vgh_verify_send.json::<serde_json::Value>().await.unwrap()["code"],
        "recovery_email_required"
    );

    // 12. Normal non-authoritative Google user (non-Gmail / non-Workspace) is
    //     unverified + passwordless, blocked from public password reset until
    //     verified, yet CAN verify their inbox while authenticated.
    let mut non_auth_tx = pool.begin().await.unwrap();
    let google_non_auth = db::insert_user_in_tx(
        &mut non_auth_tx,
        "bob@fastmail.example",
        "!oauth",
        "Bob Google",
        false,
    )
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO oauth_identities (provider, provider_user_id, user_id, email)
         VALUES ('google', 'google-sub-fastmail', $1, $2)",
    )
    .bind(google_non_auth.id)
    .bind(&google_non_auth.email)
    .execute(&mut *non_auth_tx)
    .await
    .unwrap();
    non_auth_tx.commit().await.unwrap();

    let non_auth_mailer = RecordingMailer::default();
    crate::email_tokens::request_password_reset(
        &pool,
        &non_auth_mailer,
        "http://127.0.0.1:8091",
        "bob@fastmail.example",
    )
    .await
    .unwrap();
    assert!(
        non_auth_mailer.messages.lock().unwrap().is_empty(),
        "unverified passwordless Google account still blocks public password reset before verification"
    );
    let non_auth_jwt = crate::auth::issue_token(&state.jwt_secret, google_non_auth.id, 0).unwrap();
    let non_auth_send = http
        .post(format!("http://{addr}/v1/auth/email/verify/send"))
        .bearer_auth(&non_auth_jwt)
        .send()
        .await
        .unwrap();
    assert_eq!(
        non_auth_send.status(),
        200,
        "authenticated non-authoritative Google user must be allowed to request email verification"
    );
    assert!(
        !crate::email_tokens::request_email_verification(
            &pool,
            &non_auth_mailer,
            "http://127.0.0.1:8091",
            google_non_auth.id,
        )
        .await
        .unwrap()
    );
    let non_auth_otp = {
        let sent = non_auth_mailer.messages.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "bob@fastmail.example");
        extract_six_digit_otp(&sent[0].2)
    };
    assert_eq!(
        crate::email_tokens::verify_email_otp(&pool, google_non_auth.id, &non_auth_otp)
            .await
            .unwrap(),
        google_non_auth.id
    );
    assert!(
        db::find_user_by_id(&pool, google_non_auth.id)
            .await
            .unwrap()
            .unwrap()
            .email_verified
    );

    // 13. Pre-0032 cutover safety: legacy 5-column INSERT into `email_tokens`
    //     (without `target_email`/`email_version`) is hard-rejected by PostgreSQL
    //     NOT NULL constraints so an undrained old node cannot mint an unbound or
    //     mis-bound token during an email rebind.
    let mut rolling_tx = pool.begin().await.unwrap();
    let rolling_hash = crate::auth::hash_password("rolling-pass-1234").unwrap();
    let rolling_user = db::insert_user_in_tx(
        &mut rolling_tx,
        "rolling@omachat.dev",
        &rolling_hash,
        "Rolling Node User",
        false,
    )
    .await
    .unwrap();
    rolling_tx.commit().await.unwrap();

    let legacy_insert_err = sqlx::query(
        "INSERT INTO email_tokens (id, user_id, kind, token_hash, expires_at)
         VALUES ($1, $2, 'verify', 'legacy-unbound-hash', now() + interval '1 hour')",
    )
    .bind(Uuid::new_v4())
    .bind(rolling_user.id)
    .execute(&pool)
    .await
    .unwrap_err();
    assert!(
        legacy_insert_err
            .as_database_error()
            .and_then(|err| err.code())
            .as_deref()
            == Some("23502"),
        "legacy 5-column INSERT without target_email/email_version must fail with NOT NULL violation, got {legacy_insert_err:?}"
    );

    // 14. Verify-before-recovery ordering symmetry: verifying the operator-
    //     designated replacement email FIRST and redeeming the `recovery` token
    //     SECOND must produce the same unlocked state as recovering first and
    //     verifying second.
    let mut order_b_tx = pool.begin().await.unwrap();
    let order_b_gh = db::insert_user_in_tx(
        &mut order_b_tx,
        "order-b@acme.example",
        "!oauth",
        "Order B Legacy GH",
        false,
    )
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO oauth_identities (provider, provider_user_id, user_id, email)
         VALUES ('github', 'gh-order-b-1', $1, $2)",
    )
    .bind(order_b_gh.id)
    .bind(&order_b_gh.email)
    .execute(&mut *order_b_tx)
    .await
    .unwrap();
    order_b_tx.commit().await.unwrap();

    let (_, order_b_recovery_tok, _, _) = crate::email_tokens::issue_recovery_token(
        &pool,
        order_b_gh.id,
        Some("order-b@personal.example"),
    )
    .await
    .unwrap();

    // Step 1: verify replacement email FIRST (while password_hash is still '!oauth').
    let order_b_verify_mailer = RecordingMailer::default();
    assert!(
        !crate::email_tokens::request_email_verification(
            &pool,
            &order_b_verify_mailer,
            "http://127.0.0.1:8091",
            order_b_gh.id,
        )
        .await
        .unwrap()
    );
    let order_b_verify_otp = {
        let sent = order_b_verify_mailer.messages.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "order-b@personal.example");
        extract_six_digit_otp(&sent[0].2)
    };
    assert_eq!(
        crate::email_tokens::verify_email_otp(&pool, order_b_gh.id, &order_b_verify_otp)
            .await
            .unwrap(),
        order_b_gh.id
    );

    // Step 2: redeem the recovery token SECOND to attach a password.
    assert_eq!(
        crate::email_tokens::reset_password(&pool, &order_b_recovery_tok, "order-b-pass-1234")
            .await
            .unwrap(),
        order_b_gh.id
    );
    let order_b_status = db::find_user_email_status(&pool, order_b_gh.id)
        .await
        .unwrap()
        .unwrap();
    assert!(order_b_status.email_verified);
    assert!(
        !order_b_status.email_reset_blocked,
        "completing password recovery after verifying the replacement email must NOT re-lock self-service reset"
    );
    let order_b_reset_mailer = RecordingMailer::default();
    crate::email_tokens::request_password_reset(
        &pool,
        &order_b_reset_mailer,
        "http://127.0.0.1:8091",
        "order-b@personal.example",
    )
    .await
    .unwrap();
    {
        let sent = order_b_reset_mailer.messages.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "order-b@personal.example");
        assert_eq!(extract_six_digit_otp(&sent[0].2).len(), 6);
    }

    // 15. Recovery CLI `DATABASE_SCHEMA` must strictly scope `search_path` (no
    //     `public` fallback) and verify target schema + recovery tables exist.
    let db_url = crate::test_db::test_database_url();
    let missing_schema_err =
        db::connect_recovery_cli_pool(&db_url, Some("_sqlx_missing_cli_schema_xyz"))
            .await
            .unwrap_err();
    assert!(
        missing_schema_err.to_string().contains("does not exist"),
        "expected missing schema error, got: {missing_schema_err}"
    );
    let empty_schema = format!("_sqlx_empty_cli_{}", Uuid::new_v4().simple());
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "CREATE SCHEMA \"{empty_schema}\""
    )))
    .execute(&pool)
    .await
    .unwrap();
    let empty_schema_res = db::connect_recovery_cli_pool(&db_url, Some(&empty_schema)).await;
    let _ = sqlx::query(sqlx::AssertSqlSafe(format!(
        "DROP SCHEMA IF EXISTS \"{empty_schema}\" CASCADE"
    )))
    .execute(&pool)
    .await;
    let empty_schema_err = empty_schema_res.unwrap_err();
    assert!(
        empty_schema_err
            .to_string()
            .contains("required recovery table"),
        "empty schema must fail instead of falling back to public, got: {empty_schema_err}"
    );
    let scoped_pool = db::connect_recovery_cli_pool(&db_url, Some(&test_db.schema))
        .await
        .unwrap();
    let search_path: String = sqlx::query_scalar("SHOW search_path")
        .fetch_one(&scoped_pool)
        .await
        .unwrap();
    assert!(
        search_path.contains(&test_db.schema) && !search_path.contains("public"),
        "recovery CLI search_path must not fall back to public: {search_path}"
    );
    scoped_pool.close().await;

    // 16. Pre-upgrade GitHub OAuth handoff attempts must be rejected at
    //     `/v1/auth/oauth/github/exchange` once GitHub OAuth is disabled.
    let stale_gh_state = Uuid::new_v4();
    let stale_gh_code = "0123456789abcdef0123456789abcdef";
    let stale_gh_verifier = "github-pre-upgrade-verifier-0123456789abcdef0123456789";
    {
        use base64::Engine as _;
        use sha2::Digest;
        let handoff_hash = format!("{:x}", sha2::Sha256::digest(stale_gh_code.as_bytes()));
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(sha2::Sha256::digest(stale_gh_verifier.as_bytes()));
        sqlx::query(
            "INSERT INTO oauth_login_attempts
                (id, provider, redirect_uri, client_kind, client_challenge, handoff_hash, identity, expires_at)
             VALUES ($1, 'github', 'http://127.0.0.1:8091/v1/auth/oauth/github/callback', 'web', $2, $3, $4, now() + interval '5 minutes')",
        )
        .bind(stale_gh_state)
        .bind(challenge)
        .bind(handoff_hash)
        .bind(json!({
            "provider": "github",
            "provider_user_id": "gh-pre-upgrade-999",
            "email": {
                "address": "pre-upgrade-gh@example.com",
                "authoritative": false
            },
            "display_name": "Pre Upgrade GH"
        }))
        .execute(&pool)
        .await
        .unwrap();
    }
    let gh_exchange = http
        .post(format!("http://{addr}/v1/auth/oauth/github/exchange"))
        .json(&json!({
            "code": stale_gh_code,
            "state": stale_gh_state,
            "verifier": stale_gh_verifier,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(gh_exchange.status(), 400);
    assert_eq!(
        gh_exchange.json::<serde_json::Value>().await.unwrap()["code"],
        "oauth_provider_unavailable"
    );
    assert!(
        db::find_user_by_email(&pool, "pre-upgrade-gh@example.com")
            .await
            .unwrap()
            .is_none(),
        "disabled GitHub handoff exchange must not create an account"
    );

    let _ = shutdown_tx.send(true);
    server_task.abort();
}

#[tokio::test]
async fn login_policy_uses_locked_email_verified_after_concurrent_recovery_email_rebind() {
    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();

    // 1. Register a user without auto-creating a workspace, then verify their
    //    email directly without provisioning a workspace yet (simulating a
    //    verified 0-workspace account).
    let (user, initial_ws) = db::register_user_with_workspace_policy(
        &pool,
        "verified-before-race@oarchat.io",
        "RaceLoginPass#2026",
        "RaceUser",
        true,
    )
    .await
    .unwrap();
    assert!(initial_ws.is_empty());
    sqlx::query("UPDATE users SET email_verified = true WHERE id = $1")
        .bind(user.id)
        .execute(&pool)
        .await
        .unwrap();

    // 2. Password login reads pre-lock snapshot (`email_verified == true`) before
    //    Argon2 verification completes.
    let stale_found = db::find_user_by_email(&pool, "verified-before-race@oarchat.io")
        .await
        .unwrap()
        .expect("user exists");
    assert!(
        stale_found.user.email_verified,
        "pre-lock snapshot must see email_verified = true"
    );

    // 3. Before `finalize_login_with_policy_in_tx` locks the user row, an operator
    //    concurrently rebinds the user's recovery email: `X-a83208a995` bumps
    //    `token_version`, invalidates `password_hash`, and revokes all sessions so
    //    the stale in-flight password login MUST be rejected cleanly!
    {
        let mut rebind_tx = pool.begin().await.unwrap();
        let (rebound_user, _, _, _) =
            db::set_recovery_email_in_tx(&mut rebind_tx, user.id, "rebound-after-race@oarchat.io")
                .await
                .unwrap();
        rebind_tx.commit().await.unwrap();
        assert!(!rebound_user.email_verified);
    }

    let mut rejected_login_tx = pool.begin().await.unwrap();
    let rejected_err = crate::api::finalize_login_with_policy_in_tx(
        &mut rejected_login_tx,
        &stale_found,
        None,
        true,
    )
    .await
    .unwrap_err();
    assert_eq!(rejected_err.code(), "login_invalid_credentials");
    rejected_login_tx.rollback().await.unwrap();

    // 4. Now test an ordinary concurrent `email_verified = false` flip (without
    //    password/token_version invalidation): `finalize_login_with_policy_in_tx`
    //    acquires `FOR NO KEY UPDATE` under `require_verify_for_create_ws = true`,
    //    reads locked `email_verified = false`, does NOT auto-create a workspace,
    //    and returns the fresh locked `UserDto`.
    let (user_flip, _) = db::register_user_with_workspace_policy(
        &pool,
        "verified-flip-race@oarchat.io",
        "RaceLoginPass#2026",
        "RaceFlipUser",
        true,
    )
    .await
    .unwrap();
    sqlx::query("UPDATE users SET email_verified = true WHERE id = $1")
        .bind(user_flip.id)
        .execute(&pool)
        .await
        .unwrap();
    let stale_flip = db::find_user_by_email(&pool, "verified-flip-race@oarchat.io")
        .await
        .unwrap()
        .expect("flip user exists");
    sqlx::query("UPDATE users SET email_verified = false WHERE id = $1")
        .bind(user_flip.id)
        .execute(&pool)
        .await
        .unwrap();

    let mut login_tx = pool.begin().await.unwrap();
    let (_tok_ver, locked_user, workspaces, accepted_invite) =
        crate::api::finalize_login_with_policy_in_tx(&mut login_tx, &stale_flip, None, true)
            .await
            .unwrap();
    login_tx.commit().await.unwrap();

    assert!(accepted_invite.is_none());
    assert!(
        !locked_user.email_verified,
        "returned UserDto must reflect locked email_verified = false"
    );
    assert_eq!(locked_user.email, "verified-flip-race@oarchat.io");
    assert!(
        workspaces.is_empty(),
        "password login must NOT auto-create a workspace from stale pre-lock email_verified"
    );
    let persisted_ws = db::workspaces_for_user(&pool, user_flip.id).await.unwrap();
    assert!(persisted_ws.is_empty());
}

#[tokio::test]
async fn deleting_message_cascades_unreferenced_files_and_thread_reply_files() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;

    let insert_file = |id: Uuid, uploader: Uuid, name: &'static str, mime: &'static str| {
        let pool = pool.clone();
        let ws = fx.workspace;
        async move {
            sqlx::query(
                "INSERT INTO files
                 (id, workspace_id, uploader_id, object_key, name, mime, size, checksum, uploaded_at)
                 VALUES ($1, $2, $3, $4, $5, $6, 42, 'abc', now())",
            )
            .bind(id)
            .bind(ws)
            .bind(uploader)
            .bind(id.to_string())
            .bind(name)
            .bind(mime)
            .execute(&pool)
            .await
            .unwrap();
        }
    };

    let solo_file = Uuid::new_v4();
    let shared_file = Uuid::new_v4();
    let reply_file = Uuid::new_v4();
    let avatar_file = Uuid::new_v4();
    insert_file(solo_file, fx.user1, "spec.pdf", "application/pdf").await;
    insert_file(shared_file, fx.user1, "shared.zip", "application/zip").await;
    insert_file(reply_file, fx.user2, "reply-shot.webp", "image/webp").await;
    insert_file(avatar_file, fx.user1, "avatar.png", "image/png").await;

    sqlx::query("UPDATE users SET avatar_file_id = $1 WHERE id = $2")
        .bind(avatar_file)
        .bind(fx.user1)
        .execute(&pool)
        .await
        .unwrap();

    // Root message carries solo_file, shared_file, and avatar_file.
    let (root, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": "root with files",
            "attachments": [
                { "file_id": solo_file, "name": "spec.pdf", "mime": "application/pdf", "size": 42 },
                { "file_id": shared_file, "name": "shared.zip", "mime": "application/zip", "size": 42 },
                { "file_id": avatar_file, "name": "avatar.png", "mime": "image/png", "size": 42 },
            ]
        }),
        None,
    )
    .await
    .unwrap();

    // Another live message still references shared_file.
    let (_keeper, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": "keeps shared file",
            "attachments": [
                { "file_id": shared_file, "name": "shared.zip", "mime": "application/zip", "size": 42 },
            ]
        }),
        None,
    )
    .await
    .unwrap();

    // Thread reply carries reply_file.
    let (_reply, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({
            "text": "reply with attachment",
            "attachments": [
                { "file_id": reply_file, "name": "reply-shot.webp", "mime": "image/webp", "size": 42 },
            ]
        }),
        Some(root.id),
    )
    .await
    .unwrap();

    let outcome = messages::delete_message_with_files(&pool, root.id, fx.user1)
        .await
        .unwrap();
    let deleted_ids: std::collections::HashSet<Uuid> =
        outcome.deleted_files.iter().map(|f| f.id).collect();
    assert!(
        deleted_ids.contains(&solo_file),
        "direct attachment must be deleted"
    );
    assert!(
        !deleted_ids.contains(&reply_file),
        "M30: another user's reply attachment must NOT be destroyed by root author delete"
    );
    assert!(
        !deleted_ids.contains(&shared_file),
        "shared attachment must remain"
    );
    assert!(
        !deleted_ids.contains(&avatar_file),
        "active avatar file must remain"
    );

    let remaining_ids: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM files")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert!(!remaining_ids.contains(&solo_file));
    assert!(remaining_ids.contains(&reply_file));
    assert!(remaining_ids.contains(&shared_file));
    assert!(remaining_ids.contains(&avatar_file));

    // Files Center should no longer list solo_file, while shared_file remains;
    // M30: user2's reply_file row is preserved in `files` (owned by user2, not destroyed by user1).
    let listed = files::list_workspace_files(&pool, fx.workspace, fx.user1)
        .await
        .unwrap();
    assert!(!listed.iter().any(|f| f.id == solo_file));
    assert!(listed.iter().any(|f| f.id == shared_file));
    let listed_u2 = files::list_workspace_files(&pool, fx.workspace, fx.user2)
        .await
        .unwrap();
    assert!(listed_u2.iter().any(|f| f.id == reply_file));
}

#[tokio::test]
async fn cross_user_forwarded_attachment_is_reclaimed_when_last_reference_deleted() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;

    // Create a second channel in the same workspace where user2 forwards user1's attachment.
    let target_ch = db::create_channel(
        &pool,
        fx.workspace,
        fx.user2,
        "forwards",
        "forwarded files",
        "public",
    )
    .await
    .unwrap();

    let fwd_file = Uuid::new_v4();
    let avatar_purpose_file = Uuid::new_v4();
    for (id, name, mime, size, purpose) in [
        (
            fwd_file,
            "deck.pdf",
            "application/pdf",
            4096_i64,
            "attachment",
        ),
        (
            avatar_purpose_file,
            "unused-avatar.png",
            "image/png",
            512_i64,
            "avatar",
        ),
    ] {
        sqlx::query(
            "INSERT INTO files
             (id, workspace_id, uploader_id, object_key, name, mime, size, checksum, uploaded_at, purpose)
             VALUES ($1, $2, $3, $4, $5, $6, $7, 'abc', now(), $8)",
        )
        .bind(id)
        .bind(fx.workspace)
        .bind(fx.user1)
        .bind(format!("ws/{}/{id}", fx.workspace))
        .bind(name)
        .bind(mime)
        .bind(size)
        .bind(purpose)
        .execute(&pool)
        .await
        .unwrap();
    }

    // User1 sends original message with fwd_file and (hypothetically) an avatar-purpose file.
    let (orig_msg, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": "original share",
            "attachments": [
                { "file_id": fwd_file, "name": "deck.pdf", "mime": "application/pdf", "size": 4096 },
                { "file_id": avatar_purpose_file, "name": "unused-avatar.png", "mime": "image/png", "size": 512 },
            ]
        }),
        None,
    )
    .await
    .unwrap();

    // User2 forwards fwd_file to target_ch (uploader_id remains user1).
    let (fwd_msg, _) = messages::create_message(
        &pool,
        target_ch.id,
        fx.user2,
        Uuid::new_v4(),
        json!({
            "text": "fyi",
            "attachments": [
                { "file_id": fwd_file, "name": "deck.pdf", "mime": "application/pdf", "size": 4096 },
            ]
        }),
        None,
    )
    .await
    .unwrap();

    // 1. User1 deletes original message: fwd_file must survive because user2's forward still references it,
    //    and avatar_purpose_file must NOT be deleted here (purpose = 'avatar' is owned by orphan avatar GC).
    let out1 = messages::delete_message_with_files(&pool, orig_msg.id, fx.user1)
        .await
        .unwrap();
    assert!(
        !out1.deleted_files.iter().any(|f| f.id == fwd_file),
        "fwd_file must remain while user2's forwarded message is still alive"
    );
    assert!(
        !out1
            .deleted_files
            .iter()
            .any(|f| f.id == avatar_purpose_file),
        "purpose = 'avatar' files must not be deleted by message deletion"
    );

    // 2. User2 now deletes the forwarded message (last live reference):
    //    fwd_file must be deleted from `files`, enqueued in `deleted_storage_objects`,
    //    released from quota accounting, and must NOT resurrect in user1's Files Center.
    let out2 = messages::delete_message_with_files(&pool, fwd_msg.id, fx.user2)
        .await
        .unwrap();
    assert!(
        out2.deleted_files.iter().any(|f| f.id == fwd_file),
        "deleting the last cross-user forwarded reference must reclaim fwd_file"
    );

    let file_still_exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM files WHERE id = $1)")
            .bind(fwd_file)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        !file_still_exists,
        "fwd_file row must be removed from files"
    );

    let outbox_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM deleted_storage_objects WHERE object_key = $1")
            .bind(format!("ws/{}/{fwd_file}", fx.workspace))
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        outbox_count >= 1,
        "deleted forwarded file object must be enqueued in deleted_storage_objects"
    );

    let listed_u1 = files::list_workspace_files(&pool, fx.workspace, fx.user1)
        .await
        .unwrap();
    assert!(
        !listed_u1.iter().any(|f| f.id == fwd_file),
        "deleted forwarded file must NOT resurrect in original uploader's Files Center"
    );
}

#[tokio::test]
async fn email_targeted_invite_requires_email_verification_before_granting_role() {
    use crate::auth::issue_token;
    use tokio::net::TcpListener;

    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let secret = "integration-test-jwt-secret-32chars!!";
    let (hub, _) = tokio::sync::broadcast::channel(32);
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret.to_owned(),
        hub,
        std::sync::Arc::new(LocalStorage::new(dir.path().to_path_buf())),
        "https://app.oarchat.test".to_owned(),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    )
    .with_public_api_base_url(format!("http://{addr}"));
    let app = crate::api::router(state.clone());
    let server = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    // Owner sends a direct email admin invite to admin-invitee@acme.io.
    let owner_token = issue_token(secret, fx.user1, 0).unwrap();
    let http = reqwest::Client::new();
    let send_resp = http
        .post(format!(
            "http://{addr}/v1/workspaces/{}/invites/email",
            fx.workspace
        ))
        .bearer_auth(&owner_token)
        .json(&json!({
            "emails": ["admin-invitee@acme.io"],
            "role": "admin",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(send_resp.status(), 200);
    let send_body: serde_json::Value = send_resp.json().await.unwrap();
    assert_eq!(send_body["sent"].as_array().unwrap().len(), 1);
    let invite_code = send_body["sent"][0]["code"].as_str().unwrap().to_string();
    let invite_url = send_body["sent"][0]["invite_url"]
        .as_str()
        .unwrap()
        .to_string();
    // High #4: invite URL points to PUBLIC_API_BASE_URL (which serves /invite/{code}),
    // while the HTML landing page links web continuation to APP_BASE_URL.
    assert_eq!(invite_url, format!("http://{addr}/invite/{invite_code}"));
    let landing_resp = http.get(&invite_url).send().await.unwrap();
    assert_eq!(landing_resp.status(), 200);
    let landing_html = landing_resp.text().await.unwrap();
    assert!(
        landing_html.contains(&format!(
            "https://app.oarchat.test/invite/#code={invite_code}"
        )),
        "M16: landing page must pass invite code in URL fragment, not query string"
    );

    // M17: public /v1/auth/register rejects unverified requests without verification_code.
    let unverified_reg_resp = http
        .post(format!("http://{addr}/v1/auth/register"))
        .json(&json!({
            "email": "admin-invitee@acme.io",
            "password": "password-1234",
            "display_name": "Unverified Attacker",
            "invite_code": invite_code,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(unverified_reg_resp.status(), 400);
    assert_eq!(
        unverified_reg_resp
            .json::<serde_json::Value>()
            .await
            .unwrap()["code"],
        "verification_code_required"
    );

    // High #1: even for a legacy/OAuth unverified account with that email invite,
    // membership/admin must NOT be granted before verification.
    let (invitee_id, invitee_token, seeded_workspaces) = seed_unverified_user_session(
        &state,
        "admin-invitee@acme.io",
        "password-1234",
        "Unverified Attacker",
        Some(&invite_code),
    )
    .await;
    assert_eq!(seeded_workspaces.len(), 0);

    let membership_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM memberships WHERE workspace_id = $1 AND user_id = $2",
    )
    .bind(fx.workspace)
    .bind(invitee_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(membership_count, 0);

    // Direct accept before verifying email must fail with invite_email_verification_required.
    let accept_before = http
        .post(format!("http://{addr}/v1/invites/{invite_code}/accept"))
        .bearer_auth(&invitee_token)
        .send()
        .await
        .unwrap();
    assert_eq!(accept_before.status(), 400);
    let accept_before_body: serde_json::Value = accept_before.json().await.unwrap();
    assert_eq!(
        accept_before_body["code"],
        "invite_email_verification_required"
    );

    // Once email ownership is verified, accepting the invite succeeds and grants admin role.
    sqlx::query("UPDATE users SET email_verified = TRUE WHERE id = $1")
        .bind(invitee_id)
        .execute(&pool)
        .await
        .unwrap();
    let accept_after = http
        .post(format!("http://{addr}/v1/invites/{invite_code}/accept"))
        .bearer_auth(&invitee_token)
        .send()
        .await
        .unwrap();
    assert_eq!(accept_after.status(), 200);
    let granted_role: String =
        sqlx::query_scalar("SELECT role FROM memberships WHERE workspace_id = $1 AND user_id = $2")
            .bind(fx.workspace)
            .bind(invitee_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(granted_role, "admin");

    server.abort();
}

#[tokio::test]
async fn invite_mail_outbox_omits_plaintext_code_and_rolls_back_atomically_when_queue_full() {
    use crate::dynamic_config::ConfigCrypto;
    use crate::email_tokens::{Mailer, process_mail_outbox_batch_with_crypto};
    use std::sync::{Arc, Mutex};

    struct CapturingMailer {
        sent: Mutex<Vec<(String, String, String)>>,
    }
    #[async_trait::async_trait]
    impl Mailer for CapturingMailer {
        async fn send(&self, to: &str, subject: &str, body: &str) -> anyhow::Result<()> {
            self.sent
                .lock()
                .unwrap()
                .push((to.to_owned(), subject.to_owned(), body.to_owned()));
            Ok(())
        }
    }

    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let crypto = ConfigCrypto::new([0x33; 32]);

    // Queue capacity = 1 so the 1st recipient succeeds and the 2nd hits mail_queue_full.
    let emails = vec!["first@acme.io".to_string(), "second@acme.io".to_string()];
    let batch = invites::send_email_invites(
        &pool,
        fx.workspace,
        fx.user1,
        &emails,
        "member",
        7,
        Some("Welcome aboard"),
        None,
        &crypto,
        "https://api.oarchat.test",
        true,
        1,
    )
    .await
    .unwrap();
    assert_eq!(batch.sent.len(), 1);
    assert_eq!(batch.sent[0].target_email.as_deref(), Some("first@acme.io"));
    assert_eq!(batch.failed.len(), 1);
    assert_eq!(batch.failed[0].email, "second@acme.io");
    assert_eq!(batch.failed[0].code, "mail_queue_full");

    // High #3: second@acme.io must NOT leave an orphan pending invite in workspace_invites.
    let second_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM workspace_invites WHERE workspace_id = $1 AND target_email = 'second@acme.io'",
    )
    .bind(fx.workspace)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(second_count, 0);

    // High #2: mail_outbox.payload must NOT contain plaintext invite code or URL.
    let first_code = batch.sent[0].code.clone().unwrap();
    let outbox_row = sqlx::query("SELECT payload, invite_id FROM mail_outbox WHERE email = $1")
        .bind("first@acme.io")
        .fetch_one(&pool)
        .await
        .unwrap();
    let payload: serde_json::Value = outbox_row.get("payload");
    let payload_str = payload.to_string();
    assert!(!payload_str.contains(&first_code));
    assert!(!payload_str.contains("invite_url"));
    assert!(!payload_str.contains("https://api.oarchat.test/invite/"));
    let outbox_invite_id: Option<Uuid> = outbox_row.get("invite_id");
    assert_eq!(outbox_invite_id, Some(batch.sent[0].id));

    // Delivery worker decrypts code_ciphertext at send time and delivers the real link.
    let capturing = Arc::new(CapturingMailer {
        sent: Mutex::new(Vec::new()),
    });
    let processed = process_mail_outbox_batch_with_crypto(&pool, capturing.as_ref(), Some(&crypto))
        .await
        .unwrap();
    assert_eq!(processed, 1);
    let delivered = capturing.sent.lock().unwrap().clone();
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0].0, "first@acme.io");
    assert!(
        delivered[0]
            .2
            .contains(&format!("https://api.oarchat.test/invite/{first_code}"))
    );

    // After delivery, mail_outbox still contains zero plaintext credentials.
    let sent_payload: serde_json::Value =
        sqlx::query_scalar("SELECT payload FROM mail_outbox WHERE email = 'first@acme.io'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(!sent_payload.to_string().contains(&first_code));

    // Retrying second@acme.io after queue drains succeeds cleanly (not invite_already_pending).
    let retry_emails = vec!["second@acme.io".to_string()];
    let retry_batch = invites::send_email_invites(
        &pool,
        fx.workspace,
        fx.user1,
        &retry_emails,
        "member",
        7,
        None,
        None,
        &crypto,
        "https://api.oarchat.test",
        true,
        1,
    )
    .await
    .unwrap();
    assert_eq!(retry_batch.sent.len(), 1);
    assert!(retry_batch.failed.is_empty());

    // Resend rollback check: move first@acme.io's last_sent_at into the past, keep queue full (1 pending job),
    // verify resend fails with mail_queue_full AND does not advance last_sent_at.
    let old_sent_at = Utc::now() - Duration::minutes(10);
    sqlx::query("UPDATE workspace_invites SET last_sent_at = $2 WHERE id = $1")
        .bind(batch.sent[0].id)
        .bind(old_sent_at)
        .execute(&pool)
        .await
        .unwrap();
    let resend_err = invites::resend_email_invite(
        &pool,
        fx.workspace,
        batch.sent[0].id,
        fx.user1,
        None,
        &crypto,
        "https://api.oarchat.test",
        true,
        1,
    )
    .await
    .unwrap_err();
    assert!(matches!(
        resend_err,
        ApiError::BadRequest {
            code: "mail_queue_full",
            ..
        }
    ));
    let persisted_sent_at: Option<chrono::DateTime<Utc>> =
        sqlx::query_scalar("SELECT last_sent_at FROM workspace_invites WHERE id = $1")
            .bind(batch.sent[0].id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        persisted_sent_at.map(|t| t.timestamp()),
        Some(old_sent_at.timestamp())
    );
}

#[tokio::test]
async fn concurrent_reset_and_accept_same_invite_does_not_deadlock() {
    use crate::dynamic_config::ConfigCrypto;

    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let crypto = ConfigCrypto::new([0x44; 32]);

    // Create 8 verified outsider accounts and race reset vs accept repeatedly.
    for i in 0..8 {
        let outsider = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO users (id, email, display_name, password_hash, email_verified)
             VALUES ($1, $2, $3, 'test-only', TRUE)",
        )
        .bind(outsider)
        .bind(format!("racer-{i}-{outsider}@acme.io"))
        .bind(format!("Racer {i}"))
        .execute(&pool)
        .await
        .unwrap();

        let (code, created_invite) = invites::create(&pool, fx.workspace, fx.user1, None)
            .await
            .unwrap();

        let pool_a = pool.clone();
        let pool_b = pool.clone();
        let ws = fx.workspace;
        let owner = fx.user1;
        let inv_id = created_invite.id;
        let crypto_a = crypto.clone();

        let (res_reset, res_accept) = tokio::join!(
            async move {
                invites::reset_link(
                    &pool_a,
                    ws,
                    inv_id,
                    owner,
                    None,
                    &crypto_a,
                    "https://api.oarchat.test",
                )
                .await
            },
            async move {
                let mut tx = pool_b.begin().await.unwrap();
                let res = invites::accept_in_tx(&mut tx, &code, outsider).await;
                if res.is_ok() {
                    tx.commit().await.unwrap();
                }
                res
            }
        );

        assert!(
            res_reset.is_ok(),
            "reset_link must never fail with deadlock: {res_reset:?}"
        );
        match res_accept {
            Ok(_)
            | Err(ApiError::BadRequest {
                code: "invite_revoked",
                ..
            }) => {}
            other => panic!("unexpected accept result in race: {other:?}"),
        }
    }
}

#[tokio::test]
async fn deferred_email_invites_redeem_on_verify_across_register_login_and_oauth() {
    use crate::auth::issue_token;
    use tokio::net::TcpListener;

    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let secret = "integration-test-jwt-secret-32chars!!";
    let (hub, _) = tokio::sync::broadcast::channel(32);
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret.to_owned(),
        hub,
        std::sync::Arc::new(LocalStorage::new(dir.path().to_path_buf())),
        format!("http://{addr}"),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let app = crate::api::router(state.clone());
    let server = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    let owner_token = issue_token(secret, fx.user1, 0).unwrap();
    let http = reqwest::Client::new();

    // 1. Register with email-targeted admin invite -> verify via /v1/auth/email/verify
    //    (simulating native restart / external browser verification) grants ONLY target workspace.
    let send_reg = http
        .post(format!(
            "http://{addr}/v1/workspaces/{}/invites/email",
            fx.workspace
        ))
        .bearer_auth(&owner_token)
        .json(&json!({
            "emails": ["native-restart@acme.io", "existing-unverified@acme.io", "oauth-nonauth@fastmail.example"],
            "role": "admin",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(send_reg.status(), 200);
    let sent_items = send_reg.json::<serde_json::Value>().await.unwrap()["sent"]
        .as_array()
        .unwrap()
        .clone();
    let code_for = |target: &str| {
        sent_items
            .iter()
            .find(|item| item["target_email"].as_str() == Some(target))
            .unwrap()["code"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let reg_code = code_for("native-restart@acme.io");
    let login_code = code_for("existing-unverified@acme.io");
    let oauth_code = code_for("oauth-nonauth@fastmail.example");

    let (reg_user_id, _reg_tok, reg_workspaces) = seed_unverified_user_session(
        &state,
        "native-restart@acme.io",
        "password-1234",
        "Native User",
        Some(&reg_code),
    )
    .await;
    assert_eq!(reg_workspaces.len(), 0);

    // Issue a real verification token and verify via POST /v1/auth/email/verify.
    let issue_verify_token = |uid: Uuid| {
        let pool = pool.clone();
        async move {
            crate::email_tokens::create_token(&pool, uid, "verify", Duration::hours(24))
                .await
                .unwrap()
                .0
        }
    };
    let verify_tok_1 = issue_verify_token(reg_user_id).await;
    let verify_resp_1 = http
        .post(format!("http://{addr}/v1/auth/email/verify"))
        .json(&json!({ "token": verify_tok_1 }))
        .send()
        .await
        .unwrap();
    assert_eq!(verify_resp_1.status(), 200);

    let reg_workspaces = db::workspaces_for_user(&pool, reg_user_id).await.unwrap();
    assert_eq!(
        reg_workspaces.len(),
        1,
        "verify_email must redeem invited workspace instead of creating an extra personal workspace"
    );
    assert_eq!(reg_workspaces[0].id, fx.workspace);
    let reg_role: String =
        sqlx::query_scalar("SELECT role FROM memberships WHERE workspace_id = $1 AND user_id = $2")
            .bind(fx.workspace)
            .bind(reg_user_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(reg_role, "admin");

    // 2. Existing unverified password user logging in with matching email invite
    //    must receive a 200 session without premature membership, then join on verify.
    let password_hash = crate::auth::hash_password("password-1234").unwrap();
    let mut tx = pool.begin().await.unwrap();
    let existing_user = db::insert_user_in_tx(
        &mut tx,
        "existing-unverified@acme.io",
        &password_hash,
        "Unverified Existing",
        false,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let login_resp = http
        .post(format!("http://{addr}/v1/auth/login"))
        .json(&json!({
            "email": "existing-unverified@acme.io",
            "password": "password-1234",
            "invite_code": login_code,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        login_resp.status(),
        200,
        "unverified user logging in with email invite must obtain a session to verify email"
    );
    let login_body: serde_json::Value = login_resp.json().await.unwrap();
    assert_eq!(login_body["user"]["email_verified"], false);
    assert_eq!(login_body["workspaces"].as_array().unwrap().len(), 0);
    let login_token = login_body["token"].as_str().unwrap().to_string();

    // No premature membership before verification.
    let pre_verify_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM memberships WHERE workspace_id = $1 AND user_id = $2",
    )
    .bind(fx.workspace)
    .bind(existing_user.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(pre_verify_count, 0);

    // Direct accept before verification is still blocked.
    let blocked_accept = http
        .post(format!("http://{addr}/v1/invites/{login_code}/accept"))
        .bearer_auth(&login_token)
        .send()
        .await
        .unwrap();
    assert_eq!(blocked_accept.status(), 400);

    // Completing email verification grants the invited admin membership.
    let verify_tok_2 = issue_verify_token(existing_user.id).await;
    let verify_resp_2 = http
        .post(format!("http://{addr}/v1/auth/email/verify"))
        .json(&json!({ "token": verify_tok_2 }))
        .send()
        .await
        .unwrap();
    assert_eq!(verify_resp_2.status(), 200);
    let login_role: String =
        sqlx::query_scalar("SELECT role FROM memberships WHERE workspace_id = $1 AND user_id = $2")
            .bind(fx.workspace)
            .bind(existing_user.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(login_role, "admin");

    // 3. Non-authoritative Google OAuth user with email-targeted invite must also
    //    establish an unverified session and defer membership until verify_email.
    let google_identity = crate::oauth::extract_google_identity(&json!({
        "sub": "google-non-auth-invitee",
        "email": "oauth-nonauth@fastmail.example",
        "email_verified": true,
        "name": "OAuth NonAuth",
    }))
    .unwrap();
    let mut oauth_tx = pool.begin().await.unwrap();
    let default_plans = crate::dynamic_config::PlansDomainConfig::default();
    let (oauth_resp, oauth_accepted) = crate::oauth::authenticate_external_identity_for_test(
        &mut oauth_tx,
        secret,
        &google_identity,
        Some(&oauth_code),
        &default_plans,
    )
    .await
    .unwrap();
    oauth_tx.commit().await.unwrap();
    assert!(oauth_accepted.is_none());
    assert!(!oauth_resp.user.email_verified);
    assert!(oauth_resp.workspaces.is_empty());

    let verify_tok_3 = issue_verify_token(oauth_resp.user.id).await;
    let verify_resp_3 = http
        .post(format!("http://{addr}/v1/auth/email/verify"))
        .json(&json!({ "token": verify_tok_3 }))
        .send()
        .await
        .unwrap();
    assert_eq!(verify_resp_3.status(), 200);
    let oauth_role: String =
        sqlx::query_scalar("SELECT role FROM memberships WHERE workspace_id = $1 AND user_id = $2")
            .bind(fx.workspace)
            .bind(oauth_resp.user.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(oauth_role, "admin");

    server.abort();
}

#[tokio::test]
async fn reset_link_rejects_retry_on_revoked_invite_and_preserves_full_ttl_days() {
    use crate::dynamic_config::ConfigCrypto;

    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let crypto = ConfigCrypto::new([0x55; 32]);

    let (_code, created) = invites::create(&pool, fx.workspace, fx.user1, None)
        .await
        .unwrap();

    // Simulate sub-second DB clock skew on an existing row (`expires_at - created_at` = 7d - 500ms).
    sqlx::query(
        "UPDATE workspace_invites
         SET created_at = expires_at - interval '7 days' + interval '500 milliseconds'
         WHERE id = $1",
    )
    .bind(created.id)
    .execute(&pool)
    .await
    .unwrap();

    // First reset succeeds and preserves full 7-day TTL (not truncated to 6 days).
    let (_new_code, replacement) = invites::reset_link(
        &pool,
        fx.workspace,
        created.id,
        fx.user1,
        None,
        &crypto,
        "https://api.oarchat.test",
    )
    .await
    .unwrap();
    let reset_ttl_secs = (replacement.expires_at - replacement.created_at).num_seconds();
    assert_eq!(
        reset_ttl_secs,
        7 * 86_400,
        "reset must preserve full 7-day TTL instead of truncating to 6 days"
    );

    // Retrying reset on the same old invite ID must fail with invite_revoked
    // and must NOT create a second active replacement link.
    let retry_err = invites::reset_link(
        &pool,
        fx.workspace,
        created.id,
        fx.user1,
        None,
        &crypto,
        "https://api.oarchat.test",
    )
    .await
    .unwrap_err();
    assert!(matches!(
        retry_err,
        ApiError::BadRequest {
            code: "invite_revoked",
            ..
        }
    ));

    let active_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM workspace_invites
         WHERE workspace_id = $1 AND target_email IS NULL AND revoked_at IS NULL",
    )
    .bind(fx.workspace)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(active_count, 1);
}

#[tokio::test]
async fn seat_recovery_retries_pending_invites_and_cross_device_login_skips_personal_workspace() {
    use crate::auth::issue_token;
    use tokio::net::TcpListener;

    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let secret = "integration-test-jwt-secret-32chars!!";
    let (hub, _) = tokio::sync::broadcast::channel(32);
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret.to_owned(),
        hub,
        std::sync::Arc::new(LocalStorage::new(dir.path().to_path_buf())),
        format!("http://{addr}"),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let app = crate::api::router(state.clone());
    let server = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    let owner_token = issue_token(secret, fx.user1, 0).unwrap();
    let http = reqwest::Client::new();

    // Send 4 email-targeted admin invites.
    let send_resp = http
        .post(format!(
            "http://{addr}/v1/workspaces/{}/invites/email",
            fx.workspace
        ))
        .bearer_auth(&owner_token)
        .json(&json!({
            "emails": [
                "cross-device@acme.io",
                "seat-login@acme.io",
                "seat-send@acme.io",
                "seat-list@acme.io",
            ],
            "role": "admin",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(send_resp.status(), 200);
    let sent_items = send_resp.json::<serde_json::Value>().await.unwrap()["sent"]
        .as_array()
        .unwrap()
        .clone();
    let code_for = |target: &str| {
        sent_items
            .iter()
            .find(|item| item["target_email"].as_str() == Some(target))
            .unwrap()["code"]
            .as_str()
            .unwrap()
            .to_string()
    };

    let issue_verify_token = |uid: Uuid| {
        let pool = pool.clone();
        async move {
            crate::email_tokens::create_token(&pool, uid, "verify", Duration::hours(24))
                .await
                .unwrap()
                .0
        }
    };

    // Part A (Medium #1): Cross-device login before email verification without
    // passing invite_code must NOT prematurely create a personal workspace.
    let (cross_uid, _cross_tok, _) = seed_unverified_user_session(
        &state,
        "cross-device@acme.io",
        "password-1234",
        "Cross Device",
        Some(&code_for("cross-device@acme.io")),
    )
    .await;

    // Login from a second device WITHOUT invite_code in the payload.
    let cross_login = http
        .post(format!("http://{addr}/v1/auth/login"))
        .json(&json!({
            "email": "cross-device@acme.io",
            "password": "password-1234",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(cross_login.status(), 200);
    let cross_login_body: serde_json::Value = cross_login.json().await.unwrap();
    assert_eq!(
        cross_login_body["workspaces"].as_array().unwrap().len(),
        0,
        "cross-device login while a pending invite exists must not create a personal workspace"
    );

    // Part B (High #1): Cap workspace seats at 2 (current active count = 2: user1 & user2).
    sqlx::query(
        "INSERT INTO workspace_quotas (workspace_id, plan_tier, seat_limit)
         VALUES ($1, 'free', 2)
         ON CONFLICT (workspace_id) DO UPDATE SET seat_limit = 2",
    )
    .bind(fx.workspace)
    .execute(&pool)
    .await
    .unwrap();

    // Register & verify 3 accounts while seats are full -> verify succeeds,
    // pending_invite_acceptances rows remain intact because seat_limit_exceeded.
    let mut verified_users = Vec::new();
    for email in [
        "seat-login@acme.io",
        "seat-send@acme.io",
        "seat-list@acme.io",
    ] {
        let (uid, jwt, _) = seed_unverified_user_session(
            &state,
            email,
            "password-1234",
            email,
            Some(&code_for(email)),
        )
        .await;

        let vtok = issue_verify_token(uid).await;
        let vresp = http
            .post(format!("http://{addr}/v1/auth/email/verify"))
            .json(&json!({ "token": vtok }))
            .send()
            .await
            .unwrap();
        assert_eq!(vresp.status(), 200);

        let is_member: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM memberships WHERE workspace_id = $1 AND user_id = $2)",
        )
        .bind(fx.workspace)
        .bind(uid)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(!is_member, "seat cap must block membership before recovery");

        let pending_kept: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM pending_invite_acceptances WHERE user_id = $1",
        )
        .bind(uid)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(pending_kept, 1, "pending invite must be kept on seat limit");
        verified_users.push((email, uid, jwt));
    }

    // Free up seats (raise seat limit to 20).
    sqlx::query("UPDATE workspace_quotas SET seat_limit = 20 WHERE workspace_id = $1")
        .bind(fx.workspace)
        .execute(&pool)
        .await
        .unwrap();

    // Retry path 1: Re-login automatically redeems pending invite and puts it first.
    let (email_login, uid_login, _) = &verified_users[0];
    let relogin = http
        .post(format!("http://{addr}/v1/auth/login"))
        .json(&json!({
            "email": email_login,
            "password": "password-1234",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(relogin.status(), 200);
    let relogin_body: serde_json::Value = relogin.json().await.unwrap();
    assert_eq!(
        relogin_body["workspaces"][0]["id"].as_str(),
        Some(fx.workspace.to_string().as_str())
    );
    let role_login: String =
        sqlx::query_scalar("SELECT role FROM memberships WHERE workspace_id = $1 AND user_id = $2")
            .bind(fx.workspace)
            .bind(uid_login)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(role_login, "admin");

    // Retry path 2: POST /v1/auth/email/verify/send on already_verified user redeems pending invite.
    let (_, uid_send, jwt_send) = &verified_users[1];
    let send_retry = http
        .post(format!("http://{addr}/v1/auth/email/verify/send"))
        .bearer_auth(jwt_send)
        .send()
        .await
        .unwrap();
    assert_eq!(send_retry.status(), 200);
    assert_eq!(
        send_retry.json::<serde_json::Value>().await.unwrap()["already_verified"],
        true
    );
    let role_send: String =
        sqlx::query_scalar("SELECT role FROM memberships WHERE workspace_id = $1 AND user_id = $2")
            .bind(fx.workspace)
            .bind(uid_send)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(role_send, "admin");

    // Retry path 3: GET /v1/workspaces automatically redeems pending invite and returns it.
    let (_, uid_list, jwt_list) = &verified_users[2];
    let list_retry = http
        .get(format!("http://{addr}/v1/workspaces"))
        .bearer_auth(jwt_list)
        .send()
        .await
        .unwrap();
    assert_eq!(list_retry.status(), 200);
    let list_ws = list_retry.json::<serde_json::Value>().await.unwrap();
    assert!(
        list_ws
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["id"].as_str() == Some(fx.workspace.to_string().as_str()))
    );
    let role_list: String =
        sqlx::query_scalar("SELECT role FROM memberships WHERE workspace_id = $1 AND user_id = $2")
            .bind(fx.workspace)
            .bind(uid_list)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(role_list, "admin");

    // Verify cross-device user now joins ONLY fx.workspace after verifying email.
    let cross_vtok = issue_verify_token(cross_uid).await;
    let cross_vresp = http
        .post(format!("http://{addr}/v1/auth/email/verify"))
        .json(&json!({ "token": cross_vtok }))
        .send()
        .await
        .unwrap();
    assert_eq!(cross_vresp.status(), 200);
    let cross_workspaces = db::workspaces_for_user(&pool, cross_uid).await.unwrap();
    assert_eq!(cross_workspaces.len(), 1);
    assert_eq!(cross_workspaces[0].id, fx.workspace);

    server.abort();
}

#[tokio::test]
async fn login_with_original_invite_succeeds_while_seats_full_and_unverified_workspaces_skips_lock()
{
    use crate::auth::issue_token;
    use tokio::net::TcpListener;

    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let secret = "integration-test-jwt-secret-32chars!!";
    let (hub, _) = tokio::sync::broadcast::channel(32);
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret.to_owned(),
        hub,
        std::sync::Arc::new(LocalStorage::new(dir.path().to_path_buf())),
        "https://app.oarchat.test".to_owned(),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    )
    .with_public_api_base_url(format!("http://{addr}"));
    let app = crate::api::router(state.clone());
    let server = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    let owner_token = issue_token(secret, fx.user1, 0).unwrap();
    let http = reqwest::Client::new();

    // Issue two email-targeted admin invites.
    let send_resp = http
        .post(format!(
            "http://{addr}/v1/workspaces/{}/invites/email",
            fx.workspace
        ))
        .bearer_auth(&owner_token)
        .json(&json!({
            "emails": [
                "seat-relogin-code@acme.io",
                "lockless-unverified@acme.io",
            ],
            "role": "admin",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(send_resp.status(), 200);
    let sent_items = send_resp.json::<serde_json::Value>().await.unwrap()["sent"]
        .as_array()
        .unwrap()
        .clone();
    let code_for = |target: &str| {
        sent_items
            .iter()
            .find(|item| item["target_email"].as_str() == Some(target))
            .unwrap()["code"]
            .as_str()
            .unwrap()
            .to_string()
    };

    // Part 1: Cap seats at 2 (user1 + user2 already occupy both seats).
    sqlx::query(
        "INSERT INTO workspace_quotas (workspace_id, plan_tier, seat_limit)
         VALUES ($1, 'free', 2)
         ON CONFLICT (workspace_id) DO UPDATE SET seat_limit = 2",
    )
    .bind(fx.workspace)
    .execute(&pool)
    .await
    .unwrap();

    let seat_code = code_for("seat-relogin-code@acme.io");
    let (seat_uid, _seat_tok, _) = seed_unverified_user_session(
        &state,
        "seat-relogin-code@acme.io",
        "password-1234",
        "Seat Relogin",
        Some(&seat_code),
    )
    .await;

    // Verify email while seats are still full -> verify succeeds and keeps pending row.
    let mailer = RecordingMailer::default();
    let already = crate::email_tokens::request_email_verification(
        &pool,
        &mailer,
        &format!("http://{addr}"),
        seat_uid,
    )
    .await
    .unwrap();
    assert!(!already);
    let votp = extract_six_digit_otp(&mailer.messages.lock().unwrap()[0].2);
    let seat_verify_jwt = issue_token(secret, seat_uid, 0).unwrap();
    let vresp = http
        .post(format!("http://{addr}/v1/auth/email/verify"))
        .bearer_auth(&seat_verify_jwt)
        .json(&json!({ "token": votp }))
        .send()
        .await
        .unwrap();
    assert_eq!(vresp.status(), 200);

    // Logging in WITH the original invite code while seats are still full must
    // succeed and issue a session instead of failing with 400 seat_limit_exceeded.
    let login_with_code = http
        .post(format!("http://{addr}/v1/auth/login"))
        .json(&json!({
            "email": "seat-relogin-code@acme.io",
            "password": "password-1234",
            "invite_code": seat_code,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(login_with_code.status(), 200);
    let login_body: serde_json::Value = login_with_code.json().await.unwrap();
    let seat_jwt = login_body["token"].as_str().unwrap().to_string();
    assert!(!seat_jwt.is_empty());

    // Pending invite row stays queued and direct accept still reports seat_limit_exceeded.
    let pending_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM pending_invite_acceptances WHERE user_id = $1")
            .bind(seat_uid)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(pending_count, 1);

    let direct_accept = http
        .post(format!("http://{addr}/v1/invites/{seat_code}/accept"))
        .bearer_auth(&seat_jwt)
        .send()
        .await
        .unwrap();
    assert_eq!(direct_accept.status(), 400);
    assert_eq!(
        direct_accept.json::<serde_json::Value>().await.unwrap()["code"],
        "seat_limit_exceeded"
    );

    // Once seats recover, logging in with the original invite code grants membership.
    sqlx::query("UPDATE workspace_quotas SET seat_limit = 20 WHERE workspace_id = $1")
        .bind(fx.workspace)
        .execute(&pool)
        .await
        .unwrap();
    let login_after_recovery = http
        .post(format!("http://{addr}/v1/auth/login"))
        .json(&json!({
            "email": "seat-relogin-code@acme.io",
            "password": "password-1234",
            "invite_code": seat_code,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(login_after_recovery.status(), 200);
    let recovery_body: serde_json::Value = login_after_recovery.json().await.unwrap();
    assert_eq!(
        recovery_body["workspaces"][0]["id"].as_str(),
        Some(fx.workspace.to_string().as_str())
    );
    let granted_role: String =
        sqlx::query_scalar("SELECT role FROM memberships WHERE workspace_id = $1 AND user_id = $2")
            .bind(fx.workspace)
            .bind(seat_uid)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(granted_role, "admin");
    let remaining_pending: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM pending_invite_acceptances WHERE user_id = $1")
            .bind(seat_uid)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(remaining_pending, 0);

    // Part 2: Unverified user with a pending invite targeting fx.workspace must NOT wait
    // on fx.workspace's FOR UPDATE write lock when calling GET /v1/workspaces.
    let (_unv_uid, unverified_jwt, _) = seed_unverified_user_session(
        &state,
        "lockless-unverified@acme.io",
        "password-1234",
        "Lockless Unverified",
        Some(&code_for("lockless-unverified@acme.io")),
    )
    .await;

    let mut lock_tx = pool.begin().await.unwrap();
    let _locked: Uuid = sqlx::query_scalar("SELECT id FROM workspaces WHERE id = $1 FOR UPDATE")
        .bind(fx.workspace)
        .fetch_one(&mut *lock_tx)
        .await
        .unwrap();

    let me_resp = tokio::time::timeout(
        std::time::Duration::from_millis(500),
        http.get(format!("http://{addr}/v1/me"))
            .bearer_auth(&unverified_jwt)
            .send(),
    )
    .await
    .expect("/v1/me must not block on workspace write lock")
    .unwrap();
    assert_eq!(me_resp.status(), 200);

    let ws_resp = tokio::time::timeout(
        std::time::Duration::from_millis(500),
        http.get(format!("http://{addr}/v1/workspaces"))
            .bearer_auth(&unverified_jwt)
            .send(),
    )
    .await
    .expect("unverified /v1/workspaces must not wait on target workspace write lock")
    .unwrap();
    assert_eq!(ws_resp.status(), 200);
    assert_eq!(
        ws_resp.json::<serde_json::Value>().await.unwrap(),
        json!([])
    );

    lock_tx.rollback().await.unwrap();
    server.abort();
}

#[tokio::test]
async fn pending_invite_queue_timeout_does_not_fail_committed_email_verify_or_oauth_exchange() {
    use crate::auth::{issue_token, token_sha256};
    use base64::Engine;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use sha2::{Digest, Sha256};
    use sqlx::Executor;
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
    use std::str::FromStr;
    use tokio::net::TcpListener;

    let test_db = crate::test_db::TestDb::new().await;
    let admin_pool = test_db.pool.clone();
    let fx = setup(&admin_pool, true).await;

    // Dedicated server pool scoped to the same isolated test schema with a short
    // lock_timeout so locking `pending_invite_acceptances` deterministically triggers
    // a PostgreSQL timeout error on queue queries without blocking other tables.
    let schema = test_db.schema.clone();
    let base_opts = PgConnectOptions::from_str(&crate::test_db::test_database_url()).unwrap();
    let server_pool = PgPoolOptions::new()
        .max_connections(5)
        .after_connect(move |conn, _| {
            let schema = schema.clone();
            Box::pin(async move {
                conn.execute(sqlx::AssertSqlSafe(format!(
                    "SET search_path TO \"{schema}\", public; SET lock_timeout = '100ms';"
                )))
                .await?;
                Ok(())
            })
        })
        .connect_with(base_opts)
        .await
        .unwrap();

    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let secret = "integration-test-jwt-secret-32chars!!";
    let (hub, _) = tokio::sync::broadcast::channel(32);
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let oauth_config = crate::oauth::OAuthConfig {
        google: Some(crate::oauth::OAuthProviderConfig {
            client_id: "test-google-client-id".to_string(),
            client_secret: "test-google-client-secret".to_string(),
            authorize_url: "https://accounts.google.com/o/oauth2/v2/auth".to_string(),
            token_url: "https://oauth2.googleapis.com/token".to_string(),
            userinfo_url: "https://openidconnect.googleapis.com/userinfo".to_string(),
        }),
    };
    let state = crate::state::AppState::with_optional_redis(
        server_pool.clone(),
        None,
        secret.to_owned(),
        hub,
        std::sync::Arc::new(LocalStorage::new(dir.path().to_path_buf())),
        "https://app.oarchat.test".to_owned(),
        false,
        oauth_config,
        shutdown_rx,
    )
    .with_public_api_base_url(format!("http://{addr}"));
    let app = crate::api::router(state.clone());
    let server = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    let owner_token = issue_token(secret, fx.user1, 0).unwrap();
    let http = reqwest::Client::new();

    // Register an unverified user via email-targeted invite and issue a one-time verify token.
    let send_resp = http
        .post(format!(
            "http://{addr}/v1/workspaces/{}/invites/email",
            fx.workspace
        ))
        .bearer_auth(&owner_token)
        .json(&json!({
            "emails": ["verify-timeout@acme.io"],
            "role": "admin",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(send_resp.status(), 200);
    let invite_code = send_resp.json::<serde_json::Value>().await.unwrap()["sent"][0]["code"]
        .as_str()
        .unwrap()
        .to_string();

    let (verify_uid, verify_jwt, _) = seed_unverified_user_session(
        &state,
        "verify-timeout@acme.io",
        "password-1234",
        "Verify Timeout",
        Some(&invite_code),
    )
    .await;

    let mailer = RecordingMailer::default();
    let already = crate::email_tokens::request_email_verification(
        &admin_pool,
        &mailer,
        &format!("http://{addr}"),
        verify_uid,
    )
    .await
    .unwrap();
    assert!(!already);
    let verify_otp = extract_six_digit_otp(&mailer.messages.lock().unwrap()[0].2);

    // Prepare a valid one-time Google OAuth handoff attempt.
    let oauth_state = Uuid::new_v4();
    let handoff_code = "0123456789abcdef0123456789abcdef";
    let pkce_verifier = "a".repeat(64);
    let pkce_challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(pkce_verifier.as_bytes()));
    let handoff_hash = token_sha256(handoff_code);
    sqlx::query(
        "INSERT INTO oauth_login_attempts
            (id, provider, redirect_uri, client_challenge, client_kind, callback_started, handoff_hash, identity)
         VALUES ($1, 'google', 'https://app.oarchat.test/cb', $2, 'manual', true, $3, $4)",
    )
    .bind(oauth_state)
    .bind(&pkce_challenge)
    .bind(&handoff_hash)
    .bind(json!({
        "provider": "google",
        "provider_user_id": "google-timeout-sub-1",
        "email": {
            "address": "google-timeout@acme.io",
            "authoritative": true,
        },
        "display_name": "Google Timeout User",
    }))
    .execute(&admin_pool)
    .await
    .unwrap();

    // Lock `pending_invite_acceptances` exclusively so any query on the invite queue
    // fails with PostgreSQL lock_timeout (55P03) after 100ms.
    let mut lock_tx = admin_pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE pending_invite_acceptances IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *lock_tx)
        .await
        .unwrap();

    // 1. Email verification commits its one-time token and MUST return 200 OK (not 500)
    // even though the post-commit pending invite queue query timed out.
    let verify_resp = http
        .post(format!("http://{addr}/v1/auth/email/verify"))
        .bearer_auth(&verify_jwt)
        .json(&json!({ "token": verify_otp }))
        .send()
        .await
        .unwrap();
    assert_eq!(verify_resp.status(), 200);
    let verified_flag: bool = sqlx::query_scalar("SELECT email_verified FROM users WHERE id = $1")
        .bind(verify_uid)
        .fetch_one(&admin_pool)
        .await
        .unwrap();
    assert!(verified_flag);

    // 2. Google OAuth exchange commits its one-time handoff and MUST return 200 OK (not 500)
    // even though the post-commit pending invite queue query timed out.
    let oauth_resp = http
        .post(format!("http://{addr}/v1/auth/oauth/google/exchange"))
        .json(&json!({
            "code": handoff_code,
            "state": oauth_state,
            "verifier": pkce_verifier,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(oauth_resp.status(), 200);
    let oauth_body: serde_json::Value = oauth_resp.json().await.unwrap();
    assert!(!oauth_body["token"].as_str().unwrap_or_default().is_empty());
    assert_eq!(oauth_body["user"]["email"], "google-timeout@acme.io");
    assert_eq!(oauth_body["user"]["email_verified"], true);

    // Release the queue lock: subsequent GET /v1/workspaces still redeems the queued invite!
    lock_tx.rollback().await.unwrap();
    let ws_after = http
        .get(format!("http://{addr}/v1/workspaces"))
        .bearer_auth(&verify_jwt)
        .send()
        .await
        .unwrap();
    assert_eq!(ws_after.status(), 200);
    let ws_list = ws_after.json::<serde_json::Value>().await.unwrap();
    assert!(
        ws_list
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["id"].as_str() == Some(fx.workspace.to_string().as_str())),
        "pending invite must remain intact and redeem cleanly once queue recovers"
    );
    let granted_role: String =
        sqlx::query_scalar("SELECT role FROM memberships WHERE workspace_id = $1 AND user_id = $2")
            .bind(fx.workspace)
            .bind(verify_uid)
            .fetch_one(&admin_pool)
            .await
            .unwrap();
    assert_eq!(granted_role, "admin");

    server.abort();
    server_pool.close().await;
}

#[tokio::test]
async fn verify_email_returns_promptly_under_workspace_lock_and_provisions_uninvited_default_ws_after_queue_timeout()
 {
    use crate::auth::issue_token;
    use tokio::net::TcpListener;

    // Uses default TestDb pool (PostgreSQL default `lock_timeout = 0`) to prove
    // bounded lock timeouts work without custom connection-level settings.
    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let secret = "integration-test-jwt-secret-32chars!!";
    let (hub, _) = tokio::sync::broadcast::channel(32);
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret.to_owned(),
        hub,
        std::sync::Arc::new(LocalStorage::new(dir.path().to_path_buf())),
        "https://app.oarchat.test".to_owned(),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    )
    .with_public_api_base_url(format!("http://{addr}"));
    // Enable `require_verify_for_create_ws = true` for Part 2.
    {
        let mut cfg = (**state.runtime.load()).clone();
        cfg.auth.require_verify_for_create_ws = true;
        state.runtime.store(std::sync::Arc::new(cfg));
    }
    let app = crate::api::router(state.clone());
    let server = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    let owner_token = issue_token(secret, fx.user1, 0).unwrap();
    let http = reqwest::Client::new();

    let issue_verify_token = |uid: Uuid| {
        let pool = pool.clone();
        async move {
            crate::email_tokens::create_token(&pool, uid, "verify", Duration::hours(24))
                .await
                .unwrap()
                .0
        }
    };

    // Part 1: Target workspace write lock under default PG settings must NOT block
    // POST /v1/auth/email/verify past client timeout.
    let send_resp = http
        .post(format!(
            "http://{addr}/v1/workspaces/{}/invites/email",
            fx.workspace
        ))
        .bearer_auth(&owner_token)
        .json(&json!({
            "emails": ["locked-verify@acme.io"],
            "role": "admin",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(send_resp.status(), 200);
    let invite_code = send_resp.json::<serde_json::Value>().await.unwrap()["sent"][0]["code"]
        .as_str()
        .unwrap()
        .to_string();

    let (invited_uid, invited_jwt, _) = seed_unverified_user_session(
        &state,
        "locked-verify@acme.io",
        "password-1234",
        "Locked Verify",
        Some(&invite_code),
    )
    .await;
    let invited_vtok = issue_verify_token(invited_uid).await;

    // Hold FOR UPDATE write lock on target workspace while verifying email.
    let mut ws_lock_tx = pool.begin().await.unwrap();
    let _locked: Uuid = sqlx::query_scalar("SELECT id FROM workspaces WHERE id = $1 FOR UPDATE")
        .bind(fx.workspace)
        .fetch_one(&mut *ws_lock_tx)
        .await
        .unwrap();

    let verify_under_lock = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        http.post(format!("http://{addr}/v1/auth/email/verify"))
            .json(&json!({ "token": invited_vtok }))
            .send(),
    )
    .await
    .expect("POST /v1/auth/email/verify must not hang waiting on workspace write lock")
    .unwrap();
    assert_eq!(verify_under_lock.status(), 200);

    // Email is verified, invite stays queued, and no spurious personal workspace was created.
    let verified_flag: bool = sqlx::query_scalar("SELECT email_verified FROM users WHERE id = $1")
        .bind(invited_uid)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(verified_flag);
    let pending_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM pending_invite_acceptances WHERE user_id = $1")
            .bind(invited_uid)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(pending_count, 1);
    assert!(
        db::workspaces_for_user(&pool, invited_uid)
            .await
            .unwrap()
            .is_empty(),
        "invited user waiting on workspace lock must not receive a spurious personal workspace"
    );

    // Release workspace lock -> GET /v1/workspaces immediately redeems the queued invite.
    ws_lock_tx.rollback().await.unwrap();
    let ws_after_unlock = http
        .get(format!("http://{addr}/v1/workspaces"))
        .bearer_auth(&invited_jwt)
        .send()
        .await
        .unwrap();
    assert_eq!(ws_after_unlock.status(), 200);
    let unlocked_list: serde_json::Value = ws_after_unlock.json().await.unwrap();
    assert_eq!(unlocked_list.as_array().unwrap().len(), 1);
    assert_eq!(
        unlocked_list[0]["id"].as_str(),
        Some(fx.workspace.to_string().as_str())
    );
    let granted_role: String =
        sqlx::query_scalar("SELECT role FROM memberships WHERE workspace_id = $1 AND user_id = $2")
            .bind(fx.workspace)
            .bind(invited_uid)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(granted_role, "admin");

    // Part 2A: Uninvited user under `require_verify_for_create_ws = true` verifies email
    // while `pending_invite_acceptances` is exclusively locked (queue timeout).
    let (uninvited_uid, uninvited_jwt, uninvited_ws) = seed_unverified_user_session(
        &state,
        "no-invite-verify@acme.io",
        "password-1234",
        "No Invite Verify",
        None,
    )
    .await;
    assert!(uninvited_ws.is_empty());
    let uninvited_vtok = issue_verify_token(uninvited_uid).await;

    let mut queue_lock_tx = pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE pending_invite_acceptances IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *queue_lock_tx)
        .await
        .unwrap();

    let verify_no_invite = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        http.post(format!("http://{addr}/v1/auth/email/verify"))
            .json(&json!({ "token": uninvited_vtok }))
            .send(),
    )
    .await
    .expect("POST /v1/auth/email/verify must not hang when invite queue is locked")
    .unwrap();
    assert_eq!(verify_no_invite.status(), 200);
    queue_lock_tx.rollback().await.unwrap();

    // After fault recovery, GET /v1/workspaces MUST return the default workspace (not []).
    let ws_uninvited = http
        .get(format!("http://{addr}/v1/workspaces"))
        .bearer_auth(&uninvited_jwt)
        .send()
        .await
        .unwrap();
    assert_eq!(ws_uninvited.status(), 200);
    let ws_uninvited_list: serde_json::Value = ws_uninvited.json().await.unwrap();
    assert_eq!(
        ws_uninvited_list.as_array().unwrap().len(),
        1,
        "uninvited user must have a default workspace after email verification even if invite queue timed out"
    );

    // Part 2B: Even if default workspace creation itself also failed during verify_email
    // (leaving email_verified = true AND default_workspace_pending = true with 0 workspaces),
    // GET /v1/workspaces automatically provisions the default workspace on recovery.
    let (recovery_uid, recovery_jwt, _) = seed_unverified_user_session(
        &state,
        "no-invite-recover@acme.io",
        "password-1234",
        "No Invite Recover",
        None,
    )
    .await;
    sqlx::query("UPDATE users SET email_verified = TRUE WHERE id = $1")
        .bind(recovery_uid)
        .execute(&pool)
        .await
        .unwrap();

    let ws_recovered = http
        .get(format!("http://{addr}/v1/workspaces"))
        .bearer_auth(&recovery_jwt)
        .send()
        .await
        .unwrap();
    assert_eq!(ws_recovered.status(), 200);
    let recovered_list: serde_json::Value = ws_recovered.json().await.unwrap();
    assert_eq!(recovered_list.as_array().unwrap().len(), 1);
    let recovered_ws_id: Uuid = recovered_list[0]["id"].as_str().unwrap().parse().unwrap();

    // Part 2C: Once removed from their workspace (default_workspace_pending = false),
    // GET /v1/workspaces MUST return [] and NOT recreate a personal workspace.
    sqlx::query("DELETE FROM memberships WHERE workspace_id = $1 AND user_id = $2")
        .bind(recovered_ws_id)
        .bind(recovery_uid)
        .execute(&pool)
        .await
        .unwrap();
    let ws_after_kick = http
        .get(format!("http://{addr}/v1/workspaces"))
        .bearer_auth(&recovery_jwt)
        .send()
        .await
        .unwrap();
    assert_eq!(ws_after_kick.status(), 200);
    assert!(
        ws_after_kick
            .json::<serde_json::Value>()
            .await
            .unwrap()
            .as_array()
            .unwrap()
            .is_empty(),
        "removed user must still see [] from /v1/workspaces"
    );

    server.abort();
}

#[tokio::test]
async fn privacy_flags_and_soft_delete_purge_work() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;

    // Defaults to (true, true) before any preference row exists.
    assert_eq!(
        db::user_privacy_flags(&pool, fx.user1).await.unwrap(),
        (true, true)
    );
    assert!(
        db::hidden_online_user_ids(&pool, &[fx.user1, fx.user2])
            .await
            .unwrap()
            .is_empty()
    );

    // Storing privacy flags updates both helpers.
    crate::preferences::patch(
        &pool,
        fx.user1,
        &json!({"privacy": {"show_online_status": false, "show_typing_indicator": false}}),
    )
    .await
    .unwrap();
    assert_eq!(
        db::user_privacy_flags(&pool, fx.user1).await.unwrap(),
        (false, false)
    );
    let hidden = db::hidden_online_user_ids(&pool, &[fx.user1, fx.user2])
        .await
        .unwrap();
    assert!(hidden.contains(&fx.user1));
    assert!(!hidden.contains(&fx.user2));

    // Malformed sibling field (`show_typing_indicator`) must NOT break the
    // privacy query or cause `show_online_status: false` to fail open.
    sqlx::query(
        "UPDATE user_preferences
         SET data = jsonb_set(data, '{privacy,show_typing_indicator}', '\"not-a-bool\"'::jsonb)
         WHERE user_id = $1",
    )
    .bind(fx.user1)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        db::user_privacy_flags(&pool, fx.user1).await.unwrap(),
        (false, true)
    );

    // Patching an unrelated preference for an already-hidden user returns the
    // exact pre-patch hidden state atomically so no spurious `offline` event is
    // broadcast.
    let (prev_data, updated_prefs) =
        crate::preferences::patch_returning_previous(&pool, fx.user1, &json!({ "theme": "dark" }))
            .await
            .unwrap();
    assert!(!crate::preferences::show_online_status(&prev_data));
    assert!(!crate::preferences::show_online_status(&updated_prefs.data));

    // Soft-delete purge deletes expired rows AND cascaded thread replies, and
    // scrubs channel_events.payload.body for BOTH root and cascaded replies.
    let old_deleted = Uuid::new_v4();
    let cascaded_reply = Uuid::new_v4();
    let recent_deleted = Uuid::new_v4();
    let live_msg = Uuid::new_v4();
    for (id, parent_id, seq, deleted_days_ago) in [
        (old_deleted, None, 1i64, Some(45i64)),
        (cascaded_reply, Some(old_deleted), 2i64, None),
        (recent_deleted, None, 3i64, Some(5i64)),
        (live_msg, None, 4i64, None),
    ] {
        let deleted_at = deleted_days_ago.map(|days| Utc::now() - Duration::days(days));
        sqlx::query(
            "INSERT INTO messages (id, channel_id, parent_id, sender_id, seq, body, client_msg_id, deleted_at)
             VALUES ($1, $2, $3, $4, $5, '{\"text\":\"body\"}'::jsonb, $1, $6)",
        )
        .bind(id)
        .bind(fx.channel)
        .bind(parent_id)
        .bind(fx.user1)
        .bind(seq)
        .bind(deleted_at)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO channel_events (channel_id, seq, event_type, payload)
             VALUES ($1, $2, 'message.created', $3)",
        )
        .bind(fx.channel)
        .bind(seq)
        .bind(json!({
            "message_id": id,
            "sender_id": fx.user1,
            "parent_id": parent_id,
            "body": { "text": "secret body copy" }
        }))
        .execute(&pool)
        .await
        .unwrap();
    }

    // retention_days <= 0 disables purging.
    assert_eq!(db::purge_soft_deleted_messages(&pool, 0).await.unwrap(), 0);
    // 30-day retention removes the 45-day-old root + its cascaded reply (2 rows)
    // and scrubs channel_events.payload.body for both while keeping seq cursors.
    assert_eq!(db::purge_soft_deleted_messages(&pool, 30).await.unwrap(), 2);

    let remaining: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM messages WHERE channel_id = $1 ORDER BY seq")
            .bind(fx.channel)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(remaining, vec![recent_deleted, live_msg]);

    let event_rows: Vec<(i64, serde_json::Value)> = sqlx::query_as(
        "SELECT seq, payload FROM channel_events WHERE channel_id = $1 ORDER BY seq",
    )
    .bind(fx.channel)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(event_rows.len(), 4);
    assert_eq!(event_rows[0].0, 1);
    assert!(
        event_rows[0].1.get("body").is_none(),
        "purged root channel_events row must scrub payload.body"
    );
    assert_eq!(event_rows[0].1.get("purged"), Some(&json!(true)));
    assert_eq!(event_rows[1].0, 2);
    assert!(
        event_rows[1].1.get("body").is_none(),
        "cascaded reply channel_events row must also scrub payload.body"
    );
    assert_eq!(event_rows[1].1.get("purged"), Some(&json!(true)));
    assert!(event_rows[2].1.get("body").is_some());
    assert!(event_rows[3].1.get("body").is_some());
}

#[tokio::test]
async fn apns_push_registration_enqueue_delivery_and_invalid_token_cleanup() {
    use crate::auth::issue_token;
    use axum::{Json, Router, extract::State, http::StatusCode, routing::post};
    use base64::Engine as _;
    use ring::rand::SystemRandom;
    use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair};
    use std::sync::{Arc, Mutex};
    use tokio::net::TcpListener;

    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let secret = "integration-test-jwt-secret-32chars!!";
    let (hub, _) = tokio::sync::broadcast::channel(32);
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret.to_owned(),
        hub,
        Arc::new(LocalStorage::new(dir.path().to_path_buf())),
        "https://app.oarchat.test".to_owned(),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let mut snap = (**state.runtime.load()).clone();
    snap.push.apns_enabled = true;
    snap.push.apns_env = "auto".to_string();
    snap.push.apns_bundle_id = "com.oarchat.app".to_string();
    {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let b64 = base64::engine::general_purpose::STANDARD.encode(pkcs8.as_ref());
        let pem = format!("-----BEGIN PRIVATE KEY-----\n{b64}\n-----END PRIVATE KEY-----");
        snap.apns_client = Some(Arc::new(
            crate::push::ApnsClient::new(
                crate::push::ApnsEnvMode::Auto,
                String::new(),
                "TEAMID0001".to_string(),
                "KEY1234567".to_string(),
                &pem,
            )
            .unwrap(),
        ));
    }
    state.runtime.store(Arc::new(snap));

    let app = crate::api::router(state.clone());
    let api_server = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    let user2_token = issue_token(secret, fx.user2, 0).unwrap();
    let http = reqwest::Client::new();
    let ok_device_token = "a".repeat(64);
    let gone_device_token = "b".repeat(64);

    // 1. Register two iOS devices for user2 via HTTP API.
    for tok in [&ok_device_token, &gone_device_token] {
        let resp = http
            .put(format!("http://{addr}/v1/me/push_devices"))
            .bearer_auth(&user2_token)
            .json(&json!({
                "platform": "ios",
                "provider": "apns",
                "token": tok,
                "environment": "sandbox",
                "bundle_id": "com.oarchat.app",
                "locale": "zh",
                "timezone_offset_minutes": 480,
                "device_name": "Test iPhone",
                "app_version": "1.0.0",
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
    }

    // 2. Plain channel message (no @mention) must NOT enqueue push under default mentions-only policy.
    let (plain_msg, created) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "hello everyone" }),
        None,
    )
    .await
    .unwrap();
    assert!(created);
    assert_eq!(
        crate::push::enqueue_message_pushes(&state, &plain_msg)
            .await
            .unwrap(),
        0
    );

    // 3. Message mentioning user2 MUST enqueue pushes for both devices with badge >= 1.
    let mut mention_body = json!({ "text": "@Bob 请确认一下" });
    crate::models::attach_mention_user_ids(&mut mention_body, &[fx.user2]);
    let (mention_msg, created) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        mention_body,
        None,
    )
    .await
    .unwrap();
    assert!(created);
    assert_eq!(
        crate::push::enqueue_message_pushes(&state, &mention_msg)
            .await
            .unwrap(),
        2
    );

    // 4. Start mock APNs endpoint: token `a*64` -> 200 OK, token `b*64` -> 410 Unregistered.
    let delivered_payloads: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
    let apns_app = Router::new()
        .route(
            &format!("/3/device/{ok_device_token}"),
            post(
                |State(log): State<Arc<Mutex<Vec<serde_json::Value>>>>,
                 Json(payload): Json<serde_json::Value>| async move {
                    log.lock().unwrap().push(payload);
                    (StatusCode::OK, Json(json!({})))
                },
            ),
        )
        .route(
            &format!("/3/device/{gone_device_token}"),
            post(|| async { (StatusCode::GONE, Json(json!({ "reason": "Unregistered" }))) }),
        )
        .with_state(delivered_payloads.clone());
    let apns_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let apns_addr = apns_listener.local_addr().unwrap();
    let apns_server = tokio::spawn(async move {
        let _ = axum::serve(apns_listener, apns_app).await;
    });

    let rng = SystemRandom::new();
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
    let b64 = base64::engine::general_purpose::STANDARD.encode(pkcs8.as_ref());
    let pem = format!("-----BEGIN PRIVATE KEY-----\n{b64}\n-----END PRIVATE KEY-----");
    let apns_client = crate::push::ApnsClient::with_endpoint(
        format!("http://{apns_addr}"),
        crate::push::ApnsEnvMode::Auto,
        "com.oarchat.app".to_string(),
        "TEAMID0001".to_string(),
        "KEY1234567".to_string(),
        &pem,
    )
    .unwrap();

    let snap = state.runtime.load();
    let valid_kids = crate::auth::valid_jwt_kids(&snap);
    let processed = crate::push::process_push_outbox_batch(&pool, &apns_client, &state.runtime)
        .await
        .unwrap();
    assert_eq!(processed, 2);

    // Valid token received alert payload with channel_id & badge == 2
    // (plain_msg + mention_msg in unmuted channel); 410 token was auto-pruned!
    let payloads = delivered_payloads.lock().unwrap().clone();
    assert_eq!(payloads.len(), 1);
    assert_eq!(payloads[0]["aps"]["badge"], 2);
    assert_eq!(payloads[0]["channel_id"], fx.channel.to_string());
    assert!(
        payloads[0]["aps"]["alert"]["title"]
            .as_str()
            .unwrap()
            .contains("提到了你")
    );
    let remaining_devices = crate::push::list_user_apns_devices(&pool, fx.user2, &valid_kids)
        .await
        .unwrap();
    assert_eq!(remaining_devices.len(), 1);
    assert_eq!(remaining_devices[0].token, ok_device_token);

    // 4b. Channel set to `all` pushes plain messages WITH a non-zero APNs badge,
    // and channel set to `mentions` counts only unread mentions in the badge.
    db::set_channel_notification_level(&pool, fx.channel, fx.user2, "all")
        .await
        .unwrap();
    let (all_plain_msg, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "plain message under all-messages channel" }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        crate::push::enqueue_message_pushes(&state, &all_plain_msg)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        crate::push::process_push_outbox_batch(&pool, &apns_client, &state.runtime)
            .await
            .unwrap(),
        1
    );
    {
        let payloads = delivered_payloads.lock().unwrap();
        assert_eq!(payloads.len(), 2);
        assert_eq!(payloads[1]["aps"]["badge"], 3);
    }

    db::set_channel_notification_level(&pool, fx.channel, fx.user2, "mentions")
        .await
        .unwrap();
    let mut mentions_only_body = json!({ "text": "@Bob mentions-only badge check" });
    crate::models::attach_mention_user_ids(&mut mentions_only_body, &[fx.user2]);
    let (mentions_only_msg, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        mentions_only_body,
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        crate::push::enqueue_message_pushes(&state, &mentions_only_msg)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        crate::push::process_push_outbox_batch(&pool, &apns_client, &state.runtime)
            .await
            .unwrap(),
        1
    );
    {
        let payloads = delivered_payloads.lock().unwrap();
        assert_eq!(payloads.len(), 3);
        // Only the 2 unread @mentions count when the channel is explicitly `mentions`.
        assert_eq!(payloads[2]["aps"]["badge"], 2);
    }

    // 5. Muted channel suppresses even @mentions.
    db::set_channel_notification_level(&pool, fx.channel, fx.user2, "none")
        .await
        .unwrap();
    let mut muted_body = json!({ "text": "@Bob muted check" });
    crate::models::attach_mention_user_ids(&mut muted_body, &[fx.user2]);
    let (muted_msg, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        muted_body,
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        crate::push::enqueue_message_pushes(&state, &muted_msg)
            .await
            .unwrap(),
        0
    );

    // 6. Unregister device via HTTP API (logout flow).
    let unreg = http
        .post(format!("http://{addr}/v1/me/push_devices/unregister"))
        .bearer_auth(&user2_token)
        .json(&json!({
            "provider": "apns",
            "token": ok_device_token,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(unreg.status(), 200);
    assert!(
        crate::push::list_user_apns_devices(&pool, fx.user2, &valid_kids)
            .await
            .unwrap()
            .is_empty()
    );

    api_server.abort();
    apns_server.abort();
}

#[tokio::test]
async fn apns_push_hardening_durability_revocation_logout_and_mismatch_safety() {
    use crate::auth::issue_token;
    use axum::{Json, Router, extract::State, http::StatusCode, routing::post};
    use base64::Engine as _;
    use ring::rand::SystemRandom;
    use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair};
    use std::sync::{Arc, Mutex};
    use tokio::net::TcpListener;

    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let secret = "test-push-hardening-secret-32-bytes";

    let dir = tempfile::tempdir().unwrap();
    let (hub, _) = tokio::sync::broadcast::channel(32);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret.to_owned(),
        hub,
        Arc::new(LocalStorage::new(dir.path().to_path_buf())),
        "https://app.oarchat.test".to_owned(),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let mut snap = (**state.runtime.load()).clone();
    snap.push.apns_enabled = true;
    snap.push.apns_env = "auto".to_string();
    snap.push.apns_bundle_id = "com.oarchat.app".to_string();
    {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let b64 = base64::engine::general_purpose::STANDARD.encode(pkcs8.as_ref());
        let pem = format!("-----BEGIN PRIVATE KEY-----\n{b64}\n-----END PRIVATE KEY-----");
        snap.apns_client = Some(Arc::new(
            crate::push::ApnsClient::new(
                crate::push::ApnsEnvMode::Auto,
                String::new(),
                "TEAMID0001".to_string(),
                "KEY1234567".to_string(),
                &pem,
            )
            .unwrap(),
        ));
    }
    state.runtime.store(Arc::new(snap));

    let app = crate::api::router(state.clone());
    let api_server = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    let delivered: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let bad_token = "e".repeat(64);
    let good_token = "f".repeat(64);
    let apns_app = Router::new()
        .route(
            &format!("/3/device/{good_token}"),
            post(
                |State(log): State<Arc<Mutex<Vec<String>>>>,
                 Json(payload): Json<serde_json::Value>| async move {
                    log.lock().unwrap().push(payload.to_string());
                    (StatusCode::OK, Json(json!({})))
                },
            ),
        )
        .route(
            &format!("/3/device/{bad_token}"),
            post(|| async {
                (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "reason": "BadDeviceToken" })),
                )
            }),
        )
        .with_state(delivered.clone());
    let apns_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let apns_addr = apns_listener.local_addr().unwrap();
    let apns_server = tokio::spawn(async move {
        let _ = axum::serve(apns_listener, apns_app).await;
    });

    let rng = SystemRandom::new();
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
    let b64 = base64::engine::general_purpose::STANDARD.encode(pkcs8.as_ref());
    let pem = format!("-----BEGIN PRIVATE KEY-----\n{b64}\n-----END PRIVATE KEY-----");
    let auto_client = crate::push::ApnsClient::with_endpoint(
        format!("http://{apns_addr}"),
        crate::push::ApnsEnvMode::Auto,
        "com.oarchat.app".to_string(),
        "TEAMID0001".to_string(),
        "KEY1234567".to_string(),
        &pem,
    )
    .unwrap();
    let forced_prod_client = crate::push::ApnsClient::with_endpoint(
        format!("http://{apns_addr}"),
        crate::push::ApnsEnvMode::Production,
        "com.oarchat.app".to_string(),
        "TEAMID0001".to_string(),
        "KEY1234567".to_string(),
        &pem,
    )
    .unwrap();

    let http = reqwest::Client::new();
    let user2_token = issue_token(secret, fx.user2, 0).unwrap();

    // Register sandbox device bound to user2_token session.
    let reg = http
        .put(format!("http://{addr}/v1/me/push_devices"))
        .bearer_auth(&user2_token)
        .json(&json!({
            "platform": "ios",
            "provider": "apns",
            "token": bad_token,
            "environment": "sandbox",
            "bundle_id": "com.oarchat.app",
            "locale": "zh",
            "timezone_offset_minutes": 480,
            "device_name": "Sandbox iPhone",
            "app_version": "1.0.0",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(reg.status(), 200);

    // 1. Durable intent: create_message writes push_message_intents inside the
    // message transaction; worker expands it via process_push_intents_batch.
    let mut mention_body = json!({ "text": "@Bob durable intent check" });
    crate::models::attach_mention_user_ids(&mut mention_body, &[fx.user2]);
    let (msg1, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        mention_body,
        None,
    )
    .await
    .unwrap();
    let snap_now = state.runtime.load();
    let valid_kids = crate::auth::valid_jwt_kids(&snap_now);
    let (intents_done, enqueued) = crate::push::process_push_intents_batch(&pool, &state.runtime)
        .await
        .unwrap();
    assert!(intents_done >= 1);
    assert_eq!(enqueued, 1);

    // 2. Mismatched Production client getting BadDeviceToken for a Sandbox device
    // must NOT delete the stored device registration.
    let processed =
        crate::push::process_push_outbox_batch(&pool, &forced_prod_client, &state.runtime)
            .await
            .unwrap();
    assert_eq!(processed, 1);
    assert_eq!(
        crate::push::list_user_apns_devices(&pool, fx.user2, &valid_kids)
            .await
            .unwrap()
            .len(),
        1
    );

    // 3. Re-register with good_token, enqueue a push, then delete the message
    // BEFORE delivery: delivery must suppress sending message body to APNs.
    let reg_good = http
        .put(format!("http://{addr}/v1/me/push_devices"))
        .bearer_auth(&user2_token)
        .json(&json!({
            "platform": "ios",
            "provider": "apns",
            "token": good_token,
            "environment": "sandbox",
            "bundle_id": "com.oarchat.app",
            "locale": "zh",
            "timezone_offset_minutes": 480,
            "device_name": "Good iPhone",
            "app_version": "1.0.0",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(reg_good.status(), 200);

    // Remove bad_token so only good_token receives future jobs.
    let _ = http
        .post(format!("http://{addr}/v1/me/push_devices/unregister"))
        .bearer_auth(&user2_token)
        .json(&json!({ "provider": "apns", "token": bad_token }))
        .send()
        .await
        .unwrap();

    let mut deleted_body = json!({ "text": "@Bob secret deleted body" });
    crate::models::attach_mention_user_ids(&mut deleted_body, &[fx.user2]);
    let (msg_del, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        deleted_body,
        None,
    )
    .await
    .unwrap();
    let (_, enq_del) = crate::push::process_push_intents_batch(&pool, &state.runtime)
        .await
        .unwrap();
    assert_eq!(enq_del, 1);
    sqlx::query("UPDATE messages SET deleted_at = now() WHERE id = $1")
        .bind(msg_del.id)
        .execute(&pool)
        .await
        .unwrap();
    let _ = crate::push::process_push_outbox_batch(&pool, &auto_client, &state.runtime)
        .await
        .unwrap();
    assert!(
        delivered.lock().unwrap().is_empty(),
        "deleted message body leaked to APNs"
    );

    // 4. Global user deactivation suppresses both queued delivery AND new enqueue.
    let mut deact_body = json!({ "text": "@Bob confidential after deactivate" });
    crate::models::attach_mention_user_ids(&mut deact_body, &[fx.user2]);
    let (_msg_deact, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        deact_body,
        None,
    )
    .await
    .unwrap();
    let (_, enq_deact) = crate::push::process_push_intents_batch(&pool, &state.runtime)
        .await
        .unwrap();
    assert_eq!(enq_deact, 1);
    sqlx::query("UPDATE users SET deactivated_at = now() WHERE id = $1")
        .bind(fx.user2)
        .execute(&pool)
        .await
        .unwrap();
    let _ = crate::push::process_push_outbox_batch(&pool, &auto_client, &state.runtime)
        .await
        .unwrap();
    assert!(
        delivered.lock().unwrap().is_empty(),
        "globally deactivated user still received APNs push"
    );

    // Re-activate user2 and re-register device under a fresh session, then verify
    // POST /v1/auth/logout removes the bound device even without calling /unregister.
    sqlx::query("UPDATE users SET deactivated_at = NULL WHERE id = $1")
        .bind(fx.user2)
        .execute(&pool)
        .await
        .unwrap();
    let reg_again = http
        .put(format!("http://{addr}/v1/me/push_devices"))
        .bearer_auth(&user2_token)
        .json(&json!({
            "platform": "ios",
            "provider": "apns",
            "token": good_token,
            "environment": "sandbox",
            "bundle_id": "com.oarchat.app",
            "locale": "zh",
            "timezone_offset_minutes": 480,
            "device_name": "Good iPhone",
            "app_version": "1.0.0",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(reg_again.status(), 200);
    assert_eq!(
        crate::push::list_user_apns_devices(&pool, fx.user2, &valid_kids)
            .await
            .unwrap()
            .len(),
        1
    );

    let logout_resp = http
        .post(format!("http://{addr}/v1/auth/logout"))
        .bearer_auth(&user2_token)
        .send()
        .await
        .unwrap();
    assert_eq!(logout_resp.status(), 200);
    assert!(
        crate::push::list_user_apns_devices(&pool, fx.user2, &valid_kids)
            .await
            .unwrap()
            .is_empty(),
        "logout must remove push devices bound to the revoked session"
    );
    let _ = msg1;

    api_server.abort();
    apns_server.abort();
}

#[tokio::test]
async fn apns_push_round2_live_prefs_redaction_jwt_retire_stale_age_and_session_unregister() {
    use crate::auth::issue_token;
    use axum::{Json, Router, extract::State, http::StatusCode, routing::post};
    use base64::Engine as _;
    use ring::rand::SystemRandom;
    use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair};
    use std::sync::{Arc, Mutex};
    use tokio::net::TcpListener;

    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let secret = "test-push-round2-secret-32-bytes!";

    let dir = tempfile::tempdir().unwrap();
    let (hub, _) = tokio::sync::broadcast::channel(32);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret.to_owned(),
        hub,
        Arc::new(LocalStorage::new(dir.path().to_path_buf())),
        "https://app.oarchat.test".to_owned(),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let mut snap = (**state.runtime.load()).clone();
    snap.push.apns_enabled = true;
    snap.push.apns_env = "auto".to_string();
    snap.push.apns_bundle_id = "com.oarchat.app".to_string();
    snap.push.privacy_redact_lockscreen = false;
    {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let b64 = base64::engine::general_purpose::STANDARD.encode(pkcs8.as_ref());
        let pem = format!("-----BEGIN PRIVATE KEY-----\n{b64}\n-----END PRIVATE KEY-----");
        snap.apns_client = Some(Arc::new(
            crate::push::ApnsClient::new(
                crate::push::ApnsEnvMode::Auto,
                String::new(),
                "TEAMID0001".to_string(),
                "KEY1234567".to_string(),
                &pem,
            )
            .unwrap(),
        ));
    }
    state.runtime.store(Arc::new(snap));

    let app = crate::api::router(state.clone());
    let api_server = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    let delivered: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
    let token_hex = "9".repeat(64);
    let apns_app = Router::new()
        .route(
            &format!("/3/device/{token_hex}"),
            post(
                |State(log): State<Arc<Mutex<Vec<serde_json::Value>>>>,
                 Json(payload): Json<serde_json::Value>| async move {
                    log.lock().unwrap().push(payload);
                    (StatusCode::OK, Json(json!({})))
                },
            ),
        )
        .with_state(delivered.clone());
    let apns_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let apns_addr = apns_listener.local_addr().unwrap();
    let apns_server = tokio::spawn(async move {
        let _ = axum::serve(apns_listener, apns_app).await;
    });

    let rng = SystemRandom::new();
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
    let b64 = base64::engine::general_purpose::STANDARD.encode(pkcs8.as_ref());
    let pem = format!("-----BEGIN PRIVATE KEY-----\n{b64}\n-----END PRIVATE KEY-----");
    let apns_client = crate::push::ApnsClient::with_endpoint(
        format!("http://{apns_addr}"),
        crate::push::ApnsEnvMode::Auto,
        "com.oarchat.app".to_string(),
        "TEAMID0001".to_string(),
        "KEY1234567".to_string(),
        &pem,
    )
    .unwrap();

    let http = reqwest::Client::new();
    let session_a_token = issue_token(secret, fx.user2, 0).unwrap();

    // Register push device under Session A.
    let reg_a = http
        .put(format!("http://{addr}/v1/me/push_devices"))
        .bearer_auth(&session_a_token)
        .json(&json!({
            "platform": "ios",
            "provider": "apns",
            "token": token_hex,
            "environment": "sandbox",
            "bundle_id": "com.oarchat.app",
            "locale": "zh",
            "timezone_offset_minutes": 480,
            "device_name": "Round2 iPhone",
            "app_version": "1.0.0",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(reg_a.status(), 200);

    // 1a. Turning off global notifications_enabled AFTER enqueue MUST suppress queued job.
    let mut body_pref_off = json!({ "text": "@Bob secret when prefs off" });
    crate::models::attach_mention_user_ids(&mut body_pref_off, &[fx.user2]);
    let (_msg_off, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        body_pref_off,
        None,
    )
    .await
    .unwrap();
    let (_, enq_off) = crate::push::process_push_intents_batch(&pool, &state.runtime)
        .await
        .unwrap();
    assert_eq!(enq_off, 1);

    // Verify push_outbox does NOT persist plaintext message body at enqueue time.
    let stored_payload: serde_json::Value = sqlx::query_scalar(
        "SELECT payload FROM push_outbox WHERE user_id = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(fx.user2)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        !stored_payload.to_string().contains("secret when prefs off"),
        "push_outbox must not cache raw message plaintext before delivery"
    );

    sqlx::query(
        "INSERT INTO user_preferences (user_id, data)
         VALUES ($1, $2)
         ON CONFLICT (user_id) DO UPDATE SET data = EXCLUDED.data",
    )
    .bind(fx.user2)
    .bind(json!({ "notifications_enabled": false }))
    .execute(&pool)
    .await
    .unwrap();

    let _ = crate::push::process_push_outbox_batch(&pool, &apns_client, &state.runtime)
        .await
        .unwrap();
    assert!(
        delivered.lock().unwrap().is_empty(),
        "turning off notifications_enabled must suppress already-queued pushes"
    );

    // 1b. Re-enable notifications, enqueue while privacy_redact_lockscreen = false,
    // then enable privacy_redact_lockscreen = true BEFORE delivery -> delivered body MUST be redacted!
    sqlx::query("UPDATE user_preferences SET data = $2 WHERE user_id = $1")
        .bind(fx.user2)
        .bind(json!({ "notifications_enabled": true }))
        .execute(&pool)
        .await
        .unwrap();

    let mut body_redact = json!({ "text": "@Bob top secret salary 999999" });
    crate::models::attach_mention_user_ids(&mut body_redact, &[fx.user2]);
    let (_msg_redact, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        body_redact,
        None,
    )
    .await
    .unwrap();
    let (_, enq_redact) = crate::push::process_push_intents_batch(&pool, &state.runtime)
        .await
        .unwrap();
    assert_eq!(enq_redact, 1);

    let mut redacted_snap = (**state.runtime.load()).clone();
    redacted_snap.push.privacy_redact_lockscreen = true;
    state.runtime.store(Arc::new(redacted_snap));

    let _ = crate::push::process_push_outbox_batch(&pool, &apns_client, &state.runtime)
        .await
        .unwrap();
    {
        let payloads = delivered.lock().unwrap();
        assert_eq!(payloads.len(), 1);
        let delivered_body = payloads[0]["aps"]["alert"]["body"].as_str().unwrap_or("");
        assert_eq!(delivered_body, "你有一条新消息");
        assert!(!payloads[0].to_string().contains("salary 999999"));
    }
    delivered.lock().unwrap().clear();

    // 4. Stale >24h intent MUST NOT be expanded as a fresh push, and an existing
    // outbox job referencing a >24h old message MUST expire before delivery.
    let mut old_intent_body = json!({ "text": "@Bob 48h old intent" });
    crate::models::attach_mention_user_ids(&mut old_intent_body, &[fx.user2]);
    let (msg_old_intent, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        old_intent_body,
        None,
    )
    .await
    .unwrap();
    sqlx::query("UPDATE messages SET created_at = now() - interval '48 hours' WHERE id = $1")
        .bind(msg_old_intent.id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE push_message_intents SET created_at = now() - interval '48 hours' WHERE message_id = $1",
    )
    .bind(msg_old_intent.id)
    .execute(&pool)
    .await
    .unwrap();
    let (_, enq_old) = crate::push::process_push_intents_batch(&pool, &state.runtime)
        .await
        .unwrap();
    assert_eq!(
        enq_old, 0,
        "messages older than 24h must not expand into fresh push_outbox jobs"
    );

    // Also verify an already-enqueued outbox row whose message is >24h old is dropped.
    let mut old_outbox_body = json!({ "text": "@Bob aged outbox job" });
    crate::models::attach_mention_user_ids(&mut old_outbox_body, &[fx.user2]);
    let (msg_old_outbox, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        old_outbox_body,
        None,
    )
    .await
    .unwrap();
    let (_, enq_outbox) = crate::push::process_push_intents_batch(&pool, &state.runtime)
        .await
        .unwrap();
    assert_eq!(enq_outbox, 1);
    sqlx::query("UPDATE messages SET created_at = now() - interval '48 hours' WHERE id = $1")
        .bind(msg_old_outbox.id)
        .execute(&pool)
        .await
        .unwrap();
    let _ = crate::push::process_push_outbox_batch(&pool, &apns_client, &state.runtime)
        .await
        .unwrap();
    assert!(
        delivered.lock().unwrap().is_empty(),
        "outbox job referencing a >24h old message must expire before APNs delivery"
    );

    // 6. Session-scoped explicit unregister: Session B re-registers the same device
    // token; a delayed unregister request from Session A MUST NOT delete Session B's binding.
    let session_b_token = issue_token(secret, fx.user2, 0).unwrap();
    let reg_b = http
        .put(format!("http://{addr}/v1/me/push_devices"))
        .bearer_auth(&session_b_token)
        .json(&json!({
            "platform": "ios",
            "provider": "apns",
            "token": token_hex,
            "environment": "sandbox",
            "bundle_id": "com.oarchat.app",
            "locale": "zh",
            "timezone_offset_minutes": 480,
            "device_name": "Round2 iPhone",
            "app_version": "1.0.0",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(reg_b.status(), 200);

    let delayed_unreg_a = http
        .post(format!("http://{addr}/v1/me/push_devices/unregister"))
        .bearer_auth(&session_a_token)
        .json(&json!({
            "provider": "apns",
            "token": token_hex,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(delayed_unreg_a.status(), 200);
    let unreg_a_json: serde_json::Value = delayed_unreg_a.json().await.unwrap();
    assert_eq!(unreg_a_json["removed"], false);

    let kids_before_retire = crate::auth::valid_jwt_kids(&state.runtime.load());
    assert_eq!(
        crate::push::list_user_apns_devices(&pool, fx.user2, &kids_before_retire)
            .await
            .unwrap()
            .len(),
        1,
        "stale Session A unregister must leave Session B's device binding intact"
    );

    // 2. Retiring the JWT signing key MUST stop queued pushes AND prune the device.
    let mut retire_body = json!({ "text": "@Bob after jwt key retired" });
    crate::models::attach_mention_user_ids(&mut retire_body, &[fx.user2]);
    let (_msg_retire, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        retire_body,
        None,
    )
    .await
    .unwrap();
    let (_, enq_retire) = crate::push::process_push_intents_batch(&pool, &state.runtime)
        .await
        .unwrap();
    assert_eq!(enq_retire, 1);

    // Rotate active JWT key and retire the previous key (so old session_b_token gets 401).
    let mut retired_snap = (**state.runtime.load()).clone();
    retired_snap.active_jwt_secret = "brand-new-rotated-jwt-secret-32-bytes!".to_string();
    retired_snap.previous_jwt_secret = None;
    retired_snap.auth.active_jwt_kid = "kid_rotated_new".to_string();
    retired_snap.auth.prev_jwt_kid = None;
    retired_snap.auth.prev_jwt_expires_at = None;
    state.runtime.store(Arc::new(retired_snap));

    let me_after_retire = http
        .get(format!("http://{addr}/v1/me"))
        .bearer_auth(&session_b_token)
        .send()
        .await
        .unwrap();
    assert_eq!(me_after_retire.status(), 401);

    let _ = crate::push::process_push_outbox_batch(&pool, &apns_client, &state.runtime)
        .await
        .unwrap();
    assert!(
        delivered.lock().unwrap().is_empty(),
        "device bound to a retired JWT signing key must not receive pushes"
    );
    let remaining_rows: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM push_devices WHERE user_id = $1")
            .bind(fx.user2)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        remaining_rows, 0,
        "delivery check must prune push_devices signed by a retired JWT key"
    );

    api_server.abort();
    apns_server.abort();
}

#[tokio::test]
async fn apns_push_round3_mid_batch_redaction_and_delayed_registration_coordination() {
    use crate::auth::{issue_token, require_session, token_sha256};
    use axum::{
        Json, Router,
        extract::State,
        http::{HeaderMap, HeaderValue, StatusCode, header::AUTHORIZATION},
        routing::post,
    };
    use base64::Engine as _;
    use ring::rand::SystemRandom;
    use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair};
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio::net::TcpListener;
    use tokio::sync::Notify;

    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let secret = "test-push-round3-secret-32-bytes!";

    let dir = tempfile::tempdir().unwrap();
    let (hub, _) = tokio::sync::broadcast::channel(32);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret.to_owned(),
        hub,
        Arc::new(LocalStorage::new(dir.path().to_path_buf())),
        "https://app.oarchat.test".to_owned(),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let mut snap = (**state.runtime.load()).clone();
    snap.push.apns_enabled = true;
    snap.push.apns_env = "auto".to_string();
    snap.push.apns_bundle_id = "com.oarchat.app".to_string();
    snap.push.privacy_redact_lockscreen = false;
    {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let b64 = base64::engine::general_purpose::STANDARD.encode(pkcs8.as_ref());
        let pem = format!("-----BEGIN PRIVATE KEY-----\n{b64}\n-----END PRIVATE KEY-----");
        snap.apns_client = Some(Arc::new(
            crate::push::ApnsClient::new(
                crate::push::ApnsEnvMode::Auto,
                String::new(),
                "TEAMID0001".to_string(),
                "KEY1234567".to_string(),
                &pem,
            )
            .unwrap(),
        ));
    }
    state.runtime.store(Arc::new(snap));

    let app = crate::api::router(state.clone());
    let api_server = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    #[derive(Clone)]
    struct MockApnsGate {
        payloads: Arc<Mutex<Vec<serde_json::Value>>>,
        count: Arc<AtomicUsize>,
        first_in_flight: Arc<Notify>,
        release_first: Arc<Notify>,
    }

    let gate = MockApnsGate {
        payloads: Arc::new(Mutex::new(Vec::new())),
        count: Arc::new(AtomicUsize::new(0)),
        first_in_flight: Arc::new(Notify::new()),
        release_first: Arc::new(Notify::new()),
    };

    let token_hex = "7".repeat(64);
    let apns_app = Router::new()
        .route(
            &format!("/3/device/{token_hex}"),
            post(
                |State(g): State<MockApnsGate>, Json(payload): Json<serde_json::Value>| async move {
                    let seq = g.count.fetch_add(1, Ordering::SeqCst);
                    if seq == 0 {
                        g.first_in_flight.notify_one();
                        g.release_first.notified().await;
                    }
                    g.payloads.lock().unwrap().push(payload);
                    (StatusCode::OK, Json(json!({})))
                },
            ),
        )
        .with_state(gate.clone());
    let apns_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let apns_addr = apns_listener.local_addr().unwrap();
    let apns_server = tokio::spawn(async move {
        let _ = axum::serve(apns_listener, apns_app).await;
    });

    let rng = SystemRandom::new();
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
    let b64 = base64::engine::general_purpose::STANDARD.encode(pkcs8.as_ref());
    let pem = format!("-----BEGIN PRIVATE KEY-----\n{b64}\n-----END PRIVATE KEY-----");
    let apns_client = Arc::new(
        crate::push::ApnsClient::with_endpoint(
            format!("http://{apns_addr}"),
            crate::push::ApnsEnvMode::Auto,
            "com.oarchat.app".to_string(),
            "TEAMID0001".to_string(),
            "KEY1234567".to_string(),
            &pem,
        )
        .unwrap(),
    );

    let http = reqwest::Client::new();
    let session_a_token = issue_token(secret, fx.user2, 0).unwrap();

    // Authenticate Session A BEFORE logout to simulate a request that already
    // passed auth middleware and was delayed before writing to push_devices.
    let mut headers_a = HeaderMap::new();
    headers_a.insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {session_a_token}")).unwrap(),
    );
    let pre_authed_session_a = require_session(&headers_a, &state).await.unwrap();

    // Register Session A normally, then log out Session A and bind Session B.
    let reg_req = crate::models::RegisterPushDeviceRequest {
        platform: "ios".to_string(),
        provider: "apns".to_string(),
        token: token_hex.clone(),
        environment: "sandbox".to_string(),
        bundle_id: "com.oarchat.app".to_string(),
        locale: "zh".to_string(),
        timezone_offset_minutes: 480,
        device_name: "Round3 iPhone".to_string(),
        app_version: "1.0.0".to_string(),
        refresh_token: None,
        endpoint: None,
        p256dh: None,
        auth_secret: None,
    };
    crate::push::register_device(&pool, &state.runtime, &pre_authed_session_a, &reg_req)
        .await
        .unwrap();

    let logout_resp = http
        .post(format!("http://{addr}/v1/auth/logout"))
        .bearer_auth(&session_a_token)
        .send()
        .await
        .unwrap();
    assert_eq!(logout_resp.status(), 200);

    let session_b_token = issue_token(secret, fx.user2, 0).unwrap();
    let mut headers_b = HeaderMap::new();
    headers_b.insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {session_b_token}")).unwrap(),
    );
    let session_b = require_session(&headers_b, &state).await.unwrap();
    crate::push::register_device(&pool, &state.runtime, &session_b, &reg_req)
        .await
        .unwrap();

    // 3a. Delayed register_device from pre-authenticated Session A MUST fail with
    // Unauthorized and MUST NOT overwrite Session B's live device binding.
    let delayed_revoked =
        crate::push::register_device(&pool, &state.runtime, &pre_authed_session_a, &reg_req).await;
    assert!(
        matches!(delayed_revoked, Err(crate::error::ApiError::Unauthorized)),
        "delayed registration for a revoked session must fail with Unauthorized"
    );

    // 3b. Delayed register_device from an unrevoked strictly older session MUST
    // NOT overwrite Session B's newer binding either.
    let mut older_unrevoked_session = session_b.clone();
    older_unrevoked_session.token_hash = token_sha256("older-unrevoked-session-token");
    older_unrevoked_session.issued_at = session_b.issued_at - chrono::Duration::seconds(15);
    let delayed_older =
        crate::push::register_device(&pool, &state.runtime, &older_unrevoked_session, &reg_req)
            .await;
    assert!(
        matches!(delayed_older, Err(crate::error::ApiError::Conflict { .. })),
        "delayed registration from an older session must not overwrite a newer session's binding"
    );

    let bound_hash: String = sqlx::query_scalar(
        "SELECT session_token_hash FROM push_devices WHERE provider = 'apns' AND token = $1",
    )
    .bind(&token_hex)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        bound_hash,
        token_sha256(&session_b_token),
        "Session B must remain bound to the device"
    );

    // 1. Mid-batch live config reload: enqueue 2 messages while redaction is OFF,
    // block job 1 inside APNs, turn privacy_redact_lockscreen = true mid-batch,
    // release job 1 -> job 2 inside the SAME batch MUST deliver redacted body!
    let mut first_body = json!({ "text": "@Bob first plaintext body" });
    crate::models::attach_mention_user_ids(&mut first_body, &[fx.user2]);
    let (_msg1, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        first_body,
        None,
    )
    .await
    .unwrap();

    let mut second_body = json!({ "text": "@Bob second secret body 777888" });
    crate::models::attach_mention_user_ids(&mut second_body, &[fx.user2]);
    let (_msg2, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        second_body,
        None,
    )
    .await
    .unwrap();

    let (_, enqueued) = crate::push::process_push_intents_batch(&pool, &state.runtime)
        .await
        .unwrap();
    assert_eq!(enqueued, 2);

    let batch_pool = pool.clone();
    let batch_client = apns_client.clone();
    let batch_runtime = state.runtime.clone();
    let batch_task = tokio::spawn(async move {
        crate::push::process_push_outbox_batch(&batch_pool, &batch_client, &batch_runtime).await
    });

    // Wait until job 1 is mid-flight inside the mock APNs server.
    gate.first_in_flight.notified().await;

    // Enable lockscreen redaction WHILE the batch is in progress.
    let mut updated_snap = (**state.runtime.load()).clone();
    updated_snap.push.privacy_redact_lockscreen = true;
    state.runtime.store(Arc::new(updated_snap));

    // Unblock job 1 so the same batch proceeds directly to job 2.
    gate.release_first.notify_one();

    let processed = batch_task.await.unwrap().unwrap();
    assert_eq!(processed, 2);

    let payloads = gate.payloads.lock().unwrap().clone();
    assert_eq!(payloads.len(), 2);
    assert!(
        payloads[0]["aps"]["alert"]["body"]
            .as_str()
            .unwrap_or("")
            .contains("first plaintext body"),
        "job 1 prepared before toggle should carry original body"
    );
    assert_eq!(
        payloads[1]["aps"]["alert"]["body"].as_str().unwrap_or(""),
        "你有一条新消息",
        "job 2 in the same batch must immediately pick up live privacy_redact_lockscreen = true"
    );
    assert!(
        !payloads[1].to_string().contains("777888"),
        "job 2 must not leak plaintext after mid-batch redaction toggle"
    );

    // Also verify releasing a claimed job (e.g., when APNs is disabled right
    // after claim_push_job) restores attempts, clears claim_lease, and makes
    // the job immediately re-claimable without a 2-minute lease delay.
    let mut release_body = json!({ "text": "@Bob release lease check" });
    crate::models::attach_mention_user_ids(&mut release_body, &[fx.user2]);
    let (msg3, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        release_body,
        None,
    )
    .await
    .unwrap();
    let (_, enq3) = crate::push::process_push_intents_batch(&pool, &state.runtime)
        .await
        .unwrap();
    assert_eq!(enq3, 1);

    let (job3_id, lease3): (Uuid, Uuid) = sqlx::query_as(
        "UPDATE push_outbox
         SET attempts = attempts + 1,
             claim_lease = gen_random_uuid(),
             next_attempt_at = now() + interval '2 minutes'
         WHERE message_id = $1
         RETURNING id, claim_lease",
    )
    .bind(msg3.id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let released = crate::push::release_claimed_push_job(&pool, job3_id, lease3)
        .await
        .unwrap();
    assert_eq!(released, 1);

    let (attempts_after, lease_after, ready_now): (i32, Option<Uuid>, bool) = sqlx::query_as(
        "SELECT attempts, claim_lease, (next_attempt_at <= now() + interval '1 second')
         FROM push_outbox
         WHERE id = $1",
    )
    .bind(job3_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(attempts_after, 0);
    assert!(lease_after.is_none());
    assert!(ready_now);

    let processed3 = crate::push::process_push_outbox_batch(&pool, &apns_client, &state.runtime)
        .await
        .unwrap();
    assert_eq!(processed3, 1);

    api_server.abort();
    apns_server.abort();
}

#[tokio::test]
async fn workspace_rename_enforces_rbac_validation_audit_and_realtime_sync() {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message as WsMsg;

    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let fx = setup(&pool, true).await;

    let admin_user = add_test_user(&pool).await;
    sqlx::query(
        "INSERT INTO memberships (workspace_id, user_id, role)
         VALUES ($1, $2, 'admin')",
    )
    .bind(fx.workspace)
    .bind(admin_user)
    .execute(&pool)
    .await
    .unwrap();

    let outsider = add_test_user(&pool).await;
    let deactivated_admin = add_test_user(&pool).await;
    sqlx::query(
        "INSERT INTO memberships (workspace_id, user_id, role, deactivated_at)
         VALUES ($1, $2, 'admin', now())",
    )
    .bind(fx.workspace)
    .bind(deactivated_admin)
    .execute(&pool)
    .await
    .unwrap();

    let dir = tempfile::tempdir().unwrap();
    let (hub, _) = tokio::sync::broadcast::channel(64);
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let secret = "integration-test-jwt-secret-32chars!!".to_string();
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret.clone(),
        hub,
        std::sync::Arc::new(LocalStorage::new(dir.path().to_path_buf())),
        "http://127.0.0.1:8091".to_string(),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let app = crate::api::router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });

    let token_owner = crate::auth::issue_token(&secret, fx.user1, 0).unwrap();
    let token_member = crate::auth::issue_token(&secret, fx.user2, 0).unwrap();
    let token_admin = crate::auth::issue_token(&secret, admin_user, 0).unwrap();
    let token_outsider = crate::auth::issue_token(&secret, outsider, 0).unwrap();
    let token_deactivated = crate::auth::issue_token(&secret, deactivated_admin, 0).unwrap();

    let (mut ws_member, _) = tokio_tungstenite::connect_async(ws_bearer_req(addr, &token_member))
        .await
        .unwrap();
    let _ = ws_member.next().await.unwrap().unwrap();

    let (mut ws_outsider, _) =
        tokio_tungstenite::connect_async(ws_bearer_req(addr, &token_outsider))
            .await
            .unwrap();
    let _ = ws_outsider.next().await.unwrap().unwrap();

    let http = reqwest::Client::new();
    let patch_url = format!("http://{addr}/v1/workspaces/{}", fx.workspace);

    // 1. Member, outsider, and deactivated admin are forbidden.
    for tok in [&token_member, &token_outsider, &token_deactivated] {
        let resp = http
            .patch(&patch_url)
            .bearer_auth(tok)
            .json(&json!({ "name": "Unauthorized Rename" }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 403);
    }

    // 2. Validation errors for owner: empty body, blank name, >60 chars, control chars.
    let empty_patch = http
        .patch(&patch_url)
        .bearer_auth(&token_owner)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(empty_patch.status(), 400);
    assert_eq!(
        empty_patch.json::<serde_json::Value>().await.unwrap()["code"],
        "workspace_update_empty"
    );

    let blank = http
        .patch(&patch_url)
        .bearer_auth(&token_owner)
        .json(&json!({ "name": "   \n\t " }))
        .send()
        .await
        .unwrap();
    assert_eq!(blank.status(), 400);
    assert_eq!(
        blank.json::<serde_json::Value>().await.unwrap()["code"],
        "workspace_name_empty"
    );

    let too_long = http
        .patch(&patch_url)
        .bearer_auth(&token_owner)
        .json(&json!({ "name": "x".repeat(61) }))
        .send()
        .await
        .unwrap();
    assert_eq!(too_long.status(), 400);
    assert_eq!(
        too_long.json::<serde_json::Value>().await.unwrap()["code"],
        "workspace_name_length"
    );

    let control_char = http
        .patch(&patch_url)
        .bearer_auth(&token_owner)
        .json(&json!({ "name": "Acme\u{0000}Labs" }))
        .send()
        .await
        .unwrap();
    assert_eq!(control_char.status(), 400);
    assert_eq!(
        control_char.json::<serde_json::Value>().await.unwrap()["code"],
        "workspace_name_invalid"
    );

    // 3. Owner rename normalizes whitespace, keeps slug immutable, logs audit, and pushes WS.
    let orig_slug: String = sqlx::query_scalar("SELECT slug FROM workspaces WHERE id = $1")
        .bind(fx.workspace)
        .fetch_one(&pool)
        .await
        .unwrap();

    let renamed = http
        .patch(&patch_url)
        .bearer_auth(&token_owner)
        .json(&json!({ "name": "  Oar   Labs \n Core  " }))
        .send()
        .await
        .unwrap();
    assert_eq!(renamed.status(), 200);
    let body: serde_json::Value = renamed.json().await.unwrap();
    assert_eq!(body["id"], fx.workspace.to_string());
    assert_eq!(body["name"], "Oar Labs Core");
    assert_eq!(body["slug"], orig_slug);
    assert_eq!(body["version"], 2);

    // Active member receives `workspace.updated` in real time.
    let mut saw_ws_update = false;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Some(Ok(WsMsg::Text(frame)))) =
            tokio::time::timeout(std::time::Duration::from_millis(300), ws_member.next()).await
        {
            let event: serde_json::Value = serde_json::from_str(&frame).unwrap();
            if event["type"] == "workspace.updated" {
                assert_eq!(event["workspace_id"], fx.workspace.to_string());
                assert_eq!(event["workspace"]["name"], "Oar Labs Core");
                assert_eq!(event["workspace"]["slug"], orig_slug);
                assert_eq!(event["workspace"]["version"], 2);
                saw_ws_update = true;
                break;
            }
        }
    }
    assert!(
        saw_ws_update,
        "workspace member must receive workspace.updated event"
    );

    // Outsider must NOT receive `workspace.updated`.
    let leaked_to_outsider =
        tokio::time::timeout(std::time::Duration::from_millis(250), ws_outsider.next()).await;
    if let Ok(Some(Ok(WsMsg::Text(frame)))) = leaked_to_outsider {
        let event: serde_json::Value = serde_json::from_str(&frame).unwrap();
        assert_ne!(
            event["type"], "workspace.updated",
            "outsider must never receive workspace.updated"
        );
    }

    // Audit log recorded `workspace.renamed` with from/to metadata.
    let logs = crate::audit::list_logs(&pool, fx.workspace, 10, None, Some("workspace.renamed"))
        .await
        .unwrap();
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].actor_id, Some(fx.user1));
    assert_eq!(logs[0].target_type, "workspace");
    assert_eq!(logs[0].target_id, fx.workspace.to_string());
    assert_eq!(logs[0].meta["from"], "Test Workspace");
    assert_eq!(logs[0].meta["to"], "Oar Labs Core");

    // 4. Idempotent no-op rename succeeds without writing a duplicate audit row.
    let noop = http
        .patch(&patch_url)
        .bearer_auth(&token_owner)
        .json(&json!({ "name": "  Oar Labs Core  " }))
        .send()
        .await
        .unwrap();
    assert_eq!(noop.status(), 200);
    assert_eq!(
        noop.json::<serde_json::Value>().await.unwrap()["version"],
        2
    );
    let logs_after_noop =
        crate::audit::list_logs(&pool, fx.workspace, 10, None, Some("workspace.renamed"))
            .await
            .unwrap();
    assert_eq!(logs_after_noop.len(), 1);

    // 5. Admin rename also succeeds, increments version, and records second audit entry.
    let admin_rename = http
        .patch(&patch_url)
        .bearer_auth(&token_admin)
        .json(&json!({ "name": "航桨协作" }))
        .send()
        .await
        .unwrap();
    assert_eq!(admin_rename.status(), 200);
    let admin_body: serde_json::Value = admin_rename.json().await.unwrap();
    assert_eq!(admin_body["name"], "航桨协作");
    assert_eq!(admin_body["version"], 3);
    let logs_after_admin =
        crate::audit::list_logs(&pool, fx.workspace, 10, None, Some("workspace.renamed"))
            .await
            .unwrap();
    assert_eq!(logs_after_admin.len(), 2);
    assert_eq!(logs_after_admin[0].meta["from"], "Oar Labs Core");
    assert_eq!(logs_after_admin[0].meta["to"], "航桨协作");

    // 6. Suspended workspace rejects rename even for owner.
    sqlx::query("UPDATE workspaces SET suspended_at = now() WHERE id = $1")
        .bind(fx.workspace)
        .execute(&pool)
        .await
        .unwrap();
    let suspended_resp = http
        .patch(&patch_url)
        .bearer_auth(&token_owner)
        .json(&json!({ "name": "After Suspend" }))
        .send()
        .await
        .unwrap();
    assert_eq!(suspended_resp.status(), 403);

    server.abort();
}

#[tokio::test]
async fn concurrent_workspace_rename_and_create_channel_never_deadlock() {
    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let fx = setup(&pool, true).await;

    // 1. Deterministic interleaving reproducing the exact lock pattern that
    // deadlocks under `FOR UPDATE`:
    //   tx_chan locks memberships (`FOR NO KEY UPDATE`),
    //   tx_rename locks workspace (`FOR NO KEY UPDATE`) and then waits on memberships,
    //   tx_chan inserts into channels (taking `FOR KEY SHARE` on workspaces(id)).
    // With `FOR NO KEY UPDATE`, `FOR KEY SHARE` succeeds immediately with no 40P01.
    let mut tx_chan = pool.begin().await.unwrap();
    sqlx::query(
        "SELECT role FROM memberships
         WHERE workspace_id = $1 AND user_id = $2
         FOR NO KEY UPDATE",
    )
    .bind(fx.workspace)
    .bind(fx.user1)
    .fetch_one(&mut *tx_chan)
    .await
    .unwrap();

    let rename_pool = pool.clone();
    let rename_ws = fx.workspace;
    let rename_actor = fx.user1;
    let rename_task = tokio::spawn(async move {
        db::rename_workspace(
            &rename_pool,
            rename_ws,
            rename_actor,
            Some("No Deadlock Workspace"),
            None,
        )
        .await
    });

    // Give rename_task time to lock `workspaces` (`FOR NO KEY UPDATE`) and block
    // waiting for `memberships`.
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;

    // `INSERT INTO channels` acquires `FOR KEY SHARE` on `workspaces(id)`.
    let new_chan_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO channels (id, workspace_id, name, topic, kind, created_by)
         VALUES ($1, $2, 'concurrent-fk-check', '', 'public', $3)",
    )
    .bind(new_chan_id)
    .bind(fx.workspace)
    .bind(fx.user1)
    .execute(&mut *tx_chan)
    .await
    .expect("FK FOR KEY SHARE must not deadlock against workspace FOR NO KEY UPDATE");
    tx_chan.commit().await.unwrap();

    let (renamed_ws, prev) = rename_task.await.unwrap().expect("rename must succeed");
    assert_eq!(renamed_ws.name, "No Deadlock Workspace");
    assert_eq!(renamed_ws.version, 2);
    assert_eq!(prev.as_deref(), Some("Test Workspace"));

    // 2. High-contention concurrent rounds of `rename_workspace` + `create_channel`.
    for round in 0..10 {
        let mut set = JoinSet::new();
        let p1 = pool.clone();
        let ws = fx.workspace;
        let actor = fx.user1;
        set.spawn(async move {
            db::rename_workspace(&p1, ws, actor, Some(&format!("Round {round}")), None)
                .await
                .map(|_| ())
        });
        let p2 = pool.clone();
        set.spawn(async move {
            db::create_channel(&p2, ws, actor, &format!("chan-{round}"), "", "public")
                .await
                .map(|_| ())
        });
        while let Some(res) = set.join_next().await {
            res.unwrap()
                .expect("concurrent rename and create_channel must both succeed");
        }
    }
}

#[tokio::test]
async fn workspace_rename_rolls_back_atomically_when_audit_insert_fails() {
    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let fx = setup(&pool, true).await;

    sqlx::query(
        "CREATE OR REPLACE FUNCTION fail_workspace_rename_audit() RETURNS trigger AS $$
         BEGIN
             IF NEW.action = 'workspace.renamed' THEN
                 RAISE EXCEPTION 'simulated audit failure';
             END IF;
             RETURN NEW;
         END;
         $$ LANGUAGE plpgsql",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "CREATE TRIGGER trg_fail_workspace_rename_audit
         BEFORE INSERT ON audit_logs
         FOR EACH ROW EXECUTE FUNCTION fail_workspace_rename_audit()",
    )
    .execute(&pool)
    .await
    .unwrap();

    let failed =
        db::rename_workspace(&pool, fx.workspace, fx.user1, Some("Atomic Name"), None).await;
    assert!(
        failed.is_err(),
        "rename must fail when audit insert fails inside transaction"
    );

    // Workspace name and version must remain untouched after rollback.
    let (name_after_fail, version_after_fail): (String, i64) =
        sqlx::query_as("SELECT name, version FROM workspaces WHERE id = $1")
            .bind(fx.workspace)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(name_after_fail, "Test Workspace");
    assert_eq!(version_after_fail, 1);

    // Once audit logging succeeds again, retrying with the same target name
    // commits BOTH the rename and the audit log atomically.
    sqlx::query("DROP TRIGGER trg_fail_workspace_rename_audit ON audit_logs")
        .execute(&pool)
        .await
        .unwrap();
    let (ws, prev) = db::rename_workspace(&pool, fx.workspace, fx.user1, Some("Atomic Name"), None)
        .await
        .unwrap();
    assert_eq!(ws.name, "Atomic Name");
    assert_eq!(ws.version, 2);
    assert_eq!(prev.as_deref(), Some("Test Workspace"));

    let logs = crate::audit::list_logs(&pool, fx.workspace, 10, None, Some("workspace.renamed"))
        .await
        .unwrap();
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].meta["from"], "Test Workspace");
    assert_eq!(logs[0].meta["to"], "Atomic Name");
}

#[tokio::test]
async fn refresh_token_rotation_sliding_window_and_reuse_detection_revokes_session_and_ws() {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message as WsMsg;

    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let dir = tempfile::tempdir().unwrap();
    let (hub, _) = tokio::sync::broadcast::channel(64);
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let secret = "integration-test-jwt-secret-32chars!!".to_string();
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret,
        hub,
        std::sync::Arc::new(LocalStorage::new(dir.path().to_path_buf())),
        "http://127.0.0.1:8091".to_string(),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let app = crate::api::router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });

    let http = reqwest::Client::new();
    let reg_otp =
        crate::email_tokens::seed_register_otp_for_test(&pool, "session-a@example.com").await;
    let reg_resp = http
        .post(format!("http://{addr}/v1/auth/register"))
        .json(&json!({
            "email": "session-a@example.com",
            "password": "strong-password-123",
            "display_name": "Session Alice",
            "device_name": "MacBook Pro",
            "platform": "macos",
            "verification_code": reg_otp
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(reg_resp.status(), 201);
    let auth: crate::models::AuthResponse = reg_resp.json().await.unwrap();
    assert!(auth.refresh_token.starts_with("oart_"));
    assert!(auth.refresh_expires_at > auth.expires_at);
    let access_ttl_secs = (auth.expires_at - chrono::Utc::now()).num_seconds();
    assert!(
        (3500..=3660).contains(&access_ttl_secs),
        "default access token should be ~1 hour, got {access_ttl_secs}s"
    );

    // Move session expires_at back by 10 days to prove sliding refresh extends it forward.
    sqlx::query("UPDATE user_sessions SET expires_at = now() + interval '20 days' WHERE id = $1")
        .bind(auth.session_id)
        .execute(&pool)
        .await
        .unwrap();
    let before_slide: chrono::DateTime<chrono::Utc> =
        sqlx::query_scalar("SELECT expires_at FROM user_sessions WHERE id = $1")
            .bind(auth.session_id)
            .fetch_one(&pool)
            .await
            .unwrap();

    // Rotate RT1 -> RT2.
    let refresh_resp = http
        .post(format!("http://{addr}/v1/auth/refresh"))
        .json(&json!({
            "refresh_token": auth.refresh_token,
            "device_name": "MacBook Pro M4",
            "platform": "macos"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(refresh_resp.status(), 200);
    let rotated: crate::models::RefreshTokenResponse = refresh_resp.json().await.unwrap();
    assert_eq!(rotated.session_id, auth.session_id);
    assert_ne!(rotated.token, auth.token);
    assert_ne!(rotated.refresh_token, auth.refresh_token);
    assert!(
        rotated.refresh_expires_at > before_slide + chrono::Duration::days(5),
        "sliding refresh must extend expires_at back toward 30 days"
    );

    // Connect WebSocket with the fresh rotated access token.
    let (mut ws, _) = tokio_tungstenite::connect_async(ws_bearer_req(addr, &rotated.token))
        .await
        .unwrap();
    let _ = ws.next().await.unwrap().unwrap(); // hello

    // Access token AT2 works before reuse.
    let me_ok = http
        .get(format!("http://{addr}/v1/me"))
        .bearer_auth(&rotated.token)
        .send()
        .await
        .unwrap();
    assert_eq!(me_ok.status(), 200);

    // Immediate replay of immediately-previous RT1 within the rotation grace window
    // returns 409 refresh_recently_rotated and keeps the live session (AT2/RT2) intact.
    let grace_resp = http
        .post(format!("http://{addr}/v1/auth/refresh"))
        .json(&json!({ "refresh_token": auth.refresh_token }))
        .send()
        .await
        .unwrap();
    assert_eq!(grace_resp.status(), 409);
    let grace_body: serde_json::Value = grace_resp.json().await.unwrap();
    assert_eq!(grace_body["code"], "refresh_recently_rotated");

    let me_during_grace = http
        .get(format!("http://{addr}/v1/me"))
        .bearer_auth(&rotated.token)
        .send()
        .await
        .unwrap();
    assert_eq!(me_during_grace.status(), 200);

    // Move previous_rotated_at outside the grace window, then replay RT1 ->
    // reuse detection MUST revoke the entire session!
    sqlx::query(
        "UPDATE user_sessions
         SET previous_rotated_at = now() - interval '60 seconds'
         WHERE id = $1",
    )
    .bind(auth.session_id)
    .execute(&pool)
    .await
    .unwrap();

    let replay_resp = http
        .post(format!("http://{addr}/v1/auth/refresh"))
        .json(&json!({ "refresh_token": auth.refresh_token }))
        .send()
        .await
        .unwrap();
    assert_eq!(replay_resp.status(), 401);

    // Live WebSocket must receive session.revoked with reason refresh_token_reused.
    let mut saw_reuse_revoke = false;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Some(Ok(WsMsg::Text(frame)))) =
            tokio::time::timeout(std::time::Duration::from_millis(300), ws.next()).await
        {
            let event: serde_json::Value = serde_json::from_str(&frame).unwrap();
            if event["type"] == "session.revoked" {
                assert_eq!(event["reason"], "refresh_token_reused");
                assert_eq!(event["session_id"], auth.session_id.to_string());
                saw_reuse_revoke = true;
                break;
            }
        }
    }
    assert!(
        saw_reuse_revoke,
        "WS must be revoked on refresh token reuse"
    );

    // Both AT2 and RT2 are now immediately rejected.
    let me_after = http
        .get(format!("http://{addr}/v1/me"))
        .bearer_auth(&rotated.token)
        .send()
        .await
        .unwrap();
    assert_eq!(me_after.status(), 401);

    let rt2_after = http
        .post(format!("http://{addr}/v1/auth/refresh"))
        .json(&json!({ "refresh_token": rotated.refresh_token }))
        .send()
        .await
        .unwrap();
    assert_eq!(rt2_after.status(), 401);

    server.abort();
}

#[tokio::test]
async fn managed_sessions_list_single_device_revoke_and_revoke_others_isolate_devices() {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message as WsMsg;

    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let dir = tempfile::tempdir().unwrap();
    let (hub, _) = tokio::sync::broadcast::channel(64);
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let secret = "integration-test-jwt-secret-32chars!!".to_string();
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret,
        hub,
        std::sync::Arc::new(LocalStorage::new(dir.path().to_path_buf())),
        "http://127.0.0.1:8091".to_string(),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let app = crate::api::router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });

    let http = reqwest::Client::new();
    let dev_otp =
        crate::email_tokens::seed_register_otp_for_test(&pool, "devices@example.com").await;
    let dev1: crate::models::AuthResponse = http
        .post(format!("http://{addr}/v1/auth/register"))
        .json(&json!({
            "email": "devices@example.com",
            "password": "strong-password-123",
            "display_name": "Multi Device",
            "device_name": "MacBook Pro",
            "platform": "macos",
            "verification_code": dev_otp
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let dev2: crate::models::AuthResponse = http
        .post(format!("http://{addr}/v1/auth/login"))
        .json(&json!({
            "email": "devices@example.com",
            "password": "strong-password-123",
            "device_name": "iPhone 16",
            "platform": "ios"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let dev3: crate::models::AuthResponse = http
        .post(format!("http://{addr}/v1/auth/login"))
        .json(&json!({
            "email": "devices@example.com",
            "password": "strong-password-123",
            "device_name": "iPad Pro",
            "platform": "ios"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let sessions: Vec<crate::models::UserSessionDto> = http
        .get(format!("http://{addr}/v1/me/sessions"))
        .bearer_auth(&dev1.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(sessions.len(), 3);
    assert!(sessions[0].current);
    assert_eq!(sessions[0].id, dev1.session_id);
    assert_eq!(sessions[0].device_name, "MacBook Pro");
    assert_eq!(sessions.iter().filter(|s| s.current).count(), 1);

    let (mut ws2, _) = tokio_tungstenite::connect_async(ws_bearer_req(addr, &dev2.token))
        .await
        .unwrap();
    let _ = ws2.next().await.unwrap().unwrap();
    let (mut ws3, _) = tokio_tungstenite::connect_async(ws_bearer_req(addr, &dev3.token))
        .await
        .unwrap();
    let _ = ws3.next().await.unwrap().unwrap();

    // Revoke Device 2 only.
    let del_resp = http
        .delete(format!("http://{addr}/v1/me/sessions/{}", dev2.session_id))
        .bearer_auth(&dev1.token)
        .send()
        .await
        .unwrap();
    assert_eq!(del_resp.status(), 200);

    // Device 2 WS gets revoked; Device 2 HTTP & refresh fail; Device 3 stays alive.
    let mut ws2_revoked = false;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Some(Ok(WsMsg::Text(frame)))) =
            tokio::time::timeout(std::time::Duration::from_millis(300), ws2.next()).await
        {
            let event: serde_json::Value = serde_json::from_str(&frame).unwrap();
            if event["type"] == "session.revoked"
                && event["session_id"] == dev2.session_id.to_string()
            {
                ws2_revoked = true;
                break;
            }
        }
    }
    assert!(ws2_revoked, "revoked device WS must be kicked");
    assert_eq!(
        http.get(format!("http://{addr}/v1/me"))
            .bearer_auth(&dev2.token)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        http.post(format!("http://{addr}/v1/auth/refresh"))
            .json(&json!({ "refresh_token": dev2.refresh_token }))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        http.get(format!("http://{addr}/v1/me"))
            .bearer_auth(&dev3.token)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );

    // Revoke all other devices from Device 1 -> kicks Device 3 while preserving Device 1.
    let revoke_others = http
        .post(format!("http://{addr}/v1/me/sessions/revoke-others"))
        .bearer_auth(&dev1.token)
        .send()
        .await
        .unwrap();
    assert_eq!(revoke_others.status(), 200);
    let body: serde_json::Value = revoke_others.json().await.unwrap();
    assert_eq!(body["revoked_count"], 1);

    let mut ws3_revoked = false;
    let deadline3 = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    while tokio::time::Instant::now() < deadline3 {
        if let Ok(Some(Ok(WsMsg::Text(frame)))) =
            tokio::time::timeout(std::time::Duration::from_millis(300), ws3.next()).await
        {
            let event: serde_json::Value = serde_json::from_str(&frame).unwrap();
            if event["type"] == "session.revoked"
                && event["session_id"] == dev3.session_id.to_string()
            {
                ws3_revoked = true;
                break;
            }
        }
    }
    assert!(ws3_revoked, "revoke-others must kick remaining remote WS");
    assert_eq!(
        http.get(format!("http://{addr}/v1/me"))
            .bearer_auth(&dev3.token)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );

    let remaining: Vec<crate::models::UserSessionDto> = http
        .get(format!("http://{addr}/v1/me/sessions"))
        .bearer_auth(&dev1.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, dev1.session_id);

    // Logout using only refresh_token (simulating expired access token during logout).
    let logout_resp = http
        .post(format!("http://{addr}/v1/auth/logout"))
        .json(&json!({ "refresh_token": dev1.refresh_token }))
        .send()
        .await
        .unwrap();
    assert_eq!(logout_resp.status(), 200);
    assert_eq!(
        http.get(format!("http://{addr}/v1/me"))
            .bearer_auth(&dev1.token)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );

    server.abort();
}

#[tokio::test]
async fn managed_session_push_device_survives_jwt_rotation_and_prunes_on_session_revoke() {
    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let dir = tempfile::tempdir().unwrap();
    let (hub, _) = tokio::sync::broadcast::channel(64);
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let secret = "integration-test-jwt-secret-32chars!!".to_string();
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret,
        hub,
        std::sync::Arc::new(LocalStorage::new(dir.path().to_path_buf())),
        "http://127.0.0.1:8091".to_string(),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let app = crate::api::router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });

    let http = reqwest::Client::new();
    let push_otp =
        crate::email_tokens::seed_register_otp_for_test(&pool, "push-session@example.com").await;
    let auth: crate::models::AuthResponse = http
        .post(format!("http://{addr}/v1/auth/register"))
        .json(&json!({
            "email": "push-session@example.com",
            "password": "strong-password-123",
            "display_name": "Push User",
            "device_name": "iPhone",
            "platform": "ios",
            "verification_code": push_otp
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // P2: Bearer-only push registration without refresh_token caps session_expires_at to access JWT expiry
    // and cannot evict a refresh-bound device on the same session.
    let reg_push = http
        .put(format!("http://{addr}/v1/me/push_devices"))
        .bearer_auth(&auth.token)
        .json(&json!({
            "platform": "ios",
            "provider": "apns",
            "token": "b".repeat(64),
            "environment": "sandbox",
            "bundle_id": "com.oarchat.app",
            "locale": "zh",
            "timezone_offset_minutes": 480,
            "device_name": "iPhone",
            "app_version": "1.0.0",
            "refresh_token": auth.refresh_token
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(reg_push.status(), 200);

    // P2: A bearer-only call with a different token cannot evict the refresh-bound device on this session.
    let hijack_attempt = http
        .put(format!("http://{addr}/v1/me/push_devices"))
        .bearer_auth(&auth.token)
        .json(&json!({
            "platform": "ios",
            "provider": "apns",
            "token": "c".repeat(64),
            "environment": "sandbox",
            "bundle_id": "com.oarchat.app",
            "locale": "zh",
            "timezone_offset_minutes": 480,
            "device_name": "Attacker",
            "app_version": "1.0.0"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(hijack_attempt.status(), 200);
    let hijack_exp: chrono::DateTime<chrono::Utc> = sqlx::query_scalar(
        "SELECT session_expires_at FROM push_devices WHERE user_id = $1 AND token = $2",
    )
    .bind(auth.user.id)
    .bind("c".repeat(64))
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        hijack_exp <= auth.expires_at + chrono::Duration::seconds(5),
        "P2: bearer-only push device must cap expiry to access JWT expiry"
    );
    // Simulate access JWT expiry: bearer-only push device becomes ineligible while refresh-bound device stays alive.
    sqlx::query(
        "UPDATE push_devices SET session_expires_at = now() - interval '1 minute' WHERE user_id = $1 AND token = $2",
    )
    .bind(auth.user.id)
    .bind("c".repeat(64))
    .execute(&pool)
    .await
    .unwrap();
    let (bound_sid, bound_exp): (Option<Uuid>, Option<chrono::DateTime<chrono::Utc>>) =
        sqlx::query_as(
            "SELECT session_id, session_expires_at
             FROM push_devices
             WHERE user_id = $1 AND token = $2",
        )
        .bind(auth.user.id)
        .bind("b".repeat(64))
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(bound_sid, Some(auth.session_id));
    assert!(
        bound_exp.unwrap() > auth.expires_at + chrono::Duration::days(20),
        "push device must track the 30-day session expiry instead of the 1-hour access JWT"
    );

    // Simulate a routine JWT key rotation + previous key retirement:
    // managed-session push devices must remain eligible for offline APNs delivery.
    let mut rotated_snap = (**state.runtime.load()).clone();
    rotated_snap.active_jwt_secret = "brand-new-rotated-jwt-secret-32-bytes!".to_string();
    rotated_snap.auth.active_jwt_kid = "kid_rotated_v2".to_string();
    rotated_snap.previous_jwt_secret = None;
    rotated_snap.auth.prev_jwt_kid = None;
    rotated_snap.auth.prev_jwt_expires_at = None;
    state.runtime.store(std::sync::Arc::new(rotated_snap));

    let eligible = crate::push::list_user_apns_devices(
        &pool,
        auth.user.id,
        &crate::auth::valid_jwt_kids(&state.runtime.load()),
    )
    .await
    .unwrap();
    assert_eq!(
        eligible.len(),
        1,
        "managed-session push device must survive routine JWT signing key rotation"
    );

    // Refreshing automatically re-signs with the new JWT key and updates push_devices.
    let rotated: crate::models::RefreshTokenResponse = http
        .post(format!("http://{addr}/v1/auth/refresh"))
        .json(&json!({ "refresh_token": auth.refresh_token }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let kid_after_refresh: Option<String> = sqlx::query_scalar(
        "SELECT session_jwt_kid FROM push_devices WHERE user_id = $1 AND token = $2",
    )
    .bind(auth.user.id)
    .bind("b".repeat(64))
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(kid_after_refresh.as_deref(), Some("kid_rotated_v2"));

    // Revoking the managed session immediately removes the bound push device.
    let revoke = http
        .delete(format!("http://{addr}/v1/me/sessions/{}", auth.session_id))
        .bearer_auth(&rotated.token)
        .send()
        .await
        .unwrap();
    assert_eq!(revoke.status(), 200);

    let remaining_devices: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM push_devices WHERE user_id = $1")
            .bind(auth.user.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(remaining_devices, 0);

    server.abort();
}

#[tokio::test]
async fn channel_can_manage_and_default_channel_protection() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let member_b = add_test_member(&pool, fx.workspace, "member").await;
    let admin = add_test_member(&pool, fx.workspace, "admin").await;

    // Regular member user2 creates a public channel and adds member_b & admin.
    let member_ch = db::create_channel(
        &pool,
        fx.workspace,
        fx.user2,
        "design-crit",
        "weekly critique",
        "public",
    )
    .await
    .unwrap();
    assert_eq!(member_ch.created_by, Some(fx.user2));
    assert!(member_ch.can_manage);
    db::add_channel_member(&pool, member_ch.id, fx.user1, fx.user2)
        .await
        .unwrap();
    db::add_channel_member(&pool, member_ch.id, member_b, fx.user2)
        .await
        .unwrap();
    db::add_channel_member(&pool, member_ch.id, admin, fx.user2)
        .await
        .unwrap();

    // Direct channel always reports can_manage == false and created_by == None.
    let dm = db::create_direct_channel(&pool, fx.workspace, fx.user1, &[fx.user2])
        .await
        .unwrap();
    assert!(!dm.can_manage);
    assert_eq!(dm.created_by, None);

    // Owner manages both #general and member-created channel, not DM.
    let owner_channels = db::channels_for_user(&pool, fx.workspace, fx.user1)
        .await
        .unwrap();
    assert!(
        owner_channels
            .iter()
            .find(|c| c.id == fx.channel)
            .unwrap()
            .can_manage
    );
    assert!(
        owner_channels
            .iter()
            .find(|c| c.id == member_ch.id)
            .unwrap()
            .can_manage
    );
    assert!(
        !owner_channels
            .iter()
            .find(|c| c.id == dm.id)
            .unwrap()
            .can_manage
    );

    // Admin manages member-created channel.
    let admin_channels = db::channels_for_user(&pool, fx.workspace, admin)
        .await
        .unwrap();
    assert!(
        admin_channels
            .iter()
            .find(|c| c.id == member_ch.id)
            .unwrap()
            .can_manage
    );

    // Creator user2 manages their own channel, but NOT #general (created by owner).
    let creator_channels = db::channels_for_user(&pool, fx.workspace, fx.user2)
        .await
        .unwrap();
    assert!(
        !creator_channels
            .iter()
            .find(|c| c.id == fx.channel)
            .unwrap()
            .can_manage
    );
    let creator_view = creator_channels
        .iter()
        .find(|c| c.id == member_ch.id)
        .unwrap();
    assert!(creator_view.can_manage);
    assert_eq!(creator_view.created_by, Some(fx.user2));

    // Non-creator regular member_b cannot manage member_ch.
    let member_b_channels = db::channels_for_user(&pool, fx.workspace, member_b)
        .await
        .unwrap();
    assert!(
        !member_b_channels
            .iter()
            .find(|c| c.id == member_ch.id)
            .unwrap()
            .can_manage
    );
    assert!(matches!(
        db::update_channel_row(&pool, member_ch.id, member_b, Some("hijack"), None, None).await,
        Err(ApiError::Forbidden)
    ));

    // Creator can update name, topic, and visibility, then delete the channel.
    db::update_channel_row(
        &pool,
        member_ch.id,
        fx.user2,
        Some("design-reviews"),
        Some("updated critique topic"),
        Some("private"),
    )
    .await
    .unwrap();
    let after_edit = db::channels_for_user(&pool, fx.workspace, fx.user2)
        .await
        .unwrap();
    let edited = after_edit.iter().find(|c| c.id == member_ch.id).unwrap();
    assert_eq!(edited.name, "design-reviews");
    assert_eq!(edited.topic, "updated critique topic");
    assert_eq!(edited.kind, "private");

    let former = db::delete_channel_row(&pool, member_ch.id, fx.user2)
        .await
        .unwrap();
    assert!(former.contains(&fx.user2));
    assert!(former.contains(&member_b));

    // Custom default_channel_name marks BOTH "general" and the configured default
    // channel as `is_default == true`, while regular and direct channels remain false.
    let lobby = db::create_channel_with_default(
        &pool,
        fx.workspace,
        fx.user1,
        "lobby",
        "front desk",
        "public",
        "lobby",
    )
    .await
    .unwrap();
    assert!(lobby.is_default);
    let custom_list = db::channels_for_user_with_default(&pool, fx.workspace, fx.user1, "lobby")
        .await
        .unwrap();
    assert!(
        custom_list
            .iter()
            .find(|c| c.id == fx.channel)
            .unwrap()
            .is_default
    );
    assert!(
        custom_list
            .iter()
            .find(|c| c.id == lobby.id)
            .unwrap()
            .is_default
    );
    assert!(
        !custom_list
            .iter()
            .find(|c| c.id == dm.id)
            .unwrap()
            .is_default
    );
}

#[tokio::test]
async fn concurrent_reply_deletes_and_creates_produce_exact_parent_reply_count() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;

    let (root, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "thread root" }),
        None,
    )
    .await
    .unwrap();

    let mut reply_ids = Vec::new();
    for i in 0..4 {
        let (reply, _) = messages::create_message(
            &pool,
            fx.channel,
            fx.user1,
            Uuid::new_v4(),
            json!({ "text": format!("reply {i}") }),
            Some(root.id),
        )
        .await
        .unwrap();
        reply_ids.push(reply.id);
    }

    // Concurrently delete 3 replies under the same parent. Because deletions
    // lock the parent row FOR UPDATE, their returned counts must be strictly
    // serialized ({3, 2, 1}) with no stale duplicates.
    let (d0, d1, d2) = tokio::join!(
        messages::delete_message_with_files(&pool, reply_ids[0], fx.user1),
        messages::delete_message_with_files(&pool, reply_ids[1], fx.user1),
        messages::delete_message_with_files(&pool, reply_ids[2], fx.user1),
    );
    let mut counts = vec![
        d0.unwrap().parent_reply_count.unwrap(),
        d1.unwrap().parent_reply_count.unwrap(),
        d2.unwrap().parent_reply_count.unwrap(),
    ];
    counts.sort_unstable();
    assert_eq!(counts, vec![1, 2, 3]);

    // Concurrently delete the remaining reply while inserting a brand-new reply
    // across multiple rounds to exercise both commit orderings.
    let mut surviving_reply_id = reply_ids[3];
    for round in 0..5 {
        let (del_res, create_res) = tokio::join!(
            messages::delete_message_with_files(&pool, surviving_reply_id, fx.user1),
            messages::create_message_detailed(
                &pool,
                fx.channel,
                fx.user1,
                Uuid::new_v4(),
                json!({ "text": format!("reply concurrent {round}") }),
                Some(root.id),
            ),
        );
        let del_count = del_res.unwrap().parent_reply_count.unwrap();
        let created = create_res.unwrap();
        let create_count = created.parent_reply_count.unwrap();
        // Starting from 1 reply:
        // - If delete commits first: del=0, then create=1.
        // - If create commits first: create=2, then del=1.
        assert!(
            (del_count == 0 && create_count == 1) || (del_count == 1 && create_count == 2),
            "unexpected concurrent counts on round {round}: del={del_count}, create={create_count}"
        );
        surviving_reply_id = created.message.id;
    }
    let final_db_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM messages WHERE parent_id = $1 AND deleted_at IS NULL",
    )
    .bind(root.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(final_db_count, 1);
}

#[tokio::test]
async fn dropped_refresh_response_recovers_with_attempt_id_after_grace_window_and_rejects_future_skew()
 {
    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let dir = tempfile::tempdir().unwrap();
    let (hub, _) = tokio::sync::broadcast::channel(64);
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let secret = "integration-test-jwt-secret-32chars!!".to_string();
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret,
        hub,
        std::sync::Arc::new(LocalStorage::new(dir.path().to_path_buf())),
        "http://127.0.0.1:8091".to_string(),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let app = crate::api::router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });

    let http = reqwest::Client::new();

    // 1. Register user A and rotate RT1 -> RT2 with attempt_id = "attempt-drop-1".
    let drop_a_otp =
        crate::email_tokens::seed_register_otp_for_test(&pool, "drop-retry-a@example.com").await;
    let reg_a: crate::models::AuthResponse = http
        .post(format!("http://{addr}/v1/auth/register"))
        .json(&json!({
            "email": "drop-retry-a@example.com",
            "password": "strong-password-123",
            "display_name": "Drop Alice",
            "device_name": "MacBook",
            "platform": "macos",
            "verification_code": drop_a_otp
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let rotated_a: crate::models::RefreshTokenResponse = http
        .post(format!("http://{addr}/v1/auth/refresh"))
        .json(&json!({
            "refresh_token": reg_a.refresh_token,
            "attempt_id": "attempt-drop-1"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // Simulate the HTTP 200 response being lost on the wire and the client
    // retrying 60 seconds later (well past the 15s grace window, within the
    // 24-hour idempotency window) with the same attempt_id.
    sqlx::query(
        "UPDATE user_sessions
         SET previous_rotated_at = now() - interval '60 seconds'
         WHERE id = $1",
    )
    .bind(reg_a.session_id)
    .execute(&pool)
    .await
    .unwrap();

    let retry_resp = http
        .post(format!("http://{addr}/v1/auth/refresh"))
        .json(&json!({
            "refresh_token": reg_a.refresh_token,
            "attempt_id": "attempt-drop-1"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(retry_resp.status(), 200);
    let recovered: crate::models::RefreshTokenResponse = retry_resp.json().await.unwrap();
    assert_eq!(recovered.session_id, rotated_a.session_id);
    assert_eq!(recovered.refresh_token, rotated_a.refresh_token);
    assert_eq!(recovered.token, rotated_a.token);

    // Recovered session remains active and usable.
    let me_ok = http
        .get(format!("http://{addr}/v1/me"))
        .bearer_auth(&recovered.token)
        .send()
        .await
        .unwrap();
    assert_eq!(me_ok.status(), 200);

    // Rotating forward (RT2 -> RT3) immediately invalidates RT1 even with the
    // original attempt_id.
    let rotated_a3: crate::models::RefreshTokenResponse = http
        .post(format!("http://{addr}/v1/auth/refresh"))
        .json(&json!({
            "refresh_token": recovered.refresh_token,
            "attempt_id": "attempt-drop-2"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_ne!(rotated_a3.refresh_token, recovered.refresh_token);

    let stale_ancestor_resp = http
        .post(format!("http://{addr}/v1/auth/refresh"))
        .json(&json!({
            "refresh_token": reg_a.refresh_token,
            "attempt_id": "attempt-drop-1"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(stale_ancestor_resp.status(), 401);

    // 2. Future timestamp (NTP step-back / clock skew) must be rejected even
    // with matching attempt_id.
    let drop_b_otp =
        crate::email_tokens::seed_register_otp_for_test(&pool, "drop-retry-b@example.com").await;
    let reg_b: crate::models::AuthResponse = http
        .post(format!("http://{addr}/v1/auth/register"))
        .json(&json!({
            "email": "drop-retry-b@example.com",
            "password": "strong-password-123",
            "display_name": "Skew Bob",
            "device_name": "Linux",
            "platform": "linux",
            "verification_code": drop_b_otp
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let _rot_b: crate::models::RefreshTokenResponse = http
        .post(format!("http://{addr}/v1/auth/refresh"))
        .json(&json!({
            "refresh_token": reg_b.refresh_token,
            "attempt_id": "attempt-skew-1"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    sqlx::query(
        "UPDATE user_sessions
         SET previous_rotated_at = now() + interval '30 seconds'
         WHERE id = $1",
    )
    .bind(reg_b.session_id)
    .execute(&pool)
    .await
    .unwrap();
    let future_resp = http
        .post(format!("http://{addr}/v1/auth/refresh"))
        .json(&json!({
            "refresh_token": reg_b.refresh_token,
            "attempt_id": "attempt-skew-1"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(future_resp.status(), 401);
    let wiped_enc: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT previous_rotation_result_enc FROM user_sessions WHERE id = $1")
            .bind(reg_b.session_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(wiped_enc.is_none());

    // 3. Replaying RT1 after 60s with a WRONG attempt_id still revokes the session.
    let drop_c_otp =
        crate::email_tokens::seed_register_otp_for_test(&pool, "drop-retry-c@example.com").await;
    let reg_c: crate::models::AuthResponse = http
        .post(format!("http://{addr}/v1/auth/register"))
        .json(&json!({
            "email": "drop-retry-c@example.com",
            "password": "strong-password-123",
            "display_name": "WrongAttempt Carol",
            "device_name": "iPhone",
            "platform": "ios",
            "verification_code": drop_c_otp
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let _rot_c: crate::models::RefreshTokenResponse = http
        .post(format!("http://{addr}/v1/auth/refresh"))
        .json(&json!({
            "refresh_token": reg_c.refresh_token,
            "attempt_id": "attempt-legit-1"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    sqlx::query(
        "UPDATE user_sessions
         SET previous_rotated_at = now() - interval '60 seconds'
         WHERE id = $1",
    )
    .bind(reg_c.session_id)
    .execute(&pool)
    .await
    .unwrap();
    let wrong_attempt_resp = http
        .post(format!("http://{addr}/v1/auth/refresh"))
        .json(&json!({
            "refresh_token": reg_c.refresh_token,
            "attempt_id": "attempt-evil-999"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_attempt_resp.status(), 401);

    server.abort();
}

#[tokio::test]
async fn concurrent_refresh_and_password_change_or_session_overflow_never_deadlock() {
    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let dir = tempfile::tempdir().unwrap();
    let (hub, _) = tokio::sync::broadcast::channel(64);
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let secret = "integration-test-jwt-secret-32chars!!".to_string();
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret,
        hub,
        std::sync::Arc::new(LocalStorage::new(dir.path().to_path_buf())),
        "http://127.0.0.1:8091".to_string(),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let fx = setup(&pool, true).await;
    let meta = crate::auth::SessionMetadata {
        device_name: "Concurrency Rig".to_string(),
        platform: "linux".to_string(),
        user_agent: "oarchat-test".to_string(),
        ip: Some("127.0.0.1".to_string()),
    };

    // Hammer concurrent refresh rotation vs password change (which locks
    // `users FOR UPDATE` then revokes all `user_sessions`) and session creation
    // overflow across 20 rounds. Because every path obeys `users -> user_sessions`,
    // Postgres must never abort with a deadlock (`40P01` / ApiError::Internal).
    for round in 0..20 {
        let (tv, pwd_hash): (i32, String) =
            sqlx::query_as("SELECT token_version, password_hash FROM users WHERE id = $1")
                .bind(fx.user1)
                .fetch_one(&pool)
                .await
                .unwrap();
        let issued = crate::auth::create_session_for_state(&state, fx.user1, tv, &meta)
            .await
            .unwrap();
        let next_hash = format!("$argon2-test-hash-round-{round}");
        let attempt = format!("race-attempt-{round}");

        let snap = state.runtime.load();
        let (rot_res, pwd_res, create_res) = tokio::join!(
            crate::auth::rotate_refresh_session(
                &state,
                &issued.refresh_token,
                Some(&attempt),
                &meta,
            ),
            db::change_password(
                &pool,
                fx.user1,
                tv,
                &pwd_hash,
                &next_hash,
                None,
                &snap.active_jwt_secret,
                crate::auth::access_token_ttl_seconds(&snap),
                snap.auth.refresh_token_ttl_days,
                snap.auth.refresh_token_sliding,
                &meta,
            ),
            crate::auth::create_session_for_state(&state, fx.user1, tv, &meta),
        );

        match rot_res {
            Ok(_) | Err(ApiError::Unauthorized) => {}
            Err(other) => panic!("unexpected refresh error on round {round}: {other:?}"),
        }
        assert!(
            pwd_res.is_ok(),
            "change_password must not deadlock on round {round}: {pwd_res:?}"
        );
        match create_res {
            Ok(_) | Err(ApiError::Unauthorized) => {}
            Err(other) => {
                panic!("create_session_for_state must not deadlock on round {round}: {other:?}")
            }
        }
    }

    // Also push past MAX_ACTIVE_SESSIONS_PER_USER while rotating an existing
    // session concurrently to verify overflow eviction obeys the same lock order.
    let current_tv: i32 = sqlx::query_scalar("SELECT token_version FROM users WHERE id = $1")
        .bind(fx.user1)
        .fetch_one(&pool)
        .await
        .unwrap();
    let mut rts = Vec::new();
    for _ in 0..(crate::auth::MAX_ACTIVE_SESSIONS_PER_USER + 2) {
        let s = crate::auth::create_session_for_state(&state, fx.user1, current_tv, &meta)
            .await
            .unwrap();
        rts.push(s.refresh_token);
    }
    let hot_rt = rts.last().unwrap().clone();
    let (r1, c1, c2) = tokio::join!(
        crate::auth::rotate_refresh_session(&state, &hot_rt, Some("overflow-race-1"), &meta),
        crate::auth::create_session_for_state(&state, fx.user1, current_tv, &meta),
        crate::auth::create_session_for_state(&state, fx.user1, current_tv, &meta),
    );
    if let Err(err) = r1 {
        panic!("hot session refresh failed under overflow: {err:?}");
    }
    if let Err(err) = c1 {
        panic!("overflow session create #1 deadlocked: {err:?}");
    }
    if let Err(err) = c2 {
        panic!("overflow session create #2 deadlocked: {err:?}");
    }
}

#[tokio::test]
async fn idempotency_window_24h_recovery_and_post_window_non_revoking_reauth() {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message as WsMsg;

    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let dir = tempfile::tempdir().unwrap();
    let (hub, _) = tokio::sync::broadcast::channel(64);
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let secret = "integration-test-jwt-secret-32chars!!".to_string();
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret,
        hub,
        std::sync::Arc::new(LocalStorage::new(dir.path().to_path_buf())),
        "http://127.0.0.1:8091".to_string(),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let app = crate::api::router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });

    let http = reqwest::Client::new();
    let off_otp =
        crate::email_tokens::seed_register_otp_for_test(&pool, "offline-24h@example.com").await;
    let reg: crate::models::AuthResponse = http
        .post(format!("http://{addr}/v1/auth/register"))
        .json(&json!({
            "email": "offline-24h@example.com",
            "password": "strong-password-123",
            "display_name": "Offline Alice",
            "device_name": "MacBook",
            "platform": "macos",
            "verification_code": off_otp
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // Rotate RT1 -> RT2 with attempt_id.
    let rot2: crate::models::RefreshTokenResponse = http
        .post(format!("http://{addr}/v1/auth/refresh"))
        .json(&json!({
            "refresh_token": reg.refresh_token,
            "attempt_id": "attempt-offline-24h"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // 1. Offline for 2 hours (> old 5-min window, within 24h window): same
    //    (RT1, attempt_id) recovers RT2 cleanly with HTTP 200.
    sqlx::query(
        "UPDATE user_sessions
         SET previous_rotated_at = now() - interval '2 hours'
         WHERE id = $1",
    )
    .bind(reg.session_id)
    .execute(&pool)
    .await
    .unwrap();

    let rec_2h = http
        .post(format!("http://{addr}/v1/auth/refresh"))
        .json(&json!({
            "refresh_token": reg.refresh_token,
            "attempt_id": "attempt-offline-24h"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(rec_2h.status(), 200);
    let rec_2h_body: crate::models::RefreshTokenResponse = rec_2h.json().await.unwrap();
    assert_eq!(rec_2h_body.refresh_token, rot2.refresh_token);

    // Connect a live WS on AT2 before testing >24h post-window behavior.
    let (mut ws, _) = tokio_tungstenite::connect_async(ws_bearer_req(addr, &rot2.token))
        .await
        .unwrap();
    let _ = ws.next().await.unwrap().unwrap(); // hello

    // 2. Offline for 25 hours (> 24h idempotency window): same (RT1, attempt_id)
    //    returns 401 `refresh_reauth_required` WITHOUT revoking the live
    //    session or broadcasting `session.revoked(refresh_token_reused)`.
    sqlx::query(
        "UPDATE user_sessions
         SET previous_rotated_at = now() - interval '25 hours'
         WHERE id = $1",
    )
    .bind(reg.session_id)
    .execute(&pool)
    .await
    .unwrap();

    let expired_win = http
        .post(format!("http://{addr}/v1/auth/refresh"))
        .json(&json!({
            "refresh_token": reg.refresh_token,
            "attempt_id": "attempt-offline-24h"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(expired_win.status(), 401);
    let expired_body: serde_json::Value = expired_win.json().await.unwrap();
    assert_eq!(expired_body["code"], "refresh_reauth_required");

    // Verify ciphertext scrubbed AND session still alive (NOT revoked).
    let (revoked_at, enc_blob): (Option<chrono::DateTime<chrono::Utc>>, Option<Vec<u8>>) =
        sqlx::query_as(
            "SELECT revoked_at, previous_rotation_result_enc
             FROM user_sessions
             WHERE id = $1",
        )
        .bind(reg.session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(
        revoked_at.is_none(),
        "post-window matching attempt must NOT revoke live session"
    );
    assert!(
        enc_blob.is_none(),
        "expired cached ciphertext must be scrubbed"
    );

    // No session.revoked event should arrive on the live WS.
    let ws_ev = tokio::time::timeout(std::time::Duration::from_millis(250), ws.next()).await;
    if let Ok(Some(Ok(WsMsg::Text(frame)))) = ws_ev {
        let ev: serde_json::Value = serde_json::from_str(&frame).unwrap();
        assert_ne!(ev["type"], "session.revoked");
    }

    // Live AT2 and RT2 still work!
    let me_still_ok = http
        .get(format!("http://{addr}/v1/me"))
        .bearer_auth(&rot2.token)
        .send()
        .await
        .unwrap();
    assert_eq!(me_still_ok.status(), 200);

    let rot3 = http
        .post(format!("http://{addr}/v1/auth/refresh"))
        .json(&json!({
            "refresh_token": rot2.refresh_token,
            "attempt_id": "attempt-rot3"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(rot3.status(), 200);

    // 3. Wrong attempt_id within 2 hours STILL triggers reuse detection and revokes!
    let off_b_otp =
        crate::email_tokens::seed_register_otp_for_test(&pool, "offline-attacker@example.com")
            .await;
    let reg_b: crate::models::AuthResponse = http
        .post(format!("http://{addr}/v1/auth/register"))
        .json(&json!({
            "email": "offline-attacker@example.com",
            "password": "strong-password-123",
            "display_name": "Attacker Target",
            "device_name": "iPhone",
            "platform": "ios",
            "verification_code": off_b_otp
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let _ = http
        .post(format!("http://{addr}/v1/auth/refresh"))
        .json(&json!({
            "refresh_token": reg_b.refresh_token,
            "attempt_id": "attempt-legit"
        }))
        .send()
        .await
        .unwrap();
    sqlx::query(
        "UPDATE user_sessions
         SET previous_rotated_at = now() - interval '2 hours'
         WHERE id = $1",
    )
    .bind(reg_b.session_id)
    .execute(&pool)
    .await
    .unwrap();
    let evil_resp = http
        .post(format!("http://{addr}/v1/auth/refresh"))
        .json(&json!({
            "refresh_token": reg_b.refresh_token,
            "attempt_id": "attempt-stolen-wrong"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(evil_resp.status(), 401);
    let b_revoked: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT revoked_at FROM user_sessions WHERE id = $1")
            .bind(reg_b.session_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(b_revoked.is_some());

    server.abort();
}

#[tokio::test]
async fn change_password_atomic_session_liveness_and_create_session_state_checks() {
    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let dir = tempfile::tempdir().unwrap();
    let (hub, _) = tokio::sync::broadcast::channel(32);
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let secret = "b1-test-jwt-secret-32chars-minimum!".to_string();
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret.clone(),
        hub,
        std::sync::Arc::new(LocalStorage::new(dir.path().to_path_buf())),
        "http://127.0.0.1:8091".to_string(),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let meta = crate::auth::SessionMetadata {
        device_name: "Test Mac".to_string(),
        platform: "macos".to_string(),
        user_agent: "b1-test".to_string(),
        ip: Some("127.0.0.1".to_string()),
    };

    let (orig_tv, orig_hash) = db::user_credentials_for_change(&pool, fx.user1)
        .await
        .unwrap()
        .unwrap();

    // 1. A caller session revoked concurrently (before db::change_password acquires
    //    its transaction lock) must be rejected atomically without modifying the
    //    password or bumping token_version.
    let revoked_session = crate::auth::create_session_for_state(&state, fx.user1, orig_tv, &meta)
        .await
        .unwrap();
    sqlx::query("UPDATE user_sessions SET revoked_at = now() WHERE id = $1")
        .bind(revoked_session.session_id)
        .execute(&pool)
        .await
        .unwrap();
    let new_hash = crate::auth::hash_password("new-strong-password-1").unwrap();
    let err = db::change_password(
        &pool,
        fx.user1,
        orig_tv,
        &orig_hash,
        &new_hash,
        Some(revoked_session.session_id),
        &secret,
        3600,
        30,
        true,
        &meta,
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ApiError::Unauthorized));

    // 2. An expired caller session must also be rejected atomically.
    let expired_session = crate::auth::create_session_for_state(&state, fx.user1, orig_tv, &meta)
        .await
        .unwrap();
    sqlx::query("UPDATE user_sessions SET expires_at = now() - interval '5 minutes' WHERE id = $1")
        .bind(expired_session.session_id)
        .execute(&pool)
        .await
        .unwrap();
    let err = db::change_password(
        &pool,
        fx.user1,
        orig_tv,
        &orig_hash,
        &new_hash,
        Some(expired_session.session_id),
        &secret,
        3600,
        30,
        true,
        &meta,
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ApiError::Unauthorized));

    // Password and token_version remain untouched after both rejected attempts.
    let (tv_after_reject, hash_after_reject) = db::user_credentials_for_change(&pool, fx.user1)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(tv_after_reject, orig_tv);
    assert_eq!(hash_after_reject, orig_hash);

    // 3. A live caller session succeeds atomically: bumps token_version, revokes
    //    the caller's old session, and issues a new active session in one tx.
    let live_session = crate::auth::create_session_for_state(&state, fx.user1, orig_tv, &meta)
        .await
        .unwrap();
    let (new_tv, issued) = db::change_password(
        &pool,
        fx.user1,
        orig_tv,
        &orig_hash,
        &new_hash,
        Some(live_session.session_id),
        &secret,
        3600,
        30,
        true,
        &meta,
    )
    .await
    .unwrap();
    assert_eq!(new_tv, orig_tv + 1);
    assert_ne!(issued.session_id, live_session.session_id);
    let old_revoked: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT revoked_at FROM user_sessions WHERE id = $1")
            .bind(live_session.session_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(old_revoked.is_some());
    let new_revoked: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT revoked_at FROM user_sessions WHERE id = $1")
            .bind(issued.session_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(new_revoked.is_none());

    // 4. create_session_for_state rejects stale token_version, non-existent users,
    //    and deactivated users.
    let stale_tv_err = crate::auth::create_session_for_state(&state, fx.user1, orig_tv, &meta)
        .await
        .unwrap_err();
    assert!(matches!(stale_tv_err, ApiError::Unauthorized));

    let missing_user_err = crate::auth::create_session_for_state(&state, Uuid::new_v4(), 0, &meta)
        .await
        .unwrap_err();
    assert!(matches!(missing_user_err, ApiError::Unauthorized));

    sqlx::query("UPDATE users SET deactivated_at = now() WHERE id = $1")
        .bind(fx.user1)
        .execute(&pool)
        .await
        .unwrap();
    let deactivated_err = crate::auth::create_session_for_state(&state, fx.user1, new_tv, &meta)
        .await
        .unwrap_err();
    assert!(matches!(deactivated_err, ApiError::Unauthorized));
}

#[tokio::test]
async fn logout_rotated_refresh_token_idempotency_and_cross_session_guard() {
    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let dir = tempfile::tempdir().unwrap();
    let (hub, _) = tokio::sync::broadcast::channel(64);
    let mut hub_rx = hub.subscribe();
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let secret = "b2-logout-test-jwt-secret-32chars!!".to_string();
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret,
        hub,
        std::sync::Arc::new(LocalStorage::new(dir.path().to_path_buf())),
        "http://127.0.0.1:8091".to_string(),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let app = crate::api::router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });

    let http = reqwest::Client::new();
    let b2_otp =
        crate::email_tokens::seed_register_otp_for_test(&pool, "b2-logout@example.com").await;
    let reg: crate::models::AuthResponse = http
        .post(format!("http://{addr}/v1/auth/register"))
        .json(&json!({
            "email": "b2-logout@example.com",
            "password": "strong-password-123",
            "display_name": "Logout Alice",
            "device_name": "iPhone",
            "platform": "ios",
            "verification_code": b2_otp
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // Bind a push device to session 1.
    sqlx::query(
        "INSERT INTO push_devices (
             user_id, platform, provider, token, environment, bundle_id,
             session_id, session_token_hash, session_token_version,
             session_expires_at, session_jwt_kid, session_issued_at
         )
         VALUES ($1, 'ios', 'apns', 'apns-token-b2-1', 'sandbox', 'com.oarchat.app',
                 $2, $3, 0, now() + interval '7 days', 'kid_initial', now())",
    )
    .bind(reg.user.id)
    .bind(reg.session_id)
    .bind(crate::auth::token_sha256(&reg.token))
    .execute(&pool)
    .await
    .unwrap();

    // Rotate RT1 -> RT2 so RT1 now lives only in `user_session_rotated_tokens`.
    let rot2: crate::models::RefreshTokenResponse = http
        .post(format!("http://{addr}/v1/auth/refresh"))
        .json(&json!({
            "refresh_token": reg.refresh_token,
            "attempt_id": "b2-rotate-1"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_ne!(rot2.refresh_token, reg.refresh_token);

    // 1. Logout WITHOUT Bearer using the rotated RT1 (simulating dropped HTTP 200
    //    on refresh + expired access token) must revoke the session and delete its
    //    push_devices row.
    let logout_resp = http
        .post(format!("http://{addr}/v1/auth/logout"))
        .json(&json!({ "refresh_token": reg.refresh_token }))
        .send()
        .await
        .unwrap();
    assert_eq!(logout_resp.status(), 200);

    let s1_revoked: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT revoked_at FROM user_sessions WHERE id = $1")
            .bind(reg.session_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(s1_revoked.is_some());
    let push_remaining: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM push_devices WHERE session_id = $1")
            .bind(reg.session_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(push_remaining, 0);

    let ev = tokio::time::timeout(std::time::Duration::from_secs(2), hub_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ev["type"], "session.revoked");
    assert_eq!(ev["session_id"], reg.session_id.to_string());
    assert_eq!(ev["reason"], "logged_out");

    // 2. Replaying logout with the already-revoked refresh token must return 401
    //    and must NOT write another auth.logout audit log entry.
    let audit_before: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_logs WHERE actor_id = $1 AND action = 'auth.logout'",
    )
    .bind(reg.user.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let replay_resp = http
        .post(format!("http://{addr}/v1/auth/logout"))
        .json(&json!({ "refresh_token": reg.refresh_token }))
        .send()
        .await
        .unwrap();
    assert_eq!(replay_resp.status(), 401);
    let audit_after: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_logs WHERE actor_id = $1 AND action = 'auth.logout'",
    )
    .bind(reg.user.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(audit_after, audit_before);

    // 3. Cross-session guard: logging out with Bearer from S2 and refresh_token
    //    from S3 must revoke S2 ONLY and leave S3 alive.
    let s2: crate::models::AuthResponse = http
        .post(format!("http://{addr}/v1/auth/login"))
        .json(&json!({
            "email": "b2-logout@example.com",
            "password": "strong-password-123",
            "device_name": "Device 2",
            "platform": "macos"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let s3: crate::models::AuthResponse = http
        .post(format!("http://{addr}/v1/auth/login"))
        .json(&json!({
            "email": "b2-logout@example.com",
            "password": "strong-password-123",
            "device_name": "Device 3",
            "platform": "web"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let cross_resp = http
        .post(format!("http://{addr}/v1/auth/logout"))
        .bearer_auth(&s2.token)
        .json(&json!({ "refresh_token": s3.refresh_token }))
        .send()
        .await
        .unwrap();
    assert_eq!(cross_resp.status(), 200);

    let s2_revoked: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT revoked_at FROM user_sessions WHERE id = $1")
            .bind(s2.session_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let s3_revoked: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT revoked_at FROM user_sessions WHERE id = $1")
            .bind(s3.session_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(s2_revoked.is_some(), "Bearer session S2 must be revoked");
    assert!(
        s3_revoked.is_none(),
        "mismatched refresh_token session S3 must not be silently revoked"
    );

    server.abort();
}

#[tokio::test]
async fn idempotency_replay_remints_access_token_after_jwt_key_retirement() {
    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let dir = tempfile::tempdir().unwrap();
    let (hub, _) = tokio::sync::broadcast::channel(32);
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let old_secret = "b3-old-jwt-secret-32chars-minimum!!".to_string();
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        old_secret,
        hub,
        std::sync::Arc::new(LocalStorage::new(dir.path().to_path_buf())),
        "http://127.0.0.1:8091".to_string(),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let app = crate::api::router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });

    let http = reqwest::Client::new();
    let b3_otp =
        crate::email_tokens::seed_register_otp_for_test(&pool, "b3-jwt-retire@example.com").await;
    let reg: crate::models::AuthResponse = http
        .post(format!("http://{addr}/v1/auth/register"))
        .json(&json!({
            "email": "b3-jwt-retire@example.com",
            "password": "strong-password-123",
            "display_name": "Retire Bob",
            "device_name": "Mac",
            "platform": "macos",
            "verification_code": b3_otp
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // Rotate RT1 -> RT2 under the old JWT secret.
    let rot1: crate::models::RefreshTokenResponse = http
        .post(format!("http://{addr}/v1/auth/refresh"))
        .json(&json!({
            "refresh_token": reg.refresh_token,
            "attempt_id": "b3-attempt-retire"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // Simulate operator rotating to a new active JWT key AND retiring the old key
    // immediately (`previous_jwt_secret = None`), while the cached access token's
    // `expires_at` is still ~1 hour in the future.
    let mut next_snap = (**state.runtime.load()).clone();
    next_snap.active_jwt_secret = "b3-new-jwt-secret-32chars-minimum!!".to_string();
    next_snap.previous_jwt_secret = None;
    next_snap.auth.active_jwt_kid = "kid_rotated".to_string();
    next_snap.auth.prev_jwt_kid = None;
    next_snap.auth.prev_jwt_expires_at = None;
    state.runtime.store(std::sync::Arc::new(next_snap));

    // Old cached access token is now rejected by the server.
    assert!(
        crate::auth::decode_token_for_state(&state, &rot1.token).is_err(),
        "retired-key token must no longer decode"
    );

    // Replaying the same (RT1, attempt_id) must keep RT2 idempotent while
    // re-minting a fresh access token signed by the new active key.
    let replay: crate::models::RefreshTokenResponse = http
        .post(format!("http://{addr}/v1/auth/refresh"))
        .json(&json!({
            "refresh_token": reg.refresh_token,
            "attempt_id": "b3-attempt-retire"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(replay.refresh_token, rot1.refresh_token);
    assert_ne!(replay.token, rot1.token);
    assert!(
        crate::auth::decode_token_for_state(&state, &replay.token).is_ok(),
        "re-minted access token must validate under the new active JWT key"
    );

    server.abort();
}

#[tokio::test]
async fn session_limit_eviction_prefers_expired_and_publishes_ws_revoked() {
    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let dir = tempfile::tempdir().unwrap();
    let (hub, _) = tokio::sync::broadcast::channel(128);
    let mut hub_rx = hub.subscribe();
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let secret = "b4-evict-test-jwt-secret-32chars!!!".to_string();
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret,
        hub,
        std::sync::Arc::new(LocalStorage::new(dir.path().to_path_buf())),
        "http://127.0.0.1:8091".to_string(),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let meta = crate::auth::SessionMetadata {
        device_name: "Device".to_string(),
        platform: "macos".to_string(),
        user_agent: "b4-test".to_string(),
        ip: Some("127.0.0.1".to_string()),
    };

    // Create MAX_ACTIVE_SESSIONS_PER_USER sessions.
    let mut sessions = Vec::new();
    for i in 0..crate::auth::MAX_ACTIVE_SESSIONS_PER_USER {
        let s = crate::auth::create_session_for_state(&state, fx.user1, 0, &meta)
            .await
            .unwrap();
        // Give each session a distinct monotonically increasing last_used_at.
        sqlx::query(
            "UPDATE user_sessions
             SET last_used_at = now() - (($2::bigint) * interval '1 minute')
             WHERE id = $1",
        )
        .bind(s.session_id)
        .bind((crate::auth::MAX_ACTIVE_SESSIONS_PER_USER - i) + 10)
        .execute(&pool)
        .await
        .unwrap();
        sessions.push(s);
    }

    // Make the MOST recently used session expired (unrevoked) so we verify
    // overflow eviction chooses it BEFORE the oldest live session `sessions[0]`.
    let expired_newest = sessions.last().unwrap().session_id;
    let oldest_live = sessions[0].session_id;
    sqlx::query("UPDATE user_sessions SET expires_at = now() - interval '1 hour' WHERE id = $1")
        .bind(expired_newest)
        .execute(&pool)
        .await
        .unwrap();

    let extra_1 = crate::auth::create_session_for_state(&state, fx.user1, 0, &meta)
        .await
        .unwrap();
    assert_eq!(extra_1.evicted_session_ids, vec![expired_newest]);
    let oldest_still_alive: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT revoked_at FROM user_sessions WHERE id = $1")
            .bind(oldest_live)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        oldest_still_alive.is_none(),
        "oldest live session must survive when an expired unrevoked session can be evicted first"
    );

    let ev1 = tokio::time::timeout(std::time::Duration::from_secs(2), hub_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ev1["type"], "session.revoked");
    assert_eq!(ev1["target_user_id"], fx.user1.to_string());
    assert_eq!(ev1["session_id"], expired_newest.to_string());
    assert_eq!(ev1["reason"], "session_limit_exceeded");

    // Now all MAX_ACTIVE_SESSIONS_PER_USER rows are live; adding one more must
    // evict `oldest_live` and broadcast `session.revoked(session_limit_exceeded)`.
    let extra_2 = crate::auth::create_session_for_state(&state, fx.user1, 0, &meta)
        .await
        .unwrap();
    assert_eq!(extra_2.evicted_session_ids, vec![oldest_live]);
    let oldest_revoked: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT revoked_at FROM user_sessions WHERE id = $1")
            .bind(oldest_live)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(oldest_revoked.is_some());

    let ev2 = tokio::time::timeout(std::time::Duration::from_secs(2), hub_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ev2["type"], "session.revoked");
    assert_eq!(ev2["target_user_id"], fx.user1.to_string());
    assert_eq!(ev2["session_id"], oldest_live.to_string());
    assert_eq!(ev2["reason"], "session_limit_exceeded");
}

#[tokio::test]
async fn password_change_email_otp_full_lifecycle_and_security_notice() {
    #[derive(Default)]
    struct HtmlRecordingMailer {
        messages: std::sync::Mutex<Vec<(String, String, String, String)>>,
    }

    #[async_trait::async_trait]
    impl crate::email_tokens::Mailer for HtmlRecordingMailer {
        async fn send(&self, to: &str, subject: &str, body: &str) -> anyhow::Result<()> {
            self.messages.lock().unwrap().push((
                to.to_string(),
                subject.to_string(),
                body.to_string(),
                String::new(),
            ));
            Ok(())
        }

        async fn send_html(
            &self,
            to: &str,
            subject: &str,
            text: &str,
            html: &str,
        ) -> anyhow::Result<()> {
            self.messages.lock().unwrap().push((
                to.to_string(),
                subject.to_string(),
                text.to_string(),
                html.to_string(),
            ));
            Ok(())
        }
    }

    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let mailer = HtmlRecordingMailer::default();

    // 1. Unverified email is rejected before issuing any OTP.
    sqlx::query("UPDATE users SET email_verified = false WHERE id = $1")
        .bind(fx.user1)
        .execute(&pool)
        .await
        .unwrap();
    let unverified_err =
        crate::email_tokens::request_password_change_code(&pool, &mailer, fx.user1)
            .await
            .unwrap_err();
    assert!(matches!(
        unverified_err,
        ApiError::BadRequest {
            code: "email_not_verified",
            ..
        }
    ));

    // 1b. Pasting full verification email link succeeds in verify_email_token.
    let (verify_tok, _) =
        crate::email_tokens::create_token(&pool, fx.user1, "verify", chrono::Duration::hours(24))
            .await
            .unwrap();
    let pasted_verify_url = format!("https://oarchat.com/#/verify?token={verify_tok}");
    assert_eq!(
        crate::email_tokens::verify_email_token(&pool, &pasted_verify_url)
            .await
            .unwrap(),
        fx.user1
    );

    // 1c. OAuth-only passwordless accounts are rejected cleanly before sending any OTP.
    let original_hash: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id = $1")
        .bind(fx.user1)
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE users SET password_hash = '!oauth' WHERE id = $1")
        .bind(fx.user1)
        .execute(&pool)
        .await
        .unwrap();
    let oauth_err = crate::email_tokens::request_password_change_code(&pool, &mailer, fx.user1)
        .await
        .unwrap_err();
    assert!(matches!(
        oauth_err,
        ApiError::BadRequest {
            code: "password_not_set",
            ..
        }
    ));
    sqlx::query("UPDATE users SET password_hash = $2 WHERE id = $1")
        .bind(fx.user1)
        .bind(&original_hash)
        .execute(&pool)
        .await
        .unwrap();

    // 2. Verify delivery failure cleans up token without cooldown lock.
    let fail_err =
        crate::email_tokens::request_password_change_code(&pool, &FailingMailer, fx.user1)
            .await
            .unwrap_err();
    assert!(matches!(
        fail_err,
        ApiError::BadRequest {
            code: "mail_delivery_failed",
            ..
        }
    ));

    // 3. Successful OTP request sends both Tide Slate HTML & plain-text, and activates 60s cooldown.
    let res = crate::email_tokens::request_password_change_code(&pool, &mailer, fx.user1)
        .await
        .unwrap();
    assert_eq!(res.cooldown_seconds, 60);
    assert_eq!(res.expires_in_seconds, 600);
    let cooldown_err = crate::email_tokens::request_password_change_code(&pool, &mailer, fx.user1)
        .await
        .unwrap_err();
    assert!(matches!(
        cooldown_err,
        ApiError::BadRequest {
            code: "verification_code_cooldown",
            ..
        }
    ));

    let (to, subject, text, html) = mailer.messages.lock().unwrap().pop().unwrap();
    assert_eq!(to, res.email);
    assert!(subject.contains("修改密码安全验证码"));
    assert!(html.contains("#2B5B84"));
    assert!(html.contains("确认修改登录密码"));
    let code = text.lines().last().unwrap().trim().to_string();
    assert_eq!(code.len(), 6);
    assert!(code.bytes().all(|b| b.is_ascii_digit()));

    // 4. 5 wrong OTP guesses burn the token cleanly.
    let wrong_code = if code == "000000" { "111111" } else { "000000" };
    for attempt in 1..=4 {
        let err = crate::email_tokens::precheck_password_change_otp(&pool, fx.user1, wrong_code)
            .await
            .unwrap_err();
        assert!(
            matches!(
                err,
                ApiError::BadRequest {
                    code: "verification_code_invalid",
                    ..
                }
            ),
            "attempt {attempt} expected verification_code_invalid, got {err:?}"
        );
    }
    let fifth_err = crate::email_tokens::precheck_password_change_otp(&pool, fx.user1, wrong_code)
        .await
        .unwrap_err();
    assert!(matches!(
        fifth_err,
        ApiError::BadRequest {
            code: "verification_code_expired",
            ..
        }
    ));
    // Even the real code must now fail because the token was burned on attempt 5.
    assert!(
        crate::email_tokens::precheck_password_change_otp(&pool, fx.user1, &code)
            .await
            .is_err()
    );

    // 5. Issue a fresh OTP (backdate prior row to clear cooldown), change password atomically, and verify single-use + notice mail.
    sqlx::query(
        "UPDATE email_tokens SET created_at = now() - interval '2 minutes' WHERE user_id = $1 AND kind = 'password_change'",
    )
    .bind(fx.user1)
    .execute(&pool)
    .await
    .unwrap();
    crate::email_tokens::request_password_change_code(&pool, &mailer, fx.user1)
        .await
        .unwrap();
    let (_, _, fresh_text, _) = mailer.messages.lock().unwrap().pop().unwrap();
    let fresh_code = fresh_text.lines().last().unwrap().trim().to_string();

    let old_hash = crate::auth::hash_password("old-pass-123").unwrap();
    sqlx::query("UPDATE users SET password_hash = $2 WHERE id = $1")
        .bind(fx.user1)
        .bind(&old_hash)
        .execute(&pool)
        .await
        .unwrap();
    let (tv, stored_hash) = crate::db::user_credentials_for_change(&pool, fx.user1)
        .await
        .unwrap()
        .unwrap();
    let otp_id = crate::email_tokens::precheck_password_change_otp(&pool, fx.user1, &fresh_code)
        .await
        .unwrap();
    let new_hash = crate::auth::hash_password("new-pass-456").unwrap();
    let meta = crate::auth::SessionMetadata {
        device_name: "iPhone".to_string(),
        platform: "ios".to_string(),
        ip: Some("127.0.0.1".to_string()),
        user_agent: "OarChat-Test".to_string(),
    };
    let (next_tv, _issued) = crate::db::change_password_with_otp(
        &pool,
        fx.user1,
        tv,
        &stored_hash,
        &new_hash,
        otp_id,
        &fresh_code,
        None,
        "test-jwt-secret-at-least-32-bytes-long!!",
        3600,
        30,
        true,
        &meta,
    )
    .await
    .unwrap();
    assert_eq!(next_tv, tv + 1);
    // Reusing the same OTP must fail.
    assert!(
        crate::email_tokens::precheck_password_change_otp(&pool, fx.user1, &fresh_code)
            .await
            .is_err()
    );

    // 6. Enqueue and process the post-change emerald security notice email.
    crate::email_tokens::enqueue_password_changed_notice(
        &pool,
        fx.user1,
        "https://oarchat.com",
        "email_otp",
        "iPhone · iOS (127.0.0.1)",
        10_000,
    )
    .await
    .unwrap();
    let processed = crate::email_tokens::process_mail_outbox_batch(&pool, &mailer)
        .await
        .unwrap();
    assert_eq!(processed, 1);
    let (_, notice_subject, notice_text, notice_html) =
        mailer.messages.lock().unwrap().pop().unwrap();
    assert!(notice_subject.contains("你的登录密码已修改"));
    assert!(notice_text.contains("邮箱验证码修改"));
    assert!(notice_html.contains("#1F7A4C"));
    assert!(notice_html.contains("iPhone · iOS (127.0.0.1)"));
}

#[tokio::test]
async fn avatar_update_broadcasts_profile_event_and_reclaims_superseded_files() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message as WsMsg;

    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, false).await;

    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let (hub, _) = tokio::sync::broadcast::channel(256);
    let dir = tempfile::tempdir().unwrap();
    let storage = std::sync::Arc::new(LocalStorage::new(dir.path().to_path_buf()));
    let secret = "avatar-broadcast-test-secret-32chars!!".to_string();
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret.clone(),
        hub,
        storage,
        "http://127.0.0.1:8091".to_string(),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let app = crate::api::router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });

    let token_alice = crate::auth::issue_token(&secret, fx.user1, 0).unwrap();
    let token_bob = crate::auth::issue_token(&secret, fx.user2, 0).unwrap();
    let outsider = add_test_user(&pool).await;
    let token_outsider = crate::auth::issue_token(&secret, outsider, 0).unwrap();

    let (mut ws_bob, _) = tokio_tungstenite::connect_async(ws_bearer_req(addr, &token_bob))
        .await
        .unwrap();
    let bob_hello: serde_json::Value =
        serde_json::from_str(&ws_bob.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();
    assert_eq!(bob_hello["type"], "hello");

    let (mut ws_outsider, _) =
        tokio_tungstenite::connect_async(ws_bearer_req(addr, &token_outsider))
            .await
            .unwrap();
    let outsider_hello: serde_json::Value = serde_json::from_str(
        &ws_outsider
            .next()
            .await
            .unwrap()
            .unwrap()
            .into_text()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(outsider_hello["type"], "hello");

    let avatar_a = Uuid::new_v4();
    let avatar_b = Uuid::new_v4();
    let avatar_shared = Uuid::new_v4();
    let ordinary_file = Uuid::new_v4();
    for (fid, name, purpose) in [
        (avatar_a, "avatar-a.png", files::FILE_PURPOSE_AVATAR),
        (avatar_b, "avatar-b.png", files::FILE_PURPOSE_AVATAR),
        (
            avatar_shared,
            "avatar-shared.png",
            files::FILE_PURPOSE_AVATAR,
        ),
        (
            ordinary_file,
            "files-center-photo.png",
            files::FILE_PURPOSE_ATTACHMENT,
        ),
    ] {
        sqlx::query(
            "INSERT INTO files
             (id, workspace_id, uploader_id, object_key, name, mime, size, checksum, uploaded_at, purpose)
             VALUES ($1, $2, $3, $4, $5, 'image/png', 1024, 'sha256', now(), $6)",
        )
        .bind(fid)
        .bind(fx.workspace)
        .bind(fx.user1)
        .bind(format!("avatars/{fid}.png"))
        .bind(name)
        .bind(purpose)
        .execute(&pool)
        .await
        .unwrap();
    }
    // Attach avatar_shared to a live chat message so clearing the avatar must NOT delete it.
    let (_msg, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": "shared image",
            "attachments": [{
                "file_id": avatar_shared,
                "name": "avatar-shared.png",
                "mime": "image/png",
                "size": 1024
            }]
        }),
        None,
    )
    .await
    .unwrap();

    let http = reqwest::Client::new();
    async fn next_profile_event(
        ws: &mut tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
    ) -> Option<serde_json::Value> {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Some(Ok(WsMsg::Text(frame)))) =
                tokio::time::timeout(std::time::Duration::from_millis(250), ws.next()).await
            {
                let ev: serde_json::Value = serde_json::from_str(&frame).unwrap();
                if ev["type"] == "user.profile_updated" {
                    return Some(ev);
                }
            }
        }
        None
    }

    // 1. Set avatar_a -> Bob gets user.profile_updated; outsider does not.
    let resp1 = http
        .patch(format!("http://{addr}/v1/me"))
        .bearer_auth(&token_alice)
        .json(&json!({ "avatar_file_id": avatar_a }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp1.status(), 200);

    let ev1 = next_profile_event(&mut ws_bob)
        .await
        .expect("workspace teammate must receive user.profile_updated");
    assert_eq!(ev1["workspace_id"], fx.workspace.to_string());
    assert_eq!(ev1["user_id"], fx.user1.to_string());
    assert_eq!(ev1["avatar_file_id"], avatar_a.to_string());
    let pv1 = ev1["profile_version"]
        .as_i64()
        .expect("profile_version must be present on user.profile_updated");
    assert!(pv1 >= 1);

    let outsider_ev =
        tokio::time::timeout(std::time::Duration::from_millis(300), ws_outsider.next()).await;
    assert!(
        outsider_ev.is_err(),
        "outsider must never receive workspace user.profile_updated"
    );

    // 2. Replace avatar_a -> avatar_b: Bob gets update, and superseded avatar_a is
    //    reclaimed from `files` (cannot leak into workspace files center) + queued for deletion.
    let resp2 = http
        .patch(format!("http://{addr}/v1/me"))
        .bearer_auth(&token_alice)
        .json(&json!({ "avatar_file_id": avatar_b }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp2.status(), 200);
    let ev2 = next_profile_event(&mut ws_bob)
        .await
        .expect("teammate must receive avatar replacement event");
    assert_eq!(ev2["avatar_file_id"], avatar_b.to_string());
    let pv2 = ev2["profile_version"].as_i64().unwrap();
    assert!(pv2 > pv1, "profile_version must increase monotonically");

    let (avatar_a_exists,): (bool,) =
        sqlx::query_as("SELECT EXISTS(SELECT 1 FROM files WHERE id = $1)")
            .bind(avatar_a)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        !avatar_a_exists,
        "superseded unreferenced avatar row must be deleted from files"
    );
    let (avatar_a_queued,): (bool,) = sqlx::query_as(
        "SELECT EXISTS(SELECT 1 FROM deleted_storage_objects WHERE file_id = $1 AND object_key = $2)",
    )
    .bind(avatar_a)
    .bind(format!("avatars/{avatar_a}.png"))
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        avatar_a_queued,
        "superseded avatar storage key must be queued for cleanup"
    );
    let listed_files = files::list_workspace_files(&pool, fx.workspace, fx.user1)
        .await
        .unwrap();
    assert!(
        listed_files
            .iter()
            .all(|f| f.id != avatar_a && f.id != avatar_b),
        "neither superseded nor active avatar should appear in workspace Files Center"
    );

    // 3. Switch to avatar_shared (reclaims avatar_b) then clear avatar:
    //    Bob receives avatar_file_id = null, while avatar_shared stays in `files`
    //    because a live message still references it.
    let resp3 = http
        .patch(format!("http://{addr}/v1/me"))
        .bearer_auth(&token_alice)
        .json(&json!({ "avatar_file_id": avatar_shared }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp3.status(), 200);
    let _ = next_profile_event(&mut ws_bob).await.unwrap();

    let resp4 = http
        .patch(format!("http://{addr}/v1/me"))
        .bearer_auth(&token_alice)
        .json(&json!({ "avatar_file_id": null }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp4.status(), 200);
    let ev4 = next_profile_event(&mut ws_bob)
        .await
        .expect("teammate must receive clear_avatar event");
    assert!(ev4["avatar_file_id"].is_null());
    let pv4 = ev4["profile_version"].as_i64().unwrap();
    assert!(pv4 > pv2);

    let (avatar_b_exists,): (bool,) =
        sqlx::query_as("SELECT EXISTS(SELECT 1 FROM files WHERE id = $1)")
            .bind(avatar_b)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(!avatar_b_exists, "avatar_b must be reclaimed when replaced");

    let (avatar_shared_exists,): (bool,) =
        sqlx::query_as("SELECT EXISTS(SELECT 1 FROM files WHERE id = $1)")
            .bind(avatar_shared)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        avatar_shared_exists,
        "avatar file also attached to a live message must be preserved"
    );

    // 4. Setting an ordinary uploaded file (purpose = 'attachment', unattached
    //    Files Center / draft photo) as avatar and then clearing it must NEVER
    //    delete the file — it remains in `files` and downloadable.
    let resp5 = http
        .patch(format!("http://{addr}/v1/me"))
        .bearer_auth(&token_alice)
        .json(&json!({ "avatar_file_id": ordinary_file }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp5.status(), 200);
    let _ = next_profile_event(&mut ws_bob).await.unwrap();

    let resp6 = http
        .patch(format!("http://{addr}/v1/me"))
        .bearer_auth(&token_alice)
        .json(&json!({ "avatar_file_id": null }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp6.status(), 200);
    let ev6 = next_profile_event(&mut ws_bob).await.unwrap();
    assert!(ev6["avatar_file_id"].is_null());
    assert!(ev6["profile_version"].as_i64().unwrap() > pv4);

    let (ordinary_exists,): (bool,) =
        sqlx::query_as("SELECT EXISTS(SELECT 1 FROM files WHERE id = $1)")
            .bind(ordinary_file)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        ordinary_exists,
        "ordinary uploaded photo used temporarily as avatar must NEVER be deleted"
    );
    let (ordinary_queued,): (bool,) =
        sqlx::query_as("SELECT EXISTS(SELECT 1 FROM deleted_storage_objects WHERE file_id = $1)")
            .bind(ordinary_file)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        !ordinary_queued,
        "ordinary uploaded photo must not be queued for storage deletion"
    );
    let downloadable = files::file_for_download(&pool, ordinary_file, fx.user1)
        .await
        .expect("ordinary photo must remain downloadable after clearing avatar");
    assert_eq!(downloadable.id, ordinary_file);

    let _ = ws_bob.send(WsMsg::Close(None)).await;
    let _ = ws_outsider.send(WsMsg::Close(None)).await;
    let _ = shutdown_tx.send(true);
    server.abort();
}

#[tokio::test]
async fn list_threads_returns_participants_last_reply_sender_and_attachment_kind() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;

    let user3 = add_workspace_user(&pool, fx.workspace, "Carol").await;
    let user4 = add_workspace_user(&pool, fx.workspace, "Dave").await;
    db::add_channel_member(&pool, fx.channel, user3, fx.user1)
        .await
        .unwrap();
    db::add_channel_member(&pool, fx.channel, user4, fx.user1)
        .await
        .unwrap();

    let (root, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "客户端掉线问题" }),
        None,
    )
    .await
    .unwrap();

    // Insert an uploaded image file so the final reply can attach it cleanly.
    let img_file = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO files
         (id, workspace_id, uploader_id, object_key, name, mime, size, checksum, uploaded_at)
         VALUES ($1, $2, $3, $4, 'trace.png', 'image/png', 512, 'abc', now())",
    )
    .bind(img_file)
    .bind(fx.workspace)
    .bind(user4)
    .bind(format!("files/{img_file}.png"))
    .execute(&pool)
    .await
    .unwrap();

    // 4 distinct human repliers: user1 -> user2 (x2) -> user3 -> user4 (with image attachment)
    // Plus a webhook reply that must be excluded from human `participant_ids`.
    for (sender, body) in [
        (fx.user1, json!({ "text": "先看日志" })),
        (fx.user2, json!({ "text": "我这边也复现了" })),
        (fx.user2, json!({ "text": "补一条复现截图" })),
        (user3, json!({ "text": "查到 token 刷新窗口了" })),
        (
            fx.user1,
            json!({ "text": "bot alert", "sender_name": "CI Bot" }),
        ),
        (
            user4,
            json!({
                "text": "",
                "attachments": [{
                    "file_id": img_file,
                    "name": "trace.png",
                    "mime": "image/png",
                    "size": 512
                }]
            }),
        ),
    ] {
        messages::create_message(
            &pool,
            fx.channel,
            sender,
            Uuid::new_v4(),
            body,
            Some(root.id),
        )
        .await
        .unwrap();
    }

    let threads = messages::list_threads_in_workspace(&pool, fx.user1, Some(fx.workspace))
        .await
        .unwrap();
    assert_eq!(threads.len(), 1);
    let summary = &threads[0];
    assert_eq!(summary.parent.id, root.id);
    assert_eq!(summary.last_reply_sender_id, Some(user4));
    assert_eq!(summary.last_reply_sender_name, "Dave");
    assert_eq!(summary.last_reply_attachment_kind.as_deref(), Some("image"));
    // Most recent 3 distinct human repliers ordered oldest -> newest: [user2, user3, user4]
    assert_eq!(summary.participant_ids, vec![fx.user2, user3, user4]);
    assert_eq!(summary.participant_names, vec!["Bob", "Carol", "Dave"]);

    // If a webhook posts the very latest reply, `last_reply_sender_id` must be None
    // while human `participant_ids` stays intact.
    messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "Deploy succeeded", "sender_name": "Deploy Bot" }),
        Some(root.id),
    )
    .await
    .unwrap();
    let threads_after_hook =
        messages::list_threads_in_workspace(&pool, fx.user1, Some(fx.workspace))
            .await
            .unwrap();
    assert_eq!(threads_after_hook[0].last_reply_sender_id, None);
    assert_eq!(threads_after_hook[0].last_reply_sender_name, "Deploy Bot");
    assert_eq!(threads_after_hook[0].last_reply_attachment_kind, None);
    assert_eq!(
        threads_after_hook[0].participant_ids,
        vec![fx.user2, user3, user4]
    );
}

#[tokio::test]
async fn update_user_profile_and_deactivate_member_concurrently_never_deadlock() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;

    // Repeatedly race avatar replacement (`memberships -> files -> users`)
    // against member deactivation (`memberships -> users`) on the same user.
    // Neither may fail with a Postgres deadlock (`ApiError::Internal`).
    for round in 0..8 {
        let avatar_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO files
             (id, workspace_id, uploader_id, object_key, name, mime, size, checksum, uploaded_at, purpose)
             VALUES ($1, $2, $3, $4, 'race.png', 'image/png', 512, 'abc', now(), 'avatar')",
        )
        .bind(avatar_id)
        .bind(fx.workspace)
        .bind(fx.user2)
        .bind(format!("avatars/{avatar_id}.png"))
        .execute(&pool)
        .await
        .unwrap();

        let next_name = format!("Bob-{round}");
        let (profile_res, deactivate_res) = tokio::join!(
            db::update_user_profile_with_max_avatar(
                &pool,
                fx.user2,
                Some(next_name.as_str()),
                Some(Some(avatar_id)),
                None,
                2 * 1024 * 1024,
            ),
            db::deactivate_workspace_member(&pool, fx.workspace, fx.user2, fx.user1),
        );
        assert!(
            !matches!(profile_res, Err(ApiError::Internal(_))),
            "round {round}: profile update hit internal/deadlock error: {profile_res:?}"
        );
        assert!(
            deactivate_res.is_ok(),
            "round {round}: deactivation failed unexpectedly: {deactivate_res:?}"
        );
        // Reactivate user2 for the next round.
        db::reactivate_workspace_member(&pool, fx.workspace, fx.user2, fx.user1)
            .await
            .unwrap();
    }

    // Verify clearing avatar (`Some(None)`) atomically clears avatar_file_id
    // and reclaims the previous dedicated avatar row.
    let dedicated_avatar = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO files
         (id, workspace_id, uploader_id, object_key, name, mime, size, checksum, uploaded_at, purpose)
         VALUES ($1, $2, $3, $4, 'clear-me.png', 'image/png', 512, 'abc', now(), 'avatar')",
    )
    .bind(dedicated_avatar)
    .bind(fx.workspace)
    .bind(fx.user2)
    .bind(format!("avatars/{dedicated_avatar}.png"))
    .execute(&pool)
    .await
    .unwrap();

    let set_user = db::update_user_profile_with_max_avatar(
        &pool,
        fx.user2,
        None,
        Some(Some(dedicated_avatar)),
        None,
        2 * 1024 * 1024,
    )
    .await
    .unwrap();
    assert_eq!(set_user.avatar_file_id, Some(dedicated_avatar));

    let cleared_user = db::update_user_profile_with_max_avatar(
        &pool,
        fx.user2,
        None,
        Some(None),
        None,
        2 * 1024 * 1024,
    )
    .await
    .unwrap();
    assert_eq!(cleared_user.avatar_file_id, None);
    assert!(cleared_user.profile_version > set_user.profile_version);

    let (still_exists,): (bool,) =
        sqlx::query_as("SELECT EXISTS(SELECT 1 FROM files WHERE id = $1)")
            .bind(dedicated_avatar)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        !still_exists,
        "dedicated avatar must be reclaimed when cleared to null"
    );
}

#[tokio::test]
async fn mark_all_threads_read_persists_without_clearing_channel_top_level_unreads() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;

    // 1. Alice posts thread root m1 (seq 1) and reads seq 1.
    let (m1, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "Thread 1 root" }),
        None,
    )
    .await
    .unwrap();
    db::mark_read(&pool, fx.channel, fx.user1, m1.seq)
        .await
        .unwrap();

    // 2. Bob replies to m1 (seq 2), posts an unread top-level message mentioning
    //    Alice (seq 3), and replies to a second thread root (seq 4, 5).
    messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "Reply on thread 1" }),
        Some(m1.id),
    )
    .await
    .unwrap();
    messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({
            "text": "@Alice please check main timeline",
            "mention_user_ids": [fx.user1]
        }),
        None,
    )
    .await
    .unwrap();
    let (m2, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "Thread 2 root" }),
        None,
    )
    .await
    .unwrap();
    messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "Reply on thread 2" }),
        Some(m2.id),
    )
    .await
    .unwrap();

    let channels_before = db::channels_for_user(&pool, fx.workspace, fx.user1)
        .await
        .unwrap();
    let ch_before = channels_before.iter().find(|c| c.id == fx.channel).unwrap();
    assert_eq!(ch_before.last_read_seq, m1.seq);
    assert_eq!(ch_before.unread_count, 2, "two unread top-level messages");
    assert_eq!(
        ch_before.unread_mention_count, 1,
        "one unread top-level mention"
    );

    let threads_before = messages::list_threads_in_workspace(&pool, fx.user1, Some(fx.workspace))
        .await
        .unwrap();
    assert_eq!(threads_before.len(), 2);
    assert!(threads_before.iter().all(|t| t.unread_reply_count == 1));

    // 3. Mark all threads read in the workspace.
    let marked = messages::mark_all_threads_read(
        &pool,
        fx.user1,
        Some(fx.workspace),
        None,
        None,
        false,
        None,
    )
    .await
    .unwrap();
    assert_eq!(marked.marked_count, 2);
    assert_eq!(marked.cursors.len(), 2);

    // 4. Reloading threads persists unread_reply_count == 0 for both threads.
    let threads_after = messages::list_threads_in_workspace(&pool, fx.user1, Some(fx.workspace))
        .await
        .unwrap();
    assert_eq!(threads_after.len(), 2);
    assert!(
        threads_after.iter().all(|t| t.unread_reply_count == 0),
        "thread unread counts must remain 0 after reload"
    );

    // 5. Channel top-level unread count, mention count, and last_read_seq MUST
    //    remain completely untouched!
    let channels_after = db::channels_for_user(&pool, fx.workspace, fx.user1)
        .await
        .unwrap();
    let ch_after = channels_after.iter().find(|c| c.id == fx.channel).unwrap();
    assert_eq!(ch_after.last_read_seq, ch_before.last_read_seq);
    assert_eq!(ch_after.unread_count, ch_before.unread_count);
    assert_eq!(
        ch_after.unread_mention_count,
        ch_before.unread_mention_count
    );

    // 6. A subsequent reply on m1 increments unread_reply_count back to 1.
    messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "Fresh follow-up reply" }),
        Some(m1.id),
    )
    .await
    .unwrap();
    let threads_next = messages::list_threads_in_workspace(&pool, fx.user1, Some(fx.workspace))
        .await
        .unwrap();
    let t1 = threads_next.iter().find(|t| t.parent.id == m1.id).unwrap();
    assert_eq!(t1.unread_reply_count, 1);
    assert!(t1.last_reply_seq > 0);
    assert!(t1.last_reply_id.is_some());

    // 7. Single-thread mark_thread_read marks ONLY m1 read through its latest reply
    //    without advancing channel_members.last_read_seq or top-level unreads.
    let single_receipt = messages::mark_thread_read(&pool, m1.id, fx.user1, t1.last_reply_seq)
        .await
        .unwrap();
    assert_eq!(single_receipt.root_message_id, m1.id);
    assert_eq!(single_receipt.last_read_seq, t1.last_reply_seq);
    let threads_after_single =
        messages::list_threads_in_workspace(&pool, fx.user1, Some(fx.workspace))
            .await
            .unwrap();
    assert_eq!(
        threads_after_single
            .iter()
            .find(|t| t.parent.id == m1.id)
            .unwrap()
            .unread_reply_count,
        0
    );
    let ch_still_unread = db::channels_for_user(&pool, fx.workspace, fx.user1)
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.id == fx.channel)
        .unwrap();
    assert_eq!(ch_still_unread.last_read_seq, ch_before.last_read_seq);
    assert_eq!(ch_still_unread.unread_count, ch_before.unread_count);
    assert_eq!(
        ch_still_unread.unread_mention_count,
        ch_before.unread_mention_count
    );
}

#[tokio::test]
async fn mark_thread_read_clears_push_badge_channel_mentions_and_list_mentions() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;

    // 1. User1 posts a root message (auto-followed) and reads through it.
    let (root1, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "Thread root 1" }),
        None,
    )
    .await
    .unwrap();
    let (root2, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "Thread root 2" }),
        None,
    )
    .await
    .unwrap();
    db::mark_read(&pool, fx.channel, fx.user1, root2.seq)
        .await
        .unwrap();

    // 2. User2 posts:
    //    - 1 unread top-level channel message with @Alice (stays unread across thread reads)
    //    - 1 unread thread reply under root1 with @Alice
    //    - 1 unread plain followed-thread reply under root1 (no mention)
    //    - 1 unread thread reply under root2 with @Alice
    let (top_mention, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({
            "text": "@Alice top-level ping",
            "mention_user_ids": [fx.user1]
        }),
        None,
    )
    .await
    .unwrap();
    let (r1_mention, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({
            "text": "@Alice thread1 ping",
            "mention_user_ids": [fx.user1]
        }),
        Some(root1.id),
    )
    .await
    .unwrap();
    let (r1_plain, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "thread1 plain follow-up" }),
        Some(root1.id),
    )
    .await
    .unwrap();
    let (r2_mention, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({
            "text": "@Alice thread2 ping",
            "mention_user_ids": [fx.user1]
        }),
        Some(root2.id),
    )
    .await
    .unwrap();

    // Before reading any thread:
    // - Push badge = 4 (top_mention + r1_mention + r1_plain + r2_mention)
    // - Channel unread_count = 1 (root-only), unread_mention_count = 3
    // - list_mentions(unread_only = true) returns all 3 mentions as unread
    let badge_before = crate::push::compute_actionable_badge_counts(&pool, &[fx.user1])
        .await
        .unwrap();
    assert_eq!(badge_before.get(&fx.user1).copied().unwrap_or(0), 4);
    let ch_before = db::channels_for_user(&pool, fx.workspace, fx.user1)
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.id == fx.channel)
        .unwrap();
    assert_eq!(ch_before.unread_count, 1);
    assert_eq!(ch_before.unread_mention_count, 3);
    let mentions_before =
        messages::list_mentions_in_workspace(&pool, fx.user1, true, Some(fx.workspace))
            .await
            .unwrap();
    assert_eq!(mentions_before.len(), 3);
    assert!(mentions_before.iter().all(|m| m.unread));

    // 3. Mark thread root1 read through r1_plain.seq:
    //    r1_mention AND r1_plain must drop from push badge, unread_mention_count,
    //    and list_mentions, while top_mention and r2_mention remain unread!
    messages::mark_thread_read(&pool, root1.id, fx.user1, r1_plain.seq)
        .await
        .unwrap();

    let badge_after_t1 = crate::push::compute_actionable_badge_counts(&pool, &[fx.user1])
        .await
        .unwrap();
    assert_eq!(
        badge_after_t1.get(&fx.user1).copied().unwrap_or(0),
        2,
        "mark_thread_read must clear both followed thread reply and thread @mention from push badge"
    );
    let ch_after_t1 = db::channels_for_user(&pool, fx.workspace, fx.user1)
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.id == fx.channel)
        .unwrap();
    assert_eq!(ch_after_t1.unread_count, 1, "top-level unread stays intact");
    assert_eq!(
        ch_after_t1.unread_mention_count, 2,
        "thread1 @mention cleared, top-level + thread2 @mentions remain"
    );
    let mentions_after_t1 =
        messages::list_mentions_in_workspace(&pool, fx.user1, false, Some(fx.workspace))
            .await
            .unwrap();
    let find_unread = |id: Uuid| {
        mentions_after_t1
            .iter()
            .find(|m| m.message.id == id)
            .expect("mention present")
            .unread
    };
    assert!(find_unread(top_mention.id));
    assert!(
        !find_unread(r1_mention.id),
        "thread1 @mention must now be read"
    );
    assert!(find_unread(r2_mention.id));

    let unread_only_t1 =
        messages::list_mentions_in_workspace(&pool, fx.user1, true, Some(fx.workspace))
            .await
            .unwrap();
    assert_eq!(unread_only_t1.len(), 2);
    assert!(unread_only_t1.iter().all(|m| m.message.id != r1_mention.id));

    // 4. Mark all remaining threads read -> r2_mention clears too, leaving only top_mention!
    messages::mark_all_threads_read(&pool, fx.user1, Some(fx.workspace), None, None, false, None)
        .await
        .unwrap();

    let badge_after_all = crate::push::compute_actionable_badge_counts(&pool, &[fx.user1])
        .await
        .unwrap();
    assert_eq!(
        badge_after_all.get(&fx.user1).copied().unwrap_or(0),
        1,
        "only unread top-level channel mention should remain in push badge"
    );
    let ch_after_all = db::channels_for_user(&pool, fx.workspace, fx.user1)
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.id == fx.channel)
        .unwrap();
    assert_eq!(ch_after_all.unread_count, 1);
    assert_eq!(ch_after_all.unread_mention_count, 1);
    let unread_only_final =
        messages::list_mentions_in_workspace(&pool, fx.user1, true, Some(fx.workspace))
            .await
            .unwrap();
    assert_eq!(unread_only_final.len(), 1);
    assert_eq!(unread_only_final[0].message.id, top_mention.id);
}

#[tokio::test]
async fn mark_all_threads_read_respects_cursor_ceilings_during_inflight_replies_and_clears_over_100_threads()
 {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;

    // 1. Seed 105 threads in the workspace, each with 1 unread reply from Bob,
    //    plus an unread top-level channel message so we verify channel unreads stay intact.
    let mut roots = Vec::with_capacity(105);
    for idx in 0..105 {
        let (root, _) = messages::create_message(
            &pool,
            fx.channel,
            fx.user1,
            Uuid::new_v4(),
            json!({ "text": format!("Root #{idx}") }),
            None,
        )
        .await
        .unwrap();
        let (reply, _) = messages::create_message(
            &pool,
            fx.channel,
            fx.user2,
            Uuid::new_v4(),
            json!({ "text": format!("Reply #{idx}") }),
            Some(root.id),
        )
        .await
        .unwrap();
        roots.push((root.id, reply.seq, reply.id));
    }
    messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "Unread top-level message" }),
        None,
    )
    .await
    .unwrap();

    // GET /v1/threads caps at 100 entries.
    let listed = messages::list_threads_in_workspace(&pool, fx.user1, Some(fx.workspace))
        .await
        .unwrap();
    assert_eq!(listed.len(), 100);
    assert!(listed.iter().all(|t| t.unread_reply_count == 1));
    assert!(
        listed
            .iter()
            .all(|t| t.last_reply_seq > 0 && t.last_reply_id.is_some())
    );

    // Snapshot client-confirmed cursors for the 100 listed threads and the
    // page cutoff timestamp for unlisted older threads (#101..#105).
    let confirmed_cursors: Vec<crate::models::ThreadReadCursorDto> = listed
        .iter()
        .map(|t| crate::models::ThreadReadCursorDto {
            root_message_id: t.parent.id,
            last_read_seq: t.last_reply_seq,
        })
        .collect();
    let unlisted_before = listed.iter().map(|t| t.last_reply_at).min().unwrap();
    let top_thread_id = listed[0].parent.id;
    let top_confirmed_seq = listed[0].last_reply_seq;

    // 2. Simulate an in-flight new reply arriving on the top thread AFTER the
    //    user confirmed, right before the server executes mark_all_threads_read.
    let (inflight_reply, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "Arrived while mark-all-read was in flight" }),
        Some(top_thread_id),
    )
    .await
    .unwrap();
    assert!(inflight_reply.seq > top_confirmed_seq);

    // 3. Execute cursor-capped workspace-wide mark_all_threads_read.
    let receipt = messages::mark_all_threads_read(
        &pool,
        fx.user1,
        Some(fx.workspace),
        None,
        Some(&confirmed_cursors),
        true,
        Some(unlisted_before),
    )
    .await
    .unwrap();
    assert_eq!(
        receipt.marked_count, 105,
        "all 100 listed + 5 unlisted older threads must be persisted as read"
    );
    let top_receipt = receipt
        .cursors
        .iter()
        .find(|c| c.root_message_id == top_thread_id)
        .expect("top thread cursor returned in receipt");
    assert_eq!(
        top_receipt.last_read_seq, top_confirmed_seq,
        "receipt must stop at the confirmed seq, never swallowing the in-flight reply"
    );

    // 4. Reloading threads shows ONLY the single in-flight reply remains unread
    //    on top_thread_id; all other 104 threads (including the 5 unlisted ones) are 0!
    let after = messages::list_threads_in_workspace(&pool, fx.user1, Some(fx.workspace))
        .await
        .unwrap();
    let top_after = after.iter().find(|t| t.parent.id == top_thread_id).unwrap();
    assert_eq!(top_after.unread_reply_count, 1);
    assert_eq!(top_after.last_reply_seq, inflight_reply.seq);
    assert_eq!(top_after.last_reply_id, Some(inflight_reply.id));
    for t in after.iter().filter(|t| t.parent.id != top_thread_id) {
        assert_eq!(t.unread_reply_count, 0);
    }

    // Verify the 5 unlisted older threads are truly marked read in thread_reads!
    let (total_unread_threads,): (i64,) = sqlx::query_as(
        "SELECT count(*)
         FROM messages m
         JOIN channel_members cm ON cm.channel_id = m.channel_id AND cm.user_id = $1
         LEFT JOIN thread_reads tr ON tr.user_id = $1 AND tr.root_message_id = m.id
         WHERE m.channel_id = $2
           AND m.parent_id IS NULL
           AND EXISTS (
               SELECT 1 FROM messages r
               WHERE r.parent_id = m.id
                 AND r.deleted_at IS NULL
                 AND r.sender_id <> $1
                 AND r.seq > GREATEST(cm.last_read_seq, COALESCE(tr.last_read_seq, 0))
           )",
    )
    .bind(fx.user1)
    .bind(fx.channel)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        total_unread_threads, 1,
        "only the thread with the in-flight reply should remain unread across all 105 threads"
    );

    // 5. Channel top-level unread count and last_read_seq remain untouched.
    let ch_after = db::channels_for_user(&pool, fx.workspace, fx.user1)
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.id == fx.channel)
        .unwrap();
    assert_eq!(ch_after.last_read_seq, 0);
    assert_eq!(ch_after.unread_count, 1);
}

#[tokio::test]
async fn mark_all_threads_read_with_empty_cursors_sweeps_only_unlisted_older_threads_without_clearing_inflight_or_channel_unreads()
 {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;

    // 1. Seed 1 oldest thread (#0, will fall outside the 100-item GET /v1/threads cap)
    //    with an unread reply from Bob, followed by 100 newer threads all already read.
    let (unlisted_root, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "Unlisted oldest root #0" }),
        None,
    )
    .await
    .unwrap();
    let (unlisted_old_reply, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "Unlisted old unread reply" }),
        Some(unlisted_root.id),
    )
    .await
    .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;

    for idx in 1..=100 {
        let (root, _) = messages::create_message(
            &pool,
            fx.channel,
            fx.user1,
            Uuid::new_v4(),
            json!({ "text": format!("Listed root #{idx}") }),
            None,
        )
        .await
        .unwrap();
        let (reply, _) = messages::create_message(
            &pool,
            fx.channel,
            fx.user2,
            Uuid::new_v4(),
            json!({ "text": format!("Listed reply #{idx}") }),
            Some(root.id),
        )
        .await
        .unwrap();
        messages::mark_thread_read(&pool, root.id, fx.user1, reply.seq)
            .await
            .unwrap();
    }

    // Add an unread top-level channel message so we verify channel unreads stay intact.
    messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "Top-level unread channel message" }),
        None,
    )
    .await
    .unwrap();

    // GET /v1/threads returns the newest 100 threads — ALL already read — omitting #0.
    let listed = messages::list_threads_in_workspace(&pool, fx.user1, Some(fx.workspace))
        .await
        .unwrap();
    assert_eq!(listed.len(), 100);
    assert!(listed.iter().all(|t| t.unread_reply_count == 0));
    assert!(listed.iter().all(|t| t.parent.id != unlisted_root.id));
    let unlisted_before = listed.iter().map(|t| t.last_reply_at).min().unwrap();
    let top_listed_id = listed[0].parent.id;

    // 2. Concurrent replies arrive AFTER `unlisted_before` on BOTH a listed thread
    //    and the unlisted #0 thread while the user's request is in flight.
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let (inflight_listed_reply, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "Concurrent reply on listed thread" }),
        Some(top_listed_id),
    )
    .await
    .unwrap();
    let (inflight_unlisted_reply, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "Concurrent reply on unlisted #0 thread" }),
        Some(unlisted_root.id),
    )
    .await
    .unwrap();
    assert!(inflight_listed_reply.created_at > unlisted_before);
    assert!(inflight_unlisted_reply.created_at > unlisted_before);

    // 3. Empty `cursors: Some(&[])` with `include_unlisted: false` MUST be a safe no-op.
    let noop = messages::mark_all_threads_read(
        &pool,
        fx.user1,
        Some(fx.workspace),
        None,
        Some(&[]),
        false,
        Some(unlisted_before),
    )
    .await
    .unwrap();
    assert_eq!(noop.marked_count, 0);
    assert!(noop.cursors.is_empty());

    // 4. Empty `cursors: Some(&[])` with `include_unlisted: true` and `unlisted_before`
    //    marks ONLY the unlisted #0 thread up to its pre-cutoff seq, leaving BOTH
    //    post-cutoff concurrent replies and channel top-level unreads untouched!
    let receipt = messages::mark_all_threads_read(
        &pool,
        fx.user1,
        Some(fx.workspace),
        None,
        Some(&[]),
        true,
        Some(unlisted_before),
    )
    .await
    .unwrap();
    assert_eq!(receipt.marked_count, 1);
    assert_eq!(receipt.cursors.len(), 1);
    assert_eq!(receipt.cursors[0].root_message_id, unlisted_root.id);
    assert_eq!(receipt.cursors[0].last_read_seq, unlisted_old_reply.seq);

    // Verify both concurrent replies stay unread (count == 1 each) on reload.
    let after = messages::list_threads_in_workspace(&pool, fx.user1, Some(fx.workspace))
        .await
        .unwrap();
    let unlisted_after = after
        .iter()
        .find(|t| t.parent.id == unlisted_root.id)
        .expect("unlisted thread rose to top because of its new concurrent reply");
    assert_eq!(
        unlisted_after.unread_reply_count, 1,
        "pre-cutoff reply was marked read; only the concurrent post-cutoff reply stays unread"
    );
    let top_listed_after = after.iter().find(|t| t.parent.id == top_listed_id).unwrap();
    assert_eq!(top_listed_after.unread_reply_count, 1);

    // Channel top-level unread count and last_read_seq stay completely untouched.
    let ch_after = db::channels_for_user(&pool, fx.workspace, fx.user1)
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.id == fx.channel)
        .unwrap();
    assert_eq!(ch_after.last_read_seq, 0);
    assert_eq!(ch_after.unread_count, 1);
}

fn tiny_test_png_bytes() -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([0x1E, 0x3A, 0x5F, 0xFF]));
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

#[tokio::test]
async fn presign_avatar_validates_mime_and_size_and_orphan_sweeper_reclaims_unreferenced_avatars() {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let dir = tempfile::tempdir().unwrap();
    let storage: std::sync::Arc<dyn crate::storage::Storage> =
        std::sync::Arc::new(LocalStorage::new(dir.path().to_path_buf()));
    let (hub, _) = tokio::sync::broadcast::channel(32);
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let secret = "avatar-sweeper-test-secret-32chars!".to_string();
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret.clone(),
        hub,
        storage,
        "http://127.0.0.1:8091".to_string(),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let app = crate::api::router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });

    let token = crate::auth::issue_token(&secret, fx.user1, 0).unwrap();
    let http = reqwest::Client::new();

    // 1. Non-image MIME with purpose="avatar" must be rejected at presign time.
    let bad_mime = http
        .post(format!("http://{addr}/v1/files/presign"))
        .bearer_auth(&token)
        .json(&json!({
            "workspace_id": fx.workspace,
            "name": "report.pdf",
            "mime": "application/pdf",
            "size": 1024,
            "purpose": "avatar",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_mime.status(), 400);
    let bad_mime_body: serde_json::Value = bad_mime.json().await.unwrap();
    assert_eq!(bad_mime_body["code"], "avatar_type_unsupported");

    // 2. Oversized PNG with purpose="avatar" must be rejected at presign time.
    let max_avatar_bytes = state.runtime.load().storage.max_avatar_size_mb * 1024 * 1024;
    let too_big = http
        .post(format!("http://{addr}/v1/files/presign"))
        .bearer_auth(&token)
        .json(&json!({
            "workspace_id": fx.workspace,
            "name": "huge.png",
            "mime": "image/png",
            "size": max_avatar_bytes + 1,
            "purpose": "avatar",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(too_big.status(), 400);
    let too_big_body: serde_json::Value = too_big.json().await.unwrap();
    assert_eq!(too_big_body["code"], "avatar_too_large");

    // 3. Valid purpose="avatar" presign succeeds; upload 3 completed files:
    //    - abandoned orphan avatar (purpose='avatar', unreferenced)
    //    - active avatar (purpose='avatar', referenced by users.avatar_file_id)
    //    - ordinary attachment (purpose='attachment', unreferenced)
    let png_bytes = tiny_test_png_bytes();
    let checksum = files::checksum_hex(&png_bytes);
    let ok_presign = http
        .post(format!("http://{addr}/v1/files/presign"))
        .bearer_auth(&token)
        .json(&json!({
            "workspace_id": fx.workspace,
            "name": "orphan-avatar.png",
            "mime": "image/png",
            "size": png_bytes.len() as i64,
            "checksum": checksum,
            "purpose": "avatar",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(ok_presign.status(), 200);
    let presign_json: serde_json::Value = ok_presign.json().await.unwrap();
    let orphan_id = Uuid::parse_str(presign_json["file_id"].as_str().unwrap()).unwrap();
    let put_orphan = http
        .put(format!("http://{addr}/v1/files/{orphan_id}/content"))
        .bearer_auth(&token)
        .header("content-type", "image/png")
        .body(png_bytes.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(put_orphan.status(), 200);

    // Active avatar
    let active_presign: serde_json::Value = http
        .post(format!("http://{addr}/v1/files/presign"))
        .bearer_auth(&token)
        .json(&json!({
            "workspace_id": fx.workspace,
            "name": "active-avatar.png",
            "mime": "image/png",
            "size": png_bytes.len() as i64,
            "checksum": checksum,
            "purpose": "avatar",
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let active_id = Uuid::parse_str(active_presign["file_id"].as_str().unwrap()).unwrap();
    assert_eq!(
        http.put(format!("http://{addr}/v1/files/{active_id}/content"))
            .bearer_auth(&token)
            .header("content-type", "image/png")
            .body(png_bytes.clone())
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(
        http.patch(format!("http://{addr}/v1/me"))
            .bearer_auth(&token)
            .json(&json!({ "avatar_file_id": active_id }))
            .send()
            .await
            .unwrap()
            .status(),
        200
    );

    // Ordinary attachment (unreferenced)
    let attach_presign: serde_json::Value = http
        .post(format!("http://{addr}/v1/files/presign"))
        .bearer_auth(&token)
        .json(&json!({
            "workspace_id": fx.workspace,
            "name": "normal-pic.png",
            "mime": "image/png",
            "size": png_bytes.len() as i64,
            "checksum": checksum,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let attach_id = Uuid::parse_str(attach_presign["file_id"].as_str().unwrap()).unwrap();
    assert_eq!(
        http.put(format!("http://{addr}/v1/files/{attach_id}/content"))
            .bearer_auth(&token)
            .header("content-type", "image/png")
            .body(png_bytes.clone())
            .send()
            .await
            .unwrap()
            .status(),
        200
    );

    // Within 15-minute grace period, nothing is reclaimed.
    let fresh_sweep =
        files::cleanup_orphan_avatar_files(&pool, std::time::Duration::from_secs(15 * 60))
            .await
            .unwrap();
    assert_eq!(fresh_sweep, 0);

    // Backdate all 3 uploads past the 15-minute grace period -> ONLY the
    // unreferenced dedicated orphan avatar is deleted and queued for GC!
    sqlx::query(
        "UPDATE files
         SET uploaded_at = now() - interval '20 minutes'
         WHERE id = ANY($1)",
    )
    .bind(vec![orphan_id, active_id, attach_id])
    .execute(&pool)
    .await
    .unwrap();

    let reclaimed =
        files::cleanup_orphan_avatar_files(&pool, std::time::Duration::from_secs(15 * 60))
            .await
            .unwrap();
    assert_eq!(reclaimed, 1);

    let remaining: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM files WHERE id = ANY($1) ORDER BY id")
            .bind(vec![orphan_id, active_id, attach_id])
            .fetch_all(&pool)
            .await
            .unwrap();
    assert!(!remaining.contains(&orphan_id));
    assert!(remaining.contains(&active_id));
    assert!(remaining.contains(&attach_id));

    let queued: Option<(Uuid,)> =
        sqlx::query_as("SELECT file_id FROM deleted_storage_objects WHERE file_id = $1")
            .bind(orphan_id)
            .fetch_optional(&pool)
            .await
            .unwrap();
    assert!(queued.is_some());

    server.abort();
}

#[tokio::test]
async fn remove_workspace_member_clears_workspace_avatar_bumps_profile_version_reclaims_file_and_broadcasts_ws()
 {
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let dir = tempfile::tempdir().unwrap();
    let storage: std::sync::Arc<dyn crate::storage::Storage> =
        std::sync::Arc::new(LocalStorage::new(dir.path().to_path_buf()));
    let (hub, mut hub_rx) = tokio::sync::broadcast::channel(64);
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let secret = "remove-member-avatar-secret-32chars!".to_string();
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret.clone(),
        hub,
        storage,
        "http://127.0.0.1:8091".to_string(),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let app = crate::api::router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });

    let owner_token = crate::auth::issue_token(&secret, fx.user1, 0).unwrap();
    let member_token = crate::auth::issue_token(&secret, fx.user2, 0).unwrap();
    let http = reqwest::Client::new();

    // User2 uploads a dedicated avatar in fx.workspace and equips it.
    let png_bytes = tiny_test_png_bytes();
    let checksum = files::checksum_hex(&png_bytes);
    let presign: serde_json::Value = http
        .post(format!("http://{addr}/v1/files/presign"))
        .bearer_auth(&member_token)
        .json(&json!({
            "workspace_id": fx.workspace,
            "name": "member-avatar.png",
            "mime": "image/png",
            "size": png_bytes.len() as i64,
            "checksum": checksum,
            "purpose": "avatar",
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let avatar_id = Uuid::parse_str(presign["file_id"].as_str().unwrap()).unwrap();
    assert_eq!(
        http.put(format!("http://{addr}/v1/files/{avatar_id}/content"))
            .bearer_auth(&member_token)
            .header("content-type", "image/png")
            .body(png_bytes)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    let equipped: serde_json::Value = http
        .patch(format!("http://{addr}/v1/me"))
        .bearer_auth(&member_token)
        .json(&json!({ "avatar_file_id": avatar_id }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let version_before = equipped["user"]["profile_version"].as_i64().unwrap();

    // Drain earlier hub events.
    while hub_rx.try_recv().is_ok() {}

    // Owner removes user2 from fx.workspace.
    let remove_resp = http
        .delete(format!(
            "http://{addr}/v1/workspaces/{}/members/{}",
            fx.workspace, fx.user2
        ))
        .bearer_auth(&owner_token)
        .send()
        .await
        .unwrap();
    assert_eq!(remove_resp.status(), 200);

    // Verify user2's avatar was cleared AND profile_version incremented.
    let (avatar_after, version_after): (Option<Uuid>, i64) =
        sqlx::query_as("SELECT avatar_file_id, profile_version FROM users WHERE id = $1")
            .bind(fx.user2)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(avatar_after, None);
    assert_eq!(version_after, version_before + 1);

    // Verify dedicated avatar file row was reclaimed and queued for storage deletion.
    let file_exists: Option<(Uuid,)> = sqlx::query_as("SELECT id FROM files WHERE id = $1")
        .bind(avatar_id)
        .fetch_optional(&pool)
        .await
        .unwrap();
    assert!(file_exists.is_none());
    let queued: Option<(Uuid,)> =
        sqlx::query_as("SELECT file_id FROM deleted_storage_objects WHERE file_id = $1")
            .bind(avatar_id)
            .fetch_optional(&pool)
            .await
            .unwrap();
    assert!(queued.is_some());

    // Verify user.profile_updated WS event was published with null avatar and bumped version.
    let mut saw_profile_update = false;
    while let Ok(ev) = hub_rx.try_recv() {
        if ev["type"] == "user.profile_updated"
            && ev["user_id"] == fx.user2.to_string()
            && ev["avatar_file_id"].is_null()
            && ev["profile_version"] == version_after
        {
            saw_profile_update = true;
        }
    }
    assert!(
        saw_profile_update,
        "expected user.profile_updated event with cleared avatar and bumped profile_version"
    );

    server.abort();
}

#[tokio::test]
async fn purge_expired_registration_otps_batches_and_preserves_active_and_cooldown_rows() {
    use crate::email_tokens::{
        Mailer, purge_expired_register_otps, purge_expired_register_otps_batch,
        purge_expired_register_otps_with_limit, request_register_code,
    };

    struct NoopMailer;
    #[async_trait::async_trait]
    impl Mailer for NoopMailer {
        async fn send(&self, _to: &str, _subject: &str, _body: &str) -> anyhow::Result<()> {
            Ok(())
        }
    }

    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();

    let mut expired_ids = Vec::new();
    for i in 0..5i64 {
        let id = Uuid::new_v4();
        let used_at = if i % 2 == 0 {
            Some(Utc::now() - Duration::minutes(30 - i))
        } else {
            None
        };
        sqlx::query(
            "INSERT INTO registration_email_otps (id, email_lower, code_hash, expires_at, used_at, attempts, created_at)
             VALUES ($1, $2, $3, $4, $5, 0, $6)",
        )
        .bind(id)
        .bind(format!("expired-{i}@example.com"))
        .bind("deadbeef")
        .bind(Utc::now() - Duration::minutes(60 - i * 5))
        .bind(used_at)
        .bind(Utc::now() - Duration::minutes(70 - i * 5))
        .execute(&pool)
        .await
        .unwrap();
        expired_ids.push(id);
    }

    let active_unused_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO registration_email_otps (id, email_lower, code_hash, expires_at, used_at, attempts, created_at)
         VALUES ($1, 'active-unused@example.com', 'hash-active', now() + interval '10 minutes', NULL, 0, now())",
    )
    .bind(active_unused_id)
    .execute(&pool)
    .await
    .unwrap();

    let active_used_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO registration_email_otps (id, email_lower, code_hash, expires_at, used_at, attempts, created_at)
         VALUES ($1, 'cooldown@example.com', 'hash-used', now() + interval '9 minutes', now(), 1, now())",
    )
    .bind(active_used_id)
    .execute(&pool)
    .await
    .unwrap();

    // First single batch deletes only the 2 oldest expired rows.
    let first = purge_expired_register_otps_batch(&pool, 2).await.unwrap();
    assert_eq!(first, 2);
    let remaining_after_first: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM registration_email_otps")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(remaining_after_first.len(), 5);
    assert!(!remaining_after_first.contains(&expired_ids[0]));
    assert!(!remaining_after_first.contains(&expired_ids[1]));
    assert!(remaining_after_first.contains(&expired_ids[2]));

    // Bounded multi-batch purge deletes 2 more (batch_size=2, max_batches=1).
    let second = purge_expired_register_otps_with_limit(&pool, 2, 1)
        .await
        .unwrap();
    assert_eq!(second, 2);

    // Full purge drains the last expired row and then becomes a no-op.
    let third = purge_expired_register_otps(&pool).await.unwrap();
    assert_eq!(third, 1);
    assert_eq!(purge_expired_register_otps(&pool).await.unwrap(), 0);

    // Unexpired active and unexpired recently-used (cooldown) rows remain intact.
    let kept: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM registration_email_otps")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(kept.len(), 2);
    assert!(kept.contains(&active_unused_id));
    assert!(kept.contains(&active_used_id));

    // Cooldown row was preserved, so immediate resend is still rejected.
    let cooldown_err = request_register_code(&pool, &NoopMailer, "cooldown@example.com")
        .await
        .unwrap_err();
    assert!(matches!(
        cooldown_err,
        ApiError::BadRequest {
            code: "verification_code_cooldown",
            ..
        }
    ));
}

#[tokio::test]
async fn data_exports_zero_peek_siem_and_cli_import_end_to_end_postgres() {
    use oarchat_protocol::exports::{
        CreatedSiemTokenDto, ExportConsentRemindResponse, ExportDownloadUrlResponse, ExportJobDto,
        WorkspaceExportsResponse,
    };

    let src_db = crate::test_db::TestDb::new().await;
    let pool = src_db.pool.clone();

    let alice = Uuid::new_v4(); // owner
    let bob = Uuid::new_v4(); // admin
    let carol = Uuid::new_v4(); // member
    let dave = Uuid::new_v4(); // departed historical author (not in memberships)
    let ws_id = Uuid::new_v4();
    let ch_pub = Uuid::new_v4();
    let ch_dm_ab = Uuid::new_v4();
    let ch_dm_ac = Uuid::new_v4();

    for (uid, email, name) in [
        (alice, "alice@export.test", "Alice Owner"),
        (bob, "bob@export.test", "Bob Admin"),
        (carol, "carol@export.test", "Carol Member"),
        (dave, "dave@export.test", "Dave Departed"),
    ] {
        sqlx::query(
            "INSERT INTO users (id, email, display_name, password_hash, email_verified) VALUES ($1, $2, $3, 'hash-test', true)",
        )
        .bind(uid)
        .bind(email)
        .bind(name)
        .execute(&pool)
        .await
        .unwrap();
    }

    sqlx::query(
        "INSERT INTO workspaces (id, name, slug, created_by) VALUES ($1, 'Acme Export', $2, $3)",
    )
    .bind(ws_id)
    .bind(format!("acme-{}", &ws_id.simple().to_string()[..6]))
    .bind(alice)
    .execute(&pool)
    .await
    .unwrap();

    for (uid, role) in [(alice, "owner"), (bob, "admin"), (carol, "member")] {
        sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, $3)")
            .bind(ws_id)
            .bind(uid)
            .bind(role)
            .execute(&pool)
            .await
            .unwrap();
    }

    sqlx::query("INSERT INTO channels (id, workspace_id, name, topic, kind, created_by) VALUES ($1, $2, 'general', 'Public <topic>', 'public', $3)")
        .bind(ch_pub)
        .bind(ws_id)
        .bind(alice)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO channels (id, workspace_id, name, topic, kind, dm_key, created_by) VALUES ($1, $2, 'dm-ab', '', 'direct', $3, $4)")
        .bind(ch_dm_ab)
        .bind(ws_id)
        .bind(format!("{alice}:{bob}"))
        .bind(alice)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO channels (id, workspace_id, name, topic, kind, dm_key, created_by) VALUES ($1, $2, 'dm-ac', '', 'direct', $3, $4)")
        .bind(ch_dm_ac)
        .bind(ws_id)
        .bind(format!("{alice}:{carol}"))
        .bind(alice)
        .execute(&pool)
        .await
        .unwrap();

    for (cid, uid) in [
        (ch_pub, alice),
        (ch_pub, bob),
        (ch_pub, carol),
        (ch_dm_ab, alice),
        (ch_dm_ab, bob),
        (ch_dm_ac, alice),
        (ch_dm_ac, carol),
    ] {
        sqlx::query("INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2)")
            .bind(cid)
            .bind(uid)
            .execute(&pool)
            .await
            .unwrap();
    }

    // Boot real HTTP server with local storage.
    let secret = "5d9fad840274762a0719b0d6974f16e50580234e0ea064759c4cc34d1ea1ec4f".to_string();
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let (hub, _) = tokio::sync::broadcast::channel(128);
    let src_dir = tempfile::tempdir().unwrap();
    let storage: std::sync::Arc<dyn crate::storage::Storage> =
        std::sync::Arc::new(LocalStorage::new(src_dir.path().to_path_buf()));

    // Seed attachment file on LocalStorage + DB.
    let file_id = Uuid::new_v4();
    let file_bytes = b"OarChat export spec PDF payload 2026".to_vec();
    let file_key = format!("src-{}", file_id.simple());
    storage.put(&file_key, &file_bytes).await.unwrap();
    sqlx::query(
        "INSERT INTO files (id, workspace_id, uploader_id, object_key, name, mime, size, checksum, uploaded_at)
         VALUES ($1, $2, $3, $4, 'spec.txt', 'text/plain', $5, 'abc123', now())",
    )
    .bind(file_id)
    .bind(ws_id)
    .bind(alice)
    .bind(&file_key)
    .bind(file_bytes.len() as i64)
    .execute(&pool)
    .await
    .unwrap();

    // Seed public messages (root + thread reply + departed author + orphan reply to deleted parent), reaction, pin.
    let m_root = Uuid::new_v4();
    let m_reply = Uuid::new_v4();
    let m_dave = Uuid::new_v4();
    let m_deleted_parent = Uuid::new_v4();
    let m_orphan_reply = Uuid::new_v4();
    let m_dm_ab = Uuid::new_v4();
    let m_dm_ac = Uuid::new_v4();

    sqlx::query("INSERT INTO messages (id, channel_id, sender_id, seq, body, client_msg_id) VALUES ($1, $2, $3, 1, $4, $1)")
        .bind(m_root)
        .bind(ch_pub)
        .bind(alice)
        .bind(json!({ "text": "Hello <script>world</script>", "attachments": [{ "file_id": file_id, "name": "spec.txt" }] }))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO messages (id, channel_id, parent_id, sender_id, seq, body, client_msg_id) VALUES ($1, $2, $3, $4, 2, $5, $1)")
        .bind(m_reply)
        .bind(ch_pub)
        .bind(m_root)
        .bind(bob)
        .bind(json!({ "text": "Thread reply on spec" }))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO messages (id, channel_id, sender_id, seq, body, client_msg_id) VALUES ($1, $2, $3, 3, $4, $1)")
        .bind(m_dave)
        .bind(ch_pub)
        .bind(dave)
        .bind(json!({ "text": "Historical note from departed Dave" }))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO messages (id, channel_id, sender_id, seq, body, client_msg_id, deleted_at) VALUES ($1, $2, $3, 4, $4, $1, now())")
        .bind(m_deleted_parent)
        .bind(ch_pub)
        .bind(alice)
        .bind(json!({ "text": "Deleted root" }))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO messages (id, channel_id, parent_id, sender_id, seq, body, client_msg_id) VALUES ($1, $2, $3, $4, 5, $5, $1)")
        .bind(m_orphan_reply)
        .bind(ch_pub)
        .bind(m_deleted_parent)
        .bind(carol)
        .bind(json!({ "text": "Reply under deleted parent" }))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO messages (id, channel_id, sender_id, seq, body, client_msg_id) VALUES ($1, $2, $3, 1, $4, $1)")
        .bind(m_dm_ab)
        .bind(ch_dm_ab)
        .bind(alice)
        .bind(json!({ "text": "CONSENTED_DM_ALICE_BOB_SECRET" }))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO messages (id, channel_id, sender_id, seq, body, client_msg_id) VALUES ($1, $2, $3, 1, $4, $1)")
        .bind(m_dm_ac)
        .bind(ch_dm_ac)
        .bind(carol)
        .bind(json!({ "text": "UNCONSENTED_DM_ALICE_CAROL_PRIVATE" }))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO reactions (message_id, user_id, emoji) VALUES ($1, $2, '👍')")
        .bind(m_root)
        .bind(bob)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO pinned_messages (channel_id, message_id, pinned_by) VALUES ($1, $2, $3)",
    )
    .bind(ch_pub)
    .bind(m_root)
    .bind(alice)
    .execute(&pool)
    .await
    .unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret.clone(),
        hub,
        storage.clone(),
        format!("http://{addr}"),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let app = crate::api::router(state.clone());
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    let http = reqwest::Client::new();
    let tok_alice = crate::auth::issue_token(&secret, alice, 0).unwrap();
    let tok_bob = crate::auth::issue_token(&secret, bob, 0).unwrap();
    let tok_carol = crate::auth::issue_token(&secret, carol, 0).unwrap();

    // 1. Default Zero-Peek consent is 0/3; Alice & Bob opt in -> 2/3.
    let init_list: WorkspaceExportsResponse = http
        .get(format!("http://{addr}/v1/workspaces/{ws_id}/exports"))
        .bearer_auth(&tok_alice)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(init_list.consent.total_active_members, 3);
    assert_eq!(init_list.consent.consented_members, 0);
    assert!(!init_list.consent.self_consented);

    for tok in [&tok_alice, &tok_bob] {
        let r = http
            .patch(format!("http://{addr}/v1/me/preferences"))
            .bearer_auth(tok)
            .json(&json!({ "privacy": { "export_dm_consent": true } }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
    }

    // Owner remind-consent returns 1 (Carol); Admin gets 403.
    let r_admin_remind = http
        .post(format!(
            "http://{addr}/v1/workspaces/{ws_id}/exports/remind-consent"
        ))
        .bearer_auth(&tok_bob)
        .send()
        .await
        .unwrap();
    assert_eq!(r_admin_remind.status(), 403);
    let remind: ExportConsentRemindResponse = http
        .post(format!(
            "http://{addr}/v1/workspaces/{ws_id}/exports/remind-consent"
        ))
        .bearer_auth(&tok_alice)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(remind.reminded_count, 1);

    // 2. RBAC: Admin cannot request workspace_migration; Member cannot request workspace_public.
    let r_admin_mig = http
        .post(format!("http://{addr}/v1/workspaces/{ws_id}/exports"))
        .bearer_auth(&tok_bob)
        .json(&json!({ "scope": "workspace_migration", "include_attachments": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_admin_mig.status(), 403);
    let r_member_pub = http
        .post(format!("http://{addr}/v1/workspaces/{ws_id}/exports"))
        .bearer_auth(&tok_carol)
        .json(&json!({ "scope": "workspace_public", "include_attachments": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_member_pub.status(), 403);

    // 3. Admin creates public archive -> excludes ALL DMs even consented ones!
    let pub_job: ExportJobDto = http
        .post(format!("http://{addr}/v1/workspaces/{ws_id}/exports"))
        .bearer_auth(&tok_bob)
        .json(&json!({ "scope": "workspace_public", "include_attachments": false }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let mut pub_ready = pub_job.clone();
    for _ in 0..40 {
        pub_ready = http
            .get(format!("http://{addr}/v1/exports/{}", pub_job.id))
            .bearer_auth(&tok_bob)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if pub_ready.status == "ready" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(
        pub_ready.status, "ready",
        "public export failed: {:?}",
        pub_ready.error_message
    );
    assert_eq!(pub_ready.channel_count, 1);
    let pub_dl_info: ExportDownloadUrlResponse = http
        .get(format!(
            "http://{addr}/v1/exports/{}/download-url",
            pub_job.id
        ))
        .bearer_auth(&tok_bob)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let pub_zip = http
        .get(format!("http://{addr}{}", pub_dl_info.fallback_url))
        .bearer_auth(&tok_bob)
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert!(pub_zip.starts_with(b"PK\x03\x04"));
    assert!(!String::from_utf8_lossy(&pub_zip).contains("CONSENTED_DM_ALICE_BOB_SECRET"));
    assert!(!String::from_utf8_lossy(&pub_zip).contains("UNCONSENTED_DM_ALICE_CAROL_PRIVATE"));

    // 4. Owner creates encrypted workspace_migration -> download -> import into BRAND-NEW Postgres DB!
    let mig_job: ExportJobDto = http
        .post(format!("http://{addr}/v1/workspaces/{ws_id}/exports"))
        .bearer_auth(&tok_alice)
        .json(&json!({
            "scope": "workspace_migration",
            "include_attachments": true,
            "passphrase": "Sovereign-Pass-2026!"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let mut mig_ready = mig_job.clone();
    for _ in 0..50 {
        mig_ready = http
            .get(format!("http://{addr}/v1/exports/{}", mig_job.id))
            .bearer_auth(&tok_alice)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if mig_ready.status == "ready" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(
        mig_ready.status, "ready",
        "migration export failed: {:?}",
        mig_ready.error_message
    );
    assert!(mig_ready.encrypted);
    assert_eq!(mig_ready.channel_count, 2); // #general + consented #dm-ab (NOT #dm-ac!)
    assert_eq!(mig_ready.file_count, 1);

    let mig_bytes = http
        .get(format!("http://{addr}/v1/exports/{}/download", mig_job.id))
        .bearer_auth(&tok_alice)
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    let archive_path = src_dir.path().join("workspace.oar.tar.gz.enc");
    tokio::fs::write(&archive_path, &mig_bytes).await.unwrap();

    // Fresh destination PostgreSQL schema + fresh storage dir
    let dst_db = crate::test_db::TestDb::new().await;
    let dst_storage_dir = tempfile::tempdir().unwrap();
    assert!(
        crate::exports::import_workspace_archive(
            &dst_db.pool,
            &archive_path,
            dst_storage_dir.path(),
            Some("wrong-passphrase"),
            true,
        )
        .await
        .is_err()
    );
    let summary = crate::exports::import_workspace_archive(
        &dst_db.pool,
        &archive_path,
        dst_storage_dir.path(),
        Some("Sovereign-Pass-2026!"),
        true,
    )
    .await
    .expect("import_workspace_archive into fresh Postgres schema must succeed");
    assert_eq!(summary.workspace_id, ws_id);
    assert_eq!(summary.users_imported, 4); // Alice, Bob, Carol + departed Dave
    assert_eq!(summary.channels_imported, 2); // #general + #dm-ab
    assert_eq!(summary.messages_imported, 4); // M23: 3 live in #general (orphan reply under deleted root excluded) + 1 in #dm-ab
    assert_eq!(summary.files_restored, 1);

    // Verify Zero-Peek & relational integrity on imported DB:
    let imported_ch_ids: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM channels WHERE workspace_id = $1")
            .bind(ws_id)
            .fetch_all(&dst_db.pool)
            .await
            .unwrap();
    assert!(imported_ch_ids.contains(&ch_pub));
    assert!(imported_ch_ids.contains(&ch_dm_ab));
    assert!(!imported_ch_ids.contains(&ch_dm_ac));

    // Verify consented DM channel_members were faithfully restored!
    let dm_members: Vec<Uuid> =
        sqlx::query_scalar("SELECT user_id FROM channel_members WHERE channel_id = $1")
            .bind(ch_dm_ab)
            .fetch_all(&dst_db.pool)
            .await
            .unwrap();
    assert_eq!(dm_members.len(), 2);
    assert!(dm_members.contains(&alice) && dm_members.contains(&bob));

    // Verify departed Dave is in users (FK preserved) but NOT in memberships!
    let ws_members: Vec<Uuid> =
        sqlx::query_scalar("SELECT user_id FROM memberships WHERE workspace_id = $1")
            .bind(ws_id)
            .fetch_all(&dst_db.pool)
            .await
            .unwrap();
    assert_eq!(ws_members.len(), 3);
    assert!(!ws_members.contains(&dave));

    // Verify reactions, pins, and restored attachment file bytes!
    let react_cnt: i64 = sqlx::query_scalar("SELECT count(*) FROM reactions WHERE message_id = $1")
        .bind(m_root)
        .fetch_one(&dst_db.pool)
        .await
        .unwrap();
    assert_eq!(react_cnt, 1);
    let pin_cnt: i64 =
        sqlx::query_scalar("SELECT count(*) FROM pinned_messages WHERE message_id = $1")
            .bind(m_root)
            .fetch_one(&dst_db.pool)
            .await
            .unwrap();
    assert_eq!(pin_cnt, 1);
    let restored_blob = tokio::fs::read(
        dst_storage_dir
            .path()
            .join(format!("imp-{}", file_id.simple())),
    )
    .await
    .unwrap();
    assert_eq!(restored_blob, file_bytes);

    // M22: Default restore refuses to merge into an already-existing workspace;
    // explicit opt-in (`allow_existing_workspace`) allows idempotent re-import with 0 new rows.
    assert!(
        crate::exports::import_workspace_archive(
            &dst_db.pool,
            &archive_path,
            dst_storage_dir.path(),
            Some("Sovereign-Pass-2026!"),
            true,
        )
        .await
        .is_err(),
        "M22: default import_workspace_archive must refuse merging into an existing workspace"
    );
    let reimport = crate::exports::import_workspace_archive_with_options(
        &dst_db.pool,
        &archive_path,
        dst_storage_dir.path(),
        Some("Sovereign-Pass-2026!"),
        true,
        crate::exports::WorkspaceRestoreOptions {
            allow_existing_workspace: true,
            allow_existing_user_role_grants: false,
        },
    )
    .await
    .unwrap();
    assert_eq!(reimport.channels_imported, 0);
    assert_eq!(reimport.messages_imported, 0);

    // 5. Single-channel export (member allowed on #general, forbidden on #dm-ab).
    let r_unauth_ch = http
        .post(format!("http://{addr}/v1/channels/{ch_dm_ab}/export"))
        .bearer_auth(&tok_carol)
        .json(&json!({ "format": "markdown", "include_attachments": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_unauth_ch.status(), 403);

    let ch_html_job: ExportJobDto = http
        .post(format!("http://{addr}/v1/channels/{ch_pub}/export"))
        .bearer_auth(&tok_carol)
        .json(&json!({ "format": "html", "include_attachments": false }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ch_html_job.status, "ready");
    let ch_html = http
        .get(format!(
            "http://{addr}/v1/exports/{}/download",
            ch_html_job.id
        ))
        .bearer_auth(&tok_carol)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(ch_html.contains("&lt;script&gt;world&lt;/script&gt;"));
    assert!(!ch_html.contains("<script>world</script>"));

    // 6. Personal GDPR export + 24h cooldown + cross-user access denied.
    let gdpr_job: ExportJobDto = http
        .post(format!("http://{addr}/v1/me/exports"))
        .bearer_auth(&tok_carol)
        .json(&json!({
            "format": "zip_html_jsonl",
            "include_messages": true,
            "include_attachments": true,
            "include_profile": true
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let r_cooldown = http
        .post(format!("http://{addr}/v1/me/exports"))
        .bearer_auth(&tok_carol)
        .json(&json!({ "format": "json" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_cooldown.status(), 409);
    for _ in 0..40 {
        let j: ExportJobDto = http
            .get(format!("http://{addr}/v1/exports/{}", gdpr_job.id))
            .bearer_auth(&tok_carol)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if j.status == "ready" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let r_bob_steal = http
        .get(format!("http://{addr}/v1/exports/{}/download", gdpr_job.id))
        .bearer_auth(&tok_bob)
        .send()
        .await
        .unwrap();
    assert_eq!(r_bob_steal.status(), 403);
    let gdpr_zip = http
        .get(format!("http://{addr}/v1/exports/{}/download", gdpr_job.id))
        .bearer_auth(&tok_carol)
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert!(gdpr_zip.starts_with(b"PK\x03\x04"));

    // 7. Audit Log CSV/JSONL export (including `category=exports` and `category=messages` alias) + SIEM stream.
    let audit_csv = http
        .get(format!(
            "http://{addr}/v1/audit_logs/export?workspace_id={ws_id}&format=csv&category=exports"
        ))
        .bearer_auth(&tok_alice)
        .send()
        .await
        .unwrap();
    assert_eq!(audit_csv.status(), 200);
    let csv_body = audit_csv.text().await.unwrap();
    assert!(csv_body.contains("workspace.export.created"));
    assert!(csv_body.contains("user.export_consent.enabled"));

    let audit_msgs = http
        .get(format!(
            "http://{addr}/v1/audit_logs/export?workspace_id={ws_id}&format=jsonl&category=messages"
        ))
        .bearer_auth(&tok_alice)
        .send()
        .await
        .unwrap();
    assert_eq!(audit_msgs.status(), 200);

    // M6: Free plan must be blocked from SIEM token creation and audit stream (403 siem_plan_required).
    let r_free_siem = http
        .post(format!("http://{addr}/v1/workspaces/{ws_id}/siem-tokens"))
        .bearer_auth(&tok_alice)
        .json(&json!({ "name": "Blocked Free SIEM" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_free_siem.status(), 403);
    let r_free_stream = http
        .get(format!(
            "http://{addr}/v1/workspaces/{ws_id}/audit_logs/stream?after_id=0"
        ))
        .bearer_auth(&tok_alice)
        .send()
        .await
        .unwrap();
    assert_eq!(r_free_stream.status(), 403);

    // Upgrade workspace to Business plan -> SIEM token creation & streaming succeed.
    sqlx::query(
        "INSERT INTO workspace_quotas (workspace_id, plan_tier) VALUES ($1, 'business')
         ON CONFLICT (workspace_id) DO UPDATE SET plan_tier = 'business'",
    )
    .bind(ws_id)
    .execute(&pool)
    .await
    .unwrap();

    let created_siem: CreatedSiemTokenDto = http
        .post(format!("http://{addr}/v1/workspaces/{ws_id}/siem-tokens"))
        .bearer_auth(&tok_alice)
        .json(&json!({ "name": "Datadog Prod" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(created_siem.token.starts_with("oar_siem_"));

    let setup_max_xid: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(tx_xid), 0) FROM audit_logs WHERE workspace_id = $1",
    )
    .bind(ws_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    wait_for_siem_xmin_past(&pool, setup_max_xid).await;

    let siem_resp = http
        .get(format!(
            "http://{addr}/v1/workspaces/{ws_id}/audit_logs/stream?after_id=0"
        ))
        .bearer_auth(&created_siem.token)
        .send()
        .await
        .unwrap();
    assert_eq!(siem_resp.status(), 200);
    let next_cur = siem_resp
        .headers()
        .get("x-oarchat-next-cursor")
        .expect("x-oarchat-next-cursor header")
        .to_str()
        .unwrap()
        .to_string();
    assert!(
        next_cur.contains(':'),
        "SIEM cursor must encode <tx_xid>:<id>, got {next_cur}"
    );
    let siem_ndjson = siem_resp.text().await.unwrap();
    assert!(siem_ndjson.contains("workspace.export.created"));
    assert!(!siem_ndjson.contains("CONSENTED_DM_ALICE_BOB_SECRET"));
    assert!(!siem_ndjson.contains("UNCONSENTED_DM_ALICE_CAROL_PRIVATE"));

    // Downgrade to Team plan -> existing SIEM token immediately blocked with 403!
    sqlx::query("UPDATE workspace_quotas SET plan_tier = 'team' WHERE workspace_id = $1")
        .bind(ws_id)
        .execute(&pool)
        .await
        .unwrap();
    let r_downgraded = http
        .get(format!(
            "http://{addr}/v1/workspaces/{ws_id}/audit_logs/stream?cursor={next_cur}"
        ))
        .bearer_auth(&created_siem.token)
        .send()
        .await
        .unwrap();
    assert_eq!(r_downgraded.status(), 403);
    sqlx::query("UPDATE workspace_quotas SET plan_tier = 'business' WHERE workspace_id = $1")
        .bind(ws_id)
        .execute(&pool)
        .await
        .unwrap();

    let r_revoke = http
        .delete(format!(
            "http://{addr}/v1/workspaces/{ws_id}/siem-tokens/{}",
            created_siem.item.id
        ))
        .bearer_auth(&tok_alice)
        .send()
        .await
        .unwrap();
    assert_eq!(r_revoke.status(), 200);
    let r_after_revoke = http
        .get(format!(
            "http://{addr}/v1/workspaces/{ws_id}/audit_logs/stream?after_id=0"
        ))
        .bearer_auth(&created_siem.token)
        .send()
        .await
        .unwrap();
    assert_eq!(r_after_revoke.status(), 403);

    // 8. Export 24h auto-GC deletes expired archive object and marks row expired.
    sqlx::query("UPDATE data_export_jobs SET expires_at = now() - interval '1 hour' WHERE id = $1")
        .bind(pub_job.id)
        .execute(&pool)
        .await
        .unwrap();
    let purged = crate::exports::purge_expired_exports(&state).await.unwrap();
    assert_eq!(purged, 1);
    let expired_status: String =
        sqlx::query_scalar("SELECT status FROM data_export_jobs WHERE id = $1")
            .bind(pub_job.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(expired_status, "expired");

    server_task.abort();
}

#[tokio::test]
async fn data_imports_all_six_platforms_end_to_end_postgres() {
    use oarchat_protocol::imports::{
        ImportChannelOverride, ImportJobDto, ImportMemberOverride, ImportPreviewResponse,
        ImportReportResponse, StartImportRequest, WorkspaceImportsResponse,
    };

    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();

    let ws_id = Uuid::new_v4();
    let alice = Uuid::new_v4();
    let bob = Uuid::new_v4();
    let carol = Uuid::new_v4();
    let ch_gen = Uuid::new_v4();

    for (uid, email, name) in [
        (alice, "alice@acme.io", "Alice Chen"),
        (bob, "bob@acme.io", "Bob Lin"),
        (carol, "carol@acme.io", "Carol Member"),
    ] {
        sqlx::query(
            "INSERT INTO users (id, email, display_name, password_hash, email_verified) VALUES ($1, $2, $3, 'hash-test', true)",
        )
        .bind(uid)
        .bind(email)
        .bind(name)
        .execute(&pool)
        .await
        .unwrap();
    }
    let ws_slug = format!("acme-imp-{}", &ws_id.simple().to_string()[..6]);
    sqlx::query(
        "INSERT INTO workspaces (id, name, slug, created_by) VALUES ($1, 'Acme Import', $2, $3)",
    )
    .bind(ws_id)
    .bind(&ws_slug)
    .bind(alice)
    .execute(&pool)
    .await
    .unwrap();
    for (uid, role) in [(alice, "owner"), (bob, "admin"), (carol, "member")] {
        sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, $3)")
            .bind(ws_id)
            .bind(uid)
            .bind(role)
            .execute(&pool)
            .await
            .unwrap();
    }
    sqlx::query(
        "INSERT INTO channels (id, workspace_id, name, topic, kind, created_by)
         VALUES ($1, $2, 'general', 'Pre-existing general', 'public', $3)",
    )
    .bind(ch_gen)
    .bind(ws_id)
    .bind(alice)
    .execute(&pool)
    .await
    .unwrap();
    for uid in [alice, bob, carol] {
        sqlx::query("INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2)")
            .bind(ch_gen)
            .bind(uid)
            .execute(&pool)
            .await
            .unwrap();
    }
    let pre_existing_msg = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO messages (id, channel_id, sender_id, seq, body, client_msg_id)
         VALUES ($1, $2, $3, 1, $4, $1)",
    )
    .bind(pre_existing_msg)
    .bind(ch_gen)
    .bind(alice)
    .bind(json!({ "text": "PRE_EXISTING_BASELINE_MSG" }))
    .execute(&pool)
    .await
    .unwrap();

    let secret = "5d9fad840274762a0719b0d6974f16e50580234e0ea064759c4cc34d1ea1ec4f".to_string();
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let (hub, _) = tokio::sync::broadcast::channel(128);
    let storage_dir = tempfile::tempdir().unwrap();
    let storage: std::sync::Arc<dyn crate::storage::Storage> =
        std::sync::Arc::new(LocalStorage::new(storage_dir.path().to_path_buf()));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret.clone(),
        hub,
        storage.clone(),
        format!("http://{addr}"),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let app = crate::api::router(state.clone());
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    let http = reqwest::Client::new();
    let tok_alice = crate::auth::issue_token(&secret, alice, 0).unwrap();
    let tok_bob = crate::auth::issue_token(&secret, bob, 0).unwrap();
    let tok_carol = crate::auth::issue_token(&secret, carol, 0).unwrap();

    // Helper: poll import job until terminal status.
    let poll_job = |job_id: Uuid, tok: String| {
        let http = http.clone();
        async move {
            for _ in 0..80 {
                let j: ImportJobDto = http
                    .get(format!("http://{addr}/v1/imports/{job_id}"))
                    .bearer_auth(&tok)
                    .send()
                    .await
                    .unwrap()
                    .json()
                    .await
                    .unwrap();
                if matches!(
                    j.status.as_str(),
                    "completed" | "failed" | "canceled" | "rolled_back"
                ) {
                    return j;
                }
                tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            }
            panic!("import job {job_id} timed out");
        }
    };

    // 0. RBAC red-lines: Member gets empty/false capabilities & 403 on upload; Admin allowed external but forbidden on OarChat native.
    let r_carol_list: WorkspaceImportsResponse = http
        .get(format!("http://{addr}/v1/workspaces/{ws_id}/imports"))
        .bearer_auth(&tok_carol)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!r_carol_list.can_import_external);
    assert!(!r_carol_list.can_import_oarchat);
    assert!(r_carol_list.jobs.is_empty());

    let r_carol_upload = http
        .post(format!(
            "http://{addr}/v1/workspaces/{ws_id}/imports/upload?source=slack&filename=slack.zip"
        ))
        .bearer_auth(&tok_carol)
        .body(crate::imports::tests::build_fixture_slack_zip())
        .send()
        .await
        .unwrap();
    assert_eq!(r_carol_upload.status(), 403);

    let r_bob_list: WorkspaceImportsResponse = http
        .get(format!("http://{addr}/v1/workspaces/{ws_id}/imports"))
        .bearer_auth(&tok_bob)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(r_bob_list.can_import_external);
    assert!(!r_bob_list.can_import_oarchat);

    let oar_enc_bytes = crate::imports::tests::build_fixture_oarchat_enc("OarPass2026!");
    let r_bob_oar = http
        .post(format!(
            "http://{addr}/v1/workspaces/{ws_id}/imports/upload?source=oarchat&filename=backup.oar.tar.gz.enc"
        ))
        .bearer_auth(&tok_bob)
        .header("x-oarchat-import-passphrase", "OarPass2026!")
        .body(oar_enc_bytes.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(r_bob_oar.status(), 403);

    // Security red-line over HTTP: path-traversal archive rejected with 400.
    let evil_zip = {
        let mut raw = Vec::new();
        let name = b"../../etc/passwd";
        raw.extend_from_slice(&0x04034b50u32.to_le_bytes());
        raw.extend_from_slice(&20u16.to_le_bytes());
        raw.extend_from_slice(&0u16.to_le_bytes());
        raw.extend_from_slice(&0u16.to_le_bytes());
        raw.extend_from_slice(&0u32.to_le_bytes());
        raw.extend_from_slice(&0u32.to_le_bytes());
        raw.extend_from_slice(&4u32.to_le_bytes());
        raw.extend_from_slice(&4u32.to_le_bytes());
        raw.extend_from_slice(&(name.len() as u16).to_le_bytes());
        raw.extend_from_slice(&0u16.to_le_bytes());
        raw.extend_from_slice(name);
        raw.extend_from_slice(b"evil");
        let cd_off = raw.len() as u32;
        raw.extend_from_slice(&0x02014b50u32.to_le_bytes());
        raw.extend_from_slice(&20u16.to_le_bytes());
        raw.extend_from_slice(&20u16.to_le_bytes());
        raw.extend_from_slice(&0u16.to_le_bytes());
        raw.extend_from_slice(&0u16.to_le_bytes());
        raw.extend_from_slice(&0u32.to_le_bytes());
        raw.extend_from_slice(&0u32.to_le_bytes());
        raw.extend_from_slice(&4u32.to_le_bytes());
        raw.extend_from_slice(&4u32.to_le_bytes());
        raw.extend_from_slice(&(name.len() as u16).to_le_bytes());
        raw.extend_from_slice(&0u16.to_le_bytes());
        raw.extend_from_slice(&0u16.to_le_bytes());
        raw.extend_from_slice(&0u16.to_le_bytes());
        raw.extend_from_slice(&0u16.to_le_bytes());
        raw.extend_from_slice(&0u32.to_le_bytes());
        raw.extend_from_slice(&0u32.to_le_bytes());
        raw.extend_from_slice(name);
        let cd_sz = raw.len() as u32 - cd_off;
        raw.extend_from_slice(&0x06054b50u32.to_le_bytes());
        raw.extend_from_slice(&0u16.to_le_bytes());
        raw.extend_from_slice(&0u16.to_le_bytes());
        raw.extend_from_slice(&1u16.to_le_bytes());
        raw.extend_from_slice(&1u16.to_le_bytes());
        raw.extend_from_slice(&cd_sz.to_le_bytes());
        raw.extend_from_slice(&cd_off.to_le_bytes());
        raw.extend_from_slice(&0u16.to_le_bytes());
        raw
    };
    let r_evil = http
        .post(format!(
            "http://{addr}/v1/workspaces/{ws_id}/imports/upload?source=slack&filename=evil.zip"
        ))
        .bearer_auth(&tok_alice)
        .body(evil_zip)
        .send()
        .await
        .unwrap();
    assert_eq!(r_evil.status(), 400);
    assert!(
        r_evil
            .text()
            .await
            .unwrap()
            .contains("import_path_traversal")
    );

    // 1. PLATFORM 1: SLACK -> Dry-Run 0-write -> Merge #general + Create #backend-rust + Skip archived ->
    //    Zero-Peek DM OFF -> Verify Report -> Post live msg -> 24h Precision Rollback!
    let slack_bytes = crate::imports::tests::build_fixture_slack_zip();
    let slack_prev: ImportPreviewResponse = http
        .post(format!(
            "http://{addr}/v1/workspaces/{ws_id}/imports/upload?source=slack&filename=slack.zip"
        ))
        .bearer_auth(&tok_alice)
        .body(slack_bytes)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(slack_prev.job.status, "previewed");
    assert!(slack_prev.has_direct_messages);
    let gen_prev = slack_prev
        .channels
        .iter()
        .find(|c| c.name == "general")
        .expect("Slack general preview");
    assert_eq!(gen_prev.conflict_channel_id, Some(ch_gen));

    // Dry-Run invariant: ZERO rows written to channels/messages/files!
    let ch_before: i64 =
        sqlx::query_scalar("SELECT count(*) FROM channels WHERE workspace_id = $1")
            .bind(ws_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let msg_before: i64 = sqlx::query_scalar("SELECT count(*) FROM messages WHERE channel_id = $1")
        .bind(ch_gen)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(ch_before, 1);
    assert_eq!(msg_before, 1);

    let slack_start = StartImportRequest {
        team_filter: None,
        zulip_topic_mode: None,
        slack_token: None,
        passphrase: None,
        include_direct_messages: false,
        preserve_threads_reactions_pins: true,
        silent_import: true,
        channel_overrides: vec![
            ImportChannelOverride {
                source_id: "C_GEN".into(),
                selected: true,
                action: "merge".into(),
                prefix: None,
            },
            ImportChannelOverride {
                source_id: "C_RUST".into(),
                selected: true,
                action: "create".into(),
                prefix: None,
            },
            ImportChannelOverride {
                source_id: "C_OLD".into(),
                selected: false,
                action: "skip".into(),
                prefix: None,
            },
        ],
        member_overrides: vec![ImportMemberOverride {
            source_id: "U_DAVE".into(),
            action: "departed".into(),
            target_user_id: None,
        }],
    };
    let r_start = http
        .post(format!(
            "http://{addr}/v1/imports/{}/start",
            slack_prev.job.id
        ))
        .bearer_auth(&tok_alice)
        .json(&slack_start)
        .send()
        .await
        .unwrap();
    assert_eq!(r_start.status(), 200);
    let slack_done = poll_job(slack_prev.job.id, tok_alice.clone()).await;
    assert_eq!(
        slack_done.status, "completed",
        "slack err: {:?}",
        slack_done.error_message
    );
    assert!(slack_done.can_rollback);
    assert_eq!(slack_done.imported_channels, 1); // backend-rust created
    assert_eq!(slack_done.merged_channels, 1); // general merged
    assert_eq!(slack_done.imported_messages, 4); // 3 in general + 1 in backend-rust (DM excluded!)
    assert_eq!(slack_done.imported_files, 1); // spec.txt restored

    // Verify Slack mrkdwn + Zero-Peek DM excluded + 0 push_outbox
    let dm_leak: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM messages WHERE body->>'text' LIKE '%SLACK_PRIVATE_DM_SECRET%'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(dm_leak, 0, "Zero-Peek DM must remain excluded by default");
    let push_cnt: i64 = sqlx::query_scalar("SELECT count(*) FROM push_outbox")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        push_cnt, 0,
        "silent import must emit zero push notifications"
    );
    let mrkdwn_ok: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM messages WHERE channel_id = $1 AND body->>'text' LIKE '%[OarChat Docs](https://oarchat.com)%'",
    )
    .bind(ch_gen)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        mrkdwn_ok, 1,
        "Slack mrkdwn link conversion must be preserved"
    );

    // Verify GET /v1/imports/{id}/report
    let slack_report: ImportReportResponse = http
        .get(format!(
            "http://{addr}/v1/imports/{}/report",
            slack_prev.job.id
        ))
        .bearer_auth(&tok_alice)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(slack_report.created_channel_ids.len(), 1);
    assert_eq!(slack_report.merged_channel_ids, vec![ch_gen]);

    // Post a live post-import message in #general, then execute 24h PRECISION ROLLBACK!
    let post_import_msg = Uuid::new_v4();
    let next_seq: i64 =
        sqlx::query_scalar("SELECT COALESCE(MAX(seq), 0) + 1 FROM messages WHERE channel_id = $1")
            .bind(ch_gen)
            .fetch_one(&pool)
            .await
            .unwrap();
    sqlx::query(
        "INSERT INTO messages (id, channel_id, sender_id, seq, body, client_msg_id)
         VALUES ($1, $2, $3, $4, $5, $1)",
    )
    .bind(post_import_msg)
    .bind(ch_gen)
    .bind(bob)
    .bind(next_seq)
    .bind(json!({ "text": "POST_IMPORT_LIVE_TEAM_MSG" }))
    .execute(&pool)
    .await
    .unwrap();

    let rb_job: ImportJobDto = http
        .post(format!(
            "http://{addr}/v1/imports/{}/rollback",
            slack_prev.job.id
        ))
        .bearer_auth(&tok_alice)
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(rb_job.status, "rolled_back");
    assert!(!rb_job.can_rollback);

    // Assert #backend-rust deleted, Slack messages deleted, baseline + post-import live msg 100% preserved!
    let rust_exists: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM channels WHERE workspace_id = $1 AND name = 'backend-rust'",
    )
    .bind(ws_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        rust_exists, 0,
        "rolled-back created channel must be removed"
    );
    let remaining_gen_msgs: Vec<String> = sqlx::query_scalar(
        "SELECT body->>'text' FROM messages WHERE channel_id = $1 ORDER BY seq ASC",
    )
    .bind(ch_gen)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        remaining_gen_msgs,
        vec![
            "PRE_EXISTING_BASELINE_MSG".to_string(),
            "POST_IMPORT_LIVE_TEAM_MSG".to_string()
        ],
        "24h precision rollback must preserve pre-existing and post-import messages 100%"
    );

    // 2. PLATFORM 2: MATTERMOST -> Multi-team filter (`eng`) + Owner DM opt-in!
    let mm_prev: ImportPreviewResponse = http
        .post(format!(
            "http://{addr}/v1/workspaces/{ws_id}/imports/upload?source=mattermost&filename=mm.zip"
        ))
        .bearer_auth(&tok_alice)
        .body(crate::imports::tests::build_fixture_mattermost_zip())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(mm_prev.teams.len(), 2);
    let mm_reprev: ImportPreviewResponse = http
        .post(format!(
            "http://{addr}/v1/imports/{}/preview",
            mm_prev.job.id
        ))
        .bearer_auth(&tok_alice)
        .json(&json!({ "team_filter": "eng" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(mm_reprev.channels.iter().any(|c| c.name == "mm-core"));
    assert!(!mm_reprev.channels.iter().any(|c| c.name == "deals"));

    http.post(format!("http://{addr}/v1/imports/{}/start", mm_prev.job.id))
        .bearer_auth(&tok_alice)
        .json(&json!({
            "team_filter": "eng",
            "include_direct_messages": true,
            "preserve_threads_reactions_pins": true,
            "silent_import": true
        }))
        .send()
        .await
        .unwrap();
    let mm_done = poll_job(mm_prev.job.id, tok_alice.clone()).await;
    assert_eq!(
        mm_done.status, "completed",
        "mm err: {:?}",
        mm_done.error_message
    );
    assert_eq!(mm_done.imported_files, 1);
    let mm_dm_ok: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM messages WHERE body->>'text' = 'MM_PRIVATE_DM_SECRET'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        mm_dm_ok, 1,
        "Owner explicit DM opt-in must import Mattermost direct_post"
    );

    // 3. PLATFORM 3: ZULIP -> Stream->Channel + Topic->Thread + Zero-Peek DM OFF!
    let zulip_prev: ImportPreviewResponse = http
        .post(format!(
            "http://{addr}/v1/workspaces/{ws_id}/imports/upload?source=zulip&filename=zulip.tar.gz&zulip_topic_mode=thread"
        ))
        .bearer_auth(&tok_alice)
        .body(crate::imports::tests::build_fixture_zulip_targz())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(zulip_prev.channels.iter().any(|c| c.name == "zulip-design"));
    http.post(format!(
        "http://{addr}/v1/imports/{}/start",
        zulip_prev.job.id
    ))
    .bearer_auth(&tok_alice)
    .json(&json!({
        "zulip_topic_mode": "thread",
        "include_direct_messages": false,
        "silent_import": true
    }))
    .send()
    .await
    .unwrap();
    let zulip_done = poll_job(zulip_prev.job.id, tok_alice.clone()).await;
    assert_eq!(
        zulip_done.status, "completed",
        "zulip err: {:?}",
        zulip_done.error_message
    );
    assert_eq!(zulip_done.imported_threads, 1);
    assert_eq!(zulip_done.imported_files, 1);
    let zulip_dm_leak: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM messages WHERE body->>'text' = 'ZULIP_PRIVATE_DM_SECRET'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(zulip_dm_leak, 0);

    // 4. PLATFORM 4: ROCKET.CHAT (executed by Admin Bob!) -> CSV + tmid Thread!
    let rc_prev: ImportPreviewResponse = http
        .post(format!(
            "http://{addr}/v1/workspaces/{ws_id}/imports/upload?source=rocketchat&filename=rc.zip"
        ))
        .bearer_auth(&tok_bob)
        .body(crate::imports::tests::build_fixture_rocketchat_csv_zip())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(rc_prev.channels.iter().any(|c| c.name == "rc-ops"));
    http.post(format!("http://{addr}/v1/imports/{}/start", rc_prev.job.id))
        .bearer_auth(&tok_bob)
        .json(&json!({ "include_direct_messages": false, "silent_import": true }))
        .send()
        .await
        .unwrap();
    let rc_done = poll_job(rc_prev.job.id, tok_bob.clone()).await;
    assert_eq!(
        rc_done.status, "completed",
        "rc err: {:?}",
        rc_done.error_message
    );
    assert_eq!(rc_done.imported_messages, 2);
    assert_eq!(rc_done.imported_threads, 1);

    // 5. PLATFORM 5: DISCORD (DiscordChatExporter ZIP + --media + Category + Reply + Pin)!
    let dc_prev: ImportPreviewResponse = http
        .post(format!(
            "http://{addr}/v1/workspaces/{ws_id}/imports/upload?source=discord&filename=dc.zip"
        ))
        .bearer_auth(&tok_alice)
        .body(crate::imports::tests::build_fixture_discord_zip())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let dc_ch = dc_prev
        .channels
        .iter()
        .find(|c| c.name == "dc-releases")
        .expect("dc-releases present in preview");
    // H1: Discord guild channels lack VIEW_CHANNEL permission overwrites -> default to skipped until explicitly opted in.
    assert!(
        !dc_ch.default_selected && dc_ch.default_action == "skip",
        "H1: Discord guild channel must default to skipped in Dry-Run preview"
    );
    http.post(format!("http://{addr}/v1/imports/{}/start", dc_prev.job.id))
        .bearer_auth(&tok_alice)
        .json(&json!({
            "include_direct_messages": false,
            "silent_import": true,
            "channel_overrides": [{ "source_id": dc_ch.source_id, "selected": true, "action": "create" }]
        }))
        .send()
        .await
        .unwrap();
    let dc_done = poll_job(dc_prev.job.id, tok_alice.clone()).await;
    assert_eq!(
        dc_done.status, "completed",
        "dc err: {:?}",
        dc_done.error_message
    );
    assert_eq!(dc_done.imported_messages, 2);
    assert_eq!(dc_done.imported_files, 1);
    let dc_cat: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM channel_categories WHERE workspace_id = $1 AND name = 'Engineering'",
    )
    .bind(ws_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        dc_cat, 1,
        "Discord guild category must be mapped to channel_categories"
    );

    // 6. PLATFORM 6: OARCHAT NATIVE AES-256-GCM (.oar.tar.gz.enc) -> wrong passphrase fails, right succeeds!
    let r_bad_pass = http
        .post(format!(
            "http://{addr}/v1/workspaces/{ws_id}/imports/upload?source=oarchat&filename=backup.oar.tar.gz.enc"
        ))
        .bearer_auth(&tok_alice)
        .header("x-oarchat-import-passphrase", "WRONG_PASS")
        .body(oar_enc_bytes.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(r_bad_pass.status(), 400);
    assert!(
        r_bad_pass
            .text()
            .await
            .unwrap()
            .contains("import_bad_passphrase")
    );

    let oar_prev: ImportPreviewResponse = http
        .post(format!(
            "http://{addr}/v1/workspaces/{ws_id}/imports/upload?source=oarchat&filename=backup.oar.tar.gz.enc"
        ))
        .bearer_auth(&tok_alice)
        .header("x-oarchat-import-passphrase", "OarPass2026!")
        .body(oar_enc_bytes)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(oar_prev.encrypted);
    assert!(oar_prev.channels.iter().any(|c| c.name == "oar-restored"));
    http.post(format!(
        "http://{addr}/v1/imports/{}/start",
        oar_prev.job.id
    ))
    .bearer_auth(&tok_alice)
    .json(&json!({
        "passphrase": "OarPass2026!",
        "include_direct_messages": false,
        "silent_import": true
    }))
    .send()
    .await
    .unwrap();
    let oar_done = poll_job(oar_prev.job.id, tok_alice.clone()).await;
    assert_eq!(
        oar_done.status, "completed",
        "oar err: {:?}",
        oar_done.error_message
    );
    assert_eq!(oar_done.imported_messages, 1);
    assert_eq!(oar_done.imported_files, 1);

    // 7. Global invariants: ZERO push_outbox across all 6 imports + complete audit trail!
    let final_push: i64 = sqlx::query_scalar("SELECT count(*) FROM push_outbox")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        final_push, 0,
        "all 6 silent imports must produce 0 push notifications"
    );
    let audit_actions: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT action FROM audit_logs WHERE workspace_id = $1 AND action LIKE 'workspace.import.%'",
    )
    .bind(ws_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    for expected in [
        "workspace.import.previewed",
        "workspace.import.started",
        "workspace.import.completed",
        "workspace.import.rolled_back",
    ] {
        assert!(
            audit_actions.iter().any(|a| a == expected),
            "missing audit action {expected}, got: {audit_actions:?}"
        );
    }

    server_task.abort();
}

#[tokio::test]
async fn audit_33_security_and_correctness_regressions_postgres() {
    use oarchat_protocol::exports::{ExportConsentRemindResponse, ExportJobDto};
    use oarchat_protocol::imports::{
        ImportChannelOverride, ImportJobDto, ImportPreviewResponse, StartImportRequest,
    };

    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();

    // Seed Workspace A (alice owner, bob admin, carol member) + Workspace B (outsider + bob active)
    let ws_a = Uuid::new_v4();
    let ws_b = Uuid::new_v4();
    let alice = Uuid::new_v4();
    let bob = Uuid::new_v4();
    let carol = Uuid::new_v4();
    let outsider = Uuid::new_v4();
    let ch_a_gen = Uuid::new_v4();
    let ch_b_gen = Uuid::new_v4();
    let ch_a_dm_ac = Uuid::new_v4();

    for (uid, email, name) in [
        (alice, "alice@audit.io", "Alice Owner"),
        (bob, "bob@audit.io", "Bob Admin"),
        (carol, "carol@audit.io", "Carol Member"),
        (outsider, "outsider@wsb.io", "Workspace B Outsider"),
    ] {
        sqlx::query(
            "INSERT INTO users (id, email, display_name, password_hash, email_verified) VALUES ($1, $2, $3, 'hash-test', true)",
        )
        .bind(uid)
        .bind(email)
        .bind(name)
        .execute(&pool)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO workspaces (id, name, slug, created_by) VALUES ($1, 'WS Alpha', $2, $3)",
    )
    .bind(ws_a)
    .bind(format!("ws-a-{}", &ws_a.simple().to_string()[..6]))
    .bind(alice)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO workspaces (id, name, slug, created_by) VALUES ($1, 'WS Beta', $2, $3)",
    )
    .bind(ws_b)
    .bind(format!("ws-b-{}", &ws_b.simple().to_string()[..6]))
    .bind(outsider)
    .execute(&pool)
    .await
    .unwrap();
    for (ws, uid, role) in [
        (ws_a, alice, "owner"),
        (ws_a, bob, "admin"),
        (ws_a, carol, "member"),
        (ws_b, outsider, "owner"),
        (ws_b, bob, "member"),
        (ws_b, alice, "member"),
    ] {
        sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, $3)")
            .bind(ws)
            .bind(uid)
            .bind(role)
            .execute(&pool)
            .await
            .unwrap();
    }
    sqlx::query("INSERT INTO channels (id, workspace_id, name, topic, kind, created_by, last_seq) VALUES ($1, $2, 'general', 'WS A general', 'public', $3, 3)")
        .bind(ch_a_gen)
        .bind(ws_a)
        .bind(alice)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO channels (id, workspace_id, name, topic, kind, created_by, last_seq) VALUES ($1, $2, 'general', 'WS B general', 'public', $3, 1)")
        .bind(ch_b_gen)
        .bind(ws_b)
        .bind(outsider)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO channels (id, workspace_id, name, topic, kind, dm_key, created_by, last_seq) VALUES ($1, $2, 'dm-ac', '', 'direct', $3, $4, 1)")
        .bind(ch_a_dm_ac)
        .bind(ws_a)
        .bind(format!("{alice}:{carol}"))
        .bind(alice)
        .execute(&pool)
        .await
        .unwrap();
    for (cid, uid, read_seq) in [
        (ch_a_gen, alice, 3i64),
        (ch_a_gen, bob, 0i64), // Bob has 1 real unread root msg (seq=1) before silent import (#22)
        (ch_a_gen, carol, 3i64),
        (ch_b_gen, outsider, 1i64),
        (ch_b_gen, bob, 1i64),
        (ch_b_gen, alice, 1i64),
        (ch_a_dm_ac, alice, 1i64),
        (ch_a_dm_ac, carol, 1i64),
    ] {
        sqlx::query(
            "INSERT INTO channel_members (channel_id, user_id, last_read_seq) VALUES ($1, $2, $3)",
        )
        .bind(cid)
        .bind(uid)
        .bind(read_seq)
        .execute(&pool)
        .await
        .unwrap();
    }

    // Pre-existing msg in #general (seq 1) + soft-deleted root (seq 2) + orphan reply under deleted root (seq 3) (#33)
    let m_a_live = Uuid::new_v4();
    let m_a_del_root = Uuid::new_v4();
    let m_a_orphan_rep = Uuid::new_v4();
    sqlx::query("INSERT INTO messages (id, channel_id, sender_id, seq, body, client_msg_id) VALUES ($1, $2, $3, 1, $4, $1)")
        .bind(m_a_live).bind(ch_a_gen).bind(alice).bind(json!({"text": "WS_A_EXISTING_LIVE"})).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO messages (id, channel_id, sender_id, seq, body, client_msg_id, deleted_at) VALUES ($1, $2, $3, 2, $4, $1, now())")
        .bind(m_a_del_root).bind(ch_a_gen).bind(alice).bind(json!({"text": "DELETED_ROOT"})).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO messages (id, channel_id, parent_id, sender_id, seq, body, client_msg_id) VALUES ($1, $2, $3, $4, 3, $5, $1)")
        .bind(m_a_orphan_rep).bind(ch_a_gen).bind(m_a_del_root).bind(bob).bind(json!({"text": "ORPHAN_REPLY_UNDER_DELETED_ROOT"})).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO messages (id, channel_id, sender_id, seq, body, client_msg_id) VALUES ($1, $2, $3, 1, $4, $1)")
        .bind(Uuid::new_v4()).bind(ch_b_gen).bind(outsider).bind(json!({"text": "WS_B_BASELINE_SECRET"})).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO messages (id, channel_id, sender_id, seq, body, client_msg_id) VALUES ($1, $2, $3, 1, $4, $1)")
        .bind(Uuid::new_v4()).bind(ch_a_dm_ac).bind(carol).bind(json!({"text": "CAROL_DEACTIVATED_UNCONSENTED_DM_SECRET"})).execute(&pool).await.unwrap();

    let secret = "5d9fad840274762a0719b0d6974f16e50580234e0ea064759c4cc34d1ea1ec4f".to_string();
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let (hub, _) = tokio::sync::broadcast::channel(128);
    let storage_dir = tempfile::tempdir().unwrap();
    let storage: std::sync::Arc<dyn crate::storage::Storage> =
        std::sync::Arc::new(LocalStorage::new(storage_dir.path().to_path_buf()));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret.clone(),
        hub,
        storage.clone(),
        format!("http://{addr}"),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let app = crate::api::router(state.clone());
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });
    let http = reqwest::Client::new();
    let tok_alice = crate::auth::issue_token(&secret, alice, 0).unwrap();
    let tok_bob = crate::auth::issue_token(&secret, bob, 0).unwrap();

    let poll_imp = |job_id: Uuid, tok: String| {
        let http = http.clone();
        async move {
            for _ in 0..240 {
                let j: ImportJobDto = http
                    .get(format!("http://{addr}/v1/imports/{job_id}"))
                    .bearer_auth(&tok)
                    .send()
                    .await
                    .unwrap()
                    .json()
                    .await
                    .unwrap();
                if matches!(
                    j.status.as_str(),
                    "completed" | "failed" | "canceled" | "rolled_back"
                ) {
                    return j;
                }
                tokio::time::sleep(std::time::Duration::from_millis(35)).await;
            }
            panic!("import {job_id} timed out");
        }
    };
    let poll_exp = |job_id: Uuid, tok: String| {
        let http = http.clone();
        async move {
            for _ in 0..240 {
                let j: ExportJobDto = http
                    .get(format!("http://{addr}/v1/exports/{job_id}"))
                    .bearer_auth(&tok)
                    .send()
                    .await
                    .unwrap()
                    .json()
                    .await
                    .unwrap();
                if matches!(j.status.as_str(), "ready" | "failed" | "canceled") {
                    return j;
                }
                tokio::time::sleep(std::time::Duration::from_millis(35)).await;
            }
            panic!("export {job_id} timed out");
        }
    };

    // === #25: Strict boolean consent validation & malformed legacy DB safety ===
    let r_bad_pref = http
        .patch(format!("http://{addr}/v1/me/preferences"))
        .bearer_auth(&tok_alice)
        .json(&json!({ "privacy": { "export_dm_consent": "1" } }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_bad_pref.status(), 400);
    // Inject legacy corrupted string directly in DB -> consent_summary MUST NOT panic and treats as false!
    sqlx::query("INSERT INTO user_preferences (user_id, data) VALUES ($1, $2) ON CONFLICT (user_id) DO UPDATE SET data = $2")
        .bind(carol)
        .bind(json!({ "privacy": { "export_dm_consent": "not_a_bool" } }))
        .execute(&pool).await.unwrap();
    let cs = crate::exports::consent_summary(&pool, ws_a, alice)
        .await
        .unwrap();
    assert_eq!(cs.consented_members, 0);

    // Enable strict boolean true for Alice only
    let r_ok_pref = http
        .patch(format!("http://{addr}/v1/me/preferences"))
        .bearer_auth(&tok_alice)
        .json(&json!({ "privacy": { "export_dm_consent": true } }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_ok_pref.status(), 200);

    // === #24: remind_consent & workspace_migration enqueue REAL mail_outbox jobs ===
    let rem: ExportConsentRemindResponse = http
        .post(format!(
            "http://{addr}/v1/workspaces/{ws_a}/exports/remind-consent"
        ))
        .bearer_auth(&tok_alice)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(rem.reminded_count, 2); // Bob & Carol
    let rem_mail: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM mail_outbox WHERE kind = 'export_consent_reminder'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(rem_mail, 2);

    // === #04 [CRITICAL]: Deactivate unconsented Carol -> workspace_migration MUST STILL EXCLUDE Alice-Carol DM! ===
    sqlx::query(
        "UPDATE memberships SET deactivated_at = now() WHERE workspace_id = $1 AND user_id = $2",
    )
    .bind(ws_a)
    .bind(carol)
    .execute(&pool)
    .await
    .unwrap();
    let mig_job: ExportJobDto = http
        .post(format!("http://{addr}/v1/workspaces/{ws_a}/exports"))
        .bearer_auth(&tok_alice)
        .json(&json!({ "scope": "workspace_migration", "include_attachments": false }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let mig_ready = poll_exp(mig_job.id, tok_alice.clone()).await;
    assert_eq!(mig_ready.status, "ready");
    let mig_bytes = http
        .get(format!("http://{addr}/v1/exports/{}/download", mig_job.id))
        .bearer_auth(&tok_alice)
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    let mig_entries = crate::imports::parsers::read_targz_safe(&mig_bytes).unwrap();
    let mig_msgs = String::from_utf8_lossy(mig_entries.get("data/messages.jsonl").unwrap());
    assert!(
        !mig_msgs.contains("CAROL_DEACTIVATED_UNCONSENTED_DM_SECRET"),
        "#04 CRITICAL: deactivated unconsented member DM leaked into migration archive!"
    );
    let notice_mail: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM mail_outbox WHERE kind = 'workspace_migration_notice'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(notice_mail, 2); // active members Alice & Bob

    // === #33: Readable public export MUST exclude ORPHAN_REPLY_UNDER_DELETED_ROOT ===
    let pub_job: ExportJobDto = http
        .post(format!("http://{addr}/v1/workspaces/{ws_a}/exports"))
        .bearer_auth(&tok_alice)
        .json(&json!({ "scope": "workspace_public", "include_attachments": false }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let pub_ready = poll_exp(pub_job.id, tok_alice.clone()).await;
    assert_eq!(pub_ready.status, "ready");
    let pub_zip = http
        .get(format!("http://{addr}/v1/exports/{}/download", pub_job.id))
        .bearer_auth(&tok_alice)
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    let pub_entries = crate::imports::parsers::read_zip_safe(&pub_zip).unwrap();
    let pub_jsonl = String::from_utf8_lossy(pub_entries.get("messages.jsonl").unwrap());
    assert!(pub_jsonl.contains("WS_A_EXISTING_LIVE"));
    assert!(!pub_jsonl.contains("ORPHAN_REPLY_UNDER_DELETED_ROOT"));

    // === #26: Personal export for Alice (member of BOTH WS A & WS B, both having #general) has 2 distinct HTML paths ===
    let pers_job: ExportJobDto = http
        .post(format!("http://{addr}/v1/me/exports"))
        .bearer_auth(&tok_alice)
        .json(&json!({ "format": "zip_html_jsonl", "include_messages": true, "include_attachments": false, "include_profile": false }))
        .send().await.unwrap().json().await.unwrap();
    let pers_ready = poll_exp(pers_job.id, tok_alice.clone()).await;
    assert_eq!(pers_ready.status, "ready");
    let pers_zip = http
        .get(format!("http://{addr}/v1/exports/{}/download", pers_job.id))
        .bearer_auth(&tok_alice)
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    let pers_entries = crate::imports::parsers::read_zip_safe(&pers_zip).unwrap();
    let html_files: Vec<&String> = pers_entries
        .keys()
        .filter(|k| k.starts_with("channels/") && k.ends_with(".html"))
        .collect();
    assert!(
        html_files.len() >= 2,
        "#26: expected >=2 distinct channel HTML files across 2 workspaces, got {html_files:?}"
    );

    // === #06: Deactivated workspace member cannot create OR download channel export ===
    let bob_ch_exp: ExportJobDto = http
        .post(format!("http://{addr}/v1/channels/{ch_a_gen}/export"))
        .bearer_auth(&tok_bob)
        .json(&json!({ "format": "jsonl", "include_attachments": false }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(bob_ch_exp.status, "ready");
    sqlx::query(
        "UPDATE memberships SET deactivated_at = now() WHERE workspace_id = $1 AND user_id = $2",
    )
    .bind(ws_a)
    .bind(bob)
    .execute(&pool)
    .await
    .unwrap();
    let r_deact_create = http
        .post(format!("http://{addr}/v1/channels/{ch_a_gen}/export"))
        .bearer_auth(&tok_bob)
        .json(&json!({ "format": "jsonl", "include_attachments": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_deact_create.status(), 403);
    let r_deact_dl = http
        .get(format!(
            "http://{addr}/v1/exports/{}/download",
            bob_ch_exp.id
        ))
        .bearer_auth(&tok_bob)
        .send()
        .await
        .unwrap();
    assert_eq!(r_deact_dl.status(), 403);
    // Reactivate Bob for remaining import tests
    sqlx::query(
        "UPDATE memberships SET deactivated_at = NULL WHERE workspace_id = $1 AND user_id = $2",
    )
    .bind(ws_a)
    .bind(bob)
    .execute(&pool)
    .await
    .unwrap();

    // === #01 [CRITICAL]: OarChat archive referencing Workspace B's channel UUID MUST NOT write into Workspace B ===
    let cross_ws_oar = {
        use crate::exports::{
            ExportManifest, ExportedChannel, ExportedMessage, ExportedUser, TarGzWriter,
        };
        let mut tar = TarGzWriter::new();
        let ts = chrono::Utc::now();
        let u = serde_json::to_string(&ExportedUser {
            id: alice,
            email: "alice@audit.io".into(),
            display_name: "Alice".into(),
            title: None,
            role: "owner".into(),
            deactivated: false,
            created_at: ts,
            is_member: true,
            deactivated_at: None,
        })
        .unwrap()
            + "\n";
        let c = serde_json::to_string(&ExportedChannel {
            id: ch_b_gen,
            name: "hijack-attempt".into(),
            topic: "".into(),
            kind: "public".into(),
            created_by: alice,
            created_at: ts,
            dm_key: None,
            member_ids: vec![alice],
        })
        .unwrap()
            + "\n";
        let m = serde_json::to_string(&ExportedMessage {
            id: Uuid::new_v4(),
            channel_id: ch_b_gen,
            parent_id: None,
            sender_id: alice,
            sender_name: "Alice".into(),
            seq: 1,
            body: json!({"text": "CROSS_WS_POISON"}),
            created_at: ts,
            edited_at: None,
        })
        .unwrap()
            + "\n";
        let manifest = ExportManifest {
            schema_version: 1,
            exported_at: ts,
            scope: "workspace_migration".into(),
            workspace_id: Some(ws_a),
            workspace_name: Some("X".into()),
            workspace_slug: Some("x".into()),
            message_count: 1,
            channel_count: 1,
            file_count: 0,
            consented_dm_users: 0,
            file_checksums: Default::default(),
        };
        tar.add_bytes("data/users.jsonl", u.as_bytes()).unwrap();
        tar.add_bytes("data/channels.jsonl", c.as_bytes()).unwrap();
        tar.add_bytes("data/messages.jsonl", m.as_bytes()).unwrap();
        tar.add_bytes("data/files.jsonl", b"").unwrap();
        tar.add_bytes("data/reactions.jsonl", b"").unwrap();
        tar.add_bytes("data/pins.jsonl", b"").unwrap();
        tar.add_bytes("manifest.json", &serde_json::to_vec(&manifest).unwrap())
            .unwrap();
        tar.finish().unwrap()
    };
    let oar_prev: ImportPreviewResponse = http
        .post(format!("http://{addr}/v1/workspaces/{ws_a}/imports/upload?source=oarchat&filename=cross.oar.tar.gz"))
        .bearer_auth(&tok_alice)
        .body(cross_ws_oar)
        .send().await.unwrap().json().await.unwrap();
    http.post(format!(
        "http://{addr}/v1/imports/{}/start",
        oar_prev.job.id
    ))
    .bearer_auth(&tok_alice)
    .json(&json!({ "silent_import": true }))
    .send()
    .await
    .unwrap();
    let oar_done = poll_imp(oar_prev.job.id, tok_alice.clone()).await;
    assert_eq!(oar_done.status, "completed");
    let poisoned_in_ws_b: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM messages WHERE channel_id = $1 AND body->>'text' = 'CROSS_WS_POISON'",
    )
    .bind(ch_b_gen)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        poisoned_in_ws_b, 0,
        "#01 CRITICAL: cross-workspace write into Workspace B channel!"
    );

    // === #07 + #14 + #16 + #22 + #03 [CRITICAL]: Slack import -> Admin DM 403, no WS B PII, concurrent start 409, silent unread=0/1, rollback preserves post-import reply & channel ===
    let slack_bytes = crate::imports::tests::build_fixture_slack_zip();
    let slack_prev: ImportPreviewResponse = http
        .post(format!(
            "http://{addr}/v1/workspaces/{ws_a}/imports/upload?source=slack&filename=slack.zip"
        ))
        .bearer_auth(&tok_bob)
        .body(slack_bytes)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    // #07: Admin Bob gets 403 when trying include_direct_messages = true
    let r_bob_dm = http
        .post(format!(
            "http://{addr}/v1/imports/{}/start",
            slack_prev.job.id
        ))
        .bearer_auth(&tok_bob)
        .json(&json!({ "include_direct_messages": true, "silent_import": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        r_bob_dm.status(),
        403,
        "#07: Admin must be forbidden from enabling DM imports"
    );

    // #16: Concurrent start requests -> strictly ONE 200 and ONE 409!
    let start_body = StartImportRequest {
        team_filter: None,
        zulip_topic_mode: None,
        slack_token: None,
        passphrase: None,
        include_direct_messages: false,
        preserve_threads_reactions_pins: true,
        silent_import: true,
        channel_overrides: vec![
            ImportChannelOverride {
                source_id: "C_GEN".into(),
                selected: true,
                action: "merge".into(),
                prefix: None,
            },
            ImportChannelOverride {
                source_id: "C_RUST".into(),
                selected: true,
                action: "create".into(),
                prefix: None,
            },
        ],
        member_overrides: Vec::new(),
    };
    let (r1, r2) = tokio::join!(
        http.post(format!(
            "http://{addr}/v1/imports/{}/start",
            slack_prev.job.id
        ))
        .bearer_auth(&tok_alice)
        .json(&start_body)
        .send(),
        http.post(format!(
            "http://{addr}/v1/imports/{}/start",
            slack_prev.job.id
        ))
        .bearer_auth(&tok_alice)
        .json(&start_body)
        .send(),
    );
    let statuses = [r1.unwrap().status().as_u16(), r2.unwrap().status().as_u16()];
    assert!(
        (statuses[0] == 200 && statuses[1] == 409) || (statuses[0] == 409 && statuses[1] == 200),
        "#16: expected exactly one 200 and one 409 on concurrent start, got {statuses:?}"
    );
    let slack_done = poll_imp(slack_prev.job.id, tok_alice.clone()).await;
    assert_eq!(
        slack_done.status, "completed",
        "slack err: {:?}",
        slack_done.error_message
    );

    // #22: Silent import unread counts: newly created #backend-rust = 0 unread; merged #general keeps Bob's 1 pre-existing unread!
    let bob_chs = crate::db::channels_for_user(&pool, ws_a, bob)
        .await
        .unwrap();
    let rust_dto = bob_chs
        .iter()
        .find(|c| c.name == "backend-rust")
        .expect("backend-rust visible to Bob");
    let gen_dto = bob_chs
        .iter()
        .find(|c| c.id == ch_a_gen)
        .expect("general visible to Bob");
    assert_eq!(
        rust_dto.unread_count, 0,
        "#22: newly created silent-imported channel must have 0 unread"
    );
    assert_eq!(
        gen_dto.unread_count, 1,
        "#22: merged channel must keep pre-existing unread without counting silent history"
    );

    // #03 [CRITICAL]: Post (a) live reply under an imported Slack thread root in #general AND (b) live post-import message inside newly created #backend-rust, then rollback!
    let imported_root: Uuid = sqlx::query_scalar(
        "SELECT id FROM messages WHERE channel_id = $1 AND parent_id IS NULL AND body->>'text' LIKE '%OarChat Docs%'",
    )
    .bind(ch_a_gen).fetch_one(&pool).await.unwrap();
    let live_reply_id = Uuid::new_v4();
    let next_gen_seq: i64 =
        sqlx::query_scalar("SELECT COALESCE(MAX(seq),0)+1 FROM messages WHERE channel_id = $1")
            .bind(ch_a_gen)
            .fetch_one(&pool)
            .await
            .unwrap();
    sqlx::query("INSERT INTO messages (id, channel_id, parent_id, sender_id, seq, body, client_msg_id) VALUES ($1, $2, $3, $4, $5, $6, $1)")
        .bind(live_reply_id).bind(ch_a_gen).bind(imported_root).bind(bob).bind(next_gen_seq)
        .bind(json!({"text": "POST_IMPORT_REPLY_ON_IMPORTED_ROOT"})).execute(&pool).await.unwrap();

    let live_in_new_ch = Uuid::new_v4();
    let next_rust_seq: i64 =
        sqlx::query_scalar("SELECT COALESCE(MAX(seq),0)+1 FROM messages WHERE channel_id = $1")
            .bind(rust_dto.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    sqlx::query("INSERT INTO messages (id, channel_id, sender_id, seq, body, client_msg_id) VALUES ($1, $2, $3, $4, $5, $1)")
        .bind(live_in_new_ch).bind(rust_dto.id).bind(bob).bind(next_rust_seq)
        .bind(json!({"text": "POST_IMPORT_MSG_IN_NEW_CHANNEL"})).execute(&pool).await.unwrap();

    let rb_done: ImportJobDto = http
        .post(format!(
            "http://{addr}/v1/imports/{}/rollback",
            slack_prev.job.id
        ))
        .bearer_auth(&tok_alice)
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(rb_done.status, "rolled_back");
    let reply_survived: i64 = sqlx::query_scalar("SELECT count(*) FROM messages WHERE id = $1")
        .bind(live_reply_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let new_ch_msg_survived: i64 =
        sqlx::query_scalar("SELECT count(*) FROM messages WHERE id = $1")
            .bind(live_in_new_ch)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        reply_survived, 1,
        "#03 CRITICAL: rollback cascade-deleted post-import reply!"
    );
    assert_eq!(
        new_ch_msg_survived, 1,
        "#03 CRITICAL: rollback cascade-deleted post-import message in created channel!"
    );

    // === #09 + #10 [HIGH - Reproduced]: Sequential Mattermost eng -> sales team imports do NOT collide or overwrite blobs! ===
    let mm_two_team_zip = {
        let mut z = crate::exports::ZipWriter::new();
        let lines = [
            json!({ "type": "version", "version": 1 }),
            json!({ "type": "team", "team": { "name": "eng", "display_name": "Engineering" } }),
            json!({ "type": "team", "team": { "name": "sales", "display_name": "Sales" } }),
            json!({ "type": "user", "user": { "username": "alice", "email": "alice@audit.io" } }),
            json!({ "type": "user", "user": { "username": "outsider", "email": "outsider@wsb.io" } }),
            json!({ "type": "channel", "channel": { "team": "eng", "name": "eng-room", "type": "O" } }),
            json!({ "type": "channel", "channel": { "team": "sales", "name": "sales-room", "type": "O" } }),
            json!({ "type": "channel", "channel": { "team": "eng", "name": "general", "type": "P" } }), // #05 private vs public + #17 0 members
            json!({ "type": "post", "post": { "team": "eng", "channel": "eng-room", "user": "alice", "message": "ENG_BATCH_MSG", "create_at": 1734510000000i64, "attachments": [{ "path": "eng.txt" }] } }),
            json!({ "type": "post", "post": { "team": "sales", "channel": "sales-room", "user": "alice", "message": "SALES_BATCH_MSG", "create_at": 1734510000000i64, "attachments": [{ "path": "sales.txt" }] } }),
        ];
        z.add_bytes(
            "import.jsonl",
            lines
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
                .as_bytes(),
        )
        .unwrap();
        z.add_bytes("data/eng.txt", b"ENG_FILE_ORIGINAL_CONTENT")
            .unwrap();
        z.add_bytes("data/sales.txt", b"SALES_FILE_DISTINCT_CONTENT")
            .unwrap();
        z.finish().unwrap()
    };
    let mm1_prev: ImportPreviewResponse = http
        .post(format!("http://{addr}/v1/workspaces/{ws_a}/imports/upload?source=mattermost&filename=mm.zip&team_filter=eng"))
        .bearer_auth(&tok_alice)
        .body(mm_two_team_zip.clone())
        .send().await.unwrap().json().await.unwrap();
    // #14: Outsider from Workspace B must NEVER match in Workspace A preview!
    let outsider_prev = mm1_prev
        .members
        .iter()
        .find(|m| m.email.as_deref() == Some("outsider@wsb.io"))
        .unwrap();
    assert!(
        outsider_prev.matched_user_id.is_none(),
        "#14: cross-workspace user leaked in Dry-Run preview!"
    );
    // #05 + #07: Private channel conflicting with public #general must NOT default to merge/selected!
    let priv_gen = mm1_prev
        .channels
        .iter()
        .find(|c| c.name == "general" && c.kind == "private")
        .unwrap();
    assert!(!priv_gen.default_selected && priv_gen.default_action == "skip");

    http.post(format!(
        "http://{addr}/v1/imports/{}/start",
        mm1_prev.job.id
    ))
    .bearer_auth(&tok_alice)
    .json(&json!({ "team_filter": "eng", "silent_import": true }))
    .send()
    .await
    .unwrap();
    let mm1_done = poll_imp(mm1_prev.job.id, tok_alice.clone()).await;
    assert_eq!(mm1_done.status, "completed");
    assert_eq!(mm1_done.imported_messages, 1);
    assert_eq!(mm1_done.imported_files, 1);

    let mm2_prev: ImportPreviewResponse = http
        .post(format!("http://{addr}/v1/workspaces/{ws_a}/imports/upload?source=mattermost&filename=mm.zip&team_filter=sales"))
        .bearer_auth(&tok_alice)
        .body(mm_two_team_zip)
        .send().await.unwrap().json().await.unwrap();
    http.post(format!(
        "http://{addr}/v1/imports/{}/start",
        mm2_prev.job.id
    ))
    .bearer_auth(&tok_alice)
    .json(&json!({ "team_filter": "sales", "silent_import": true }))
    .send()
    .await
    .unwrap();
    let mm2_done = poll_imp(mm2_prev.job.id, tok_alice.clone()).await;
    assert_eq!(mm2_done.status, "completed");
    assert_eq!(
        mm2_done.imported_messages, 1,
        "#09: second Mattermost batch must import its own messages!"
    );
    assert_eq!(mm2_done.imported_files, 1);

    let eng_key: String = sqlx::query_scalar(
        "SELECT object_key FROM files WHERE workspace_id = $1 AND name = 'eng.txt'",
    )
    .bind(ws_a)
    .fetch_one(&pool)
    .await
    .unwrap();
    let eng_blob = storage.get(&eng_key).await.unwrap();
    assert_eq!(
        eng_blob, b"ENG_FILE_ORIGINAL_CONTENT",
        "#10: eng.txt was overwritten by sales batch!"
    );

    // === #30: Query string `?passphrase=` is IGNORED on upload (must use X-OarChat-Import-Passphrase header) ===
    let oar_enc = crate::imports::tests::build_fixture_oarchat_enc("QuerySecret2026!");
    let q_prev: ImportPreviewResponse = http
        .post(format!("http://{addr}/v1/workspaces/{ws_a}/imports/upload?source=oarchat&filename=q.oar.tar.gz.enc&passphrase=QuerySecret2026!"))
        .bearer_auth(&tok_alice)
        .body(oar_enc)
        .send().await.unwrap().json().await.unwrap();
    assert!(
        q_prev.encrypted && q_prev.channels.is_empty(),
        "#30: URL query passphrase must not be used to decrypt!"
    );

    // === #17: Private channel with 0 mapped participants is skipped (never grants actor_id implicit access) ===
    let zero_mem_priv_zip = {
        let mut z = crate::exports::ZipWriter::new();
        let lines = [
            json!({ "type": "version", "version": 1 }),
            json!({ "type": "team", "team": { "name": "sec", "display_name": "Sec" } }),
            json!({ "type": "user", "user": { "username": "alice", "email": "alice@audit.io" } }),
            json!({ "type": "channel", "channel": { "team": "sec", "name": "secret-empty", "type": "P" } }),
            json!({ "type": "post", "post": { "team": "sec", "channel": "secret-empty", "user": "alice", "message": "EMPTY_PRIV_MSG", "create_at": 1734520000000i64 } }),
        ];
        z.add_bytes(
            "import.jsonl",
            lines
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
                .as_bytes(),
        )
        .unwrap();
        z.finish().unwrap()
    };
    let zpriv_prev: ImportPreviewResponse = http
        .post(format!("http://{addr}/v1/workspaces/{ws_a}/imports/upload?source=mattermost&filename=zpriv.zip&team_filter=sec"))
        .bearer_auth(&tok_alice)
        .body(zero_mem_priv_zip)
        .send().await.unwrap().json().await.unwrap();
    let zpriv_sid = zpriv_prev
        .channels
        .iter()
        .find(|c| c.name == "secret-empty")
        .unwrap()
        .source_id
        .clone();
    http.post(format!(
        "http://{addr}/v1/imports/{}/start",
        zpriv_prev.job.id
    ))
    .bearer_auth(&tok_alice)
    .json(&json!({
        "team_filter": "sec",
        "silent_import": true,
        "channel_overrides": [{ "source_id": zpriv_sid, "selected": true, "action": "create" }]
    }))
    .send()
    .await
    .unwrap();
    let zpriv_done = poll_imp(zpriv_prev.job.id, tok_alice.clone()).await;
    assert_eq!(zpriv_done.status, "completed");
    let zpriv_ch_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM channels WHERE workspace_id = $1 AND name = 'secret-empty'",
    )
    .bind(ws_a)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        zpriv_ch_count, 0,
        "#17: private channel with 0 mapped participants must not be created with actor_id"
    );
    let zpriv_rpt: oarchat_protocol::imports::ImportReportResponse = http
        .get(format!(
            "http://{addr}/v1/imports/{}/report",
            zpriv_prev.job.id
        ))
        .bearer_auth(&tok_alice)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        zpriv_rpt
            .skipped_items
            .iter()
            .any(|it| it.reason == "no_mapped_participants"),
        "#17: report must record no_mapped_participants skip, got {:?}",
        zpriv_rpt.skipped_items
    );

    // === #15: Workspace seat & storage quotas are strictly enforced during import ===
    let active_seats_before: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM memberships WHERE workspace_id = $1 AND deactivated_at IS NULL",
    )
    .bind(ws_a)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO workspace_quotas (workspace_id, plan_tier, seat_limit, storage_quota_bytes)
         VALUES ($1, 'free', $2, 10)
         ON CONFLICT (workspace_id) DO UPDATE SET seat_limit = $2, storage_quota_bytes = 10",
    )
    .bind(ws_a)
    .bind(active_seats_before as i32)
    .execute(&pool)
    .await
    .unwrap();
    let quota_mm_zip = {
        let mut z = crate::exports::ZipWriter::new();
        let lines = [
            json!({ "type": "version", "version": 1 }),
            json!({ "type": "team", "team": { "name": "qteam", "display_name": "QuotaTeam" } }),
            json!({ "type": "user", "user": { "username": "alice", "email": "alice@audit.io" } }),
            json!({ "type": "user", "user": { "username": "newcomer", "email": "newcomer@quota.io" } }),
            json!({ "type": "channel", "channel": { "team": "qteam", "name": "quota-room", "type": "O" } }),
            json!({ "type": "post", "post": { "team": "qteam", "channel": "quota-room", "user": "newcomer", "message": "QUOTA_TEST_MSG", "create_at": 1734530000000i64, "attachments": [{ "path": "too-big.txt" }] } }),
        ];
        z.add_bytes(
            "import.jsonl",
            lines
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
                .as_bytes(),
        )
        .unwrap();
        z.add_bytes(
            "data/too-big.txt",
            b"THIS_ATTACHMENT_EXCEEDS_THE_10_BYTE_WORKSPACE_STORAGE_QUOTA_BY_FAR",
        )
        .unwrap();
        z.finish().unwrap()
    };
    let q_imp_prev: ImportPreviewResponse = http
        .post(format!("http://{addr}/v1/workspaces/{ws_a}/imports/upload?source=mattermost&filename=quota.zip&team_filter=qteam"))
        .bearer_auth(&tok_alice)
        .body(quota_mm_zip)
        .send().await.unwrap().json().await.unwrap();
    let newcomer_sid = q_imp_prev
        .members
        .iter()
        .find(|m| m.email.as_deref() == Some("newcomer@quota.io"))
        .unwrap()
        .source_id
        .clone();
    http.post(format!(
        "http://{addr}/v1/imports/{}/start",
        q_imp_prev.job.id
    ))
    .bearer_auth(&tok_alice)
    .json(&json!({
        "team_filter": "qteam",
        "silent_import": true,
        "member_overrides": [{ "source_id": newcomer_sid, "action": "create_placeholder" }]
    }))
    .send()
    .await
    .unwrap();
    let q_imp_done = poll_imp(q_imp_prev.job.id, tok_alice.clone()).await;
    assert_eq!(q_imp_done.status, "completed");
    assert_eq!(
        q_imp_done.imported_files, 0,
        "#15: over-quota attachment must be skipped"
    );
    let active_seats_after: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM memberships WHERE workspace_id = $1 AND deactivated_at IS NULL",
    )
    .bind(ws_a)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        active_seats_after, active_seats_before,
        "#15: seat quota must block adding placeholder member beyond seat_limit={active_seats_before}"
    );
    let q_imp_rpt: oarchat_protocol::imports::ImportReportResponse = http
        .get(format!(
            "http://{addr}/v1/imports/{}/report",
            q_imp_prev.job.id
        ))
        .bearer_auth(&tok_alice)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        q_imp_rpt.skipped_items.iter().any(|it| it.kind == "member")
            && q_imp_rpt.skipped_items.iter().any(|it| it.kind == "file"),
        "#15: report must record both member seat quota skip and file storage quota skip, got {:?}",
        q_imp_rpt.skipped_items
    );

    // === #19: Failed Storage::delete preserves object_key so next purge sweep retries and cleans up ===
    struct FailingDeleteStorage {
        inner: LocalStorage,
        fail_delete: std::sync::Arc<std::sync::atomic::AtomicBool>,
    }
    #[async_trait::async_trait]
    impl crate::storage::Storage for FailingDeleteStorage {
        async fn put(&self, k: &str, b: &[u8]) -> anyhow::Result<()> {
            self.inner.put(k, b).await
        }
        async fn get(&self, k: &str) -> anyhow::Result<Vec<u8>> {
            self.inner.get(k).await
        }
        async fn delete(&self, k: &str) -> anyhow::Result<()> {
            if self.fail_delete.load(std::sync::atomic::Ordering::SeqCst) {
                anyhow::bail!("simulated transient storage delete failure");
            }
            self.inner.delete(k).await
        }
        async fn exists(&self, k: &str) -> anyhow::Result<bool> {
            self.inner.exists(k).await
        }
        fn backend_kind(&self) -> &'static str {
            "local"
        }
    }
    let fail_flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let fail_dir = tempfile::tempdir().unwrap();
    let fail_storage: std::sync::Arc<dyn crate::storage::Storage> =
        std::sync::Arc::new(FailingDeleteStorage {
            inner: LocalStorage::new(fail_dir.path().to_path_buf()),
            fail_delete: fail_flag.clone(),
        });
    let exp_blob_key = "exp-audit19-blob";
    let imp_blob_key = "imp-audit19-blob";
    fail_storage
        .put(exp_blob_key, b"expired-export-bytes")
        .await
        .unwrap();
    fail_storage
        .put(imp_blob_key, b"failed-import-staged-bytes")
        .await
        .unwrap();

    let exp_19_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO data_export_jobs (id, workspace_id, requested_by, scope, format, status, object_key, storage_backend, expires_at)
         VALUES ($1, $2, $3, 'workspace_public', 'zip_html_jsonl', 'ready', $4, 'local', now() - interval '1 hour')",
    )
    .bind(exp_19_id).bind(ws_a).bind(alice).bind(exp_blob_key)
    .execute(&pool).await.unwrap();

    let imp_19_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO data_import_jobs (id, workspace_id, requested_by, source, file_name, status, object_key, storage_backend)
         VALUES ($1, $2, $3, 'slack', 'failed.zip', 'failed', $4, 'local')",
    )
    .bind(imp_19_id).bind(ws_a).bind(alice).bind(imp_blob_key)
    .execute(&pool).await.unwrap();

    let (_sd19_tx, sd19_rx) = tokio::sync::watch::channel(false);
    let (hub19, _) = tokio::sync::broadcast::channel(16);
    let fail_state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret.clone(),
        hub19,
        fail_storage.clone(),
        format!("http://{addr}"),
        false,
        crate::oauth::OAuthConfig::default(),
        sd19_rx,
    );
    // While storage delete fails: object_key MUST remain intact and ready export MUST NOT become expired
    let _ = crate::exports::purge_expired_exports(&fail_state)
        .await
        .unwrap();
    let _ = crate::imports::purge_stale_staged_imports(&fail_state)
        .await
        .unwrap();
    let (exp_st_1, exp_key_1): (String, Option<String>) =
        sqlx::query_as("SELECT status, object_key FROM data_export_jobs WHERE id = $1")
            .bind(exp_19_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let imp_key_1: Option<String> =
        sqlx::query_scalar("SELECT object_key FROM data_import_jobs WHERE id = $1")
            .bind(imp_19_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        exp_st_1, "ready",
        "#19: export must stay ready when storage delete fails"
    );
    assert_eq!(
        exp_key_1.as_deref(),
        Some(exp_blob_key),
        "#19: export object_key must be preserved on delete failure"
    );
    assert_eq!(
        imp_key_1.as_deref(),
        Some(imp_blob_key),
        "#19: import object_key must be preserved on delete failure"
    );

    // Once storage recovers: next sweep deletes blobs AND clears object_key cleanly
    fail_flag.store(false, std::sync::atomic::Ordering::SeqCst);
    let exp_purged = crate::exports::purge_expired_exports(&fail_state)
        .await
        .unwrap();
    let imp_purged = crate::imports::purge_stale_staged_imports(&fail_state)
        .await
        .unwrap();
    assert!(
        exp_purged >= 1 && imp_purged >= 1,
        "#19: recovery sweep must purge retained objects"
    );
    let (exp_st_2, exp_key_2): (String, Option<String>) =
        sqlx::query_as("SELECT status, object_key FROM data_export_jobs WHERE id = $1")
            .bind(exp_19_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let imp_key_2: Option<String> =
        sqlx::query_scalar("SELECT object_key FROM data_import_jobs WHERE id = $1")
            .bind(imp_19_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(exp_st_2, "expired");
    assert!(exp_key_2.is_none());
    assert!(imp_key_2.is_none());
    assert!(!fail_storage.exists(exp_blob_key).await.unwrap());
    assert!(!fail_storage.exists(imp_blob_key).await.unwrap());

    server_task.abort();
}

#[tokio::test]
async fn audit_round2_16_security_and_consistency_regressions_postgres() {
    use oarchat_protocol::imports::{ImportJobDto, ImportPreviewResponse, ImportReportResponse};

    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();

    let ws_id = Uuid::new_v4();
    let alice = Uuid::new_v4();
    let bob = Uuid::new_v4();
    let ch_gen = Uuid::new_v4();
    let ch_priv_board = Uuid::new_v4();

    for (uid, email, name) in [
        (alice, "alice@r2.io", "Alice Owner"),
        (bob, "bob@r2.io", "Bob Admin"),
    ] {
        sqlx::query(
            "INSERT INTO users (id, email, display_name, password_hash, email_verified) VALUES ($1, $2, $3, 'hash-test', true)",
        )
        .bind(uid)
        .bind(email)
        .bind(name)
        .execute(&pool)
        .await
        .unwrap();
    }
    sqlx::query("INSERT INTO workspaces (id, name, slug, created_by) VALUES ($1, 'R2 WS', $2, $3)")
        .bind(ws_id)
        .bind(format!("r2-{}", &ws_id.simple().to_string()[..6]))
        .bind(alice)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO workspace_quotas (workspace_id, plan_tier) VALUES ($1, 'business')")
        .bind(ws_id)
        .execute(&pool)
        .await
        .unwrap();
    for (uid, role) in [(alice, "owner"), (bob, "admin")] {
        sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, $3)")
            .bind(ws_id)
            .bind(uid)
            .bind(role)
            .execute(&pool)
            .await
            .unwrap();
    }
    sqlx::query(
        "INSERT INTO channels (id, workspace_id, name, topic, kind, created_by, last_seq)
         VALUES ($1, $2, 'general', '', 'public', $3, 1)",
    )
    .bind(ch_gen)
    .bind(ws_id)
    .bind(alice)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO channels (id, workspace_id, name, topic, kind, created_by, last_seq)
         VALUES ($1, $2, 'board-room', '', 'private', $3, 1)",
    )
    .bind(ch_priv_board)
    .bind(ws_id)
    .bind(alice)
    .execute(&pool)
    .await
    .unwrap();
    // Alice & Bob in #general (both caught up at seq 1); ONLY Alice in private #board-room!
    for (cid, uid, rseq) in [
        (ch_gen, alice, 1i64),
        (ch_gen, bob, 1i64),
        (ch_priv_board, alice, 1i64),
    ] {
        sqlx::query(
            "INSERT INTO channel_members (channel_id, user_id, last_read_seq) VALUES ($1, $2, $3)",
        )
        .bind(cid)
        .bind(uid)
        .bind(rseq)
        .execute(&pool)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO messages (id, channel_id, sender_id, seq, body, client_msg_id)
         VALUES ($1, $2, $3, 1, $4, $1)",
    )
    .bind(Uuid::new_v4())
    .bind(ch_gen)
    .bind(alice)
    .bind(json!({"text": "GEN_BASELINE"}))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO messages (id, channel_id, sender_id, seq, body, client_msg_id)
         VALUES ($1, $2, $3, 1, $4, $1)",
    )
    .bind(Uuid::new_v4())
    .bind(ch_priv_board)
    .bind(alice)
    .bind(json!({"text": "EXISTING_ALICE_ONLY_BOARD_SECRET"}))
    .execute(&pool)
    .await
    .unwrap();

    let secret = "5d9fad840274762a0719b0d6974f16e50580234e0ea064759c4cc34d1ea1ec4f".to_string();
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let (hub, _) = tokio::sync::broadcast::channel(128);
    let storage_dir = tempfile::tempdir().unwrap();
    let storage: std::sync::Arc<dyn crate::storage::Storage> =
        std::sync::Arc::new(LocalStorage::new(storage_dir.path().to_path_buf()));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret.clone(),
        hub,
        storage.clone(),
        format!("http://{addr}"),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let app = crate::api::router(state.clone());
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });
    let http = reqwest::Client::new();
    let tok_alice = crate::auth::issue_token(&secret, alice, 0).unwrap();
    let tok_bob = crate::auth::issue_token(&secret, bob, 0).unwrap();

    let poll_imp = |job_id: Uuid, tok: String| {
        let http = http.clone();
        async move {
            for _ in 0..240 {
                let j: ImportJobDto = http
                    .get(format!("http://{addr}/v1/imports/{job_id}"))
                    .bearer_auth(&tok)
                    .send()
                    .await
                    .unwrap()
                    .json()
                    .await
                    .unwrap();
                if matches!(
                    j.status.as_str(),
                    "completed" | "failed" | "canceled" | "rolled_back"
                ) {
                    return j;
                }
                tokio::time::sleep(std::time::Duration::from_millis(35)).await;
            }
            panic!("import {job_id} timed out");
        }
    };

    // === H1: Discord guild channel WITHOUT explicit opt-in is skipped by default ===
    let dc_prev: ImportPreviewResponse = http
        .post(format!(
            "http://{addr}/v1/workspaces/{ws_id}/imports/upload?source=discord&filename=dc.zip"
        ))
        .bearer_auth(&tok_alice)
        .body(crate::imports::tests::build_fixture_discord_zip())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!dc_prev.channels[0].default_selected && dc_prev.channels[0].default_action == "skip");
    http.post(format!("http://{addr}/v1/imports/{}/start", dc_prev.job.id))
        .bearer_auth(&tok_alice)
        .json(&json!({ "include_direct_messages": false, "silent_import": true }))
        .send()
        .await
        .unwrap();
    let dc_default_done = poll_imp(dc_prev.job.id, tok_alice.clone()).await;
    assert_eq!(dc_default_done.status, "completed");
    assert_eq!(
        dc_default_done.imported_channels, 0,
        "H1: unverified Discord guild channel must NOT be auto-imported without explicit opt-in"
    );

    // === H2: Merging same-name private channel with mismatched participants MUST NOT merge ===
    let mm_priv_zip = {
        let mut z = crate::exports::ZipWriter::new();
        let lines = [
            json!({ "type": "version", "version": 1 }),
            json!({ "type": "team", "team": { "name": "corp", "display_name": "Corp" } }),
            json!({ "type": "user", "user": {
                "username": "alice", "email": "alice@r2.io",
                "teams": [{ "name": "corp", "channels": [{ "name": "board-room" }] }]
            }}),
            json!({ "type": "user", "user": {
                "username": "bob", "email": "bob@r2.io",
                "teams": [{ "name": "corp", "channels": [{ "name": "board-room" }] }]
            }}),
            json!({ "type": "channel", "channel": { "team": "corp", "name": "board-room", "type": "P" } }),
            json!({ "type": "post", "post": { "team": "corp", "channel": "board-room", "user": "bob", "message": "IMPORTED_AB_BOARD_MSG", "create_at": 1734540000000i64 } }),
        ];
        z.add_bytes(
            "import.jsonl",
            lines
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
                .as_bytes(),
        )
        .unwrap();
        z.finish().unwrap()
    };
    let priv_prev: ImportPreviewResponse = http
        .post(format!(
            "http://{addr}/v1/workspaces/{ws_id}/imports/upload?source=mattermost&filename=priv.zip&team_filter=corp"
        ))
        .bearer_auth(&tok_alice)
        .body(mm_priv_zip)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let priv_sid = priv_prev.channels[0].source_id.clone();
    http.post(format!(
        "http://{addr}/v1/imports/{}/start",
        priv_prev.job.id
    ))
    .bearer_auth(&tok_alice)
    .json(&json!({
        "team_filter": "corp",
        "silent_import": true,
        "channel_overrides": [{ "source_id": priv_sid, "selected": true, "action": "merge" }]
    }))
    .send()
    .await
    .unwrap();
    let priv_done = poll_imp(priv_prev.job.id, tok_alice.clone()).await;
    assert_eq!(priv_done.status, "completed");
    assert_eq!(
        priv_done.merged_channels, 0,
        "H2: private channel with different participants [Alice,Bob] vs [Alice] must NOT merge"
    );
    assert_eq!(priv_done.imported_channels, 1);
    let bob_in_existing_board: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM channel_members WHERE channel_id = $1 AND user_id = $2)",
    )
    .bind(ch_priv_board)
    .bind(bob)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        !bob_in_existing_board,
        "H2: Bob must NOT be added to Alice's pre-existing private #board-room!"
    );

    // === H3 + H6 + H7 + H8: Admin Bob imports Slack archive (has `is_admin: true` user + bundled file F_SPEC) ===
    let slack_prev: ImportPreviewResponse = http
        .post(format!(
            "http://{addr}/v1/workspaces/{ws_id}/imports/upload?source=slack&filename=slack.zip"
        ))
        .bearer_auth(&tok_bob)
        .body(crate::imports::tests::build_fixture_slack_zip())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    http.post(format!(
        "http://{addr}/v1/imports/{}/start",
        slack_prev.job.id
    ))
    .bearer_auth(&tok_bob)
    .json(&json!({ "include_direct_messages": false, "silent_import": true }))
    .send()
    .await
    .unwrap();
    let slack_done = poll_imp(slack_prev.job.id, tok_bob.clone()).await;
    assert_eq!(slack_done.status, "completed");

    // H3: Imported placeholder users from Slack (`is_owner: true`, `is_admin: true`) MUST have role = 'member' ONLY!
    let elevated_placeholders: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM memberships m JOIN users u ON u.id = m.user_id
         WHERE m.workspace_id = $1 AND u.id NOT IN ($2, $3) AND m.role <> 'member'",
    )
    .bind(ws_id)
    .bind(alice)
    .bind(bob)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        elevated_placeholders, 0,
        "H3: external archive must NEVER grant admin/owner role in target workspace"
    );

    // H6: Canceling an already-completed import MUST return 409 and NOT overwrite status or delete batch!
    let r_cancel_done = http
        .post(format!(
            "http://{addr}/v1/imports/{}/cancel",
            slack_prev.job.id
        ))
        .bearer_auth(&tok_alice)
        .send()
        .await
        .unwrap();
    assert_eq!(
        r_cancel_done.status(),
        409,
        "H6: cancel on completed import must return 409 Conflict"
    );
    let still_status: String =
        sqlx::query_scalar("SELECT status FROM data_import_jobs WHERE id = $1")
            .bind(slack_prev.job.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(still_status, "completed");

    // H8: File owner re-attaches the imported Slack file `spec.txt` in a post-import message, then we rollback!
    let (imported_fid, imported_fkey, imported_uploader): (Uuid, String, Uuid) = sqlx::query_as(
        "SELECT id, object_key, uploader_id FROM files WHERE workspace_id = $1 AND name = 'spec.txt'",
    )
    .bind(ws_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let seq_before_rb: i64 = sqlx::query_scalar("SELECT last_seq FROM channels WHERE id = $1")
        .bind(ch_gen)
        .fetch_one(&pool)
        .await
        .unwrap();
    let ref_msg = crate::messages::create_message_detailed(
        &pool,
        ch_gen,
        imported_uploader,
        Uuid::new_v4(),
        json!({
            "text": "Referencing imported file after import",
            "attachments": [{ "file_id": imported_fid.to_string(), "name": "spec.txt", "mime": "text/plain", "size": 24 }]
        }),
        None,
    )
    .await
    .unwrap();
    // Mark Alice caught up through Bob's message so Alice's last_read_seq == channels.last_seq before rollback
    sqlx::query(
        "UPDATE channel_members SET last_read_seq = $3 WHERE channel_id = $1 AND user_id = $2",
    )
    .bind(ch_gen)
    .bind(alice)
    .bind(ref_msg.message.seq)
    .execute(&pool)
    .await
    .unwrap();

    // Rollback Slack import
    let rb_res: ImportJobDto = http
        .post(format!(
            "http://{addr}/v1/imports/{}/rollback",
            slack_prev.job.id
        ))
        .bearer_auth(&tok_alice)
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(rb_res.status, "rolled_back");

    // H8 assertion: file row & storage object STILL EXIST because Bob's surviving message references it!
    let file_still_in_db: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM files WHERE id = $1)")
            .bind(imported_fid)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        file_still_in_db && storage.exists(&imported_fkey).await.unwrap(),
        "H8: rollback must NOT delete file row or storage blob still referenced by a surviving message!"
    );

    // H7 assertion: channels.last_seq was NOT lowered, and a new message from Bob immediately shows unread=1 for Alice!
    let seq_after_rb: i64 = sqlx::query_scalar("SELECT last_seq FROM channels WHERE id = $1")
        .bind(ch_gen)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(
        seq_after_rb >= seq_before_rb,
        "H7: rollback must preserve monotonic channels.last_seq high-water mark"
    );
    let post_rb_msg = crate::messages::create_message_detailed(
        &pool,
        ch_gen,
        bob,
        Uuid::new_v4(),
        json!({ "text": "NEW_MSG_AFTER_ROLLBACK" }),
        None,
    )
    .await
    .unwrap();
    assert!(post_rb_msg.message.seq > ref_msg.message.seq);
    let alice_chs = crate::db::channels_for_user(&pool, ws_id, alice)
        .await
        .unwrap();
    let alice_gen = alice_chs.iter().find(|c| c.id == ch_gen).unwrap();
    assert_eq!(
        alice_gen.unread_count, 1,
        "H7: new message after silent-import rollback must appear unread for Alice!"
    );

    // === H10: SIEM cursor is 100% gap-free under out-of-order concurrent Postgres commits ===
    // Wait for cluster-wide pg_snapshot_xmin to advance past any setup events so
    // parallel TestDb integration tests on the same Postgres cluster cannot pin xmin.
    let setup_max_xid: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(tx_xid), 0) FROM audit_logs WHERE workspace_id = $1",
    )
    .bind(ws_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    wait_for_siem_xmin_past(&pool, setup_max_xid).await;

    // Prime cursor past existing setup audit events
    let (_, mut cur_h10) =
        crate::audit::list_logs_siem_stream(&pool, ws_id, Some((0, 0)), None, 500)
            .await
            .unwrap();

    // Case 1: Tx A allocates smaller xid + smaller id (uncommitted); Tx B allocates larger xid + larger id and commits FIRST!
    let mut tx_a = pool.begin().await.unwrap();
    sqlx::query(
        "INSERT INTO audit_logs (workspace_id, actor_id, action, target_type, target_id, meta)
         VALUES ($1, $2, 'siem.race.tx_a_late', 'test', 'a', '{}'::jsonb)",
    )
    .bind(ws_id)
    .bind(alice)
    .execute(&mut *tx_a)
    .await
    .unwrap();

    let mut tx_b = pool.begin().await.unwrap();
    let b_xid: i64 = sqlx::query_scalar(
        "INSERT INTO audit_logs (workspace_id, actor_id, action, target_type, target_id, meta)
         VALUES ($1, $2, 'siem.race.tx_b_early', 'test', 'b', '{}'::jsonb) RETURNING tx_xid",
    )
    .bind(ws_id)
    .bind(alice)
    .fetch_one(&mut *tx_b)
    .await
    .unwrap();
    tx_b.commit().await.unwrap();

    // Poll while Tx A is STILL uncommitted -> Tx B must NOT advance cursor past uncommitted Tx A!
    let (batch_mid, cur_mid) = crate::audit::list_logs_siem_stream(
        &pool,
        ws_id,
        crate::audit::parse_siem_cursor(&cur_h10),
        None,
        500,
    )
    .await
    .unwrap();
    assert!(
        batch_mid.is_empty(),
        "H10: SIEM stream must not emit later-xid tx_b while earlier-xid tx_a is uncommitted: {batch_mid:?}"
    );
    cur_h10 = cur_mid;

    // Now commit Tx A -> once cluster-wide xmin passes b_xid (unrelated sibling test
    // transactions finished), a SINGLE poll delivers BOTH tx_a AND tx_b with ZERO gap!
    tx_a.commit().await.unwrap();
    wait_for_siem_xmin_past(&pool, b_xid).await;
    let (batch_after, cur_after) = crate::audit::list_logs_siem_stream(
        &pool,
        ws_id,
        crate::audit::parse_siem_cursor(&cur_h10),
        None,
        500,
    )
    .await
    .unwrap();
    let acts: Vec<&str> = batch_after.iter().map(|e| e.action.as_str()).collect();
    assert_eq!(
        acts,
        vec!["siem.race.tx_a_late", "siem.race.tx_b_early"],
        "H10: both late-committing tx_a and early-committing tx_b must be delivered gap-free"
    );
    cur_h10 = cur_after;

    // Case 2 (reverse ID order): Tx C starts first (gets smaller xid), Tx D starts second (gets larger xid,
    // inserts smaller bigserial id, uncommitted); Tx C inserts LARGER bigserial id and commits FIRST!
    let mut tx_c = pool.begin().await.unwrap();
    // Force Tx C to acquire its xid BEFORE Tx D starts
    let c_xid: i64 = sqlx::query_scalar("SELECT pg_current_xact_id()::text::bigint")
        .fetch_one(&mut *tx_c)
        .await
        .unwrap();
    let mut tx_d = pool.begin().await.unwrap();
    let (id_d, d_xid): (i64, i64) = sqlx::query_as(
        "INSERT INTO audit_logs (workspace_id, actor_id, action, target_type, target_id, meta)
         VALUES ($1, $2, 'siem.race.tx_d_smaller_id_late', 'test', 'd', '{}'::jsonb) RETURNING id, tx_xid",
    )
    .bind(ws_id)
    .bind(alice)
    .fetch_one(&mut *tx_d)
    .await
    .unwrap();
    let id_c: i64 = sqlx::query_scalar(
        "INSERT INTO audit_logs (workspace_id, actor_id, action, target_type, target_id, meta)
         VALUES ($1, $2, 'siem.race.tx_c_larger_id_early', 'test', 'c', '{}'::jsonb) RETURNING id",
    )
    .bind(ws_id)
    .bind(alice)
    .fetch_one(&mut *tx_c)
    .await
    .unwrap();
    assert!(
        id_d < id_c,
        "sanity: tx_d allocated smaller bigserial id than tx_c"
    );
    tx_c.commit().await.unwrap();

    // Poll while Tx D is still open -> wait only for unrelated older cluster xids to
    // pass c_xid (tx_d has d_xid > c_xid, so xmin advances to d_xid > c_xid while tx_d stays open).
    wait_for_siem_xmin_past(&pool, c_xid).await;
    let (batch_c, cur_c) = crate::audit::list_logs_siem_stream(
        &pool,
        ws_id,
        crate::audit::parse_siem_cursor(&cur_h10),
        None,
        500,
    )
    .await
    .unwrap();
    assert_eq!(batch_c.len(), 1);
    assert_eq!(batch_c[0].action, "siem.race.tx_c_larger_id_early");

    // Now commit Tx D (smaller id, larger xid) -> next poll with cur_c MUST STILL deliver Tx D!
    tx_d.commit().await.unwrap();
    wait_for_siem_xmin_past(&pool, d_xid).await;
    let (batch_d, _) = crate::audit::list_logs_siem_stream(
        &pool,
        ws_id,
        crate::audit::parse_siem_cursor(&cur_c),
        None,
        500,
    )
    .await
    .unwrap();
    assert_eq!(batch_d.len(), 1);
    assert_eq!(
        batch_d[0].action, "siem.race.tx_d_smaller_id_late",
        "H10: late-committing row with smaller bigserial id must STILL be delivered via (tx_xid, id) cursor!"
    );

    // === M1: reconcile_interrupted_exports settles stranded queued/running export jobs ===
    let stuck_exp_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO data_export_jobs (id, workspace_id, requested_by, scope, format, status)
         VALUES ($1, $2, $3, 'workspace_public', 'zip_html_jsonl', 'running')",
    )
    .bind(stuck_exp_id)
    .bind(ws_id)
    .bind(alice)
    .execute(&pool)
    .await
    .unwrap();
    let settled_exp = crate::exports::reconcile_interrupted_exports(&pool)
        .await
        .unwrap();
    assert!(settled_exp >= 1);
    let stuck_st: String = sqlx::query_scalar("SELECT status FROM data_export_jobs WHERE id = $1")
        .bind(stuck_exp_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        stuck_st, "failed",
        "M1: stranded running export must transition to failed on restart"
    );

    // === M2: NULL options_json on CLI import job MUST NOT panic detail / report / rollback ===
    let null_opts_job = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO data_import_jobs (id, workspace_id, requested_by, source, file_name, status, options_json, rollback_expires_at)
         VALUES ($1, $2, $3, 'slack', 'cli.zip', 'completed', NULL, now() + interval '12 hours')",
    )
    .bind(null_opts_job)
    .bind(ws_id)
    .bind(alice)
    .execute(&pool)
    .await
    .unwrap();
    let r_null_det = http
        .get(format!("http://{addr}/v1/imports/{null_opts_job}"))
        .bearer_auth(&tok_alice)
        .send()
        .await
        .unwrap();
    assert_eq!(
        r_null_det.status(),
        200,
        "M2: GET detail must handle NULL options_json"
    );
    let r_null_rpt: ImportReportResponse = http
        .get(format!("http://{addr}/v1/imports/{null_opts_job}/report"))
        .bearer_auth(&tok_alice)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r_null_rpt.job.id, null_opts_job);
    let r_null_rb = http
        .post(format!("http://{addr}/v1/imports/{null_opts_job}/rollback"))
        .bearer_auth(&tok_alice)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(
        r_null_rb.status(),
        200,
        "M2: rollback must handle NULL options_json"
    );

    // === M3: Two distinct Zulip realms with identical local message ID 100 MUST NOT collide ===
    let build_zulip_realm = |realm_slug: &str, text: &str| {
        let mut tar = crate::exports::TarGzWriter::new();
        let realm = json!({
            "zerver_realm": [{ "string_id": realm_slug, "name": realm_slug }],
            "zerver_userprofile": [
                { "id": 1, "full_name": "Alice", "delivery_email": "alice@r2.io", "role": 100, "is_active": true }
            ],
            "zerver_stream": [
                { "id": 10, "name": "general", "description": "General", "invite_only": false, "deactivated": false }
            ],
            "zerver_recipient": [{ "id": 20, "type": 2, "type_id": 10 }],
            "zerver_subscription": [{ "recipient": 20, "user_profile": 1, "active": true }]
        });
        let msgs = json!({
            "zerver_message": [
                { "id": 100, "sender": 1, "recipient": 20, "subject": "topic", "content": text, "date_sent": 1734550000.0 }
            ],
            "zerver_reaction": []
        });
        tar.add_bytes("realm.json", &serde_json::to_vec(&realm).unwrap())
            .unwrap();
        tar.add_bytes("messages-000001.json", &serde_json::to_vec(&msgs).unwrap())
            .unwrap();
        tar.finish().unwrap()
    };
    let z_alpha = build_zulip_realm("realm-alpha", "FROM_REALM_ALPHA_ID100");
    let z_beta = build_zulip_realm("realm-beta", "FROM_REALM_BETA_ID100");

    let za_prev: ImportPreviewResponse = http
        .post(format!(
            "http://{addr}/v1/workspaces/{ws_id}/imports/upload?source=zulip&filename=a.tar.gz"
        ))
        .bearer_auth(&tok_alice)
        .body(z_alpha.clone())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    http.post(format!("http://{addr}/v1/imports/{}/start", za_prev.job.id))
        .bearer_auth(&tok_alice)
        .json(&json!({ "silent_import": true }))
        .send()
        .await
        .unwrap();
    let za_done = poll_imp(za_prev.job.id, tok_alice.clone()).await;
    assert_eq!(za_done.status, "completed");
    assert_eq!(za_done.imported_messages, 1);

    let zb_prev: ImportPreviewResponse = http
        .post(format!(
            "http://{addr}/v1/workspaces/{ws_id}/imports/upload?source=zulip&filename=b.tar.gz"
        ))
        .bearer_auth(&tok_alice)
        .body(z_beta)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    http.post(format!("http://{addr}/v1/imports/{}/start", zb_prev.job.id))
        .bearer_auth(&tok_alice)
        .json(&json!({ "silent_import": true }))
        .send()
        .await
        .unwrap();
    let zb_done = poll_imp(zb_prev.job.id, tok_alice.clone()).await;
    assert_eq!(zb_done.status, "completed");
    assert_eq!(
        zb_done.imported_messages, 1,
        "M3: second Zulip realm with same local msg id 100 must NOT collide with first realm!"
    );

    // Re-importing realm-alpha stays idempotent (0 duplicates)
    let za2_prev: ImportPreviewResponse = http
        .post(format!(
            "http://{addr}/v1/workspaces/{ws_id}/imports/upload?source=zulip&filename=a2.tar.gz"
        ))
        .bearer_auth(&tok_alice)
        .body(z_alpha)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    http.post(format!(
        "http://{addr}/v1/imports/{}/start",
        za2_prev.job.id
    ))
    .bearer_auth(&tok_alice)
    .json(&json!({ "silent_import": true }))
    .send()
    .await
    .unwrap();
    let za2_done = poll_imp(za2_prev.job.id, tok_alice.clone()).await;
    assert_eq!(za2_done.status, "completed");
    assert_eq!(
        za2_done.imported_messages, 0,
        "M3: same Zulip realm re-import must remain idempotent"
    );

    // === M5: Process-level import memory budget & parse concurrency semaphore ===
    let orig_cap = state.import_memory_budget.max_bytes();
    state.import_memory_budget.set_max_bytes(16);
    let r_oom = http
        .post(format!(
            "http://{addr}/v1/workspaces/{ws_id}/imports/upload?source=slack&filename=s.zip"
        ))
        .bearer_auth(&tok_alice)
        .body(crate::imports::tests::build_fixture_slack_zip())
        .send()
        .await
        .unwrap();
    assert_eq!(
        r_oom.status(),
        503,
        "M5: exhausted import memory budget must fail fast with 503"
    );
    let oom_json: serde_json::Value = r_oom.json().await.unwrap();
    assert_eq!(oom_json["code"], "import_memory_budget_exceeded");
    state.import_memory_budget.set_max_bytes(orig_cap);

    // Hold all parse semaphore permits -> upload returns 503 import_server_busy immediately
    let p1 = state
        .import_parse_semaphore
        .clone()
        .acquire_owned()
        .await
        .unwrap();
    let p2 = state
        .import_parse_semaphore
        .clone()
        .acquire_owned()
        .await
        .unwrap();
    let r_busy = http
        .post(format!(
            "http://{addr}/v1/workspaces/{ws_id}/imports/upload?source=slack&filename=s.zip"
        ))
        .bearer_auth(&tok_alice)
        .body(crate::imports::tests::build_fixture_slack_zip())
        .send()
        .await
        .unwrap();
    assert_eq!(
        r_busy.status(),
        503,
        "M5: saturated parse semaphore must fail fast with 503"
    );
    let busy_json: serde_json::Value = r_busy.json().await.unwrap();
    assert_eq!(busy_json["code"], "import_server_busy");
    drop((p1, p2));

    server_task.abort();
}

#[tokio::test]
async fn audit_round3_ocr_16_regressions_postgres() {
    use oarchat_protocol::exports::CreatedSiemTokenDto;
    use oarchat_protocol::imports::{ImportJobDto, ImportPreviewResponse};

    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();

    // Workspace A (target) + Workspace B (foreign tenant)
    let ws_a = Uuid::new_v4();
    let ws_b = Uuid::new_v4();
    let alice = Uuid::new_v4();
    let bob = Uuid::new_v4();
    let carol = Uuid::new_v4();
    let ch_a_gen = Uuid::new_v4();
    let ch_b_secret = Uuid::new_v4();
    let file_b_secret = Uuid::new_v4();

    for (uid, email, name) in [
        (alice, "alice@r3.io", "Alice Owner"),
        (bob, "bob@r3.io", "Bob Admin"),
        (carol, "carol@r3.io", "Carol Member"),
    ] {
        sqlx::query(
            "INSERT INTO users (id, email, display_name, password_hash, email_verified) VALUES ($1, $2, $3, 'hash-test', true)",
        )
        .bind(uid)
        .bind(email)
        .bind(name)
        .execute(&pool)
        .await
        .unwrap();
    }
    sqlx::query("INSERT INTO workspaces (id, name, slug, created_by) VALUES ($1, 'R3 A', $2, $3)")
        .bind(ws_a)
        .bind(format!("r3a-{}", &ws_a.simple().to_string()[..6]))
        .bind(alice)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO workspaces (id, name, slug, created_by) VALUES ($1, 'R3 B', $2, $3)")
        .bind(ws_b)
        .bind(format!("r3b-{}", &ws_b.simple().to_string()[..6]))
        .bind(carol)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO workspace_quotas (workspace_id, plan_tier) VALUES ($1, 'business')")
        .bind(ws_a)
        .execute(&pool)
        .await
        .unwrap();
    for (ws, uid, role) in [
        (ws_a, alice, "owner"),
        (ws_a, bob, "admin"),
        (ws_a, carol, "member"),
        (ws_b, carol, "owner"),
    ] {
        sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, $3)")
            .bind(ws)
            .bind(uid)
            .bind(role)
            .execute(&pool)
            .await
            .unwrap();
    }
    sqlx::query(
        "INSERT INTO channels (id, workspace_id, name, topic, kind, created_by, last_seq)
         VALUES ($1, $2, 'general', '', 'public', $3, 0)",
    )
    .bind(ch_a_gen)
    .bind(ws_a)
    .bind(alice)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO channels (id, workspace_id, name, topic, kind, created_by, last_seq)
         VALUES ($1, $2, 'b-secret', '', 'private', $3, 0)",
    )
    .bind(ch_b_secret)
    .bind(ws_b)
    .bind(carol)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO files (id, workspace_id, uploader_id, object_key, name, mime, size, checksum, uploaded_at)
         VALUES ($1, $2, $3, 'wsb-secret-key', 'wsb.txt', 'text/plain', 10, 'abc', now())",
    )
    .bind(file_b_secret)
    .bind(ws_b)
    .bind(carol)
    .execute(&pool)
    .await
    .unwrap();
    for uid in [alice, bob, carol] {
        sqlx::query("INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2)")
            .bind(ch_a_gen)
            .bind(uid)
            .execute(&pool)
            .await
            .unwrap();
    }

    let secret = "5d9fad840274762a0719b0d6974f16e50580234e0ea064759c4cc34d1ea1ec4f".to_string();
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let (hub, _) = tokio::sync::broadcast::channel(128);
    let storage_dir = tempfile::tempdir().unwrap();
    let storage: std::sync::Arc<dyn crate::storage::Storage> =
        std::sync::Arc::new(LocalStorage::new(storage_dir.path().to_path_buf()));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret.clone(),
        hub,
        storage.clone(),
        format!("http://{addr}"),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let app = crate::api::router(state.clone());
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });
    let http = reqwest::Client::new();
    let tok_alice = crate::auth::issue_token(&secret, alice, 0).unwrap();

    let poll_imp = |job_id: Uuid| {
        let http = http.clone();
        let tok = tok_alice.clone();
        async move {
            for _ in 0..80 {
                let j: ImportJobDto = http
                    .get(format!("http://{addr}/v1/imports/{job_id}"))
                    .bearer_auth(&tok)
                    .send()
                    .await
                    .unwrap()
                    .json()
                    .await
                    .unwrap();
                if matches!(
                    j.status.as_str(),
                    "completed" | "failed" | "canceled" | "rolled_back"
                ) {
                    return j;
                }
                tokio::time::sleep(std::time::Duration::from_millis(35)).await;
            }
            panic!("import {job_id} timed out");
        }
    };

    // === H1: CLI `--include-dms` MUST ONLY include `direct` channels (NEVER unverified Discord GuildText or private!) ===
    let dc_mixed_zip = {
        let mut z = crate::exports::ZipWriter::new();
        let guild_ch = json!({
            "guild": { "id": "G_CLI_1", "name": "CliGuild" },
            "channel": { "id": "C_EXEC", "type": "GuildText", "name": "exec-restricted" },
            "messages": [{ "id": "m_exec", "timestamp": "2026-12-18T10:00:00Z", "content": "SECRET_EXEC", "author": { "id": "u1", "name": "alice" } }]
        });
        let priv_ch = json!({
            "guild": { "id": "G_CLI_1", "name": "CliGuild" },
            "channel": { "id": "C_PRIV", "type": "GuildPrivateThread", "name": "priv-thread" },
            "messages": [{ "id": "m_priv", "timestamp": "2026-12-18T10:01:00Z", "content": "SECRET_PRIV", "author": { "id": "u1", "name": "alice" } }]
        });
        let dm_ch = json!({
            "channel": { "id": "D_AB", "type": "DirectMessage", "name": "dm-cli-ab" },
            "messages": [
                { "id": "m_dm1", "timestamp": "2026-12-18T10:02:00Z", "content": "DM_CLI_OK", "author": { "id": "u1", "name": "alice" } },
                { "id": "m_dm2", "timestamp": "2026-12-18T10:03:00Z", "content": "DM_CLI_REPLY", "author": { "id": "u2", "name": "bob" } }
            ]
        });
        z.add_bytes("exec.json", &serde_json::to_vec(&guild_ch).unwrap())
            .unwrap();
        z.add_bytes("priv.json", &serde_json::to_vec(&priv_ch).unwrap())
            .unwrap();
        z.add_bytes("dm.json", &serde_json::to_vec(&dm_ch).unwrap())
            .unwrap();
        z.finish().unwrap()
    };
    let cli_tmp = tempfile::tempdir().unwrap();
    let dc_zip_path = cli_tmp.path().join("dc-mixed.zip");
    tokio::fs::write(&dc_zip_path, &dc_mixed_zip).await.unwrap();
    let cli_sum = crate::imports::run_cli_platform_import(
        &pool,
        &crate::imports::CliImportArgs {
            source: "discord".into(),
            archive_path: dc_zip_path,
            workspace_slug_or_id: ws_a.to_string(),
            storage_dir: cli_tmp.path().join("blobs"),
            dry_run: false,
            team_filter: None,
            zulip_topic_mode: None,
            slack_token: None,
            passphrase: None,
            include_dms: true,
            conflict_mode: "merge".into(),
        },
    )
    .await
    .unwrap();
    assert_eq!(
        cli_sum.channels, 1,
        "H1: CLI --include-dms must import ONLY direct channel (1), never unverified GuildText or private"
    );
    let leaked_exec: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM channels WHERE workspace_id = $1 AND name IN ('exec-restricted', 'priv-thread')",
    )
    .bind(ws_a)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        leaked_exec, 0,
        "H1: restricted Discord guild/private channels must NOT be created by --include-dms!"
    );

    // === H2: `import_workspace_archive` rewrites DM `dm_key` using remapped user UUIDs AND rejects cross-workspace messages/files ===
    let restore_ws = Uuid::new_v4();
    let old_alice_id = Uuid::new_v4();
    let old_bob_id = Uuid::new_v4();
    let dm_restore_cid = Uuid::new_v4();
    let ts = chrono::Utc::now();
    let build_oar_tar = |bad_msg_ch: Option<Uuid>, bad_file_id: Option<Uuid>| {
        use crate::exports::{
            ExportManifest, ExportedChannel, ExportedFile, ExportedMessage, ExportedUser,
            TarGzWriter,
        };
        let mut tar = TarGzWriter::new();
        let u_lines = [
            serde_json::to_string(&ExportedUser {
                id: old_alice_id,
                email: "alice@r3.io".into(), // matches EXISTING `alice` UUID in target DB!
                display_name: "Alice".into(),
                title: None,
                role: "owner".into(),
                deactivated: false,
                created_at: ts,
                is_member: true,
                deactivated_at: None,
            })
            .unwrap(),
            serde_json::to_string(&ExportedUser {
                id: old_bob_id,
                email: "bob@r3.io".into(), // matches EXISTING `bob` UUID in target DB!
                display_name: "Bob".into(),
                title: None,
                role: "member".into(),
                deactivated: false,
                created_at: ts,
                is_member: true,
                deactivated_at: None,
            })
            .unwrap(),
        ]
        .join("\n")
            + "\n";
        let mut old_pair = [old_alice_id.to_string(), old_bob_id.to_string()];
        old_pair.sort();
        let c_line = serde_json::to_string(&ExportedChannel {
            id: dm_restore_cid,
            name: format!("dm-{dm_restore_cid}"),
            topic: "".into(),
            kind: "direct".into(),
            created_by: old_alice_id,
            created_at: ts,
            dm_key: Some(old_pair.join(":")),
            member_ids: vec![old_alice_id, old_bob_id],
        })
        .unwrap()
            + "\n";
        let m_line = serde_json::to_string(&ExportedMessage {
            id: Uuid::new_v4(),
            channel_id: bad_msg_ch.unwrap_or(dm_restore_cid),
            parent_id: None,
            sender_id: old_alice_id,
            sender_name: "Alice".into(),
            seq: 1,
            body: json!({ "text": "RESTORED_DM_TEXT" }),
            created_at: ts,
            edited_at: None,
        })
        .unwrap()
            + "\n";
        let f_line = if let Some(bfid) = bad_file_id {
            serde_json::to_string(&ExportedFile {
                id: bfid,
                uploader_id: old_alice_id,
                name: "poison.txt".into(),
                mime: "text/plain".into(),
                size: 6,
                checksum: "abc".into(),
                created_at: ts,
                archived_path: Some("blobs/poison".into()),
            })
            .unwrap()
                + "\n"
        } else {
            String::new()
        };
        let manifest = ExportManifest {
            schema_version: 1,
            exported_at: ts,
            scope: "workspace_migration".into(),
            workspace_id: Some(restore_ws),
            workspace_name: Some("Restored H2".into()),
            workspace_slug: Some(format!("h2-{}", &restore_ws.simple().to_string()[..6])),
            message_count: 1,
            channel_count: 1,
            file_count: usize::from(bad_file_id.is_some()),
            consented_dm_users: 2,
            file_checksums: Default::default(),
        };
        tar.add_bytes("data/users.jsonl", u_lines.as_bytes())
            .unwrap();
        tar.add_bytes("data/channels.jsonl", c_line.as_bytes())
            .unwrap();
        tar.add_bytes("data/messages.jsonl", m_line.as_bytes())
            .unwrap();
        tar.add_bytes("data/files.jsonl", f_line.as_bytes())
            .unwrap();
        tar.add_bytes("data/reactions.jsonl", b"").unwrap();
        tar.add_bytes("data/pins.jsonl", b"").unwrap();
        if bad_file_id.is_some() {
            tar.add_bytes("blobs/poison", b"POISON").unwrap();
        }
        tar.add_bytes("manifest.json", &serde_json::to_vec(&manifest).unwrap())
            .unwrap();
        tar.finish().unwrap()
    };

    // (a) Valid restore rewrites `dm_key` to remapped `<min(alice,bob)>:<max(alice,bob)>` so native DM lookup reuses it!
    let ok_oar_path = cli_tmp.path().join("h2-ok.oar.tar.gz");
    tokio::fs::write(&ok_oar_path, build_oar_tar(None, None))
        .await
        .unwrap();
    let h2_storage = cli_tmp.path().join("h2-blobs");
    crate::exports::import_workspace_archive_with_options(
        &pool,
        &ok_oar_path,
        &h2_storage,
        None,
        false,
        crate::exports::WorkspaceRestoreOptions {
            allow_existing_workspace: true,
            allow_existing_user_role_grants: true,
        },
    )
    .await
    .unwrap();
    let mut expected_pair = [alice.to_string(), bob.to_string()];
    expected_pair.sort();
    let stored_dmk: Option<String> =
        sqlx::query_scalar("SELECT dm_key FROM channels WHERE id = $1")
            .bind(dm_restore_cid)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        stored_dmk.as_deref(),
        Some(expected_pair.join(":").as_str()),
        "H2: restored direct channel must rewrite dm_key using remapped target user UUIDs"
    );
    let native_dm = crate::db::create_direct_channel(&pool, restore_ws, alice, &[bob])
        .await
        .unwrap();
    assert_eq!(
        native_dm.id, dm_restore_cid,
        "H2: opening DM after restore must reuse restored DM instead of splitting into a duplicate channel"
    );

    // (b) Tampered archive targeting foreign ws_b's channel OR file MUST be rejected without writing disk blobs!
    let bad_msg_path = cli_tmp.path().join("h2-bad-msg.oar.tar.gz");
    tokio::fs::write(&bad_msg_path, build_oar_tar(Some(ch_b_secret), None))
        .await
        .unwrap();
    assert!(
        crate::exports::import_workspace_archive(&pool, &bad_msg_path, &h2_storage, None, false)
            .await
            .is_err(),
        "H2: cross-workspace message channel_id must be rejected"
    );

    let bad_file_path = cli_tmp.path().join("h2-bad-file.oar.tar.gz");
    tokio::fs::write(&bad_file_path, build_oar_tar(None, Some(file_b_secret)))
        .await
        .unwrap();
    assert!(
        crate::exports::import_workspace_archive(&pool, &bad_file_path, &h2_storage, None, false)
            .await
            .is_err(),
        "H2: cross-workspace file_id collision must be rejected before writing storage blob"
    );
    assert!(
        !h2_storage
            .join(format!("imp-{}", file_b_secret.simple()))
            .exists(),
        "H2: rejected cross-workspace file must NOT touch local storage_dir"
    );

    // === H3 + M2: Duplicate-named DMs + duplicate dm_key DMs + 3-level chained reply + cross-channel reply ===
    let dc_h3_m2_zip = {
        let mut z = crate::exports::ZipWriter::new();
        // DM 1 named "general" (collides with existing public #general!) between u_a & u_b
        let dm1 = json!({
            "channel": { "id": "DM_DUP_1", "type": "DirectMessage", "name": "general" },
            "messages": [
                { "id": "m_root", "timestamp": "2026-12-18T11:00:00Z", "content": "CHAIN_L1_ROOT", "author": { "id": "ua", "name": "alice" } },
                { "id": "m_l2", "timestamp": "2026-12-18T11:01:00Z", "content": "CHAIN_L2_REPLY", "author": { "id": "ub", "name": "bob" }, "reference": { "messageId": "m_root" } },
                { "id": "m_l3", "timestamp": "2026-12-18T11:02:00Z", "content": "CHAIN_L3_DEEP_REPLY", "author": { "id": "ua", "name": "alice" }, "reference": { "messageId": "m_l2" } }
            ]
        });
        // DM 2 ALSO named "general" with DIFFERENT participants (u_a & u_c) + cross-channel reply referencing m_root!
        let dm2 = json!({
            "channel": { "id": "DM_DUP_2", "type": "DirectMessage", "name": "general" },
            "messages": [
                { "id": "m_cross", "timestamp": "2026-12-18T11:03:00Z", "content": "CROSS_CHANNEL_REF", "author": { "id": "uc", "name": "carol" }, "reference": { "messageId": "m_root" } },
                { "id": "m_c2", "timestamp": "2026-12-18T11:04:00Z", "content": "DM2_ALICE", "author": { "id": "ua", "name": "alice" } }
            ]
        });
        // DM 3 with SAME participants (u_a & u_b) as DM 1 -> must reuse canonical dm_key instead of crashing UNIQUE(ws, dm_key)!
        let dm3 = json!({
            "channel": { "id": "DM_DUP_3", "type": "DirectMessage", "name": "general" },
            "messages": [
                { "id": "m_dm3_1", "timestamp": "2026-12-18T11:05:00Z", "content": "DM3_REUSED_DM_KEY", "author": { "id": "ua", "name": "alice" } },
                { "id": "m_dm3_2", "timestamp": "2026-12-18T11:06:00Z", "content": "DM3_BOB", "author": { "id": "ub", "name": "bob" } }
            ]
        });
        z.add_bytes("dm1.json", &serde_json::to_vec(&dm1).unwrap())
            .unwrap();
        z.add_bytes("dm2.json", &serde_json::to_vec(&dm2).unwrap())
            .unwrap();
        z.add_bytes("dm3.json", &serde_json::to_vec(&dm3).unwrap())
            .unwrap();
        z.finish().unwrap()
    };
    let h3_prev: ImportPreviewResponse = http
        .post(format!(
            "http://{addr}/v1/workspaces/{ws_a}/imports/upload?source=discord&filename=h3m2.zip"
        ))
        .bearer_auth(&tok_alice)
        .body(dc_h3_m2_zip)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    http.post(format!("http://{addr}/v1/imports/{}/start", h3_prev.job.id))
        .bearer_auth(&tok_alice)
        .json(&json!({
            "include_direct_messages": true,
            "preserve_threads_reactions_pins": true,
            "silent_import": true
        }))
        .send()
        .await
        .unwrap();
    let h3_done = poll_imp(h3_prev.job.id).await;
    assert_eq!(
        h3_done.status, "completed",
        "H3: duplicate-named and duplicate-dm_key DMs must NOT crash import: {:?}",
        h3_done.error_message
    );
    assert_eq!(h3_done.imported_messages, 7);

    // M2 assertions: M3 is flattened directly to M1 (1-level thread), and cross-channel reply is top-level (parent_id = NULL)!
    let m1_id: Uuid =
        sqlx::query_scalar("SELECT id FROM messages WHERE body->>'text' = 'CHAIN_L1_ROOT'")
            .fetch_one(&pool)
            .await
            .unwrap();
    let m2_parent: Option<Uuid> =
        sqlx::query_scalar("SELECT parent_id FROM messages WHERE body->>'text' = 'CHAIN_L2_REPLY'")
            .fetch_one(&pool)
            .await
            .unwrap();
    let m3_parent: Option<Uuid> = sqlx::query_scalar(
        "SELECT parent_id FROM messages WHERE body->>'text' = 'CHAIN_L3_DEEP_REPLY'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let cross_parent: Option<Uuid> = sqlx::query_scalar(
        "SELECT parent_id FROM messages WHERE body->>'text' = 'CROSS_CHANNEL_REF'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(m2_parent, Some(m1_id));
    assert_eq!(
        m3_parent,
        Some(m1_id),
        "M2: 3-level chained reply must flatten onto top-level root M1 so it stays visible in 1-level threads"
    );
    assert_eq!(
        cross_parent, None,
        "M2: cross-channel reply reference must be downgraded to top-level message"
    );

    // === L1 + M1: Re-import with preserve_threads_reactions_pins=true backfills reactions/pins,
    // and rolling back batch 2 deletes ONLY batch 2's reaction while preserving Carol's live reaction! ===
    let slack_zip = crate::imports::tests::build_fixture_slack_zip();
    let s1_prev: ImportPreviewResponse = http
        .post(format!(
            "http://{addr}/v1/workspaces/{ws_a}/imports/upload?source=slack&filename=s1.zip"
        ))
        .bearer_auth(&tok_alice)
        .body(slack_zip.clone())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    http.post(format!("http://{addr}/v1/imports/{}/start", s1_prev.job.id))
        .bearer_auth(&tok_alice)
        .json(&json!({
            "include_direct_messages": false,
            "preserve_threads_reactions_pins": false,
            "silent_import": true
        }))
        .send()
        .await
        .unwrap();
    let s1_done = poll_imp(s1_prev.job.id).await;
    assert_eq!(s1_done.status, "completed");
    let target_mid: Uuid = sqlx::query_scalar(
        "SELECT id FROM messages WHERE channel_id = $1 AND body->>'text' LIKE '%OarChat Docs%'",
    )
    .bind(ch_a_gen)
    .fetch_one(&pool)
    .await
    .unwrap();
    // Add Carol's live user reaction BEFORE batch 2 backfills Slack's reaction/pin!
    sqlx::query("INSERT INTO reactions (message_id, user_id, emoji) VALUES ($1, $2, '🎉')")
        .bind(target_mid)
        .bind(carol)
        .execute(&pool)
        .await
        .unwrap();

    // Batch 2: re-import SAME Slack archive WITH preserve_threads_reactions_pins = true (L1!)
    let s2_prev: ImportPreviewResponse = http
        .post(format!(
            "http://{addr}/v1/workspaces/{ws_a}/imports/upload?source=slack&filename=s2.zip"
        ))
        .bearer_auth(&tok_alice)
        .body(slack_zip)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    http.post(format!("http://{addr}/v1/imports/{}/start", s2_prev.job.id))
        .bearer_auth(&tok_alice)
        .json(&json!({
            "include_direct_messages": false,
            "preserve_threads_reactions_pins": true,
            "silent_import": true
        }))
        .send()
        .await
        .unwrap();
    let s2_done = poll_imp(s2_prev.job.id).await;
    assert_eq!(s2_done.status, "completed");
    assert_eq!(
        s2_done.imported_messages, 0,
        "L1: re-import must not duplicate messages"
    );
    let rx_cnt_after_s2: i64 =
        sqlx::query_scalar("SELECT count(*) FROM reactions WHERE message_id = $1")
            .bind(target_mid)
            .fetch_one(&pool)
            .await
            .unwrap();
    let pin_cnt_after_s2: i64 =
        sqlx::query_scalar("SELECT count(*) FROM pinned_messages WHERE message_id = $1")
            .bind(target_mid)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        rx_cnt_after_s2, 2,
        "L1: re-import must backfill Slack reaction alongside Carol's live reaction"
    );
    assert_eq!(pin_cnt_after_s2, 1, "L1: re-import must backfill Slack pin");

    // Rollback Batch 2 -> must remove ONLY Slack's backfilled reaction/pin and KEEP Carol's live 🎉 reaction (M1)!
    let s2_rb: ImportJobDto = http
        .post(format!(
            "http://{addr}/v1/imports/{}/rollback",
            s2_prev.job.id
        ))
        .bearer_auth(&tok_alice)
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(s2_rb.status, "rolled_back");
    let remaining_emojis: Vec<String> =
        sqlx::query_scalar("SELECT emoji FROM reactions WHERE message_id = $1 ORDER BY emoji ASC")
            .bind(target_mid)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        remaining_emojis,
        vec!["🎉"],
        "M1: rollback must delete ONLY batch-added reactions via composite_key and preserve Carol's live reaction!"
    );
    let pin_cnt_after_rb: i64 =
        sqlx::query_scalar("SELECT count(*) FROM pinned_messages WHERE message_id = $1")
            .bind(target_mid)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        pin_cnt_after_rb, 0,
        "M1: batch-added pin must be rolled back"
    );

    // === M3: Downgraded workspace MUST still allow admin/owner to REVOKE existing SIEM tokens ===
    let siem_tok: CreatedSiemTokenDto = http
        .post(format!("http://{addr}/v1/workspaces/{ws_a}/siem-tokens"))
        .bearer_auth(&tok_alice)
        .json(&json!({ "name": "ToRevokeAfterDowngrade" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    // Downgrade ws_a to free
    sqlx::query("UPDATE workspace_quotas SET plan_tier = 'free' WHERE workspace_id = $1")
        .bind(ws_a)
        .execute(&pool)
        .await
        .unwrap();
    // Creating a new token or streaming MUST still be blocked (403)
    let r_stream_free = http
        .get(format!(
            "http://{addr}/v1/workspaces/{ws_a}/audit_logs/stream?after_id=0"
        ))
        .bearer_auth(&siem_tok.token)
        .send()
        .await
        .unwrap();
    assert_eq!(r_stream_free.status(), 403);
    // Revoking the existing token MUST SUCCEED (200 OK) even on free plan (M3)!
    let r_revoke_free = http
        .delete(format!(
            "http://{addr}/v1/workspaces/{ws_a}/siem-tokens/{}",
            siem_tok.item.id
        ))
        .bearer_auth(&tok_alice)
        .send()
        .await
        .unwrap();
    assert_eq!(
        r_revoke_free.status(),
        200,
        "M3: admins must be able to revoke existing SIEM tokens even after plan downgrade!"
    );

    server_task.abort();
}

#[tokio::test]
async fn audit_round4_34_regressions_postgres() {
    use oarchat_protocol::exports::{CreatedSiemTokenDto, ExportJobDto};
    use oarchat_protocol::imports::{ImportJobDto, ImportPreviewResponse};
    use oarchat_protocol::models::AuthResponse;

    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();

    let tmp_dir = tempfile::tempdir().unwrap();
    let storage: std::sync::Arc<dyn crate::storage::Storage> =
        std::sync::Arc::new(LocalStorage::new(tmp_dir.path().to_path_buf()));
    let secret = "5d9fad840274762a0719b0d6974f16e50580234e0ea064759c4cc34d1ea1ec4f".to_string();
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let (hub, _) = tokio::sync::broadcast::channel(128);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret,
        hub,
        storage.clone(),
        "https://app.oarchat.test".into(),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    )
    .with_public_api_base_url("https://api.oarchat.test".into());
    let app = crate::api::router(state.clone());
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });
    let http = reqwest::Client::new();

    // Register Alice (Owner) and Bob (Active member)
    let alice_r4_otp =
        crate::email_tokens::seed_register_otp_for_test(&pool, "alice-r4@test.io").await;
    let alice_auth: AuthResponse = http
        .post(format!("http://{addr}/v1/auth/register"))
        .json(&json!({ "email": "alice-r4@test.io", "password": "Password123!", "display_name": "Alice R4", "verification_code": alice_r4_otp }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let bob_r4_otp = crate::email_tokens::seed_register_otp_for_test(&pool, "bob-r4@test.io").await;
    let bob_auth: AuthResponse = http
        .post(format!("http://{addr}/v1/auth/register"))
        .json(&json!({ "email": "bob-r4@test.io", "password": "Password123!", "display_name": "Bob R4", "verification_code": bob_r4_otp }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let tok_alice = alice_auth.token.clone();
    let ws_a = alice_auth.workspaces[0].id;
    let alice_id = alice_auth.user.id;
    let bob_id = bob_auth.user.id;

    sqlx::query("UPDATE users SET email_verified = true WHERE id = ANY($1)")
        .bind(&[alice_id, bob_id][..])
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'admin')")
        .bind(ws_a)
        .bind(bob_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO workspace_quotas (workspace_id, plan_tier) VALUES ($1, 'enterprise')
         ON CONFLICT (workspace_id) DO UPDATE SET plan_tier = 'enterprise'",
    )
    .bind(ws_a)
    .execute(&pool)
    .await
    .unwrap();

    // === #1 CRITICAL + #15 + #16 + #19 + #29: Slack import with external email, member override, prefix, mentions, chained replies ===
    let mut sz = crate::exports::ZipWriter::new();
    sz.add_bytes(
        "users.json",
        serde_json::to_vec(&json!([
            { "id": "U_ALICE", "name": "alice", "profile": { "display_name": "Alice R4", "email": "alice-r4@test.io" } },
            { "id": "U_BOB", "name": "bob", "profile": { "display_name": "Former Bob", "email": "bob-r4@test.io" } },
            { "id": "U_VICTIM", "name": "victim", "deleted": true, "profile": { "display_name": "Real Victim", "email": "victim-real@example.com" } }
        ]))
        .unwrap()
        .as_slice(),
    )
    .unwrap();
    sz.add_bytes(
        "channels.json",
        serde_json::to_vec(&json!([
            { "id": "C_GEN", "name": "general", "members": ["U_ALICE", "U_BOB", "U_VICTIM"] }
        ]))
        .unwrap()
        .as_slice(),
    )
    .unwrap();
    sz.add_bytes(
        "general/2026-12-18.json",
        serde_json::to_vec(&json!([
            { "type": "message", "user": "U_VICTIM", "ts": "1734500000.000100", "text": "Root <@U_ALICE> <!here>" },
            { "type": "message", "user": "U_BOB", "ts": "1734500010.000100", "thread_ts": "1734500000.000100", "text": "Reply 1" },
            { "type": "message", "user": "U_ALICE", "ts": "1734500020.000100", "thread_ts": "1734500000.000100", "text": "Reply 2" }
        ]))
        .unwrap()
        .as_slice(),
    )
    .unwrap();
    let prev: ImportPreviewResponse = http
        .post(format!(
            "http://{addr}/v1/workspaces/{ws_a}/imports/upload?source=slack&filename=r4.zip"
        ))
        .bearer_auth(&tok_alice)
        .body(sz.finish().unwrap())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // Start import with #15 trailing-dash prefix `"slack-"` AND #16 explicit `departed` override on U_BOB
    let started: ImportJobDto = http
        .post(format!("http://{addr}/v1/imports/{}/start", prev.job.id))
        .bearer_auth(&tok_alice)
        .json(&json!({
            "include_direct_messages": false,
            "preserve_threads_reactions_pins": true,
            "silent_import": true,
            "channel_overrides": [{ "source_id": "C_GEN", "selected": true, "action": "prefix", "prefix": "slack-" }],
            "member_overrides": [{ "source_id": "U_BOB", "action": "departed" }]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let mut done_job = started;
    for _ in 0..40 {
        if !matches!(done_job.status.as_str(), "queued" | "running") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        done_job = http
            .get(format!("http://{addr}/v1/imports/{}", done_job.id))
            .bearer_auth(&tok_alice)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
    }
    assert_eq!(done_job.status, "completed");

    // #1 CRITICAL: victim-real@example.com MUST NOT be squatted in global `users` and real owner MUST be able to register!
    let victim_otp =
        crate::email_tokens::seed_register_otp_for_test(&pool, "victim-real@example.com").await;
    let victim_reg = http
        .post(format!("http://{addr}/v1/auth/register"))
        .json(&json!({ "email": "victim-real@example.com", "password": "Password123!", "display_name": "Real Owner", "verification_code": victim_otp }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        victim_reg.status(),
        201,
        "#1 CRITICAL: real owner of external archive email must NOT be blocked from registering!"
    );

    // #15: Prefix `"slack-"` must produce `"slack-general"`, NOT `"slack--general"`
    let prefixed_ch: (Uuid, String) = sqlx::query_as(
        "SELECT id, name FROM channels WHERE workspace_id = $1 AND name LIKE 'slack-%'",
    )
    .bind(ws_a)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        prefixed_ch.1, "slack-general",
        "#15: no double hyphen on prefixed channel"
    );

    // #16: U_BOB with `action: "departed"` MUST NOT be mapped to active workspace member `bob_id`!
    let reply1_sender: Uuid = sqlx::query_scalar(
        "SELECT sender_id FROM messages WHERE channel_id = $1 AND body->>'text' = 'Reply 1'",
    )
    .bind(prefixed_ch.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_ne!(
        reply1_sender, bob_id,
        "#16: explicit departed override must prevent email-matching onto existing workspace member!"
    );

    // #19: Mentions stored in `explicit_mention_ids` / `explicit_mention_all` + `mentions` table (NOT body),
    // and silent import yields `unread_mention_count == 0`!
    let root_row = sqlx::query(
        "SELECT id, body, explicit_mention_ids, explicit_mention_all FROM messages WHERE channel_id = $1 AND parent_id IS NULL",
    )
    .bind(prefixed_ch.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    let root_mid: Uuid = root_row.get("id");
    let root_body: serde_json::Value = root_row.get("body");
    let exp_ids: Vec<Uuid> = root_row.get("explicit_mention_ids");
    let exp_all: Option<bool> = root_row.get("explicit_mention_all");
    assert!(root_body.get("mention_user_ids").is_none());
    assert!(root_body.get("mention_all").is_none());
    assert!(exp_ids.contains(&alice_id));
    assert_eq!(exp_all, Some(true));
    let mn_cnt: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM mentions WHERE message_id = $1 AND user_id = $2 AND is_direct = true",
    )
    .bind(root_mid)
    .bind(alice_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        mn_cnt, 1,
        "#19: mentions table must record imported direct mention"
    );
    // Reset Alice's last_read_seq to 0 and confirm unread_mention_count STILL excludes imported_silent!
    sqlx::query(
        "UPDATE channel_members SET last_read_seq = 0 WHERE channel_id = $1 AND user_id = $2",
    )
    .bind(prefixed_ch.0)
    .bind(alice_id)
    .execute(&pool)
    .await
    .unwrap();
    let chs_for_alice = crate::db::channels_for_user_with_default(&pool, ws_a, alice_id, "general")
        .await
        .unwrap();
    let imported_ch_dto = chs_for_alice
        .iter()
        .find(|c| c.id == prefixed_ch.0)
        .unwrap();
    assert_eq!(
        imported_ch_dto.unread_mention_count, 0,
        "#19: silent imported messages must NOT create phantom unread_mention_count!"
    );

    // #1 CRITICAL rollback user cleanup: rolling back batch deletes placeholder `users` rows
    let batch_user_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT entity_id FROM data_import_batch_items WHERE job_id = $1 AND entity_type = 'user' AND entity_id IS NOT NULL",
    )
    .bind(done_job.id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(!batch_user_ids.is_empty());
    let rb_res = http
        .post(format!("http://{addr}/v1/imports/{}/rollback", done_job.id))
        .bearer_auth(&tok_alice)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(rb_res.status(), 200);
    let remaining_batch_users: i64 =
        sqlx::query_scalar("SELECT count(*) FROM users WHERE id = ANY($1)")
            .bind(&batch_user_ids)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        remaining_batch_users, 0,
        "#1 CRITICAL: rollback must delete unreferenced batch-created placeholder users!"
    );

    // === #8: remind-consent uses frontend app_base_url, enforces 24h cooldown ===
    let r_rem1 = http
        .post(format!(
            "http://{addr}/v1/workspaces/{ws_a}/exports/remind-consent"
        ))
        .bearer_auth(&tok_alice)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(r_rem1.status(), 200);
    let outbox_base: String = sqlx::query_scalar(
        "SELECT base_url FROM mail_outbox WHERE kind = 'export_consent_reminder' LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        outbox_base, "https://app.oarchat.test",
        "#8: export consent reminder must use frontend app_base_url, not public_api_base_url"
    );
    let r_rem2 = http
        .post(format!(
            "http://{addr}/v1/workspaces/{ws_a}/exports/remind-consent"
        ))
        .bearer_auth(&tok_alice)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(
        r_rem2.status(),
        409,
        "#8: repeat remind-consent within 24h must be rejected with 409 cooldown"
    );

    // === #9 + #20: SIEM rejects negative cursor (400), rejects demoted creator & suspended workspace ===
    let bob_siem: CreatedSiemTokenDto = http
        .post(format!("http://{addr}/v1/workspaces/{ws_a}/siem-tokens"))
        .bearer_auth(&bob_auth.token)
        .json(&json!({ "name": "BobSIEM" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let r_neg = http
        .get(format!(
            "http://{addr}/v1/workspaces/{ws_a}/audit_logs/stream?cursor=-5"
        ))
        .bearer_auth(&bob_siem.token)
        .send()
        .await
        .unwrap();
    assert_eq!(
        r_neg.status(),
        400,
        "#20: negative SIEM cursor must return 400"
    );

    // Legacy numeric cursor matching latest id must NOT replay older rows!
    let max_audit_id: i64 =
        sqlx::query_scalar("SELECT COALESCE(MAX(id), 0) FROM audit_logs WHERE workspace_id = $1")
            .bind(ws_a)
            .fetch_one(&pool)
            .await
            .unwrap();
    let r_leg = http
        .get(format!(
            "http://{addr}/v1/workspaces/{ws_a}/audit_logs/stream?cursor={max_audit_id}"
        ))
        .bearer_auth(&bob_siem.token)
        .send()
        .await
        .unwrap();
    assert_eq!(r_leg.status(), 200);
    assert!(
        r_leg.text().await.unwrap().trim().is_empty(),
        "#20: legacy numeric cursor at max id must NOT replay historical rows"
    );

    // Demote Bob to `member` -> Bob's SIEM token MUST immediately be rejected (403) (#9)
    sqlx::query("UPDATE memberships SET role = 'member' WHERE workspace_id = $1 AND user_id = $2")
        .bind(ws_a)
        .bind(bob_id)
        .execute(&pool)
        .await
        .unwrap();
    let r_demoted = http
        .get(format!(
            "http://{addr}/v1/workspaces/{ws_a}/audit_logs/stream"
        ))
        .bearer_auth(&bob_siem.token)
        .send()
        .await
        .unwrap();
    assert_eq!(
        r_demoted.status(),
        403,
        "#9: SIEM token of demoted creator must immediately return 403"
    );

    // Alice's SIEM token rejected when workspace is suspended (#9)
    let alice_siem: CreatedSiemTokenDto = http
        .post(format!("http://{addr}/v1/workspaces/{ws_a}/siem-tokens"))
        .bearer_auth(&tok_alice)
        .json(&json!({ "name": "AliceSIEM" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    sqlx::query("UPDATE workspaces SET suspended_at = now() WHERE id = $1")
        .bind(ws_a)
        .execute(&pool)
        .await
        .unwrap();
    let r_susp = http
        .get(format!(
            "http://{addr}/v1/workspaces/{ws_a}/audit_logs/stream"
        ))
        .bearer_auth(&alice_siem.token)
        .send()
        .await
        .unwrap();
    assert_eq!(
        r_susp.status(),
        403,
        "#9: SIEM token must be rejected when workspace is suspended"
    );
    sqlx::query("UPDATE workspaces SET suspended_at = NULL WHERE id = $1")
        .bind(ws_a)
        .execute(&pool)
        .await
        .unwrap();

    // === #21 + #22: Channel attachment preserves `.pdf` extension, personal `json` has `channels.jsonl`,
    // and canceling a ready personal export CANNOT bypass 24h cooldown! ===
    let gen_ch_id: Uuid =
        sqlx::query_scalar("SELECT id FROM channels WHERE workspace_id = $1 LIMIT 1")
            .bind(ws_a)
            .fetch_one(&pool)
            .await
            .unwrap();
    let pdf_fid = Uuid::new_v4();
    let pdf_okey = format!("test-pdf-{}", pdf_fid.simple());
    use sha2::Digest as _;
    let pdf_bytes = b"%PDF-1.7 test";
    let pdf_sha = hex::encode(sha2::Sha256::digest(pdf_bytes));
    std::fs::write(tmp_dir.path().join(&pdf_okey), pdf_bytes).unwrap();
    sqlx::query(
        "INSERT INTO files (id, workspace_id, uploader_id, object_key, name, mime, size, checksum, storage_backend, uploaded_at)
         VALUES ($1, $2, $3, $4, 'Q4_Report.pdf', 'application/pdf', $5, $6, 'local', now())",
    )
    .bind(pdf_fid)
    .bind(ws_a)
    .bind(alice_id)
    .bind(&pdf_okey)
    .bind(pdf_bytes.len() as i64)
    .bind(&pdf_sha)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO messages (id, channel_id, sender_id, seq, body, client_msg_id)
         VALUES ($1, $2, $3, 1, $4, $1)",
    )
    .bind(Uuid::new_v4())
    .bind(gen_ch_id)
    .bind(alice_id)
    .bind(json!({
        "text": "Webhook release note",
        "sender_name": "CI Bot",
        "attachments": [{ "file_id": pdf_fid, "name": "Q4_Report.pdf", "mime": "application/pdf", "size": 13 }]
    }))
    .execute(&pool)
    .await
    .unwrap();
    let ch_exp: ExportJobDto = http
        .post(format!("http://{addr}/v1/channels/{gen_ch_id}/export"))
        .bearer_auth(&tok_alice)
        .json(&json!({ "format": "jsonl", "include_attachments": true }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ch_exp.status, "ready");
    let ch_zip = http
        .get(format!("http://{addr}/v1/exports/{}/download", ch_exp.id))
        .bearer_auth(&tok_alice)
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    let ch_entries = crate::imports::parsers::read_zip_safe(&ch_zip).unwrap();
    assert!(
        ch_entries
            .keys()
            .any(|k| k.starts_with("attachments/") && k.ends_with(".pdf")),
        "#21: exported attachment must preserve .pdf extension, keys={:?}",
        ch_entries.keys().collect::<Vec<_>>()
    );
    let ch_jsonl_key = ch_entries.keys().find(|k| k.ends_with(".jsonl")).unwrap();
    let ch_jsonl_txt = String::from_utf8_lossy(ch_entries.get(ch_jsonl_key).unwrap());
    assert!(
        ch_jsonl_txt.contains("CI Bot"),
        "#21: load_channel_messages must preserve webhook sender_name"
    );

    // Personal `json` export includes `channels.jsonl`, and cancel-after-ready cannot reset 24h cooldown (#21, #22)
    let p_exp: ExportJobDto = http
        .post(format!("http://{addr}/v1/me/exports"))
        .bearer_auth(&tok_alice)
        .json(&json!({ "format": "json", "include_messages": true, "include_attachments": false, "include_profile": true }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let mut p_ready = p_exp;
    for _ in 0..40 {
        if !matches!(p_ready.status.as_str(), "queued" | "running") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        p_ready = http
            .get(format!("http://{addr}/v1/exports/{}", p_ready.id))
            .bearer_auth(&tok_alice)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
    }
    assert_eq!(p_ready.status, "ready");
    let p_zip = http
        .get(format!("http://{addr}/v1/exports/{}/download", p_ready.id))
        .bearer_auth(&tok_alice)
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    let p_entries = crate::imports::parsers::read_zip_safe(&p_zip).unwrap();
    assert!(
        p_entries.contains_key("channels.jsonl"),
        "#21: personal json export must include channels.jsonl"
    );
    // Cancel the ready personal export and immediately attempt a second personal export -> MUST still get 409 (#22)!
    let _ = http
        .post(format!("http://{addr}/v1/exports/{}/cancel", p_ready.id))
        .bearer_auth(&tok_alice)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    let p_bypass = http
        .post(format!("http://{addr}/v1/me/exports"))
        .bearer_auth(&tok_alice)
        .json(&json!({ "format": "json" }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        p_bypass.status(),
        409,
        "#22: canceling a completed personal export must NOT reset 24h cooldown!"
    );

    // === #10: CLI `import_workspace_archive` marks restored files `storage_backend = 'local'` & skips zombie files ===
    let mig_job: ExportJobDto = http
        .post(format!("http://{addr}/v1/workspaces/{ws_a}/exports"))
        .bearer_auth(&tok_alice)
        .json(&json!({ "scope": "workspace_migration", "include_attachments": true }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let mut mig_ready = mig_job;
    for _ in 0..40 {
        if !matches!(mig_ready.status.as_str(), "queued" | "running") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        mig_ready = http
            .get(format!("http://{addr}/v1/exports/{}", mig_ready.id))
            .bearer_auth(&tok_alice)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
    }
    assert_eq!(mig_ready.status, "ready");
    let mig_bytes = http
        .get(format!(
            "http://{addr}/v1/exports/{}/download",
            mig_ready.id
        ))
        .bearer_auth(&tok_alice)
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    let mig_path = tmp_dir.path().join("mig-restore.oar.tar.gz");
    std::fs::write(&mig_path, &mig_bytes).unwrap();
    // Restore into a fresh isolated TestDb via CLI and verify storage_backend = 'local' (#10)
    let _restore_db = crate::test_db::TestDb::new().await;
    let restore_dir = tmp_dir.path().join("cli-restored-files");
    let summary = crate::exports::import_workspace_archive(
        &_restore_db.pool,
        &mig_path,
        &restore_dir,
        None,
        true,
    )
    .await
    .unwrap();
    assert_eq!(summary.files_restored, 1);
    let restored_backend: Option<String> =
        sqlx::query_scalar("SELECT storage_backend FROM files WHERE id = $1")
            .bind(pdf_fid)
            .fetch_one(&_restore_db.pool)
            .await
            .unwrap();
    assert_eq!(
        restored_backend.as_deref(),
        Some("local"),
        "#10: CLI workspace restore must explicitly mark storage_backend = 'local'"
    );

    server_task.abort();
}

#[tokio::test]
async fn security_audit_high_medium_low_backend_regressions() {
    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let fx = setup(&pool, true).await;

    // 1. H2/H3: Removed member cannot rejoin via pre-existing reusable link invite,
    //    but CAN rejoin via a freshly issued targeted email invite created AFTER removal.
    let (reusable_code, _) = invites::create(&pool, fx.workspace, fx.user1, None)
        .await
        .unwrap();
    let user3 = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, email, display_name, password_hash, email_verified)
         VALUES ($1, 'u3-rejoin@test.local', 'User 3', 'test-only', true)",
    )
    .bind(user3)
    .execute(&pool)
    .await
    .unwrap();
    invites::accept(&pool, &reusable_code, user3, None)
        .await
        .unwrap();
    db::remove_workspace_member(&pool, fx.workspace, user3, fx.user1)
        .await
        .unwrap();
    let rejoin_err = invites::accept(&pool, &reusable_code, user3, None)
        .await
        .unwrap_err();
    assert!(
        matches!(rejoin_err, ApiError::Forbidden),
        "H2/H3: removed member must be blocked from rejoining via reusable link invite, got {rejoin_err:?}"
    );
    let (targeted_code, _) = invites::create_with_options(
        &pool,
        fx.workspace,
        fx.user1,
        None,
        invites::CreateInviteOptions {
            role: "member",
            ttl_days: 7,
            max_uses: 1,
            note: None,
            target_email: Some("u3-rejoin@test.local"),
            crypto: None,
            base_url: None,
        },
    )
    .await
    .unwrap();
    invites::accept(&pool, &targeted_code, user3, None)
        .await
        .expect("fresh targeted invite created after removal must allow explicit re-invitation");

    // 2. H5/H6/M28/M29: Demoted or deactivated inviter's invites are revoked and unusable.
    db::set_workspace_role(&pool, fx.workspace, fx.user2, fx.user1, "admin")
        .await
        .unwrap();
    let (admin_inv_code, _) = invites::create(&pool, fx.workspace, fx.user2, None)
        .await
        .unwrap();
    db::set_workspace_role(&pool, fx.workspace, fx.user2, fx.user1, "member")
        .await
        .unwrap();
    let user4 = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, email, display_name, password_hash, email_verified)
         VALUES ($1, 'u4-demoted@test.local', 'User 4', 'test-only', true)",
    )
    .bind(user4)
    .execute(&pool)
    .await
    .unwrap();
    assert!(
        invites::accept(&pool, &admin_inv_code, user4, None)
            .await
            .is_err(),
        "H5/H6: invite created by a subsequently demoted admin must not be redeemable"
    );

    // 3. H4/H10: Password reset unlinks all oauth_identities.
    let oauth_uid = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, email, display_name, password_hash, email_verified)
         VALUES ($1, 'oauth-unlink@test.local', 'OAuth User', $2, true)",
    )
    .bind(oauth_uid)
    .bind(crate::auth::hash_password("initial-password-123").unwrap())
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO oauth_identities (provider, provider_user_id, user_id, email)
         VALUES ('google', 'sub-unlink-1', $1, 'oauth-unlink@test.local')",
    )
    .bind(oauth_uid)
    .execute(&pool)
    .await
    .unwrap();
    let (reset_tok, _) =
        crate::email_tokens::create_token(&pool, oauth_uid, "reset", Duration::minutes(30))
            .await
            .unwrap();
    crate::email_tokens::reset_password(&pool, &reset_tok, "rotated-password-456")
        .await
        .unwrap();
    let remaining_oauth: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM oauth_identities WHERE user_id = $1")
            .bind(oauth_uid)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        remaining_oauth, 0,
        "H4: password reset must unlink all oauth_identities"
    );

    // 4. H1/M38: Legacy null-session push device row with null session metadata is NOT eligible.
    sqlx::query(
        "INSERT INTO push_devices (user_id, platform, provider, token, environment, bundle_id)
         VALUES ($1, 'ios', 'apns', $2, 'sandbox', 'com.oarchat.app')",
    )
    .bind(fx.user1)
    .bind("d".repeat(64))
    .execute(&pool)
    .await
    .unwrap();
    let legacy_eligible =
        crate::push::list_user_apns_devices(&pool, fx.user1, &["kid_any".to_string()])
            .await
            .unwrap();
    assert!(
        legacy_eligible.is_empty(),
        "H1/M38: null-session push device without bound session metadata must never deliver"
    );

    // 5. M31: Reactions, pins, and saves on a reply under a deleted root are rejected with NotFound.
    let (root, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "thread root" }),
        None,
    )
    .await
    .unwrap();
    let (reply, _) = messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "thread reply" }),
        Some(root.id),
    )
    .await
    .unwrap();
    messages::delete_message(&pool, root.id, fx.user1)
        .await
        .unwrap();
    assert!(matches!(
        messages::toggle_reaction(&pool, reply.id, fx.user2, "🔥").await,
        Err(ApiError::NotFound)
    ));
    assert!(matches!(
        messages::pin_message(&pool, reply.id, fx.user1).await,
        Err(ApiError::NotFound)
    ));
    assert!(matches!(
        messages::save_later(&pool, reply.id, fx.user2).await,
        Err(ApiError::NotFound)
    ));

    // 6. L14: Display name containing ASCII control characters is rejected.
    assert!(
        db::update_user_profile(&pool, fx.user1, Some("Alice\x07Evil"), None)
            .await
            .is_err(),
        "L14: control characters in display_name must be rejected"
    );

    // 7. M32 (X-de4a97c258): Multi-IP flood filling minimum global `max_pending_attempts` (64)
    //    must NEVER block a fresh legitimate source IP; per-IP and per-challenge quotas still
    //    reject abusive sources individually and preserve `callback_started = true` handoffs.
    let oauth_cfg = crate::oauth::OAuthConfig {
        google: Some(crate::oauth::OAuthProviderConfig {
            client_id: "test-google-cid".into(),
            client_secret: "test-google-secret".into(),
            authorize_url: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            token_url: "https://oauth2.googleapis.com/token".into(),
            userinfo_url: "https://openidconnect.googleapis.com/v1/userinfo".into(),
        }),
    };
    let (hub, _) = tokio::sync::broadcast::channel(16);
    let (_stx, srx) = tokio::sync::watch::channel(false);
    let files_dir = tempfile::tempdir().unwrap();
    let storage: std::sync::Arc<dyn crate::storage::Storage> = std::sync::Arc::new(
        crate::storage::LocalStorage::new(files_dir.path().to_path_buf()),
    );
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        "test-oauth-fair-share-secret-32-chars-min!!".into(),
        hub,
        storage,
        "https://chat.example.com".into(),
        false,
        oauth_cfg,
        srx,
    );
    {
        let mut snap = (*state.runtime.load_full()).clone();
        snap.oauth.max_pending_attempts = 64;
        state.runtime.store(std::sync::Arc::new(snap));
    }
    let mk_query = |seed: usize| crate::models::OAuthAuthorizeQuery {
        invite_code: None,
        redirect_uri: None,
        handoff_challenge: format!("{seed:043}"),
        client_kind: Some("web".into()),
    };
    // Insert 1 legitimate `callback_started = true` attempt on a distinct IP (must survive eviction).
    let protected =
        crate::oauth::begin_login_for_ip(&state, "google", mk_query(999_001), Some("198.51.100.1"))
            .await
            .expect("protected attempt must succeed");
    sqlx::query("UPDATE oauth_login_attempts SET callback_started = true WHERE id = $1")
        .bind(protected.state)
        .execute(&pool)
        .await
        .unwrap();
    // 16 distinct attacker IPs × 4 attempts = 64 rows (exceeds minimum soft cap 64 with protected row).
    for ip_idx in 1..=16usize {
        let ip = format!("203.0.113.{ip_idx}");
        for j in 0..4usize {
            crate::oauth::begin_login_for_ip(
                &state,
                "google",
                mk_query(ip_idx * 100 + j),
                Some(&ip),
            )
            .await
            .expect("attacker within per-IP quota succeeds");
        }
        // 5th attempt from same attacker IP MUST be rejected individually.
        let over_ip = crate::oauth::begin_login_for_ip(
            &state,
            "google",
            mk_query(ip_idx * 100 + 99),
            Some(&ip),
        )
        .await
        .unwrap_err();
        assert!(
            matches!(over_ip, ApiError::RateLimited { .. }),
            "over-quota IP must be rate-limited, got {over_ip:?}"
        );
    }
    // Fresh legitimate user from clean IP #17 MUST succeed even at full soft cap 64.
    let legit = crate::oauth::begin_login_for_ip(
        &state,
        "google",
        mk_query(888_001),
        Some("198.51.100.77"),
    )
    .await
    .expect("X-de4a97c258: fresh legitimate IP must never be globally blocked");
    let protected_still_exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM oauth_login_attempts WHERE id = $1)")
            .bind(protected.state)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        protected_still_exists,
        "fair-share eviction must preserve callback_started = true attempts"
    );
    let legit_exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM oauth_login_attempts WHERE id = $1)")
            .bind(legit.state)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(legit_exists);
    // Single challenge cannot fan out across distinct IPs beyond per-challenge cap (4).
    let shared_ch = format!("{:043}", 777_001);
    for ip_idx in 1..=4usize {
        let ip = format!("192.0.2.{ip_idx}");
        crate::oauth::begin_login_for_ip(
            &state,
            "google",
            crate::models::OAuthAuthorizeQuery {
                invite_code: None,
                redirect_uri: None,
                handoff_challenge: shared_ch.clone(),
                client_kind: Some("web".into()),
            },
            Some(&ip),
        )
        .await
        .expect("within per-challenge cap succeeds");
    }
    let over_ch = crate::oauth::begin_login_for_ip(
        &state,
        "google",
        crate::models::OAuthAuthorizeQuery {
            invite_code: None,
            redirect_uri: None,
            handoff_challenge: shared_ch,
            client_kind: Some("web".into()),
        },
        Some("192.0.2.5"),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(over_ch, ApiError::RateLimited { .. }),
        "5th attempt reusing same challenge across IPs must be rejected, got {over_ch:?}"
    );
}

#[tokio::test]
async fn direct_channel_hide_auto_unhide_clear_history_and_group_leave_end_to_end() {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message as WsMsg;

    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;

    // Add Carol into the workspace for 3-person Group DM tests
    let carol = add_test_user(&pool).await;
    db::add_workspace_member(&pool, fx.workspace, carol, fx.user1)
        .await
        .unwrap();

    let (hub, _) = tokio::sync::broadcast::channel(128);
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let dir = tempfile::tempdir().unwrap();
    let storage = std::sync::Arc::new(LocalStorage::new(dir.path().to_path_buf()));
    let secret = "dm-lifecycle-integration-secret-32!!".to_string();
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret.clone(),
        hub,
        storage,
        "http://127.0.0.1:8091".to_string(),
        true,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let app = crate::api::router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });

    let tok_u1 = crate::auth::issue_token(&secret, fx.user1, 0).unwrap();
    let tok_u2 = crate::auth::issue_token(&secret, fx.user2, 0).unwrap();
    let tok_carol = crate::auth::issue_token(&secret, carol, 0).unwrap();
    let http = reqwest::Client::new();

    // Create 1v1 DM (user1 <-> user2)
    let dm = db::create_direct_channel(&pool, fx.workspace, fx.user1, &[fx.user2])
        .await
        .unwrap();

    // Connect user1 over WebSocket so we verify real-time channel.granted on peer message unhide
    let (mut ws_u1, _) = tokio_tungstenite::connect_async(ws_bearer_req(addr, &tok_u1))
        .await
        .unwrap();
    let _hello = ws_u1.next().await.unwrap().unwrap();

    // ------------------------------------------------------------------
    // 1. Hide / Close DM & automatic unhide (reopen + incoming message)
    // ------------------------------------------------------------------
    // Non-DM channel cannot be hidden
    let bad_hide = http
        .post(format!("http://{addr}/v1/channels/{}/hide", fx.channel))
        .bearer_auth(&tok_u1)
        .send()
        .await
        .unwrap();
    assert_eq!(bad_hide.status(), 400);
    assert_eq!(
        bad_hide.json::<serde_json::Value>().await.unwrap()["code"],
        "only_direct_channel_can_hide"
    );

    // Seed msg #1 from user2 (unread for user1), then hide DM as user1
    let (m1, _) = messages::create_message(
        &pool,
        dm.id,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "第一条私信 @Alice secret-before-clear" }),
        None,
    )
    .await
    .unwrap();
    let hide_resp = http
        .post(format!("http://{addr}/v1/channels/{}/hide", dm.id))
        .bearer_auth(&tok_u1)
        .send()
        .await
        .unwrap();
    assert_eq!(hide_resp.status(), 200);

    // Hidden from user1's channels & categories, STILL visible to user2
    let u1_chs = db::channels_for_user(&pool, fx.workspace, fx.user1)
        .await
        .unwrap();
    assert!(
        !u1_chs.iter().any(|c| c.id == dm.id),
        "hidden DM must be excluded from user1's channel list"
    );
    let u1_cats = crate::categories::list_categories(&pool, fx.user1, fx.workspace)
        .await
        .unwrap();
    assert!(
        !u1_cats.iter().any(|cat| cat.channel_ids.contains(&dm.id)),
        "hidden DM must be excluded from user1's categories"
    );
    let u2_chs = db::channels_for_user(&pool, fx.workspace, fx.user2)
        .await
        .unwrap();
    assert!(
        u2_chs.iter().any(|c| c.id == dm.id),
        "hiding DM for user1 must NOT affect user2"
    );

    // Reopening via POST /v1/channels/direct unhides for user1 with history intact
    let reopen_resp = http
        .post(format!("http://{addr}/v1/channels/direct"))
        .bearer_auth(&tok_u1)
        .json(&json!({ "workspace_id": fx.workspace, "user_ids": [fx.user2] }))
        .send()
        .await
        .unwrap();
    assert_eq!(reopen_resp.status(), 201);
    let u1_chs_after_reopen = db::channels_for_user(&pool, fx.workspace, fx.user1)
        .await
        .unwrap();
    assert!(u1_chs_after_reopen.iter().any(|c| c.id == dm.id));

    // Hide again, then user2 sends msg #2 via REST -> user1 auto-unhides + receives WS channel.granted
    assert_eq!(
        http.post(format!("http://{addr}/v1/channels/{}/hide", dm.id))
            .bearer_auth(&tok_u1)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    let send_m2 = http
        .post(format!("http://{addr}/v1/channels/{}/messages", dm.id))
        .bearer_auth(&tok_u2)
        .json(&json!({ "text": "第二条唤醒消息 wake-up-dm" }))
        .send()
        .await
        .unwrap();
    assert_eq!(send_m2.status(), 201);
    let m2: crate::models::MessageDto = send_m2.json().await.unwrap();

    let mut saw_grant = false;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Some(Ok(WsMsg::Text(frame)))) =
            tokio::time::timeout(std::time::Duration::from_millis(300), ws_u1.next()).await
        {
            let ev: serde_json::Value = serde_json::from_str(&frame).unwrap();
            if ev["type"] == "channel.granted" && ev["channel_id"] == dm.id.to_string() {
                saw_grant = true;
                break;
            }
        }
    }
    assert!(
        saw_grant,
        "incoming message to hidden DM must emit channel.granted to unhidden recipient"
    );
    let u1_dm_resurfaced = db::channels_for_user(&pool, fx.workspace, fx.user1)
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.id == dm.id)
        .expect("DM must automatically reappear for user1 after peer sends new message");
    assert_eq!(u1_dm_resurfaced.unread_count, 1);

    // ------------------------------------------------------------------
    // 2. One-Sided Clear Chat History (self-only across every query)
    // ------------------------------------------------------------------
    // Non-DM channel cannot clear history
    let bad_clear = http
        .post(format!(
            "http://{addr}/v1/channels/{}/clear-history",
            fx.channel
        ))
        .bearer_auth(&tok_u1)
        .send()
        .await
        .unwrap();
    assert_eq!(bad_clear.status(), 400);
    assert_eq!(
        bad_clear.json::<serde_json::Value>().await.unwrap()["code"],
        "only_direct_channel_can_clear"
    );

    // Pin, save, later, and add thread reply to m1 before clearing
    messages::pin_message(&pool, m1.id, fx.user1).await.unwrap();
    messages::save_message(&pool, m1.id, fx.user1)
        .await
        .unwrap();
    messages::save_later(&pool, m1.id, fx.user1).await.unwrap();
    let (_reply1, _) = messages::create_message(
        &pool,
        dm.id,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "老话题串回复 thread-before-clear" }),
        Some(m1.id),
    )
    .await
    .unwrap();

    // Clear history for user1
    let clear_resp = http
        .post(format!("http://{addr}/v1/channels/{}/clear-history", dm.id))
        .bearer_auth(&tok_u1)
        .send()
        .await
        .unwrap();
    assert_eq!(clear_resp.status(), 200);
    let clear_body: crate::models::ClearChannelHistoryResponse = clear_resp.json().await.unwrap();
    assert!(clear_body.ok);
    assert_eq!(clear_body.channel_id, dm.id);
    assert!(clear_body.cleared_before_seq >= m2.seq);

    // For user1: messages, pins, thread replies, fetch_message, search, saved, later, threads, preview ALL cleared!
    let u1_page = messages::list_messages(&pool, dm.id, fx.user1, None, None, 50)
        .await
        .unwrap();
    assert!(u1_page.messages.is_empty());
    assert!(
        messages::list_pinned(&pool, dm.id, fx.user1)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        messages::list_thread_replies(&pool, m1.id, fx.user1).await,
        Err(ApiError::NotFound)
    ));
    assert!(matches!(
        messages::fetch_message(&pool, m1.id, fx.user1).await,
        Err(ApiError::NotFound)
    ));
    let u1_search = messages::search_messages_filtered(
        &pool,
        fx.user1,
        Some(fx.workspace),
        Some(dm.id),
        None,
        "secret-before-clear",
        20,
        0,
    )
    .await
    .unwrap();
    assert_eq!(u1_search.total, 0);
    assert!(
        messages::list_saved_in_workspace(&pool, fx.user1, Some(fx.workspace))
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        messages::list_later_in_workspace(&pool, fx.user1, Some(fx.workspace))
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        messages::list_threads_in_workspace(&pool, fx.user1, Some(fx.workspace))
            .await
            .unwrap()
            .is_empty()
    );
    let u1_dm_cleared = db::channels_for_user(&pool, fx.workspace, fx.user1)
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.id == dm.id)
        .unwrap();
    assert_eq!(
        u1_dm_cleared.cleared_before_seq,
        clear_body.cleared_before_seq
    );
    assert_eq!(u1_dm_cleared.unread_count, 0);
    assert_eq!(u1_dm_cleared.pinned_count, 0);
    assert!(u1_dm_cleared.last_message_preview.is_none());

    // For user2 (peer): full history, pins, search, preview remain 100% UNTOUCHED!
    let u2_page = messages::list_messages(&pool, dm.id, fx.user2, None, None, 50)
        .await
        .unwrap();
    assert_eq!(u2_page.messages.len(), 2);
    assert_eq!(
        messages::list_pinned(&pool, dm.id, fx.user2)
            .await
            .unwrap()
            .len(),
        1
    );
    let u2_search = messages::search_messages_filtered(
        &pool,
        fx.user2,
        Some(fx.workspace),
        Some(dm.id),
        None,
        "secret-before-clear",
        20,
        0,
    )
    .await
    .unwrap();
    assert_eq!(u2_search.total, 1);

    // New message #3 after clear is visible to user1 (and ONLY #3)
    let (m3, _) = messages::create_message(
        &pool,
        dm.id,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "清空后的新消息 fresh-after-clear" }),
        None,
    )
    .await
    .unwrap();
    let u1_after_m3 = messages::list_messages(&pool, dm.id, fx.user1, None, None, 50)
        .await
        .unwrap();
    assert_eq!(u1_after_m3.messages.len(), 1);
    assert_eq!(u1_after_m3.messages[0].id, m3.id);

    // ------------------------------------------------------------------
    // 3. Leave Group DM (1v1 still rejected; Group DM detaches dm_key)
    // ------------------------------------------------------------------
    // 1v1 DM MUST still reject leave
    let bad_leave_1v1 = http
        .post(format!("http://{addr}/v1/channels/{}/leave", dm.id))
        .bearer_auth(&tok_u1)
        .send()
        .await
        .unwrap();
    assert_eq!(bad_leave_1v1.status(), 400);
    assert_eq!(
        bad_leave_1v1.json::<serde_json::Value>().await.unwrap()["code"],
        "direct_channel_membership_immutable"
    );

    // Create 3-person Group DM (user1, user2, carol) and set a custom title
    let group_dm = db::create_direct_channel(&pool, fx.workspace, fx.user1, &[fx.user2, carol])
        .await
        .unwrap();
    assert!(group_dm.is_group_dm);
    db::update_group_direct_title(&pool, group_dm.id, fx.user1, "发布作战室")
        .await
        .unwrap();

    // Carol leaves the Group DM via REST
    let leave_grp = http
        .post(format!("http://{addr}/v1/channels/{}/leave", group_dm.id))
        .bearer_auth(&tok_carol)
        .send()
        .await
        .unwrap();
    assert_eq!(leave_grp.status(), 200);

    // Carol no longer sees or accesses the Group DM
    let carol_chs = db::channels_for_user(&pool, fx.workspace, carol)
        .await
        .unwrap();
    assert!(!carol_chs.iter().any(|c| c.id == group_dm.id));
    assert!(matches!(
        messages::list_messages(&pool, group_dm.id, carol, None, None, 20).await,
        Err(ApiError::NotChannelMember)
    ));

    // Remaining members still see it as `is_group_dm = true` with custom title, separate from their 1v1 DM, and can still rename it!
    let u1_grp_after = db::channels_for_user(&pool, fx.workspace, fx.user1)
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.id == group_dm.id)
        .expect("remaining member must still see detached Group DM");
    assert!(
        u1_grp_after.is_group_dm,
        "detached Group DM with 2 remaining members must retain is_group_dm = true"
    );
    assert_eq!(u1_grp_after.topic, "发布作战室");
    assert_eq!(u1_grp_after.participants.len(), 2);
    db::update_group_direct_title(&pool, group_dm.id, fx.user1, "发布作战室 v2")
        .await
        .unwrap();

    // Starting a new Group DM with [user2, carol] creates a brand-new conversation (does NOT pull carol back into old one!)
    let fresh_grp = db::create_direct_channel(&pool, fx.workspace, fx.user1, &[fx.user2, carol])
        .await
        .unwrap();
    assert_ne!(
        fresh_grp.id, group_dm.id,
        "leaving a Group DM must detach dm_key so recreating starts a fresh conversation"
    );

    server.abort();
}

#[tokio::test]
async fn cleared_dm_hides_old_thread_replies_in_pins_fetch_edit_files_download_and_ws_suppression()
{
    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let dm = db::create_direct_channel(&pool, fx.workspace, fx.user1, &[fx.user2])
        .await
        .unwrap();

    // Seed 3 uploaded files: f1 attached to M1 (uploaded by user1), f2 attached to M2 (uploaded by user2),
    // and f3 an unattached staged upload by user1.
    let f1 = files::create_file(
        &pool,
        fx.workspace,
        fx.user1,
        "from-u1.txt",
        "text/plain",
        12,
        "",
    )
    .await
    .unwrap();
    let f1 = files::claim_upload(&pool, f1.id, fx.user1).await.unwrap();
    files::finish_upload(
        &pool,
        f1.id,
        fx.user1,
        f1.upload_lease.unwrap(),
        12,
        "sha-f1",
    )
    .await
    .unwrap();

    let f2 = files::create_file(
        &pool,
        fx.workspace,
        fx.user2,
        "from-u2.txt",
        "text/plain",
        12,
        "",
    )
    .await
    .unwrap();
    let f2 = files::claim_upload(&pool, f2.id, fx.user2).await.unwrap();
    files::finish_upload(
        &pool,
        f2.id,
        fx.user2,
        f2.upload_lease.unwrap(),
        12,
        "sha-f2",
    )
    .await
    .unwrap();

    let f3 = files::create_file(
        &pool,
        fx.workspace,
        fx.user1,
        "unattached-u1.txt",
        "text/plain",
        12,
        "",
    )
    .await
    .unwrap();
    let f3 = files::claim_upload(&pool, f3.id, fx.user1).await.unwrap();
    files::finish_upload(
        &pool,
        f3.id,
        fx.user1,
        f3.upload_lease.unwrap(),
        12,
        "sha-f3",
    )
    .await
    .unwrap();

    let (m1, _) = messages::create_message(
        &pool,
        dm.id,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "old root", "attachments": [{ "file_id": f1.id }] }),
        None,
    )
    .await
    .unwrap();
    let (_m2, _) = messages::create_message(
        &pool,
        dm.id,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "other root", "attachments": [{ "file_id": f2.id }] }),
        None,
    )
    .await
    .unwrap();

    // User1 clears history (watermark covers M1 & M2) and hides the DM with muted notify_level="none".
    db::clear_direct_channel_history(&pool, dm.id, fx.user1)
        .await
        .unwrap();
    db::set_channel_notification_level(&pool, dm.id, fx.user1, "none")
        .await
        .unwrap();
    db::hide_direct_channel(&pool, dm.id, fx.user1)
        .await
        .unwrap();

    // User2 replies to cleared old root M1 and pins the reply!
    let reply_out = messages::create_message_detailed(
        &pool,
        dm.id,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "reply on old thread" }),
        Some(m1.id),
    )
    .await
    .unwrap();
    let reply = reply_out.message;
    // Replying to a root already cleared by user1 must suppress realtime WS broadcast to user1
    // AND must NOT auto-unhide user1's hidden DM.
    assert!(
        reply_out.suppressed_user_ids.contains(&fx.user1),
        "user1 cleared past M1 so reply must be suppressed for user1"
    );
    assert!(
        reply_out.unhidden_members.is_empty(),
        "reply to cleared old root must NOT unhide user1's hidden DM"
    );
    messages::pin_message(&pool, reply.id, fx.user2)
        .await
        .unwrap();

    // User1 must NOT see pinned reply, pinned_count must be 0, fetch/pin/save/edit must return 404.
    assert!(
        messages::list_pinned(&pool, dm.id, fx.user1)
            .await
            .unwrap()
            .is_empty(),
        "list_pinned must hide replies under a cleared parent root"
    );
    assert!(matches!(
        messages::fetch_message(&pool, reply.id, fx.user1).await,
        Err(ApiError::NotFound)
    ));
    assert!(matches!(
        messages::pin_message(&pool, reply.id, fx.user1).await,
        Err(ApiError::NotFound)
    ));
    assert!(matches!(
        messages::save_message(&pool, reply.id, fx.user1).await,
        Err(ApiError::NotFound)
    ));
    assert!(matches!(
        messages::edit_message(
            &pool,
            m1.id,
            fx.user1,
            json!({ "text": "cannot edit cleared" })
        )
        .await,
        Err(ApiError::NotFound)
    ));

    // User2 (who did NOT clear) still sees the pinned reply and pinned_count == 1.
    assert_eq!(
        messages::list_pinned(&pool, dm.id, fx.user2)
            .await
            .unwrap()
            .len(),
        1
    );
    let u2_dm = db::channels_for_user(&pool, fx.workspace, fx.user2)
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.id == dm.id)
        .unwrap();
    assert_eq!(u2_dm.pinned_count, 1);

    // Direct download permission & workspace files list respect cleared watermark:
    // - user1 cannot download EITHER their own cleared attachment f1 OR user2's cleared attachment f2 (403)
    // - user1 CAN still download their unattached staged upload f3
    // - user2 (who did NOT clear) CAN still download f1
    // - user1's workspace files list excludes BOTH cleared f1 and f2, while still listing f3
    assert!(matches!(
        files::file_for_download(&pool, f1.id, fx.user1).await,
        Err(ApiError::Forbidden)
    ));
    assert!(matches!(
        files::file_for_download(&pool, f2.id, fx.user1).await,
        Err(ApiError::Forbidden)
    ));
    assert!(
        files::file_for_download(&pool, f3.id, fx.user1)
            .await
            .is_ok()
    );
    assert!(
        files::file_for_download(&pool, f1.id, fx.user2)
            .await
            .is_ok()
    );
    let u1_files = files::list_workspace_files_filtered(
        &pool,
        fx.workspace,
        fx.user1,
        &files::WorkspaceFileFilter::default(),
    )
    .await
    .unwrap();
    assert!(
        !u1_files.iter().any(|f| f.id == f1.id || f.id == f2.id),
        "cleared DM attachments (including own upload f1) must not appear in Files list"
    );
    assert!(
        u1_files.iter().any(|f| f.id == f3.id),
        "unattached staged upload f3 must remain visible in uploader's Files list"
    );

    // Now user2 sends a brand-new root message -> auto-unhides user1 with persisted notify_level="none"!
    let fresh_out = messages::create_message_detailed(
        &pool,
        dm.id,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "hello again" }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(fresh_out.channel_kind, "direct");
    assert_eq!(
        fresh_out.unhidden_members,
        vec![(fx.user1, "none".to_string())],
        "auto-unhide must report persisted notify_level for channel.granted notification hints"
    );
    assert!(fresh_out.suppressed_user_ids.is_empty());

    // User1's unhidden DM still reports pinned_count == 0 (old pinned reply stays hidden).
    let u1_dm = db::channels_for_user(&pool, fx.workspace, fx.user1)
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.id == dm.id)
        .expect("user1 DM unhidden by new root message");
    assert_eq!(u1_dm.pinned_count, 0);
}

#[tokio::test]
async fn cleared_dm_suppresses_ws_message_updated_for_cleared_root_and_old_thread_reply() {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message as WsMsg;

    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;

    let (hub, _) = tokio::sync::broadcast::channel(128);
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let secret = "test-jwt-secret-message-updated-suppressed".to_string();
    let tmp_store_dir =
        std::env::temp_dir().join(format!("oarchat_personal_export_clear_{}", Uuid::new_v4()));
    std::fs::create_dir_all(&tmp_store_dir).unwrap();
    let storage: std::sync::Arc<dyn crate::storage::Storage> =
        std::sync::Arc::new(crate::storage::LocalStorage::new(tmp_store_dir.clone()));
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret.clone(),
        hub,
        storage.clone(),
        "http://127.0.0.1".to_string(),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let app = crate::api::router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });

    let tok_u1 = crate::auth::issue_token(&secret, fx.user1, 0).unwrap();
    let tok_u2 = crate::auth::issue_token(&secret, fx.user2, 0).unwrap();
    let http = reqwest::Client::new();
    let dm = db::create_direct_channel(&pool, fx.workspace, fx.user1, &[fx.user2])
        .await
        .unwrap();

    // Upload two files as user1: one attached to a message that user1 will clear, and one unattached.
    let f_cleared_own = files::create_file(
        &pool,
        fx.workspace,
        fx.user1,
        "cleared-own.txt",
        "text/plain",
        11,
        "",
    )
    .await
    .unwrap();
    let f_cleared_own = files::claim_upload(&pool, f_cleared_own.id, fx.user1)
        .await
        .unwrap();
    storage
        .put(&f_cleared_own.object_key, b"secret-file")
        .await
        .unwrap();
    files::finish_upload(
        &pool,
        f_cleared_own.id,
        fx.user1,
        f_cleared_own.upload_lease.unwrap(),
        11,
        "sha-cleared-own",
    )
    .await
    .unwrap();
    let f_staged_own = files::create_file(
        &pool,
        fx.workspace,
        fx.user1,
        "staged-own.txt",
        "text/plain",
        11,
        "",
    )
    .await
    .unwrap();
    let f_staged_own = files::claim_upload(&pool, f_staged_own.id, fx.user1)
        .await
        .unwrap();
    storage
        .put(&f_staged_own.object_key, b"staged-file")
        .await
        .unwrap();
    files::finish_upload(
        &pool,
        f_staged_own.id,
        fx.user1,
        f_staged_own.upload_lease.unwrap(),
        11,
        "sha-staged-own",
    )
    .await
    .unwrap();

    // User1 sends own root with f_cleared_own (seq=1), User2 sends root m_old (seq=2),
    // then User1 clears history (cleared_before_seq=2).
    let (_m_old_own, _) = messages::create_message(
        &pool,
        dm.id,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "USER1_OWN_CLEARED_SECRET", "attachments": [{ "file_id": f_cleared_own.id }] }),
        None,
    )
    .await
    .unwrap();
    let (m_old, _) = messages::create_message(
        &pool,
        dm.id,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "old root secret" }),
        None,
    )
    .await
    .unwrap();
    db::clear_direct_channel_history(&pool, dm.id, fx.user1)
        .await
        .unwrap();

    // User2 replies to cleared old root m_old (reply has seq=2 > 1, parent has seq=1 <= 1),
    // and also sends a fresh visible root m_fresh (seq=3 > 1).
    let (m_old_reply, _) = messages::create_message(
        &pool,
        dm.id,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "reply on cleared thread" }),
        Some(m_old.id),
    )
    .await
    .unwrap();
    let (m_fresh, _) = messages::create_message(
        &pool,
        dm.id,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "fresh post-clear root" }),
        None,
    )
    .await
    .unwrap();

    // Connect both users via WebSocket.
    let (mut ws_u1, _) = tokio_tungstenite::connect_async(ws_bearer_req(addr, &tok_u1))
        .await
        .unwrap();
    let _ = ws_u1.next().await.unwrap().unwrap();
    let (mut ws_u2, _) = tokio_tungstenite::connect_async(ws_bearer_req(addr, &tok_u2))
        .await
        .unwrap();
    let _ = ws_u2.next().await.unwrap().unwrap();

    // User2 edits: (1) cleared root m_old, (2) reply m_old_reply under cleared root, (3) visible m_fresh.
    for (mid, next_text) in [
        (m_old.id, "EDITED_CLEARED_ROOT_SECRET"),
        (m_old_reply.id, "EDITED_CLEARED_THREAD_REPLY_SECRET"),
        (m_fresh.id, "EDITED_VISIBLE_FRESH"),
    ] {
        let resp = http
            .patch(format!("http://{addr}/v1/messages/{mid}"))
            .bearer_auth(&tok_u2)
            .json(&json!({ "text": next_text }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
    }

    // User2 (who did NOT clear) must receive all 3 clean `message.updated` events (no `_suppressed_user_ids`).
    let mut u2_updated_ids = Vec::new();
    while u2_updated_ids.len() < 3 {
        let raw = tokio::time::timeout(std::time::Duration::from_secs(3), ws_u2.next())
            .await
            .expect("timed out waiting for user2 message.updated")
            .unwrap()
            .unwrap();
        if let WsMsg::Text(t) = raw {
            assert!(
                !t.contains("_suppressed_user_ids"),
                "internal key leaked: {t}"
            );
            let v: serde_json::Value = serde_json::from_str(&t).unwrap();
            if v["type"] == "message.updated" {
                u2_updated_ids.push(v["message"]["id"].as_str().unwrap().to_string());
            }
        }
    }
    assert_eq!(
        u2_updated_ids,
        vec![
            m_old.id.to_string(),
            m_old_reply.id.to_string(),
            m_fresh.id.to_string()
        ]
    );

    // User1 (who cleared seq <= 1) must ONLY receive `message.updated` for `m_fresh`,
    // NEVER receiving `EDITED_CLEARED_ROOT_SECRET` or `EDITED_CLEARED_THREAD_REPLY_SECRET`.
    let mut u1_seen_fresh = false;
    for _ in 0..8 {
        match tokio::time::timeout(std::time::Duration::from_millis(500), ws_u1.next()).await {
            Ok(Some(Ok(WsMsg::Text(t)))) => {
                assert!(
                    !t.contains("_suppressed_user_ids"),
                    "internal key leaked: {t}"
                );
                assert!(
                    !t.contains("EDITED_CLEARED_ROOT_SECRET")
                        && !t.contains("EDITED_CLEARED_THREAD_REPLY_SECRET"),
                    "cleared message edit leaked over WS to user1: {t}"
                );
                let v: serde_json::Value = serde_json::from_str(&t).unwrap();
                if v["type"] == "message.updated" {
                    assert_eq!(v["message"]["id"], m_fresh.id.to_string());
                    u1_seen_fresh = true;
                    break;
                }
            }
            Err(_) => break,
            _ => {}
        }
    }
    assert!(
        u1_seen_fresh,
        "user1 must still receive message.updated for post-clear message"
    );

    // Personal export for user1 must also respect cleared_before_seq for BOTH messages and attachments:
    // excludes cleared roots/replies & `cleared-own.txt`, while keeping `EDITED_VISIBLE_FRESH` & `staged-own.txt`.
    let p_exp: oarchat_protocol::ExportJobDto = http
        .post(format!("http://{addr}/v1/me/exports"))
        .bearer_auth(&tok_u1)
        .json(&json!({
            "format": "json",
            "include_messages": true,
            "include_attachments": true,
            "include_profile": true
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let mut p_ready = p_exp;
    for _ in 0..40 {
        if !matches!(p_ready.status.as_str(), "queued" | "running") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        p_ready = http
            .get(format!("http://{addr}/v1/exports/{}", p_ready.id))
            .bearer_auth(&tok_u1)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
    }
    assert_eq!(p_ready.status, "ready");
    let p_zip = http
        .get(format!("http://{addr}/v1/exports/{}/download", p_ready.id))
        .bearer_auth(&tok_u1)
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    let p_entries = crate::imports::parsers::read_zip_safe(&p_zip).unwrap();
    let all_text: String = p_entries
        .iter()
        .filter(|(k, _)| k.ends_with(".jsonl") || k.ends_with(".json"))
        .map(|(_, bytes)| String::from_utf8_lossy(bytes).into_owned())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        all_text.contains("EDITED_VISIBLE_FRESH"),
        "personal export must retain visible post-clear messages"
    );
    assert!(
        !all_text.contains("USER1_OWN_CLEARED_SECRET")
            && !all_text.contains("EDITED_CLEARED_ROOT_SECRET")
            && !all_text.contains("EDITED_CLEARED_THREAD_REPLY_SECRET"),
        "personal export must exclude cleared DM messages and replies under cleared roots"
    );
    assert!(
        !p_entries.keys().any(|k| k.contains("cleared-own.txt")),
        "personal export must exclude attachments referenced only by cleared messages, keys={:?}",
        p_entries.keys().collect::<Vec<_>>()
    );
    assert!(
        p_entries.keys().any(|k| k.contains("staged-own.txt")),
        "personal export must still include unattached staged uploads, keys={:?}",
        p_entries.keys().collect::<Vec<_>>()
    );

    server.abort();
    let _ = std::fs::remove_dir_all(&tmp_store_dir);
}

#[tokio::test]
async fn auth_duplicate_registration_password_reset_and_magic_link_feedback() {
    use tokio::net::TcpListener;

    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let fx = setup(&pool, true).await;

    let secret = "5d9fad840274762a0719b0d6974f16e50580234e0ea064759c4cc34d1ea1ec4f".to_string();
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let (hub, _) = tokio::sync::broadcast::channel(64);
    let temp = tempfile::tempdir().unwrap();
    let storage: std::sync::Arc<dyn crate::storage::Storage> =
        std::sync::Arc::new(crate::storage::LocalStorage::new(temp.path().to_path_buf()));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret,
        hub,
        storage,
        format!("http://{addr}"),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    // Raise IP rate limits for this multi-scenario test while preserving per-email cooldown checks.
    {
        let mut snap = (**state.runtime.load()).clone();
        snap.ratelimit.register_per_ip_min = 60;
        snap.ratelimit.reset_mail_per_ip_min = 60;
        state.runtime.store(std::sync::Arc::new(snap));
    }
    let app = crate::api::router(state.clone());
    let server = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });
    let http = reqwest::Client::new();

    // 1. Register a legitimate user first via /v1/auth/register/code + /v1/auth/register.
    let send_new = http
        .post(format!("http://{addr}/v1/auth/register/code"))
        .json(&json!({ "email": "already-reg@example.com" }))
        .send()
        .await
        .unwrap();
    assert_eq!(send_new.status(), 200);

    // Immediate resend on unregistered email hits 60s cooldown cleanly.
    let resend_too_fast = http
        .post(format!("http://{addr}/v1/auth/register/code"))
        .json(&json!({ "email": "already-reg@example.com" }))
        .send()
        .await
        .unwrap();
    assert_eq!(resend_too_fast.status(), 400);
    assert_eq!(
        resend_too_fast.json::<serde_json::Value>().await.unwrap()["code"],
        "verification_code_cooldown"
    );

    // Seed a known OTP and complete registration.
    let otp =
        crate::email_tokens::seed_register_otp_for_test(&pool, "already-reg@example.com").await;
    let reg_ok = http
        .post(format!("http://{addr}/v1/auth/register"))
        .json(&json!({
            "email": "already-reg@example.com",
            "password": "StrongPassword123!",
            "display_name": "Already Registered",
            "verification_code": otp,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(reg_ok.status(), 201);

    // 2. Requesting a register code for an already-registered email (case-insensitive)
    //    MUST return 409 Conflict (`email_taken`) and NOT insert any OTP row or trigger fake cooldown.
    sqlx::query(
        "DELETE FROM registration_email_otps WHERE email_lower = 'already-reg@example.com'",
    )
    .execute(&pool)
    .await
    .unwrap();
    for attempt in 1..=2 {
        let dup_code = http
            .post(format!("http://{addr}/v1/auth/register/code"))
            .json(&json!({ "email": "Already-Reg@Example.COM" }))
            .send()
            .await
            .unwrap();
        assert_eq!(
            dup_code.status(),
            409,
            "attempt {attempt}: already-registered email must return 409 Conflict"
        );
        let body: serde_json::Value = dup_code.json().await.unwrap();
        assert_eq!(body["code"], "email_taken");
    }
    let otp_rows_after_dup: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM registration_email_otps WHERE email_lower = 'already-reg@example.com'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(otp_rows_after_dup, 0);

    // 3. Submitting /v1/auth/register for an already-registered email (even with a pre-existing OTP)
    //    MUST return 409 Conflict (`email_taken`), never `verification_code_invalid`.
    let race_otp =
        crate::email_tokens::seed_register_otp_for_test(&pool, "already-reg@example.com").await;
    let dup_reg = http
        .post(format!("http://{addr}/v1/auth/register"))
        .json(&json!({
            "email": "already-reg@example.com",
            "password": "AnotherPassword123!",
            "display_name": "Duplicate Attempt",
            "verification_code": race_otp,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(dup_reg.status(), 409);
    assert_eq!(
        dup_reg.json::<serde_json::Value>().await.unwrap()["code"],
        "email_taken"
    );

    // 4. Register OTP distinguishes wrong code vs max-attempts burned vs expired code.
    let _fresh_otp =
        crate::email_tokens::seed_register_otp_for_test(&pool, "otp-check@example.com").await;
    for attempt in 1..=4 {
        let bad_resp = http
            .post(format!("http://{addr}/v1/auth/register"))
            .json(&json!({
                "email": "otp-check@example.com",
                "password": "StrongPassword123!",
                "display_name": "Otp Check",
                "verification_code": "000000",
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_resp.status(), 400);
        let body: serde_json::Value = bad_resp.json().await.unwrap();
        assert_eq!(
            body["code"], "verification_code_invalid",
            "attempt {attempt} expected verification_code_invalid"
        );
    }
    let burned_resp = http
        .post(format!("http://{addr}/v1/auth/register"))
        .json(&json!({
            "email": "otp-check@example.com",
            "password": "StrongPassword123!",
            "display_name": "Otp Check",
            "verification_code": "000000",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(burned_resp.status(), 400);
    assert_eq!(
        burned_resp.json::<serde_json::Value>().await.unwrap()["code"],
        "verification_code_expired"
    );

    let expired_otp =
        crate::email_tokens::seed_register_otp_for_test(&pool, "otp-expired@example.com").await;
    sqlx::query(
        "UPDATE registration_email_otps SET expires_at = now() - interval '1 minute' WHERE email_lower = 'otp-expired@example.com'",
    )
    .execute(&pool)
    .await
    .unwrap();
    let exp_resp = http
        .post(format!("http://{addr}/v1/auth/register"))
        .json(&json!({
            "email": "otp-expired@example.com",
            "password": "StrongPassword123!",
            "display_name": "Otp Expired",
            "verification_code": expired_otp,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(exp_resp.status(), 400);
    assert_eq!(
        exp_resp.json::<serde_json::Value>().await.unwrap()["code"],
        "verification_code_expired"
    );

    // 5. Password reset send rejects invalid, unregistered, deactivated, unverified-OAuth,
    //    recovery-blocked emails and rapid resend instead of silently returning 200 OK.
    let reset_bad_email = http
        .post(format!("http://{addr}/v1/auth/password/reset/send"))
        .json(&json!({ "email": "not-an-email" }))
        .send()
        .await
        .unwrap();
    assert_eq!(reset_bad_email.status(), 400);
    assert_eq!(
        reset_bad_email.json::<serde_json::Value>().await.unwrap()["code"],
        "invalid_email"
    );

    // F-f46255ddcb: password-reset preflight returns a uniform 200 OK without revealing account existence or status.
    let reset_unreg = http
        .post(format!("http://{addr}/v1/auth/password/reset/send"))
        .json(&json!({ "email": "never-registered@example.com" }))
        .send()
        .await
        .unwrap();
    assert_eq!(reset_unreg.status(), 200);
    let unreg_outbox: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM mail_outbox WHERE email = 'never-registered@example.com'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(unreg_outbox, 0);

    // Deactivated account
    let mut tx = pool.begin().await.unwrap();
    let deact_u = db::insert_user_in_tx(
        &mut tx,
        "deact-reset@example.com",
        &crate::auth::hash_password("Pass123456!").unwrap(),
        "Deact User",
        true,
    )
    .await
    .unwrap();
    sqlx::query("UPDATE users SET deactivated_at = now() WHERE id = $1")
        .bind(deact_u.id)
        .execute(&mut *tx)
        .await
        .unwrap();
    // Unverified OAuth-only account
    let _unver_oauth = db::insert_user_in_tx(
        &mut tx,
        "unver-oauth@example.com",
        "!oauth",
        "Unver OAuth",
        false,
    )
    .await
    .unwrap();
    // Recovery-blocked account
    let blk_u = db::insert_user_in_tx(
        &mut tx,
        "blocked-reset@example.com",
        &crate::auth::hash_password("Pass123456!").unwrap(),
        "Blocked User",
        true,
    )
    .await
    .unwrap();
    sqlx::query("UPDATE users SET email_reset_blocked = true WHERE id = $1")
        .bind(blk_u.id)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    // Deactivated email also cannot re-register!
    let deact_reg_code = http
        .post(format!("http://{addr}/v1/auth/register/code"))
        .json(&json!({ "email": "deact-reset@example.com" }))
        .send()
        .await
        .unwrap();
    assert_eq!(deact_reg_code.status(), 409);
    assert_eq!(
        deact_reg_code.json::<serde_json::Value>().await.unwrap()["code"],
        "email_taken"
    );

    for em in [
        "deact-reset@example.com",
        "unver-oauth@example.com",
        "blocked-reset@example.com",
    ] {
        let r = http
            .post(format!("http://{addr}/v1/auth/password/reset/send"))
            .json(&json!({ "email": em }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200, "uniform reset send for {em}");
        let enqueued: i64 = sqlx::query_scalar("SELECT count(*) FROM mail_outbox WHERE email = $1")
            .bind(em)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(enqueued, 0, "ineligible account {em} must not enqueue mail");
    }

    // Active registered account succeeds once, then immediate resend hits 60s cooldown
    // (identically to unknown emails so cooldown never reveals account existence).
    let reset_ok = http
        .post(format!("http://{addr}/v1/auth/password/reset/send"))
        .json(&json!({ "email": "already-reg@example.com" }))
        .send()
        .await
        .unwrap();
    assert_eq!(reset_ok.status(), 200);
    let reset_cd = http
        .post(format!("http://{addr}/v1/auth/password/reset/send"))
        .json(&json!({ "email": "already-reg@example.com" }))
        .send()
        .await
        .unwrap();
    assert_eq!(reset_cd.status(), 400);
    assert_eq!(
        reset_cd.json::<serde_json::Value>().await.unwrap()["code"],
        "verification_code_cooldown"
    );
    let unreg_cd = http
        .post(format!("http://{addr}/v1/auth/password/reset/send"))
        .json(&json!({ "email": "never-registered@example.com" }))
        .send()
        .await
        .unwrap();
    assert_eq!(unreg_cd.status(), 400);
    assert_eq!(
        unreg_cd.json::<serde_json::Value>().await.unwrap()["code"],
        "verification_code_cooldown"
    );
    let reset_outbox_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM mail_outbox WHERE email = 'already-reg@example.com'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(reset_outbox_count, 1);

    // 6. Magic link request rejects invalid email syntax, while unknown/non-guest emails return uniform 200 without creating links (F-21e8e4e940).
    let ml_bad = http
        .post(format!("http://{addr}/v1/auth/magic-link/request"))
        .json(&json!({ "email": "bad-email" }))
        .send()
        .await
        .unwrap();
    assert_eq!(ml_bad.status(), 400);
    assert_eq!(
        ml_bad.json::<serde_json::Value>().await.unwrap()["code"],
        "invalid_email"
    );

    let ml_unknown = http
        .post(format!("http://{addr}/v1/auth/magic-link/request"))
        .json(&json!({ "email": format!("{}@test.local", fx.user1) }))
        .send()
        .await
        .unwrap();
    assert_eq!(ml_unknown.status(), 200);
    let ml_links: i64 =
        sqlx::query_scalar("SELECT count(*) FROM guest_magic_links WHERE lower(email) = lower($1)")
            .bind(format!("{}@test.local", fx.user1))
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(ml_links, 0);

    server.abort();
}

#[tokio::test]
async fn s3_direct_upload_fallback_and_multi_format_photo_video_file_uploads_succeed() {
    use axum::{
        Router,
        body::Bytes,
        extract::{Path as AxPath, State},
        http::{HeaderMap, StatusCode},
        response::IntoResponse,
        routing::put,
    };
    use std::collections::HashMap;
    use std::sync::Arc;
    use tokio::sync::Mutex;

    // Mock S3-compatible object store that simulates COS/OSS quirks:
    // - Rejects `x-amz-checksum-mode: ENABLED` on HEAD with 501 Not Implemented
    // - Returns `Content-Type: binary/octet-stream` on HEAD
    type ObjMap = Arc<Mutex<HashMap<String, Vec<u8>>>>;
    let s3_store: ObjMap = Arc::new(Mutex::new(HashMap::new()));
    let s3_app = Router::new()
        .route(
            "/{bucket}/{key}",
            put(
                |State(map): State<ObjMap>,
                 AxPath((bucket, key)): AxPath<(String, String)>,
                 body: Bytes| async move {
                    map.lock()
                        .await
                        .insert(format!("{bucket}/{key}"), body.to_vec());
                    StatusCode::OK
                },
            )
            .get(
                |State(map): State<ObjMap>, AxPath((bucket, key)): AxPath<(String, String)>| async move {
                    match map.lock().await.get(&format!("{bucket}/{key}")).cloned() {
                        Some(b) => (StatusCode::OK, b).into_response(),
                        None => StatusCode::NOT_FOUND.into_response(),
                    }
                },
            )
            .head(
                |State(map): State<ObjMap>,
                 AxPath((bucket, key)): AxPath<(String, String)>,
                 headers: HeaderMap| async move {
                    if headers.contains_key("x-amz-checksum-mode") {
                        return StatusCode::NOT_IMPLEMENTED.into_response();
                    }
                    match map.lock().await.get(&format!("{bucket}/{key}")) {
                        Some(b) => (
                            StatusCode::OK,
                            [
                                (axum::http::header::CONTENT_LENGTH, b.len().to_string()),
                                (
                                    axum::http::header::CONTENT_TYPE,
                                    "binary/octet-stream".to_string(),
                                ),
                                (axum::http::header::ETAG, "\"mock-etag\"".to_string()),
                            ],
                        )
                            .into_response(),
                        None => StatusCode::NOT_FOUND.into_response(),
                    }
                },
            )
            .delete(
                |State(map): State<ObjMap>, AxPath((bucket, key)): AxPath<(String, String)>| async move {
                    map.lock().await.remove(&format!("{bucket}/{key}"));
                    StatusCode::NO_CONTENT
                },
            ),
        )
        .with_state(s3_store.clone());

    let s3_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let s3_addr = s3_listener.local_addr().unwrap();
    let s3_server = tokio::spawn(async move {
        axum::serve(s3_listener, s3_app).await.unwrap();
    });

    let _test_db = crate::test_db::TestDb::new().await;
    let pool = _test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let storage: Arc<dyn crate::storage::Storage> = Arc::new(
        crate::storage::S3Storage::from_config(crate::storage::S3Config {
            endpoint: format!("http://{s3_addr}"),
            bucket: "oarchat-test".into(),
            region: "us-east-1".into(),
            access_key_id: "test-key".into(),
            secret_access_key: "test-secret".into(),
        })
        .unwrap(),
    );
    let (hub, _) = tokio::sync::broadcast::channel(32);
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let secret = "upload-fallback-test-secret-32chars!".to_string();
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret.clone(),
        hub,
        storage.clone(),
        "http://127.0.0.1:8091".to_string(),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let mut cfg = (**state.runtime.load()).clone();
    cfg.storage.backend = "s3".into();
    cfg.storage.endpoint = format!("http://{s3_addr}");
    cfg.storage.bucket = "oarchat-test".into();
    cfg.active_storage = Some(storage);
    state.runtime.store(Arc::new(cfg));
    let app = crate::api::router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });

    let token = crate::auth::issue_token(&secret, fx.user1, 0).unwrap();
    let http = reqwest::Client::new();

    // 1. Simulate Web CORS failure on S3 direct upload: presign issues `direct_upload_url` +
    //    `direct_upload_lease`, client skips direct PUT and falls back to `PUT /v1/files/{id}/content`
    //    with a >300 KiB video payload (proving /content bypasses outer 256 KiB DefaultBodyLimit).
    let mut large_mp4 = b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00isomiso2mp41".to_vec();
    large_mp4.resize(320 * 1024, 0x5A);
    let large_sha = files::checksum_hex(&large_mp4);
    let p_video: serde_json::Value = http
        .post(format!("http://{addr}/v1/files/presign"))
        .bearer_auth(&token)
        .json(&json!({
            "workspace_id": fx.workspace,
            "name": "demo-clip.mp4",
            "mime": "video/mp4",
            "size": large_mp4.len() as i64,
            "checksum": large_sha,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        p_video["direct_upload_url"].as_str().is_some(),
        "S3 backend should return direct_upload_url"
    );
    assert!(
        p_video["direct_upload_lease"].as_str().is_some(),
        "S3 backend should return direct_upload_lease"
    );
    let video_id = p_video["file_id"].as_str().unwrap().to_string();

    // Fallback PUT /v1/files/{id}/content supersedes the unused direct-upload lease cleanly.
    let fb_put = http
        .put(format!("http://{addr}/v1/files/{video_id}/content"))
        .bearer_auth(&token)
        .header("content-type", "video/mp4")
        .body(large_mp4.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(fb_put.status(), 200);
    let fb_json: serde_json::Value = fb_put.json().await.unwrap();
    assert_eq!(fb_json["ok"], true);
    assert_eq!(fb_json["size"], large_mp4.len() as i64);
    assert_eq!(fb_json["checksum"], large_sha);

    // 2. Direct upload + /complete on S3 provider returning 501 on x-amz-checksum-mode +
    //    `Content-Type: binary/octet-stream` must succeed cleanly.
    let png_bytes = tiny_test_png_bytes();
    let png_sha = files::checksum_hex(&png_bytes);
    let p_png: serde_json::Value = http
        .post(format!("http://{addr}/v1/files/presign"))
        .bearer_auth(&token)
        .json(&json!({
            "workspace_id": fx.workspace,
            "name": "photo.png",
            "mime": "image/png",
            "size": png_bytes.len() as i64,
            "checksum": png_sha,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let png_id = p_png["file_id"].as_str().unwrap().to_string();
    let direct_url = p_png["direct_upload_url"].as_str().unwrap();
    let direct_lease = p_png["direct_upload_lease"].as_str().unwrap();
    let direct_put = http
        .put(direct_url)
        .header("content-type", "image/png")
        .body(png_bytes.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(direct_put.status(), 200);
    let complete_resp = http
        .post(format!("http://{addr}/v1/files/{png_id}/complete"))
        .bearer_auth(&token)
        .json(&json!({ "lease": direct_lease }))
        .send()
        .await
        .unwrap();
    assert_eq!(complete_resp.status(), 200);

    // 3. Upload diverse formats (MOV, 3G2, MTS, PDF, binary/octet-stream, extensionless) via fallback
    //    and attach all of them to a channel message, then download and verify exact bytes.
    let mut attached_ids = vec![
        (
            video_id.clone(),
            "demo-clip.mp4",
            "video/mp4",
            large_mp4.len() as i64,
        ),
        (
            png_id.clone(),
            "photo.png",
            "image/png",
            png_bytes.len() as i64,
        ),
    ];
    for (fname, mime, expected_mime, payload) in [
        (
            "clip.mov",
            "video/quicktime",
            "video/quicktime",
            b"\x00\x00\x00\x14ftypqt  movdata".to_vec(),
        ),
        (
            "mobile.3g2",
            "binary/octet-stream",
            "video/3gpp2",
            b"\x00\x00\x00\x14ftyp3g2a3g2data".to_vec(),
        ),
        (
            "cam.mts",
            "binary/octet-stream",
            "video/mp2t",
            vec![0x47u8; 376],
        ),
        (
            "spec.pdf",
            "application/pdf",
            "application/pdf",
            b"%PDF-1.7\nhello".to_vec(),
        ),
        (
            "README",
            "binary/octet-stream",
            "application/octet-stream",
            b"plain bytes".to_vec(),
        ),
    ] {
        let sha = files::checksum_hex(&payload);
        let p: serde_json::Value = http
            .post(format!("http://{addr}/v1/files/presign"))
            .bearer_auth(&token)
            .json(&json!({
                "workspace_id": fx.workspace,
                "name": fname,
                "mime": mime,
                "size": payload.len() as i64,
                "checksum": sha,
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let fid = p["file_id"].as_str().unwrap().to_string();
        let put_r = http
            .put(format!("http://{addr}/v1/files/{fid}/content"))
            .bearer_auth(&token)
            .header("content-type", expected_mime)
            .body(payload.clone())
            .send()
            .await
            .unwrap();
        assert_eq!(put_r.status(), 200, "fallback upload failed for {fname}");
        attached_ids.push((fid, fname, expected_mime, payload.len() as i64));
    }

    let attachments_json: Vec<serde_json::Value> = attached_ids
        .iter()
        .map(|(fid, name, mime, size)| {
            json!({
                "file_id": fid,
                "name": name,
                "mime": mime,
                "size": size,
            })
        })
        .collect();
    let msg_resp = http
        .post(format!("http://{addr}/v1/channels/{}/messages", fx.channel))
        .bearer_auth(&token)
        .json(&json!({
            "client_msg_id": Uuid::new_v4(),
            "text": "photos, videos, and files",
            "attachments": attachments_json,
        }))
        .send()
        .await
        .unwrap();
    let msg_status = msg_resp.status();
    let msg_body: serde_json::Value = msg_resp.json().await.unwrap();
    assert!(
        msg_status.is_success(),
        "expected 2xx message send, got {msg_status}: {msg_body}"
    );
    assert_eq!(
        msg_body["body"]["attachments"]
            .as_array()
            .or_else(|| msg_body["message"]["body"]["attachments"].as_array())
            .map(Vec::len),
        Some(attached_ids.len()),
        "unexpected message response payload: {msg_body}"
    );

    // Download the >300 KiB fallback-uploaded video back via `/v1/files/{id}` and confirm byte-for-byte integrity.
    let dl_video = http
        .get(format!("http://{addr}/v1/files/{video_id}"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(dl_video.status(), 200);
    assert_eq!(
        dl_video.bytes().await.unwrap().as_ref(),
        large_mp4.as_slice()
    );

    server.abort();
    s3_server.abort();
}

#[tokio::test]
async fn email_otp_security_boundaries_lockout_isolation_replay_and_auth() {
    use tokio::net::TcpListener;

    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let fx = setup(&pool, true).await;
    let email1 = format!("{}@test.local", fx.user1);
    let email2 = format!("{}@test.local", fx.user2);

    // 1. 5 wrong attempts lockout on `verify_otp`, plus cross-user & cross-purpose isolation.
    let mailer = RecordingMailer::default();
    assert!(
        !crate::email_tokens::request_email_verification(
            &pool,
            &mailer,
            "http://127.0.0.1:8091",
            fx.user1,
        )
        .await
        .unwrap()
    );
    let verify_code = extract_six_digit_otp(&mailer.messages.lock().unwrap()[0].2);
    let wrong_verify = if verify_code == "000000" {
        "111111"
    } else {
        "000000"
    };

    // Cross-user: user2 cannot redeem user1's verify OTP.
    assert_eq!(
        crate::email_tokens::verify_email_otp(&pool, fx.user2, &verify_code)
            .await
            .unwrap_err()
            .code(),
        "verification_code_invalid"
    );
    // Cross-purpose: verify_otp cannot be used as reset_otp or password_change OTP.
    assert_eq!(
        crate::email_tokens::reset_password_with_otp(&pool, &email1, &verify_code, "StrongPass#26")
            .await
            .unwrap_err()
            .code(),
        "verification_code_invalid"
    );
    for attempt in 1..=4 {
        let err = crate::email_tokens::verify_email_otp(&pool, fx.user1, wrong_verify)
            .await
            .unwrap_err();
        assert_eq!(
            err.code(),
            "verification_code_invalid",
            "verify_otp attempt {attempt}"
        );
    }
    let fifth_err = crate::email_tokens::verify_email_otp(&pool, fx.user1, wrong_verify)
        .await
        .unwrap_err();
    assert_eq!(fifth_err.code(), "verification_code_expired");
    // Even the real code is now locked out.
    assert_eq!(
        crate::email_tokens::verify_email_otp(&pool, fx.user1, &verify_code)
            .await
            .unwrap_err()
            .code(),
        "verification_code_invalid"
    );

    // 2. Expired verify_otp & email_version change invalidation.
    sqlx::query("DELETE FROM email_tokens WHERE user_id = $1")
        .bind(fx.user1)
        .execute(&pool)
        .await
        .unwrap();
    mailer.messages.lock().unwrap().clear();
    assert!(
        !crate::email_tokens::request_email_verification(
            &pool,
            &mailer,
            "http://127.0.0.1:8091",
            fx.user1,
        )
        .await
        .unwrap()
    );
    let exp_verify_code = extract_six_digit_otp(&mailer.messages.lock().unwrap()[0].2);
    sqlx::query(
        "UPDATE email_tokens SET expires_at = now() - interval '1 minute' WHERE user_id = $1 AND kind = 'verify_otp'",
    )
    .bind(fx.user1)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        crate::email_tokens::verify_email_otp(&pool, fx.user1, &exp_verify_code)
            .await
            .unwrap_err()
            .code(),
        "verification_code_expired"
    );

    sqlx::query("DELETE FROM email_tokens WHERE user_id = $1")
        .bind(fx.user1)
        .execute(&pool)
        .await
        .unwrap();
    mailer.messages.lock().unwrap().clear();
    assert!(
        !crate::email_tokens::request_email_verification(
            &pool,
            &mailer,
            "http://127.0.0.1:8091",
            fx.user1,
        )
        .await
        .unwrap()
    );
    let ver_verify_code = extract_six_digit_otp(&mailer.messages.lock().unwrap()[0].2);
    sqlx::query("UPDATE users SET email_version = email_version + 1 WHERE id = $1")
        .bind(fx.user1)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        crate::email_tokens::verify_email_otp(&pool, fx.user1, &ver_verify_code)
            .await
            .unwrap_err()
            .code(),
        "verification_code_invalid"
    );

    // 3. Verify email via fresh OTP, then test password_change cross-purpose isolation.
    sqlx::query("DELETE FROM email_tokens WHERE user_id = $1")
        .bind(fx.user1)
        .execute(&pool)
        .await
        .unwrap();
    mailer.messages.lock().unwrap().clear();
    assert!(
        !crate::email_tokens::request_email_verification(
            &pool,
            &mailer,
            "http://127.0.0.1:8091",
            fx.user1,
        )
        .await
        .unwrap()
    );
    let ok_verify_code = extract_six_digit_otp(&mailer.messages.lock().unwrap()[0].2);
    crate::email_tokens::verify_email_otp(&pool, fx.user1, &ok_verify_code)
        .await
        .unwrap();

    crate::email_tokens::insert_password_change_otp_for_test(&pool, fx.user1, "654321")
        .await
        .unwrap();
    assert_eq!(
        crate::email_tokens::reset_password_with_otp(&pool, &email1, "654321", "StrongPass#26")
            .await
            .unwrap_err()
            .code(),
        "verification_code_invalid"
    );
    assert_eq!(
        crate::email_tokens::verify_email_otp(&pool, fx.user1, "654321")
            .await
            .unwrap_err()
            .code(),
        "verification_code_invalid"
    );

    // 4. `reset_otp`: 5 wrong attempts lockout, expired rejection, cross-purpose isolation,
    //    email_version invalidation, concurrent replay race, and session + OAuth revocation.
    mailer.messages.lock().unwrap().clear();
    crate::email_tokens::request_password_reset(&pool, &mailer, "http://127.0.0.1:8091", &email1)
        .await
        .unwrap();
    let reset_code1 = extract_six_digit_otp(&mailer.messages.lock().unwrap()[0].2);
    let wrong_reset = if reset_code1 == "000000" {
        "111111"
    } else {
        "000000"
    };
    assert_eq!(
        crate::email_tokens::verify_email_otp(&pool, fx.user1, &reset_code1)
            .await
            .unwrap_err()
            .code(),
        "verification_code_invalid"
    );
    assert_eq!(
        crate::email_tokens::reset_password_with_otp(&pool, &email2, &reset_code1, "StrongPass#26")
            .await
            .unwrap_err()
            .code(),
        "verification_code_invalid"
    );
    for _ in 0..5 {
        let err = crate::email_tokens::reset_password_with_otp(
            &pool,
            &email1,
            wrong_reset,
            "StrongPass#26",
        )
        .await
        .unwrap_err();
        assert_eq!(err.code(), "verification_code_invalid");
    }
    // Real code is locked out after 5 wrong guesses.
    assert_eq!(
        crate::email_tokens::reset_password_with_otp(&pool, &email1, &reset_code1, "StrongPass#26")
            .await
            .unwrap_err()
            .code(),
        "verification_code_invalid"
    );

    // Expired reset_otp rejected.
    sqlx::query("DELETE FROM email_tokens WHERE user_id = $1 AND kind = 'reset_otp'")
        .bind(fx.user1)
        .execute(&pool)
        .await
        .unwrap();
    mailer.messages.lock().unwrap().clear();
    crate::email_tokens::request_password_reset(&pool, &mailer, "http://127.0.0.1:8091", &email1)
        .await
        .unwrap();
    let exp_reset_code = extract_six_digit_otp(&mailer.messages.lock().unwrap()[0].2);
    sqlx::query(
        "UPDATE email_tokens SET expires_at = now() - interval '1 minute' WHERE user_id = $1 AND kind = 'reset_otp'",
    )
    .bind(fx.user1)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        crate::email_tokens::reset_password_with_otp(
            &pool,
            &email1,
            &exp_reset_code,
            "StrongPass#26",
        )
        .await
        .unwrap_err()
        .code(),
        "verification_code_invalid"
    );

    // Concurrent replay race + OAuth & session revocation on `reset_otp`.
    sqlx::query("DELETE FROM email_tokens WHERE user_id = $1 AND kind = 'reset_otp'")
        .bind(fx.user1)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO oauth_identities (provider, provider_user_id, user_id, email)
         VALUES ('google', 'sub-otp-race-1', $1, $2)",
    )
    .bind(fx.user1)
    .bind(&email1)
    .execute(&pool)
    .await
    .unwrap();
    let mut sess_tx = pool.begin().await.unwrap();
    let old_refresh = crate::auth::create_session_in_tx(
        &mut sess_tx,
        "5d9fad840274762a0719b0d6974f16e50580234e0ea064759c4cc34d1ea1ec4f",
        fx.user1,
        0,
        3600,
        30,
        true,
        &crate::auth::SessionMetadata::default(),
    )
    .await
    .unwrap();
    sess_tx.commit().await.unwrap();
    mailer.messages.lock().unwrap().clear();
    crate::email_tokens::request_password_reset(&pool, &mailer, "http://127.0.0.1:8091", &email1)
        .await
        .unwrap();
    let race_code = extract_six_digit_otp(&mailer.messages.lock().unwrap()[0].2);
    let (r1, r2) = tokio::join!(
        crate::email_tokens::reset_password_with_otp(&pool, &email1, &race_code, "RacePassA#2026"),
        crate::email_tokens::reset_password_with_otp(&pool, &email1, &race_code, "RacePassB#2026"),
    );
    let ok_count = usize::from(r1.is_ok()) + usize::from(r2.is_ok());
    assert_eq!(
        ok_count, 1,
        "exactly one concurrent reset_otp replay may succeed: r1={r1:?}, r2={r2:?}"
    );
    let oauth_left: i64 =
        sqlx::query_scalar("SELECT count(*) FROM oauth_identities WHERE user_id = $1")
            .bind(fx.user1)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(oauth_left, 0, "reset_otp must clear oauth_identities");
    let session_revoked: bool =
        sqlx::query_scalar("SELECT revoked_at IS NOT NULL FROM user_sessions WHERE id = $1")
            .bind(old_refresh.session_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        session_revoked,
        "reset_otp must revoke active user sessions"
    );

    // 5. HTTP checks: unauthenticated 6-digit verify_otp -> 401; reset_otp without email -> email_required_for_otp;
    //    no-oracle identical response for missing vs wrong reset_otp.
    let secret = "5d9fad840274762a0719b0d6974f16e50580234e0ea064759c4cc34d1ea1ec4f".to_string();
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let (hub, _) = tokio::sync::broadcast::channel(64);
    let temp = tempfile::tempdir().unwrap();
    let storage: std::sync::Arc<dyn crate::storage::Storage> =
        std::sync::Arc::new(crate::storage::LocalStorage::new(temp.path().to_path_buf()));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret,
        hub,
        storage,
        format!("http://{addr}"),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let app = crate::api::router(state.clone());
    let server = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });
    let http = reqwest::Client::new();

    let unauth_verify = http
        .post(format!("http://{addr}/v1/auth/email/verify"))
        .json(&json!({ "token": "123456" }))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth_verify.status(), 401);

    let missing_email_reset = http
        .post(format!("http://{addr}/v1/auth/password/reset"))
        .json(&json!({ "token": "123456", "password": "StrongPassword#26" }))
        .send()
        .await
        .unwrap();
    assert_eq!(missing_email_reset.status(), 400);
    assert_eq!(
        missing_email_reset
            .json::<serde_json::Value>()
            .await
            .unwrap()["code"],
        "email_required_for_otp"
    );

    // No-oracle check: user2 has no active reset_otp; user1 gets a fresh reset_otp;
    // submitting wrong OTP for both yields identical code & message.
    sqlx::query("DELETE FROM email_tokens WHERE user_id = $1 AND kind = 'reset_otp'")
        .bind(fx.user1)
        .execute(&pool)
        .await
        .unwrap();
    mailer.messages.lock().unwrap().clear();
    crate::email_tokens::request_password_reset(&pool, &mailer, "http://127.0.0.1:8091", &email1)
        .await
        .unwrap();
    let active_code = extract_six_digit_otp(&mailer.messages.lock().unwrap()[0].2);
    let probe_code = if active_code == "999999" {
        "888888"
    } else {
        "999999"
    };
    let resp_no_otp: serde_json::Value = http
        .post(format!("http://{addr}/v1/auth/password/reset"))
        .json(&json!({
            "email": email2,
            "token": probe_code,
            "password": "StrongPassword#26",
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let resp_wrong_otp: serde_json::Value = http
        .post(format!("http://{addr}/v1/auth/password/reset"))
        .json(&json!({
            "email": email1,
            "token": probe_code,
            "password": "StrongPassword#26",
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(resp_no_otp["code"], resp_wrong_otp["code"]);
    assert!(!resp_no_otp["message"].is_null());
    assert_eq!(resp_no_otp["message"], resp_wrong_otp["message"]);

    server.abort();
}

#[tokio::test]
async fn integrations_p0_action_card_security_signature_strip_guest_block_and_toctou_race() {
    use axum::{
        Router,
        body::Bytes,
        extract::State,
        http::{HeaderMap, StatusCode},
        routing::post,
    };
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio::sync::Mutex;

    type CapturedCallback = (String, String, Vec<u8>);

    // Mock external callback server recording hit count + received X-OarChat-Signature / Timestamp / Body
    #[derive(Clone, Default)]
    struct MockCb {
        hits: Arc<AtomicUsize>,
        captured: Arc<Mutex<Vec<CapturedCallback>>>,
    }
    let mock = MockCb::default();
    let cb_app = Router::new()
        .route(
            "/approve",
            post(
                |State(m): State<MockCb>, headers: HeaderMap, body: Bytes| async move {
                    m.hits.fetch_add(1, Ordering::SeqCst);
                    let sig = headers
                        .get("x-oarchat-signature")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    let ts = headers
                        .get("x-oarchat-timestamp")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    m.captured.lock().await.push((sig, ts, body.to_vec()));
                    tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                    (
                        StatusCode::OK,
                        axum::Json(json!({ "resolved_label": "Approved by CI" })),
                    )
                },
            ),
        )
        .with_state(mock.clone());
    let cb_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cb_addr = cb_listener.local_addr().unwrap();
    let cb_server = tokio::spawn(async move {
        let _ = axum::serve(cb_listener, cb_app).await;
    });

    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let fx = setup(&pool, true).await;

    // Add a guest user into the same channel
    let guest_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, email, display_name, password_hash, email_verified)
         VALUES ($1, $2, 'External Guest', 'hash', true)",
    )
    .bind(guest_id)
    .bind(format!("guest-{guest_id}@ext.test"))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'guest')")
        .bind(fx.workspace)
        .bind(guest_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2)")
        .bind(fx.channel)
        .bind(guest_id)
        .execute(&pool)
        .await
        .unwrap();

    let secret = "action-card-p0-secret-key-at-least-32-chars!!".to_string();
    let (hub, _) = tokio::sync::broadcast::channel(64);
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let temp = tempfile::tempdir().unwrap();
    let storage: std::sync::Arc<dyn crate::storage::Storage> =
        std::sync::Arc::new(crate::storage::LocalStorage::new(temp.path().to_path_buf()));
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret.clone(),
        hub,
        storage,
        "http://127.0.0.1:8091".to_string(),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let app = crate::api::router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    let tok1 = crate::auth::issue_token(&secret, fx.user1, 0).unwrap();
    let tok2 = crate::auth::issue_token(&secret, fx.user2, 0).unwrap();
    let tok_guest = crate::auth::issue_token(&secret, guest_id, 0).unwrap();
    let http = reqwest::Client::new();
    let cb_url = format!("http://{cb_addr}/approve");

    // 1. Regular human user CANNOT inject `card.callback_url`
    let user_card_resp = http
        .post(format!("http://{addr}/v1/channels/{}/messages", fx.channel))
        .bearer_auth(&tok1)
        .json(&json!({
            "text": "forged approval",
            "card": {
                "template": "action_card",
                "title": "Forged",
                "callback_url": cb_url,
                "actions": [{ "id": "ok", "label": "Approve", "style": "primary" }]
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(user_card_resp.status(), 403);
    assert_eq!(
        user_card_resp.json::<serde_json::Value>().await.unwrap()["code"],
        "card_callback_url_forbidden"
    );

    // 2a. Bot with ONLY `messages:write` MUST be rejected (403 bot_scope_required) when posting an action_card!
    let limited_bot: serde_json::Value = http
        .post(format!("http://{addr}/v1/workspaces/{}/bots", fx.workspace))
        .bearer_auth(&tok1)
        .json(&json!({
            "name": "Text Only Bot",
            "channel_ids": [fx.channel],
            "scopes": ["messages:write"]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let limited_tok = limited_bot["token"].as_str().unwrap().to_string();
    let denied_action_card = http
        .post(format!("http://{addr}/v1/bot/messages"))
        .bearer_auth(&limited_tok)
        .json(&json!({
            "channel_id": fx.channel,
            "text": "Unauthorized action card",
            "card": {
                "template": "action_card",
                "title": "Blocked",
                "callback_url": cb_url,
                "actions": [{ "id": "ok", "label": "OK", "style": "primary" }]
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(denied_action_card.status(), 403);
    assert_eq!(
        denied_action_card
            .json::<serde_json::Value>()
            .await
            .unwrap()["code"],
        "bot_scope_required"
    );

    // 2b. Create Bot scoped to fx.channel with `cards:action` and post a legitimate action_card
    let bot_created: serde_json::Value = http
        .post(format!("http://{addr}/v1/workspaces/{}/bots", fx.workspace))
        .bearer_auth(&tok1)
        .json(&json!({
            "name": "Deploy Bot",
            "channel_ids": [fx.channel],
            "scopes": ["messages:write", "cards:action"]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let bot_tok = bot_created["token"].as_str().unwrap().to_string();
    let bot_signing_secret = bot_created["signing_secret"]
        .as_str()
        .expect("newly created Bot must return one-time signing_secret")
        .to_string();
    assert!(bot_signing_secret.starts_with("oar_whsec_"));

    let posted = http
        .post(format!("http://{addr}/v1/bot/messages"))
        .bearer_auth(&bot_tok)
        .json(&json!({
            "channel_id": fx.channel,
            "text": "Approve prod deploy?",
            "card": {
                "template": "action_card",
                "title": "Deploy v2.0",
                "callback_url": cb_url,
                "actions": [
                    { "id": "approve", "label": "Approve", "style": "primary" },
                    { "id": "reject", "label": "Reject", "style": "secondary" }
                ]
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(posted.status(), 201);
    let posted_json: serde_json::Value = posted.json().await.unwrap();
    assert!(
        posted_json["message"]["body"]["card"]["callback_url"].is_null(),
        "callback_url must be stripped from Bot POST response"
    );
    let msg_id = Uuid::parse_str(posted_json["message"]["id"].as_str().unwrap()).unwrap();

    // 3. `callback_url` must NEVER leak to channel members or guests via GET messages
    let fetched: serde_json::Value = http
        .get(format!("http://{addr}/v1/channels/{}/messages", fx.channel))
        .bearer_auth(&tok_guest)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let msg_item = fetched["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == msg_id.to_string())
        .unwrap();
    assert!(
        msg_item["body"]["card"]["callback_url"].is_null(),
        "callback_url must NEVER leak to clients"
    );

    // 4. External guest CANNOT invoke card-action
    let guest_click = http
        .post(format!("http://{addr}/v1/messages/{msg_id}/card-action"))
        .bearer_auth(&tok_guest)
        .json(&json!({ "action_id": "approve" }))
        .send()
        .await
        .unwrap();
    assert_eq!(guest_click.status(), 403);
    assert_eq!(
        guest_click.json::<serde_json::Value>().await.unwrap()["code"],
        "guest_card_action_forbidden"
    );
    assert_eq!(mock.hits.load(Ordering::SeqCst), 0);

    // 5. Concurrent TOCTOU double-approval race: 2 members click simultaneously -> ONLY 1 succeeds & ONLY 1 callback fires!
    let (r1, r2) = tokio::join!(
        http.post(format!("http://{addr}/v1/messages/{msg_id}/card-action"))
            .bearer_auth(&tok1)
            .json(&json!({ "action_id": "approve" }))
            .send(),
        http.post(format!("http://{addr}/v1/messages/{msg_id}/card-action"))
            .bearer_auth(&tok2)
            .json(&json!({ "action_id": "approve" }))
            .send(),
    );
    let s1 = r1.unwrap().status().as_u16();
    let s2 = r2.unwrap().status().as_u16();
    assert!(
        (s1 == 200 && s2 == 409) || (s1 == 409 && s2 == 200),
        "expected exactly one 200 and one 409 under concurrent clicks, got ({s1}, {s2})"
    );
    assert_eq!(
        mock.hits.load(Ordering::SeqCst),
        1,
        "external callback must fire EXACTLY once under concurrent double-approval race"
    );

    // 6. Verify HMAC signature uses the Bot's verifiable `signing_secret` (`oar_whsec_...`)
    let captured = mock.captured.lock().await;
    assert_eq!(captured.len(), 1);
    let (ref sig, ref ts_str, ref raw_body) = captured[0];
    let ts: i64 = ts_str.parse().unwrap();
    let expected_sig =
        crate::slash_commands::sign_oarchat_webhook(&bot_signing_secret, ts, raw_body);
    assert_eq!(sig, &expected_sig);

    // 7. Verify Bot custom `avatar_file_id` validation, message stamping, reference protection,
    //    and tri-state PATCH preserve vs explicit null clear.
    let bot_id = Uuid::parse_str(bot_created["bot"]["id"].as_str().unwrap()).unwrap();
    let invalid_av = http
        .patch(format!(
            "http://{addr}/v1/workspaces/{}/bots/{bot_id}",
            fx.workspace
        ))
        .bearer_auth(&tok1)
        .json(&json!({ "avatar_file_id": Uuid::new_v4() }))
        .send()
        .await
        .unwrap();
    assert_eq!(invalid_av.status(), 400);

    let av_file_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO files
         (id, workspace_id, uploader_id, object_key, name, mime, size, checksum, purpose, uploaded_at)
         VALUES ($1, $2, $3, $4, 'bot-avatar.png', 'image/png', 1024, 'botavsha', 'avatar', now())",
    )
    .bind(av_file_id)
    .bind(fx.workspace)
    .bind(fx.user1)
    .bind(format!("test/bot-avatar-{av_file_id}.png"))
    .execute(&pool)
    .await
    .unwrap();

    let patched_av: serde_json::Value = http
        .patch(format!(
            "http://{addr}/v1/workspaces/{}/bots/{bot_id}",
            fx.workspace
        ))
        .bearer_auth(&tok1)
        .json(&json!({ "avatar_file_id": av_file_id, "icon_emoji": "" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        patched_av["avatar_file_id"].as_str(),
        Some(av_file_id.to_string().as_str())
    );
    assert!(patched_av["icon_emoji"].is_null());

    // Omitting `avatar_file_id` in PATCH preserves it
    let preserved_av: serde_json::Value = http
        .patch(format!(
            "http://{addr}/v1/workspaces/{}/bots/{bot_id}",
            fx.workspace
        ))
        .bearer_auth(&tok1)
        .json(&json!({ "description": "Updated desc" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        preserved_av["avatar_file_id"].as_str(),
        Some(av_file_id.to_string().as_str())
    );

    // Messages posted by this Bot carry `body.avatar_file_id`
    let av_msg: serde_json::Value = http
        .post(format!("http://{addr}/v1/bot/messages"))
        .bearer_auth(&bot_tok)
        .json(&json!({
            "channel_id": fx.channel,
            "text": "Bot with custom avatar"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        av_msg["message"]["body"]["avatar_file_id"].as_str(),
        Some(av_file_id.to_string().as_str())
    );

    // 7a. H2 security regression: cannot bind another user's private image, non-avatar attachment,
    //     or SVG file as a Bot avatar (prevents widening file visibility across the workspace).
    let user2_private_img = Uuid::new_v4();
    let user1_attachment_img = Uuid::new_v4();
    let user1_svg_av = Uuid::new_v4();
    for (fid, uploader, mime, purpose) in [
        (user2_private_img, fx.user2, "image/png", "avatar"),
        (user1_attachment_img, fx.user1, "image/png", "attachment"),
        (user1_svg_av, fx.user1, "image/svg+xml", "avatar"),
    ] {
        sqlx::query(
            "INSERT INTO files
             (id, workspace_id, uploader_id, object_key, name, mime, size, checksum, purpose, uploaded_at)
             VALUES ($1, $2, $3, $4, 'img.png', $5, 1024, 'sha', $6, now())",
        )
        .bind(fid)
        .bind(fx.workspace)
        .bind(uploader)
        .bind(format!("test/h2-{fid}"))
        .bind(mime)
        .bind(purpose)
        .execute(&pool)
        .await
        .unwrap();
    }
    let stolen_av = http
        .patch(format!(
            "http://{addr}/v1/workspaces/{}/bots/{bot_id}",
            fx.workspace
        ))
        .bearer_auth(&tok1)
        .json(&json!({ "avatar_file_id": user2_private_img }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        stolen_av.status(),
        403,
        "cannot bind another user's file as bot avatar"
    );

    let att_av = http
        .patch(format!(
            "http://{addr}/v1/workspaces/{}/bots/{bot_id}",
            fx.workspace
        ))
        .bearer_auth(&tok1)
        .json(&json!({ "avatar_file_id": user1_attachment_img }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        att_av.status(),
        400,
        "cannot promote regular attachment to bot avatar"
    );

    let svg_av = http
        .patch(format!(
            "http://{addr}/v1/workspaces/{}/bots/{bot_id}",
            fx.workspace
        ))
        .bearer_auth(&tok1)
        .json(&json!({ "avatar_file_id": user1_svg_av }))
        .send()
        .await
        .unwrap();
    assert_eq!(svg_av.status(), 400, "cannot bind SVG as bot avatar");

    // Promote user2 to admin and verify user2 can edit the bot while preserving user1's existing avatar
    sqlx::query("UPDATE memberships SET role = 'admin' WHERE workspace_id = $1 AND user_id = $2")
        .bind(fx.workspace)
        .bind(fx.user2)
        .execute(&pool)
        .await
        .unwrap();
    let admin2_preserve = http
        .patch(format!(
            "http://{addr}/v1/workspaces/{}/bots/{bot_id}",
            fx.workspace
        ))
        .bearer_auth(&tok2)
        .json(&json!({ "description": "Edited by second admin", "avatar_file_id": av_file_id }))
        .send()
        .await
        .unwrap();
    assert_eq!(admin2_preserve.status(), 200);
    let admin2_json: serde_json::Value = admin2_preserve.json().await.unwrap();
    assert_eq!(
        admin2_json["avatar_file_id"].as_str(),
        Some(av_file_id.to_string().as_str())
    );

    // Explicit `avatar_file_id: null` clears it cleanly
    let cleared_av: serde_json::Value = http
        .patch(format!(
            "http://{addr}/v1/workspaces/{}/bots/{bot_id}",
            fx.workspace
        ))
        .bearer_auth(&tok1)
        .json(&json!({ "avatar_file_id": null }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(cleared_av["avatar_file_id"].is_null());

    server.abort();
    cb_server.abort();
}

#[tokio::test]
async fn integrations_p0_internal_only_guest_isolation_across_reads_pinned_saved_later_search_push_and_bots()
 {
    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let fx = setup(&pool, true).await;

    let guest_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, email, display_name, password_hash, email_verified)
         VALUES ($1, $2, 'Guest Reader', 'hash', true)",
    )
    .bind(guest_id)
    .bind(format!("guest-iso-{guest_id}@ext.test"))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'guest')")
        .bind(fx.workspace)
        .bind(guest_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2)")
        .bind(fx.channel)
        .bind(guest_id)
        .execute(&pool)
        .await
        .unwrap();

    // Create 1 public root, 1 internal-only top-level note, 1 internal-only reply under public root,
    // and 1 Bot internal-only note.
    let (pub_root, _) = crate::messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "Public welcome message" }),
        None,
    )
    .await
    .unwrap();

    let internal_top = crate::messages::create_message_detailed(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "SECRET_INTERNAL_TOP_NOTE", "internal_only": true }),
        None,
    )
    .await
    .unwrap();
    assert!(internal_top.suppressed_user_ids.contains(&guest_id));

    let internal_reply = crate::messages::create_message_detailed(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "SECRET_INTERNAL_THREAD_REPLY", "internal_only": true }),
        Some(pub_root.id),
    )
    .await
    .unwrap();
    assert!(internal_reply.suppressed_user_ids.contains(&guest_id));

    let bot_internal = crate::messages::create_integration_message_detailed(
        &pool,
        fx.channel,
        fx.user1,
        None,
        Uuid::new_v4(),
        json!({
            "text": "SECRET_BOT_INTERNAL_NOTE",
            "sender_name": "OpsBot",
            "internal_only": true
        }),
        true,
    )
    .await
    .unwrap();
    assert!(
        bot_internal.suppressed_user_ids.contains(&guest_id),
        "Bot internal_only message MUST suppress guest on realtime WS"
    );

    // Pin the internal note as internal member
    crate::messages::pin_message(&pool, internal_top.message.id, fx.user1)
        .await
        .unwrap();
    // Even if DB rows somehow exist in saved_messages / later_items for guest (e.g., role demoted to guest),
    // list_saved_in_workspace and list_later_in_workspace MUST still filter them out.
    sqlx::query("INSERT INTO saved_messages (user_id, message_id) VALUES ($1, $2)")
        .bind(guest_id)
        .bind(internal_top.message.id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO later_items (user_id, message_id) VALUES ($1, $2)")
        .bind(guest_id)
        .bind(internal_top.message.id)
        .execute(&pool)
        .await
        .unwrap();

    // Guest checks:
    let guest_page = crate::messages::list_messages(&pool, fx.channel, guest_id, None, None, 50)
        .await
        .unwrap();
    assert_eq!(guest_page.messages.len(), 1);
    assert_eq!(guest_page.messages[0].id, pub_root.id);
    assert_eq!(
        guest_page.messages[0].reply_count, 0,
        "guest reply_count must NOT count internal_only replies"
    );

    let member_page = crate::messages::list_messages(&pool, fx.channel, fx.user1, None, None, 50)
        .await
        .unwrap();
    let member_root = member_page
        .messages
        .iter()
        .find(|m| m.id == pub_root.id)
        .unwrap();
    assert_eq!(member_root.reply_count, 1);

    let guest_replies = crate::messages::list_thread_replies(&pool, pub_root.id, guest_id)
        .await
        .unwrap();
    assert!(guest_replies.is_empty());

    let guest_pinned = crate::messages::list_pinned(&pool, fx.channel, guest_id)
        .await
        .unwrap();
    assert!(
        guest_pinned.is_empty(),
        "pinned internal_only note must NEVER be visible to guest"
    );

    let guest_saved = crate::messages::list_saved_in_workspace(&pool, guest_id, Some(fx.workspace))
        .await
        .unwrap();
    assert!(guest_saved.is_empty());

    let guest_later = crate::messages::list_later_in_workspace(&pool, guest_id, Some(fx.workspace))
        .await
        .unwrap();
    assert!(guest_later.is_empty());

    assert!(
        crate::messages::fetch_message(&pool, internal_top.message.id, guest_id)
            .await
            .is_err()
    );

    let guest_search = crate::messages::search_messages_filtered(
        &pool,
        guest_id,
        Some(fx.workspace),
        Some(fx.channel),
        None,
        "SECRET_INTERNAL",
        20,
        0,
    )
    .await
    .unwrap();
    assert_eq!(guest_search.total, 0);
    assert!(guest_search.messages.is_empty());

    // Push badge count for guest must only count the 1 public message, NOT the 3 internal notes
    let badges = crate::push::compute_actionable_badge_counts(&pool, &[guest_id])
        .await
        .unwrap();
    assert_eq!(
        badges.get(&guest_id).copied().unwrap_or(0),
        1,
        "push badge count must exclude all internal_only notes for guests"
    );
}

#[tokio::test]
async fn integrations_p1_bot_attachments_creator_deactivation_email_reply_and_offline_remind() {
    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let fx = setup(&pool, true).await;

    let guest_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, email, display_name, password_hash, email_verified)
         VALUES ($1, $2, 'External Client', 'hash', true)",
    )
    .bind(guest_id)
    .bind(format!("guest-mail-{guest_id}@ext.test"))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'guest')")
        .bind(fx.workspace)
        .bind(guest_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2)")
        .bind(fx.channel)
        .bind(guest_id)
        .execute(&pool)
        .await
        .unwrap();

    let secret = "integrations-p1-secret-key-32-chars-minimum!".to_string();
    let (hub, _) = tokio::sync::broadcast::channel(64);
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let temp = tempfile::tempdir().unwrap();
    let storage: std::sync::Arc<dyn crate::storage::Storage> =
        std::sync::Arc::new(crate::storage::LocalStorage::new(temp.path().to_path_buf()));
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret.clone(),
        hub,
        storage,
        "http://127.0.0.1:8091".to_string(),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let app = crate::api::router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    let tok1 = crate::auth::issue_token(&secret, fx.user1, 0).unwrap();
    let tok_guest = crate::auth::issue_token(&secret, guest_id, 0).unwrap();
    let http = reqwest::Client::new();

    // 1. Create Bot with 0 channels -> denied; PATCH to allow fx.channel -> upload file via SpoolBudget & attach file_id!
    let created_bot: serde_json::Value = http
        .post(format!("http://{addr}/v1/workspaces/{}/bots", fx.workspace))
        .bearer_auth(&tok1)
        .json(&json!({
            "name": "CI Reporter",
            "channel_ids": [],
            "scopes": ["messages:write", "files:write"]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let bot_id = created_bot["bot"]["id"].as_str().unwrap().to_string();
    let bot_tok = created_bot["token"].as_str().unwrap().to_string();
    assert_eq!(
        http.post(format!("http://{addr}/v1/bot/messages"))
            .bearer_auth(&bot_tok)
            .json(&json!({ "channel_id": fx.channel, "text": "blocked" }))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );

    assert_eq!(
        http.patch(format!(
            "http://{addr}/v1/workspaces/{}/bots/{bot_id}",
            fx.workspace
        ))
        .bearer_auth(&tok1)
        .json(&json!({ "channel_ids": [fx.channel] }))
        .send()
        .await
        .unwrap()
        .status(),
        200
    );

    // Multipart Bot file upload (exercises SpoolBudget + zero-copy range parser)
    let mp_body = format!(
        "--oarbound\r\n\
         Content-Disposition: form-data; name=\"channel_id\"\r\n\r\n\
         {}\r\n\
         --oarbound\r\n\
         Content-Disposition: form-data; name=\"text\"\r\n\r\n\
         Build log attached\r\n\
         --oarbound\r\n\
         Content-Disposition: form-data; name=\"file\"; filename=\"build.txt\"\r\n\
         Content-Type: text/plain\r\n\r\n\
         ALL TESTS PASSED\r\n\
         --oarbound--\r\n",
        fx.channel
    );
    let mp_resp = http
        .post(format!("http://{addr}/v1/bot/files"))
        .bearer_auth(&bot_tok)
        .header("content-type", "multipart/form-data; boundary=oarbound")
        .body(mp_body)
        .send()
        .await
        .unwrap();
    assert_eq!(mp_resp.status(), 201);
    let mp_json: serde_json::Value = mp_resp.json().await.unwrap();
    let uploaded_fid = mp_json["message"]["body"]["attachments"][0]["file_id"]
        .as_str()
        .unwrap()
        .to_string();

    // Reuse `attachment_file_ids` on `POST /v1/bot/messages` (P1 #5)
    let att_msg = http
        .post(format!("http://{addr}/v1/bot/messages"))
        .bearer_auth(&bot_tok)
        .json(&json!({
            "channel_id": fx.channel,
            "text": "Re-sharing artifact",
            "attachment_file_ids": [uploaded_fid]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(att_msg.status(), 201);
    let att_json: serde_json::Value = att_msg.json().await.unwrap();
    assert_eq!(
        att_json["message"]["body"]["attachments"]
            .as_array()
            .map(Vec::len),
        Some(1)
    );

    // 2. Email-to-Channel + reply-by-email guest block (P0 #3)
    let inbox: serde_json::Value = http
        .put(format!(
            "http://{addr}/v1/channels/{}/email-inbox",
            fx.channel
        ))
        .bearer_auth(&tok1)
        .json(&json!({ "enabled": true, "allow_outbound_reply": true }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let inbox_addr = inbox["address"].as_str().unwrap().to_string();
    let inbound_resp = http
        .post(format!("http://{addr}/v1/inbound/email/postmark"))
        .json(&json!({
            "From": "Buyer <buyer@acme.com>",
            "OriginalRecipient": inbox_addr,
            "Subject": "Quote Approval",
            "TextBody": "Please confirm quote #404",
            "MessageID": "<quote-404@acme.com>"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(inbound_resp.status(), 200);
    let email_msg_id = inbound_resp.json::<serde_json::Value>().await.unwrap()["message_id"]
        .as_str()
        .unwrap()
        .to_string();

    // Guest CANNOT send outbound channel email reply
    let guest_reply = http
        .post(format!(
            "http://{addr}/v1/channels/{}/email-reply",
            fx.channel
        ))
        .bearer_auth(&tok_guest)
        .json(&json!({
            "parent_message_id": email_msg_id,
            "text": "Spoofed reply from guest"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(guest_reply.status(), 403);
    assert_eq!(
        guest_reply.json::<serde_json::Value>().await.unwrap()["code"],
        "guest_email_reply_forbidden"
    );

    // Internal member CAN send email reply and enqueues mail_outbox
    let member_reply = http
        .post(format!(
            "http://{addr}/v1/channels/{}/email-reply",
            fx.channel
        ))
        .bearer_auth(&tok1)
        .json(&json!({
            "parent_message_id": email_msg_id,
            "text": "Confirmed, shipping tomorrow."
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(member_reply.status(), 201);
    let outbox_cnt: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM mail_outbox WHERE kind = 'channel_email_reply' AND email = 'buyer@acme.com'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(outbox_cnt, 1);

    // 3. Offline personal `/remind` persists strictly for target user + inactive author cancels cleanly (P1 #8)
    let remind_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO scheduled_messages
         (id, workspace_id, channel_id, author_id, target_ephemeral_user_id, text, recurrence, timezone, next_run_at, status)
         VALUES ($1, $2, $3, $4, $4, 'PRIVATE_OFFLINE_REMINDER', 'none', 'America/New_York', now() - interval '10 seconds', 'pending')",
    )
    .bind(remind_id)
    .bind(fx.workspace)
    .bind(fx.channel)
    .bind(fx.user1)
    .execute(&pool)
    .await
    .unwrap();
    let processed = crate::schedules::process_due_scheduled_messages_batch(&state, 10)
        .await
        .unwrap();
    assert_eq!(processed, 1);

    let u1_msgs = crate::messages::list_messages(&pool, fx.channel, fx.user1, None, None, 50)
        .await
        .unwrap();
    assert!(
        u1_msgs
            .messages
            .iter()
            .any(|m| m.body["text"] == "PRIVATE_OFFLINE_REMINDER"),
        "target user must see persisted offline reminder"
    );
    let u2_msgs = crate::messages::list_messages(&pool, fx.channel, fx.user2, None, None, 50)
        .await
        .unwrap();
    assert!(
        !u2_msgs
            .messages
            .iter()
            .any(|m| m.body["text"] == "PRIVATE_OFFLINE_REMINDER"),
        "other members must NEVER see another user's personal reminder"
    );

    // 4. Bot MUST continue operating even if the admin who originally created it is later deactivated! (P1 #9)
    // Ensure user2 is an active owner/admin so workspace still has an active uploader fallback.
    sqlx::query("UPDATE memberships SET role = 'owner' WHERE workspace_id = $1 AND user_id = $2")
        .bind(fx.workspace)
        .bind(fx.user2)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE users SET deactivated_at = now() WHERE id = $1")
        .bind(fx.user1)
        .execute(&pool)
        .await
        .unwrap();
    let after_deact = http
        .post(format!("http://{addr}/v1/bot/messages"))
        .bearer_auth(&bot_tok)
        .json(&json!({ "channel_id": fx.channel, "text": "Bot still alive after creator offboarded" }))
        .send()
        .await
        .unwrap();
    assert_eq!(after_deact.status(), 201);

    server.abort();
}

#[tokio::test]
async fn integrations_ocr_security_regressions_channel_metrics_ephemeral_bot_files_and_reply_inheritance()
 {
    let test_db = crate::test_db::TestDb::new().await;
    let pool = test_db.pool.clone();
    let fx = setup(&pool, true).await;

    // Add an external guest in fx.channel, plus a separate private channel (only user1)
    let guest_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, email, display_name, password_hash, email_verified)
         VALUES ($1, $2, 'Guest Metrics', 'hash', true)",
    )
    .bind(guest_id)
    .bind(format!("guest-ocr-{guest_id}@ext.test"))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'guest')")
        .bind(fx.workspace)
        .bind(guest_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2)")
        .bind(fx.channel)
        .bind(guest_id)
        .execute(&pool)
        .await
        .unwrap();

    // Create a private channel with ONLY user1 (user2 & guest are NOT members)
    let priv_ch =
        crate::db::create_channel(&pool, fx.workspace, fx.user1, "exec-private", "", "private")
            .await
            .unwrap();

    // #4: Post a public msg, an internal_only `/note` (and pin it), and a personal `/remind` for user1
    let (pub_msg, _) = crate::messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "PUBLIC_VISIBLE_MSG" }),
        None,
    )
    .await
    .unwrap();
    let (note_msg, _) = crate::messages::create_message(
        &pool,
        fx.channel,
        fx.user1,
        Uuid::new_v4(),
        json!({ "text": "SECRET_INTERNAL_NOTE_42", "internal_only": true }),
        None,
    )
    .await
    .unwrap();
    crate::messages::pin_message(&pool, note_msg.id, fx.user1)
        .await
        .unwrap();
    let remind_outcome = crate::messages::create_integration_message_detailed(
        &pool,
        fx.channel,
        fx.user1,
        None,
        Uuid::new_v4(),
        json!({
            "text": "USER1_PRIVATE_REMINDER_99",
            "sender_name": "Reminder",
            "only_visible_to_user_id": fx.user1.to_string()
        }),
        true,
    )
    .await
    .unwrap();

    // Guest channel listing must NOT leak internal_only note OR user1's reminder in preview/unread/pinned
    let guest_chs =
        crate::db::channels_for_user_with_default(&pool, fx.workspace, guest_id, "general")
            .await
            .unwrap();
    let gch = guest_chs.iter().find(|c| c.id == fx.channel).unwrap();
    assert_eq!(
        gch.pinned_count, 0,
        "guest must not see pinned internal_only count"
    );
    assert_eq!(
        gch.unread_count, 1,
        "guest unread_count must count only public msg"
    );
    assert_eq!(
        gch.last_message_preview.as_ref().map(|p| p.text.as_str()),
        Some("PUBLIC_VISIBLE_MSG"),
        "guest preview must not leak internal_only or personal reminder"
    );

    // user2 channel listing must see internal_only note, NOT user1's personal reminder
    let u2_chs =
        crate::db::channels_for_user_with_default(&pool, fx.workspace, fx.user2, "general")
            .await
            .unwrap();
    let u2ch = u2_chs.iter().find(|c| c.id == fx.channel).unwrap();
    assert_eq!(u2ch.pinned_count, 1);
    assert_eq!(
        u2ch.unread_count, 2,
        "user2 must not count user1's personal reminder"
    );
    assert_eq!(
        u2ch.last_message_preview.as_ref().map(|p| p.text.as_str()),
        Some("SECRET_INTERNAL_NOTE_42"),
        "user2 preview must not leak user1's personal reminder"
    );

    // #8: Quoting `internal_only` in a public message or by a guest is rejected;
    // quoting another user's `only_visible_to_user_id` is rejected;
    // replying under an `internal_only` root automatically inherits `internal_only: true`!
    let pub_quote_err = crate::messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "leaking quote", "reply_to_message_id": note_msg.id }),
        None,
    )
    .await;
    assert!(
        pub_quote_err.is_err(),
        "public message must not quote internal_only note"
    );

    let guest_quote_err = crate::messages::create_message(
        &pool,
        fx.channel,
        guest_id,
        Uuid::new_v4(),
        json!({ "text": "guest quote", "reply_to_message_id": note_msg.id }),
        None,
    )
    .await;
    assert!(
        guest_quote_err.is_err(),
        "guest must not quote internal_only note"
    );

    let rem_quote_err = crate::messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "stealing reminder", "reply_to_message_id": remind_outcome.message.id }),
        None,
    )
    .await;
    assert!(
        rem_quote_err.is_err(),
        "non-owner must not quote personal reminder"
    );

    let (inherited_reply, _) = crate::messages::create_message(
        &pool,
        fx.channel,
        fx.user2,
        Uuid::new_v4(),
        json!({ "text": "reply under internal root" }),
        Some(note_msg.id),
    )
    .await
    .unwrap();
    assert_eq!(
        inherited_reply
            .body
            .get("internal_only")
            .and_then(|v| v.as_bool()),
        Some(true),
        "reply under internal_only root must automatically inherit internal_only: true"
    );
    assert!(
        crate::messages::fetch_message(&pool, inherited_reply.id, guest_id)
            .await
            .is_err(),
        "guest must not fetch reply under internal_only root"
    );

    // #5 & #6: Bot ephemeral target channel-membership check + Bot private-channel attachment block
    let secret = "test-ocr-sec-secret-min-32-bytes-0001".to_string();
    let (hub, _) = tokio::sync::broadcast::channel(64);
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let temp = tempfile::tempdir().unwrap();
    let storage: std::sync::Arc<dyn crate::storage::Storage> =
        std::sync::Arc::new(crate::storage::LocalStorage::new(temp.path().to_path_buf()));
    let state = crate::state::AppState::with_optional_redis(
        pool.clone(),
        None,
        secret.clone(),
        hub,
        storage,
        "http://127.0.0.1:8093".to_string(),
        false,
        crate::oauth::OAuthConfig::default(),
        shutdown_rx,
    );
    let app = crate::api::router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    let tok1 = crate::auth::issue_token(&secret, fx.user1, 0).unwrap();
    let http = reqwest::Client::new();
    let bot_created: serde_json::Value = http
        .post(format!("http://{addr}/v1/workspaces/{}/bots", fx.workspace))
        .bearer_auth(&tok1)
        .json(&json!({
            "name": "Scoped Bot",
            "channel_ids": [fx.channel],
            "scopes": ["messages:write", "ephemeral:write", "files:write"]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let bot_tok = bot_created["token"].as_str().unwrap().to_string();

    // Non-member user (not in fx.channel) must be rejected for bot ephemeral message (#5)
    let outsider_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, email, display_name, password_hash, email_verified)
         VALUES ($1, $2, 'Outsider', 'hash', true)",
    )
    .bind(outsider_id)
    .bind(format!("outsider-{outsider_id}@ext.test"))
    .execute(&pool)
    .await
    .unwrap();
    let eph_non_member = http
        .post(format!("http://{addr}/v1/bot/messages"))
        .bearer_auth(&bot_tok)
        .json(&json!({
            "channel_id": fx.channel,
            "ephemeral_user_id": outsider_id,
            "text": "Cross-tenant spoof"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(eph_non_member.status(), 403);

    // Private channel file NOT uploaded by the bot and NOT in bot.channel_ids must be rejected (#6)
    let secret_file_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO files (id, workspace_id, uploader_id, object_key, name, mime, size, checksum, uploaded_at, purpose)
         VALUES ($1, $2, $3, $4, 'board-deck.pdf', 'application/pdf', 128, 'deadbeef', now(), 'attachment')",
    )
    .bind(secret_file_id)
    .bind(fx.workspace)
    .bind(fx.user1)
    .bind(format!("obj/{secret_file_id}"))
    .execute(&pool)
    .await
    .unwrap();
    let _ = crate::messages::create_message(
        &pool,
        priv_ch.id,
        fx.user1,
        Uuid::new_v4(),
        json!({
            "text": "Confidential board deck",
            "attachments": [{ "file_id": secret_file_id, "name": "board-deck.pdf", "mime": "application/pdf", "size": 128 }]
        }),
        None,
    )
    .await
    .unwrap();

    let hijack_resp = http
        .post(format!("http://{addr}/v1/bot/messages"))
        .bearer_auth(&bot_tok)
        .json(&json!({
            "channel_id": fx.channel,
            "text": "Exfiltrate private file",
            "attachment_file_ids": [secret_file_id]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        hijack_resp.status(),
        400,
        "channel-scoped bot must NOT attach files from private channels outside its scope"
    );

    // Ensure valid public root message is still usable
    let _ = pub_msg.id;
    server.abort();
}
