//! Alert delivery against a fake Discord. Most tests pass in the time, so they
//! can cross a cooldown instantly.

mod common;

use std::{net::IpAddr, path::PathBuf, time::Duration};

use canary_lite::{
    alert::{self, discord::Webhook, send_next},
    db::{ALERT_COOLDOWN_SECONDS, Db, MAX_ALERTS_PER_MINUTE, MAX_STORED_HITS_PER_MINUTE},
    token::{Secret, TokenKind},
};
use common::{FakeDiscord, Reply};
use tempfile::TempDir;

const NOW: i64 = 1_000_000;

struct Setup {
    db: Db,
    path: PathBuf,
    discord: FakeDiscord,
    webhook: Webhook,
    _dir: TempDir,
}

impl Setup {
    async fn new(replies: &[Reply]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        let discord = FakeDiscord::start(replies).await;
        Self {
            db: Db::open(&path).await.unwrap(),
            path,
            webhook: Webhook::new(&discord.url).unwrap(),
            discord,
            _dir: dir,
        }
    }

    async fn add_token(&self, note: &str) -> i64 {
        let secret = Secret::generate().unwrap();
        let note = note.parse().unwrap();
        self.db
            .create_token(TokenKind::Url, &secret, &note, 0)
            .await
            .unwrap()
    }

    async fn hit(&self, token_id: i64, now: i64) {
        let ip: IpAddr = "203.0.113.7".parse().unwrap();
        self.db.record_hit(token_id, ip, None, now).await.unwrap();
    }

    /// Sends everything that is due at `now` and returns how many that was.
    async fn send_all(&self, now: i64) -> i64 {
        let mut sent = 0;
        while send_next(&self.db, &self.webhook, now).await.unwrap() {
            sent += 1;
        }
        sent
    }

    fn last_message(&self) -> String {
        let received = self.discord.received();
        let (_, body) = received.last().unwrap();
        body["content"].as_str().unwrap().to_owned()
    }
}

#[tokio::test]
async fn each_hit_is_reported_only_once() {
    let setup = Setup::new(&[]).await;
    let id = setup.add_token("test").await;
    setup.hit(id, NOW).await;

    assert_eq!(setup.send_all(NOW).await, 1);
    assert_eq!(setup.send_all(NOW + ALERT_COOLDOWN_SECONDS).await, 0);
}

#[tokio::test]
async fn suppressed_hits_are_summarised_when_the_cooldown_ends() {
    let setup = Setup::new(&[]).await;
    let id = setup.add_token("test").await;
    setup.hit(id, NOW).await;
    setup.send_all(NOW).await;
    for _ in 0..7 {
        setup.hit(id, NOW + 1).await;
    }

    assert_eq!(setup.send_all(NOW + ALERT_COOLDOWN_SECONDS - 1).await, 0);
    // No further hit arrives: the passing of time alone triggers the summary.
    assert_eq!(setup.send_all(NOW + ALERT_COOLDOWN_SECONDS).await, 1);
    assert!(setup.last_message().contains("7 hits"));
}

#[tokio::test]
async fn hits_that_were_only_counted_still_trigger_a_summary() {
    let setup = Setup::new(&[]).await;
    let id = setup.add_token("test").await;
    for _ in 0..MAX_STORED_HITS_PER_MINUTE {
        setup.hit(id, NOW).await;
    }
    setup.send_all(NOW).await;
    for _ in 0..4 {
        setup.hit(id, NOW + 1).await;
    }

    assert_eq!(setup.send_all(NOW + ALERT_COOLDOWN_SECONDS).await, 1);
    assert!(setup.last_message().contains("4 hits"));
    assert_eq!(setup.send_all(NOW + 2 * ALERT_COOLDOWN_SECONDS).await, 0);
}

#[tokio::test]
async fn hits_arriving_while_an_alert_is_sent_are_left_for_the_next_one() {
    let setup = Setup::new(&[]).await;
    let id = setup.add_token("test").await;
    setup.hit(id, NOW).await;
    let alert = setup.db.next_alert(NOW).await.unwrap().unwrap();
    setup.hit(id, NOW).await;

    setup.db.mark_alerted(&alert, NOW).await.unwrap();

    assert_eq!(setup.send_all(NOW + ALERT_COOLDOWN_SECONDS).await, 1);
}

#[tokio::test]
async fn global_cap_delays_first_alerts_without_dropping_them() {
    let setup = Setup::new(&[]).await;
    for _ in 0..MAX_ALERTS_PER_MINUTE + 3 {
        let id = setup.add_token("test").await;
        setup.hit(id, NOW).await;
    }

    assert_eq!(setup.send_all(NOW).await, MAX_ALERTS_PER_MINUTE);
    assert_eq!(setup.send_all(NOW + 59).await, 0);
    assert_eq!(setup.send_all(NOW + 60).await, 3);
}

#[tokio::test]
async fn first_alerts_go_ahead_of_repeat_alerts() {
    let setup = Setup::new(&[]).await;
    let noisy = setup.add_token("noisy").await;
    setup.hit(noisy, NOW).await;
    setup.send_all(NOW).await;
    let later = NOW + ALERT_COOLDOWN_SECONDS;
    setup.hit(noisy, later).await;
    let fresh = setup.add_token("fresh").await;
    setup.hit(fresh, later).await;

    let next = setup.db.next_alert(later).await.unwrap().unwrap();

    assert_eq!(next.token_id, fresh);
}

#[tokio::test]
async fn unsent_alert_survives_a_restart() {
    let mut setup = Setup::new(&[(500, None)]).await;
    let id = setup.add_token("test").await;
    setup.hit(id, NOW).await;
    let failed = send_next(&setup.db, &setup.webhook, NOW).await;
    assert!(failed.is_err());

    setup.db = Db::open(&setup.path).await.unwrap();

    assert_eq!(setup.send_all(NOW).await, 1);
}

#[tokio::test]
async fn untrusted_text_is_escaped_and_fits_in_one_message() {
    let setup = Setup::new(&[]).await;
    let id = setup.add_token(&"@".repeat(200)).await;
    let ip = "2001:db8:1111:2222:3333:4444:5555:6666".parse().unwrap();
    let user_agent = format!("@everyone {}", "*".repeat(246));
    setup
        .db
        .record_hit(id, ip, Some(&user_agent), NOW)
        .await
        .unwrap();

    setup.send_all(NOW).await;

    let message = setup.last_message();
    assert!(message.contains(r"\@everyone \*\*"));
    assert!(message.chars().count() <= 2000, "Discord's limit");
}

/// Uses the real worker loop and clock, so it takes a few seconds.
#[tokio::test]
async fn worker_retries_with_backoff_and_obeys_retry_after() {
    let setup = Setup::new(&[(500, None), (500, None), (429, Some("1.5"))]).await;
    let id = setup.add_token("test").await;
    setup.hit(id, NOW).await;

    let four_requests = async {
        while setup.discord.received().len() < 4 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::select! {
        () = four_requests => {}
        never = alert::run(setup.db.clone(), setup.webhook) => never,
        () = tokio::time::sleep(Duration::from_secs(10)) => panic!("the worker stopped retrying"),
    }

    let received = setup.discord.received();
    let waits: Vec<f64> = received
        .windows(2)
        .map(|pair| (pair[1].0 - pair[0].0).as_secs_f64())
        .collect();
    // Two failures (1 s, then 2 s), the rate limit (1.5 s), then success.
    assert_eq!(waits.len(), 3, "{waits:?}");
    for (wait, minimum) in waits.iter().zip([1.0, 2.0, 1.5]) {
        assert!((minimum..minimum + 0.9).contains(wait), "{waits:?}");
    }
}
