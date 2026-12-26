use crate::db::lock_workspace_memberships;
use crate::error::{ApiError, ApiResult};
use crate::models::ChannelCategoryDto;
use sqlx::{PgPool, Postgres, Row, Transaction};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

type PgTx<'a> = Transaction<'a, Postgres>;
const DEF_CH: &str = "频道";
const DEF_DM: &str = "私信";
const SQL_OWN: &str = "SELECT user_id, workspace_id, kind FROM channel_categories WHERE id = $1";
const SQL_LOCK: &str = "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))";

macro_rules! qx { ($e:expr, $s:expr $(, $b:expr)*) => { sqlx::query($s)$(.bind($b))*.execute($e).await }; }
macro_rules! q1 { ($e:expr, $s:expr $(, $b:expr)*) => { sqlx::query($s)$(.bind($b))*.fetch_one($e).await }; }
macro_rules! qa { ($e:expr, $s:expr $(, $b:expr)*) => { sqlx::query($s)$(.bind($b))*.fetch_all($e).await }; }
macro_rules! qs1 { ($e:expr, $s:expr $(, $b:expr)*) => { sqlx::query_scalar($s)$(.bind($b))*.fetch_one($e).await }; }
macro_rules! qso { ($e:expr, $s:expr $(, $b:expr)*) => { sqlx::query_scalar($s)$(.bind($b))*.fetch_optional($e).await }; }
macro_rules! qsa { ($e:expr, $s:expr $(, $b:expr)*) => { sqlx::query_scalar($s)$(.bind($b))*.fetch_all($e).await }; }
macro_rules! qao { ($e:expr, $s:expr $(, $b:expr)*) => { sqlx::query_as($s)$(.bind($b))*.fetch_optional($e).await }; }
macro_rules! qaa { ($e:expr, $s:expr $(, $b:expr)*) => { sqlx::query_as($s)$(.bind($b))*.fetch_all($e).await }; }
macro_rules! err_if { ($($c:expr => $e:expr);+ $(;)?) => { $(if $c { return Err($e); })+ }; }
macro_rules! fns {
    ($($v:vis fn $n:ident($($a:ident : $t:ty),* $(,)?) -> $r:ty => $b:expr;)+) => {
        $($v fn $n($($a: $t),*) -> $r { $b })+
    };
}
macro_rules! afns {
    ($($v:vis async fn $n:ident($($a:ident : $t:ty),* $(,)?) -> $r:ty => $b:expr;)+) => {
        $($v async fn $n($($a: $t),*) -> $r { $b })+
    };
}

fns! {
    fn bad_err(c: &'static str, m: &'static str) -> ApiError => ApiError::bad_request(c, m);
    fn cat_dto(id: Uuid, name: String, kind: String, name_is_default: bool, sort_order: i32, channel_ids: Vec<Uuid>) -> ChannelCategoryDto => ChannelCategoryDto { id, name, kind, name_is_default, sort_order, channel_ids };
    fn validate_name(name: &str) -> ApiResult<String> => {
        let n = name.trim();
        err_if! { n.is_empty() || n.chars().count() > 80 => bad_err("category_name_length", "分组名称需在 1–80 个字符之间"); }
        Ok(n.into())
    };
    fn map_name_taken(e: sqlx::Error) -> ApiError => match &e {
        sqlx::Error::Database(db) if db.constraint() == Some("channel_categories_user_id_workspace_id_name_key") => ApiError::conflict("category_name_taken", "这个分组名称已经存在"),
        _ => ApiError::Internal(e.into()),
    };
}

afns! {
    async fn lock_cats(tx: &mut PgTx<'_>, ws: Uuid, u: Uuid) -> ApiResult<()> => {
        qx!(&mut **tx, SQL_LOCK, format!("categories:{ws}:{u}"))?;
        lock_workspace_memberships(tx, ws, &[u]).await
    };
    async fn owned_cat(p: &PgPool, u: Uuid, id: Uuid) -> ApiResult<(Uuid, String)> => {
        let r: Option<(Uuid, Uuid, String)> = qao!(p, SQL_OWN, id)?;
        r.filter(|(o, _, _)| *o == u).map(|(_, ws, k)| (ws, k)).ok_or(ApiError::NotFound)
    };
    pub async fn rename_category(p: &PgPool, u: Uuid, id: Uuid, name: Option<&str>) -> ApiResult<()> => {
        let Some(raw) = name else { return Ok(()) };
        let (n, (ws, _)) = (validate_name(raw)?, owned_cat(p, u, id).await?);
        let mut tx = p.begin().await?;
        lock_cats(&mut tx, ws, u).await?;
        crate::billing::ensure_workspace_writable_in_tx(&mut tx, ws).await?;
        qx!(&mut *tx, "UPDATE channel_categories SET name = $2 WHERE id = $1", id, n).map_err(map_name_taken)?;
        Ok(tx.commit().await?)
    };
}

async fn ensure_defaults(tx: &mut PgTx<'_>, u: Uuid, ws: Uuid) -> ApiResult<(Uuid, Uuid)> {
    let sel =
        "SELECT id FROM channel_categories WHERE user_id = $1 AND workspace_id = $2 AND kind = $3";
    let ins = "INSERT INTO channel_categories (id, user_id, workspace_id, name, kind, sort_order) VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (user_id, workspace_id, name) DO NOTHING RETURNING id";
    let mut out = [Uuid::nil(); 2];
    for (idx, k, n) in [(0, "channels", DEF_CH), (1, "direct", DEF_DM)] {
        out[idx] = match qso!(&mut **tx, sel, u, ws, k)? {
            Some(id) => id,
            None => match qso!(&mut **tx, ins, Uuid::new_v4(), u, ws, n, k, idx as i32)? {
                Some(id) => id,
                None => qs1!(&mut **tx, sel, u, ws, k)?,
            },
        };
    }
    Ok((out[0], out[1]))
}

pub async fn list_categories(p: &PgPool, u: Uuid, ws: Uuid) -> ApiResult<Vec<ChannelCategoryDto>> {
    let mut tx = p.begin().await?;
    lock_cats(&mut tx, ws, u).await?;
    let (ch_def, dm_def) = ensure_defaults(&mut tx, u, ws).await?;
    let cats = qa!(
        &mut *tx,
        "SELECT id, name, kind, sort_order FROM channel_categories WHERE user_id = $1 AND workspace_id = $2 ORDER BY CASE WHEN kind = 'direct' THEN 1 ELSE 0 END ASC, sort_order ASC, created_at ASC",
        u,
        ws
    )?;
    let vis: Vec<(Uuid, String)> = qaa!(
        &mut *tx,
        "SELECT c.id, c.kind FROM channels c JOIN channel_members cm ON cm.channel_id = c.id AND cm.user_id = $2 WHERE c.workspace_id = $1 AND cm.hidden_at IS NULL ORDER BY c.created_at ASC, c.id ASC",
        ws,
        u
    )?;
    let vis_k: HashMap<Uuid, &str> = vis.iter().map(|(id, k)| (*id, k.as_str())).collect();
    let items: Vec<(Uuid, Uuid, i32, String)> = qaa!(
        &mut *tx,
        "SELECT i.category_id, i.channel_id, i.sort_order, c.kind FROM channel_category_items i JOIN channel_categories c ON c.id = i.category_id WHERE c.user_id = $1 AND c.workspace_id = $2 ORDER BY CASE WHEN c.kind = 'direct' THEN 1 ELSE 0 END ASC, c.sort_order ASC, c.created_at ASC, i.sort_order ASC, i.channel_id ASC",
        u,
        ws
    )?;

    let (mut grouped, mut assigned) = (HashMap::<Uuid, Vec<(i32, Uuid)>>::new(), HashSet::new());
    for (cid, ch_id, ord, ck) in items {
        if let Some(&vk) = vis_k.get(&ch_id) {
            if (vk == "direct") != (ck == "direct") || !assigned.insert(ch_id) {
                qx!(
                    &mut *tx,
                    "DELETE FROM channel_category_items WHERE category_id = $1 AND channel_id = $2",
                    cid,
                    ch_id
                )?;
            } else {
                grouped.entry(cid).or_default().push((ord, ch_id));
            }
        }
    }
    let q_max = "SELECT COALESCE(MAX(sort_order) + 1, 0) FROM channel_category_items WHERE category_id = $1";
    let q_ins = "INSERT INTO channel_category_items (category_id, channel_id, sort_order) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING";
    for (ch_id, k) in &vis {
        if !assigned.contains(ch_id) {
            let cid = if k == "direct" { dm_def } else { ch_def };
            let next: i32 = qs1!(&mut *tx, q_max, cid)?;
            qx!(&mut *tx, q_ins, cid, ch_id, next)?;
            grouped.entry(cid).or_default().push((next, *ch_id));
        }
    }
    tx.commit().await?;
    Ok(cats
        .into_iter()
        .map(|r| {
            let (id, name, kind): (Uuid, String, String) = (r.get(0), r.get(1), r.get(2));
            let mut es = grouped.remove(&id).unwrap_or_default();
            es.sort_by_key(|(s, _)| *s);
            let def =
                (kind == "channels" && name == DEF_CH) || (kind == "direct" && name == DEF_DM);
            cat_dto(
                id,
                name,
                kind,
                def,
                r.get(3),
                es.into_iter().map(|(_, c)| c).collect(),
            )
        })
        .collect())
}

pub async fn create_category(
    p: &PgPool,
    u: Uuid,
    ws: Uuid,
    name: &str,
) -> ApiResult<ChannelCategoryDto> {
    let name = validate_name(name)?;
    let mut tx = p.begin().await?;
    lock_cats(&mut tx, ws, u).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, ws).await?;
    ensure_defaults(&mut tx, u, ws).await?;
    let next: i32 = qs1!(
        &mut *tx,
        "SELECT COALESCE(MAX(sort_order) + 1, 0) FROM channel_categories WHERE user_id = $1 AND workspace_id = $2 AND kind <> 'direct'",
        u,
        ws
    )?;
    let q_ins = "INSERT INTO channel_categories (id, user_id, workspace_id, name, kind, sort_order) VALUES ($1, $2, $3, $4, 'custom', $5) RETURNING id, name, kind, sort_order";
    let r = q1!(&mut *tx, q_ins, Uuid::new_v4(), u, ws, name, next).map_err(map_name_taken)?;
    let q_upd = "UPDATE channel_categories SET sort_order = GREATEST(sort_order, $3) WHERE user_id = $1 AND workspace_id = $2 AND kind = 'direct'";
    qx!(&mut *tx, q_upd, u, ws, next + 1)?;
    tx.commit().await?;
    Ok(cat_dto(
        r.get(0),
        r.get(1),
        r.get(2),
        false,
        r.get(3),
        Vec::new(),
    ))
}

pub async fn delete_category(p: &PgPool, u: Uuid, id: Uuid) -> ApiResult<()> {
    let (ws, kind) = owned_cat(p, u, id).await?;
    err_if! { kind != "custom" => bad_err("default_category", "默认频道分组不能删除"); }
    let mut tx = p.begin().await?;
    lock_cats(&mut tx, ws, u).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, ws).await?;
    let (ch_def, dm_def) = ensure_defaults(&mut tx, u, ws).await?;
    let q_mv = "INSERT INTO channel_category_items (category_id, channel_id, sort_order) SELECT $2, i.channel_id, COALESCE((SELECT MAX(sort_order) + 1 FROM channel_category_items WHERE category_id = $2), 0) + ROW_NUMBER() OVER (ORDER BY i.sort_order) - 1 FROM channel_category_items i JOIN channels c ON c.id = i.channel_id WHERE i.category_id = $1 AND (c.kind = 'direct') = $3 ON CONFLICT DO NOTHING";
    for (dst, dm) in [(ch_def, false), (dm_def, true)] {
        qx!(&mut *tx, q_mv, id, dst, dm)?;
    }
    qx!(&mut *tx, "DELETE FROM channel_categories WHERE id = $1", id)?;
    Ok(tx.commit().await?)
}

pub async fn reorder_categories(p: &PgPool, u: Uuid, ws: Uuid, cids: &[Uuid]) -> ApiResult<()> {
    let mut tx = p.begin().await?;
    lock_cats(&mut tx, ws, u).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, ws).await?;
    ensure_defaults(&mut tx, u, ws).await?;
    let ex: Vec<(Uuid, String)> = qaa!(
        &mut *tx,
        "SELECT id, kind FROM channel_categories WHERE user_id = $1 AND workspace_id = $2 ORDER BY CASE WHEN kind = 'direct' THEN 1 ELSE 0 END ASC, sort_order ASC, created_at ASC",
        u,
        ws
    )?;
    let kinds: HashMap<Uuid, &str> = ex.iter().map(|(id, k)| (*id, k.as_str())).collect();
    let (mut order, mut seen) = (Vec::new(), HashSet::new());
    for id in cids {
        let k = *kinds
            .get(id)
            .ok_or_else(|| bad_err("category_not_found", "只能排序当前工作区内的分组"))?;
        if k != "direct" && seen.insert(*id) {
            order.push(*id);
        }
    }
    for (id, k) in &ex {
        if k != "direct" && seen.insert(*id) {
            order.push(*id);
        }
    }
    let q_ord = "UPDATE channel_categories SET sort_order = $2 WHERE id = $1";
    for (i, id) in order.iter().enumerate() {
        qx!(&mut *tx, q_ord, id, i as i32)?;
    }
    qx!(
        &mut *tx,
        "UPDATE channel_categories SET sort_order = $3 WHERE user_id = $1 AND workspace_id = $2 AND kind = 'direct'",
        u,
        ws,
        order.len() as i32
    )?;
    Ok(tx.commit().await?)
}

pub async fn assign_channels(p: &PgPool, u: Uuid, id: Uuid, ch_ids: &[Uuid]) -> ApiResult<()> {
    let (ws, ck) = owned_cat(p, u, id).await?;
    let (mut seen, is_dm) = (HashSet::new(), ck == "direct");
    let ord: Vec<Uuid> = ch_ids.iter().copied().filter(|c| seen.insert(*c)).collect();
    let mut tx = p.begin().await?;
    lock_cats(&mut tx, ws, u).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, ws).await?;
    let q_chk =
        "SELECT 1 FROM channel_categories WHERE id = $1 AND user_id = $2 AND workspace_id = $3";
    qso!(&mut *tx, q_chk, id, u, ws)?
        .map(|_: i32| ())
        .ok_or(ApiError::NotFound)?;
    if !ord.is_empty() {
        let q_vis = "SELECT c.kind FROM channels c JOIN channel_members cm ON cm.channel_id = c.id AND cm.user_id = $2 WHERE c.workspace_id = $1 AND c.id = ANY($3)";
        let ks: Vec<String> = qsa!(&mut *tx, q_vis, ws, u, &ord)?;
        err_if! {
            ks.len() != ord.len() => bad_err("channel_not_visible", "只能分配当前工作区内你已加入的频道");
            ks.iter().any(|k| (k == "direct") != is_dm) => bad_err("category_channel_kind_mismatch", "私信与普通频道不能跨区移动");
        }
    }
    let q_del = "DELETE FROM channel_category_items WHERE category_id = $1";
    qx!(&mut *tx, q_del, id)?;
    let q_ins = "INSERT INTO channel_category_items (category_id, channel_id, sort_order) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING";
    for (i, ch) in ord.iter().enumerate() {
        qx!(&mut *tx, q_ins, id, ch, i as i32)?;
    }
    if !ord.is_empty() {
        let q_rm = "DELETE FROM channel_category_items i USING channel_categories c WHERE i.category_id = c.id AND c.user_id = $1 AND c.workspace_id = $2 AND c.id <> $3 AND i.channel_id = ANY($4)";
        qx!(&mut *tx, q_rm, u, ws, id, &ord)?;
    }
    Ok(tx.commit().await?)
}
