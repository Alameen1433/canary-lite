//! Runs the real binary against a temporary database.

use std::{
    path::Path,
    process::{Command, Output},
};

use canary_lite::{db::Db, token::Secret};

fn canary(database: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_canary-lite"))
        .args(args)
        .env("DATABASE_PATH", database)
        .env("BASE_URL", "https://example.com")
        .output()
        .unwrap()
}

#[tokio::test]
async fn created_url_works_until_the_token_is_revoked() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");

    let created = canary(&path, &["create", "--note", "wiki page"]);
    assert!(created.status.success(), "{created:?}");
    let stdout = String::from_utf8(created.stdout).unwrap();
    let secret = stdout
        .lines()
        .find_map(|line| line.strip_prefix("https://example.com/"))
        .and_then(Secret::parse)
        .expect("create should print a token URL");

    let db = Db::open(&path).await.unwrap();
    let id = db.find_active_token(&secret).await.unwrap().unwrap();
    assert_eq!(db.list_tokens().await.unwrap()[0].note, "wiki page");

    let revoked = canary(&path, &["revoke", &id.to_string()]);
    assert!(revoked.status.success(), "{revoked:?}");
    assert_eq!(db.find_active_token(&secret).await.unwrap(), None);
}

#[test]
fn revoking_an_unknown_token_exits_with_an_error() {
    let dir = tempfile::tempdir().unwrap();

    let output = canary(&dir.path().join("test.db"), &["revoke", "99"]);

    assert!(!output.status.success());
}
