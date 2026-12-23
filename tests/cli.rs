//! Runs the real binary against a temporary database.

mod common;

use std::{
    io::{Cursor, Read},
    path::Path,
    process::{Command, Output},
};

use canary_lite::{
    db::Db,
    token::{Secret, TokenKind},
};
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

async fn create_token(db: &Db) -> i64 {
    db.create_token(
        TokenKind::Url,
        &Secret::generate().unwrap(),
        &"wiki".parse().unwrap(),
        0,
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn hits_shows_only_the_selected_tokens_history_even_after_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let db = Db::open(&path).await.unwrap();
    let id = create_token(&db).await;
    let other = create_token(&db).await;
    let ip = "192.0.2.1".parse().unwrap();
    db.record_hit(other, ip, Some("other"), 90).await.unwrap();
    db.record_hit(id, ip, None, 60).await.unwrap();
    db.record_hit(id, "::1".parse().unwrap(), Some("client\x1b[2J"), 60)
        .await
        .unwrap();
    db.record_hit(id, ip, Some("earliest"), 1).await.unwrap();
    db.revoke_token(id, 100).await.unwrap();

    let output = canary(&path, &["hits", &id.to_string()]);
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.find("client") < stdout.find("earliest"), "{stdout}");
    assert_eq!(stdout.matches("192.0.2.1").count(), 2);
    assert!(!stdout.contains("other"));
    assert!(!stdout.contains('\x1b'), "terminal codes must be escaped");
}

#[tokio::test]
async fn hits_distinguishes_empty_history_from_an_unknown_token() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let db = Db::open(&path).await.unwrap();
    let id = create_token(&db).await;

    let empty = canary(&path, &["hits", &id.to_string()]);
    assert!(empty.status.success(), "{empty:?}");

    let unknown = canary(&path, &["hits", "99"]);
    assert!(!unknown.status.success());
}

#[tokio::test]
async fn hits_reports_overflow_separately_from_stored_visits() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let db = Db::open(&path).await.unwrap();
    let id = create_token(&db).await;
    let limit = canary_lite::db::MAX_STORED_HITS_PER_MINUTE;
    for _ in 0..limit + 37 {
        db.record_hit(id, "192.0.2.1".parse().unwrap(), None, 1)
            .await
            .unwrap();
    }

    let output = canary(&path, &["hits", &id.to_string()]);
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout.matches("192.0.2.1").count(), limit as usize);
    assert!(stdout.contains("37"), "{stdout}");
}

#[tokio::test]
async fn hits_spanning_several_pages_are_each_shown_once_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let db = Db::open(&path).await.unwrap();
    let id = create_token(&db).await;
    let total = canary_lite::db::HITS_PAGE_SIZE + 8;
    for n in 0..total {
        // Nine hits share each timestamp, so the page break falls between equals.
        let now = n / 9 * 60;
        let agent = format!("visit-{n}.");
        db.record_hit(id, "192.0.2.1".parse().unwrap(), Some(&agent), now)
            .await
            .unwrap();
    }

    let output = canary(&path, &["hits", &id.to_string()]);

    let stdout = String::from_utf8(output.stdout).unwrap();
    let shown: Vec<i64> = stdout
        .split("visit-")
        .skip(1)
        .map(|rest| rest.split('.').next().unwrap().parse().unwrap())
        .collect();
    assert_eq!(shown, (0..total).rev().collect::<Vec<_>>());
}

#[tokio::test]
async fn docx_links_to_its_token_without_mentioning_what_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");

    let output = canary(&path, &["create", "--docx", "--note", "HR folder"]);

    assert!(output.status.success(), "{output:?}");
    let mut archive = zip::ZipArchive::new(Cursor::new(output.stdout)).unwrap();
    let mut part = |name: &str| {
        let mut xml = String::new();
        archive
            .by_name(name)
            .unwrap()
            .read_to_string(&mut xml)
            .unwrap();
        xml
    };
    let body = part("word/document.xml");
    assert!(body.contains("w:footerReference"));
    assert!(!body.contains("w:drawing"));
    assert!(part("word/_rels/document.xml.rels").contains("Target=\"footer1.xml\""));
    let footer = part("word/footer1.xml");
    let links = part("word/_rels/footer1.xml.rels");
    assert!(links.contains("TargetMode=\"External\""));
    let mut content = String::new();
    for index in 0..archive.len() {
        let mut file = archive.by_index(index).unwrap();
        file.read_to_string(&mut content).unwrap();
    }
    let secret = links
        .split("https://example.com/")
        .nth(1)
        .and_then(|rest| Secret::parse(rest.split('"').next()?.strip_suffix(".gif")?))
        .expect("the document should link to a token URL");
    let db = Db::open(&path).await.unwrap();
    let url = format!("https://example.com/{}.gif", secret.expose());
    assert!(footer.contains(&format!(r#"INCLUDEPICTURE "{url}" \d"#)));
    assert!(footer.contains(r#"r:link="rId1""#));
    let listed = canary(&path, &["list"]);
    assert!(String::from_utf8(listed.stdout).unwrap().contains(&url));
    assert!(db.find_active_token(&secret).await.unwrap().is_some());
    assert_eq!(db.list_tokens().await.unwrap()[0].kind, TokenKind::Docx);
    assert!(!content.to_lowercase().contains("canary"));
    assert!(!content.contains("HR folder"));
}

#[test]
fn demo_is_offline_and_never_opens_the_configured_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unused.db");
    let replay = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_canary-lite"))
            .args(args)
            .env("DATABASE_PATH", &path)
            .env_remove("BASE_URL")
            .env_remove("DISCORD_WEBHOOK_URL")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let transcript = replay(&["demo"]);
    assert_eq!(transcript, replay(&["demo", "--plain"]));
    assert!(!path.exists());
    assert!(!transcript.contains('\x1b'));
    assert!(transcript.contains("link preview (Slack)"));
    assert!(transcript.contains("00:03  HELD"));
    assert!(transcript.contains("10 visits / 6 simulated alerts"));
}
