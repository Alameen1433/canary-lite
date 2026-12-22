//! Guesses what kind of visitor a user agent belongs to.
//!
//! This is only a hint for the reader. User agents are trivial to fake, so the
//! guess must never decide whether a hit is recorded or an alert is sent.

use std::fmt;

use crate::token::TokenKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visitor {
    /// Whatever opened a document token fetched the picture hidden in it.
    Document,
    /// A service fetching a preview of a link somebody posted.
    LinkPreview(&'static str),
    /// A crawler, security scanner, command-line tool or script.
    Automated,
    Browser,
    Unknown,
}

/// Lowercase text to look for, and the service it identifies. The first match
/// wins, so user agents that imitate other services must come first.
const LINK_PREVIEWS: &[(&str, &str)] = &[
    ("facebot twitterbot", "Apple"), // iMessage claims to be both
    ("telegrambot", "Telegram"),     // says "like TwitterBot"
    ("slackbot", "Slack"),
    ("slack-imgproxy", "Slack"),
    ("discordbot", "Discord"),
    ("whatsapp/", "WhatsApp"),
    ("skypeuripreview", "Microsoft Teams or Skype"),
    ("linkedinbot", "LinkedIn"),
    ("facebookexternalhit", "Facebook"),
    ("twitterbot", "X"),
];

/// Lowercase text found in automated clients. A bare "bot" is left out because
/// it would match real people using Cubot phones.
const AUTOMATED: &[&str] = &[
    "bot/",
    "bot;",
    "crawler",
    "spider",
    "scanner",
    "headless",
    "powershell",
    "curl/",
    "wget/",
    "python",
    "aiohttp",
    "go-http-client",
    "okhttp",
    "java/",
    "axios",
    "node-fetch",
    "libwww-perl",
    "nmap",
    "nikto",
    "nuclei",
    "sqlmap",
    "zgrab",
    "masscan",
    "censys",
];

impl Visitor {
    pub fn guess(kind: TokenKind, user_agent: Option<&str>) -> Self {
        // Office programs name the library they download with, such as curl,
        // which would look like a script.
        if kind == TokenKind::Docx {
            return Self::Document;
        }
        let agent = user_agent.unwrap_or_default().to_ascii_lowercase();
        if let Some((_, service)) = LINK_PREVIEWS.iter().find(|(text, _)| agent.contains(text)) {
            Self::LinkPreview(service)
        } else if AUTOMATED.iter().any(|text| agent.contains(text)) {
            Self::Automated
        } else if agent.starts_with("mozilla/") {
            // Every major browser starts this way, for historical reasons. Bots
            // often do too, which is why this check comes last.
            Self::Browser
        } else {
            Self::Unknown
        }
    }
}

impl fmt::Display for Visitor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Document => f.write_str("document opened"),
            Self::LinkPreview(service) => write!(f, "link preview ({service})"),
            Self::Automated => f.write_str("scanner or script"),
            Self::Browser => f.write_str("browser"),
            Self::Unknown => f.write_str("unknown"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guesses_the_visitor_from_its_user_agent() {
        use Visitor::*;
        for (agent, expected) in [
            (
                "Slackbot-LinkExpanding 1.0 (+https://api.slack.com/robots)",
                LinkPreview("Slack"),
            ),
            (
                "Mozilla/5.0 (compatible; Discordbot/2.0; +https://discordapp.com)",
                LinkPreview("Discord"),
            ),
            ("TelegramBot (like TwitterBot)", LinkPreview("Telegram")),
            (
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_11_1) AppleWebKit/601.2.4 (KHTML, like Gecko) \
                 Version/9.0.1 Safari/601.2.4 facebookexternalhit/1.1 Facebot Twitterbot/1.0",
                LinkPreview("Apple"),
            ),
            (
                "Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)",
                Automated,
            ),
            ("curl/8.24.0", Automated),
            (
                "Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0",
                Browser,
            ),
            (
                "Mozilla/5.0 (Linux; Android 10; CUBOT X30) AppleWebKit/537.36 Chrome/120.0 Mobile Safari/537.36",
                Browser,
            ),
            // The Slack desktop app is a person clicking, not a preview.
            (
                "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Slack/4.41.0 Chrome/130.0 Safari/537.36",
                Browser,
            ),
            ("something else", Unknown),
        ] {
            assert_eq!(
                Visitor::guess(TokenKind::Url, Some(agent)),
                expected,
                "{agent}"
            );
        }
        assert_eq!(Visitor::guess(TokenKind::Url, None), Unknown);
        // What ONLYOFFICE 10 sends when a person opens a document.
        let onlyoffice = Some("curl/8.24.0");
        assert_eq!(Visitor::guess(TokenKind::Docx, onlyoffice), Document);
    }
}
