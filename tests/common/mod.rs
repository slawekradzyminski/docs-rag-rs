//! Test support: PostgreSQL from `TEST_DATABASE_URL` (a `postgres://user:pass@host:port` server
//! URL), or else a throwaway container of the production image on a random 127.0.0.1 port,
//! removed when the test process exits. Without Docker the database tests fail when `CI` is set
//! and are skipped (with a `SKIPPED:` line on stderr) locally. Every test gets a fresh database.

// `allow`, not `expect`: whether an item is dead differs between the test binaries that include
// this module, so an expectation would go unfulfilled in some of them.
#![allow(
    dead_code,
    reason = "each test binary uses a different part of the support code"
)]

use std::io::Write as _;
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use sqlx::PgPool;

/// The production PostgreSQL image (awesome-localstack's Compose pin).
const IMAGE: &str = "postgres:16.14-bookworm@sha256:92620daddcd947f8d5ab5ba66e848702fe443d87fed30c4cea8e389fd78dfc55";

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// The PostgreSQL server URL, or `None` when the database tests are skipped.
fn server_url() -> Option<&'static str> {
    static URL: OnceLock<Option<String>> = OnceLock::new();
    URL.get_or_init(|| {
        if let Ok(url) = std::env::var("TEST_DATABASE_URL") {
            return Some(url.trim_end_matches('/').to_owned());
        }
        let docker = Command::new("docker")
            .args(["info", "--format", "{{.ServerVersion}}"])
            .output()
            .is_ok_and(|out| out.status.success());
        if !docker {
            assert!(
                std::env::var_os("CI").is_none(),
                "Docker is not available and TEST_DATABASE_URL is not set: \
                 the integration tests need PostgreSQL in CI"
            );
            // Written to the real stderr: the test harness would swallow `eprintln!`.
            let _ = writeln!(
                std::io::stderr(),
                "SKIPPED: database tests (Docker is not available and TEST_DATABASE_URL is not set)"
            );
            return None;
        }
        Some(start_container())
    })
    .as_deref()
}

/// A PostgreSQL container on a random local port, removed once this test process is gone.
fn start_container() -> String {
    let name = format!(
        "docs-rag-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let started = Command::new("docker")
        .args([
            "run",
            "-d",
            "--rm",
            "--name",
            &name,
            "-p",
            "127.0.0.1::5432",
        ])
        .args(["-e", "POSTGRES_PASSWORD=postgres"])
        .args(["--tmpfs", "/var/lib/postgresql/data", IMAGE])
        .args(["-c", "max_connections=300", "-c", "fsync=off"])
        .output()
        .expect("docker run");
    assert!(
        started.status.success(),
        "cannot start {name}: {}",
        String::from_utf8_lossy(&started.stderr)
    );
    // Removes the container once this process is gone, however the tests end.
    #[expect(
        clippy::zombie_processes,
        reason = "the watcher outlives this process on purpose"
    )]
    Command::new("sh")
        .arg("-c")
        .arg(format!(
            "while kill -0 {} 2>/dev/null; do sleep 1; done; docker rm -f {name} >/dev/null 2>&1",
            std::process::id()
        ))
        .spawn()
        .expect("container watcher");
    let mapping = Command::new("docker")
        .args(["port", &name, "5432/tcp"])
        .output()
        .expect("docker port");
    let mapping = String::from_utf8_lossy(&mapping.stdout);
    let port: u16 = mapping
        .lines()
        .next()
        .and_then(|line| line.rsplit(':').next())
        .and_then(|port| port.trim().parse().ok())
        .unwrap_or_else(|| panic!("no port mapping for {name}: {mapping:?}"));
    format!("postgres://postgres:postgres@127.0.0.1:{port}")
}

/// The URL of a new, empty database, or `None` when the database tests are skipped.
pub async fn fresh_database_url() -> Option<String> {
    let server = server_url()?;
    let name = format!(
        "t{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    );
    let mut last = None;
    for _ in 0..120 {
        match PgPool::connect(&format!("{server}/postgres")).await {
            Ok(pool) => {
                sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}")))
                    .execute(&pool)
                    .await
                    .expect("create test database");
                pool.close().await;
                return Some(format!("{server}/{name}"));
            }
            Err(error) => {
                last = Some(error);
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    }
    panic!("PostgreSQL did not start: {last:?}");
}

/// A migrated pool on a fresh database, or `None` when the database tests are skipped.
pub async fn migrated_pool() -> Option<PgPool> {
    let url = fresh_database_url().await?;
    Some(
        docs_rag_rs::db::connect_and_migrate(&url)
            .await
            .expect("migrate"),
    )
}
