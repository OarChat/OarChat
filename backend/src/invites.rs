use crate::dynamic_config::{ConfigCrypto, PlansDomainConfig};
use crate::error::{ApiError, ApiResult};
use crate::models::{
    EmailInviteFailureDto, InvitePreviewDto, SendEmailInvitesResponseDto, WorkspaceDto,
    WorkspaceInviteDto,
};
use chrono::{DateTime, Duration, Utc};
use rand::Rng;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Row, Transaction, postgres::PgRow};
use std::collections::HashSet;
use uuid::Uuid;

type DT = DateTime<Utc>;
type OptDT = Option<DT>;
type OptStr = Option<String>;
type Pool = PgPool;
type Tx<'a> = Transaction<'a, Postgres>;
type Res<T = ()> = ApiResult<T>;
type InvDto = WorkspaceInviteDto;
type ErrPair = (&'static str, &'static str);
type UsableMsgs = (&'static str, &'static str, &'static str);

const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
/// 8 characters over a 32-symbol unambiguous alphabet (~1.1 trillion combinations, 40-bit OS CSPRNG),
/// protected by strict per-IP/per-user rate limiting, short default TTL, and instant reset/revoke.
pub const INVITE_CODE_LEN: usize = 8;
/// 26 characters over the same 32-symbol alphabet (130-bit OS CSPRNG entropy) used for
/// privileged `admin` invitations and direct email invitations.
pub const HIGH_ENTROPY_INVITE_CODE_LEN: usize = 26;
const CODE_MSGS: UsableMsgs = ("邀请码已撤销", "邀请码已过期", "邀请码已用尽");
const EMAIL_MSGS: UsableMsgs = ("邀请已撤销", "邀请已过期", "邀请已被使用");
const E_NOT_FOUND: ErrPair = ("invite_not_found", "邀请码不存在");
const E_BAD_ROLE: ErrPair = ("invalid_invite_role", "无效的邀请角色，仅支持成员或管理员");
const E_WS_SUSP: ErrPair = ("invite_revoked", "工作区已被暂停");
const E_REVOKED: ErrPair = ("invite_revoked", "邀请码已撤销");
const E_NO_RESET: ErrPair = (
    "invite_reset_unsupported",
    "邮箱邀请不支持重置链接，请撤销后重新发送",
);
const E_NO_MAIL: ErrPair = (
    "mail_not_configured",
    "尚未配置邮件发信服务，请先使用邀请链接或邀请码分享",
);
const E_EM_EMPTY: ErrPair = ("invite_emails_empty", "请至少输入一个受邀邮箱地址");
const E_EM_MANY: ErrPair = ("invite_emails_too_many", "单次最多同时发送 20 封邮箱邀请");
const E_NOT_EM: ErrPair = ("invite_not_email", "仅邮箱直邀支持重新发送邮件");
const E_SOON: ErrPair = ("invite_resend_too_soon", "发送过于频繁，请 1 分钟后再试");
const E_NO_CODE: ErrPair = (
    "invite_code_unavailable",
    "旧版邀请无法重发，请撤销后重新创建",
);
const E_EM_MIS: ErrPair = ("invite_email_mismatch", "该邀请仅限受邀邮箱账号接受");
const LIST_SQL: &str = "SELECT i.id, i.role, i.created_by, u.display_name AS creator_name, i.created_at, i.expires_at, i.max_uses, i.used_count, i.revoked_at, i.code_ciphertext, i.target_email, i.note, i.last_sent_at FROM workspace_invites i JOIN users u ON u.id = i.created_by WHERE i.workspace_id = $1 ORDER BY i.created_at DESC";
const REVOKE_SQL: &str = "UPDATE workspace_invites SET revoked_at = COALESCE(revoked_at, now()) WHERE id = $1 AND workspace_id = $2";

macro_rules! qexec { ($e:expr, $s:expr $(, $a:expr)*) => { sqlx::query($s)$(.bind($a))*.execute($e).await }; }
macro_rules! qopt { ($e:expr, $s:expr $(, $a:expr)*) => { sqlx::query($s)$(.bind($a))*.fetch_optional($e).await }; }
macro_rules! qall { ($e:expr, $s:expr $(, $a:expr)*) => { sqlx::query($s)$(.bind($a))*.fetch_all($e).await }; }
macro_rules! qsc { ($e:expr, $s:expr $(, $a:expr)*) => { sqlx::query_scalar($s)$(.bind($a))*.fetch_one($e).await }; }
macro_rules! qsc_opt { ($e:expr, $s:expr $(, $a:expr)*) => { sqlx::query_scalar($s)$(.bind($a))*.fetch_optional($e).await }; }
macro_rules! req {
    ($ok:expr, $e:expr) => {
        if !($ok) {
            return ebad($e);
        }
    };
}
macro_rules! fwd {
    ($($(#[$m:meta])* $v:vis fn $n:ident($($p:ident : $t:ty),*) $(-> $r:ty)? => $b:expr;)+) => {
        $($(#[$m])* $v fn $n($($p: $t),*) $(-> $r)? { $b })+
    };
}
macro_rules! afwd {
    ($($(#[$m:meta])* $v:vis async fn $n:ident($($p:ident : $t:ty),*) $(-> $r:ty)? => $b:expr;)+) => {
        $($(#[$m])* $v async fn $n($($p: $t),*) $(-> $r)? { $b })+
    };
}

fn ebad<T>(e: ErrPair) -> Res<T> {
    Err(bad(e))
}
fn decrypt_invite_code(cr: Option<&ConfigCrypto>, ws: Uuid, id: Uuid, ct: Option<&[u8]>) -> OptStr {
    cr?.decrypt_text(&invite_crypto_aad(ws, id), ct?).ok()
}

pub struct CreateInviteOptions<'a> {
    pub role: &'a str,
    pub ttl_days: i64,
    pub max_uses: i32,
    pub note: Option<&'a str>,
    pub target_email: Option<&'a str>,
    pub crypto: Option<&'a ConfigCrypto>,
    pub base_url: Option<&'a str>,
}

fwd! {
    fn bad(e: ErrPair) -> ApiError => ApiError::bad_request(e.0, e.1);
    fn not_found() -> ApiError => bad(E_NOT_FOUND);
    pub fn generate_code_with_len(len: usize) -> String => { let mut rng = rand::rngs::OsRng; (0..len).map(|_| ALPHABET[rng.gen_range(0..ALPHABET.len())] as char).collect() };
    pub fn generate_code() -> String => generate_code_with_len(INVITE_CODE_LEN);
    pub fn code_len_for_invite(role: &str, has_target_email: bool) -> usize => if role == "admin" || has_target_email { HIGH_ENTROPY_INVITE_CODE_LEN } else { INVITE_CODE_LEN };
    pub fn normalize_code(c: &str) -> String => c.chars().filter(|ch| !ch.is_whitespace() && !matches!(ch, '-' | '\u{2013}' | '\u{2014}')).collect::<String>().to_ascii_uppercase();
    pub fn format_display_code(c: &str) -> String => { let n = normalize_code(c); if n.len() == 8 && n.is_ascii() { format!("{}-{}", &n[..4], &n[4..]) } else { n } };
    pub fn code_hash(c: &str) -> String => format!("{:x}", Sha256::digest(normalize_code(c).as_bytes()));
    pub fn build_invite_url(base: &str, c: &str) -> String => format!("{}/invite/{}", base.trim().trim_end_matches('/'), normalize_code(c));
    pub fn invite_crypto_aad(ws: Uuid, id: Uuid) -> String => format!("workspace_invite:{ws}:{id}");
    pub fn is_valid_email_addr(raw: &str) -> bool => { let t = raw.trim(); let Some((l, d)) = t.split_once('@') else { return false }; !t.is_empty() && t.len() <= 254 && !t.chars().any(|c| c.is_whitespace() || c.is_control()) && !l.is_empty() && l.len() <= 64 && !d.is_empty() && !d.contains('@') && !d.starts_with('.') && !d.ends_with('.') && d.contains('.') && d.split('.').all(|p| !p.is_empty() && !p.starts_with('-') && !p.ends_with('-')) };
    fn clean_note(raw: Option<&str>) -> OptStr => raw.map(str::trim).filter(|s| !s.is_empty()).map(|s| s.chars().take(240).collect());
    fn validate_requested_invite_role(ar: &str, req: &str) -> Res<String> => match req.trim().to_ascii_lowercase().as_str() { "member" => Ok("member".into()), "admin" if ar == "owner" => Ok("admin".into()), "admin" => Err(ApiError::Forbidden), _ => ebad(E_BAD_ROLE) };
    fn check_row_usable(r: &PgRow, susp: bool, m: UsableMsgs) -> Res<DT> => { let exp: DT = r.get("expires_at"); req!(!susp && r.get::<OptDT, _>("revoked_at").is_none(), ("invite_revoked", m.0)); req!(exp > Utc::now(), ("invite_expired", m.1)); req!(r.get::<i32, _>("used_count") < r.get::<i32, _>("max_uses"), ("invite_exhausted", m.2)); Ok(exp) };
    fn finish_dto(d: InvDto, creator: String, base: Option<&str>) -> InvDto => { let invite_url = d.code.as_deref().zip(base).map(|(c, b)| build_invite_url(b, c)); InvDto { creator_name: Some(creator), invite_url, ..d } };
    fn row_to_dto(r: &PgRow, ws: Uuid, cr: Option<&ConfigCrypto>, base: Option<&str>) -> InvDto => { let (id, ct): (Uuid, Option<Vec<u8>>) = (r.get("id"), r.get("code_ciphertext")); let code = decrypt_invite_code(cr, ws, id, ct.as_deref()); let invite_url = code.as_deref().zip(base).map(|(c, b)| build_invite_url(b, c)); InvDto { id, role: r.get("role"), created_by: r.get("created_by"), creator_name: Some(r.get("creator_name")), created_at: r.get("created_at"), expires_at: r.get("expires_at"), max_uses: r.get("max_uses"), used_count: r.get("used_count"), revoked_at: r.get("revoked_at"), code, invite_url, target_email: r.get("target_email"), note: r.get("note"), last_sent_at: r.get("last_sent_at") } };
}

afwd! {
    async fn require_mgr(p: &Pool, ws: Uuid, actor: Uuid) -> Res<String> => { let r = crate::db::workspace_role(p, ws, actor).await?.ok_or(ApiError::Forbidden)?; (r == "owner" || r == "admin").then_some(r).ok_or(ApiError::Forbidden) };
    async fn lock_ws(tx: &mut Tx<'_>, ws: Uuid) -> Res => {
        match qsc_opt!(&mut **tx, "SELECT suspended_at FROM workspaces WHERE id = $1 FOR UPDATE", ws)? as Option<OptDT> {
            None => return Err(ApiError::NotFound),
            Some(Some(_)) => return ebad(E_WS_SUSP),
            Some(None) => {}
        }
        crate::billing::ensure_workspace_writable_in_tx(tx, ws).await
    };
    async fn enforce_trial_invite_daily_limit_in_tx(tx: &mut Tx<'_>, ws: Uuid, adding: i64) -> Res => {
        let ls: Option<String> = qsc_opt!(&mut **tx, "SELECT lifecycle_status FROM workspace_quotas WHERE workspace_id = $1", ws)?;
        if ls.as_deref() != Some("trialing") {
            return Ok(());
        }
        let plans_cfg: PlansDomainConfig = (qsc_opt!(&mut **tx, "SELECT config_public FROM platform_settings WHERE domain = 'plans'")? as Option<Value>)
            .and_then(|v| PlansDomainConfig::from_json_with_env_overrides(&v).ok())
            .unwrap_or_else(PlansDomainConfig::default_with_env_overrides);
        let limit = plans_cfg.trial_invite_daily_limit.clamp(1, 1000);
        let sent_24h: i64 = qsc!(
            &mut **tx,
            "SELECT count(*)::bigint
             FROM mail_outbox mo
             JOIN workspace_invites wi ON wi.id = mo.invite_id
             WHERE mo.kind = 'workspace_invite'
               AND wi.workspace_id = $1
               AND mo.created_at >= now() - interval '24 hours'",
            ws
        )?;
        if sent_24h.saturating_add(adding.max(1)) > limit {
            return Err(ApiError::forbidden(
                "trial_invite_daily_limit_exceeded",
                format!("试用期工作区单日最多发送 {limit} 封外部邀请邮件，请升级套餐或明天再试"),
            ));
        }
        Ok(())
    };
    async fn audit_inv(p: &Pool, ws: Uuid, actor: Uuid, act: &str, id: Uuid, meta: Value, ip: OptStr) => crate::audit::log(p, Some(ws), Some(actor), act, "invite", id.to_string(), meta, ip).await;
    pub async fn create(p: &Pool, ws: Uuid, actor: Uuid, ip: OptStr) -> Res<(String, InvDto)> => create_with_policy(p, ws, actor, ip, 7, 20).await;
    pub async fn create_with_policy(p: &Pool, ws: Uuid, actor: Uuid, ip: OptStr, ttl: i64, max: i32) -> Res<(String, InvDto)> => create_with_options(p, ws, actor, ip, CreateInviteOptions { role: "member", ttl_days: ttl, max_uses: max, note: None, target_email: None, crypto: None, base_url: None }).await;
    #[allow(dead_code)]
    pub async fn list(p: &Pool, ws: Uuid, actor: Uuid) -> Res<Vec<InvDto>> => list_with_crypto(p, ws, actor, None, None).await;
    pub async fn list_with_crypto(p: &Pool, ws: Uuid, actor: Uuid, cr: Option<&ConfigCrypto>, base: Option<&str>) -> Res<Vec<InvDto>> => {
        let actor_role = require_mgr(p, ws, actor).await?;
        let is_owner = actor_role == "owner";
        Ok(qall!(p, LIST_SQL, ws)?
            .iter()
            .map(|r| {
                let inv_role: String = r.get("role");
                let can_read_secret = is_owner || inv_role != "admin";
                row_to_dto(
                    r,
                    ws,
                    if can_read_secret { cr } else { None },
                    if can_read_secret { base } else { None },
                )
            })
            .collect())
    };
    pub async fn revoke(p: &Pool, ws: Uuid, inv_id: Uuid, actor: Uuid, ip: OptStr) -> Res => { require_mgr(p, ws, actor).await?; if qexec!(p, REVOKE_SQL, inv_id, ws)?.rows_affected() == 0 { return Err(not_found()); } audit_inv(p, ws, actor, "workspace.invite_revoked", inv_id, json!({}), ip).await; Ok(()) };
    pub async fn validate_usable(p: &Pool, code: &str) -> Res => validate_usable_for_email(p, code, None).await.map(|_| ());
    pub async fn accept(p: &Pool, code: &str, uid: Uuid, ip: OptStr) -> Res<(WorkspaceDto, bool)> => accept_with_plans(p, code, uid, ip, &PlansDomainConfig::default()).await;
    pub async fn accept_with_plans(p: &Pool, c: &str, uid: Uuid, ip: OptStr, pl: &PlansDomainConfig) -> Res<(WorkspaceDto, bool)> => { let mut tx = p.begin().await?; let (ws, j) = accept_in_tx_with_plans(&mut tx, c, uid, pl).await?; tx.commit().await?; if j { audit_acceptance(p, ws.id, uid, ip).await; } Ok((ws, j)) };
}

async fn mint_inv_conn(
    conn: &mut sqlx::PgConnection,
    ctx: (Uuid, Uuid, &str, i64, i32),
    em: OptStr,
    note: OptStr,
    cr: Option<&ConfigCrypto>,
) -> Res<(String, InvDto)> {
    let (ws, actor, role, ttl, max) = ctx;
    let code_len = code_len_for_invite(role, em.is_some());
    let sql = "INSERT INTO workspace_invites (id, workspace_id, code_hash, code_ciphertext, role, created_by, created_at, expires_at, max_uses, target_email, note, last_sent_at) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12) ON CONFLICT (code_hash) DO NOTHING RETURNING id";
    let (em_s, n_s) = (em.as_deref(), note.as_deref());
    for _ in 0..8 {
        let (id, code, now) = (Uuid::new_v4(), generate_code_with_len(code_len), Utc::now());
        let (exp, sent, ch) = (
            now + Duration::days(ttl.clamp(1, 365)),
            em.as_ref().map(|_| now),
            code_hash(&code),
        );
        let ct = cr
            .map(|c| {
                c.encrypt_text(&invite_crypto_aad(ws, id), &code)
                    .map_err(ApiError::Internal)
            })
            .transpose()?;
        let inserted: Option<Uuid> = qsc_opt!(
            &mut *conn, sql, id, ws, ch, &ct, role, actor, now, exp, max, em_s, n_s, sent
        )?;
        if inserted.is_some() {
            let dto = InvDto {
                id,
                role: role.into(),
                created_by: actor,
                creator_name: None,
                created_at: now,
                expires_at: exp,
                max_uses: max,
                used_count: 0,
                revoked_at: None,
                code: Some(code.clone()),
                invite_url: None,
                target_email: em,
                note,
                last_sent_at: sent,
            };
            return Ok((code, dto));
        }
    }
    Err(ApiError::Internal(anyhow::anyhow!(
        "failed to mint unique invite code after 8 attempts"
    )))
}

pub async fn create_with_options(
    p: &Pool,
    ws: Uuid,
    actor: Uuid,
    ip: OptStr,
    o: CreateInviteOptions<'_>,
) -> Res<(String, InvDto)> {
    let role = validate_requested_invite_role(&require_mgr(p, ws, actor).await?, o.role)?;
    crate::billing::ensure_workspace_writable(p, ws).await?;
    let (max, note) = (o.max_uses.clamp(1, 100_000), clean_note(o.note));
    let em = o
        .target_email
        .map(|e| e.trim().to_ascii_lowercase())
        .filter(|e| !e.is_empty());
    let (code, d) = {
        let mut conn = p.acquire().await?;
        mint_inv_conn(
            &mut conn,
            (ws, actor, &role, o.ttl_days, max),
            em,
            note,
            o.crypto,
        )
        .await?
    };
    let meta = json!({ "role": d.role, "max_uses": max, "expires_at": d.expires_at, "target_email": d.target_email });
    audit_inv(p, ws, actor, "workspace.invite_created", d.id, meta, ip).await;
    let s = "SELECT display_name FROM users WHERE id = $1";
    Ok((code, finish_dto(d, qsc!(p, s, actor)?, o.base_url)))
}

pub async fn reset_link(
    p: &Pool,
    ws: Uuid,
    inv_id: Uuid,
    actor: Uuid,
    ip: OptStr,
    cr: &ConfigCrypto,
    b: &str,
) -> Res<(String, InvDto)> {
    let ar = require_mgr(p, ws, actor).await?;
    let mut tx = p.begin().await?;
    lock_ws(&mut tx, ws).await?;
    let sel = "SELECT role, created_at, expires_at, max_uses, note, target_email, revoked_at FROM workspace_invites WHERE id = $1 AND workspace_id = $2 FOR UPDATE";
    let r = qopt!(&mut *tx, sel, inv_id, ws)?.ok_or_else(not_found)?;
    req!(r.get::<OptDT, _>("revoked_at").is_none(), E_REVOKED);
    req!(r.get::<OptStr, _>("target_email").is_none(), E_NO_RESET);
    let role: String = r.get("role");
    validate_requested_invite_role(&ar, &role)?;
    let secs = (r.get::<DT, _>("expires_at") - r.get::<DT, _>("created_at"))
        .num_seconds()
        .max(0);
    let ttl = ((secs + 43_200) / 86_400).clamp(1, 365);
    qexec!(&mut *tx, REVOKE_SQL, inv_id, ws)?;
    let ctx = (ws, actor, role.as_str(), ttl, r.get("max_uses"));
    let (code, d) = mint_inv_conn(&mut tx, ctx, None, r.get("note"), Some(cr)).await?;
    let s = "SELECT display_name FROM users WHERE id = $1";
    let creator: String = qsc!(&mut *tx, s, actor)?;
    tx.commit().await?;
    let meta = json!({ "replaced_invite_id": inv_id, "role": d.role, "max_uses": d.max_uses, "expires_at": d.expires_at });
    audit_inv(p, ws, actor, "workspace.invite_reset", d.id, meta, ip).await;
    Ok((code, finish_dto(d, creator, Some(b))))
}

#[allow(clippy::too_many_arguments)]
pub async fn send_email_invites(
    p: &Pool,
    ws: Uuid,
    actor: Uuid,
    emails: &[String],
    req_r: &str,
    ttl: i64,
    note: Option<&str>,
    ip: OptStr,
    cr: &ConfigCrypto,
    b: &str,
    ready: bool,
    max_j: i64,
) -> Res<SendEmailInvitesResponseDto> {
    let role = validate_requested_invite_role(&require_mgr(p, ws, actor).await?, req_r)?;
    req!(ready, E_NO_MAIL);
    req!(!emails.is_empty(), E_EM_EMPTY);
    req!(emails.len() <= 20, E_EM_MANY);
    let us = "SELECT display_name FROM users WHERE id = $1";
    let inviter: String = qsc!(p, us, actor)?;
    let (note, mut seen, mut sent, mut failed) =
        (clean_note(note), HashSet::new(), Vec::new(), Vec::new());
    let mut fail = |email: String, c: &str, m: &str| {
        failed.push(EmailInviteFailureDto {
            email,
            code: c.into(),
            message: m.into(),
        })
    };

    for raw in emails {
        let em = raw.trim().to_ascii_lowercase();
        if em.is_empty() || !seen.insert(em.clone()) {
            continue;
        }
        if !is_valid_email_addr(&em) {
            fail(em, "invalid_email", "邮箱格式不正确");
            continue;
        }
        let mut tx = p.begin().await?;
        lock_ws(&mut tx, ws).await?;
        let ms = "SELECT (m.deactivated_at IS NULL) FROM memberships m JOIN users u ON u.id = m.user_id WHERE m.workspace_id = $1 AND lower(u.email) = $2 LIMIT 1";
        if let Some(act) = qsc_opt!(&mut *tx, ms, ws, &em)? as Option<bool> {
            let (c, m) = if act {
                ("already_member", "该邮箱用户已在工作区中")
            } else {
                (
                    "member_deactivated",
                    "该账号已在工作区被停用，请先在成员列表中恢复",
                )
            };
            fail(em, c, m);
            continue;
        }
        let ps = "SELECT id FROM workspace_invites WHERE workspace_id = $1 AND lower(target_email) = $2 AND revoked_at IS NULL AND expires_at > now() AND used_count < max_uses LIMIT 1 FOR UPDATE";
        if (qsc_opt!(&mut *tx, ps, ws, &em)? as Option<Uuid>).is_some() {
            fail(
                em,
                "invite_already_pending",
                "该邮箱已有待接受的邀请，可直接点击重新发送",
            );
            continue;
        }
        if let Err(err) = enforce_trial_invite_daily_limit_in_tx(&mut tx, ws, 1).await {
            let _ = tx.rollback().await;
            if sent.is_empty() {
                return Err(err);
            }
            match err {
                ApiError::ForbiddenWithCode { code, message } => fail(em, code, &message),
                other => return Err(other),
            }
            continue;
        }
        let ctx = (ws, actor, role.as_str(), ttl, 1);
        let (_, d) = mint_inv_conn(&mut tx, ctx, Some(em.clone()), note.clone(), Some(cr)).await?;
        if let Err(err) = crate::email_tokens::enqueue_workspace_invite_email_in_tx(
            &mut tx,
            d.id,
            &em,
            b,
            Some(&inviter),
            max_j,
        )
        .await
        {
            let _ = tx.rollback().await;
            match err {
                ApiError::BadRequest { code, message } => fail(em, code, &message),
                _ => fail(em, "mail_queue_full", "邮件投递队列暂时不可用，请稍后重试"),
            }
            continue;
        }
        tx.commit().await?;
        let meta = json!({ "role": d.role, "max_uses": 1, "expires_at": d.expires_at, "target_email": em });
        audit_inv(
            p,
            ws,
            actor,
            "workspace.invite_created",
            d.id,
            meta,
            ip.clone(),
        )
        .await;
        sent.push(finish_dto(d, inviter.clone(), Some(b)));
    }
    Ok(SendEmailInvitesResponseDto {
        sent,
        failed,
        mail_ready: ready,
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn resend_email_invite(
    p: &Pool,
    ws: Uuid,
    inv_id: Uuid,
    actor: Uuid,
    ip: OptStr,
    cr: &ConfigCrypto,
    b: &str,
    ready: bool,
    max_j: i64,
) -> Res<InvDto> {
    let actor_role = require_mgr(p, ws, actor).await?;
    req!(ready, E_NO_MAIL);
    let mut tx = p.begin().await?;
    lock_ws(&mut tx, ws).await?;
    let sel = "SELECT i.id, i.role, i.created_by, u.display_name AS creator_name, i.created_at, i.expires_at, i.max_uses, i.used_count, i.revoked_at, i.code_ciphertext, i.target_email, i.note, i.last_sent_at, (u.deactivated_at IS NULL AND u.platform_deactivated_at IS NULL) AS creator_user_active, cm.role AS creator_role, (cm.user_id IS NOT NULL AND cm.deactivated_at IS NULL) AS creator_member_active FROM workspace_invites i JOIN users u ON u.id = i.created_by LEFT JOIN memberships cm ON cm.workspace_id = i.workspace_id AND cm.user_id = i.created_by WHERE i.id = $1 AND i.workspace_id = $2 FOR UPDATE OF i";
    let r = qopt!(&mut *tx, sel, inv_id, ws)?.ok_or_else(not_found)?;
    let em = r
        .get::<OptStr, _>("target_email")
        .ok_or_else(|| bad(E_NOT_EM))?;
    let inv_role: String = r.get("role");
    validate_requested_invite_role(&actor_role, &inv_role)?;
    let creator_ok = r.get::<bool, _>("creator_user_active")
        && r.get::<bool, _>("creator_member_active")
        && creator_authorizes_invite_role(r.get::<OptStr, _>("creator_role").as_deref(), &inv_role);
    check_row_usable(&r, !creator_ok, EMAIL_MSGS)?;
    req!(
        r.get::<OptDT, _>("last_sent_at")
            .is_none_or(|t| (Utc::now() - t).num_seconds() >= 60),
        E_SOON
    );
    let mut dto = row_to_dto(&r, ws, Some(cr), Some(b));
    req!(dto.code.is_some(), E_NO_CODE);
    enforce_trial_invite_daily_limit_in_tx(&mut tx, ws, 1).await?;
    let us = "SELECT display_name FROM users WHERE id = $1";
    let (inviter, now): (String, _) = (qsc!(&mut *tx, us, actor)?, Utc::now());
    let upd = "UPDATE workspace_invites SET last_sent_at = $2 WHERE id = $1";
    qexec!(&mut *tx, upd, inv_id, now)?;
    crate::email_tokens::enqueue_workspace_invite_email_in_tx(
        &mut tx,
        inv_id,
        &em,
        b,
        Some(&inviter),
        max_j,
    )
    .await?;
    tx.commit().await?;
    audit_inv(
        p,
        ws,
        actor,
        "workspace.invite_resent",
        inv_id,
        json!({ "target_email": em }),
        ip,
    )
    .await;
    dto.last_sent_at = Some(now);
    Ok(dto)
}

fn creator_authorizes_invite_role(creator_role: Option<&str>, invite_role: &str) -> bool {
    match invite_role {
        "admin" => creator_role == Some("owner"),
        "member" => matches!(creator_role, Some("owner" | "admin")),
        _ => false,
    }
}

pub async fn preview(p: &Pool, code: &str) -> Res<InvitePreviewDto> {
    if code.trim().is_empty() {
        return Err(not_found());
    }
    let norm = normalize_code(code);
    let sql = "SELECT i.role, i.expires_at, i.max_uses, i.used_count, i.revoked_at, i.target_email, w.name AS workspace_name, w.slug AS workspace_slug, w.suspended_at, u.display_name AS inviter_name, (u.deactivated_at IS NULL AND u.platform_deactivated_at IS NULL) AS creator_user_active, cm.role AS creator_role, (cm.user_id IS NOT NULL AND cm.deactivated_at IS NULL) AS creator_member_active, (SELECT count(*)::bigint FROM memberships m WHERE m.workspace_id = w.id AND m.deactivated_at IS NULL) AS member_count FROM workspace_invites i JOIN workspaces w ON w.id = i.workspace_id JOIN users u ON u.id = i.created_by LEFT JOIN memberships cm ON cm.workspace_id = i.workspace_id AND cm.user_id = i.created_by WHERE i.code_hash = $1";
    let r = qopt!(p, sql, code_hash(&norm))?.ok_or_else(not_found)?;
    let role: String = r.get("role");
    let creator_ok = r.get::<bool, _>("creator_user_active")
        && r.get::<bool, _>("creator_member_active")
        && creator_authorizes_invite_role(r.get::<OptStr, _>("creator_role").as_deref(), &role);
    let exp = check_row_usable(
        &r,
        r.get::<OptDT, _>("suspended_at").is_some() || !creator_ok,
        CODE_MSGS,
    )?;
    Ok(InvitePreviewDto {
        code: norm,
        workspace_name: r.get("workspace_name"),
        workspace_slug: r.get("workspace_slug"),
        member_count: r.get("member_count"),
        inviter_name: Some(r.get("inviter_name")),
        role,
        expires_at: exp,
        email_restricted: r.get::<OptStr, _>("target_email").is_some(),
    })
}

pub async fn validate_usable_for_email(p: &Pool, code: &str, email: Option<&str>) -> Res<bool> {
    if code.trim().is_empty() {
        return Err(not_found());
    }
    let sql = "SELECT i.role, i.expires_at, i.revoked_at, i.used_count, i.max_uses, i.target_email, w.suspended_at, (u.deactivated_at IS NULL AND u.platform_deactivated_at IS NULL) AS creator_user_active, cm.role AS creator_role, (cm.user_id IS NOT NULL AND cm.deactivated_at IS NULL) AS creator_member_active FROM workspace_invites i JOIN workspaces w ON w.id = i.workspace_id JOIN users u ON u.id = i.created_by LEFT JOIN memberships cm ON cm.workspace_id = i.workspace_id AND cm.user_id = i.created_by WHERE i.code_hash = $1";
    let r = qopt!(p, sql, code_hash(code))?.ok_or_else(not_found)?;
    let role: String = r.get("role");
    let creator_ok = r.get::<bool, _>("creator_user_active")
        && r.get::<bool, _>("creator_member_active")
        && creator_authorizes_invite_role(r.get::<OptStr, _>("creator_role").as_deref(), &role);
    check_row_usable(
        &r,
        r.get::<OptDT, _>("suspended_at").is_some() || !creator_ok,
        CODE_MSGS,
    )?;
    let target: OptStr = r.get("target_email");
    if let (Some(exp), Some(cand)) = (
        target.as_deref(),
        email.map(str::trim).filter(|s| !s.is_empty()),
    ) {
        req!(exp.eq_ignore_ascii_case(cand), E_EM_MIS);
    }
    Ok(target.is_some())
}

#[allow(dead_code)]
pub(crate) enum InviteAcceptOutcome {
    Accepted(WorkspaceDto, bool),
    DeferredForEmailVerification(Uuid),
    DeferredForSeatQuota(Uuid),
}
enum InviteLookup<'a> {
    Code(&'a str),
    Id(Uuid),
}

#[cfg(test)]
pub(crate) async fn accept_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    code: &str,
    user_id: Uuid,
) -> ApiResult<(WorkspaceDto, bool)> {
    accept_in_tx_with_plans(
        tx,
        code,
        user_id,
        &crate::dynamic_config::PlansDomainConfig::default(),
    )
    .await
}

pub(crate) async fn accept_in_tx_with_plans(
    tx: &mut Transaction<'_, Postgres>,
    code: &str,
    user_id: Uuid,
    plans: &crate::dynamic_config::PlansDomainConfig,
) -> ApiResult<(WorkspaceDto, bool)> {
    match accept_or_defer_by_lookup_in_tx(tx, InviteLookup::Code(code), user_id, plans, false)
        .await?
    {
        InviteAcceptOutcome::Accepted(ws, joined) => Ok((ws, joined)),
        InviteAcceptOutcome::DeferredForEmailVerification(_) => Err(ApiError::bad_request(
            "invite_email_verification_required",
            "接受邮箱定向邀请前请先完成邮箱归属验证",
        )),
        InviteAcceptOutcome::DeferredForSeatQuota(_) => Err(ApiError::bad_request(
            "seat_limit_exceeded",
            "当前工作区活跃成员席位已达套餐上限",
        )),
    }
}

pub(crate) async fn accept_or_defer_in_tx_with_plans(
    tx: &mut Transaction<'_, Postgres>,
    code: &str,
    user_id: Uuid,
    plans: &crate::dynamic_config::PlansDomainConfig,
) -> ApiResult<InviteAcceptOutcome> {
    accept_or_defer_by_lookup_in_tx(tx, InviteLookup::Code(code), user_id, plans, true).await
}

pub(crate) async fn has_active_pending_invite_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
) -> ApiResult<bool> {
    let has_pending: bool = sqlx::query_scalar(
        "SELECT EXISTS (
             SELECT 1
             FROM pending_invite_acceptances p
             JOIN workspace_invites i ON i.id = p.invite_id
             JOIN workspaces w ON w.id = i.workspace_id
             JOIN users cu ON cu.id = i.created_by
             JOIN memberships cm ON cm.workspace_id = i.workspace_id AND cm.user_id = i.created_by
             WHERE p.user_id = $1
               AND w.suspended_at IS NULL
               AND i.revoked_at IS NULL
               AND i.expires_at > now()
               AND i.used_count < i.max_uses
               AND cu.deactivated_at IS NULL
               AND cu.platform_deactivated_at IS NULL
               AND cm.deactivated_at IS NULL
               AND (
                   (i.role = 'admin' AND cm.role = 'owner')
                   OR (i.role = 'member' AND cm.role IN ('owner', 'admin'))
               )
         )",
    )
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(has_pending)
}

pub(crate) struct PendingRedeemResult {
    pub accepted: Vec<(WorkspaceDto, bool)>,
    pub deferred_transient: bool,
}

pub(crate) async fn accept_pending_for_verified_user(
    pool: &PgPool,
    user_id: Uuid,
    plans: &crate::dynamic_config::PlansDomainConfig,
) -> ApiResult<PendingRedeemResult> {
    // Bound lock/statement waits inside a short read transaction so default
    // PostgreSQL settings (`lock_timeout = 0`) never block post-commit callers
    // such as `/v1/auth/email/verify` past client timeouts.
    let mut read_tx = pool.begin().await?;
    sqlx::query("SET LOCAL lock_timeout = '500ms'")
        .execute(&mut *read_tx)
        .await?;
    sqlx::query("SET LOCAL statement_timeout = '2000ms'")
        .execute(&mut *read_tx)
        .await?;
    let invite_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT invite_id
         FROM pending_invite_acceptances
         WHERE user_id = $1
         ORDER BY created_at ASC",
    )
    .bind(user_id)
    .fetch_all(&mut *read_tx)
    .await?;
    if invite_ids.is_empty() {
        return Ok(PendingRedeemResult {
            accepted: Vec::new(),
            deferred_transient: false,
        });
    }
    // Fast lock-free guard: unverified or email-reset-blocked accounts cannot
    // redeem email-targeted invites yet, so return immediately without taking
    // any `FOR UPDATE` lock on target workspaces.
    let email_ready: Option<bool> = sqlx::query_scalar(
        "SELECT u.email_verified AND NOT (u.email_reset_blocked OR (
             u.email_version = 1
             AND u.password_hash = '!oauth'
             AND EXISTS (
                 SELECT 1 FROM oauth_identities oi
                 WHERE oi.user_id = u.id AND oi.provider = 'github'
             )
             AND NOT EXISTS (
                 SELECT 1 FROM oauth_identities oi
                 WHERE oi.user_id = u.id AND oi.provider = 'google'
             )
         ))
         FROM users u
         WHERE u.id = $1 AND u.deactivated_at IS NULL",
    )
    .bind(user_id)
    .fetch_optional(&mut *read_tx)
    .await?;
    drop(read_tx);
    if email_ready != Some(true) {
        return Ok(PendingRedeemResult {
            accepted: Vec::new(),
            deferred_transient: false,
        });
    }

    let mut accepted = Vec::new();
    let mut deferred_transient = false;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    for invite_id in invite_ids {
        if std::time::Instant::now() >= deadline {
            deferred_transient = true;
            break;
        }
        let mut tx = match pool.begin().await {
            Ok(tx) => tx,
            Err(err) => {
                tracing::warn!(
                    user_id = %user_id,
                    invite_id = %invite_id,
                    error = %err,
                    "failed to begin transaction for pending invite redemption"
                );
                deferred_transient = true;
                continue;
            }
        };
        let timeout_setup = async {
            sqlx::query("SET LOCAL lock_timeout = '500ms'")
                .execute(&mut *tx)
                .await?;
            sqlx::query("SET LOCAL statement_timeout = '2000ms'")
                .execute(&mut *tx)
                .await?;
            Ok::<(), sqlx::Error>(())
        }
        .await;
        if let Err(err) = timeout_setup {
            tracing::warn!(
                user_id = %user_id,
                invite_id = %invite_id,
                error = %err,
                "failed to configure bounded timeout for pending invite redemption"
            );
            let _ = tx.rollback().await;
            deferred_transient = true;
            continue;
        }
        match accept_or_defer_by_lookup_in_tx(
            &mut tx,
            InviteLookup::Id(invite_id),
            user_id,
            plans,
            false,
        )
        .await
        {
            Ok(InviteAcceptOutcome::Accepted(ws, joined)) => {
                if let Err(err) = tx.commit().await {
                    tracing::warn!(
                        user_id = %user_id,
                        invite_id = %invite_id,
                        error = %err,
                        "failed to commit pending invite redemption"
                    );
                    deferred_transient = true;
                    continue;
                }
                accepted.push((ws, joined));
            }
            Ok(
                InviteAcceptOutcome::DeferredForEmailVerification(_)
                | InviteAcceptOutcome::DeferredForSeatQuota(_),
            ) => {
                let _ = tx.rollback().await;
                deferred_transient = true;
            }
            Err(ApiError::BadRequest {
                code:
                    "invite_not_found"
                    | "invite_revoked"
                    | "invite_expired"
                    | "invite_exhausted"
                    | "invite_email_mismatch",
                ..
            })
            | Err(ApiError::Forbidden)
            | Err(ApiError::ForbiddenWithCode {
                code: "sso_enforced",
                ..
            }) => {
                let _ = tx.rollback().await;
                let _ = sqlx::query(
                    "DELETE FROM pending_invite_acceptances
                     WHERE user_id = $1 AND invite_id = $2",
                )
                .bind(user_id)
                .bind(invite_id)
                .execute(pool)
                .await;
            }
            Err(err) => {
                // Leave transient failures (e.g. workspace lock timeout or seat
                // quota) intact so email verification / login returns promptly.
                tracing::warn!(
                    user_id = %user_id,
                    invite_id = %invite_id,
                    error = ?err,
                    "deferred pending invite redemption due to transient error"
                );
                let _ = tx.rollback().await;
                deferred_transient = true;
            }
        }
    }
    Ok(PendingRedeemResult {
        accepted,
        deferred_transient,
    })
}

async fn accept_or_defer_by_lookup_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    lookup: InviteLookup<'_>,
    user_id: Uuid,
    plans: &crate::dynamic_config::PlansDomainConfig,
    allow_defer: bool,
) -> ApiResult<InviteAcceptOutcome> {
    let code_hash_opt = match lookup {
        InviteLookup::Code(code) => {
            if code.trim().is_empty() {
                return Err(ApiError::bad_request("invite_not_found", "邀请码不存在"));
            }
            Some(code_hash(code))
        }
        InviteLookup::Id(_) => None,
    };
    // Look up workspace_id without locking first so we always acquire locks in
    // canonical order (`workspaces` -> `workspace_invites` -> `memberships` -> `users`),
    // matching `ops_web::suspend_workspace` and serializing seat quota checks.
    let workspace_id: Option<Uuid> = match (&lookup, &code_hash_opt) {
        (InviteLookup::Code(_), Some(hash)) => {
            sqlx::query_scalar("SELECT workspace_id FROM workspace_invites WHERE code_hash = $1")
                .bind(hash)
                .fetch_optional(&mut **tx)
                .await?
        }
        (InviteLookup::Id(id), _) => {
            sqlx::query_scalar("SELECT workspace_id FROM workspace_invites WHERE id = $1")
                .bind(id)
                .fetch_optional(&mut **tx)
                .await?
        }
        _ => None,
    };
    let Some(workspace_id) = workspace_id else {
        return Err(ApiError::bad_request("invite_not_found", "邀请码不存在"));
    };
    let ws_suspended: Option<Option<DateTime<Utc>>> =
        sqlx::query_scalar("SELECT suspended_at FROM workspaces WHERE id = $1 FOR UPDATE")
            .bind(workspace_id)
            .fetch_optional(&mut **tx)
            .await?;
    match ws_suspended {
        None => return Err(ApiError::bad_request("invite_not_found", "邀请码不存在")),
        Some(Some(_)) => return Err(ApiError::bad_request("invite_revoked", "邀请码已撤销")),
        Some(None) => {}
    }
    crate::billing::ensure_workspace_writable_in_tx(tx, workspace_id).await?;

    let invite = match (&lookup, &code_hash_opt) {
        (InviteLookup::Code(_), Some(hash)) => {
            sqlx::query(
                "SELECT id, workspace_id, role, created_by, created_at, expires_at, max_uses, used_count, revoked_at, target_email
                 FROM workspace_invites
                 WHERE code_hash = $1
                 FOR UPDATE",
            )
            .bind(hash)
            .fetch_optional(&mut **tx)
            .await?
        }
        (InviteLookup::Id(id), _) => {
            sqlx::query(
                "SELECT id, workspace_id, role, created_by, created_at, expires_at, max_uses, used_count, revoked_at, target_email
                 FROM workspace_invites
                 WHERE id = $1
                 FOR UPDATE",
            )
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?
        }
        _ => None,
    };
    let Some(invite) = invite else {
        return Err(ApiError::bad_request("invite_not_found", "邀请码不存在"));
    };
    let invite_id: Uuid = invite.get("id");
    let invite_role: String = invite.get("role");
    let created_by: Uuid = invite.get("created_by");
    let invite_created_at: DateTime<Utc> = invite.get("created_at");
    if invite
        .get::<Option<DateTime<Utc>>, _>("revoked_at")
        .is_some()
    {
        return Err(ApiError::bad_request("invite_revoked", "邀请码已撤销"));
    }
    if invite.get::<DateTime<Utc>, _>("expires_at") <= Utc::now() {
        return Err(ApiError::bad_request("invite_expired", "邀请码已过期"));
    }
    // Lock relevant membership rows in deterministic user_id order (`workspaces` -> `workspace_invites` -> `memberships` -> `users`).
    let mut mem_ids = vec![user_id];
    if created_by != user_id {
        mem_ids.push(created_by);
    }
    mem_ids.sort();
    let locked_memberships = sqlx::query(
        "SELECT user_id, role, deactivated_at
         FROM memberships
         WHERE workspace_id = $1 AND user_id = ANY($2)
         ORDER BY user_id
         FOR UPDATE",
    )
    .bind(workspace_id)
    .bind(&mem_ids)
    .fetch_all(&mut **tx)
    .await?;
    let mut existing: Option<Option<DateTime<Utc>>> = None;
    let mut creator_role: Option<String> = None;
    for row in &locked_memberships {
        let uid: Uuid = row.get("user_id");
        let deact: Option<DateTime<Utc>> = row.get("deactivated_at");
        if uid == user_id {
            existing = Some(deact);
        }
        if uid == created_by && deact.is_none() {
            creator_role = Some(row.get("role"));
        }
    }
    let user_state = if created_by < user_id {
        let creator_active: bool = sqlx::query_scalar(
            "SELECT EXISTS (
                 SELECT 1 FROM users
                 WHERE id = $1
                   AND deactivated_at IS NULL
                   AND platform_deactivated_at IS NULL
                 FOR SHARE
             )",
        )
        .bind(created_by)
        .fetch_one(&mut **tx)
        .await?;
        if !creator_active || !creator_authorizes_invite_role(creator_role.as_deref(), &invite_role)
        {
            return Err(ApiError::bad_request("invite_revoked", "邀请码已撤销"));
        }
        crate::db::lock_active_user_auth_state(tx, user_id).await?
    } else {
        let st = crate::db::lock_active_user_auth_state(tx, user_id).await?;
        let creator_active = if created_by == user_id {
            true
        } else {
            sqlx::query_scalar(
                "SELECT EXISTS (
                     SELECT 1 FROM users
                     WHERE id = $1
                       AND deactivated_at IS NULL
                       AND platform_deactivated_at IS NULL
                     FOR SHARE
                 )",
            )
            .bind(created_by)
            .fetch_one(&mut **tx)
            .await?
        };
        if !creator_active || !creator_authorizes_invite_role(creator_role.as_deref(), &invite_role)
        {
            return Err(ApiError::bad_request("invite_revoked", "邀请码已撤销"));
        }
        st
    };

    let target_email = invite.get::<Option<String>, _>("target_email");
    if let Some(ref target_email) = target_email
        && !target_email.eq_ignore_ascii_case(&user_state.email_lower)
    {
        return Err(ApiError::bad_request(
            "invite_email_mismatch",
            "该邀请仅限受邀邮箱账号接受",
        ));
    }

    // Security (X-0f68ec87af): Never allow non-SSO invite acceptance, registration-with-invite,
    // login-with-invite, or pending-invite redemption to bypass workspace enforced SSO.
    if let Some((_, domain)) = user_state.email_lower.split_once('@') {
        let require_verified =
            crate::sso::requires_dns_domain_verification_for_workspace_in_tx(tx, workspace_id)
                .await?;
        let target_ws_enforces_sso: bool = if require_verified {
            sqlx::query_scalar(
                "SELECT EXISTS (
                     SELECT 1
                     FROM workspace_sso_configs c
                     WHERE c.workspace_id = $1
                       AND c.enabled = TRUE
                       AND c.enforce_sso = TRUE
                       AND $2 = ANY(c.email_domains)
                       AND $2 = ANY(c.verified_email_domains)
                 )",
            )
            .bind(workspace_id)
            .bind(domain)
            .fetch_one(&mut **tx)
            .await?
        } else {
            sqlx::query_scalar(
                "SELECT EXISTS (
                     SELECT 1
                     FROM workspace_sso_configs c
                     WHERE c.workspace_id = $1
                       AND c.enabled = TRUE
                       AND c.enforce_sso = TRUE
                       AND $2 = ANY(c.email_domains)
                 )",
            )
            .bind(workspace_id)
            .bind(domain)
            .fetch_one(&mut **tx)
            .await?
        };
        if target_ws_enforces_sso
            && crate::sso::workspace_has_live_sso_scim_in_tx(tx, workspace_id).await?
        {
            return Err(ApiError::forbidden(
                "sso_enforced",
                "您的企业工作区已开启强制企业单点登录（SSO），请使用企业 SSO 登录",
            ));
        }
    }
    crate::sso::ensure_user_not_sso_enforced_in_tx(tx, user_id, &user_state.email_lower).await?;

    // Another operation could have inserted a membership before we reached the
    // user lock. Read it again under that lock before consuming an invite use.
    let membership = match existing {
        Some(_) => existing,
        None => membership_deactivated_at(tx, workspace_id, user_id).await?,
    };
    if let Some(deactivated_at) = membership {
        if deactivated_at.is_some() {
            return Err(ApiError::Forbidden);
        }
        sqlx::query(
            "DELETE FROM pending_invite_acceptances
             WHERE user_id = $1 AND invite_id = $2",
        )
        .bind(user_id)
        .bind(invite_id)
        .execute(&mut **tx)
        .await?;
        return Ok(InviteAcceptOutcome::Accepted(
            workspace_in_tx(tx, workspace_id).await?,
            false,
        ));
    }
    // Reject removed members attempting to rejoin via retained or generic invites
    // unless a manager explicitly issued an email-targeted invite strictly after removal.
    let removed_at: Option<DateTime<Utc>> = sqlx::query_scalar(
        "SELECT removed_at FROM workspace_member_removals
         WHERE workspace_id = $1 AND user_id = $2
         FOR UPDATE",
    )
    .bind(workspace_id)
    .bind(user_id)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(removed_at) = removed_at {
        let explicit_reinvite = target_email.is_some() && invite_created_at > removed_at;
        if !explicit_reinvite {
            return Err(ApiError::Forbidden);
        }
    }
    let used: i32 = invite.get("used_count");
    let max_uses: i32 = invite.get("max_uses");
    if used >= max_uses {
        return Err(ApiError::bad_request("invite_exhausted", "邀请码已用尽"));
    }

    if target_email.is_some() && (!user_state.email_verified || user_state.email_reset_blocked) {
        if allow_defer {
            sqlx::query(
                "INSERT INTO pending_invite_acceptances (user_id, invite_id)
                 VALUES ($1, $2)
                 ON CONFLICT DO NOTHING",
            )
            .bind(user_id)
            .bind(invite_id)
            .execute(&mut **tx)
            .await?;
            sqlx::query("UPDATE users SET default_workspace_pending = FALSE WHERE id = $1")
                .bind(user_id)
                .execute(&mut **tx)
                .await?;
            return Ok(InviteAcceptOutcome::DeferredForEmailVerification(invite_id));
        }
        return Err(ApiError::bad_request(
            "invite_email_verification_required",
            "接受邮箱定向邀请前请先完成邮箱归属验证",
        ));
    }

    if let Err(err) = crate::db::enforce_workspace_seat_quota_in_tx(tx, workspace_id, plans).await {
        if allow_defer
            && matches!(
                err,
                ApiError::BadRequest {
                    code: "seat_limit_exceeded",
                    ..
                }
            )
        {
            let already_pending: bool = sqlx::query_scalar(
                "SELECT EXISTS (
                     SELECT 1
                     FROM pending_invite_acceptances
                     WHERE user_id = $1 AND invite_id = $2
                 )",
            )
            .bind(user_id)
            .bind(invite_id)
            .fetch_one(&mut **tx)
            .await?;
            if already_pending {
                return Ok(InviteAcceptOutcome::DeferredForSeatQuota(invite_id));
            }
        }
        return Err(err);
    }
    let inserted = sqlx::query(
        "INSERT INTO memberships (workspace_id, user_id, role)
         VALUES ($1, $2, $3)
         ON CONFLICT DO NOTHING",
    )
    .bind(workspace_id)
    .bind(user_id)
    .bind(&invite_role)
    .execute(&mut **tx)
    .await?;
    if inserted.rows_affected() > 0 {
        sqlx::query(
            "DELETE FROM workspace_member_removals
             WHERE workspace_id = $1 AND user_id = $2",
        )
        .bind(workspace_id)
        .bind(user_id)
        .execute(&mut **tx)
        .await?;
        crate::sso::ensure_user_not_sso_enforced_in_tx(tx, user_id, &user_state.email_lower)
            .await?;
    }
    if inserted.rows_affected() == 0 {
        if membership_deactivated_at(tx, workspace_id, user_id)
            .await?
            .flatten()
            .is_some()
        {
            return Err(ApiError::Forbidden);
        }
        sqlx::query(
            "DELETE FROM pending_invite_acceptances
             WHERE user_id = $1 AND invite_id = $2",
        )
        .bind(user_id)
        .bind(invite_id)
        .execute(&mut **tx)
        .await?;
        return Ok(InviteAcceptOutcome::Accepted(
            workspace_in_tx(tx, workspace_id).await?,
            false,
        ));
    }
    let updated = sqlx::query(
        "UPDATE workspace_invites
         SET used_count = used_count + 1
         WHERE id = $1 AND used_count < max_uses",
    )
    .bind(invite_id)
    .execute(&mut **tx)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(ApiError::bad_request("invite_exhausted", "邀请码已用尽"));
    }
    // New members can read public channels immediately; private channels are
    // joined explicitly by their members.
    sqlx::query(
        "INSERT INTO channel_members (channel_id, user_id)
         SELECT c.id, $2 FROM channels c
         WHERE c.workspace_id = $1 AND c.kind = 'public'
         ON CONFLICT DO NOTHING",
    )
    .bind(workspace_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "DELETE FROM pending_invite_acceptances
         WHERE user_id = $1 AND invite_id = $2",
    )
    .bind(user_id)
    .bind(invite_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query("UPDATE users SET default_workspace_pending = FALSE WHERE id = $1")
        .bind(user_id)
        .execute(&mut **tx)
        .await?;
    Ok(InviteAcceptOutcome::Accepted(
        workspace_in_tx(tx, workspace_id).await?,
        true,
    ))
}

async fn membership_deactivated_at(
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
    user_id: Uuid,
) -> ApiResult<Option<Option<DateTime<Utc>>>> {
    Ok(sqlx::query_scalar(
        "SELECT deactivated_at FROM memberships WHERE workspace_id = $1 AND user_id = $2",
    )
    .bind(workspace_id)
    .bind(user_id)
    .fetch_optional(&mut **tx)
    .await?)
}

pub(crate) async fn audit_acceptance(
    pool: &PgPool,
    workspace_id: Uuid,
    user_id: Uuid,
    ip: Option<String>,
) {
    crate::audit::log(
        pool,
        Some(workspace_id),
        Some(user_id),
        "workspace.invite_accepted",
        "user",
        user_id.to_string(),
        serde_json::json!({ "joined": true }),
        ip,
    )
    .await;
}

async fn workspace_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
) -> ApiResult<WorkspaceDto> {
    let row = sqlx::query("SELECT id, name, slug, version FROM workspaces WHERE id = $1")
        .bind(workspace_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(WorkspaceDto {
        id: row.get("id"),
        name: row.get("name"),
        slug: row.get("slug"),
        version: row.get("version"),
    })
}

/// Exposed for tests so they can force expiry without sleeping.
#[cfg(test)]
pub async fn set_expiry_for_test(
    pool: &PgPool,
    invite_id: Uuid,
    expires_at: DateTime<Utc>,
) -> ApiResult<()> {
    sqlx::query("UPDATE workspace_invites SET expires_at = $2 WHERE id = $1")
        .bind(invite_id)
        .bind(expires_at)
        .execute(pool)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_invite_url_normalizes_trailing_slash_and_case() {
        assert_eq!(
            build_invite_url("https://app.oarchat.com/", " f5d2pugt "),
            "https://app.oarchat.com/invite/F5D2PUGT"
        );
    }

    #[test]
    fn email_validation_accepts_normal_and_rejects_malformed() {
        assert!(is_valid_email_addr("alice@acme.io"));
        assert!(is_valid_email_addr("alice+team@sub.acme.co.jp"));
        assert!(!is_valid_email_addr(""));
        assert!(!is_valid_email_addr("not-an-email"));
        assert!(!is_valid_email_addr("alice@localhost"));
        assert!(!is_valid_email_addr("alice@.acme.io"));
        assert!(!is_valid_email_addr("alice @acme.io"));
    }

    #[test]
    fn role_validation_enforces_owner_only_admin_invites() {
        assert_eq!(
            validate_requested_invite_role("admin", "member").unwrap(),
            "member"
        );
        assert!(matches!(
            validate_requested_invite_role("admin", "admin"),
            Err(ApiError::Forbidden)
        ));
        assert_eq!(
            validate_requested_invite_role("owner", "admin").unwrap(),
            "admin"
        );
        assert!(validate_requested_invite_role("owner", "owner").is_err());
    }

    #[test]
    fn invite_code_aead_roundtrip_binds_workspace_and_invite_id() {
        let crypto = ConfigCrypto::new([0x42; 32]);
        let ws = Uuid::new_v4();
        let inv = Uuid::new_v4();
        let aad = invite_crypto_aad(ws, inv);
        let blob = crypto.encrypt_text(&aad, "F5D2PUGT").unwrap();
        assert_eq!(
            decrypt_invite_code(Some(&crypto), ws, inv, Some(&blob)).as_deref(),
            Some("F5D2PUGT")
        );
        // Different invite ID fails AAD authentication cleanly.
        assert_eq!(
            decrypt_invite_code(Some(&crypto), ws, Uuid::new_v4(), Some(&blob)),
            None
        );
    }

    #[test]
    fn generate_code_produces_short_8_char_unambiguous_code_and_normalizes_separators() {
        let a = generate_code();
        let b = generate_code();
        assert_eq!(a.len(), INVITE_CODE_LEN);
        assert_eq!(INVITE_CODE_LEN, 8);
        assert!(a.bytes().all(|ch| ALPHABET.contains(&ch)));
        assert_ne!(a, b);
        assert_eq!(normalize_code(" k7m9-p4x2 "), "K7M9P4X2");
        assert_eq!(normalize_code("K7M9 P4X2"), "K7M9P4X2");
        assert_eq!(format_display_code("k7m9p4x2"), "K7M9-P4X2");
        assert_eq!(format_display_code("K7M9-P4X2"), "K7M9-P4X2");
        assert_eq!(code_len_for_invite("member", false), INVITE_CODE_LEN);
        assert_eq!(
            code_len_for_invite("admin", false),
            HIGH_ENTROPY_INVITE_CODE_LEN
        );
        assert_eq!(
            code_len_for_invite("member", true),
            HIGH_ENTROPY_INVITE_CODE_LEN
        );
        let hi = generate_code_with_len(HIGH_ENTROPY_INVITE_CODE_LEN);
        assert_eq!(hi.len(), 26);
        assert!(hi.bytes().all(|ch| ALPHABET.contains(&ch)));
        assert_eq!(format_display_code(&hi), hi);
    }
}
