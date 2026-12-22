//! Deletes old hits, so visitors' addresses are not kept forever.

use std::time::Duration;

use jiff::Timestamp;
use tokio::time::sleep;

use crate::db::Db;

const CHECK_INTERVAL: Duration = Duration::from_secs(60 * 60);
const SECONDS_PER_DAY: i64 = 24 * 60 * 60;

/// Deletes hits older than `days`, now and then every hour, forever.
pub async fn run(db: Db, days: u32) -> ! {
    loop {
        let cutoff = Timestamp::now().as_second() - i64::from(days) * SECONDS_PER_DAY;
        match db.delete_hits_before(cutoff).await {
            Ok(0) => {}
            Ok(count) => tracing::info!(count, "deleted old hits"),
            Err(error) => tracing::error!(%error, "could not delete old hits"),
        }
        sleep(CHECK_INTERVAL).await;
    }
}
