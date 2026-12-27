use anyhow::{Context, Result, bail, ensure};
use arc_swap::ArcSwap;
use oarchat_server::config::Config;
use oarchat_server::dynamic_config::{BootstrapSeed, ConfigCrypto, DynamicMailer};
use oarchat_server::state::AppState;
use oarchat_server::storage::{LocalStorage, S3Storage, Storage};
use oarchat_server::{
    api, auth, db, dynamic_config, email_tokens, exports, files, imports, ops_web, push, realtime,
};
use redis::aio::ConnectionManager;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{Connection, Executor, PgConnection};
use std::future::Future;
use std::net::SocketAddr;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::{broadcast, watch};
use tracing_subscriber::EnvFilter;

const DEFAULT_CLI_DB_URL: &str = "postgres://omachat:omachat@127.0.0.1:5432/omachat";

macro_rules! q_exec { ($ex:expr, $sql:expr $(, $a:expr)* $(,)?) => { sqlx::query($sql)$(.bind($a))*.execute($ex).await }; }

macro_rules! log_sweep {
    ($res:expr => $($f:ident),+ ; $ok:literal, $err:literal) => {
        match $res {
            Ok(n) if n > 0 => log_sweep!(@i n, $($f),+ ; $ok),
            Ok(_) => {}
            Err(error) => tracing::warn!(?error, $err),
        }
    };
    (@i $n:ident, $f:ident ; $ok:literal) => {{ let $f = $n; tracing::info!($f, $ok); }};
    (@i $n:ident, $f:ident, $x:ident ; $ok:literal) => {{ let $f = $n; tracing::info!($f, $x, $ok); }};
}

macro_rules! call_fn {
    ($f:path { $($a:expr),* $(,)? }) => { $f($($a),*) };
}

macro_rules! build_struct {
    ($ty:ident { $($f:ident $(: $v:expr)?),* $(,)? }) => { $ty { $($f $(: $v)?,)* } };
}

fn env_trimmed(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

async fn pg_direct(url: &str, ctx: &'static str) -> Result<PgConnection> {
    PgConnection::connect_with(&PgConnectOptions::from_str(url).context("invalid DATABASE_URL")?)
        .await
        .context(ctx)
}

async fn serve_tcp(
    l: TcpListener,
    app: axum::Router,
    stop: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    axum::serve(l, app.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(stop)
        .await
}

async fn connect_cli_pool() -> Result<sqlx::PgPool> {
    let db_url = std::env::var("DATABASE_URL").unwrap_or_else(|_| DEFAULT_CLI_DB_URL.into());
    db::connect_recovery_cli_pool(&db_url, std::env::var("DATABASE_SCHEMA").ok().as_deref()).await
}

async fn try_run_cli() -> Result<bool> {
    let mut args = std::env::args().skip(1);
    let next_arg =
        |it: &mut std::iter::Skip<std::env::Args>, msg: &'static str| it.next().context(msg);
    match args.next().as_deref() {
        Some("--drop-ephemeral-schema") => {
            let schema = next_arg(
                &mut args,
                "missing schema name after --drop-ephemeral-schema",
            )?;
            ensure!(
                schema.starts_with("_e2e_")
                    && schema
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_'),
                "refusing to drop non-ephemeral schema `{schema}` (must start with `_e2e_`)"
            );
            let db_url =
                std::env::var("DATABASE_URL").unwrap_or_else(|_| DEFAULT_CLI_DB_URL.into());
            let mut conn = pg_direct(
                &db_url,
                "failed to connect to Postgres for ephemeral schema drop",
            )
            .await?;
            let _ = q_exec! { &mut conn, "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = current_database() AND application_name = $1 AND pid <> pg_backend_pid()", &schema };
            let _ = q_exec! { &mut conn, "SET lock_timeout = '5s'" };
            q_exec! { &mut conn, sqlx::AssertSqlSafe(format!("DROP SCHEMA IF EXISTS \"{schema}\" CASCADE")) }
                .context("failed to drop ephemeral schema")?;
            let _ = conn.close().await;
        }
        Some("--list-legacy-github-accounts") => {
            let accounts = db::list_legacy_github_only_accounts(&connect_cli_pool().await?).await?;
            if accounts.is_empty() {
                println!("No legacy GitHub-only passwordless accounts found.");
            } else {
                for (id, email, name) in accounts {
                    println!("{id}\t{email}\t{name}");
                }
            }
        }
        Some("--issue-recovery-token") => {
            let target = next_arg(&mut args, "missing email after --issue-recovery-token")?;
            let mut new_email = None;
            while let Some(flag) = args.next() {
                ensure!(
                    flag == "--new-email",
                    "unexpected argument `{flag}` for --issue-recovery-token"
                );
                new_email = Some(next_arg(&mut args, "missing address after --new-email")?);
            }
            let pool = connect_cli_pool().await?;
            let found = email_tokens::find_user_by_email(&pool, &target)
                .await
                .context("failed to query user")?
                .with_context(|| format!("no active user found for `{target}`"))?;
            let (u, token, exp, status) =
                email_tokens::issue_recovery_token(&pool, found.id, new_email.as_deref())
                    .await
                    .context("failed to issue recovery token")?;
            let base = env_trimmed("APP_BASE_URL").map_or_else(
                || "http://127.0.0.1:8091".into(),
                |v| v.trim_end_matches('/').to_string(),
            );
            println!(
                "user: {} <{}> ({})\nexpires_at: {exp}\ntoken: {token}\nlink: {base}/#/reset?token={token}",
                u.display_name, u.email, u.id
            );
            if status.is_verification_blocked() {
                println!(
                    "note: self-service email verification and password reset remain blocked until an operator binds a replacement email with --new-email <addr>"
                );
            }
        }
        Some("--create-admin") => {
            use std::io::{IsTerminal, Read};
            let (mut email, mut name, mut role, mut pwd) = (
                None,
                None,
                "owner".to_string(),
                env_trimmed("ADMIN_BOOTSTRAP_PASSWORD"),
            );
            let mut password_stdin = false;
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--email" => email = Some(next_arg(&mut args, "missing value after --email")?),
                    "--name" => name = Some(next_arg(&mut args, "missing value after --name")?),
                    "--password" => {
                        bail!(
                            "passing --password on the command line is disabled because process arguments are exposed to local observers; set ADMIN_BOOTSTRAP_PASSWORD in the environment or pipe the password via --password-stdin"
                        );
                    }
                    s if s.starts_with("--password=") => {
                        bail!(
                            "passing --password on the command line is disabled because process arguments are exposed to local observers; set ADMIN_BOOTSTRAP_PASSWORD in the environment or pipe the password via --password-stdin"
                        );
                    }
                    "--password-stdin" => password_stdin = true,
                    "--role" => role = next_arg(&mut args, "missing value after --role")?,
                    s if !s.starts_with("--") && email.is_none() => email = Some(s.into()),
                    s if !s.starts_with("--") && name.is_none() => name = Some(s.into()),
                    other => bail!("unexpected argument `{other}` for --create-admin"),
                }
            }
            let email = email.context("missing email for --create-admin (pass --email <addr>)")?;
            if password_stdin || (pwd.is_none() && !std::io::stdin().is_terminal()) {
                let mut stdin_buf = String::new();
                std::io::stdin()
                    .read_to_string(&mut stdin_buf)
                    .context("failed to read admin password from stdin")?;
                let from_stdin = stdin_buf.trim_end_matches(['\r', '\n']).to_string();
                if from_stdin.is_empty() {
                    if password_stdin {
                        bail!(
                            "--password-stdin was specified but stdin did not provide a password"
                        );
                    }
                } else {
                    pwd = Some(from_stdin);
                }
            }
            let generated = pwd.is_none();
            if generated && !std::io::stdout().is_terminal() {
                bail!(
                    "refusing to generate and print an admin password when stdout is not a TTY; set ADMIN_BOOTSTRAP_PASSWORD in the environment or pipe the password via --password-stdin"
                );
            }
            let pwd = pwd.unwrap_or_else(|| dynamic_config::generate_random_hex(16));
            let pool = connect_cli_pool().await?;
            sqlx::migrate!("./migrations")
                .run(&pool)
                .await
                .context("failed to run migrations")?;
            let id = call_fn! { ops_web::upsert_admin_operator { &pool, &email, name.as_deref().unwrap_or("Official Admin"), &pwd, &role } }.await.context("failed to create or update admin operator")?;
            println!("admin_operator_id: {id}\nemail: {email}\nrole: {role}");
            if generated && std::io::stdout().is_terminal() {
                println!("generated_password: {pwd}");
            }
        }
        Some("--import-workspace") | Some("--import") => {
            let archive_path =
                next_arg(&mut args, "missing archive path after --import-workspace")?;
            let (mut passphrase, mut storage_dir, mut verify, mut restore_opts) = (
                std::env::var("OARCHAT_EXPORT_PASSPHRASE").ok(),
                std::env::var("FILES_DIR").unwrap_or_else(|_| "./data/files".into()),
                true,
                exports::WorkspaceRestoreOptions::default(),
            );
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--passphrase" => {
                        passphrase = Some(next_arg(&mut args, "missing value after --passphrase")?)
                    }
                    "--storage-dir" => {
                        storage_dir = next_arg(&mut args, "missing value after --storage-dir")?
                    }
                    "--verify-checksum" | "--verify" => verify = true,
                    "--no-verify" => verify = false,
                    "--merge-existing" => restore_opts.allow_existing_workspace = true,
                    "--allow-role-grants" => restore_opts.allow_existing_user_role_grants = true,
                    other => bail!("unexpected argument `{other}` for --import-workspace"),
                }
            }
            let pool = connect_cli_pool().await?;
            sqlx::migrate!("./migrations")
                .run(&pool)
                .await
                .context("failed to run migrations")?;
            let summary = exports::import_workspace_archive_with_options(
                &pool,
                std::path::Path::new(&archive_path),
                std::path::Path::new(&storage_dir),
                passphrase.as_deref(),
                verify,
                restore_opts,
            )
            .await
            .context("failed to import workspace archive")?;
            println!(
                "workspace_id: {}\nslug: {}\nusers_imported: {}\nchannels_imported: {}\nmessages_imported: {}\nfiles_restored: {}",
                summary.workspace_id,
                summary.workspace_slug,
                summary.users_imported,
                summary.channels_imported,
                summary.messages_imported,
                summary.files_restored
            );
        }
        Some(flag) if imports::parse_cli_source_flag(flag).is_some() => {
            let source = imports::parse_cli_source_flag(flag).unwrap().to_string();
            let archive_path = args
                .next()
                .with_context(|| format!("missing archive path after {flag}"))?;
            let (mut ws_ref, mut storage_dir, mut dry_run) =
                (None::<String>, imports::default_storage_dir(), false);
            let (mut team, mut topic_mode, mut slack_token, mut passphrase) = (
                None,
                None,
                if source == "slack" {
                    std::env::var("SLACK_BOT_TOKEN").ok()
                } else {
                    None
                },
                None,
            );
            let (mut include_dms, mut conflict_mode) = (false, "merge".to_string());
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--workspace" => {
                        ws_ref = Some(next_arg(&mut args, "missing value after --workspace")?)
                    }
                    "--storage-dir" => {
                        storage_dir = std::path::PathBuf::from(next_arg(
                            &mut args,
                            "missing value after --storage-dir",
                        )?)
                    }
                    "--dry-run" => dry_run = true,
                    "--team" => team = Some(next_arg(&mut args, "missing value after --team")?),
                    "--topic-mode" => {
                        topic_mode = Some(next_arg(&mut args, "missing value after --topic-mode")?)
                    }
                    "--slack-token" => {
                        slack_token =
                            Some(next_arg(&mut args, "missing value after --slack-token")?)
                    }
                    "--passphrase" => {
                        passphrase = Some(next_arg(&mut args, "missing value after --passphrase")?)
                    }
                    "--include-dms" => include_dms = true,
                    "--conflict" => {
                        conflict_mode = next_arg(&mut args, "missing value after --conflict")?
                    }
                    other => bail!("unexpected argument `{other}` for {flag}"),
                }
            }
            let workspace_slug_or_id =
                ws_ref.context("missing required --workspace <slug-or-uuid> argument")?;
            let archive_pb = std::path::PathBuf::from(&archive_path);
            imports::ensure_archive_exists(&archive_pb)?;
            let pool = connect_cli_pool().await?;
            sqlx::migrate!("./migrations")
                .run(&pool)
                .await
                .context("failed to run migrations")?;
            let cli_args = imports::CliImportArgs {
                source,
                archive_path: archive_pb,
                workspace_slug_or_id,
                storage_dir,
                dry_run,
                team_filter: team,
                zulip_topic_mode: topic_mode,
                slack_token,
                passphrase,
                include_dms,
                conflict_mode,
            };
            let sum = imports::run_cli_platform_import(&pool, &cli_args)
                .await
                .with_context(|| format!("failed to run {flag}"))?;
            println!(
                "source: {}\nworkspace_id: {}\ndry_run: {}\nchannels: {}\nmerged_channels: {}\nusers: {}\nmessages: {}\nthreads: {}\nfiles: {}\nskipped_files: {}",
                sum.source,
                sum.workspace_id,
                sum.dry_run,
                sum.channels,
                sum.merged_channels,
                sum.users,
                sum.messages,
                sum.threads,
                sum.files,
                sum.skipped_files
            );
        }
        _ => return Ok(false),
    }
    Ok(true)
}

#[tokio::main]
async fn main() -> Result<()> {
    dotenvy::dotenv().ok();
    if try_run_cli().await? {
        return Ok(());
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("oarchat_server=info,tower_http=info")),
        )
        .init();

    let cfg = Config::from_env()?;
    let db_schema = env_trimmed("DATABASE_SCHEMA");
    if let Some(ref schema) = db_schema {
        ensure!(
            schema
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_'),
            "DATABASE_SCHEMA must contain only ASCII alphanumeric characters and underscores"
        );
        let mut conn = pg_direct(
            &cfg.database_url,
            "failed to connect to Postgres for schema bootstrap",
        )
        .await?;
        let _ = q_exec! { &mut conn, "CREATE EXTENSION IF NOT EXISTS pg_trgm" };
        q_exec! { &mut conn, sqlx::AssertSqlSafe(format!("CREATE SCHEMA IF NOT EXISTS \"{schema}\"")) }
            .context("failed to create DATABASE_SCHEMA")?;
        let _ = conn.close().await;
    }

    let make_pg_opts = |max_conns: u32, schema_opt: Option<String>| {
        let mut opts = PgPoolOptions::new().max_connections(max_conns);
        if let Some(s) = schema_opt {
            opts = opts.after_connect(move |conn, _| {
                let q =
                    format!("SET search_path TO \"{s}\", public; SET application_name = '{s}';");
                Box::pin(async move { conn.execute(sqlx::AssertSqlSafe(q)).await.map(|_| ()) })
            });
        }
        opts
    };
    let db = make_pg_opts(cfg.db_max_connections, db_schema.clone())
        .connect(&cfg.database_url)
        .await
        .context("failed to connect to Postgres")?;
    let analytics_ingest_pool = make_pg_opts(cfg.analytics.ingest_pool_max, db_schema.clone())
        .connect(&cfg.database_url)
        .await
        .context("failed to connect analytics ingest Postgres pool")?;
    let analytics_query_pool = make_pg_opts(cfg.analytics.query_pool_max, db_schema)
        .connect(&cfg.database_url)
        .await
        .context("failed to connect analytics query Postgres pool")?;
    let (analytics_runtime, analytics_rx) = oarchat_server::analytics::AnalyticsRuntime::new(
        cfg.analytics.clone(),
        analytics_ingest_pool,
        analytics_query_pool,
    );
    sqlx::migrate!("./migrations")
        .run(&db)
        .await
        .context("failed to run migrations")?;
    if cfg.seed_demo
        && db::seed_demo(&db)
            .await
            .context("failed to seed demo data")?
    {
        tracing::info!("seeded demo workspace; login demo@oarchat.com / oarchat-demo");
    }

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (hub, _) = broadcast::channel(2048);
    let redis = match cfg.redis_url {
        Some(ref url) => {
            let mgr = ConnectionManager::new(
                redis::Client::open(url.clone()).context("invalid REDIS_URL")?,
            )
            .await
            .context("failed to connect to Redis")?;
            call_fn! { realtime::spawn_redis_subscriber_with_shutdown { url.clone(), hub.clone(), shutdown_rx.clone() } };
            tracing::info!("connected to Redis pub/sub & rate limiter");
            Some(mgr)
        }
        None => {
            tracing::info!(
                "REDIS_URL not configured; running with zero-dependency in-memory realtime hub, presence, and rate limiter"
            );
            None
        }
    };

    let storage: Arc<dyn Storage> = match cfg.s3.clone() {
        Some(s3) => {
            tracing::info!(bucket = %s3.bucket, endpoint = %s3.endpoint, "using S3/R2 compatible object storage");
            Arc::new(S3Storage::from_config_for_env(s3, &cfg.app_env)?)
        }
        None => {
            let local = Arc::new(LocalStorage::new(cfg.files_dir.clone()));
            match (
                files::all_object_keys(&db).await,
                exports::active_export_object_keys(&db).await,
                imports::active_import_staged_keys(&db).await,
                oarchat_server::notebook::active_notebook_object_keys(&db).await,
                oarchat_server::support::active_support_attachment_keys(&db).await,
            ) {
                (Ok(mut k), Ok(exp_keys), Ok(imp_keys), Ok(nb_keys), Ok(sup_keys)) => {
                    k.extend(exp_keys);
                    k.extend(imp_keys);
                    k.extend(nb_keys);
                    k.extend(sup_keys);
                    log_sweep! { local.cleanup_unreferenced_objects(&k.into_iter().collect(), Duration::from_secs(3600)).await => removed; "removed unreferenced file objects", "failed to clean unreferenced file objects" }
                }
                (f_res, e_res, i_res, n_res, s_res) => {
                    tracing::warn!(
                        files_ok = f_res.is_ok(),
                        exports_ok = e_res.is_ok(),
                        imports_ok = i_res.is_ok(),
                        notebook_ok = n_res.is_ok(),
                        support_ok = s_res.is_ok(),
                        "skipping startup unreferenced object cleanup because one or more key inventories failed"
                    );
                }
            }
            local
        }
    };
    let cn_storage: Option<Arc<dyn Storage>> = cfg.cn_s3.clone().map(|cn| -> Result<Arc<dyn Storage>> {
        tracing::info!(bucket = %cn.bucket, endpoint = %cn.endpoint, region = %cn.region, "configured China regional S3/COS object storage");
        Ok(Arc::new(S3Storage::from_config_for_env(cn, &cfg.app_env)?))
    }).transpose()?;

    let listener = TcpListener::bind(("0.0.0.0", cfg.port))
        .await
        .context("failed to bind port")?;
    let bound_port = listener.local_addr()?.port();
    let public_api_base_url = cfg.public_api_base_url.unwrap_or_else(|| {
        if oarchat_server::config::is_deployed_env(&cfg.app_env) || cfg.app_base_url_explicit {
            cfg.app_base_url.clone()
        } else {
            format!("http://127.0.0.1:{bound_port}")
        }
    });

    if let (Some(email), Some(pwd)) = (
        cfg.admin_bootstrap_email.as_deref(),
        cfg.admin_bootstrap_password.as_deref(),
    ) {
        match ops_web::bootstrap_initial_admin_if_empty(&db, email, &cfg.admin_bootstrap_name, pwd)
            .await
            .context("failed to bootstrap ADMIN_BOOTSTRAP_EMAIL")?
        {
            Some(id) => {
                tracing::info!(operator_id = %id, email, "bootstrapped initial official admin operator")
            }
            None => tracing::info!(
                "admin_operators table is already initialized; skipping ADMIN_BOOTSTRAP_EMAIL"
            ),
        }
    }

    let crypto = ConfigCrypto::new(cfg.config_master_key);
    let seed = build_struct! { BootstrapSeed {
        app_env: cfg.app_env.clone(), fallback_jwt_secret: cfg.jwt_secret.clone(),
        app_base_url: cfg.app_base_url.clone(), public_api_base_url: public_api_base_url.clone(),
        mail_transport: cfg.mail_transport, mail_from: cfg.mail_from, oauth: cfg.oauth.clone(),
        s3: cfg.s3, billing: cfg.billing_seed,
    } };
    let runtime = Arc::new(ArcSwap::from_pointee(
        dynamic_config::seed_and_load_runtime(&db, &crypto, &seed)
            .await
            .context("failed to initialize dynamic platform settings")?,
    ));
    let reload_lock = Arc::new(tokio::sync::Mutex::new(()));
    let _cfg_listener = call_fn! { dynamic_config::spawn_config_listener { cfg.database_url, db.clone(), crypto.clone(), cfg.app_env.clone(), cfg.jwt_secret.clone(), runtime.clone(), reload_lock.clone(), shutdown_rx.clone() } };
    let mail_worker = call_fn! { email_tokens::spawn_mail_worker_with_crypto { db.clone(), Arc::new(DynamicMailer { runtime: runtime.clone() }), crypto.clone(), shutdown_rx.clone() } };

    let web_client = oarchat_server::web_client::WebClientBundle::discover_and_load_for_env(
        cfg.web_client_dir.as_deref(),
        &cfg.app_env,
    );
    let state = call_fn! { AppState::with_optional_redis { db, redis, cfg.jwt_secret, hub, storage, cfg.app_base_url, cfg.trust_proxy_headers, cfg.oauth, shutdown_rx.clone() } }
        .with_trusted_proxy_cidrs(cfg.trusted_proxy_cidrs)
        .with_metrics_bearer_token(cfg.metrics_bearer_token)
        .with_files_dir(cfg.files_dir)
        .with_web_client(web_client)
        .with_cn_stack(cfg.cn_route_secret, cn_storage)
        .with_public_api_base_url(public_api_base_url)
        .with_runtime(runtime, crypto, cfg.app_env)
        .with_demo_sandbox(cfg.demo_sandbox_mode, cfg.demo_reset_interval_hours)
        .with_config_reload_lock(reload_lock)
        .with_analytics(analytics_runtime.clone());

    let (writer_shutdown_tx, writer_shutdown_rx) = watch::channel(false);
    let analytics_writer = oarchat_server::analytics::ingest::spawn_batch_writer(
        analytics_runtime,
        analytics_rx,
        writer_shutdown_rx,
    );
    let analytics_jobs =
        oarchat_server::analytics::jobs::spawn_analytics_jobs(state.clone(), shutdown_rx.clone());
    let monitor_jobs =
        oarchat_server::monitor::jobs::spawn_monitor_jobs(state.clone(), shutdown_rx.clone());

    if cfg.demo_sandbox_mode {
        match db::ensure_demo_sandbox_seeded(&state.db).await {
            Ok(ws_id) => {
                tracing::info!(%ws_id, reset_hours = cfg.demo_reset_interval_hours, "demo sandbox workspace ready")
            }
            Err(err) => tracing::warn!(%err, "failed to seed demo sandbox workspace on startup"),
        }
    }

    log_sweep! { files::cleanup_stale_uploads_for_state(&state).await => reclaimed; "reclaimed expired upload lease objects", "failed to reclaim expired upload leases" }
    log_sweep! { files::cleanup_stale_spool_files_on_startup(&state, Duration::from_secs(900)).await => removed; "removed stale temporary upload spool files", "failed to clean temporary upload spool files" }
    let residual_spool_bytes = state.spool_budget.used_bytes();
    if residual_spool_bytes > 0 {
        tracing::info!(
            residual_spool_bytes,
            "accounted active crash-residual upload spool files into spool budget"
        );
    }
    log_sweep! { files::reconcile_uploaded_files_for_state(&state).await => restored; "restored uploaded state for existing file objects", "failed to reconcile uploaded file state" }
    log_sweep! { ops_web::reconcile_stranded_gc_jobs(&state.db).await => settled; "reconciled stranded running storage GC jobs", "failed to reconcile stranded storage GC jobs" }
    log_sweep! { files::flush_deleted_storage_objects(&state, 256).await => reclaimed; "reclaimed pending deleted file objects", "failed to reclaim pending deleted file objects" }
    log_sweep! { email_tokens::purge_expired_register_otps(&state.db).await => purged; "purged expired registration email OTPs", "expired registration email OTP startup purge failed" }
    log_sweep! { email_tokens::purge_expired_email_tokens(&state.db).await => purged; "purged expired email tokens", "expired email token startup purge failed" }
    log_sweep! { oarchat_server::sso::purge_expired_sso_artifacts(&state.db).await => purged; "purged expired SSO attempts and SAML replay tokens", "expired SSO artifact startup purge failed" }
    log_sweep! { oarchat_server::guests::purge_expired_magic_links(&state.db).await => purged; "purged expired guest magic links", "expired guest magic link startup purge failed" }
    log_sweep! { oarchat_server::slash_commands::purge_expired_response_tokens(&state.db).await => purged; "purged expired slash response tokens", "expired slash response token startup purge failed" }
    log_sweep! { oarchat_server::notebook::purge_expired_trashed_notes(&state.db, 30).await => purged; "purged expired trashed notebook notes", "expired trashed notebook notes startup purge failed" }
    log_sweep! { exports::reconcile_interrupted_exports(&state.db).await => settled; "reconciled interrupted running export jobs", "interrupted export startup reconciliation failed" }
    log_sweep! { exports::purge_expired_exports(&state).await => purged; "purged expired data export archives", "expired data export startup purge failed" }
    log_sweep! { imports::reconcile_interrupted_imports(&state.db).await => settled; "reconciled interrupted running import jobs", "interrupted import startup reconciliation failed" }
    log_sweep! { imports::purge_stale_staged_imports(&state).await => purged; "purged stale staged import previews", "stale staged import startup purge failed" }
    match oarchat_server::billing::run_billing_lifecycle_sweep_for_state(&state).await {
        Ok(out) => {
            if out.trials_frozen + out.grace_frozen + out.cleanup_warned + out.storages_cleaned > 0
            {
                tracing::info!(?out, "completed startup billing lifecycle sweep");
            }
        }
        Err(err) => tracing::warn!(%err, "startup billing lifecycle sweep failed"),
    }

    let lease_sweeper = files::spawn_storage_lease_sweeper(state.clone(), Duration::from_secs(60));
    let push_worker = push::spawn_push_worker_for_state(state.clone(), shutdown_rx.clone());
    let schedules_worker = oarchat_server::schedules::spawn_scheduled_messages_worker(
        state.clone(),
        shutdown_rx.clone(),
    );
    let demo_reset_worker = cfg.demo_sandbox_mode.then(|| {
        db::spawn_demo_sandbox_reset_worker(
            state.db.clone(),
            cfg.demo_reset_interval_hours,
            shutdown_rx.clone(),
        )
    });
    let (purge_state, mut purge_stop) = (state.clone(), shutdown_rx.clone());
    let purge_handle = tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(3600));
        tick.tick().await;
        loop {
            tokio::select! { _ = purge_stop.wait_for(|&s| s) => break, _ = tick.tick() => {} }
            let days = purge_state
                .runtime
                .load()
                .ops_self
                .soft_deleted_purge_days
                .clamp(0, 3650) as i32;
            log_sweep! { db::purge_soft_deleted_messages(&purge_state.db, days).await => purged, days; "purged expired soft-deleted messages", "soft-deleted message purge tick failed" }
            log_sweep! { auth::purge_expired_sessions(&purge_state.db).await => purged; "purged expired user sessions", "expired user session purge tick failed" }
            log_sweep! { email_tokens::purge_expired_register_otps(&purge_state.db).await => purged; "purged expired registration email OTPs", "expired registration email OTP purge tick failed" }
            log_sweep! { email_tokens::purge_expired_email_tokens(&purge_state.db).await => purged; "purged expired email tokens", "expired email token purge tick failed" }
            log_sweep! { oarchat_server::sso::purge_expired_sso_artifacts(&purge_state.db).await => purged; "purged expired SSO attempts and SAML replay tokens", "expired SSO artifact purge tick failed" }
            log_sweep! { oarchat_server::guests::purge_expired_magic_links(&purge_state.db).await => purged; "purged expired guest magic links", "expired guest magic link purge tick failed" }
            log_sweep! { oarchat_server::slash_commands::purge_expired_response_tokens(&purge_state.db).await => purged; "purged expired slash response tokens", "expired slash response token purge tick failed" }
            log_sweep! { oarchat_server::notebook::purge_expired_trashed_notes(&purge_state.db, 30).await => purged; "purged expired trashed notebook notes", "expired trashed notebook notes purge tick failed" }
            log_sweep! { exports::purge_expired_exports(&purge_state).await => purged; "purged expired data export archives", "expired data export purge tick failed" }
            log_sweep! { imports::purge_stale_staged_imports(&purge_state).await => purged; "purged stale staged import previews", "stale staged import purge tick failed" }
            log_sweep! { oarchat_server::ee::sync_pending_relay_revocations(&purge_state).await => synced; "synced pending revoked license JTIs to push relay", "pending license revocation relay sync failed" }
            match oarchat_server::billing::run_billing_lifecycle_sweep_for_state(&purge_state).await
            {
                Ok(out) => {
                    if out.trials_frozen
                        + out.grace_frozen
                        + out.cleanup_warned
                        + out.storages_cleaned
                        > 0
                    {
                        tracing::info!(?out, "completed periodic billing lifecycle sweep");
                    }
                }
                Err(err) => tracing::warn!(%err, "periodic billing lifecycle sweep failed"),
            }
        }
    });

    let admin_handle = match cfg.admin_bind {
        Some(ref addr) => {
            let al = TcpListener::bind(addr.as_str())
                .await
                .with_context(|| format!("failed to bind OARCHAT_ADMIN_BIND `{addr}`"))?;
            let bound_addr = al.local_addr()?;
            if state.is_deployed_env() {
                let cidrs = &state.runtime.load().ops_self.admin_allowed_cidrs;
                if !oarchat_server::net_guard::is_loopback_ip(bound_addr.ip()) && cidrs.is_empty() {
                    bail!(
                        "refusing to bind OARCHAT_ADMIN_BIND to non-loopback address `{bound_addr}` in production/staging with empty admin_allowed_cidrs; configure ADMIN_ALLOWED_CIDRS or bind to 127.0.0.1"
                    );
                }
                if cidrs
                    .iter()
                    .any(|entry| oarchat_server::net_guard::is_overly_broad_admin_cidr(entry))
                {
                    bail!(
                        "refusing to start OARCHAT_ADMIN_BIND `{bound_addr}` in production/staging with overly broad ADMIN_ALLOWED_CIDRS (non-loopback IPv4 < /16 or IPv6 < /48 such as 0.0.0.0/0 or 172.16.0.0/12); list only exact proxy or VPN CIDRs"
                    );
                }
            }
            tracing::info!(addr = %bound_addr, "OarChat Official Web Admin Console listening (internal staff only)");
            let (app, mut stop) = (ops_web::router(state.clone()), shutdown_rx.clone());
            Some(tokio::spawn(async move {
                let _ = serve_tcp(al, app, async move {
                    let _ = stop.wait_for(|&s| s).await;
                })
                .await;
            }))
        }
        None => None,
    };

    let analytics_ingest_handle = match cfg.analytics.ingest_bind {
        Some(ref addr) => {
            let al = TcpListener::bind(addr.as_str())
                .await
                .with_context(|| format!("failed to bind ANALYTICS_INGEST_BIND `{addr}`"))?;
            let bound_addr = al.local_addr()?;
            tracing::info!(addr = %bound_addr, "OarChat Pulse dedicated ingest listener active");
            let (app, mut stop) = (
                oarchat_server::analytics::ingest::dedicated_ingest_router(state.clone()),
                shutdown_rx.clone(),
            );
            Some(tokio::spawn(async move {
                let _ = serve_tcp(al, app, async move {
                    let _ = stop.wait_for(|&s| s).await;
                })
                .await;
            }))
        }
        None => None,
    };

    let ws_metrics = state.metrics.clone();
    tracing::info!(port = bound_port, "OarChat API listening");
    serve_tcp(listener, api::router(state), shutdown_signal(shutdown_tx))
        .await
        .context("server failed")?;

    // Wait for HTTP listeners (main + optional dedicated :8092 ingest + admin) to stop accepting
    // requests BEFORE signaling `analytics_writer` to drain and exit (prevents dropping late in-flight events).
    for h in admin_handle.into_iter().chain(analytics_ingest_handle) {
        let _ = tokio::time::timeout(Duration::from_secs(5), h).await;
    }
    let _ = writer_shutdown_tx.send(true);
    let _ = tokio::time::timeout(Duration::from_secs(10), analytics_writer).await;

    for h in demo_reset_worker.into_iter().chain([
        lease_sweeper,
        push_worker,
        schedules_worker,
        purge_handle,
        analytics_jobs,
        monitor_jobs,
    ]) {
        let _ = tokio::time::timeout(Duration::from_secs(5), h).await;
    }
    let _ = tokio::time::timeout(Duration::from_secs(10), mail_worker).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while ws_metrics.active_ws_connections() > 0 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    Ok(())
}

async fn shutdown_signal(shutdown_tx: watch::Sender<bool>) {
    let ctrl_c = async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::warn!(?error, "failed to listen for SIGINT");
        }
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => {
                sig.recv().await;
            }
            Err(error) => {
                tracing::warn!(?error, "failed to listen for SIGTERM");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! { () = ctrl_c => {}, () = terminate => {} }
    tracing::info!("shutdown signal received; draining connections");
    let _ = shutdown_tx.send(true);
}
