//! Discord alerts.
//!
//! The database is the queue. A token is due when it has unreported hits and
//! is not cooling down; one alert then covers all of those hits. Retries,
//! restarts, delayed alerts and summaries all follow from that one rule,
//! because nothing is marked as reported until Discord accepts it.

pub mod discord;

use std::time::Duration;

use jiff::Timestamp;
use tokio::time::sleep;

use crate::{
    db::{Db, DueAlert},
    visitor::Visitor,
};
use discord::{Webhook, WebhookError, escape};

// shortcut: polls once a second, use a wake-up signal if that ever costs too much.
const POLL_INTERVAL: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(300);

#[derive(Debug, thiserror::Error)]
pub enum AlertError {
    #[error(transparent)]
    Webhook(#[from] WebhookError),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// Sends alerts forever. The return type `!` means it never returns.
pub async fn run(db: Db, webhook: Webhook) -> ! {
    let mut backoff = POLL_INTERVAL;
    loop {
        let wait = match send_next(&db, &webhook, Timestamp::now().as_second()).await {
            Ok(sent) => {
                backoff = POLL_INTERVAL;
                if sent { Duration::ZERO } else { POLL_INTERVAL }
            }
            Err(error) => {
                let wait = match error {
                    AlertError::Webhook(WebhookError::RateLimited(wait)) => wait,
                    _ => backoff,
                };
                backoff = (backoff * 2).min(MAX_BACKOFF);
                tracing::warn!(%error, ?wait, "could not send an alert, will retry");
                wait
            }
        };
        sleep(wait).await;
    }
}

/// Sends the most urgent alert, returning whether there was one to send.
pub async fn send_next(db: &Db, webhook: &Webhook, now: i64) -> Result<bool, AlertError> {
    let Some(alert) = db.next_alert(now).await? else {
        return Ok(false);
    };
    webhook.send(&message(&alert)).await?;
    // A crash right here repeats the alert later, which beats losing it.
    db.mark_alerted(&alert, now).await?;
    Ok(true)
}

fn message(alert: &DueAlert) -> String {
    let user_agent = alert.user_agent.as_deref().unwrap_or("none");
    let mut text = format!(
        "**Canary token {} was hit**\nPlanted: {}\nTime: <t:{}:F>\nIP: {}\nLikely: {}\nUser agent: {}",
        alert.token_id,
        escape(&alert.note),
        alert.hit_at,
        escape(&alert.ip),
        Visitor::guess(alert.kind, alert.user_agent.as_deref()),
        escape(user_agent),
    );
    let hits = alert.stored + alert.overflow;
    if hits > 1 {
        text.push_str(&format!(
            "\n**{hits} hits since the last alert.** The details above are from the latest one stored."
        ));
    }
    text
}
