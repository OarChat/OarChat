use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{Connection, Executor, PgConnection, PgPool};
use std::str::FromStr;
use std::sync::{Arc, Once};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use uuid::Uuid;

static ENV_INIT: Once = Once::new();

pub fn test_database_url() -> String {
    ENV_INIT.call_once(|| {
        let _ = dotenvy::dotenv();
    });
    std::env::var("TEST_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))
        .unwrap_or_else(|_| "postgres://omachat:omachat@127.0.0.1:5432/omachat".to_string())
}

/// Isolated per-test PostgreSQL schema (`_sqlx_test_<uuid>`).
///
/// Works without `CREATEDB` / superuser privileges, never writes to `public`,
/// and drops its entire schema `CASCADE` when dropped (including on panic).
pub struct TestDb {
    pub pool: PgPool,
    pub schema: String,
    base_url: String,
    _permit: OwnedSemaphorePermit,
}

impl TestDb {
    pub async fn new() -> Self {
        let owned_permit = Semaphore::acquire_many_owned(global_semaphore(), 1)
            .await
            .expect("db test semaphore closed");

        let base_url = test_database_url();
        let schema = format!("_sqlx_test_{}", Uuid::new_v4().simple());

        let base_opts =
            PgConnectOptions::from_str(&base_url).expect("invalid DATABASE_URL for TestDb");
        let mut admin_conn = PgConnection::connect_with(&base_opts)
            .await
            .expect("failed to connect to PostgreSQL for TestDb setup");

        // Ensure pg_trgm exists in public if not already created, then create
        // our disposable test schema.
        let _ = sqlx::query("CREATE EXTENSION IF NOT EXISTS pg_trgm")
            .execute(&mut admin_conn)
            .await;
        sqlx::query(sqlx::AssertSqlSafe(format!("CREATE SCHEMA \"{schema}\"")))
            .execute(&mut admin_conn)
            .await
            .expect("failed to create isolated test schema");
        let _ = admin_conn.close().await;

        let schema_for_hook = schema.clone();
        let pool = PgPoolOptions::new()
            .max_connections(5)
            .after_connect(move |conn, _meta| {
                let schema = schema_for_hook.clone();
                Box::pin(async move {
                    conn.execute(sqlx::AssertSqlSafe(format!(
                        "SET search_path TO \"{schema}\", public; SET application_name = '{schema}';"
                    )))
                    .await?;
                    Ok(())
                })
            })
            .connect_with(base_opts)
            .await
            .expect("failed to create schema-scoped PgPool");

        sqlx::migrate!("./migrations")
            .run(&pool)
            .await
            .expect("failed to run migrations in isolated test schema");

        Self {
            pool,
            schema,
            base_url,
            _permit: owned_permit,
        }
    }
}

fn global_semaphore() -> Arc<Semaphore> {
    use std::sync::OnceLock;
    static SEM: OnceLock<Arc<Semaphore>> = OnceLock::new();
    SEM.get_or_init(|| Arc::new(Semaphore::new(8))).clone()
}

impl Drop for TestDb {
    fn drop(&mut self) {
        let base_url = self.base_url.clone();
        let schema = self.schema.clone();
        // Never await `self.pool.close()` here: `#[tokio::test]` runs on a
        // single-threaded runtime whose pool tasks cannot make progress while
        // `Drop` blocks the thread in `.join()`. Dropping the schema over an
        // independent connection is lock-free once queries are idle; if a test
        // panicked mid-transaction, terminate backends still inside a tx first.
        let _ = std::thread::spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            rt.block_on(async move {
                let Ok(opts) = PgConnectOptions::from_str(&base_url) else {
                    return;
                };
                let Ok(mut conn) = PgConnection::connect_with(&opts).await else {
                    return;
                };
                let _ = sqlx::query(
                    "SELECT pg_terminate_backend(pid)
                     FROM pg_stat_activity
                     WHERE datname = current_database()
                       AND application_name = $1
                       AND pid <> pg_backend_pid()",
                )
                .bind(&schema)
                .execute(&mut conn)
                .await;
                let _ = sqlx::query("SET lock_timeout = '5s'")
                    .execute(&mut conn)
                    .await;
                let _ = sqlx::query(sqlx::AssertSqlSafe(format!(
                    "DROP SCHEMA IF EXISTS \"{schema}\" CASCADE"
                )))
                .execute(&mut conn)
                .await;
                let _ = conn.close().await;
            });
        })
        .join();
    }
}
