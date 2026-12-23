//! Every SQL statement in the project.
//!
//! Functions that need the time take a `now` argument in unix seconds instead
//! of reading the clock, so tests can move through time without sleeping.

use std::{net::IpAddr, path::Path, time::Duration};

use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode},
};

use crate::token::{Note, Secret, TokenKind};

/// How many hits a token may store in any 60-second window. Without a limit,
/// anyone holding a token URL could fill the disk.
pub const MAX_STORED_HITS_PER_MINUTE: i64 = 10;

/// How many hits [`Db::list_hits`] returns at a time.
pub const HITS_PAGE_SIZE: i64 = 100;

/// After an alert about a token, further hits are saved up for this long.
pub const ALERT_COOLDOWN_SECONDS: i64 = 300;

/// The most alerts sent in any 60-second window, across all tokens.
pub const MAX_ALERTS_PER_MINUTE: i64 = 20;

/// How long a write waits for another process to release the database.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// A handle to the database. Cloning it is cheap: clones share one pool.
#[derive(Debug, Clone)]
pub struct Db {
    pool: SqlitePool,
}

/// A token as shown by the `list` command.
#[derive(Debug, sqlx::FromRow)]
pub struct TokenSummary {
    pub id: i64,
    pub kind: TokenKind,
    pub secret: Secret,
    pub note: String,
    pub created_at: i64,
    pub revoked_at: Option<i64>,
    pub stored_hits: i64,
    /// Hits that were counted but not stored because of the per-minute limit.
    pub overflow_total: i64,
    pub last_hit_at: Option<i64>,
}

/// One stored visit, including hits already reported to Discord.
#[derive(Debug, sqlx::FromRow)]
pub struct Hit {
    pub id: i64,
    pub hit_at: i64,
    pub ip: String,
    pub user_agent: Option<String>,
}

/// One alert waiting to be sent, covering every unreported hit on a token.
#[derive(Debug, sqlx::FromRow)]
pub struct DueAlert {
    pub token_id: i64,
    pub kind: TokenKind,
    pub note: String,
    /// How many unreported hits are stored, and how many were only counted.
    pub stored: i64,
    pub overflow: i64,
    /// The token's latest stored hit.
    pub hit_id: i64,
    pub hit_at: i64,
    pub ip: String,
    pub user_agent: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum RevokeOutcome {
    Revoked,
    AlreadyRevoked,
    NotFound,
}

#[derive(Debug, PartialEq, Eq)]
pub enum HitOutcome {
    Stored,
    /// Over the per-minute limit: counted on the token, but not stored.
    Overflowed,
}

impl Db {
    /// Opens the database, creating the file and applying migrations if needed.
    pub async fn open(path: &Path) -> sqlx::Result<Self> {
        // The CLI and the server are separate processes writing to one file.
        // WAL lets readers carry on during a write, and the busy timeout makes
        // a second writer wait its turn instead of failing immediately.
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .busy_timeout(BUSY_TIMEOUT);
        let pool = SqlitePool::connect_with(options).await?;

        // `migrate!` embeds the SQL files in the binary at compile time.
        sqlx::migrate!().run(&pool).await?;
        Ok(Self { pool })
    }

    /// An isolated database for offline simulations. Each connection would
    /// otherwise see its own independent SQLite database.
    pub async fn in_memory() -> sqlx::Result<Self> {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .idle_timeout(None)
            .max_lifetime(None)
            .connect("sqlite::memory:")
            .await?;
        sqlx::migrate!().run(&pool).await?;
        Ok(Self { pool })
    }

    /// Stores a new token and returns its ID.
    pub async fn create_token(
        &self,
        kind: TokenKind,
        secret: &Secret,
        note: &Note,
        now: i64,
    ) -> sqlx::Result<i64> {
        let result =
            sqlx::query("INSERT INTO tokens (kind, secret, note, created_at) VALUES (?, ?, ?, ?)")
                .bind(kind)
                .bind(secret)
                .bind(note.as_str())
                .bind(now)
                .execute(&self.pool)
                .await?;
        Ok(result.last_insert_rowid())
    }

    pub async fn list_tokens(&self) -> sqlx::Result<Vec<TokenSummary>> {
        sqlx::query_as(
            "SELECT t.id, t.kind, t.secret, t.note, t.created_at, t.revoked_at, t.overflow_total,
                    COUNT(h.id) AS stored_hits, MAX(h.hit_at) AS last_hit_at
             FROM tokens t
             LEFT JOIN hits h ON h.token_id = t.id
             GROUP BY t.id
             ORDER BY t.id",
        )
        .fetch_all(&self.pool)
        .await
    }

    /// Returns a token's kind and the number of visits counted but never stored,
    /// or None for an unknown ID.
    pub async fn kind_and_overflow(&self, id: i64) -> sqlx::Result<Option<(TokenKind, i64)>> {
        sqlx::query_as("SELECT kind, overflow_total FROM tokens WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
    }

    /// Returns one page of stored visits, newest first, including those of
    /// revoked tokens. Pass the last hit of a page as `after` to get the next.
    pub async fn list_hits(&self, token_id: i64, after: Option<&Hit>) -> sqlx::Result<Vec<Hit>> {
        // Pages rather than one long read: a read left open, such as by a
        // paused pager, stops SQLite from cleaning up its WAL file.
        let (hit_at, id) = after.map_or((i64::MAX, i64::MAX), |hit| (hit.hit_at, hit.id));
        sqlx::query_as(
            "SELECT id, hit_at, ip, user_agent FROM hits
             WHERE token_id = ? AND (hit_at, id) < (?, ?)
             ORDER BY hit_at DESC, id DESC
             LIMIT ?",
        )
        .bind(token_id)
        .bind(hit_at)
        .bind(id)
        .bind(HITS_PAGE_SIZE)
        .fetch_all(&self.pool)
        .await
    }

    /// Revokes a token but keeps it, and its hits, for the record.
    pub async fn revoke_token(&self, id: i64, now: i64) -> sqlx::Result<RevokeOutcome> {
        let updated =
            sqlx::query("UPDATE tokens SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL")
                .bind(now)
                .bind(id)
                .execute(&self.pool)
                .await?
                .rows_affected();
        if updated == 1 {
            return Ok(RevokeOutcome::Revoked);
        }

        let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM tokens WHERE id = ?)")
            .bind(id)
            .fetch_one(&self.pool)
            .await?;
        Ok(if exists {
            RevokeOutcome::AlreadyRevoked
        } else {
            RevokeOutcome::NotFound
        })
    }

    /// Returns the ID of the active token with this secret, if there is one.
    pub async fn find_active_token(&self, secret: &Secret) -> sqlx::Result<Option<i64>> {
        sqlx::query_scalar("SELECT id FROM tokens WHERE secret = ? AND revoked_at IS NULL")
            .bind(secret)
            .fetch_optional(&self.pool)
            .await
    }

    /// Records a hit, or only counts it if the token is over its storage limit.
    pub async fn record_hit(
        &self,
        token_id: i64,
        ip: IpAddr,
        user_agent: Option<&str>,
        now: i64,
    ) -> sqlx::Result<HitOutcome> {
        // The limit check and the insert are one statement, so two simultaneous
        // hits cannot both see a free slot and both take it.
        let inserted = sqlx::query(
            "INSERT INTO hits (token_id, hit_at, ip, user_agent)
             SELECT ?1, ?2, ?3, ?4
             WHERE (SELECT COUNT(*) FROM hits WHERE token_id = ?1 AND hit_at > ?2 - 60) < ?5",
        )
        .bind(token_id)
        .bind(now)
        .bind(ip.to_string())
        .bind(user_agent)
        .bind(MAX_STORED_HITS_PER_MINUTE)
        .execute(&self.pool)
        .await?
        .rows_affected();
        if inserted == 1 {
            return Ok(HitOutcome::Stored);
        }

        sqlx::query(
            "UPDATE tokens
             SET overflow_total = overflow_total + 1,
                 overflow_unalerted = overflow_unalerted + 1
             WHERE id = ?",
        )
        .bind(token_id)
        .execute(&self.pool)
        .await?;
        Ok(HitOutcome::Overflowed)
    }

    /// Finds the most urgent alert to send, if any token is due.
    ///
    /// Tokens that have never alerted come first, so a noisy token cannot hold
    /// up the first alert from another one.
    pub async fn next_alert(&self, now: i64) -> sqlx::Result<Option<DueAlert>> {
        // The cooldown is longer than a minute, so a token alerts at most once
        // per minute and counting tokens is the same as counting alerts.
        const { assert!(ALERT_COOLDOWN_SECONDS >= 60) };
        sqlx::query_as(
            "SELECT t.id AS token_id, t.kind, t.note, t.overflow_unalerted AS overflow,
                    COUNT(pending.id) AS stored,
                    latest.id AS hit_id, latest.hit_at, latest.ip, latest.user_agent
             FROM tokens t
             JOIN hits latest ON latest.id = (SELECT MAX(id) FROM hits WHERE token_id = t.id)
             LEFT JOIN hits pending ON pending.token_id = t.id AND pending.alerted_at IS NULL
             WHERE (t.last_alert_at IS NULL OR t.last_alert_at <= ?1 - ?2)
               AND (SELECT COUNT(*) FROM tokens WHERE last_alert_at > ?1 - 60) < ?3
               AND (t.overflow_unalerted > 0
                    OR EXISTS (SELECT 1 FROM hits WHERE token_id = t.id AND alerted_at IS NULL))
             GROUP BY t.id
             ORDER BY t.last_alert_at NULLS FIRST, MIN(pending.id)
             LIMIT 1",
        )
        .bind(now)
        .bind(ALERT_COOLDOWN_SECONDS)
        .bind(MAX_ALERTS_PER_MINUTE)
        .fetch_optional(&self.pool)
        .await
    }

    /// Marks everything `alert` covered as reported and starts the cooldown.
    pub async fn mark_alerted(&self, alert: &DueAlert, now: i64) -> sqlx::Result<()> {
        // Hits may have arrived while the alert was being sent. Limiting this
        // to what the alert covered leaves those for the next one.
        let mut transaction = self.pool.begin().await?;
        sqlx::query(
            "UPDATE hits SET alerted_at = ?
             WHERE token_id = ? AND id <= ? AND alerted_at IS NULL",
        )
        .bind(now)
        .bind(alert.token_id)
        .bind(alert.hit_id)
        .execute(&mut *transaction)
        .await?;
        sqlx::query(
            "UPDATE tokens
             SET last_alert_at = ?, overflow_unalerted = overflow_unalerted - ?
             WHERE id = ?",
        )
        .bind(now)
        .bind(alert.overflow)
        .bind(alert.token_id)
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await
    }

    /// Deletes hits from before `cutoff`, even if they were never reported,
    /// and returns how many there were.
    pub async fn delete_hits_before(&self, cutoff: i64) -> sqlx::Result<u64> {
        let result = sqlx::query("DELETE FROM hits WHERE hit_at < ?")
            .bind(cutoff)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected())
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use tempfile::TempDir;

    use super::*;

    const IP: IpAddr = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 7));

    /// Returns the `TempDir` too, because dropping it deletes the database.
    async fn temp_db() -> (TempDir, Db) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("test.db")).await.unwrap();
        (dir, db)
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
    async fn revoked_token_is_no_longer_active_but_keeps_its_history() {
        let (_dir, db) = temp_db().await;
        let (id, secret) = add_token(&db).await;
        db.record_hit(id, IP, None, 10).await.unwrap();
        assert_eq!(db.find_active_token(&secret).await.unwrap(), Some(id));

        let outcome = db.revoke_token(id, 20).await.unwrap();

        assert_eq!(outcome, RevokeOutcome::Revoked);
        assert_eq!(db.find_active_token(&secret).await.unwrap(), None);
        let tokens = db.list_tokens().await.unwrap();
        assert_eq!(tokens[0].revoked_at, Some(20));
        assert_eq!(tokens[0].stored_hits, 1);
    }

    #[tokio::test]
    async fn revoking_twice_keeps_the_original_time() {
        let (_dir, db) = temp_db().await;
        let (id, _) = add_token(&db).await;
        db.revoke_token(id, 20).await.unwrap();

        let outcome = db.revoke_token(id, 30).await.unwrap();

        assert_eq!(outcome, RevokeOutcome::AlreadyRevoked);
        assert_eq!(db.list_tokens().await.unwrap()[0].revoked_at, Some(20));
    }

    #[tokio::test]
    async fn revoking_an_unknown_id_reports_not_found() {
        let (_dir, db) = temp_db().await;

        let outcome = db.revoke_token(99, 0).await.unwrap();

        assert_eq!(outcome, RevokeOutcome::NotFound);
    }

    #[tokio::test]
    async fn hits_over_the_per_minute_limit_are_counted_not_stored() {
        let (_dir, db) = temp_db().await;
        let (id, _) = add_token(&db).await;
        for _ in 0..MAX_STORED_HITS_PER_MINUTE {
            let outcome = db.record_hit(id, IP, None, 100).await.unwrap();
            assert_eq!(outcome, HitOutcome::Stored);
        }

        for _ in 0..3 {
            let outcome = db.record_hit(id, IP, None, 159).await.unwrap();
            assert_eq!(outcome, HitOutcome::Overflowed);
        }

        let token = &db.list_tokens().await.unwrap()[0];
        assert_eq!(token.stored_hits, MAX_STORED_HITS_PER_MINUTE);
        assert_eq!(token.overflow_total, 3);
    }

    #[tokio::test]
    async fn storage_limit_resets_after_a_minute() {
        let (_dir, db) = temp_db().await;
        let (id, _) = add_token(&db).await;
        for _ in 0..MAX_STORED_HITS_PER_MINUTE {
            db.record_hit(id, IP, None, 100).await.unwrap();
        }

        let outcome = db.record_hit(id, IP, None, 160).await.unwrap();

        assert_eq!(outcome, HitOutcome::Stored);
    }

    #[tokio::test]
    async fn storage_limit_is_separate_for_each_token() {
        let (_dir, db) = temp_db().await;
        let (noisy, _) = add_token(&db).await;
        let (quiet, _) = add_token(&db).await;
        for _ in 0..=MAX_STORED_HITS_PER_MINUTE {
            db.record_hit(noisy, IP, None, 100).await.unwrap();
        }

        let outcome = db.record_hit(quiet, IP, None, 100).await.unwrap();

        assert_eq!(outcome, HitOutcome::Stored);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn simultaneous_hits_cannot_exceed_the_storage_limit() {
        let (_dir, db) = temp_db().await;
        let (id, _) = add_token(&db).await;

        let tasks: Vec<_> = (0..30)
            .map(|_| {
                let db = db.clone();
                tokio::spawn(async move { db.record_hit(id, IP, None, 100).await })
            })
            .collect();
        for task in tasks {
            task.await.unwrap().unwrap();
        }

        let token = &db.list_tokens().await.unwrap()[0];
        assert_eq!(token.stored_hits, MAX_STORED_HITS_PER_MINUTE);
        assert_eq!(token.overflow_total, 30 - MAX_STORED_HITS_PER_MINUTE);
    }

    #[tokio::test]
    async fn only_hits_from_before_the_cutoff_are_deleted() {
        let (_dir, db) = temp_db().await;
        let (id, _) = add_token(&db).await;
        for now in [99, 100, 101] {
            db.record_hit(id, IP, None, now).await.unwrap();
        }

        assert_eq!(db.delete_hits_before(100).await.unwrap(), 1);
        assert_eq!(db.list_tokens().await.unwrap()[0].stored_hits, 2);
    }

    /// Two separate pools on one file stand in for the server and the CLI.
    #[tokio::test]
    async fn second_process_can_read_during_a_write_and_waits_to_write() {
        let (dir, server) = temp_db().await;
        let cli = Db::open(&dir.path().join("test.db")).await.unwrap();
        let mode: String = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(&cli.pool)
            .await
            .unwrap();
        assert_eq!(mode, "wal");

        // IMMEDIATE takes the write lock now rather than at the first write.
        let write = server.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        assert!(cli.list_tokens().await.unwrap().is_empty());

        let secret = Secret::generate().unwrap();
        let note = "test".parse().unwrap();
        let release_lock = async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            write.commit().await.unwrap();
        };
        let (created, ()) = tokio::join!(
            cli.create_token(TokenKind::Url, &secret, &note, 0),
            release_lock
        );

        assert!(created.is_ok(), "{created:?}");
    }
}
