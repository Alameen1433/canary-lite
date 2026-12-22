//! Talks to a Discord webhook and makes untrusted text safe to show there.

use std::{env, time::Duration};

use reqwest::{Client, StatusCode, Url, header::RETRY_AFTER, redirect};
use serde_json::json;

const URL_VARIABLE: &str = "DISCORD_WEBHOOK_URL";
const TIMEOUT: Duration = Duration::from_secs(10);
/// Used if Discord rate-limits us without saying for how long.
const DEFAULT_RETRY_AFTER: Duration = Duration::from_secs(5);
/// Discord's message flag that turns off link previews.
const SUPPRESS_EMBEDS: u32 = 1 << 2;

/// A Discord webhook. It has no `Debug`, because the URL is a password.
pub struct Webhook {
    client: Client,
    url: Url,
}

#[derive(Debug, thiserror::Error)]
pub enum WebhookError {
    // This leaves out the value, which may be a real URL with a typo.
    #[error("{URL_VARIABLE} must be set to a valid https:// webhook URL")]
    InvalidUrl,
    #[error("Discord asked us to wait {} seconds", .0.as_secs_f64())]
    RateLimited(Duration),
    #[error("Discord rejected the message with status {0}")]
    Rejected(StatusCode),
    #[error("could not reach Discord")]
    Http(#[source] reqwest::Error),
}

impl From<reqwest::Error> for WebhookError {
    fn from(error: reqwest::Error) -> Self {
        // reqwest puts the full URL in its error messages.
        Self::Http(error.without_url())
    }
}

impl Webhook {
    /// Reads the webhook URL from the environment.
    ///
    /// It is not a clap option because clap prints invalid values, and command
    /// lines are visible to other users on the machine.
    pub fn from_env() -> Result<Self, WebhookError> {
        Self::new(&env::var(URL_VARIABLE).map_err(|_| WebhookError::InvalidUrl)?)
    }

    pub fn new(url: &str) -> Result<Self, WebhookError> {
        let mut url = Url::parse(url).map_err(|_| WebhookError::InvalidUrl)?;
        // Plain HTTP would expose the URL on the network. Loopback is for tests.
        let safe = url.scheme() == "https" || url.host_str() == Some("127.0.0.1");
        if !safe {
            return Err(WebhookError::InvalidUrl);
        }
        // Without `wait`, Discord reports success before the message is saved.
        url.query_pairs_mut().append_pair("wait", "true");
        let client = Client::builder()
            .timeout(TIMEOUT)
            .redirect(redirect::Policy::none())
            .build()?;
        Ok(Self { client, url })
    }

    /// Sends one message. Untrusted parts must already be [`escape`]d.
    pub async fn send(&self, content: &str) -> Result<(), WebhookError> {
        let body = json!({
            "content": content,
            "allowed_mentions": { "parse": [] },
            "flags": SUPPRESS_EMBEDS,
        });
        let response = self
            .client
            .post(self.url.clone())
            .json(&body)
            .send()
            .await?;

        match response.status() {
            status if status.is_success() => Ok(()),
            StatusCode::TOO_MANY_REQUESTS => {
                let wait = response
                    .headers()
                    .get(RETRY_AFTER)
                    .and_then(|value| value.to_str().ok()?.parse().ok())
                    .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
                    .unwrap_or(DEFAULT_RETRY_AFTER);
                Err(WebhookError::RateLimited(wait))
            }
            status => Err(WebhookError::Rejected(status)),
        }
    }
}

/// Makes text display literally in Discord: no formatting, links or mentions.
pub fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len() * 2);
    for c in text.chars().filter(|c| !is_invisible(*c)) {
        // Discord shows a backslash followed by punctuation as just the
        // punctuation, so escaping all of it needs no list of its syntax.
        if c.is_ascii_punctuation() {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

/// Control characters, plus Unicode ones that hide or reorder nearby text.
fn is_invisible(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{061C}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}' | '\u{FEFF}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_neutralises_mentions_links_and_formatting() {
        assert_eq!(escape("@everyone <@1>"), r"\@everyone \<\@1\>");
        assert_eq!(escape("https://a.b"), r"https\:\/\/a\.b");
        assert_eq!(escape("**a** `b`"), r"\*\*a\*\* \`b\`");
        assert_eq!(escape(r"\*a"), r"\\\*a");
    }

    #[test]
    fn escape_removes_characters_that_hide_or_reorder_text() {
        assert_eq!(escape("a\n\r\0b\u{202E}c\u{200B}d"), "abcd");
    }

    #[test]
    fn escape_keeps_ordinary_text() {
        assert_eq!(escape("café 日本 42"), "café 日本 42");
    }

    #[test]
    fn webhook_url_must_be_https() {
        assert!(Webhook::new("https://discord.com/api/webhooks/1/x").is_ok());
        assert!(Webhook::new("http://discord.com/api/webhooks/1/x").is_err());
        assert!(Webhook::new("").is_err());
    }
}
