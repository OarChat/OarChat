//! End-to-end PostgreSQL integration tests for OarChat End-to-End Encrypted
//! Notebook (`0075_notebook_e2ee.sql`, `0076_notebook_folders.sql`, `0077_notebook_hardening.sql`, REST API, zero-knowledge isolation,
//! encrypted blob SHA-256 verification, ID-only chat card, and storage GC outbox).

use arc_swap::ArcSwap;
use async_trait::async_trait;
use axum::http::StatusCode;
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use oarchat_protocol::notebook::{
    CreateNotebookBlobRequest, CreateNotebookFolderRequest, CreateNotebookNoteRequest,
    NotebookBlobDto, NotebookCardDto, NotebookChannelMemberKeysResponse, NotebookFolderDto,
    NotebookFoldersListResponse, NotebookListResponse, NotebookNoteDto, NotebookNoteEnvelopeDto,
    NotebookVaultDto, NotebookVaultResponse, ResetNotebookVaultRequest,
    RotateNotebookPasswordRequest, SetNotebookNoteFolderRequest, SetupNotebookVaultRequest,
    ShareNotebookNoteRequest, UpdateNotebookFolderRequest, UpdateNotebookNoteRequest,
    UpdateNotebookRecoveryRequest,
};
use oarchat_server::config::MailTransport;
use oarchat_server::dynamic_config::{BootstrapSeed, ConfigCrypto, seed_and_load_runtime};
use oarchat_server::oauth::OAuthConfig;
use oarchat_server::state::AppState;
use oarchat_server::storage::LocalStorage;
use oarchat_server::test_db::TestDb;
use oarchat_server::{api, email_tokens};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, watch};
use uuid::Uuid;

const TEST_JWT_SECRET: &str = "notebook-integration-jwt-secret-must-be-32-chars-min-2026";
const TEST_MASTER_KEY: [u8; 32] = [0x4c; 32];

async fn spawn_server(
    pool: sqlx::PgPool,
) -> (
    String,
    watch::Sender<bool>,
    tempfile::TempDir,
    tokio::task::JoinHandle<()>,
) {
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
    .with_runtime(runtime, crypto, "development".into());

    let app = api::router(state);
    let handle = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });
    (base_url, shutdown_tx, files_dir, handle)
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
        .expect("issue registration OTP");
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

fn sample_setup_req(tag: u8, with_recovery: bool) -> SetupNotebookVaultRequest {
    let pub_key = [tag.wrapping_add(5).max(2); 32];
    SetupNotebookVaultRequest {
        kdf_algorithm: "argon2id-v1".into(),
        kdf_salt_b64: B64.encode([tag; 16]),
        kdf_mem_kib: 65_536,
        kdf_iters: 3,
        kdf_parallelism: 1,
        wrapped_master_key_b64: B64.encode([tag.wrapping_add(1); 48]),
        wrapped_master_key_nonce_b64: B64.encode([tag.wrapping_add(2); 24]),
        recovery_wrapped_master_key_b64: with_recovery
            .then(|| B64.encode([tag.wrapping_add(3); 48])),
        recovery_wrapped_master_key_nonce_b64: with_recovery
            .then(|| B64.encode([tag.wrapping_add(4); 24])),
        x25519_public_key_b64: B64.encode(pub_key),
        wrapped_x25519_private_key_b64: B64.encode([tag.wrapping_add(6); 48]),
        wrapped_x25519_private_key_nonce_b64: B64.encode([tag.wrapping_add(7); 24]),
        key_fingerprint: oarchat_server::notebook::compute_key_fingerprint(&pub_key),
    }
}

#[tokio::test]
async fn notebook_e2ee_full_postgres_lifecycle_isolation_blobs_cards_and_reset() {
    let tdb = TestDb::new().await;
    let (base, _sd, _tmp, srv) = spawn_server(tdb.pool.clone()).await;
    let http = reqwest::Client::new();

    let alice = register_user(&http, &tdb.pool, &base, "alice-nb@acme.dev", "Alice").await;
    let bob = register_user(&http, &tdb.pool, &base, "bob-nb@acme.dev", "Bob").await;
    let alice_tok = alice["token"].as_str().unwrap().to_string();
    let bob_tok = bob["token"].as_str().unwrap().to_string();
    let alice_id = Uuid::parse_str(alice["user"]["id"].as_str().unwrap()).unwrap();
    let bob_id = Uuid::parse_str(bob["user"]["id"].as_str().unwrap()).unwrap();
    let ws_id = Uuid::parse_str(alice["workspaces"][0]["id"].as_str().unwrap()).unwrap();

    // Add Bob to Alice's workspace & general channel
    sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'member') ON CONFLICT DO NOTHING")
        .bind(ws_id)
        .bind(bob_id)
        .execute(&tdb.pool)
        .await
        .unwrap();
    let ch_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM channels WHERE workspace_id = $1 ORDER BY created_at ASC LIMIT 1",
    )
    .bind(ws_id)
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(ch_id)
    .bind(bob_id)
    .execute(&tdb.pool)
    .await
    .unwrap();

    // 1. Initial GET vault returns null
    let r = http
        .get(format!("{base}/v1/me/notebook/vault"))
        .bearer_auth(&alice_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let v0: NotebookVaultResponse = r.json().await.unwrap();
    assert!(v0.vault.is_none());

    // 2. Setup Alice's vault WITHOUT mandatory recovery code (has_recovery_code == false)
    let r = http
        .put(format!("{base}/v1/me/notebook/vault"))
        .bearer_auth(&alice_tok)
        .json(&sample_setup_req(0x11, false))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    let va1: NotebookVaultDto = r.json().await.unwrap();
    assert!(!va1.has_recovery_code);
    assert_eq!(va1.vault_version, 1);

    // 3. Rotate Notebook Password + verify optimistic version conflict 409
    let rot_req = RotateNotebookPasswordRequest {
        expected_vault_version: 1,
        kdf_algorithm: "argon2id-v1".into(),
        kdf_salt_b64: B64.encode([0x22; 16]),
        kdf_mem_kib: 65_536,
        kdf_iters: 3,
        kdf_parallelism: 1,
        wrapped_master_key_b64: B64.encode([0x23; 48]),
        wrapped_master_key_nonce_b64: B64.encode([0x24; 24]),
    };
    let r = http
        .patch(format!("{base}/v1/me/notebook/vault/password"))
        .bearer_auth(&alice_tok)
        .json(&rot_req)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let va2: NotebookVaultDto = r.json().await.unwrap();
    assert_eq!(va2.vault_version, 2);

    let r_conflict = http
        .patch(format!("{base}/v1/me/notebook/vault/password"))
        .bearer_auth(&alice_tok)
        .json(&rot_req) // stale version 1
        .send()
        .await
        .unwrap();
    assert_eq!(r_conflict.status(), StatusCode::CONFLICT);

    // 4. Optional recovery code add & clear
    let r = http
        .put(format!("{base}/v1/me/notebook/vault/recovery"))
        .bearer_auth(&alice_tok)
        .json(&UpdateNotebookRecoveryRequest {
            expected_vault_version: 2,
            recovery_wrapped_master_key_b64: Some(B64.encode([0x31; 48])),
            recovery_wrapped_master_key_nonce_b64: Some(B64.encode([0x32; 24])),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let va3: NotebookVaultDto = r.json().await.unwrap();
    assert!(va3.has_recovery_code);
    assert_eq!(va3.vault_version, 3);

    // 5. Bob sets up his vault -> channel member-keys returns both Alice & Bob
    let r = http
        .put(format!("{base}/v1/me/notebook/vault"))
        .bearer_auth(&bob_tok)
        .json(&sample_setup_req(0x55, false))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);

    let r = http
        .get(format!("{base}/v1/channels/{ch_id}/notebook/member-keys"))
        .bearer_auth(&alice_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let mk_resp: NotebookChannelMemberKeysResponse = r.json().await.unwrap();
    assert_eq!(mk_resp.members.len(), 2);

    // 6. Alice creates private encrypted note -> Bob cannot list or see it
    let create_req = CreateNotebookNoteRequest {
        id: None,
        scope: "private".into(),
        channel_id: None,
        folder_id: None,
        is_pinned: true,
        is_starred: false,
        is_locked: false,
        key_epoch: 1,
        cipher_alg: "xchacha20poly1305-v1".into(),
        ciphertext_b64: B64.encode(b"opaque_ciphertext_v1"),
        ciphertext_nonce_b64: B64.encode([0x77; 24]),
        envelopes: vec![NotebookNoteEnvelopeDto {
            recipient_user_id: alice_id,
            key_epoch: 1,
            ephemeral_public_key_b64: B64.encode([0x81; 32]),
            wrapped_dek_b64: B64.encode([0x82; 48]),
            wrapped_dek_nonce_b64: B64.encode([0x83; 24]),
        }],
    };
    let r = http
        .post(format!("{base}/v1/workspaces/{ws_id}/notebooks"))
        .bearer_auth(&alice_tok)
        .json(&create_req)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    let note1: NotebookNoteDto = r.json().await.unwrap();
    assert_eq!(note1.version, 1);

    let bob_list: NotebookListResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/notebooks"))
        .bearer_auth(&bob_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        bob_list.notes.is_empty(),
        "Bob must NOT see Alice's private encrypted note"
    );

    // 7. Encrypted image blob create, SHA-256 verification, upload, download, and isolation
    let cipher_img = vec![0xABu8; 2048];
    let img_sha = hex::encode(Sha256::digest(&cipher_img));
    let blob_meta: NotebookBlobDto = http
        .post(format!("{base}/v1/notebooks/{}/blobs", note1.id))
        .bearer_auth(&alice_tok)
        .json(&CreateNotebookBlobRequest {
            id: None,
            kind: "original".into(),
            size_bytes: cipher_img.len() as i64,
            sha256_hex: img_sha,
            width: Some(1200),
            height: Some(800),
            nonce_b64: B64.encode([0x99; 24]),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // Unauthenticated PUT MUST fail with 401 before buffering payload
    let unauth_put = http
        .put(format!(
            "{base}/v1/notebooks/blobs/{}/content",
            blob_meta.id
        ))
        .header("Content-Type", "application/octet-stream")
        .body(vec![0x11u8; 64])
        .send()
        .await
        .unwrap();
    assert_eq!(unauth_put.status(), StatusCode::UNAUTHORIZED);

    // Bad bytes failing SHA-256 must be rejected with 400
    let bad_put = http
        .put(format!(
            "{base}/v1/notebooks/blobs/{}/content",
            blob_meta.id
        ))
        .bearer_auth(&alice_tok)
        .header("Content-Type", "application/octet-stream")
        .body(vec![0x00u8; 2048])
        .send()
        .await
        .unwrap();
    assert_eq!(bad_put.status(), StatusCode::BAD_REQUEST);

    // Valid ciphertext upload succeeds & round-trips identically
    let ok_put = http
        .put(format!(
            "{base}/v1/notebooks/blobs/{}/content",
            blob_meta.id
        ))
        .bearer_auth(&alice_tok)
        .header("Content-Type", "application/octet-stream")
        .body(cipher_img.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(ok_put.status(), StatusCode::OK);

    // Re-uploading an already-uploaded blob MUST return 409 Conflict (no overwrite)
    let dup_put = http
        .put(format!(
            "{base}/v1/notebooks/blobs/{}/content",
            blob_meta.id
        ))
        .bearer_auth(&alice_tok)
        .header("Content-Type", "application/octet-stream")
        .body(cipher_img.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(dup_put.status(), StatusCode::CONFLICT);

    // Forged notebook_card referencing Alice's PRIVATE note MUST be rejected
    let forged_card = http
        .post(format!("{base}/v1/channels/{ch_id}/messages"))
        .bearer_auth(&alice_tok)
        .json(&json!({
            "text": "",
            "notebook_card": NotebookCardDto {
                note_id: note1.id,
                workspace_id: ws_id,
                scope: "channel".into(),
                key_epoch: 1,
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(forged_card.status(), StatusCode::BAD_REQUEST);

    // Bob cannot download Alice's private blob
    let bob_dl_denied = http
        .get(format!(
            "{base}/v1/notebooks/blobs/{}/content",
            blob_meta.id
        ))
        .bearer_auth(&bob_tok)
        .send()
        .await
        .unwrap();
    assert!(
        bob_dl_denied.status() == StatusCode::FORBIDDEN
            || bob_dl_denied.status() == StatusCode::NOT_FOUND
    );

    // 8. Alice shares note to channel with DEK epoch 2 envelopes for Alice & Bob
    let shared: NotebookNoteDto = http
        .post(format!("{base}/v1/notebooks/{}/share", note1.id))
        .bearer_auth(&alice_tok)
        .json(&ShareNotebookNoteRequest {
            expected_version: 1,
            scope: "channel".into(),
            channel_id: Some(ch_id),
            key_epoch: 2,
            cipher_alg: None,
            ciphertext_b64: B64.encode(b"opaque_ciphertext_shared_v2"),
            ciphertext_nonce_b64: B64.encode([0x78; 24]),
            envelopes: vec![
                NotebookNoteEnvelopeDto {
                    recipient_user_id: alice_id,
                    key_epoch: 2,
                    ephemeral_public_key_b64: B64.encode([0x84; 32]),
                    wrapped_dek_b64: B64.encode([0x85; 48]),
                    wrapped_dek_nonce_b64: B64.encode([0x86; 24]),
                },
                NotebookNoteEnvelopeDto {
                    recipient_user_id: bob_id,
                    key_epoch: 2,
                    ephemeral_public_key_b64: B64.encode([0x87; 32]),
                    wrapped_dek_b64: B64.encode([0x88; 48]),
                    wrapped_dek_nonce_b64: B64.encode([0x89; 24]),
                },
            ],
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(shared.version, 2);
    assert_eq!(shared.member_count, 2);

    // Security P0 #6: Non-owner collaborator Bob MUST NOT alter envelopes, key_epoch, or is_locked!
    let bob_hijack = http
        .patch(format!("{base}/v1/notebooks/{}", note1.id))
        .bearer_auth(&bob_tok)
        .json(&UpdateNotebookNoteRequest {
            expected_version: shared.version,
            is_pinned: None,
            is_starred: None,
            is_locked: Some(true),
            cipher_alg: None,
            ciphertext_b64: None,
            ciphertext_nonce_b64: None,
            key_epoch: None,
            envelopes: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(bob_hijack.status(), StatusCode::FORBIDDEN);

    let bob_env_hijack = http
        .patch(format!("{base}/v1/notebooks/{}", note1.id))
        .bearer_auth(&bob_tok)
        .json(&UpdateNotebookNoteRequest {
            expected_version: shared.version,
            is_pinned: None,
            is_starred: None,
            is_locked: None,
            cipher_alg: None,
            ciphertext_b64: None,
            ciphertext_nonce_b64: None,
            key_epoch: Some(3),
            envelopes: Some(vec![NotebookNoteEnvelopeDto {
                recipient_user_id: alice_id,
                key_epoch: 3,
                ephemeral_public_key_b64: B64.encode([0x91; 32]),
                wrapped_dek_b64: B64.encode([0x92; 48]),
                wrapped_dek_nonce_b64: B64.encode([0x93; 24]),
            }]),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(bob_env_hijack.status(), StatusCode::FORBIDDEN);

    // Cross-tenant / nonexistent recipient UUID in share_note MUST return 400 (never 500 / oracle)
    let stranger_share = http
        .post(format!("{base}/v1/notebooks/{}/share", note1.id))
        .bearer_auth(&alice_tok)
        .json(&ShareNotebookNoteRequest {
            expected_version: shared.version,
            scope: "channel".into(),
            channel_id: Some(ch_id),
            key_epoch: 3,
            cipher_alg: None,
            ciphertext_b64: B64.encode(b"opaque_ciphertext_stranger"),
            ciphertext_nonce_b64: B64.encode([0x7a; 24]),
            envelopes: vec![
                NotebookNoteEnvelopeDto {
                    recipient_user_id: alice_id,
                    key_epoch: 3,
                    ephemeral_public_key_b64: B64.encode([0x84; 32]),
                    wrapped_dek_b64: B64.encode([0x85; 48]),
                    wrapped_dek_nonce_b64: B64.encode([0x86; 24]),
                },
                NotebookNoteEnvelopeDto {
                    recipient_user_id: Uuid::new_v4(),
                    key_epoch: 3,
                    ephemeral_public_key_b64: B64.encode([0x87; 32]),
                    wrapped_dek_b64: B64.encode([0x88; 48]),
                    wrapped_dek_nonce_b64: B64.encode([0x89; 24]),
                },
            ],
        })
        .send()
        .await
        .unwrap();
    assert_eq!(stranger_share.status(), StatusCode::BAD_REQUEST);

    // key_epoch downgrade MUST be rejected with 400
    let downgrade_share = http
        .post(format!("{base}/v1/notebooks/{}/share", note1.id))
        .bearer_auth(&alice_tok)
        .json(&ShareNotebookNoteRequest {
            expected_version: shared.version,
            scope: "private".into(),
            channel_id: None,
            key_epoch: 1,
            cipher_alg: None,
            ciphertext_b64: B64.encode(b"opaque_ciphertext_downgrade"),
            ciphertext_nonce_b64: B64.encode([0x7b; 24]),
            envelopes: vec![NotebookNoteEnvelopeDto {
                recipient_user_id: alice_id,
                key_epoch: 1,
                ephemeral_public_key_b64: B64.encode([0x84; 32]),
                wrapped_dek_b64: B64.encode([0x85; 48]),
                wrapped_dek_nonce_b64: B64.encode([0x86; 24]),
            }],
        })
        .send()
        .await
        .unwrap();
    assert_eq!(downgrade_share.status(), StatusCode::BAD_REQUEST);

    // Bob now sees the shared note (with ONLY Bob's envelope) AND can fetch the encrypted blob
    let bob_list2: NotebookListResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/notebooks"))
        .bearer_auth(&bob_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(bob_list2.notes.len(), 1);
    assert_eq!(
        bob_list2.notes[0]
            .envelope
            .as_ref()
            .unwrap()
            .recipient_user_id,
        bob_id
    );
    let bob_blob = http
        .get(format!(
            "{base}/v1/notebooks/blobs/{}/content",
            blob_meta.id
        ))
        .bearer_auth(&bob_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(bob_blob.status(), StatusCode::OK);
    assert_eq!(
        bob_blob.bytes().await.unwrap().as_ref(),
        cipher_img.as_slice()
    );

    // 9. Send ID-only NotebookCardDto chat message -> zero plaintext in DB search_text
    let card_msg: Value = http
        .post(format!("{base}/v1/channels/{ch_id}/messages"))
        .bearer_auth(&alice_tok)
        .json(&json!({
            "text": "",
            "notebook_card": NotebookCardDto {
                note_id: note1.id,
                workspace_id: ws_id,
                scope: "channel".into(),
                key_epoch: 2,
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let card_msg_id = Uuid::parse_str(card_msg["id"].as_str().unwrap()).unwrap();
    assert_eq!(
        card_msg["body"]["notebook_card"]["note_id"]
            .as_str()
            .unwrap(),
        note1.id.to_string()
    );
    let (body_txt, search_txt): (String, String) = sqlx::query_as(
        "SELECT COALESCE(body->>'text', ''), COALESCE(body->>'search_text', '') FROM messages WHERE id = $1",
    )
    .bind(card_msg_id)
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    assert!(
        body_txt.trim().is_empty() && search_txt.trim().is_empty(),
        "ID-only notebook card must not inject any plaintext into messages.body"
    );

    // 10. Update (optimistic lock), Trash, Restore, and Permanent Destroy -> GC outbox
    let upd: NotebookNoteDto = http
        .patch(format!("{base}/v1/notebooks/{}", note1.id))
        .bearer_auth(&alice_tok)
        .json(&UpdateNotebookNoteRequest {
            expected_version: 2,
            is_pinned: Some(false),
            is_starred: Some(true),
            is_locked: Some(true),
            cipher_alg: None,
            ciphertext_b64: Some(B64.encode(b"opaque_ciphertext_v3")),
            ciphertext_nonce_b64: Some(B64.encode([0x79; 24])),
            key_epoch: None,
            envelopes: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(upd.version, 3);
    assert!(upd.is_locked);

    let trashed: NotebookNoteDto = http
        .post(format!("{base}/v1/notebooks/{}/trash", note1.id))
        .bearer_auth(&alice_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(trashed.trashed_at.is_some());

    let restored: NotebookNoteDto = http
        .post(format!("{base}/v1/notebooks/{}/restore", note1.id))
        .bearer_auth(&alice_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(restored.trashed_at.is_none());

    // 10b. Zero-Knowledge E2EE Folders: 3-level nesting, 4th-level & cycle rejection,
    // per-user independent filing of channel-shared notes, and non-destructive delete!
    let make_folder_req = |parent: Option<Uuid>, tag: u8| CreateNotebookFolderRequest {
        id: None,
        parent_folder_id: parent,
        sort_order: tag as i32,
        cipher_alg: "xchacha20poly1305-v1".into(),
        ciphertext_b64: B64.encode(format!("opaque_folder_ct_{tag}")),
        ciphertext_nonce_b64: B64.encode([tag; 24]),
    };
    let alice_f1: NotebookFolderDto = http
        .post(format!("{base}/v1/workspaces/{ws_id}/notebooks/folders"))
        .bearer_auth(&alice_tok)
        .json(&make_folder_req(None, 1))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let alice_f2: NotebookFolderDto = http
        .post(format!("{base}/v1/workspaces/{ws_id}/notebooks/folders"))
        .bearer_auth(&alice_tok)
        .json(&make_folder_req(Some(alice_f1.id), 2))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let alice_f3: NotebookFolderDto = http
        .post(format!("{base}/v1/workspaces/{ws_id}/notebooks/folders"))
        .bearer_auth(&alice_tok)
        .json(&make_folder_req(Some(alice_f2.id), 3))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    // 4th nesting level must be rejected cleanly
    let depth4_resp = http
        .post(format!("{base}/v1/workspaces/{ws_id}/notebooks/folders"))
        .bearer_auth(&alice_tok)
        .json(&make_folder_req(Some(alice_f3.id), 4))
        .send()
        .await
        .unwrap();
    assert_eq!(depth4_resp.status(), StatusCode::BAD_REQUEST);

    // Cycle reparenting (f1 -> f3) and stale expected_version must be rejected
    let cycle_resp = http
        .patch(format!("{base}/v1/notebooks/folders/{}", alice_f1.id))
        .bearer_auth(&alice_tok)
        .json(&UpdateNotebookFolderRequest {
            expected_version: alice_f1.version,
            parent_folder_id: Some(Some(alice_f3.id)),
            sort_order: None,
            ciphertext_b64: None,
            ciphertext_nonce_b64: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(cycle_resp.status(), StatusCode::BAD_REQUEST);

    let conflict_resp = http
        .patch(format!("{base}/v1/notebooks/folders/{}", alice_f2.id))
        .bearer_auth(&alice_tok)
        .json(&UpdateNotebookFolderRequest {
            expected_version: 99,
            parent_folder_id: None,
            sort_order: Some(5),
            ciphertext_b64: None,
            ciphertext_nonce_b64: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(conflict_resp.status(), StatusCode::CONFLICT);

    // Bob creates his own folder and independently files the SAME channel-shared note!
    let bob_f1: NotebookFolderDto = http
        .post(format!("{base}/v1/workspaces/{ws_id}/notebooks/folders"))
        .bearer_auth(&bob_tok)
        .json(&make_folder_req(None, 9))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let alice_ch_filed: NotebookNoteDto = http
        .put(format!("{base}/v1/notebooks/{}/folder", note1.id))
        .bearer_auth(&alice_tok)
        .json(&SetNotebookNoteFolderRequest {
            folder_id: Some(alice_f1.id),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(alice_ch_filed.folder_id, Some(alice_f1.id));

    let bob_ch_filed: NotebookNoteDto = http
        .put(format!("{base}/v1/notebooks/{}/folder", note1.id))
        .bearer_auth(&bob_tok)
        .json(&SetNotebookNoteFolderRequest {
            folder_id: Some(bob_f1.id),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(bob_ch_filed.folder_id, Some(bob_f1.id));

    // Verify Alice & Bob see strictly isolated personal folder trees & per-user note folder_id
    let alice_list_f: NotebookListResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/notebooks"))
        .bearer_auth(&alice_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(alice_list_f.folders.len(), 3);
    assert_eq!(
        alice_list_f
            .notes
            .iter()
            .find(|n| n.id == note1.id)
            .and_then(|n| n.folder_id),
        Some(alice_f1.id)
    );
    let bob_list_f: NotebookListResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/notebooks"))
        .bearer_auth(&bob_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(bob_list_f.folders.len(), 1);
    assert_eq!(
        bob_list_f
            .notes
            .iter()
            .find(|n| n.id == note1.id)
            .and_then(|n| n.folder_id),
        Some(bob_f1.id)
    );

    // Bob cannot delete Alice's folder (403)
    let bob_del_alice = http
        .delete(format!("{base}/v1/notebooks/folders/{}", alice_f1.id))
        .bearer_auth(&bob_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(bob_del_alice.status(), StatusCode::FORBIDDEN);

    // Non-destructive delete of alice_f1 promotes alice_f2 to root and preserves note1 unfiled!
    let alice_del_f1 = http
        .delete(format!("{base}/v1/notebooks/folders/{}", alice_f1.id))
        .bearer_auth(&alice_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(alice_del_f1.status(), StatusCode::OK);
    let alice_folders_after: NotebookFoldersListResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/notebooks/folders"))
        .bearer_auth(&alice_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(alice_folders_after.folders.len(), 2);
    assert_eq!(
        alice_folders_after
            .folders
            .iter()
            .find(|f| f.id == alice_f2.id)
            .and_then(|f| f.parent_folder_id),
        None,
        "deleting parent folder must promote child folder to root"
    );
    let alice_notes_after_fdel: NotebookListResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/notebooks"))
        .bearer_auth(&alice_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let note1_after = alice_notes_after_fdel
        .notes
        .iter()
        .find(|n| n.id == note1.id)
        .expect("note1 must survive folder deletion intact");
    assert_eq!(
        note1_after.folder_id, None,
        "note1 must be safely returned to Unfiled when its folder is deleted"
    );

    let del_resp = http
        .delete(format!("{base}/v1/notebooks/{}", note1.id))
        .bearer_auth(&alice_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(del_resp.status(), StatusCode::OK);

    let outbox_cnt: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM deleted_storage_objects WHERE file_id = $1")
            .bind(blob_meta.id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert!(
        outbox_cnt >= 1,
        "destroying encrypted note must atomically enqueue its encrypted blob for storage GC"
    );

    // 11. Incremental sync_seq cursor MUST deliver newly created v1 notes even
    // when earlier notes have higher per-note versions, AND deleting a channel
    // demotes its channel notes to owner's private scope instead of orphaning them.
    let pre_sync: NotebookListResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/notebooks"))
        .bearer_auth(&alice_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // Create a temporary channel and share a note inside it, then delete the channel
    let tmp_ch_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO channels (id, workspace_id, name, kind, created_by) VALUES ($1, $2, 'ephemeral-nb-ch', 'public', $3)",
    )
    .bind(tmp_ch_id)
    .bind(ws_id)
    .bind(alice_id)
    .execute(&tdb.pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2), ($1, $3)")
        .bind(tmp_ch_id)
        .bind(alice_id)
        .bind(bob_id)
        .execute(&tdb.pool)
        .await
        .unwrap();

    let ch_note: NotebookNoteDto = http
        .post(format!("{base}/v1/workspaces/{ws_id}/notebooks"))
        .bearer_auth(&alice_tok)
        .json(&CreateNotebookNoteRequest {
            id: None,
            scope: "channel".into(),
            channel_id: Some(tmp_ch_id),
            folder_id: None,
            is_pinned: false,
            is_starred: false,
            is_locked: false,
            key_epoch: 1,
            cipher_alg: "xchacha20poly1305-v1".into(),
            ciphertext_b64: B64.encode(b"opaque_channel_note_before_delete"),
            ciphertext_nonce_b64: B64.encode([0x61; 24]),
            envelopes: vec![
                NotebookNoteEnvelopeDto {
                    recipient_user_id: alice_id,
                    key_epoch: 1,
                    ephemeral_public_key_b64: B64.encode([0x62; 32]),
                    wrapped_dek_b64: B64.encode([0x63; 48]),
                    wrapped_dek_nonce_b64: B64.encode([0x64; 24]),
                },
                NotebookNoteEnvelopeDto {
                    recipient_user_id: bob_id,
                    key_epoch: 1,
                    ephemeral_public_key_b64: B64.encode([0x65; 32]),
                    wrapped_dek_b64: B64.encode([0x66; 48]),
                    wrapped_dek_nonce_b64: B64.encode([0x67; 24]),
                },
            ],
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ch_note.version, 1);

    // Incremental sync using previous sync_version MUST include newly created version=1 note!
    let inc_sync: NotebookListResponse = http
        .get(format!(
            "{base}/v1/workspaces/{ws_id}/notebooks?since_version={}",
            pre_sync.sync_version
        ))
        .bearer_auth(&alice_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        inc_sync.notes.iter().any(|n| n.id == ch_note.id),
        "since_version sync must deliver newly created v1 notes via monotonic sync_seq"
    );

    // Deleting the channel demotes ch_note to owner's private scope with archived_channel_id
    sqlx::query("DELETE FROM channels WHERE id = $1")
        .bind(tmp_ch_id)
        .execute(&tdb.pool)
        .await
        .unwrap();
    let alice_after_ch_del: NotebookListResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/notebooks"))
        .bearer_auth(&alice_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let demoted = alice_after_ch_del
        .notes
        .iter()
        .find(|n| n.id == ch_note.id)
        .expect("channel note must be demoted to owner's private scope, never orphaned");
    assert_eq!(demoted.scope, "private");
    assert_eq!(demoted.channel_id, None);
    assert_eq!(demoted.archived_channel_id, Some(tmp_ch_id));
    assert_eq!(demoted.version, ch_note.version + 1);
    assert_eq!(demoted.member_count, 1);

    // DELETE /v1/notebooks/blobs/{id} deletes individual blob and enqueues storage GC
    let extra_blob: NotebookBlobDto = http
        .post(format!("{base}/v1/notebooks/{}/blobs", ch_note.id))
        .bearer_auth(&alice_tok)
        .json(&CreateNotebookBlobRequest {
            id: None,
            kind: "thumbnail".into(),
            size_bytes: 128,
            sha256_hex: hex::encode(Sha256::digest(vec![0xCDu8; 128])),
            width: Some(320),
            height: Some(200),
            nonce_b64: B64.encode([0x98; 24]),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let del_blob_resp = http
        .delete(format!("{base}/v1/notebooks/blobs/{}", extra_blob.id))
        .bearer_auth(&alice_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(del_blob_resp.status(), StatusCode::OK);
    let blob_gc_cnt: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM deleted_storage_objects WHERE file_id = $1")
            .bind(extra_blob.id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert_eq!(blob_gc_cnt, 1);

    // 12. Atomic vault reset clears old private notes (including demoted channel notes!)
    let priv_note: NotebookNoteDto = http
        .post(format!("{base}/v1/workspaces/{ws_id}/notebooks"))
        .bearer_auth(&alice_tok)
        .json(&create_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let reset_resp = http
        .post(format!("{base}/v1/me/notebook/vault/reset"))
        .bearer_auth(&alice_tok)
        .json(&ResetNotebookVaultRequest {
            setup: sample_setup_req(0xAA, false),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(reset_resp.status(), StatusCode::OK);
    let fresh_vault: NotebookVaultDto = reset_resp.json().await.unwrap();
    assert_eq!(
        fresh_vault.vault_version,
        va3.vault_version + 1,
        "vault reset must monotonically increment vault_version to invalidate stale devices"
    );
    assert!(!fresh_vault.has_recovery_code);

    let after_reset: NotebookListResponse = http
        .get(format!(
            "{base}/v1/workspaces/{ws_id}/notebooks?include_trashed=true"
        ))
        .bearer_auth(&alice_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        !after_reset.notes.iter().any(|n| n.id == priv_note.id),
        "vault reset must purge owner's unrecoverable private notes"
    );
    assert!(
        after_reset.folders.is_empty(),
        "vault reset must purge owner's unrecoverable encrypted folders"
    );

    srv.abort();
}

#[tokio::test]
async fn notebook_security_hardening_rbac_oracle_card_and_unauth_blob_dos() {
    let tdb = TestDb::new().await;
    let (base, _sd, _tmp, srv) = spawn_server(tdb.pool.clone()).await;
    let http = reqwest::Client::new();

    let alice = register_user(&http, &tdb.pool, &base, "alice-sec@acme.dev", "Alice").await;
    let bob = register_user(&http, &tdb.pool, &base, "bob-sec@acme.dev", "Bob").await;
    let mallory = register_user(&http, &tdb.pool, &base, "mallory-sec@evil.dev", "Mallory").await;
    let alice_tok = alice["token"].as_str().unwrap().to_string();
    let bob_tok = bob["token"].as_str().unwrap().to_string();
    let alice_id = Uuid::parse_str(alice["user"]["id"].as_str().unwrap()).unwrap();
    let bob_id = Uuid::parse_str(bob["user"]["id"].as_str().unwrap()).unwrap();
    let mallory_id = Uuid::parse_str(mallory["user"]["id"].as_str().unwrap()).unwrap();
    let ws_id = Uuid::parse_str(alice["workspaces"][0]["id"].as_str().unwrap()).unwrap();

    sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'member') ON CONFLICT DO NOTHING")
        .bind(ws_id)
        .bind(bob_id)
        .execute(&tdb.pool)
        .await
        .unwrap();
    let ch_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM channels WHERE workspace_id = $1 ORDER BY created_at ASC LIMIT 1",
    )
    .bind(ws_id)
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(ch_id)
    .bind(bob_id)
    .execute(&tdb.pool)
    .await
    .unwrap();

    // P0 #5: Unauthenticated PUT /v1/notebooks/blobs/{id}/content must fail fast with 401
    let unauth_blob = http
        .put(format!(
            "{base}/v1/notebooks/blobs/{}/content",
            Uuid::new_v4()
        ))
        .body(vec![0xAAu8; 4096])
        .send()
        .await
        .unwrap();
    assert_eq!(unauth_blob.status(), StatusCode::UNAUTHORIZED);

    // P0 #3: All-zero low-order X25519 public key must be rejected by vault setup
    let mut bad_vault = sample_setup_req(0x11, false);
    bad_vault.x25519_public_key_b64 = B64.encode([0u8; 32]);
    bad_vault.key_fingerprint = oarchat_server::notebook::compute_key_fingerprint(&[0u8; 32]);
    let bad_vault_resp = http
        .put(format!("{base}/v1/me/notebook/vault"))
        .bearer_auth(&alice_tok)
        .json(&bad_vault)
        .send()
        .await
        .unwrap();
    assert_eq!(bad_vault_resp.status(), StatusCode::BAD_REQUEST);

    // Valid vault setups for Alice & Bob
    assert_eq!(
        http.put(format!("{base}/v1/me/notebook/vault"))
            .bearer_auth(&alice_tok)
            .json(&sample_setup_req(0x12, false))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED
    );
    assert_eq!(
        http.put(format!("{base}/v1/me/notebook/vault"))
            .bearer_auth(&bob_tok)
            .json(&sample_setup_req(0x23, false))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED
    );

    // P0 #6: Cross-tenant real user UUID and non-existent UUID must BOTH return 400 (no 500/200 oracle)
    for bad_recipient in [mallory_id, Uuid::new_v4()] {
        let oracle_resp = http
            .post(format!("{base}/v1/workspaces/{ws_id}/notebooks"))
            .bearer_auth(&alice_tok)
            .json(&CreateNotebookNoteRequest {
                id: None,
                scope: "channel".into(),
                channel_id: Some(ch_id),
                folder_id: None,
                is_pinned: false,
                is_starred: false,
                is_locked: false,
                key_epoch: 1,
                cipher_alg: "xchacha20poly1305-v1".into(),
                ciphertext_b64: B64.encode(b"oracle_probe_valid_aead_ciphertext_with_16b_tag"),
                ciphertext_nonce_b64: B64.encode([0x41; 24]),
                envelopes: vec![
                    NotebookNoteEnvelopeDto {
                        recipient_user_id: alice_id,
                        key_epoch: 1,
                        ephemeral_public_key_b64: B64.encode([0x42; 32]),
                        wrapped_dek_b64: B64.encode([0x43; 48]),
                        wrapped_dek_nonce_b64: B64.encode([0x44; 24]),
                    },
                    NotebookNoteEnvelopeDto {
                        recipient_user_id: bad_recipient,
                        key_epoch: 1,
                        ephemeral_public_key_b64: B64.encode([0x45; 32]),
                        wrapped_dek_b64: B64.encode([0x46; 48]),
                        wrapped_dek_nonce_b64: B64.encode([0x47; 24]),
                    },
                ],
            })
            .send()
            .await
            .unwrap();
        assert_eq!(
            oracle_resp.status(),
            StatusCode::BAD_REQUEST,
            "cross-tenant or unknown recipient UUID must uniformly return 400"
        );
        let oracle_json: Value = oracle_resp.json().await.unwrap();
        assert_eq!(
            oracle_json["code"].as_str(),
            Some("invalid_envelope_recipient"),
            "envelope oracle check must reach recipient validation, not length check: {oracle_json}"
        );
    }

    // Create a valid channel-shared note owned by Alice
    let shared_note_resp = http
        .post(format!("{base}/v1/workspaces/{ws_id}/notebooks"))
        .bearer_auth(&alice_tok)
        .json(&CreateNotebookNoteRequest {
            id: None,
            scope: "channel".into(),
            channel_id: Some(ch_id),
            folder_id: None,
            is_pinned: false,
            is_starred: false,
            is_locked: false,
            key_epoch: 1,
            cipher_alg: "xchacha20poly1305-v1".into(),
            ciphertext_b64: B64.encode(b"shared_v1_valid_aead_ciphertext_with_tag"),
            ciphertext_nonce_b64: B64.encode([0x51; 24]),
            envelopes: vec![
                NotebookNoteEnvelopeDto {
                    recipient_user_id: alice_id,
                    key_epoch: 1,
                    ephemeral_public_key_b64: B64.encode([0x52; 32]),
                    wrapped_dek_b64: B64.encode([0x53; 48]),
                    wrapped_dek_nonce_b64: B64.encode([0x54; 24]),
                },
                NotebookNoteEnvelopeDto {
                    recipient_user_id: bob_id,
                    key_epoch: 1,
                    ephemeral_public_key_b64: B64.encode([0x55; 32]),
                    wrapped_dek_b64: B64.encode([0x56; 48]),
                    wrapped_dek_nonce_b64: B64.encode([0x57; 24]),
                },
            ],
        })
        .send()
        .await
        .unwrap();
    assert_eq!(shared_note_resp.status(), StatusCode::CREATED);
    let shared_note: NotebookNoteDto = shared_note_resp.json().await.unwrap();

    // P0 #6: Collaborator Bob CANNOT overwrite envelopes, key_epoch, or is_locked
    let hijack_env = http
        .patch(format!("{base}/v1/notebooks/{}", shared_note.id))
        .bearer_auth(&bob_tok)
        .json(&UpdateNotebookNoteRequest {
            expected_version: shared_note.version,
            cipher_alg: None,
            ciphertext_b64: Some(B64.encode(b"hijack_valid_aead_ciphertext_tag")),
            ciphertext_nonce_b64: Some(B64.encode([0x58; 24])),
            key_epoch: Some(2),
            is_pinned: None,
            is_starred: None,
            is_locked: None,
            envelopes: Some(vec![NotebookNoteEnvelopeDto {
                recipient_user_id: bob_id,
                key_epoch: 2,
                ephemeral_public_key_b64: B64.encode([0x59; 32]),
                wrapped_dek_b64: B64.encode([0x5A; 48]),
                wrapped_dek_nonce_b64: B64.encode([0x5B; 24]),
            }]),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(hijack_env.status(), StatusCode::FORBIDDEN);

    let hijack_lock = http
        .patch(format!("{base}/v1/notebooks/{}", shared_note.id))
        .bearer_auth(&bob_tok)
        .json(&UpdateNotebookNoteRequest {
            expected_version: shared_note.version,
            cipher_alg: None,
            ciphertext_b64: Some(B64.encode(b"lock_attempt_valid_aead_ciphertext_tag")),
            ciphertext_nonce_b64: Some(B64.encode([0x5C; 24])),
            key_epoch: None,
            is_pinned: None,
            is_starred: None,
            is_locked: Some(true),
            envelopes: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(hijack_lock.status(), StatusCode::FORBIDDEN);

    // Collaborator Bob CAN still update note ciphertext normally without touching owner fields
    let bob_edit = http
        .patch(format!("{base}/v1/notebooks/{}", shared_note.id))
        .bearer_auth(&bob_tok)
        .json(&UpdateNotebookNoteRequest {
            expected_version: shared_note.version,
            cipher_alg: None,
            ciphertext_b64: Some(B64.encode(b"collab_edit_ok_valid_aead_ciphertext_tag")),
            ciphertext_nonce_b64: Some(B64.encode([0x5D; 24])),
            key_epoch: None,
            is_pinned: None,
            is_starred: None,
            is_locked: None,
            envelopes: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(bob_edit.status(), StatusCode::OK);

    // P1 #13: Forged notebook_card referencing a private note or unknown note or bogus scope is rejected
    let priv_note: NotebookNoteDto = http
        .post(format!("{base}/v1/workspaces/{ws_id}/notebooks"))
        .bearer_auth(&alice_tok)
        .json(&CreateNotebookNoteRequest {
            id: None,
            scope: "private".into(),
            channel_id: None,
            folder_id: None,
            is_pinned: false,
            is_starred: false,
            is_locked: false,
            key_epoch: 1,
            cipher_alg: "xchacha20poly1305-v1".into(),
            ciphertext_b64: B64.encode(b"secret_private_valid_aead_ciphertext_tag"),
            ciphertext_nonce_b64: B64.encode([0x61; 24]),
            envelopes: vec![NotebookNoteEnvelopeDto {
                recipient_user_id: alice_id,
                key_epoch: 1,
                ephemeral_public_key_b64: B64.encode([0x62; 32]),
                wrapped_dek_b64: B64.encode([0x63; 48]),
                wrapped_dek_nonce_b64: B64.encode([0x64; 24]),
            }],
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // P1/P2: Non-member Mallory attempting to post a card gets 403 BEFORE note lookup
    let mallory_tok = mallory["token"].as_str().unwrap().to_string();
    let non_member_card = http
        .post(format!("{base}/v1/channels/{ch_id}/messages"))
        .bearer_auth(&mallory_tok)
        .json(&json!({
            "text": "probe",
            "notebook_card": NotebookCardDto {
                note_id: priv_note.id,
                workspace_id: ws_id,
                scope: "channel".into(),
                key_epoch: 1,
            },
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(non_member_card.status(), StatusCode::FORBIDDEN);

    // P2: Forged card (private note, unknown note, future key_epoch) uniformly returns 400 invalid_notebook_card
    for forged_card in [
        NotebookCardDto {
            note_id: priv_note.id,
            workspace_id: ws_id,
            scope: "channel".into(),
            key_epoch: 1,
        },
        NotebookCardDto {
            note_id: Uuid::new_v4(),
            workspace_id: ws_id,
            scope: "channel".into(),
            key_epoch: 1,
        },
        NotebookCardDto {
            note_id: shared_note.id,
            workspace_id: ws_id,
            scope: "channel".into(),
            key_epoch: 99,
        },
        NotebookCardDto {
            note_id: shared_note.id,
            workspace_id: ws_id,
            scope: "x".repeat(4096),
            key_epoch: 1,
        },
    ] {
        let forged_msg = http
            .post(format!("{base}/v1/channels/{ch_id}/messages"))
            .bearer_auth(&bob_tok)
            .json(&json!({
                "text": "forged card",
                "notebook_card": forged_card,
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(
            forged_msg.status(),
            StatusCode::BAD_REQUEST,
            "forged notebook_card must uniformly return 400"
        );
        let body: Value = forged_msg.json().await.unwrap();
        assert_eq!(body["code"].as_str(), Some("invalid_notebook_card"));
    }

    // P2: Toggling is_locked without re-encrypted ciphertext must be rejected
    let bad_lock_only = http
        .patch(format!("{base}/v1/notebooks/{}", priv_note.id))
        .bearer_auth(&alice_tok)
        .json(&UpdateNotebookNoteRequest {
            expected_version: priv_note.version,
            cipher_alg: None,
            ciphertext_b64: None,
            ciphertext_nonce_b64: None,
            key_epoch: None,
            is_pinned: None,
            is_starred: None,
            is_locked: Some(true),
            envelopes: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(bad_lock_only.status(), StatusCode::BAD_REQUEST);

    // P2: Unsharing channel note without rotating key_epoch must be rejected
    let bad_unshare = http
        .post(format!("{base}/v1/notebooks/{}/share", shared_note.id))
        .bearer_auth(&alice_tok)
        .json(&ShareNotebookNoteRequest {
            expected_version: shared_note.version + 1,
            scope: "private".into(),
            channel_id: None,
            key_epoch: 1,
            cipher_alg: None,
            ciphertext_b64: B64.encode(b"unshare_without_epoch_bump_valid_tag"),
            ciphertext_nonce_b64: B64.encode([0x66; 24]),
            envelopes: vec![NotebookNoteEnvelopeDto {
                recipient_user_id: alice_id,
                key_epoch: 1,
                ephemeral_public_key_b64: B64.encode([0x67; 32]),
                wrapped_dek_b64: B64.encode([0x68; 48]),
                wrapped_dek_nonce_b64: B64.encode([0x69; 24]),
            }],
        })
        .send()
        .await
        .unwrap();
    assert_eq!(bad_unshare.status(), StatusCode::BAD_REQUEST);

    // P2: Invalid blob dimensions (<= 0) rejected
    let blob_payload = b"encrypted_blob_payload_for_security_tests".to_vec();
    let blob_sha = hex::encode(Sha256::digest(&blob_payload));
    let bad_dims_blob = http
        .post(format!("{base}/v1/notebooks/{}/blobs", shared_note.id))
        .bearer_auth(&alice_tok)
        .json(&CreateNotebookBlobRequest {
            id: None,
            kind: "original".into(),
            size_bytes: blob_payload.len() as i64,
            sha256_hex: blob_sha.clone(),
            width: Some(0),
            height: Some(-10),
            nonce_b64: B64.encode([0x70; 24]),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(bad_dims_blob.status(), StatusCode::BAD_REQUEST);

    // P0/P1: Upload blob -> check security headers on download + concurrent/duplicate PUT cannot delete committed object
    let good_blob: NotebookBlobDto = http
        .post(format!("{base}/v1/notebooks/{}/blobs", shared_note.id))
        .bearer_auth(&alice_tok)
        .json(&CreateNotebookBlobRequest {
            id: None,
            kind: "original".into(),
            size_bytes: blob_payload.len() as i64,
            sha256_hex: blob_sha.clone(),
            width: Some(640),
            height: Some(480),
            nonce_b64: B64.encode([0x71; 24]),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let put1 = http
        .put(format!(
            "{base}/v1/notebooks/blobs/{}/content",
            good_blob.id
        ))
        .bearer_auth(&alice_tok)
        .body(blob_payload.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(put1.status(), StatusCode::OK);
    let put2 = http
        .put(format!(
            "{base}/v1/notebooks/blobs/{}/content",
            good_blob.id
        ))
        .bearer_auth(&alice_tok)
        .body(blob_payload.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(put2.status(), StatusCode::CONFLICT);
    let dl = http
        .get(format!(
            "{base}/v1/notebooks/blobs/{}/content",
            good_blob.id
        ))
        .bearer_auth(&bob_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(dl.status(), StatusCode::OK);
    assert_eq!(
        dl.headers()
            .get("x-content-type-options")
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(
        dl.headers()
            .get("content-security-policy")
            .and_then(|v| v.to_str().ok()),
        Some("default-src 'none'; sandbox")
    );
    assert_eq!(
        dl.headers()
            .get("content-disposition")
            .and_then(|v| v.to_str().ok()),
        Some("attachment")
    );
    assert_eq!(dl.bytes().await.unwrap().as_ref(), blob_payload.as_slice());

    // P0: Expired pending blob MUST be rejected on PUT and cleaned up by sweeper
    let exp_blob: NotebookBlobDto = http
        .post(format!("{base}/v1/notebooks/{}/blobs", shared_note.id))
        .bearer_auth(&alice_tok)
        .json(&CreateNotebookBlobRequest {
            id: None,
            kind: "thumbnail".into(),
            size_bytes: blob_payload.len() as i64,
            sha256_hex: blob_sha.clone(),
            width: Some(128),
            height: Some(96),
            nonce_b64: B64.encode([0x72; 24]),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    sqlx::query(
        "UPDATE notebook_blobs SET presign_expires_at = now() - interval '1 minute' WHERE id = $1",
    )
    .bind(exp_blob.id)
    .execute(&tdb.pool)
    .await
    .unwrap();
    let exp_put = http
        .put(format!("{base}/v1/notebooks/blobs/{}/content", exp_blob.id))
        .bearer_auth(&alice_tok)
        .body(blob_payload.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(exp_put.status(), StatusCode::BAD_REQUEST);

    // P3: Editing a message carrying a notebook_card allows clearing text to empty
    let card_msg: Value = http
        .post(format!("{base}/v1/channels/{ch_id}/messages"))
        .bearer_auth(&alice_tok)
        .json(&json!({
            "text": "initial text",
            "notebook_card": NotebookCardDto {
                note_id: shared_note.id,
                workspace_id: ws_id,
                scope: "channel".into(),
                key_epoch: 1,
            },
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let card_msg_id = card_msg["id"].as_str().unwrap();
    let edit_empty = http
        .patch(format!("{base}/v1/messages/{card_msg_id}"))
        .bearer_auth(&alice_tok)
        .json(&json!({ "text": "" }))
        .send()
        .await
        .unwrap();
    assert_eq!(edit_empty.status(), StatusCode::OK);

    // P1 #4 & #6: Removing note OWNER Alice from channel revokes ALL access
    // (edit, share/steal back, delete, blob download, set_folder) and emits tombstone!
    let alice_pre_kick: NotebookListResponse = http
        .get(format!(
            "{base}/v1/workspaces/{ws_id}/notebooks?include_trashed=true"
        ))
        .bearer_auth(&alice_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    sqlx::query("DELETE FROM channel_members WHERE channel_id = $1 AND user_id = $2")
        .bind(ch_id)
        .bind(alice_id)
        .execute(&tdb.pool)
        .await
        .unwrap();

    let kicked_dl = http
        .get(format!(
            "{base}/v1/notebooks/blobs/{}/content",
            good_blob.id
        ))
        .bearer_auth(&alice_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(kicked_dl.status(), StatusCode::FORBIDDEN);

    let kicked_edit = http
        .patch(format!("{base}/v1/notebooks/{}", shared_note.id))
        .bearer_auth(&alice_tok)
        .json(&UpdateNotebookNoteRequest {
            expected_version: shared_note.version + 1,
            cipher_alg: None,
            ciphertext_b64: Some(B64.encode(b"kicked_owner_overwrite_valid_tag")),
            ciphertext_nonce_b64: Some(B64.encode([0x73; 24])),
            key_epoch: None,
            is_pinned: None,
            is_starred: None,
            is_locked: None,
            envelopes: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(kicked_edit.status(), StatusCode::FORBIDDEN);

    let kicked_steal = http
        .post(format!("{base}/v1/notebooks/{}/share", shared_note.id))
        .bearer_auth(&alice_tok)
        .json(&ShareNotebookNoteRequest {
            expected_version: shared_note.version + 1,
            scope: "private".into(),
            channel_id: None,
            key_epoch: 2,
            cipher_alg: None,
            ciphertext_b64: B64.encode(b"kicked_owner_steal_back_valid_tag"),
            ciphertext_nonce_b64: B64.encode([0x74; 24]),
            envelopes: vec![NotebookNoteEnvelopeDto {
                recipient_user_id: alice_id,
                key_epoch: 2,
                ephemeral_public_key_b64: B64.encode([0x75; 32]),
                wrapped_dek_b64: B64.encode([0x76; 48]),
                wrapped_dek_nonce_b64: B64.encode([0x77; 24]),
            }],
        })
        .send()
        .await
        .unwrap();
    assert_eq!(kicked_steal.status(), StatusCode::FORBIDDEN);

    let kicked_del = http
        .delete(format!("{base}/v1/notebooks/{}", shared_note.id))
        .bearer_auth(&alice_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(kicked_del.status(), StatusCode::FORBIDDEN);

    let kicked_folder = http
        .put(format!("{base}/v1/notebooks/{}/folder", shared_note.id))
        .bearer_auth(&alice_tok)
        .json(&SetNotebookNoteFolderRequest { folder_id: None })
        .send()
        .await
        .unwrap();
    assert_eq!(kicked_folder.status(), StatusCode::FORBIDDEN);

    let alice_post_kick: NotebookListResponse = http
        .get(format!(
            "{base}/v1/workspaces/{ws_id}/notebooks?include_trashed=true&since_version={}",
            alice_pre_kick.sync_version
        ))
        .bearer_auth(&alice_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        alice_post_kick.deleted_note_ids.contains(&shared_note.id),
        "incremental sync must return tombstone when user is removed from channel"
    );

    // P1 #6: Re-adding Alice to channel bumps sync_seq so incremental sync pulls historical channel notes!
    sqlx::query("INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2)")
        .bind(ch_id)
        .bind(alice_id)
        .execute(&tdb.pool)
        .await
        .unwrap();
    let alice_rejoined: NotebookListResponse = http
        .get(format!(
            "{base}/v1/workspaces/{ws_id}/notebooks?include_trashed=true&since_version={}",
            alice_post_kick.sync_version
        ))
        .bearer_auth(&alice_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        alice_rejoined.notes.iter().any(|n| n.id == shared_note.id),
        "re-joined channel member must receive historical channel notes on incremental sync"
    );

    // P3: Cross-tenant `create_blob` pre-check — Mallory from another workspace must get 403
    let cross_blob_resp = http
        .post(format!("{base}/v1/notebooks/{}/blobs", shared_note.id))
        .bearer_auth(&mallory_tok)
        .json(&CreateNotebookBlobRequest {
            id: None,
            kind: "original".into(),
            size_bytes: 128,
            sha256_hex: "a".repeat(64),
            width: Some(64),
            height: Some(64),
            nonce_b64: B64.encode([0x78; 24]),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(
        cross_blob_resp.status(),
        StatusCode::FORBIDDEN,
        "cross-tenant create_blob must be rejected with 403"
    );

    // P3: Unshare fan-out — when Alice unshares `shared_note` back to private, Bob's
    // incremental sync must receive a deletion tombstone for `shared_note.id`.
    let bob_pre_unshare: NotebookListResponse = http
        .get(format!(
            "{base}/v1/workspaces/{ws_id}/notebooks?include_trashed=true"
        ))
        .bearer_auth(&bob_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let cur_shared_ver = alice_rejoined
        .notes
        .iter()
        .find(|n| n.id == shared_note.id)
        .unwrap()
        .version;
    // Wave 1 #033: A channel member without a current key_epoch envelope MUST
    // be blocked (403) from overwriting ciphertext, creating/downloading/deleting blobs.
    sqlx::query(
        "DELETE FROM notebook_note_envelopes WHERE note_id = $1 AND recipient_user_id = $2",
    )
    .bind(shared_note.id)
    .bind(bob_id)
    .execute(&tdb.pool)
    .await
    .unwrap();
    let unkeyed_patch = http
        .patch(format!("{base}/v1/notebooks/{}", shared_note.id))
        .bearer_auth(&bob_tok)
        .json(&UpdateNotebookNoteRequest {
            expected_version: cur_shared_ver,
            cipher_alg: None,
            ciphertext_b64: Some(B64.encode(b"unkeyed_member_overwrite_attempt_tag")),
            ciphertext_nonce_b64: Some(B64.encode([0x77; 24])),
            key_epoch: None,
            is_pinned: None,
            is_starred: None,
            is_locked: None,
            envelopes: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(
        unkeyed_patch.status(),
        StatusCode::FORBIDDEN,
        "channel member without current key_epoch envelope must not overwrite ciphertext"
    );
    let unkeyed_create_blob = http
        .post(format!("{base}/v1/notebooks/{}/blobs", shared_note.id))
        .bearer_auth(&bob_tok)
        .json(&CreateNotebookBlobRequest {
            id: None,
            kind: "original".into(),
            size_bytes: 32,
            sha256_hex: "c".repeat(64),
            width: Some(16),
            height: Some(16),
            nonce_b64: B64.encode([0x78; 24]),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(
        unkeyed_create_blob.status(),
        StatusCode::FORBIDDEN,
        "channel member without current key_epoch envelope must not create blobs"
    );
    let unkeyed_dl_blob = http
        .get(format!(
            "{base}/v1/notebooks/blobs/{}/content",
            good_blob.id
        ))
        .bearer_auth(&bob_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(
        unkeyed_dl_blob.status(),
        StatusCode::FORBIDDEN,
        "channel member without current key_epoch envelope must not download blobs"
    );
    let unkeyed_del_blob = http
        .delete(format!("{base}/v1/notebooks/blobs/{}", good_blob.id))
        .bearer_auth(&bob_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(
        unkeyed_del_blob.status(),
        StatusCode::FORBIDDEN,
        "channel member without current key_epoch envelope must not delete blobs"
    );

    let unshare_resp = http
        .post(format!("{base}/v1/notebooks/{}/share", shared_note.id))
        .bearer_auth(&alice_tok)
        .json(&ShareNotebookNoteRequest {
            expected_version: cur_shared_ver,
            scope: "private".into(),
            channel_id: None,
            key_epoch: 3,
            cipher_alg: None,
            ciphertext_b64: B64.encode(b"unshared_private_valid_aead_ciphertext_tag"),
            ciphertext_nonce_b64: B64.encode([0x79; 24]),
            envelopes: vec![NotebookNoteEnvelopeDto {
                recipient_user_id: alice_id,
                key_epoch: 3,
                ephemeral_public_key_b64: B64.encode([0x7a; 32]),
                wrapped_dek_b64: B64.encode([0x7b; 48]),
                wrapped_dek_nonce_b64: B64.encode([0x7c; 24]),
            }],
        })
        .send()
        .await
        .unwrap();
    assert_eq!(unshare_resp.status(), StatusCode::OK);
    let bob_post_unshare: NotebookListResponse = http
        .get(format!(
            "{base}/v1/workspaces/{ws_id}/notebooks?include_trashed=true&since_version={}",
            bob_pre_unshare.sync_version
        ))
        .bearer_auth(&bob_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        bob_post_unshare.deleted_note_ids.contains(&shared_note.id),
        "unsharing a channel note back to private must fan out a tombstone to Bob"
    );

    // P3: >500 tombstones pagination — page 1 caps at 500 tombstones with `has_more = Some(true)`
    // and filters out notes with `sync_seq > max_tomb_seq`; page 2 delivers the rest + the newer note.
    let alice_pre_bulk: NotebookListResponse = http
        .get(format!(
            "{base}/v1/workspaces/{ws_id}/notebooks?include_trashed=true"
        ))
        .bearer_auth(&alice_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let bulk_tomb_ids: Vec<Uuid> = (0..520).map(|_| Uuid::new_v4()).collect();
    sqlx::query(
        r#"INSERT INTO notebook_note_tombstones (workspace_id, note_id, target_user_id, channel_id, sync_seq)
           SELECT $1, nid, $2, NULL, nextval('notebook_sync_seq')
           FROM unnest($3::uuid[]) WITH ORDINALITY AS t(nid, ord)
           ORDER BY t.ord ASC"#,
    )
    .bind(ws_id)
    .bind(alice_id)
    .bind(&bulk_tomb_ids)
    .execute(&tdb.pool)
    .await
    .unwrap();
    let after_tomb_note: NotebookNoteDto = http
        .post(format!("{base}/v1/workspaces/{ws_id}/notebooks"))
        .bearer_auth(&alice_tok)
        .json(&CreateNotebookNoteRequest {
            id: None,
            scope: "private".into(),
            channel_id: None,
            folder_id: None,
            is_pinned: false,
            is_starred: false,
            is_locked: false,
            key_epoch: 1,
            cipher_alg: "xchacha20poly1305-v1".into(),
            ciphertext_b64: B64.encode(b"post_520_tombstones_note_valid_aead_tag"),
            ciphertext_nonce_b64: B64.encode([0x7d; 24]),
            envelopes: vec![NotebookNoteEnvelopeDto {
                recipient_user_id: alice_id,
                key_epoch: 1,
                ephemeral_public_key_b64: B64.encode([0x7e; 32]),
                wrapped_dek_b64: B64.encode([0x7f; 48]),
                wrapped_dek_nonce_b64: B64.encode([0x80; 24]),
            }],
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let page1: NotebookListResponse = http
        .get(format!(
            "{base}/v1/workspaces/{ws_id}/notebooks?include_trashed=true&since_version={}",
            alice_pre_bulk.sync_version
        ))
        .bearer_auth(&alice_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(page1.deleted_note_ids.len(), 500);
    assert_eq!(page1.has_more, Some(true));
    assert!(
        !page1.notes.iter().any(|n| n.id == after_tomb_note.id),
        "notes with sync_seq > max_tomb_seq must be deferred to page 2 when tombstones overflow"
    );

    let page2: NotebookListResponse = http
        .get(format!(
            "{base}/v1/workspaces/{ws_id}/notebooks?include_trashed=true&since_version={}",
            page1.sync_version
        ))
        .bearer_auth(&alice_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(page2.deleted_note_ids.len(), 20);
    assert_ne!(page2.has_more, Some(true));
    assert!(
        page2.notes.iter().any(|n| n.id == after_tomb_note.id),
        "page 2 must deliver the note created after the 520 tombstones"
    );

    // M5: 30-day automatic Trash purge — trashed notes > 30 days are permanently deleted
    // with blob deletion queued + tombstone emitted, while < 30 days remain intact.
    let make_private_note = |tag: &[u8], nonce_byte: u8| {
        let http_c = http.clone();
        let url = format!("{base}/v1/workspaces/{ws_id}/notebooks");
        let tok = alice_tok.clone();
        let ct = B64.encode(tag);
        async move {
            http_c
                .post(url)
                .bearer_auth(&tok)
                .json(&CreateNotebookNoteRequest {
                    id: None,
                    scope: "private".into(),
                    channel_id: None,
                    folder_id: None,
                    is_pinned: false,
                    is_starred: false,
                    is_locked: false,
                    key_epoch: 1,
                    cipher_alg: "xchacha20poly1305-v1".into(),
                    ciphertext_b64: ct,
                    ciphertext_nonce_b64: B64.encode([nonce_byte; 24]),
                    envelopes: vec![NotebookNoteEnvelopeDto {
                        recipient_user_id: alice_id,
                        key_epoch: 1,
                        ephemeral_public_key_b64: B64.encode([nonce_byte.wrapping_add(1); 32]),
                        wrapped_dek_b64: B64.encode([nonce_byte.wrapping_add(2); 48]),
                        wrapped_dek_nonce_b64: B64.encode([nonce_byte.wrapping_add(3); 24]),
                    }],
                })
                .send()
                .await
                .unwrap()
                .json::<NotebookNoteDto>()
                .await
                .unwrap()
        }
    };
    let old_trashed = make_private_note(b"old_trashed_note_31_days_valid_aead_tag", 0x82).await;
    let recent_trashed =
        make_private_note(b"recent_trashed_note_29_days_valid_aead_tag", 0x86).await;

    // Attach a blob to `old_trashed` to verify purge enqueues storage deletion.
    let old_blob: NotebookBlobDto = http
        .post(format!("{base}/v1/notebooks/{}/blobs", old_trashed.id))
        .bearer_auth(&alice_tok)
        .json(&CreateNotebookBlobRequest {
            id: None,
            kind: "original".into(),
            size_bytes: 64,
            sha256_hex: "b".repeat(64),
            width: Some(32),
            height: Some(32),
            nonce_b64: B64.encode([0x8a; 24]),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    sqlx::query("UPDATE notebook_notes SET trashed_at = now() - interval '31 days' WHERE id = $1")
        .bind(old_trashed.id)
        .execute(&tdb.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE notebook_notes SET trashed_at = now() - interval '29 days' WHERE id = $1")
        .bind(recent_trashed.id)
        .execute(&tdb.pool)
        .await
        .unwrap();

    let pre_purge_cursor = page2.sync_version;
    let purged_count = oarchat_server::notebook::purge_expired_trashed_notes(&tdb.pool, 30)
        .await
        .unwrap();
    assert_eq!(
        purged_count, 1,
        "only the 31-day-old trashed note must be purged"
    );

    let remaining_recent: i64 =
        sqlx::query_scalar("SELECT count(*) FROM notebook_notes WHERE id = $1")
            .bind(recent_trashed.id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert_eq!(
        remaining_recent, 1,
        "29-day-old trashed note must remain in Trash"
    );

    let blob_enqueued: i64 =
        sqlx::query_scalar("SELECT count(*) FROM deleted_storage_objects WHERE object_key = $1")
            .bind(format!("nb-{}", old_blob.id))
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert_eq!(
        blob_enqueued, 1,
        "purged trashed note blob must be enqueued for storage GC"
    );

    let post_purge_sync: NotebookListResponse = http
        .get(format!(
            "{base}/v1/workspaces/{ws_id}/notebooks?include_trashed=true&since_version={pre_purge_cursor}"
        ))
        .bearer_auth(&alice_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        post_purge_sync.deleted_note_ids.contains(&old_trashed.id),
        "30-day trash purge must emit an incremental sync tombstone"
    );

    // Wave 1 #089: `notebook_notes.content_size_bytes` counts toward workspace storage quota.
    sqlx::query(
        r#"INSERT INTO workspace_quotas (workspace_id, plan_tier, storage_quota_bytes)
           VALUES ($1, 'free', 1)
           ON CONFLICT (workspace_id) DO UPDATE SET storage_quota_bytes = 1"#,
    )
    .bind(ws_id)
    .execute(&tdb.pool)
    .await
    .unwrap();
    let over_quota_create = http
        .post(format!("{base}/v1/workspaces/{ws_id}/notebooks"))
        .bearer_auth(&alice_tok)
        .json(&CreateNotebookNoteRequest {
            id: None,
            scope: "private".into(),
            channel_id: None,
            folder_id: None,
            is_pinned: false,
            is_starred: false,
            is_locked: false,
            key_epoch: 1,
            cipher_alg: "xchacha20poly1305-v1".into(),
            ciphertext_b64: B64.encode(b"over_quota_note_payload_valid_aead_tag"),
            ciphertext_nonce_b64: B64.encode([0x91; 24]),
            envelopes: vec![NotebookNoteEnvelopeDto {
                recipient_user_id: alice_id,
                key_epoch: 1,
                ephemeral_public_key_b64: B64.encode([0x92; 32]),
                wrapped_dek_b64: B64.encode([0x93; 48]),
                wrapped_dek_nonce_b64: B64.encode([0x94; 24]),
            }],
        })
        .send()
        .await
        .unwrap();
    assert_eq!(over_quota_create.status(), StatusCode::BAD_REQUEST);
    let over_quota_body: serde_json::Value = over_quota_create.json().await.unwrap();
    assert_eq!(over_quota_body["code"], "storage_quota_exceeded");

    srv.abort();
}
