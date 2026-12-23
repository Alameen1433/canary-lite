//! Sends real HTTP requests to the server.

use std::{
    io::{BufRead, BufReader},
    net::SocketAddr,
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::Duration,
};

use canary_lite::{
    db::Db,
    server,
    token::{Secret, TokenKind},
};
use reqwest::{Client, Method};
use sqlx::SqlitePool;
use tempfile::TempDir;
use tokio::net::TcpListener;

struct TestServer {
    address: SocketAddr,
    db: Db,
    path: PathBuf,
    _dir: TempDir,
}

impl TestServer {
    async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        let db = Db::open(&path).await.unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(server::serve(listener, db.clone(), vec![]));
        Self {
            address,
            db,
            path,
            _dir: dir,
        }
    }

    async fn add_token(&self) -> (i64, Secret) {
        add_token(&self.db).await
    }

    fn url(&self, secret: &Secret) -> String {
        format!("http://{}/{}", self.address, secret.expose())
    }

    async fn hits(&self) -> Vec<(i64, String, Option<String>)> {
        let pool = SqlitePool::connect(self.path.to_str().unwrap())
            .await
            .unwrap();
        sqlx::query_as("SELECT token_id, ip, user_agent FROM hits")
            .fetch_all(&pool)
            .await
            .unwrap()
    }
}

async fn add_token(db: &Db) -> (i64, Secret) {
    let secret = Secret::generate().unwrap();
    let note = "test".parse().unwrap();
    let id = db
        .create_token(TokenKind::Url, &secret, &note, 0)
        .await
        .unwrap();
    (id, secret)
}

#[tokio::test]
async fn hit_is_stored_with_socket_address_and_truncated_user_agent() {
    let server = TestServer::start().await;
    let (id, secret) = server.add_token().await;

    Client::new()
        .get(server.url(&secret))
        .header("user-agent", "x".repeat(5000))
        .header("x-forwarded-for", "198.51.100.1")
        .send()
        .await
        .unwrap();

    let expected = (id, "127.0.0.1".to_owned(), Some("x".repeat(256)));
    assert_eq!(server.hits().await, [expected]);
}

#[tokio::test]
async fn every_method_counts_as_a_hit() {
    let server = TestServer::start().await;
    let (_, secret) = server.add_token().await;

    for method in [Method::HEAD, Method::POST, Method::OPTIONS] {
        let request = Client::new().request(method, server.url(&secret));
        request.send().await.unwrap();
    }

    assert_eq!(server.hits().await.len(), 3);
}

#[tokio::test]
async fn response_does_not_reveal_whether_a_token_exists() {
    let server = TestServer::start().await;
    let (_, active) = server.add_token().await;
    let (revoked_id, revoked) = server.add_token().await;
    server.db.revoke_token(revoked_id, 0).await.unwrap();

    let mut responses = Vec::new();
    for url in [
        format!("http://{}/", server.address),
        format!("http://{}/some/other/path?q=1", server.address),
        server.url(&Secret::generate().unwrap()),
        server.url(&revoked),
        server.url(&active),
    ] {
        let response = Client::new().get(url).send().await.unwrap();
        let status = response.status();
        let mut headers = response.headers().clone();
        headers.remove("date");
        responses.push((status, headers, response.text().await.unwrap()));
    }

    assert!(responses.iter().all(|response| *response == responses[0]));
    // Only the active token was recorded, so the comparison covered a real hit.
    assert_eq!(server.hits().await.len(), 1);
}

/// Stops the server process even if the test panics.
struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Runs the real binary, so this covers the logging setup users get.
#[tokio::test]
async fn logs_never_contain_secrets_or_paths() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let db = Db::open(&path).await.unwrap();
    let (_, secret) = add_token(&db).await;
    let mut child = KillOnDrop(
        Command::new(env!("CARGO_BIN_EXE_canary-lite"))
            .args(["serve", "--bind", "127.0.0.1:0"])
            .env("DATABASE_PATH", &path)
            .env("DISCORD_WEBHOOK_URL", "http://127.0.0.1:1/webhook-secret")
            .env("RUST_LOG", "trace")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut lines = BufReader::new(child.0.stdout.take().unwrap()).lines();
    let started = lines.next().unwrap().unwrap();
    let address = started.rsplit(' ').next().unwrap();

    let get = |path: &str| Client::new().get(format!("http://{address}/{path}")).send();
    get("some-private-path").await.unwrap();
    get(secret.expose()).await.unwrap();
    // Leave time for an alert to fail, then break the database, so both errors are logged.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let pool = SqlitePool::connect(path.to_str().unwrap()).await.unwrap();
    sqlx::query("ALTER TABLE hits RENAME TO gone")
        .execute(&pool)
        .await
        .unwrap();
    get(secret.expose()).await.unwrap();
    drop(child);

    let logs: Vec<String> = lines.map(Result::unwrap).collect();
    assert!(logs.len() >= 3, "expected a hit and two errors: {logs:?}");
    for line in logs {
        assert!(!line.contains(secret.expose()), "{line}");
        assert!(!line.contains("some-private-path"), "{line}");
        assert!(!line.contains("webhook-secret"), "{line}");
    }
}

#[tokio::test]
async fn document_pixel_is_identical_before_and_after_revocation() {
    let server = TestServer::start().await;
    let secret = Secret::generate().unwrap();
    let note = "document".parse().unwrap();
    let id = server
        .db
        .create_token(TokenKind::Docx, &secret, &note, 0)
        .await
        .unwrap();
    let client = Client::new();
    let url = server.url(&secret);
    // Older documents still use the bare URL.
    assert_eq!(client.get(&url).send().await.unwrap().status(), 404);
    for path in [&url, &url, &server.url(&Secret::generate().unwrap())] {
        let response = client.get(format!("{path}.gif")).send().await.unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["content-type"], "image/gif");
        assert_eq!(response.headers()["cache-control"], "no-store");
        assert_eq!(
            response.bytes().await.unwrap().as_ref(),
            include_bytes!("../src/docx/pixel.gif")
        );
        server.db.revoke_token(id, 1).await.unwrap();
    }
    assert_eq!(server.hits().await.len(), 2);
}
