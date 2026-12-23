//! A database whose migrations were applied from files with other line endings still opens.

use plume_server::Config;
use sha2::{Digest, Sha384};

#[tokio::test]
async fn migrations_applied_with_other_line_endings_are_accepted() {
    let dir = tempfile::tempdir().unwrap();
    let config = Config::for_dirs(dir.path().join("games"), dir.path().join("data"));
    std::fs::create_dir_all(&config.data_dir).unwrap();
    let pool = plume_server::db::open(&config).await.unwrap();

    // Pretend migration 1 was applied by a server built from a Windows (CRLF) checkout.
    let migrator = sqlx::migrate!("./migrations");
    let first = migrator.iter().next().unwrap();
    let crlf = first.sql.replace("\r\n", "\n").replace('\n', "\r\n");
    let lf = first.sql.replace("\r\n", "\n");
    let other = if first.sql.contains("\r\n") { lf } else { crlf };
    sqlx::query("UPDATE _sqlx_migrations SET checksum = ? WHERE version = ?")
        .bind(Sha384::digest(other.as_bytes()).to_vec())
        .bind(first.version)
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;

    let pool = plume_server::db::open(&config).await.expect("opens again");
    let stored: Vec<u8> =
        sqlx::query_scalar("SELECT checksum FROM _sqlx_migrations WHERE version = ?")
            .bind(first.version)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(stored, first.checksum.to_vec());

    // A real change is still refused.
    sqlx::query("UPDATE _sqlx_migrations SET checksum = ? WHERE version = ?")
        .bind(vec![0u8; 48])
        .bind(first.version)
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    assert!(plume_server::db::open(&config).await.is_err());
}
