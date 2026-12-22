//! Runs the real binary against a temporary database.

mod common;

use std::{
    path::Path,
    process::{Command, Output},
};

use canary_lite::{db::Db, token::Secret};
use common::FakeDiscord;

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

fn test_alert(webhook_url: &str) -> Output {
    let dir = tempfile::tempdir().unwrap();
    Command::new(env!("CARGO_BIN_EXE_canary-lite"))
        .arg("test-alert")
        .env("DATABASE_PATH", dir.path().join("test.db"))
        .env("DISCORD_WEBHOOK_URL", webhook_url)
        .output()
        .unwrap()
}

// `Command` blocks its thread, so the fake webhook needs another one to run on.
#[tokio::test(flavor = "multi_thread")]
async fn test_alert_sends_one_message_that_cannot_mention_anyone() {
    let discord = FakeDiscord::start(&[]).await;

    let output = test_alert(&discord.url);

    assert!(output.status.success(), "{output:?}");
    let received = discord.received();
    assert_eq!(received.len(), 1);
    let no_mentions = serde_json::json!({ "parse": [] });
    assert_eq!(received[0].1["allowed_mentions"], no_mentions);
}

#[tokio::test(flavor = "multi_thread")]
async fn test_alert_failures_exit_with_an_error_and_hide_the_url() {
    let discord = FakeDiscord::start(&[(404, None)]).await;

    for url in [
        discord.url.as_str(),                // rejected
        "http://127.0.0.1:1/webhook-secret", // nothing listening
        "htps://example.com/webhook-secret", // typo
    ] {
        let output = test_alert(url);

        assert!(!output.status.success());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(!stderr.contains("webhook-secret"), "{stderr}");
    }
}
