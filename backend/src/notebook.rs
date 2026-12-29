use crate::db;
use crate::error::{ApiError, ApiResult};
use crate::files::{self, FileStorageLocation};
use crate::state::AppState;
use crate::storage::ByteStream;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use chrono::{DateTime, Utc};
use oarchat_protocol::notebook::{
    CreateNotebookBlobRequest, CreateNotebookFolderRequest, CreateNotebookNoteRequest,
    NotebookBlobDto, NotebookCardDto, NotebookChannelMemberKeysResponse, NotebookFolderDto,
    NotebookFoldersListResponse, NotebookListQuery, NotebookListResponse, NotebookMemberKeyDto,
    NotebookNoteDto, NotebookNoteEnvelopeDto, NotebookVaultDto, ResetNotebookVaultRequest,
    RotateNotebookPasswordRequest, SetNotebookNoteFolderRequest, SetupNotebookVaultRequest,
    ShareNotebookNoteRequest, UpdateNotebookFolderRequest, UpdateNotebookNoteRequest,
    UpdateNotebookRecoveryRequest,
};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Row, Transaction};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

pub const MAX_NOTEBOOK_CIPHERTEXT_B64_BYTES: usize = 2 * 1024 * 1024;
pub const DEMO_MAX_NOTEBOOK_CIPHERTEXT_B64_BYTES: usize = 128 * 1024;
pub const MAX_NOTEBOOK_NOTES_PER_USER_PER_WORKSPACE: i64 = 5_000;
pub const MAX_NOTEBOOK_NOTES_PER_WORKSPACE: i64 = 50_000;
pub const DEMO_MAX_NOTEBOOK_NOTES_PER_USER_PER_WORKSPACE: i64 = 50;
pub const MAX_NOTEBOOK_FOLDER_CIPHERTEXT_B64_BYTES: usize = 8 * 1024;
pub const MAX_NOTEBOOK_FOLDER_DEPTH: usize = 3;
pub const MAX_NOTEBOOK_FOLDERS_PER_WORKSPACE: i64 = 200;
pub const MAX_NOTEBOOK_BLOB_BYTES: i64 = 50 * 1024 * 1024;
const MAX_BLOBS_PER_NOTE: i64 = 200;
const MAX_PENDING_BLOBS_PER_USER: i64 = 50;
const NOTEBOOK_BLOB_PRESIGN_TTL_MINS: i64 = 15;
const MAX_NOTEBOOK_LIST_PAGE_LIMIT: i64 = 200;
const DEFAULT_NOTEBOOK_LIST_PAGE_LIMIT: i64 = 100;
const MAX_NOTEBOOK_LIST_RESPONSE_CIPHERTEXT_BYTES: usize = 8 * 1024 * 1024;
const MAX_ENVELOPES_PER_NOTE: usize = 500;
const ALLOWED_KDF_ALG: &str = "argon2id-v1";
const ALLOWED_CIPHER_ALG_V1: &str = "xchacha20poly1305-v1";
const ALLOWED_CIPHER_ALG_V2: &str = "xchacha20poly1305-v2";
const MIN_PROD_KDF_MEM_KIB: u32 = 16_384;
const MAX_KDF_MEM_KIB: u32 = 262_144;
const MIN_PROD_KDF_ITERS: u32 = 2;
const MAX_KDF_ITERS: u32 = 10;
const XCHACHA20_NONCE_BYTES: usize = 24;
const X25519_KEY_BYTES: usize = 32;
const WRAPPED_KEY32_BYTES: usize = 32 + 16; // 32-byte secret + 16-byte Poly1305 tag

fn is_allowed_cipher_alg(alg: &str) -> bool {
    matches!(alg, ALLOWED_CIPHER_ALG_V1 | ALLOWED_CIPHER_ALG_V2)
}

/// Canonical Curve25519 low-order u-coordinates (modulo 2^255 - 19).
/// Multiplying any of these points by a clamped scalar produces an all-zero
/// shared secret and MUST be rejected on both client and server.
const CURVE25519_LOW_ORDER_POINTS: [[u8; 32]; 7] = [
    // 0 (identity)
    [0u8; 32],
    // 1 (order 4)
    [
        1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0,
    ],
    // 325606250916557431795983626356110631294008115727848805560023387167927233504 (order 8)
    [
        0xe0, 0xeb, 0x7a, 0x7c, 0x3b, 0x41, 0xb8, 0xae, 0x16, 0x56, 0xe3, 0xfa, 0xf1, 0x9f, 0xc4,
        0x6a, 0xda, 0x09, 0x8d, 0xeb, 0x9c, 0x32, 0xb1, 0xfd, 0x86, 0x62, 0x05, 0x16, 0x5f, 0x49,
        0xb8, 0x00,
    ],
    // 39382357235489614581723060781553021112529911719440698176882885853963445705823 (order 8)
    [
        0x5f, 0x9c, 0x95, 0xbc, 0xa3, 0x50, 0x8c, 0x24, 0xb1, 0xd0, 0xb1, 0x55, 0x9c, 0x83, 0xef,
        0x5b, 0x04, 0x44, 0x5c, 0xc4, 0x58, 0x1c, 0x8e, 0x86, 0xd8, 0x22, 0x4e, 0xdd, 0xd0, 0x9f,
        0x11, 0x57,
    ],
    // p - 1 (order 2)
    [
        0xec, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0x7f,
    ],
    // p (0 mod p)
    [
        0xed, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0x7f,
    ],
    // p + 1 (1 mod p)
    [
        0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0x7f,
    ],
];

fn req(ok: bool, code: &'static str, msg: impl Into<String>) -> ApiResult<()> {
    if ok {
        Ok(())
    } else {
        Err(ApiError::bad_request(code, msg))
    }
}

fn is_pg_unique_violation(err: &sqlx::Error) -> bool {
    matches!(err, sqlx::Error::Database(db) if db.code().as_deref() == Some("23505"))
}

fn is_pg_fk_violation(err: &sqlx::Error) -> bool {
    matches!(err, sqlx::Error::Database(db) if db.code().as_deref() == Some("23503"))
}

/// Allocates a strictly commit-ordered `notebook_sync_seq` for `workspace_id`.
/// Acquires a per-workspace advisory transaction lock strictly AFTER all table
/// row locks so concurrent transactions can never commit out-of-order sequences
/// that incremental `since_version` sync would permanently skip.
async fn alloc_notebook_sync_seq_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
) -> ApiResult<i64> {
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtext('oarchat_nb_sync_seq'), hashtext($1::text))",
    )
    .bind(workspace_id)
    .execute(&mut **tx)
    .await?;
    let seq: i64 = sqlx::query_scalar("SELECT nextval('notebook_sync_seq')")
        .fetch_one(&mut **tx)
        .await?;
    Ok(seq)
}

/// Records per-user tombstones for a channel note (fanning out to all current
/// channel members plus any envelope recipients, optionally excluding `owner_id`)
/// so members still receive deletion tombstones even if they leave/are kicked
/// from the channel or the channel is deleted before they sync.
async fn record_channel_note_tombstones_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
    note_id: Uuid,
    channel_id: Uuid,
    include_user: Option<Uuid>,
    exclude_user: Option<Uuid>,
) -> ApiResult<()> {
    let mut recipients: Vec<Uuid> = sqlx::query_scalar(
        r#"SELECT DISTINCT uid
           FROM (
               SELECT user_id AS uid FROM channel_members WHERE channel_id = $1
               UNION
               SELECT recipient_user_id AS uid FROM notebook_note_envelopes WHERE note_id = $2
           ) u
           ORDER BY uid ASC"#,
    )
    .bind(channel_id)
    .bind(note_id)
    .fetch_all(&mut **tx)
    .await?;
    if let Some(inc) = include_user
        && !recipients.contains(&inc)
    {
        recipients.push(inc);
        recipients.sort();
    }
    if let Some(exc) = exclude_user {
        recipients.retain(|uid| *uid != exc);
    }
    if recipients.is_empty() {
        return Ok(());
    }
    // Acquire the per-workspace sync_seq advisory lock once before a single set-based insert.
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtext('oarchat_nb_sync_seq'), hashtext($1::text))",
    )
    .bind(workspace_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        r#"INSERT INTO notebook_note_tombstones (
               workspace_id, note_id, target_user_id, channel_id, sync_seq
           )
           SELECT $1, $2, t.uid, NULL, nextval('notebook_sync_seq')
           FROM unnest($3::uuid[]) WITH ORDINALITY AS t(uid, ord)
           ORDER BY t.ord ASC"#,
    )
    .bind(workspace_id)
    .bind(note_id)
    .bind(&recipients)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn record_note_tombstone_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
    note_id: Uuid,
    target_user_id: Option<Uuid>,
    channel_id: Option<Uuid>,
) -> ApiResult<i64> {
    let sync_seq = alloc_notebook_sync_seq_tx(tx, workspace_id).await?;
    sqlx::query(
        r#"INSERT INTO notebook_note_tombstones (
               workspace_id, note_id, target_user_id, channel_id, sync_seq
           ) VALUES ($1, $2, $3, $4, $5)"#,
    )
    .bind(workspace_id)
    .bind(note_id)
    .bind(target_user_id)
    .bind(channel_id)
    .bind(sync_seq)
    .execute(&mut **tx)
    .await?;
    Ok(sync_seq)
}

fn validate_b64_bytes(
    val: &str,
    max_b64_len: usize,
    min_raw_bytes: usize,
    max_raw_bytes: usize,
    code: &'static str,
) -> ApiResult<Vec<u8>> {
    let t = val.trim();
    req(
        !t.is_empty() && t.len() <= max_b64_len,
        code,
        "加密参数格式或长度无效",
    )?;
    let decoded = B64
        .decode(t)
        .map_err(|_| ApiError::bad_request(code, "无效的 Base64 编码"))?;
    req(
        decoded.len() >= min_raw_bytes && decoded.len() <= max_raw_bytes,
        code,
        "加密参数解码长度无效",
    )?;
    Ok(decoded)
}

fn validate_nonce_b64(val: &str, code: &'static str) -> ApiResult<()> {
    validate_b64_bytes(val, 64, XCHACHA20_NONCE_BYTES, XCHACHA20_NONCE_BYTES, code)?;
    Ok(())
}

fn validate_wrapped_key32_b64(val: &str, code: &'static str) -> ApiResult<()> {
    validate_b64_bytes(val, 256, WRAPPED_KEY32_BYTES, WRAPPED_KEY32_BYTES, code)?;
    Ok(())
}

pub fn is_valid_x25519_public_key_bytes(raw: &[u8]) -> bool {
    if raw.len() != X25519_KEY_BYTES {
        return false;
    }
    let mut masked = [0u8; 32];
    masked.copy_from_slice(raw);
    masked[31] &= 0x7f; // RFC 7748 masks bit 255
    !CURVE25519_LOW_ORDER_POINTS.contains(&masked)
}

pub fn compute_key_fingerprint(public_key: &[u8; 32]) -> String {
    let digest = Sha256::digest(public_key);
    format!(
        "{:02X}{:02X} · {:02X}{:02X} · {:02X}{:02X} · {:02X}{:02X}",
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7]
    )
}

fn validate_x25519_pubkey_b64(val: &str, code: &'static str) -> ApiResult<[u8; 32]> {
    let raw = validate_b64_bytes(val, 128, X25519_KEY_BYTES, X25519_KEY_BYTES, code)?;
    req(
        is_valid_x25519_public_key_bytes(&raw),
        code,
        "无效或弱阶 X25519 公钥",
    )?;
    let mut out = [0u8; 32];
    out.copy_from_slice(&raw);
    Ok(out)
}

fn validate_kdf_params(alg: &str, salt: &str, mem: u32, iters: u32, par: u32) -> ApiResult<()> {
    req(
        alg == ALLOWED_KDF_ALG,
        "unsupported_kdf",
        "不支持的密钥派生算法",
    )?;
    validate_b64_bytes(salt, 128, 16, 64, "invalid_kdf_salt")?;
    req(
        (MIN_PROD_KDF_MEM_KIB..=MAX_KDF_MEM_KIB).contains(&mem),
        "invalid_kdf_params",
        "Argon2id 内存参数超出允许范围",
    )?;
    req(
        (MIN_PROD_KDF_ITERS..=MAX_KDF_ITERS).contains(&iters),
        "invalid_kdf_params",
        "Argon2id 迭代次数超出允许范围",
    )?;
    req(
        (1..=4).contains(&par),
        "invalid_kdf_params",
        "Argon2id 并行度超出允许范围",
    )
}

fn validate_optional_recovery(
    wrapped: Option<&str>,
    nonce: Option<&str>,
) -> ApiResult<(Option<String>, Option<String>)> {
    match (wrapped, nonce) {
        (None, None) => Ok((None, None)),
        (Some(w), Some(n)) => {
            validate_wrapped_key32_b64(w, "invalid_recovery_wrap")?;
            validate_nonce_b64(n, "invalid_recovery_nonce")?;
            Ok((Some(w.trim().to_string()), Some(n.trim().to_string())))
        }
        _ => Err(ApiError::bad_request(
            "invalid_recovery_wrap",
            "恢复码密文与随机串必须成对提供或同时省略",
        )),
    }
}

fn validate_setup_request(
    req_body: &SetupNotebookVaultRequest,
) -> ApiResult<(Option<String>, Option<String>)> {
    validate_kdf_params(
        &req_body.kdf_algorithm,
        &req_body.kdf_salt_b64,
        req_body.kdf_mem_kib,
        req_body.kdf_iters,
        req_body.kdf_parallelism,
    )?;
    validate_wrapped_key32_b64(&req_body.wrapped_master_key_b64, "invalid_master_key_wrap")?;
    validate_nonce_b64(
        &req_body.wrapped_master_key_nonce_b64,
        "invalid_master_key_nonce",
    )?;
    let pub_key =
        validate_x25519_pubkey_b64(&req_body.x25519_public_key_b64, "invalid_identity_key")?;
    validate_wrapped_key32_b64(
        &req_body.wrapped_x25519_private_key_b64,
        "invalid_identity_key",
    )?;
    validate_nonce_b64(
        &req_body.wrapped_x25519_private_key_nonce_b64,
        "invalid_identity_key",
    )?;
    let expected_fp = compute_key_fingerprint(&pub_key);
    req(
        req_body.key_fingerprint.trim() == expected_fp,
        "invalid_key_fingerprint",
        "密钥指纹与公钥 SHA-256 不匹配",
    )?;
    validate_optional_recovery(
        req_body.recovery_wrapped_master_key_b64.as_deref(),
        req_body.recovery_wrapped_master_key_nonce_b64.as_deref(),
    )
}

fn validate_envelopes(
    envelopes: &[NotebookNoteEnvelopeDto],
    owner_id: Uuid,
    scope: &str,
    expected_key_epoch: i32,
) -> ApiResult<()> {
    req(
        !envelopes.is_empty() && envelopes.len() <= MAX_ENVELOPES_PER_NOTE,
        "invalid_envelopes",
        "加密信封数量无效",
    )?;
    let mut seen = HashSet::with_capacity(envelopes.len());
    let mut has_owner = false;
    for env in envelopes {
        req(
            seen.insert(env.recipient_user_id),
            "duplicate_envelope",
            "存在重复的接收者密钥信封",
        )?;
        if env.recipient_user_id == owner_id {
            has_owner = true;
        }
        validate_x25519_pubkey_b64(&env.ephemeral_public_key_b64, "invalid_envelope")?;
        validate_wrapped_key32_b64(&env.wrapped_dek_b64, "invalid_envelope")?;
        validate_nonce_b64(&env.wrapped_dek_nonce_b64, "invalid_envelope")?;
        req(
            env.key_epoch >= 1 && env.key_epoch == expected_key_epoch,
            "invalid_key_epoch",
            "信封密钥纪元与笔记不一致",
        )?;
    }
    req(
        has_owner,
        "missing_owner_envelope",
        "必须包含创建者自身的解密信封",
    )?;
    if scope == "private" {
        req(
            envelopes.len() == 1,
            "private_note_single_envelope",
            "个人私有笔记仅允许包含创建者自己的信封",
        )?;
    }
    Ok(())
}

/// Validates that every envelope recipient is an active member of the target
/// workspace (and channel for `scope == "channel"`), preventing FK 500 errors
/// and cross-tenant user UUID existence oracles.
async fn validate_envelope_recipients_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
    owner_id: Uuid,
    scope: &str,
    channel_id: Option<Uuid>,
    envelopes: &[NotebookNoteEnvelopeDto],
) -> ApiResult<()> {
    let recipient_ids: Vec<Uuid> = envelopes.iter().map(|e| e.recipient_user_id).collect();
    let valid_ids: HashSet<Uuid> = if scope == "channel" {
        let Some(ch_id) = channel_id else {
            return Err(ApiError::bad_request(
                "missing_channel_id",
                "频道共享笔记必须指定 channel_id",
            ));
        };
        let rows: Vec<Uuid> = sqlx::query_scalar(
            r#"SELECT cm.user_id
               FROM channel_members cm
               JOIN memberships m ON m.workspace_id = $1 AND m.user_id = cm.user_id
               JOIN users u ON u.id = cm.user_id
               WHERE cm.channel_id = $2
                 AND cm.user_id = ANY($3::uuid[])
                 AND m.deactivated_at IS NULL
                 AND u.deactivated_at IS NULL
                 AND u.platform_deactivated_at IS NULL"#,
        )
        .bind(workspace_id)
        .bind(ch_id)
        .bind(&recipient_ids)
        .fetch_all(&mut **tx)
        .await?;
        rows.into_iter().collect()
    } else {
        HashSet::from([owner_id])
    };
    for uid in &recipient_ids {
        if !valid_ids.contains(uid) {
            return Err(ApiError::bad_request(
                "invalid_envelope_recipient",
                "加密信封包含不属于当前频道或工作区的成员",
            ));
        }
    }
    Ok(())
}

fn map_vault_row(row: &sqlx::postgres::PgRow) -> NotebookVaultDto {
    let rec_wrap: Option<String> = row.get("recovery_wrapped_master_key_b64");
    let rec_nonce: Option<String> = row.get("recovery_wrapped_master_key_nonce_b64");
    let has_recovery_code = rec_wrap.is_some() && rec_nonce.is_some();
    NotebookVaultDto {
        user_id: row.get("user_id"),
        kdf_algorithm: row.get("kdf_algorithm"),
        kdf_salt_b64: row.get("kdf_salt_b64"),
        kdf_mem_kib: row.get::<i32, _>("kdf_mem_kib").max(0) as u32,
        kdf_iters: row.get::<i32, _>("kdf_iters").max(0) as u32,
        kdf_parallelism: row.get::<i32, _>("kdf_parallelism").max(0) as u32,
        wrapped_master_key_b64: row.get("wrapped_master_key_b64"),
        wrapped_master_key_nonce_b64: row.get("wrapped_master_key_nonce_b64"),
        recovery_wrapped_master_key_b64: rec_wrap,
        recovery_wrapped_master_key_nonce_b64: rec_nonce,
        has_recovery_code,
        x25519_public_key_b64: row.get("x25519_public_key_b64"),
        wrapped_x25519_private_key_b64: row.get("wrapped_x25519_private_key_b64"),
        wrapped_x25519_private_key_nonce_b64: row.get("wrapped_x25519_private_key_nonce_b64"),
        key_fingerprint: row.get("key_fingerprint"),
        vault_version: row.get("vault_version"),
        updated_at: row.get("updated_at"),
    }
}

pub async fn get_vault(pool: &PgPool, user_id: Uuid) -> ApiResult<Option<NotebookVaultDto>> {
    let row = sqlx::query(
        r#"SELECT user_id, kdf_algorithm, kdf_salt_b64, kdf_mem_kib, kdf_iters, kdf_parallelism,
                  wrapped_master_key_b64, wrapped_master_key_nonce_b64,
                  recovery_wrapped_master_key_b64, recovery_wrapped_master_key_nonce_b64,
                  x25519_public_key_b64, wrapped_x25519_private_key_b64,
                  wrapped_x25519_private_key_nonce_b64, key_fingerprint,
                  vault_version, updated_at
           FROM notebook_vaults
           WHERE user_id = $1"#,
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.as_ref().map(map_vault_row))
}

pub async fn setup_vault(
    pool: &PgPool,
    user_id: Uuid,
    body: &SetupNotebookVaultRequest,
) -> ApiResult<NotebookVaultDto> {
    let (rec_wrap, rec_nonce) = validate_setup_request(body)?;
    let res = sqlx::query(
        r#"INSERT INTO notebook_vaults (
               user_id, kdf_algorithm, kdf_salt_b64, kdf_mem_kib, kdf_iters, kdf_parallelism,
               wrapped_master_key_b64, wrapped_master_key_nonce_b64,
               recovery_wrapped_master_key_b64, recovery_wrapped_master_key_nonce_b64,
               x25519_public_key_b64, wrapped_x25519_private_key_b64,
               wrapped_x25519_private_key_nonce_b64, key_fingerprint, vault_version
           ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,1)
           RETURNING user_id, kdf_algorithm, kdf_salt_b64, kdf_mem_kib, kdf_iters, kdf_parallelism,
                     wrapped_master_key_b64, wrapped_master_key_nonce_b64,
                     recovery_wrapped_master_key_b64, recovery_wrapped_master_key_nonce_b64,
                     x25519_public_key_b64, wrapped_x25519_private_key_b64,
                     wrapped_x25519_private_key_nonce_b64, key_fingerprint,
                     vault_version, updated_at"#,
    )
    .bind(user_id)
    .bind(body.kdf_algorithm.trim())
    .bind(body.kdf_salt_b64.trim())
    .bind(body.kdf_mem_kib as i32)
    .bind(body.kdf_iters as i32)
    .bind(body.kdf_parallelism as i32)
    .bind(body.wrapped_master_key_b64.trim())
    .bind(body.wrapped_master_key_nonce_b64.trim())
    .bind(rec_wrap)
    .bind(rec_nonce)
    .bind(body.x25519_public_key_b64.trim())
    .bind(body.wrapped_x25519_private_key_b64.trim())
    .bind(body.wrapped_x25519_private_key_nonce_b64.trim())
    .bind(body.key_fingerprint.trim())
    .fetch_one(pool)
    .await;
    match res {
        Ok(row) => Ok(map_vault_row(&row)),
        Err(err) if is_pg_unique_violation(&err) => Err(ApiError::conflict(
            "vault_already_exists",
            "笔记本密码库已初始化，请使用修改密码或重置接口",
        )),
        Err(err) => Err(err.into()),
    }
}

pub async fn rotate_vault_password(
    pool: &PgPool,
    user_id: Uuid,
    body: &RotateNotebookPasswordRequest,
) -> ApiResult<NotebookVaultDto> {
    validate_kdf_params(
        &body.kdf_algorithm,
        &body.kdf_salt_b64,
        body.kdf_mem_kib,
        body.kdf_iters,
        body.kdf_parallelism,
    )?;
    validate_wrapped_key32_b64(&body.wrapped_master_key_b64, "invalid_master_key_wrap")?;
    validate_nonce_b64(
        &body.wrapped_master_key_nonce_b64,
        "invalid_master_key_nonce",
    )?;
    let row = sqlx::query(
        r#"UPDATE notebook_vaults
           SET kdf_algorithm = $2,
               kdf_salt_b64 = $3,
               kdf_mem_kib = $4,
               kdf_iters = $5,
               kdf_parallelism = $6,
               wrapped_master_key_b64 = $7,
               wrapped_master_key_nonce_b64 = $8,
               vault_version = vault_version + 1,
               updated_at = now()
           WHERE user_id = $1 AND vault_version = $9
           RETURNING user_id, kdf_algorithm, kdf_salt_b64, kdf_mem_kib, kdf_iters, kdf_parallelism,
                     wrapped_master_key_b64, wrapped_master_key_nonce_b64,
                     recovery_wrapped_master_key_b64, recovery_wrapped_master_key_nonce_b64,
                     x25519_public_key_b64, wrapped_x25519_private_key_b64,
                     wrapped_x25519_private_key_nonce_b64, key_fingerprint,
                     vault_version, updated_at"#,
    )
    .bind(user_id)
    .bind(body.kdf_algorithm.trim())
    .bind(body.kdf_salt_b64.trim())
    .bind(body.kdf_mem_kib as i32)
    .bind(body.kdf_iters as i32)
    .bind(body.kdf_parallelism as i32)
    .bind(body.wrapped_master_key_b64.trim())
    .bind(body.wrapped_master_key_nonce_b64.trim())
    .bind(body.expected_vault_version)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(r) => Ok(map_vault_row(&r)),
        None => Err(ApiError::conflict(
            "vault_version_conflict",
            "密码库已被其他设备更新，请刷新后重试",
        )),
    }
}

pub async fn update_vault_recovery(
    pool: &PgPool,
    user_id: Uuid,
    body: &UpdateNotebookRecoveryRequest,
) -> ApiResult<NotebookVaultDto> {
    let (rec_wrap, rec_nonce) = validate_optional_recovery(
        body.recovery_wrapped_master_key_b64.as_deref(),
        body.recovery_wrapped_master_key_nonce_b64.as_deref(),
    )?;
    let row = sqlx::query(
        r#"UPDATE notebook_vaults
           SET recovery_wrapped_master_key_b64 = $2,
               recovery_wrapped_master_key_nonce_b64 = $3,
               vault_version = vault_version + 1,
               updated_at = now()
           WHERE user_id = $1 AND vault_version = $4
           RETURNING user_id, kdf_algorithm, kdf_salt_b64, kdf_mem_kib, kdf_iters, kdf_parallelism,
                     wrapped_master_key_b64, wrapped_master_key_nonce_b64,
                     recovery_wrapped_master_key_b64, recovery_wrapped_master_key_nonce_b64,
                     x25519_public_key_b64, wrapped_x25519_private_key_b64,
                     wrapped_x25519_private_key_nonce_b64, key_fingerprint,
                     vault_version, updated_at"#,
    )
    .bind(user_id)
    .bind(rec_wrap)
    .bind(rec_nonce)
    .bind(body.expected_vault_version)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(r) => Ok(map_vault_row(&r)),
        None => Err(ApiError::conflict(
            "vault_version_conflict",
            "密码库已被其他设备更新，请刷新后重试",
        )),
    }
}

pub(crate) type BlobDeletionRow = (Uuid, String, Option<String>, Option<String>, Option<String>);

pub(crate) async fn enqueue_blobs_deletion_tx(
    tx: &mut Transaction<'_, Postgres>,
    blobs: &[BlobDeletionRow],
) -> ApiResult<()> {
    for (blob_id, object_key, backend, endpoint, bucket) in blobs {
        sqlx::query(
            r#"INSERT INTO deleted_storage_objects (
                   id, file_id, object_key, storage_backend, storage_endpoint, storage_bucket, not_before
               ) VALUES ($1, $2, $3, $4, $5, $6, now())"#,
        )
        .bind(Uuid::new_v4())
        .bind(blob_id)
        .bind(object_key)
        .bind(backend)
        .bind(endpoint)
        .bind(bucket)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

/// Enqueues all `notebook_blobs` belonging to `workspace_ids` for async storage
/// reclamation before workspace deletion/cleanup.
pub(crate) async fn enqueue_workspace_notebook_blobs_deletion_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace_ids: &[Uuid],
) -> ApiResult<usize> {
    if workspace_ids.is_empty() {
        return Ok(0);
    }
    let rows = sqlx::query(
        r#"SELECT id, object_key, storage_backend, storage_endpoint, storage_bucket
           FROM notebook_blobs
           WHERE workspace_id = ANY($1::uuid[])
           ORDER BY id
           FOR UPDATE"#,
    )
    .bind(workspace_ids)
    .fetch_all(&mut **tx)
    .await?;
    let blobs: Vec<BlobDeletionRow> = rows
        .iter()
        .map(|r| {
            (
                r.get::<Uuid, _>("id"),
                r.get::<String, _>("object_key"),
                r.get::<Option<String>, _>("storage_backend"),
                r.get::<Option<String>, _>("storage_endpoint"),
                r.get::<Option<String>, _>("storage_bucket"),
            )
        })
        .collect();
    enqueue_blobs_deletion_tx(tx, &blobs).await?;
    Ok(blobs.len())
}

/// Destructively resets a user's vault when both password and recovery code are
/// lost: deletes unreadable owned notes (enqueuing their ciphertext blobs for
/// async object-storage reclamation) and removes stale recipient envelopes, then
/// installs the freshly generated Master Key & X25519 keypair.
pub async fn reset_vault(
    pool: &PgPool,
    user_id: Uuid,
    body: &ResetNotebookVaultRequest,
) -> ApiResult<NotebookVaultDto> {
    let (rec_wrap, rec_nonce) = validate_setup_request(&body.setup)?;
    let mut tx = pool.begin().await?;

    // Serialize per-user vault reset against concurrent note/blob/folder ops in
    // canonical lock order: folder trees -> folders -> notes -> blobs.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('oarchat_nb_vault'), hashtext($1::text))")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;

    let folder_ws_ids: Vec<Uuid> = sqlx::query_scalar(
        r#"SELECT DISTINCT workspace_id
           FROM notebook_folders
           WHERE owner_id = $1
           ORDER BY workspace_id ASC"#,
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;
    for ws_id in folder_ws_ids {
        lock_owner_folder_tree_tx(&mut tx, ws_id, user_id).await?;
    }
    let _locked_folders: Vec<Uuid> = sqlx::query_scalar(
        r#"SELECT id
           FROM notebook_folders
           WHERE owner_id = $1
           ORDER BY id ASC
           FOR UPDATE"#,
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;

    let _locked_notes: Vec<Uuid> = sqlx::query_scalar(
        r#"SELECT id
           FROM notebook_notes
           WHERE owner_id = $1 AND scope = 'private'
           ORDER BY id ASC
           FOR UPDATE"#,
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;

    let blob_rows = sqlx::query(
        r#"SELECT b.id, b.object_key, b.storage_backend, b.storage_endpoint, b.storage_bucket
           FROM notebook_blobs b
           JOIN notebook_notes n ON n.id = b.note_id
           WHERE n.owner_id = $1 AND n.scope = 'private'
           ORDER BY b.id ASC
           FOR UPDATE OF b"#,
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;
    let blobs: Vec<_> = blob_rows
        .iter()
        .map(|r| {
            (
                r.get::<Uuid, _>("id"),
                r.get::<String, _>("object_key"),
                r.get::<Option<String>, _>("storage_backend"),
                r.get::<Option<String>, _>("storage_endpoint"),
                r.get::<Option<String>, _>("storage_bucket"),
            )
        })
        .collect();
    enqueue_blobs_deletion_tx(&mut tx, &blobs).await?;

    sqlx::query("DELETE FROM notebook_notes WHERE owner_id = $1 AND scope = 'private'")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM notebook_note_envelopes WHERE recipient_user_id = $1")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM notebook_folders WHERE owner_id = $1")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;

    let row = sqlx::query(
        r#"INSERT INTO notebook_vaults (
               user_id, kdf_algorithm, kdf_salt_b64, kdf_mem_kib, kdf_iters, kdf_parallelism,
               wrapped_master_key_b64, wrapped_master_key_nonce_b64,
               recovery_wrapped_master_key_b64, recovery_wrapped_master_key_nonce_b64,
               x25519_public_key_b64, wrapped_x25519_private_key_b64,
               wrapped_x25519_private_key_nonce_b64, key_fingerprint, vault_version, updated_at
           ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,1,now())
           ON CONFLICT (user_id) DO UPDATE SET
               kdf_algorithm = EXCLUDED.kdf_algorithm,
               kdf_salt_b64 = EXCLUDED.kdf_salt_b64,
               kdf_mem_kib = EXCLUDED.kdf_mem_kib,
               kdf_iters = EXCLUDED.kdf_iters,
               kdf_parallelism = EXCLUDED.kdf_parallelism,
               wrapped_master_key_b64 = EXCLUDED.wrapped_master_key_b64,
               wrapped_master_key_nonce_b64 = EXCLUDED.wrapped_master_key_nonce_b64,
               recovery_wrapped_master_key_b64 = EXCLUDED.recovery_wrapped_master_key_b64,
               recovery_wrapped_master_key_nonce_b64 = EXCLUDED.recovery_wrapped_master_key_nonce_b64,
               x25519_public_key_b64 = EXCLUDED.x25519_public_key_b64,
               wrapped_x25519_private_key_b64 = EXCLUDED.wrapped_x25519_private_key_b64,
               wrapped_x25519_private_key_nonce_b64 = EXCLUDED.wrapped_x25519_private_key_nonce_b64,
               key_fingerprint = EXCLUDED.key_fingerprint,
               vault_version = notebook_vaults.vault_version + 1,
               updated_at = now()
           RETURNING user_id, kdf_algorithm, kdf_salt_b64, kdf_mem_kib, kdf_iters, kdf_parallelism,
                     wrapped_master_key_b64, wrapped_master_key_nonce_b64,
                     recovery_wrapped_master_key_b64, recovery_wrapped_master_key_nonce_b64,
                     x25519_public_key_b64, wrapped_x25519_private_key_b64,
                     wrapped_x25519_private_key_nonce_b64, key_fingerprint,
                     vault_version, updated_at"#,
    )
    .bind(user_id)
    .bind(body.setup.kdf_algorithm.trim())
    .bind(body.setup.kdf_salt_b64.trim())
    .bind(body.setup.kdf_mem_kib as i32)
    .bind(body.setup.kdf_iters as i32)
    .bind(body.setup.kdf_parallelism as i32)
    .bind(body.setup.wrapped_master_key_b64.trim())
    .bind(body.setup.wrapped_master_key_nonce_b64.trim())
    .bind(rec_wrap)
    .bind(rec_nonce)
    .bind(body.setup.x25519_public_key_b64.trim())
    .bind(body.setup.wrapped_x25519_private_key_b64.trim())
    .bind(body.setup.wrapped_x25519_private_key_nonce_b64.trim())
    .bind(body.setup.key_fingerprint.trim())
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(map_vault_row(&row))
}

pub async fn list_channel_member_keys(
    pool: &PgPool,
    actor_id: Uuid,
    channel_id: Uuid,
) -> ApiResult<NotebookChannelMemberKeysResponse> {
    if !db::is_channel_member(pool, channel_id, actor_id).await? {
        return Err(ApiError::NotChannelMember);
    }
    let ch_kind: String = sqlx::query_scalar("SELECT kind FROM channels WHERE id = $1")
        .bind(channel_id)
        .fetch_optional(pool)
        .await?
        .ok_or(ApiError::NotChannelMember)?;
    req(
        ch_kind != "direct",
        "dm_channel_not_supported",
        "私聊会话不支持频道共享笔记",
    )?;
    let rows = sqlx::query(
        r#"SELECT u.id AS user_id,
                  u.display_name,
                  COALESCE(v.x25519_public_key_b64, '') AS x25519_public_key_b64,
                  COALESCE(v.key_fingerprint, '') AS key_fingerprint
           FROM channel_members cm
           JOIN users u ON u.id = cm.user_id
           LEFT JOIN notebook_vaults v ON v.user_id = cm.user_id
           JOIN channels c ON c.id = cm.channel_id
           JOIN memberships m ON m.workspace_id = c.workspace_id AND m.user_id = cm.user_id
           WHERE cm.channel_id = $1
             AND u.deactivated_at IS NULL
             AND u.platform_deactivated_at IS NULL
             AND m.deactivated_at IS NULL
           ORDER BY (v.user_id IS NULL) ASC, u.display_name ASC"#,
    )
    .bind(channel_id)
    .fetch_all(pool)
    .await?;

    let members = rows
        .into_iter()
        .map(|r| NotebookMemberKeyDto {
            user_id: r.get("user_id"),
            display_name: r.get("display_name"),
            x25519_public_key_b64: r.get("x25519_public_key_b64"),
            key_fingerprint: r.get("key_fingerprint"),
        })
        .collect();
    Ok(NotebookChannelMemberKeysResponse {
        channel_id,
        members,
    })
}

fn map_folder_row(r: &sqlx::postgres::PgRow) -> NotebookFolderDto {
    NotebookFolderDto {
        id: r.get("id"),
        workspace_id: r.get("workspace_id"),
        owner_id: r.get("owner_id"),
        parent_folder_id: r.get("parent_folder_id"),
        sort_order: r.get("sort_order"),
        cipher_alg: r.get("cipher_alg"),
        ciphertext_b64: r.get("ciphertext_b64"),
        ciphertext_nonce_b64: r.get("ciphertext_nonce_b64"),
        version: r.get("version"),
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
    }
}

fn map_note_row(r: &sqlx::postgres::PgRow) -> NotebookNoteDto {
    let env = match (
        r.get::<Option<Uuid>, _>("env_recipient_user_id"),
        r.get::<Option<String>, _>("env_ephemeral_public_key_b64"),
        r.get::<Option<String>, _>("env_wrapped_dek_b64"),
        r.get::<Option<String>, _>("env_wrapped_dek_nonce_b64"),
        r.get::<Option<i32>, _>("env_key_epoch"),
    ) {
        (Some(uid), Some(epk), Some(wdek), Some(wnonce), Some(epoch)) => {
            Some(NotebookNoteEnvelopeDto {
                recipient_user_id: uid,
                ephemeral_public_key_b64: epk,
                wrapped_dek_b64: wdek,
                wrapped_dek_nonce_b64: wnonce,
                key_epoch: epoch,
            })
        }
        _ => None,
    };
    NotebookNoteDto {
        id: r.get("id"),
        workspace_id: r.get("workspace_id"),
        owner_id: r.get("owner_id"),
        scope: r.get("scope"),
        channel_id: r.get("channel_id"),
        archived_channel_id: r.get("archived_channel_id"),
        folder_id: r.get("user_folder_id"),
        is_pinned: r.get("is_pinned"),
        is_starred: r.get("is_starred"),
        is_locked: r.get("is_locked"),
        key_epoch: r.get("key_epoch"),
        cipher_alg: r.get("cipher_alg"),
        ciphertext_b64: r.get("ciphertext_b64"),
        ciphertext_nonce_b64: r.get("ciphertext_nonce_b64"),
        content_size_bytes: r.get("content_size_bytes"),
        version: r.get("version"),
        trashed_at: r.get("trashed_at"),
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
        envelope: env,
        member_count: r.get("member_count"),
    }
}

/// Pure helper enforcing acyclic folder trees with at most
/// `MAX_NOTEBOOK_FOLDER_DEPTH` levels (0 = root, 1 = child, 2 = grandchild).
fn validate_folder_parent_assignment(
    parents: &HashMap<Uuid, Option<Uuid>>,
    folder_id: Option<Uuid>,
    new_parent_id: Option<Uuid>,
) -> ApiResult<()> {
    let Some(pid) = new_parent_id else {
        return Ok(());
    };
    if folder_id == Some(pid) {
        return Err(ApiError::bad_request(
            "folder_cycle",
            "不能将文件夹移动到自身下",
        ));
    }
    if !parents.contains_key(&pid) {
        return Err(ApiError::bad_request(
            "folder_not_found",
            "上级文件夹不存在",
        ));
    }
    let mut ancestor_depth = 1usize;
    let mut cur = Some(pid);
    let mut seen = HashSet::new();
    while let Some(id) = cur {
        if !seen.insert(id) {
            return Err(ApiError::bad_request(
                "folder_cycle",
                "检测到循环文件夹层级",
            ));
        }
        if folder_id == Some(id) {
            return Err(ApiError::bad_request(
                "folder_cycle",
                "不能将文件夹移动到其子文件夹下",
            ));
        }
        if let Some(Some(next_p)) = parents.get(&id) {
            ancestor_depth += 1;
            cur = Some(*next_p);
        } else {
            break;
        }
    }
    let mut subtree_height = 0usize;
    if let Some(fid) = folder_id {
        let mut frontier = vec![(fid, 0usize)];
        let mut visited = HashSet::from([fid]);
        while let Some((node, h)) = frontier.pop() {
            subtree_height = subtree_height.max(h);
            for (&child_id, &p) in parents {
                if p == Some(node) && visited.insert(child_id) {
                    frontier.push((child_id, h + 1));
                }
            }
        }
    }
    if ancestor_depth + 1 + subtree_height > MAX_NOTEBOOK_FOLDER_DEPTH {
        return Err(ApiError::bad_request(
            "folder_max_depth",
            "文件夹最多支持 3 级嵌套",
        ));
    }
    Ok(())
}

/// Lists workspace notes ordered by monotonic `sync_seq` with bounded page count
/// and ciphertext payload budget (`<= 8 MiB` per page) so `since_version`
/// incremental sync never skips newly created (`version = 1`) notes and never
/// produces unbounded ~1 GB responses.
pub async fn list_workspace_notes(
    pool: &PgPool,
    user_id: Uuid,
    workspace_id: Uuid,
    query: &NotebookListQuery,
) -> ApiResult<NotebookListResponse> {
    files::ensure_workspace_member(pool, workspace_id, user_id).await?;
    let include_trashed = query.include_trashed.unwrap_or(true);
    let since_seq = query.since_version.unwrap_or(0).max(0);
    let page_limit = query
        .limit
        .unwrap_or(DEFAULT_NOTEBOOK_LIST_PAGE_LIMIT)
        .clamp(1, MAX_NOTEBOOK_LIST_PAGE_LIMIT);

    // Run Stages 1-4 inside a single `REPEATABLE READ READ ONLY` transaction so
    // note rows, tombstones, and `sync_version` come from the exact same MVCC
    // snapshot (prevents concurrent commits between Stage 1 and Stage 3 from
    // advancing `sync_version` past unseen notes).
    let mut tx = pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await?;

    // Stage 1: Fetch lightweight metadata ONLY (zero ciphertext TOAST reads)
    // to enforce both `page_limit` and the 8 MiB ciphertext budget BEFORE
    // materializing opaque ciphertext rows in Rust memory.
    let meta_rows = sqlx::query(
        r#"SELECT n.id, n.sync_seq, n.content_size_bytes
           FROM notebook_notes n
           WHERE n.workspace_id = $1
             AND ($3 OR n.trashed_at IS NULL)
             AND n.sync_seq > $4
             AND (
                 (n.scope = 'private' AND n.owner_id = $2)
                 OR (
                     n.scope = 'channel'
                     AND n.channel_id IS NOT NULL
                     AND EXISTS (
                         SELECT 1 FROM channel_members cm
                         WHERE cm.channel_id = n.channel_id AND cm.user_id = $2
                     )
                 )
             )
           ORDER BY n.sync_seq ASC
           LIMIT $5"#,
    )
    .bind(workspace_id)
    .bind(user_id)
    .bind(include_trashed)
    .bind(since_seq)
    .bind(page_limit + 1)
    .fetch_all(&mut *tx)
    .await?;

    let mut selected_ids: Vec<Uuid> = Vec::with_capacity(meta_rows.len().min(page_limit as usize));
    let mut selected_seqs: HashMap<Uuid, i64> =
        HashMap::with_capacity(meta_rows.len().min(page_limit as usize));
    let mut accumulated_bytes = 0usize;
    let mut last_sync_seq = since_seq;
    let mut notes_has_more = false;
    for r in &meta_rows {
        if selected_ids.len() >= page_limit as usize {
            notes_has_more = true;
            break;
        }
        let approx_bytes = usize::try_from(r.get::<i64, _>("content_size_bytes").max(0))
            .unwrap_or(MAX_NOTEBOOK_CIPHERTEXT_B64_BYTES);
        if !selected_ids.is_empty()
            && accumulated_bytes.saturating_add(approx_bytes)
                > MAX_NOTEBOOK_LIST_RESPONSE_CIPHERTEXT_BYTES
        {
            notes_has_more = true;
            break;
        }
        accumulated_bytes = accumulated_bytes.saturating_add(approx_bytes);
        let nid: Uuid = r.get("id");
        let nseq: i64 = r.get("sync_seq");
        last_sync_seq = last_sync_seq.max(nseq);
        selected_ids.push(nid);
        selected_seqs.insert(nid, nseq);
    }

    // Stage 2: Load full ciphertext + envelope rows ONLY for budgeted IDs.
    let mut notes: Vec<NotebookNoteDto> = if selected_ids.is_empty() {
        Vec::new()
    } else {
        let rows = sqlx::query(
            r#"SELECT n.id, n.workspace_id, n.owner_id, n.scope, n.channel_id, n.archived_channel_id,
                      nf.folder_id AS user_folder_id,
                      n.is_pinned, n.is_starred, n.is_locked, n.key_epoch, n.cipher_alg,
                      n.ciphertext_b64, n.ciphertext_nonce_b64, n.content_size_bytes,
                      n.version, n.sync_seq, n.trashed_at, n.created_at, n.updated_at,
                      e.recipient_user_id AS env_recipient_user_id,
                      e.ephemeral_public_key_b64 AS env_ephemeral_public_key_b64,
                      e.wrapped_dek_b64 AS env_wrapped_dek_b64,
                      e.wrapped_dek_nonce_b64 AS env_wrapped_dek_nonce_b64,
                      e.key_epoch AS env_key_epoch,
                      (SELECT COUNT(*) FROM notebook_note_envelopes ne WHERE ne.note_id = n.id) AS member_count
               FROM notebook_notes n
               LEFT JOIN notebook_note_envelopes e
                 ON e.note_id = n.id AND e.recipient_user_id = $2
               LEFT JOIN notebook_note_folders nf
                 ON nf.note_id = n.id AND nf.user_id = $2
               WHERE n.id = ANY($1::uuid[])
               ORDER BY n.sync_seq ASC"#,
        )
        .bind(&selected_ids)
        .bind(user_id)
        .fetch_all(&mut *tx)
        .await?;
        rows.iter().map(map_note_row).collect()
    };

    // Stage 3: For incremental sync (`since_seq > 0`), paginate tombstones
    // (`LIMIT 501`) and cap `last_sync_seq` when tombstones overflow so no
    // tombstones or notes are ever skipped past the returned `sync_version`.
    const MAX_TOMBSTONES_PER_PAGE: usize = 500;
    let mut deleted_note_ids: Vec<Uuid> = Vec::new();
    let mut has_more = notes_has_more;
    if since_seq > 0 {
        let mut tomb_rows = sqlx::query(
            r#"SELECT t.note_id, t.sync_seq
               FROM notebook_note_tombstones t
               WHERE t.workspace_id = $1
                 AND t.sync_seq > $3
                 AND (NOT $4 OR t.sync_seq <= $5)
                 AND (
                     t.target_user_id = $2
                     OR (
                         t.channel_id IS NOT NULL
                         AND EXISTS (
                             SELECT 1 FROM channel_members cm
                             WHERE cm.channel_id = t.channel_id AND cm.user_id = $2
                         )
                     )
                 )
                 AND NOT EXISTS (
                     SELECT 1 FROM notebook_notes n
                     WHERE n.id = t.note_id
                       AND n.workspace_id = $1
                       AND (
                           (n.scope = 'private' AND n.owner_id = $2)
                           OR (
                               n.scope = 'channel'
                               AND n.channel_id IS NOT NULL
                               AND EXISTS (
                                   SELECT 1 FROM channel_members cm2
                                   WHERE cm2.channel_id = n.channel_id AND cm2.user_id = $2
                               )
                           )
                       )
                 )
               ORDER BY t.sync_seq ASC
               LIMIT $6"#,
        )
        .bind(workspace_id)
        .bind(user_id)
        .bind(since_seq)
        .bind(notes_has_more)
        .bind(last_sync_seq)
        .bind((MAX_TOMBSTONES_PER_PAGE + 1) as i64)
        .fetch_all(&mut *tx)
        .await?;

        let tomb_has_more = tomb_rows.len() > MAX_TOMBSTONES_PER_PAGE;
        if tomb_has_more {
            tomb_rows.truncate(MAX_TOMBSTONES_PER_PAGE);
        }
        let mut seen_deleted = HashSet::with_capacity(tomb_rows.len());
        let mut max_tomb_seq = since_seq;
        for tr in &tomb_rows {
            let nid: Uuid = tr.get("note_id");
            let tseq: i64 = tr.get("sync_seq");
            if seen_deleted.insert(nid) {
                deleted_note_ids.push(nid);
            }
            max_tomb_seq = max_tomb_seq.max(tseq);
        }
        if tomb_has_more {
            has_more = true;
            // Cap cursor to `max_tomb_seq` so the next page resumes right after
            // the last returned tombstone without skipping remaining tombstones,
            // and drop notes past `last_sync_seq` so they aren't redundantly sent.
            last_sync_seq = if notes_has_more {
                last_sync_seq.min(max_tomb_seq)
            } else {
                max_tomb_seq
            };
            notes.retain(|n| selected_seqs.get(&n.id).copied().unwrap_or(0) <= last_sync_seq);
        } else if !notes_has_more {
            last_sync_seq = last_sync_seq.max(max_tomb_seq);
        }
    }

    let folder_rows = sqlx::query(
        r#"SELECT id, workspace_id, owner_id, parent_folder_id, sort_order,
                  cipher_alg, ciphertext_b64, ciphertext_nonce_b64,
                  version, created_at, updated_at
           FROM notebook_folders
           WHERE workspace_id = $1 AND owner_id = $2
           ORDER BY sort_order ASC, created_at ASC
           LIMIT 250"#,
    )
    .bind(workspace_id)
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;

    let folders: Vec<NotebookFolderDto> = folder_rows.iter().map(map_folder_row).collect();
    Ok(NotebookListResponse {
        notes,
        sync_version: last_sync_seq,
        folders,
        has_more: has_more.then_some(true),
        deleted_note_ids,
    })
}

async fn fetch_note_for_user(
    tx: &mut Transaction<'_, Postgres>,
    note_id: Uuid,
    user_id: Uuid,
) -> ApiResult<NotebookNoteDto> {
    let row = sqlx::query(
        r#"SELECT n.id, n.workspace_id, n.owner_id, n.scope, n.channel_id, n.archived_channel_id,
                  nf.folder_id AS user_folder_id,
                  n.is_pinned, n.is_starred, n.is_locked, n.key_epoch, n.cipher_alg,
                  n.ciphertext_b64, n.ciphertext_nonce_b64, n.content_size_bytes,
                  n.version, n.trashed_at, n.created_at, n.updated_at,
                  e.recipient_user_id AS env_recipient_user_id,
                  e.ephemeral_public_key_b64 AS env_ephemeral_public_key_b64,
                  e.wrapped_dek_b64 AS env_wrapped_dek_b64,
                  e.wrapped_dek_nonce_b64 AS env_wrapped_dek_nonce_b64,
                  e.key_epoch AS env_key_epoch,
                  (SELECT COUNT(*) FROM notebook_note_envelopes ne WHERE ne.note_id = n.id) AS member_count
           FROM notebook_notes n
           LEFT JOIN notebook_note_envelopes e
             ON e.note_id = n.id AND e.recipient_user_id = $2
           LEFT JOIN notebook_note_folders nf
             ON nf.note_id = n.id AND nf.user_id = $2
           WHERE n.id = $1"#,
    )
    .bind(note_id)
    .bind(user_id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(ApiError::NotFound)?;
    Ok(map_note_row(&row))
}

async fn lock_owner_folder_tree_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
    owner_id: Uuid,
) -> ApiResult<()> {
    // Acquire a deterministic per-(workspace, owner) advisory lock BEFORE row
    // locks so concurrent folder mutations never deadlock (AB-BA) and cannot
    // bypass the 200-folder limit via phantom reads.
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtext('oarchat_nb_folders'), hashtext($1::text || ':' || $2::text))",
    )
    .bind(workspace_id)
    .bind(owner_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn load_owner_folder_parents_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
    owner_id: Uuid,
) -> ApiResult<HashMap<Uuid, Option<Uuid>>> {
    let rows = sqlx::query(
        r#"SELECT id, parent_folder_id
           FROM notebook_folders
           WHERE workspace_id = $1 AND owner_id = $2
           ORDER BY id ASC
           FOR UPDATE"#,
    )
    .bind(workspace_id)
    .bind(owner_id)
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            (
                r.get::<Uuid, _>("id"),
                r.get::<Option<Uuid>, _>("parent_folder_id"),
            )
        })
        .collect())
}

pub async fn list_workspace_folders(
    pool: &PgPool,
    user_id: Uuid,
    workspace_id: Uuid,
) -> ApiResult<NotebookFoldersListResponse> {
    files::ensure_workspace_member(pool, workspace_id, user_id).await?;
    let rows = sqlx::query(
        r#"SELECT id, workspace_id, owner_id, parent_folder_id, sort_order,
                  cipher_alg, ciphertext_b64, ciphertext_nonce_b64,
                  version, created_at, updated_at
           FROM notebook_folders
           WHERE workspace_id = $1 AND owner_id = $2
           ORDER BY sort_order ASC, created_at ASC
           LIMIT 250"#,
    )
    .bind(workspace_id)
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(NotebookFoldersListResponse {
        folders: rows.iter().map(map_folder_row).collect(),
    })
}

pub async fn create_folder(
    pool: &PgPool,
    user_id: Uuid,
    workspace_id: Uuid,
    body: &CreateNotebookFolderRequest,
) -> ApiResult<NotebookFolderDto> {
    req(
        is_allowed_cipher_alg(&body.cipher_alg),
        "unsupported_cipher",
        "不支持的文件夹加密算法",
    )?;
    validate_b64_bytes(
        &body.ciphertext_b64,
        MAX_NOTEBOOK_FOLDER_CIPHERTEXT_B64_BYTES,
        16,
        MAX_NOTEBOOK_FOLDER_CIPHERTEXT_B64_BYTES,
        "invalid_ciphertext",
    )?;
    validate_nonce_b64(&body.ciphertext_nonce_b64, "invalid_nonce")?;

    let mut tx = pool.begin().await?;
    db::lock_workspace_memberships(&mut tx, workspace_id, &[user_id]).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    lock_owner_folder_tree_tx(&mut tx, workspace_id, user_id).await?;

    let parents = load_owner_folder_parents_tx(&mut tx, workspace_id, user_id).await?;
    req(
        (parents.len() as i64) < MAX_NOTEBOOK_FOLDERS_PER_WORKSPACE,
        "folder_limit_reached",
        "单个工作区最多创建 200 个笔记本文件夹",
    )?;
    validate_folder_parent_assignment(&parents, None, body.parent_folder_id)?;

    let folder_id = body.id.unwrap_or_else(Uuid::new_v4);
    let res = sqlx::query(
        r#"INSERT INTO notebook_folders (
               id, workspace_id, owner_id, parent_folder_id, sort_order,
               cipher_alg, ciphertext_b64, ciphertext_nonce_b64, version
           ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,1)
           RETURNING id, workspace_id, owner_id, parent_folder_id, sort_order,
                     cipher_alg, ciphertext_b64, ciphertext_nonce_b64,
                     version, created_at, updated_at"#,
    )
    .bind(folder_id)
    .bind(workspace_id)
    .bind(user_id)
    .bind(body.parent_folder_id)
    .bind(body.sort_order)
    .bind(body.cipher_alg.as_str())
    .bind(body.ciphertext_b64.trim())
    .bind(body.ciphertext_nonce_b64.trim())
    .fetch_one(&mut *tx)
    .await;
    let row = match res {
        Ok(r) => r,
        Err(err) if is_pg_unique_violation(&err) => {
            return Err(ApiError::conflict(
                "folder_id_conflict",
                "文件夹标识已存在，请重试",
            ));
        }
        Err(err) => return Err(err.into()),
    };

    tx.commit().await?;
    Ok(map_folder_row(&row))
}

pub async fn update_folder(
    pool: &PgPool,
    user_id: Uuid,
    folder_id: Uuid,
    body: &UpdateNotebookFolderRequest,
) -> ApiResult<NotebookFolderDto> {
    if body.ciphertext_b64.is_some() != body.ciphertext_nonce_b64.is_some() {
        return Err(ApiError::bad_request(
            "invalid_ciphertext",
            "密文与随机串必须成对更新",
        ));
    }
    if let (Some(ct), Some(nonce)) = (&body.ciphertext_b64, &body.ciphertext_nonce_b64) {
        validate_b64_bytes(
            ct,
            MAX_NOTEBOOK_FOLDER_CIPHERTEXT_B64_BYTES,
            16,
            MAX_NOTEBOOK_FOLDER_CIPHERTEXT_B64_BYTES,
            "invalid_ciphertext",
        )?;
        validate_nonce_b64(nonce, "invalid_nonce")?;
    }

    let mut tx = pool.begin().await?;
    let meta = sqlx::query(
        r#"SELECT workspace_id, owner_id
           FROM notebook_folders
           WHERE id = $1"#,
    )
    .bind(folder_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;
    let workspace_id: Uuid = meta.get("workspace_id");
    let owner_id: Uuid = meta.get("owner_id");
    if owner_id != user_id {
        return Err(ApiError::forbidden("folder_forbidden", "无权修改此文件夹"));
    }
    db::lock_workspace_memberships(&mut tx, workspace_id, &[user_id]).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    lock_owner_folder_tree_tx(&mut tx, workspace_id, user_id).await?;

    let cur = sqlx::query(
        r#"SELECT parent_folder_id, version
           FROM notebook_folders
           WHERE id = $1 AND owner_id = $2
           FOR UPDATE"#,
    )
    .bind(folder_id)
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;

    let cur_parent: Option<Uuid> = cur.get("parent_folder_id");
    let cur_version: i64 = cur.get("version");
    if body.expected_version != cur_version {
        return Err(ApiError::conflict(
            "version_conflict",
            "文件夹已被其他设备更新，请刷新后重试",
        ));
    }

    let next_parent = match body.parent_folder_id {
        Some(explicit) => {
            let parents = load_owner_folder_parents_tx(&mut tx, workspace_id, user_id).await?;
            validate_folder_parent_assignment(&parents, Some(folder_id), explicit)?;
            explicit
        }
        None => cur_parent,
    };

    let row = sqlx::query(
        r#"UPDATE notebook_folders
           SET parent_folder_id = $2,
               sort_order = COALESCE($3, sort_order),
               ciphertext_b64 = COALESCE($4, ciphertext_b64),
               ciphertext_nonce_b64 = COALESCE($5, ciphertext_nonce_b64),
               version = version + 1,
               updated_at = now()
           WHERE id = $1
           RETURNING id, workspace_id, owner_id, parent_folder_id, sort_order,
                     cipher_alg, ciphertext_b64, ciphertext_nonce_b64,
                     version, created_at, updated_at"#,
    )
    .bind(folder_id)
    .bind(next_parent)
    .bind(body.sort_order)
    .bind(body.ciphertext_b64.as_deref().map(str::trim))
    .bind(body.ciphertext_nonce_b64.as_deref().map(str::trim))
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(map_folder_row(&row))
}

/// Non-destructively deletes a personal folder: promotes direct child folders
/// to the deleted folder's parent and unfiles any mapped notes (`ON DELETE
/// CASCADE` on `notebook_note_folders` leaves all notes intact in `All Notes`).
pub async fn delete_folder(pool: &PgPool, user_id: Uuid, folder_id: Uuid) -> ApiResult<Uuid> {
    let mut tx = pool.begin().await?;
    let meta = sqlx::query(
        r#"SELECT workspace_id, owner_id
           FROM notebook_folders
           WHERE id = $1"#,
    )
    .bind(folder_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;

    let workspace_id: Uuid = meta.get("workspace_id");
    let owner_id: Uuid = meta.get("owner_id");
    if owner_id != user_id {
        return Err(ApiError::forbidden("folder_forbidden", "无权删除此文件夹"));
    }
    db::lock_workspace_memberships(&mut tx, workspace_id, &[user_id]).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    lock_owner_folder_tree_tx(&mut tx, workspace_id, user_id).await?;

    let cur = sqlx::query(
        r#"SELECT parent_folder_id
           FROM notebook_folders
           WHERE id = $1 AND owner_id = $2
           FOR UPDATE"#,
    )
    .bind(folder_id)
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;
    let parent_id: Option<Uuid> = cur.get("parent_folder_id");

    // Collect notes currently filed in this folder so their `sync_seq` advances
    // when the folder mapping cascades away, keeping incremental sync accurate.
    let unfiled_note_ids: Vec<Uuid> = sqlx::query_scalar(
        r#"SELECT note_id
           FROM notebook_note_folders
           WHERE folder_id = $1 AND user_id = $2
           ORDER BY note_id ASC"#,
    )
    .bind(folder_id)
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;

    sqlx::query(
        r#"UPDATE notebook_folders
           SET parent_folder_id = $2,
               version = version + 1,
               updated_at = now()
           WHERE parent_folder_id = $1 AND owner_id = $3"#,
    )
    .bind(folder_id)
    .bind(parent_id)
    .bind(user_id)
    .execute(&mut *tx)
    .await?;

    // Lock affected `notebook_notes` in deterministic `id ASC` order BEFORE
    // `DELETE FROM notebook_folders` cascades into `notebook_note_folders`,
    // preserving global lock order (`notebook_notes -> notebook_note_folders`)
    // against concurrent `delete_note_forever`.
    let locked_notes: Vec<Uuid> = if unfiled_note_ids.is_empty() {
        Vec::new()
    } else {
        sqlx::query_scalar(
            r#"SELECT id
               FROM notebook_notes
               WHERE id = ANY($1::uuid[])
               ORDER BY id ASC
               FOR UPDATE"#,
        )
        .bind(&unfiled_note_ids)
        .fetch_all(&mut *tx)
        .await?
    };

    sqlx::query("DELETE FROM notebook_folders WHERE id = $1 AND owner_id = $2")
        .bind(folder_id)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;

    if !locked_notes.is_empty() {
        let _ = alloc_notebook_sync_seq_tx(&mut tx, workspace_id).await?;
        sqlx::query(
            r#"UPDATE notebook_notes
               SET sync_seq = nextval('notebook_sync_seq')
               WHERE id = ANY($1::uuid[])"#,
        )
        .bind(&locked_notes)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;
    Ok(workspace_id)
}

/// Assigns or clears the calling user's personal folder for a readable note
/// (works identically for both private notes and channel-shared notes).
pub async fn set_note_folder(
    pool: &PgPool,
    user_id: Uuid,
    note_id: Uuid,
    body: &SetNotebookNoteFolderRequest,
) -> ApiResult<NotebookNoteDto> {
    let mut tx = pool.begin().await?;
    // Non-locking peek of immutable workspace_id to preserve canonical lock order:
    // memberships -> folder_tree -> notebook_folders -> notebook_notes -> sync_seq.
    let workspace_id: Uuid =
        sqlx::query_scalar("SELECT workspace_id FROM notebook_notes WHERE id = $1")
            .bind(note_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(ApiError::NotFound)?;

    db::lock_workspace_memberships(&mut tx, workspace_id, &[user_id]).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;

    if let Some(fid) = body.folder_id {
        lock_owner_folder_tree_tx(&mut tx, workspace_id, user_id).await?;
        let owned_folder: Option<Uuid> = sqlx::query_scalar(
            r#"SELECT id FROM notebook_folders
               WHERE id = $1 AND workspace_id = $2 AND owner_id = $3
               FOR SHARE"#,
        )
        .bind(fid)
        .bind(workspace_id)
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await?;
        if owned_folder.is_none() {
            return Err(ApiError::bad_request(
                "folder_not_found",
                "目标文件夹不存在或无权限",
            ));
        }
    }

    let row = sqlx::query(
        r#"SELECT workspace_id, owner_id, scope, channel_id
           FROM notebook_notes
           WHERE id = $1
           FOR UPDATE"#,
    )
    .bind(note_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;

    let owner_id: Uuid = row.get("owner_id");
    let scope: String = row.get("scope");
    let channel_id: Option<Uuid> = row.get("channel_id");

    // Enforce channel membership on ALL channel notes, including original owner
    // who may have been removed from the channel.
    let can_read = if scope == "channel" {
        match channel_id {
            Some(ch_id) => db::lock_channel_membership_access(&mut tx, ch_id, user_id)
                .await
                .is_ok(),
            None => false,
        }
    } else {
        owner_id == user_id
    };
    if !can_read {
        return Err(ApiError::forbidden("notebook_forbidden", "无权归类此笔记"));
    }

    match body.folder_id {
        Some(fid) => {
            let res = sqlx::query(
                r#"INSERT INTO notebook_note_folders (workspace_id, user_id, note_id, folder_id, updated_at)
                   VALUES ($1, $2, $3, $4, now())
                   ON CONFLICT (user_id, note_id) DO UPDATE SET
                       folder_id = EXCLUDED.folder_id,
                       updated_at = now()"#,
            )
            .bind(workspace_id)
            .bind(user_id)
            .bind(note_id)
            .bind(fid)
            .execute(&mut *tx)
            .await;
            if let Err(err) = res {
                if is_pg_fk_violation(&err) {
                    return Err(ApiError::bad_request(
                        "folder_not_found",
                        "目标文件夹或笔记已不存在",
                    ));
                }
                return Err(err.into());
            }
        }
        None => {
            sqlx::query("DELETE FROM notebook_note_folders WHERE user_id = $1 AND note_id = $2")
                .bind(user_id)
                .bind(note_id)
                .execute(&mut *tx)
                .await?;
        }
    }

    let sync_seq = alloc_notebook_sync_seq_tx(&mut tx, workspace_id).await?;
    sqlx::query("UPDATE notebook_notes SET sync_seq = $2 WHERE id = $1")
        .bind(note_id)
        .bind(sync_seq)
        .execute(&mut *tx)
        .await?;

    let dto = fetch_note_for_user(&mut tx, note_id, user_id).await?;
    tx.commit().await?;
    Ok(dto)
}

async fn upsert_envelopes_tx(
    tx: &mut Transaction<'_, Postgres>,
    note_id: Uuid,
    envelopes: &[NotebookNoteEnvelopeDto],
) -> ApiResult<()> {
    sqlx::query("DELETE FROM notebook_note_envelopes WHERE note_id = $1")
        .bind(note_id)
        .execute(&mut **tx)
        .await?;
    for env in envelopes {
        sqlx::query(
            r#"INSERT INTO notebook_note_envelopes (
                   note_id, recipient_user_id, ephemeral_public_key_b64,
                   wrapped_dek_b64, wrapped_dek_nonce_b64, key_epoch, updated_at
               ) VALUES ($1, $2, $3, $4, $5, $6, now())"#,
        )
        .bind(note_id)
        .bind(env.recipient_user_id)
        .bind(env.ephemeral_public_key_b64.trim())
        .bind(env.wrapped_dek_b64.trim())
        .bind(env.wrapped_dek_nonce_b64.trim())
        .bind(env.key_epoch)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

async fn validate_channel_scope_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
    actor_id: Uuid,
    scope: &str,
    channel_id: Option<Uuid>,
) -> ApiResult<()> {
    match scope {
        "private" => req(
            channel_id.is_none(),
            "invalid_scope",
            "个人私有笔记不能绑定频道",
        ),
        "channel" => {
            let ch_id = channel_id.ok_or_else(|| {
                ApiError::bad_request("missing_channel_id", "频道共享笔记必须指定 channel_id")
            })?;
            let (ch_ws, _) = db::lock_channel_membership_access(tx, ch_id, actor_id).await?;
            req(
                ch_ws == workspace_id,
                "channel_workspace_mismatch",
                "频道不属于当前工作区",
            )?;
            // Acquire `FOR KEY SHARE` on `channels` BEFORE taking `sync_seq`
            // so FK checks on INSERT/UPDATE never invert against `channels` locks,
            // and reject DM channels (`kind == 'direct'`) from channel notebook scope.
            let ch_kind: String =
                sqlx::query_scalar("SELECT kind FROM channels WHERE id = $1 FOR KEY SHARE")
                    .bind(ch_id)
                    .fetch_optional(&mut **tx)
                    .await?
                    .ok_or(ApiError::NotChannelMember)?;
            req(
                ch_kind != "direct",
                "dm_channel_not_supported",
                "私聊会话不支持频道共享笔记",
            )?;
            Ok(())
        }
        _ => Err(ApiError::bad_request("invalid_scope", "无效的笔记作用域")),
    }
}

pub async fn create_note(
    state: &AppState,
    user_id: Uuid,
    workspace_id: Uuid,
    body: &CreateNotebookNoteRequest,
) -> ApiResult<NotebookNoteDto> {
    req(
        is_allowed_cipher_alg(&body.cipher_alg),
        "unsupported_cipher",
        "不支持的笔记加密算法",
    )?;
    let max_ct_bytes = if state.demo_sandbox_mode {
        DEMO_MAX_NOTEBOOK_CIPHERTEXT_B64_BYTES
    } else {
        MAX_NOTEBOOK_CIPHERTEXT_B64_BYTES
    };
    let ct_trimmed = body.ciphertext_b64.trim();
    validate_b64_bytes(
        ct_trimmed,
        max_ct_bytes,
        16,
        max_ct_bytes,
        "invalid_ciphertext",
    )?;
    validate_nonce_b64(&body.ciphertext_nonce_b64, "invalid_nonce")?;
    req(body.key_epoch >= 1, "invalid_key_epoch", "密钥纪元无效")?;
    validate_envelopes(&body.envelopes, user_id, &body.scope, body.key_epoch)?;

    // Lock-free membership pre-check BEFORE taking the workspace quota lock so
    // non-members cannot amplify locks or probe another workspace's quota.
    files::ensure_workspace_member(&state.db, workspace_id, user_id).await?;

    let size_bytes = ct_trimmed.len() as i64;
    let snap = state.runtime.load();
    let mut tx = state.db.begin().await?;
    // Canonical lock order: workspaces (FOR NO KEY UPDATE) -> memberships ->
    // channels -> notebook_folders -> oarchat_nb_sync_seq.
    files::lock_workspace_for_storage_quota_tx(&mut tx, workspace_id).await?;
    files::check_storage_delta_within_quota_tx(
        &mut tx,
        workspace_id,
        size_bytes,
        &snap.plans,
        max_ct_bytes as i64,
        snap.billing.extra_storage_pack_gb,
    )
    .await?;
    db::lock_workspace_memberships(&mut tx, workspace_id, &[user_id]).await?;

    let (user_note_count, ws_note_count): (i64, i64) = sqlx::query_as(
        r#"SELECT count(*) FILTER (WHERE owner_id = $2)::bigint,
                  count(*)::bigint
           FROM notebook_notes
           WHERE workspace_id = $1"#,
    )
    .bind(workspace_id)
    .bind(user_id)
    .fetch_one(&mut *tx)
    .await?;
    let user_note_cap = if state.demo_sandbox_mode {
        DEMO_MAX_NOTEBOOK_NOTES_PER_USER_PER_WORKSPACE
    } else {
        MAX_NOTEBOOK_NOTES_PER_USER_PER_WORKSPACE
    };
    if user_note_count >= user_note_cap {
        return Err(ApiError::bad_request(
            "notebook_note_limit_reached",
            "当前工作区个人加密笔记数量已达上限",
        ));
    }
    if ws_note_count >= MAX_NOTEBOOK_NOTES_PER_WORKSPACE {
        return Err(ApiError::bad_request(
            "notebook_note_limit_reached",
            "当前工作区加密笔记总数已达上限",
        ));
    }

    validate_channel_scope_tx(&mut tx, workspace_id, user_id, &body.scope, body.channel_id).await?;
    validate_envelope_recipients_tx(
        &mut tx,
        workspace_id,
        user_id,
        &body.scope,
        body.channel_id,
        &body.envelopes,
    )
    .await?;

    if let Some(fid) = body.folder_id {
        lock_owner_folder_tree_tx(&mut tx, workspace_id, user_id).await?;
        let owned_folder: Option<Uuid> = sqlx::query_scalar(
            r#"SELECT id FROM notebook_folders
               WHERE id = $1 AND workspace_id = $2 AND owner_id = $3
               FOR SHARE"#,
        )
        .bind(fid)
        .bind(workspace_id)
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await?;
        if owned_folder.is_none() {
            return Err(ApiError::bad_request(
                "folder_not_found",
                "目标文件夹不存在或无权限",
            ));
        }
    }

    let note_id = body.id.unwrap_or_else(Uuid::new_v4);
    let sync_seq = alloc_notebook_sync_seq_tx(&mut tx, workspace_id).await?;
    let ins = sqlx::query(
        r#"INSERT INTO notebook_notes (
               id, workspace_id, owner_id, scope, channel_id,
               is_pinned, is_starred, is_locked, key_epoch, cipher_alg,
               ciphertext_b64, ciphertext_nonce_b64, content_size_bytes, version, sync_seq
           ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,1,$14)"#,
    )
    .bind(note_id)
    .bind(workspace_id)
    .bind(user_id)
    .bind(body.scope.as_str())
    .bind(body.channel_id)
    .bind(body.is_pinned)
    .bind(body.is_starred)
    .bind(body.is_locked)
    .bind(body.key_epoch)
    .bind(body.cipher_alg.as_str())
    .bind(ct_trimmed)
    .bind(body.ciphertext_nonce_b64.trim())
    .bind(size_bytes)
    .bind(sync_seq)
    .execute(&mut *tx)
    .await;
    if let Err(err) = ins {
        if is_pg_unique_violation(&err) {
            return Err(ApiError::conflict(
                "note_id_conflict",
                "笔记标识已存在，请重试",
            ));
        }
        return Err(err.into());
    }

    upsert_envelopes_tx(&mut tx, note_id, &body.envelopes).await?;
    if let Some(fid) = body.folder_id {
        let res = sqlx::query(
            r#"INSERT INTO notebook_note_folders (workspace_id, user_id, note_id, folder_id, updated_at)
               VALUES ($1, $2, $3, $4, now())
               ON CONFLICT (user_id, note_id) DO UPDATE SET
                   folder_id = EXCLUDED.folder_id,
                   updated_at = now()"#,
        )
        .bind(workspace_id)
        .bind(user_id)
        .bind(note_id)
        .bind(fid)
        .execute(&mut *tx)
        .await;
        if let Err(err) = res {
            if is_pg_fk_violation(&err) {
                return Err(ApiError::bad_request(
                    "folder_not_found",
                    "目标文件夹不存在或无权限",
                ));
            }
            return Err(err.into());
        }
    }
    let dto = fetch_note_for_user(&mut tx, note_id, user_id).await?;
    tx.commit().await?;
    Ok(dto)
}

async fn assert_note_write_access_tx(
    tx: &mut Transaction<'_, Postgres>,
    note_id: Uuid,
    user_id: Uuid,
    owner_only: bool,
) -> ApiResult<(
    Uuid,
    Uuid,
    String,
    Option<Uuid>,
    i32,
    i64,
    Option<DateTime<Utc>>,
)> {
    assert_note_write_access_with_channels_tx(tx, note_id, user_id, owner_only, None).await
}

async fn assert_note_write_access_with_channels_tx(
    tx: &mut Transaction<'_, Postgres>,
    note_id: Uuid,
    user_id: Uuid,
    owner_only: bool,
    extra_channel_id: Option<Uuid>,
) -> ApiResult<(
    Uuid,
    Uuid,
    String,
    Option<Uuid>,
    i32,
    i64,
    Option<DateTime<Utc>>,
)> {
    // Non-locking peek of workspace_id and channel_id so locks strictly follow
    // canonical order: workspaces -> memberships -> channels -> notebook_notes.
    let peek: (Uuid, Option<Uuid>) =
        sqlx::query_as("SELECT workspace_id, channel_id FROM notebook_notes WHERE id = $1")
            .bind(note_id)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or(ApiError::NotFound)?;
    let (peek_ws_id, peek_ch_id) = peek;

    db::lock_workspace_memberships(tx, peek_ws_id, &[user_id]).await?;

    let mut ch_ids: Vec<Uuid> = [peek_ch_id, extra_channel_id]
        .into_iter()
        .flatten()
        .collect();
    ch_ids.sort();
    ch_ids.dedup();
    if !ch_ids.is_empty() {
        sqlx::query(
            "SELECT id FROM channels WHERE id = ANY($1::uuid[]) ORDER BY id ASC FOR KEY SHARE",
        )
        .bind(&ch_ids)
        .fetch_all(&mut **tx)
        .await?;
    }

    let row = sqlx::query(
        r#"SELECT workspace_id, owner_id, scope, channel_id, key_epoch, version, trashed_at
           FROM notebook_notes
           WHERE id = $1
           FOR UPDATE"#,
    )
    .bind(note_id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(ApiError::NotFound)?;

    let workspace_id: Uuid = row.get("workspace_id");
    let owner_id: Uuid = row.get("owner_id");
    let scope: String = row.get("scope");
    let channel_id: Option<Uuid> = row.get("channel_id");
    let key_epoch: i32 = row.get("key_epoch");
    let version: i64 = row.get("version");
    let trashed_at: Option<DateTime<Utc>> = row.get("trashed_at");

    if scope == "channel" {
        // Channel notes require active channel membership for ALL users,
        // including the original owner (who may have been removed from the channel).
        let Some(ch_id) = channel_id else {
            return Err(ApiError::forbidden(
                "notebook_forbidden",
                "无权操作此加密笔记",
            ));
        };
        db::lock_channel_membership_access(tx, ch_id, user_id)
            .await
            .map_err(|_| ApiError::forbidden("notebook_forbidden", "无权操作此加密笔记"))?;
        if owner_only && owner_id != user_id {
            return Err(ApiError::forbidden(
                "notebook_forbidden",
                "无权操作此加密笔记",
            ));
        }
        // Collaborative writes by non-owners MUST prove possession of a valid
        // decryption envelope for the note's current `key_epoch`. Without this,
        // newly joined or vault-reset channel members could overwrite ciphertext
        // or delete/spam blobs on notes they cannot decrypt.
        if !owner_only && user_id != owner_id {
            let has_envelope: bool = sqlx::query_scalar(
                r#"SELECT EXISTS (
                       SELECT 1 FROM notebook_note_envelopes
                       WHERE note_id = $1 AND recipient_user_id = $2 AND key_epoch = $3
                   )"#,
            )
            .bind(note_id)
            .bind(user_id)
            .bind(key_epoch)
            .fetch_one(&mut **tx)
            .await?;
            if !has_envelope {
                return Err(ApiError::forbidden(
                    "notebook_forbidden",
                    "无权操作此加密笔记",
                ));
            }
        }
    } else if owner_id != user_id {
        return Err(ApiError::forbidden(
            "notebook_forbidden",
            "无权操作此加密笔记",
        ));
    }
    Ok((
        workspace_id,
        owner_id,
        scope,
        channel_id,
        key_epoch,
        version,
        trashed_at,
    ))
}

pub async fn update_note(
    state: &AppState,
    user_id: Uuid,
    note_id: Uuid,
    body: &UpdateNotebookNoteRequest,
) -> ApiResult<NotebookNoteDto> {
    let max_ct_bytes = if state.demo_sandbox_mode {
        DEMO_MAX_NOTEBOOK_CIPHERTEXT_B64_BYTES
    } else {
        MAX_NOTEBOOK_CIPHERTEXT_B64_BYTES
    };
    let validated_ct = if let Some(ref ct) = body.ciphertext_b64 {
        let ct_trimmed = ct.trim();
        validate_b64_bytes(
            ct_trimmed,
            max_ct_bytes,
            16,
            max_ct_bytes,
            "invalid_ciphertext",
        )?;
        let nonce = body.ciphertext_nonce_b64.as_deref().ok_or_else(|| {
            ApiError::bad_request("invalid_nonce", "更新密文时必须提供新的随机串")
        })?;
        validate_nonce_b64(nonce, "invalid_nonce")?;
        Some((ct_trimmed, nonce.trim()))
    } else if body.ciphertext_nonce_b64.is_some() {
        return Err(ApiError::bad_request(
            "invalid_ciphertext",
            "更新随机串时必须同时提供密文",
        ));
    } else {
        None
    };

    // If ciphertext is being updated, acquire the workspace quota lock FIRST in
    // canonical lock order (workspaces FOR NO KEY UPDATE -> memberships ->
    // channels -> notebook_notes) after a lock-free membership pre-check.
    let peek_ws_for_quota = if validated_ct.is_some() {
        let peek_ws: Uuid =
            sqlx::query_scalar("SELECT workspace_id FROM notebook_notes WHERE id = $1")
                .bind(note_id)
                .fetch_optional(&state.db)
                .await?
                .ok_or(ApiError::NotFound)?;
        files::ensure_workspace_member(&state.db, peek_ws, user_id).await?;
        Some(peek_ws)
    } else {
        None
    };

    let snap = state.runtime.load();
    let mut tx = state.db.begin().await?;
    if let Some(peek_ws) = peek_ws_for_quota {
        files::lock_workspace_for_storage_quota_tx(&mut tx, peek_ws).await?;
    }
    let (workspace_id, owner_id, scope, channel_id, current_epoch, current_ver, trashed_at) =
        assert_note_write_access_tx(&mut tx, note_id, user_id, false).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;

    if trashed_at.is_some() {
        return Err(ApiError::bad_request(
            "notebook_trashed",
            "废纸篓中的加密笔记为只读，请先恢复后再编辑",
        ));
    }
    if current_ver != body.expected_version {
        return Err(ApiError::conflict(
            "notebook_version_conflict",
            "此笔记已被其他设备或成员更新，请同步最新版本",
        ));
    }

    if let Some(ref alg) = body.cipher_alg {
        req(
            is_allowed_cipher_alg(alg),
            "unsupported_cipher",
            "不支持的笔记加密算法",
        )?;
        req(
            body.ciphertext_b64.is_some() && body.envelopes.is_some(),
            "invalid_key_epoch",
            "更新加密算法时必须同步更新密文与全部信封",
        )?;
    }

    // Security invariant (P0 #6): Non-owner collaborators MUST NEVER be allowed
    // to alter DEK envelopes, key_epoch, cipher_alg, or single-note lock state.
    if user_id != owner_id
        && (body.envelopes.is_some()
            || body.key_epoch.is_some()
            || body.is_locked.is_some()
            || body.cipher_alg.is_some())
    {
        return Err(ApiError::forbidden(
            "notebook_owner_only",
            "仅笔记创建者可修改加密信封、密钥纪元或单篇锁",
        ));
    }

    let next_epoch = match body.key_epoch {
        Some(ep) => {
            req(
                ep >= 1 && ep >= current_epoch,
                "invalid_key_epoch",
                "密钥纪元不能降级或小于 1",
            )?;
            if ep > current_epoch {
                req(
                    body.ciphertext_b64.is_some() && body.envelopes.is_some(),
                    "invalid_key_epoch",
                    "提升密钥纪元时必须同步更新密文与全部信封",
                )?;
            }
            ep
        }
        None => current_epoch,
    };

    if body.is_locked.is_some() && body.ciphertext_b64.is_none() {
        // Note AAD binds `is_locked`; client must re-encrypt ciphertext with the
        // updated AAD whenever modifying `is_locked` so AEAD remains verifiable.
        return Err(ApiError::bad_request(
            "reencrypt_required",
            "修改单篇锁状态时必须重新加密密文",
        ));
    }

    if let Some((ct_trimmed, nonce_trimmed)) = validated_ct {
        let size_bytes = ct_trimmed.len() as i64;
        let prev_size_bytes: i64 =
            sqlx::query_scalar("SELECT content_size_bytes FROM notebook_notes WHERE id = $1")
                .bind(note_id)
                .fetch_one(&mut *tx)
                .await?;
        let delta_bytes = size_bytes.saturating_sub(prev_size_bytes);
        if delta_bytes > 0 {
            files::check_storage_delta_within_quota_tx(
                &mut tx,
                workspace_id,
                delta_bytes,
                &snap.plans,
                max_ct_bytes as i64,
                snap.billing.extra_storage_pack_gb,
            )
            .await?;
        }
        let clear_archived_ch =
            scope == "private" && next_epoch > current_epoch && body.envelopes.is_some();
        sqlx::query(
            r#"UPDATE notebook_notes
               SET ciphertext_b64 = $2,
                   ciphertext_nonce_b64 = $3,
                   content_size_bytes = $4,
                   key_epoch = $5,
                   cipher_alg = COALESCE($6, cipher_alg),
                   archived_channel_id = CASE WHEN $7 THEN NULL ELSE archived_channel_id END
               WHERE id = $1"#,
        )
        .bind(note_id)
        .bind(ct_trimmed)
        .bind(nonce_trimmed)
        .bind(size_bytes)
        .bind(next_epoch)
        .bind(body.cipher_alg.as_deref())
        .bind(clear_archived_ch)
        .execute(&mut *tx)
        .await?;
    }

    if let Some(ref envs) = body.envelopes {
        validate_envelopes(envs, owner_id, &scope, next_epoch)?;
        validate_envelope_recipients_tx(&mut tx, workspace_id, owner_id, &scope, channel_id, envs)
            .await?;
        upsert_envelopes_tx(&mut tx, note_id, envs).await?;
    }

    let sync_seq = alloc_notebook_sync_seq_tx(&mut tx, workspace_id).await?;
    sqlx::query(
        r#"UPDATE notebook_notes
           SET is_pinned = COALESCE($2, is_pinned),
               is_starred = COALESCE($3, is_starred),
               is_locked = COALESCE($4, is_locked),
               version = version + 1,
               sync_seq = $5,
               updated_at = now()
           WHERE id = $1"#,
    )
    .bind(note_id)
    .bind(body.is_pinned)
    .bind(body.is_starred)
    .bind(body.is_locked)
    .bind(sync_seq)
    .execute(&mut *tx)
    .await?;

    let dto = fetch_note_for_user(&mut tx, note_id, user_id).await?;
    tx.commit().await?;
    Ok(dto)
}

/// Shares/unshares a note across private/channel scope, returning
/// `(updated_note, previous_channel_id, suppressed_user_ids)` so callers can
/// emit `notebook.note_deleted` to the former channel while suppressing the
/// owner and any collaborators who retain access in the target channel.
pub async fn share_note(
    state: &AppState,
    user_id: Uuid,
    note_id: Uuid,
    body: &ShareNotebookNoteRequest,
) -> ApiResult<(NotebookNoteDto, Option<Uuid>, Vec<Uuid>)> {
    let max_ct_bytes = if state.demo_sandbox_mode {
        DEMO_MAX_NOTEBOOK_CIPHERTEXT_B64_BYTES
    } else {
        MAX_NOTEBOOK_CIPHERTEXT_B64_BYTES
    };
    let ct_trimmed = body.ciphertext_b64.trim();
    validate_b64_bytes(
        ct_trimmed,
        max_ct_bytes,
        16,
        max_ct_bytes,
        "invalid_ciphertext",
    )?;
    validate_nonce_b64(&body.ciphertext_nonce_b64, "invalid_nonce")?;
    req(body.key_epoch >= 1, "invalid_key_epoch", "密钥纪元无效")?;
    if let Some(ref alg) = body.cipher_alg {
        req(
            is_allowed_cipher_alg(alg),
            "unsupported_cipher",
            "不支持的笔记加密算法",
        )?;
    }

    let peek_ws: Uuid = sqlx::query_scalar("SELECT workspace_id FROM notebook_notes WHERE id = $1")
        .bind(note_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or(ApiError::NotFound)?;
    files::ensure_workspace_member(&state.db, peek_ws, user_id).await?;

    let snap = state.runtime.load();
    let mut tx = state.db.begin().await?;
    files::lock_workspace_for_storage_quota_tx(&mut tx, peek_ws).await?;
    let (workspace_id, owner_id, old_scope, old_ch, current_epoch, current_ver, trashed_at) =
        assert_note_write_access_with_channels_tx(&mut tx, note_id, user_id, true, body.channel_id)
            .await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;

    if trashed_at.is_some() {
        return Err(ApiError::bad_request(
            "notebook_trashed",
            "废纸篓中的加密笔记不可修改共享权限",
        ));
    }
    if current_ver != body.expected_version {
        return Err(ApiError::conflict(
            "notebook_version_conflict",
            "此笔记已被更新，请同步后重试",
        ));
    }
    let revoking_channel =
        old_scope == "channel" && (body.scope != "channel" || body.channel_id != old_ch);
    if revoking_channel {
        req(
            body.key_epoch > current_epoch,
            "key_epoch_rotation_required",
            "取消共享或更换频道时必须轮换密钥纪元",
        )?;
    } else {
        req(
            body.key_epoch >= current_epoch,
            "invalid_key_epoch",
            "共享操作不能降级密钥纪元",
        )?;
    }

    validate_channel_scope_tx(&mut tx, workspace_id, user_id, &body.scope, body.channel_id).await?;
    validate_envelopes(&body.envelopes, owner_id, &body.scope, body.key_epoch)?;
    validate_envelope_recipients_tx(
        &mut tx,
        workspace_id,
        owner_id,
        &body.scope,
        body.channel_id,
        &body.envelopes,
    )
    .await?;

    let size_bytes = ct_trimmed.len() as i64;
    let prev_size_bytes: i64 =
        sqlx::query_scalar("SELECT content_size_bytes FROM notebook_notes WHERE id = $1")
            .bind(note_id)
            .fetch_one(&mut *tx)
            .await?;
    let delta_bytes = size_bytes.saturating_sub(prev_size_bytes);
    if delta_bytes > 0 {
        files::check_storage_delta_within_quota_tx(
            &mut tx,
            workspace_id,
            delta_bytes,
            &snap.plans,
            max_ct_bytes as i64,
            snap.billing.extra_storage_pack_gb,
        )
        .await?;
    }

    let sync_seq = alloc_notebook_sync_seq_tx(&mut tx, workspace_id).await?;
    sqlx::query(
        r#"UPDATE notebook_notes
           SET scope = $2,
               channel_id = $3,
               archived_channel_id = NULL,
               key_epoch = $4,
               cipher_alg = COALESCE($9, cipher_alg),
               ciphertext_b64 = $5,
               ciphertext_nonce_b64 = $6,
               content_size_bytes = $7,
               version = version + 1,
               sync_seq = $8,
               updated_at = now()
           WHERE id = $1"#,
    )
    .bind(note_id)
    .bind(body.scope.as_str())
    .bind(body.channel_id)
    .bind(body.key_epoch)
    .bind(ct_trimmed)
    .bind(body.ciphertext_nonce_b64.trim())
    .bind(size_bytes)
    .bind(sync_seq)
    .bind(body.cipher_alg.as_deref())
    .execute(&mut *tx)
    .await?;

    let mut suppressed_user_ids = Vec::new();
    if revoking_channel && let Some(prev_ch) = old_ch {
        // Collect users who still retain access to this note (always the owner;
        // plus active members of the target channel when migrating channels) so
        // the `notebook.note_deleted` WS broadcast on `prev_ch` suppresses them
        // and never wipes their local cache or kicks them out of the editor.
        let mut retained: HashSet<Uuid> = HashSet::new();
        retained.insert(owner_id);
        if body.scope == "channel"
            && let Some(new_ch) = body.channel_id
        {
            let target_members: Vec<Uuid> = sqlx::query_scalar(
                r#"SELECT DISTINCT cm.user_id
                   FROM channel_members cm
                   JOIN memberships m
                     ON m.workspace_id = $1
                    AND m.user_id = cm.user_id
                    AND m.deactivated_at IS NULL
                   WHERE cm.channel_id = $2"#,
            )
            .bind(workspace_id)
            .bind(new_ch)
            .fetch_all(&mut *tx)
            .await?;
            retained.extend(target_members);
        }
        suppressed_user_ids = retained.into_iter().collect();
        suppressed_user_ids.sort();

        // Fan out per-user tombstones BEFORE removing old envelopes so former
        // channel members and envelope holders still receive the revocation
        // even if they leave the channel or the channel is later deleted.
        record_channel_note_tombstones_tx(
            &mut tx,
            workspace_id,
            note_id,
            prev_ch,
            None,
            Some(owner_id),
        )
        .await?;
    }
    upsert_envelopes_tx(&mut tx, note_id, &body.envelopes).await?;
    let dto = fetch_note_for_user(&mut tx, note_id, user_id).await?;
    tx.commit().await?;
    Ok((dto, old_ch, suppressed_user_ids))
}

pub async fn set_note_trashed(
    pool: &PgPool,
    user_id: Uuid,
    note_id: Uuid,
    trash: bool,
) -> ApiResult<NotebookNoteDto> {
    let mut tx = pool.begin().await?;
    let (workspace_id, _owner, _scope, _ch, _epoch, _ver, _trashed) =
        assert_note_write_access_tx(&mut tx, note_id, user_id, true).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;

    let sync_seq = alloc_notebook_sync_seq_tx(&mut tx, workspace_id).await?;
    sqlx::query(
        r#"UPDATE notebook_notes
           SET trashed_at = CASE WHEN $2 THEN now() ELSE NULL END,
               version = version + 1,
               sync_seq = $3,
               updated_at = now()
           WHERE id = $1"#,
    )
    .bind(note_id)
    .bind(trash)
    .bind(sync_seq)
    .execute(&mut *tx)
    .await?;

    let dto = fetch_note_for_user(&mut tx, note_id, user_id).await?;
    tx.commit().await?;
    Ok(dto)
}

pub async fn delete_note_forever(
    pool: &PgPool,
    user_id: Uuid,
    note_id: Uuid,
) -> ApiResult<(Uuid, Option<Uuid>, Uuid)> {
    let mut tx = pool.begin().await?;
    let (workspace_id, owner_id, _scope, channel_id, _epoch, _ver, _trashed) =
        assert_note_write_access_tx(&mut tx, note_id, user_id, true).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;

    let blob_rows = sqlx::query(
        r#"SELECT id, object_key, storage_backend, storage_endpoint, storage_bucket
           FROM notebook_blobs
           WHERE note_id = $1
           ORDER BY id ASC
           FOR UPDATE"#,
    )
    .bind(note_id)
    .fetch_all(&mut *tx)
    .await?;
    let blobs: Vec<_> = blob_rows
        .iter()
        .map(|r| {
            (
                r.get::<Uuid, _>("id"),
                r.get::<String, _>("object_key"),
                r.get::<Option<String>, _>("storage_backend"),
                r.get::<Option<String>, _>("storage_endpoint"),
                r.get::<Option<String>, _>("storage_bucket"),
            )
        })
        .collect();
    enqueue_blobs_deletion_tx(&mut tx, &blobs).await?;

    if let Some(ch_id) = channel_id {
        record_channel_note_tombstones_tx(
            &mut tx,
            workspace_id,
            note_id,
            ch_id,
            Some(owner_id),
            None,
        )
        .await?;
    } else {
        record_note_tombstone_tx(&mut tx, workspace_id, note_id, Some(owner_id), None).await?;
    }

    sqlx::query("DELETE FROM notebook_notes WHERE id = $1")
        .bind(note_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok((workspace_id, channel_id, owner_id))
}

/// Permanently purges notes that have remained in Trash longer than
/// `retention_days` (default 30 days, matching UI copy), enqueueing their
/// encrypted blobs for storage reclamation and recording incremental-sync
/// tombstones in bounded batches with deterministic lock order (`notebook_notes`
/// -> `notebook_blobs` -> `oarchat_nb_sync_seq`).
pub async fn purge_expired_trashed_notes(pool: &PgPool, retention_days: i32) -> ApiResult<usize> {
    let days = retention_days.max(1);
    let mut tx = pool.begin().await?;
    let rows = sqlx::query(
        r#"SELECT id, workspace_id, owner_id, channel_id
           FROM notebook_notes
           WHERE trashed_at IS NOT NULL
             AND trashed_at < now() - make_interval(days => $1)
           ORDER BY id ASC
           LIMIT 100
           FOR UPDATE SKIP LOCKED"#,
    )
    .bind(days)
    .fetch_all(&mut *tx)
    .await?;
    if rows.is_empty() {
        tx.commit().await?;
        return Ok(0);
    }

    let mut note_ids = Vec::with_capacity(rows.len());
    let mut targets: Vec<(Uuid, Uuid, Uuid, Option<Uuid>)> = Vec::with_capacity(rows.len());
    for r in &rows {
        let nid: Uuid = r.get("id");
        note_ids.push(nid);
        targets.push((
            r.get("workspace_id"),
            nid,
            r.get("owner_id"),
            r.get("channel_id"),
        ));
    }

    let blob_rows = sqlx::query(
        r#"SELECT id, object_key, storage_backend, storage_endpoint, storage_bucket
           FROM notebook_blobs
           WHERE note_id = ANY($1::uuid[])
           ORDER BY id ASC
           FOR UPDATE"#,
    )
    .bind(&note_ids)
    .fetch_all(&mut *tx)
    .await?;
    let blobs: Vec<BlobDeletionRow> = blob_rows
        .iter()
        .map(|r| {
            (
                r.get("id"),
                r.get("object_key"),
                r.get("storage_backend"),
                r.get("storage_endpoint"),
                r.get("storage_bucket"),
            )
        })
        .collect();
    enqueue_blobs_deletion_tx(&mut tx, &blobs).await?;

    // Acquire per-workspace sync_seq advisory locks in deterministic `workspace_id ASC`
    // order before recording tombstones so multi-workspace sweeps never AB-BA deadlock.
    targets.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    for (ws_id, nid, owner_id, ch_id) in &targets {
        if let Some(cid) = ch_id {
            record_channel_note_tombstones_tx(&mut tx, *ws_id, *nid, *cid, Some(*owner_id), None)
                .await?;
        } else {
            record_note_tombstone_tx(&mut tx, *ws_id, *nid, Some(*owner_id), None).await?;
        }
    }

    let deleted = sqlx::query("DELETE FROM notebook_notes WHERE id = ANY($1::uuid[])")
        .bind(&note_ids)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    tx.commit().await?;
    Ok(usize::try_from(deleted).unwrap_or(0))
}

pub async fn create_blob(
    state: &AppState,
    user_id: Uuid,
    note_id: Uuid,
    loc: &FileStorageLocation,
    body: &CreateNotebookBlobRequest,
) -> ApiResult<NotebookBlobDto> {
    req(
        matches!(body.kind.as_str(), "original" | "thumbnail"),
        "invalid_blob_kind",
        "图片分片类型必须是 original 或 thumbnail",
    )?;
    req(
        body.size_bytes > 0 && body.size_bytes <= MAX_NOTEBOOK_BLOB_BYTES,
        "blob_too_large",
        "加密图片密文不能超过 50 MB",
    )?;
    req(
        body.sha256_hex.len() == 64 && body.sha256_hex.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid_sha256",
        "SHA-256 校验和格式无效",
    )?;
    if let Some(w) = body.width {
        req(
            w > 0 && w <= 65_536,
            "invalid_blob_dimensions",
            "图片宽度无效",
        )?;
    }
    if let Some(h) = body.height {
        req(
            h > 0 && h <= 65_536,
            "invalid_blob_dimensions",
            "图片高度无效",
        )?;
    }
    validate_nonce_b64(&body.nonce_b64, "invalid_nonce")?;

    let snap = state.runtime.load();
    let max_file_bytes = (snap.storage.max_file_size_mb * 1024 * 1024).min(MAX_NOTEBOOK_BLOB_BYTES);

    // Lock-free authorization pre-check BEFORE `enforce_quotas_tx` and workspace
    // advisory lock so unauthorized/cross-tenant callers cannot amplify locks
    // or probe another workspace's quota/frozen status.
    let precheck = sqlx::query(
        r#"SELECT n.workspace_id, n.owner_id, n.scope, n.channel_id, n.trashed_at,
                  EXISTS (
                      SELECT 1 FROM memberships m
                      JOIN workspaces w ON w.id = m.workspace_id
                      WHERE m.workspace_id = n.workspace_id
                        AND m.user_id = $2
                        AND m.deactivated_at IS NULL
                        AND w.suspended_at IS NULL
                  ) AS is_ws_member,
                  (n.scope = 'channel' AND n.channel_id IS NOT NULL AND EXISTS (
                      SELECT 1 FROM channel_members cm
                      WHERE cm.channel_id = n.channel_id AND cm.user_id = $2
                  ) AND (n.owner_id = $2 OR EXISTS (
                      SELECT 1 FROM notebook_note_envelopes e
                      WHERE e.note_id = n.id
                        AND e.recipient_user_id = $2
                        AND e.key_epoch = n.key_epoch
                  ))) AS is_ch_member
           FROM notebook_notes n
           WHERE n.id = $1"#,
    )
    .bind(note_id)
    .bind(user_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(ApiError::NotFound)?;

    if !precheck.get::<bool, _>("is_ws_member") {
        return Err(ApiError::Forbidden);
    }
    let pre_scope: String = precheck.get("scope");
    let pre_owner: Uuid = precheck.get("owner_id");
    let pre_allowed = if pre_scope == "channel" {
        precheck.get::<bool, _>("is_ch_member")
    } else {
        pre_owner == user_id
    };
    if !pre_allowed {
        return Err(ApiError::forbidden(
            "notebook_forbidden",
            "无权操作此加密笔记",
        ));
    }
    if precheck
        .get::<Option<DateTime<Utc>>, _>("trashed_at")
        .is_some()
    {
        return Err(ApiError::bad_request(
            "notebook_trashed",
            "废纸篓中的笔记不可上传图片",
        ));
    }
    let peek_ws_id: Uuid = precheck.get("workspace_id");

    let mut tx = state.db.begin().await?;
    // Canonical lock order: workspaces (`enforce_quotas_tx`) -> advisory lock ->
    // memberships -> channels -> notebook_notes -> notebook_blobs.
    files::enforce_quotas_tx(
        &mut tx,
        peek_ws_id,
        body.size_bytes,
        &snap.plans,
        max_file_bytes,
        snap.billing.extra_storage_pack_gb,
    )
    .await?;

    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('oarchat_nb_blob_ws'), hashtext($1::text))")
        .bind(peek_ws_id)
        .execute(&mut *tx)
        .await?;

    let (workspace_id, _owner, _scope, _ch, _epoch, _ver, trashed_at) =
        assert_note_write_access_tx(&mut tx, note_id, user_id, false).await?;
    if trashed_at.is_some() {
        return Err(ApiError::bad_request(
            "notebook_trashed",
            "废纸篓中的笔记不可上传图片",
        ));
    }

    let active_members: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM memberships WHERE workspace_id = $1 AND deactivated_at IS NULL",
    )
    .bind(workspace_id)
    .fetch_one(&mut *tx)
    .await?;
    let ws_pending_cap = active_members.saturating_mul(50).clamp(200, 2000);
    let (pending_user, pending_ws): (i64, i64) = sqlx::query_as(
        r#"SELECT count(*) FILTER (WHERE uploader_id = $2)::bigint,
                  count(*)::bigint
           FROM notebook_blobs
           WHERE workspace_id = $1
             AND uploaded_at IS NULL
             AND presign_expires_at > now()"#,
    )
    .bind(workspace_id)
    .bind(user_id)
    .fetch_one(&mut *tx)
    .await?;
    if pending_user >= MAX_PENDING_BLOBS_PER_USER {
        return Err(ApiError::bad_request(
            "too_many_pending_uploads",
            "待上传加密图片数量过多，请先完成或等待过期后再试",
        ));
    }
    if pending_ws >= ws_pending_cap {
        return Err(ApiError::bad_request(
            "too_many_pending_uploads",
            "当前工作区待上传加密图片过多，请稍后再试",
        ));
    }
    let note_blobs: i64 = sqlx::query_scalar(
        r#"SELECT count(*)::bigint
           FROM notebook_blobs
           WHERE note_id = $1
             AND (uploaded_at IS NOT NULL OR presign_expires_at > now())"#,
    )
    .bind(note_id)
    .fetch_one(&mut *tx)
    .await?;
    if note_blobs >= MAX_BLOBS_PER_NOTE {
        return Err(ApiError::bad_request(
            "too_many_note_blobs",
            "单篇笔记关联的加密图片数量已达上限",
        ));
    }

    let blob_id = body.id.unwrap_or_else(Uuid::new_v4);
    let object_key = format!("nb-{blob_id}");
    let res = sqlx::query(
        r#"INSERT INTO notebook_blobs (
               id, note_id, workspace_id, uploader_id, kind, object_key,
               storage_backend, storage_endpoint, storage_bucket,
               size_bytes, sha256_hex, width, height, nonce_b64, presign_expires_at
           ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14, now() + make_interval(mins => $15))
           RETURNING created_at"#,
    )
    .bind(blob_id)
    .bind(note_id)
    .bind(workspace_id)
    .bind(user_id)
    .bind(body.kind.as_str())
    .bind(&object_key)
    .bind(&loc.backend)
    .bind(&loc.endpoint)
    .bind(&loc.bucket)
    .bind(body.size_bytes)
    .bind(body.sha256_hex.to_ascii_lowercase())
    .bind(body.width)
    .bind(body.height)
    .bind(body.nonce_b64.trim())
    .bind(NOTEBOOK_BLOB_PRESIGN_TTL_MINS as i32)
    .fetch_one(&mut *tx)
    .await;
    let row = match res {
        Ok(r) => r,
        Err(err) if is_pg_unique_violation(&err) => {
            return Err(ApiError::conflict(
                "blob_id_conflict",
                "图片分片标识已存在，请重试",
            ));
        }
        Err(err) => return Err(err.into()),
    };
    let created_at: DateTime<Utc> = row.get("created_at");
    tx.commit().await?;

    Ok(NotebookBlobDto {
        id: blob_id,
        note_id,
        workspace_id,
        kind: body.kind.clone(),
        size_bytes: body.size_bytes,
        sha256_hex: body.sha256_hex.to_ascii_lowercase(),
        width: body.width,
        height: body.height,
        nonce_b64: body.nonce_b64.trim().to_string(),
        upload_url: format!("/v1/notebooks/blobs/{blob_id}/content"),
        uploaded_at: None,
        created_at,
    })
}

/// Authorized upload lease returned BEFORE reading a single byte of the
/// HTTP request body, preventing unauthenticated OOM DoS, post-removal writes,
/// and concurrent retry object clobbering/deletion.
pub struct PreparedBlobUpload {
    pub id: Uuid,
    pub note_id: Uuid,
    pub workspace_id: Uuid,
    pub kind: String,
    pub upload_lease: Uuid,
    pub object_key: String,
    pub superseded_object_key: Option<String>,
    pub storage_location: FileStorageLocation,
    pub size_bytes: i64,
    pub sha256_hex: String,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub nonce_b64: String,
    pub remaining_presign_secs: i64,
    pub created_at: DateTime<Utc>,
}

pub async fn prepare_blob_upload(
    state: &AppState,
    user_id: Uuid,
    blob_id: Uuid,
) -> ApiResult<PreparedBlobUpload> {
    let mut tx = state.db.begin().await?;
    // Non-locking peek so locks follow canonical order:
    // memberships -> notebook_notes -> notebook_blobs.
    let peek = sqlx::query(
        r#"SELECT note_id, uploader_id
           FROM notebook_blobs
           WHERE id = $1"#,
    )
    .bind(blob_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;

    let peek_uploader_id: Uuid = peek.get("uploader_id");
    if peek_uploader_id != user_id {
        return Err(ApiError::forbidden(
            "blob_forbidden",
            "无权上传此加密图片分片",
        ));
    }
    let note_id: Uuid = peek.get("note_id");
    let (workspace_id, _owner, _scope, _ch, _epoch, _ver, trashed_at) =
        assert_note_write_access_tx(&mut tx, note_id, user_id, false).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    if trashed_at.is_some() {
        return Err(ApiError::bad_request(
            "notebook_trashed",
            "废纸篓中的笔记不可上传图片",
        ));
    }

    let row = sqlx::query(
        r#"SELECT b.id, b.note_id, b.workspace_id, b.uploader_id, b.kind, b.object_key,
                  b.storage_backend, b.storage_endpoint, b.storage_bucket,
                  b.size_bytes, b.sha256_hex, b.width, b.height, b.nonce_b64,
                  b.uploaded_at, b.upload_started_at, b.upload_lease,
                  b.presign_expires_at, b.created_at, now() AS db_now
           FROM notebook_blobs b
           WHERE b.id = $1 AND b.note_id = $2
           FOR UPDATE"#,
    )
    .bind(blob_id)
    .bind(note_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;

    let uploader_id: Uuid = row.get("uploader_id");
    if uploader_id != user_id {
        return Err(ApiError::forbidden(
            "blob_forbidden",
            "无权上传此加密图片分片",
        ));
    }
    if row.get::<Option<DateTime<Utc>>, _>("uploaded_at").is_some() {
        return Err(ApiError::conflict(
            "blob_already_uploaded",
            "加密图片分片已上传，禁止覆盖",
        ));
    }
    let presign_expires_at: DateTime<Utc> = row.get("presign_expires_at");
    let db_now: DateTime<Utc> = row.get("db_now");
    if presign_expires_at <= db_now {
        return Err(ApiError::bad_request(
            "upload_expired",
            "加密图片上传会话已过期，请重新发起上传",
        ));
    }
    if let Some(started_at) = row.get::<Option<DateTime<Utc>>, _>("upload_started_at")
        && started_at > db_now - chrono::Duration::minutes(5)
    {
        return Err(ApiError::conflict(
            "upload_in_progress",
            "加密图片分片正在上传中，请稍候",
        ));
    }

    let prev_key: String = row.get("object_key");
    let prev_lease: Option<Uuid> = row.get("upload_lease");
    let lease = Uuid::new_v4();
    let new_object_key = format!("nb-{blob_id}-{lease}");
    let storage_location = FileStorageLocation {
        backend: row.get("storage_backend"),
        endpoint: row.get("storage_endpoint"),
        bucket: row.get("storage_bucket"),
    };

    sqlx::query(
        r#"UPDATE notebook_blobs
           SET upload_started_at = now(),
               upload_lease = $2,
               object_key = $3
           WHERE id = $1 AND uploaded_at IS NULL"#,
    )
    .bind(blob_id)
    .bind(lease)
    .bind(&new_object_key)
    .execute(&mut *tx)
    .await?;

    let superseded_object_key = if prev_key != new_object_key
        && (prev_lease.is_some() || prev_key != format!("nb-{blob_id}"))
    {
        let del_row: BlobDeletionRow = (
            blob_id,
            prev_key.clone(),
            storage_location.backend.clone(),
            storage_location.endpoint.clone(),
            storage_location.bucket.clone(),
        );
        enqueue_blobs_deletion_tx(&mut tx, &[del_row]).await?;
        Some(prev_key)
    } else {
        None
    };

    tx.commit().await?;

    Ok(PreparedBlobUpload {
        id: row.get("id"),
        note_id,
        workspace_id,
        kind: row.get("kind"),
        upload_lease: lease,
        object_key: new_object_key,
        superseded_object_key,
        storage_location,
        size_bytes: row.get("size_bytes"),
        sha256_hex: row.get("sha256_hex"),
        width: row.get("width"),
        height: row.get("height"),
        nonce_b64: row.get("nonce_b64"),
        remaining_presign_secs: (presign_expires_at - db_now).num_seconds().clamp(1, 900),
        created_at: row.get("created_at"),
    })
}

pub async fn release_blob_upload(pool: &PgPool, blob_id: Uuid, lease: Uuid) -> ApiResult<bool> {
    let res = sqlx::query(
        "UPDATE notebook_blobs SET upload_started_at = NULL, upload_lease = NULL WHERE id = $1 AND upload_lease = $2 AND uploaded_at IS NULL",
    )
    .bind(blob_id)
    .bind(lease)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() == 1)
}

/// Returns `true` when `(blob_id, object_key)` is NOT committed in `notebook_blobs`
/// (either still uncommitted, taken over by another lease, or already deleted).
pub async fn is_blob_object_uncommitted(
    pool: &PgPool,
    blob_id: Uuid,
    object_key: &str,
) -> ApiResult<bool> {
    let committed: bool = sqlx::query_scalar(
        r#"SELECT EXISTS (
               SELECT 1 FROM notebook_blobs
               WHERE id = $1 AND object_key = $2 AND uploaded_at IS NOT NULL
           )"#,
    )
    .bind(blob_id)
    .bind(object_key)
    .fetch_one(pool)
    .await?;
    Ok(!committed)
}

pub async fn heartbeat_blob_upload_lease(
    pool: &PgPool,
    blob_id: Uuid,
    lease: Uuid,
) -> ApiResult<bool> {
    let alive: Option<i32> = sqlx::query_scalar(
        "UPDATE notebook_blobs SET upload_started_at = now() WHERE id = $1 AND upload_lease = $2 AND uploaded_at IS NULL RETURNING 1",
    )
    .bind(blob_id)
    .bind(lease)
    .fetch_optional(pool)
    .await?;
    Ok(alive.is_some())
}

pub async fn finish_blob_upload(
    state: &AppState,
    user_id: Uuid,
    prep: &PreparedBlobUpload,
) -> ApiResult<NotebookBlobDto> {
    let mut tx = state.db.begin().await?;
    // Re-verify membership, channel access, billing writability, and trash
    // status inside the committing transaction to prevent TOCTOU bypasses.
    let (workspace_id, _owner, _scope, _ch, _epoch, _ver, trashed_at) =
        assert_note_write_access_tx(&mut tx, prep.note_id, user_id, false).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    if trashed_at.is_some() {
        return Err(ApiError::bad_request(
            "notebook_trashed",
            "废纸篓中的笔记不可上传图片",
        ));
    }

    let uploaded_at: Option<DateTime<Utc>> = sqlx::query_scalar(
        r#"UPDATE notebook_blobs
           SET uploaded_at = now(),
               upload_started_at = NULL,
               upload_lease = NULL
           WHERE id = $1
             AND note_id = $2
             AND uploader_id = $3
             AND upload_lease = $4
             AND object_key = $5
             AND uploaded_at IS NULL
             AND presign_expires_at > now()
           RETURNING uploaded_at"#,
    )
    .bind(prep.id)
    .bind(prep.note_id)
    .bind(user_id)
    .bind(prep.upload_lease)
    .bind(&prep.object_key)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(uploaded_at) = uploaded_at else {
        let _ = tx.rollback().await;
        // Lease expired, presign expired, row was deleted, or superseded by a
        // later lease — caller cleans up ONLY `prep.object_key` (unique to this lease).
        return Err(ApiError::conflict(
            "blob_upload_race",
            "图片分片上传租约已过期或已失效，请重新上传",
        ));
    };

    tx.commit().await?;

    Ok(NotebookBlobDto {
        id: prep.id,
        note_id: prep.note_id,
        workspace_id: prep.workspace_id,
        kind: prep.kind.clone(),
        size_bytes: prep.size_bytes,
        sha256_hex: prep.sha256_hex.clone(),
        width: prep.width,
        height: prep.height,
        nonce_b64: prep.nonce_b64.clone(),
        upload_url: format!("/v1/notebooks/blobs/{}/content", prep.id),
        uploaded_at: Some(uploaded_at),
        created_at: prep.created_at,
    })
}

pub async fn download_blob_stream(
    state: &AppState,
    user_id: Uuid,
    blob_id: Uuid,
) -> ApiResult<(ByteStream, i64)> {
    let row = sqlx::query(
        r#"SELECT b.object_key, b.size_bytes, b.storage_backend, b.storage_endpoint, b.storage_bucket,
                  b.uploaded_at, n.id AS note_id, n.workspace_id, n.owner_id, n.scope, n.channel_id, n.key_epoch
           FROM notebook_blobs b
           JOIN notebook_notes n ON n.id = b.note_id
           WHERE b.id = $1"#,
    )
    .bind(blob_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(ApiError::NotFound)?;

    let note_id: Uuid = row.get("note_id");
    let workspace_id: Uuid = row.get("workspace_id");
    files::ensure_workspace_member(&state.db, workspace_id, user_id).await?;
    let owner_id: Uuid = row.get("owner_id");
    let scope: String = row.get("scope");
    let channel_id: Option<Uuid> = row.get("channel_id");
    let key_epoch: i32 = row.get("key_epoch");
    // Enforce channel membership AND current key_epoch envelope possession on
    // channel notes so unkeyed/newly-joined/vault-reset members cannot fetch blobs.
    let allowed = if scope == "channel" {
        match channel_id {
            Some(ch_id) if db::is_channel_member(&state.db, ch_id, user_id).await? => {
                sqlx::query_scalar::<_, bool>(
                    r#"SELECT EXISTS (
                           SELECT 1 FROM notebook_note_envelopes
                           WHERE note_id = $1 AND recipient_user_id = $2 AND key_epoch = $3
                       )"#,
                )
                .bind(note_id)
                .bind(user_id)
                .bind(key_epoch)
                .fetch_one(&state.db)
                .await?
            }
            _ => false,
        }
    } else {
        owner_id == user_id
    };
    if !allowed {
        return Err(ApiError::forbidden(
            "blob_forbidden",
            "无权下载此加密图片分片",
        ));
    }
    if row.get::<Option<DateTime<Utc>>, _>("uploaded_at").is_none() {
        return Err(ApiError::NotFound);
    }

    let loc = FileStorageLocation {
        backend: row.get("storage_backend"),
        endpoint: row.get("storage_endpoint"),
        bucket: row.get("storage_bucket"),
    };
    let object_key: String = row.get("object_key");
    let size_bytes: i64 = row.get("size_bytes");
    let storage = state.resolve_storage_for_location(&loc).await?;
    let stream = storage.get_stream(&object_key).await.map_err(|error| {
        tracing::warn!(%blob_id, %object_key, ?error, "notebook blob object unavailable");
        ApiError::NotFound
    })?;
    Ok((stream, size_bytes))
}

/// Deletes an unused encrypted image blob from a note and enqueues its object
/// storage payload for immediate reclamation (called when removing an image block).
pub async fn delete_blob(pool: &PgPool, user_id: Uuid, blob_id: Uuid) -> ApiResult<()> {
    let mut tx = pool.begin().await?;
    // Non-locking peek of note_id so locks follow canonical order:
    // memberships -> notebook_notes -> notebook_blobs (eliminating AB-BA deadlock
    // with `delete_note_forever`).
    let note_id: Uuid = sqlx::query_scalar("SELECT note_id FROM notebook_blobs WHERE id = $1")
        .bind(blob_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ApiError::NotFound)?;

    let (workspace_id, _owner, _scope, _ch, _epoch, _ver, trashed_at) =
        assert_note_write_access_tx(&mut tx, note_id, user_id, false).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    if trashed_at.is_some() {
        return Err(ApiError::bad_request(
            "notebook_trashed",
            "废纸篓中的笔记不可修改图片分片",
        ));
    }

    let row = sqlx::query(
        r#"SELECT id, note_id, object_key, storage_backend, storage_endpoint, storage_bucket
           FROM notebook_blobs
           WHERE id = $1 AND note_id = $2
           FOR UPDATE"#,
    )
    .bind(blob_id)
    .bind(note_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;

    let del_row: BlobDeletionRow = (
        row.get("id"),
        row.get("object_key"),
        row.get("storage_backend"),
        row.get("storage_endpoint"),
        row.get("storage_bucket"),
    );
    enqueue_blobs_deletion_tx(&mut tx, &[del_row]).await?;
    sqlx::query("DELETE FROM notebook_blobs WHERE id = $1")
        .bind(blob_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// Validates a `notebook_card` attached to a channel chat message so attackers
/// cannot forge cross-workspace/private note cards, probe note existence, or
/// inject future/invalid key epochs.
pub async fn validate_notebook_card_for_channel(
    pool: &PgPool,
    user_id: Uuid,
    channel_id: Uuid,
    card: &NotebookCardDto,
) -> ApiResult<()> {
    // Check channel membership FIRST before touching `notebook_notes` so
    // non-members cannot probe note existence across workspaces.
    if !db::is_channel_member(pool, channel_id, user_id).await? {
        return Err(ApiError::NotChannelMember);
    }
    req(
        card.scope == "channel",
        "invalid_notebook_card",
        "仅频道共享笔记允许发送到频道卡片",
    )?;
    req(
        card.key_epoch >= 1,
        "invalid_notebook_card",
        "笔记卡片密钥纪元无效",
    )?;
    let row = sqlx::query(
        r#"SELECT n.key_epoch, c.workspace_id AS ch_ws
           FROM notebook_notes n
           JOIN channels c ON c.id = $2
           WHERE n.id = $1
             AND n.workspace_id = c.workspace_id
             AND n.scope = 'channel'
             AND n.channel_id = $2
             AND n.trashed_at IS NULL"#,
    )
    .bind(card.note_id)
    .bind(channel_id)
    .fetch_optional(pool)
    .await?;

    let Some(row) = row else {
        // Uniform error for non-existent, private, cross-workspace, other-channel,
        // or trashed notes to eliminate any cross-tenant existence oracle.
        return Err(ApiError::bad_request(
            "invalid_notebook_card",
            "关联的加密笔记不存在或未共享到此频道",
        ));
    };

    let ch_ws: Uuid = row.get("ch_ws");
    let note_key_epoch: i32 = row.get("key_epoch");
    if card.workspace_id != ch_ws || card.key_epoch > note_key_epoch {
        return Err(ApiError::bad_request(
            "invalid_notebook_card",
            "关联的加密笔记不存在或未共享到此频道",
        ));
    }
    Ok(())
}

/// Returns all active `notebook_blobs.object_key` values so startup LocalStorage
/// unreferenced-object GC never deletes live encrypted notebook image blobs.
pub async fn active_notebook_object_keys(pool: &PgPool) -> ApiResult<Vec<String>> {
    let keys: Vec<String> = sqlx::query_scalar("SELECT object_key FROM notebook_blobs")
        .fetch_all(pool)
        .await?;
    Ok(keys)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_pk_b64() -> String {
        let mut k = [0u8; 32];
        k[0] = 9; // Curve25519 basepoint u = 9
        B64.encode(k)
    }

    fn valid_wrapped_key_b64() -> String {
        B64.encode([0x42u8; WRAPPED_KEY32_BYTES])
    }

    fn valid_nonce_b64() -> String {
        B64.encode([0x11u8; XCHACHA20_NONCE_BYTES])
    }

    fn sample_env(uid: Uuid) -> NotebookNoteEnvelopeDto {
        NotebookNoteEnvelopeDto {
            recipient_user_id: uid,
            ephemeral_public_key_b64: valid_pk_b64(),
            wrapped_dek_b64: valid_wrapped_key_b64(),
            wrapped_dek_nonce_b64: valid_nonce_b64(),
            key_epoch: 1,
        }
    }

    #[test]
    fn optional_recovery_requires_both_or_neither() {
        assert!(validate_optional_recovery(None, None).is_ok());
        assert!(
            validate_optional_recovery(Some(&valid_wrapped_key_b64()), Some(&valid_nonce_b64()))
                .is_ok()
        );
        assert!(validate_optional_recovery(Some(&valid_wrapped_key_b64()), None).is_err());
        assert!(validate_optional_recovery(None, Some(&valid_nonce_b64())).is_err());
        // Rejects non-base64 or wrong decoded byte lengths
        assert!(validate_optional_recovery(Some("abc"), Some("def")).is_err());
    }

    #[test]
    fn x25519_public_key_rejects_low_order_points_and_validates_fingerprint() {
        assert!(!is_valid_x25519_public_key_bytes(&[0u8; 32]));
        let mut p_minus_1 = [0xffu8; 32];
        p_minus_1[0] = 0xec;
        p_minus_1[31] = 0x7f;
        assert!(!is_valid_x25519_public_key_bytes(&p_minus_1));
        // High bit set (bit 255) on all-zero key must also be rejected
        let mut high_bit_zero = [0u8; 32];
        high_bit_zero[31] = 0x80;
        assert!(!is_valid_x25519_public_key_bytes(&high_bit_zero));
        let mut basepoint = [0u8; 32];
        basepoint[0] = 9;
        assert!(is_valid_x25519_public_key_bytes(&basepoint));
    }

    #[test]
    fn private_note_rejects_multiple_envelopes_and_missing_owner() {
        let owner = Uuid::new_v4();
        let other = Uuid::new_v4();
        assert!(validate_envelopes(&[sample_env(owner)], owner, "private", 1).is_ok());
        assert!(validate_envelopes(&[sample_env(other)], owner, "private", 1).is_err());
        assert!(
            validate_envelopes(&[sample_env(owner), sample_env(other)], owner, "private", 1)
                .is_err()
        );
        assert!(
            validate_envelopes(&[sample_env(owner), sample_env(other)], owner, "channel", 1)
                .is_ok()
        );
        // Epoch mismatch rejected
        assert!(validate_envelopes(&[sample_env(owner)], owner, "private", 2).is_err());
        assert!(
            validate_envelopes(&[sample_env(owner), sample_env(owner)], owner, "channel", 1)
                .is_err()
        );
        // Low-order ephemeral key in envelope rejected
        let mut bad = sample_env(owner);
        bad.ephemeral_public_key_b64 = B64.encode([0u8; 32]);
        assert!(validate_envelopes(&[bad], owner, "private", 1).is_err());
    }

    #[test]
    fn push_alert_never_leaks_notebook_title() {
        let card_body = serde_json::json!({
            "text": "",
            "notebook_card": {
                "note_id": Uuid::new_v4(),
                "workspace_id": Uuid::new_v4(),
                "scope": "channel",
                "key_epoch": 1
            }
        });
        let (_, zh_body) = crate::push::format_push_alert(
            "zh",
            false,
            "苏眠",
            "产品设计",
            false,
            false,
            &card_body,
        );
        assert_eq!(zh_body, "分享了一篇加密笔记");
        let (_, en_body) = crate::push::format_push_alert(
            "en", false, "Su Mian", "design", false, false, &card_body,
        );
        assert_eq!(en_body, "Shared an encrypted note");
    }

    #[test]
    fn folder_parent_assignment_enforces_max_3_levels_and_rejects_cycles() {
        let f1 = Uuid::new_v4();
        let f2 = Uuid::new_v4();
        let f3 = Uuid::new_v4();
        let f4 = Uuid::new_v4();
        let mut parents = HashMap::new();
        parents.insert(f1, None);
        parents.insert(f2, Some(f1));
        parents.insert(f3, Some(f2));
        parents.insert(f4, None);

        assert!(validate_folder_parent_assignment(&parents, None, Some(f3)).is_err());
        assert!(validate_folder_parent_assignment(&parents, None, Some(f2)).is_ok());
        assert!(validate_folder_parent_assignment(&parents, Some(f1), Some(f1)).is_err());
        assert!(validate_folder_parent_assignment(&parents, Some(f1), Some(f2)).is_err());
        assert!(validate_folder_parent_assignment(&parents, Some(f2), Some(f4)).is_ok());
        assert!(validate_folder_parent_assignment(&parents, Some(f1), Some(f4)).is_err());
    }

    #[test]
    fn kdf_params_enforce_production_floor_and_cipher_alg_allows_v1_and_v2() {
        let salt = B64.encode([0x11u8; 16]);
        // Production floor rejects TEST_FAST (4096 KiB / 1 iter) (S4-4)
        assert!(validate_kdf_params(ALLOWED_KDF_ALG, &salt, 4_096, 1, 1).is_err());
        assert!(validate_kdf_params(ALLOWED_KDF_ALG, &salt, 16_384, 1, 1).is_err());
        assert!(validate_kdf_params(ALLOWED_KDF_ALG, &salt, 8_192, 2, 1).is_err());
        assert!(validate_kdf_params(ALLOWED_KDF_ALG, &salt, 262_145, 2, 1).is_err());
        assert!(validate_kdf_params(ALLOWED_KDF_ALG, &salt, 16_384, 2, 1).is_ok());
        assert!(validate_kdf_params(ALLOWED_KDF_ALG, &salt, 65_536, 3, 1).is_ok());
        assert!(validate_kdf_params(ALLOWED_KDF_ALG, &salt, 262_144, 3, 1).is_ok());

        // Cipher allowlist accepts v1 (legacy) and v2 (scope-bound envelope AAD) (S4-1/S4-2)
        assert!(is_allowed_cipher_alg("xchacha20poly1305-v1"));
        assert!(is_allowed_cipher_alg("xchacha20poly1305-v2"));
        assert!(!is_allowed_cipher_alg("xchacha20poly1305-v3"));
        assert!(!is_allowed_cipher_alg("aes-256-gcm"));
    }
}
