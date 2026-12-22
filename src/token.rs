//! Token secrets and the notes attached to them.

use std::{fmt, str::FromStr};

const SECRET_BYTES: usize = 16;
const MAX_NOTE_CHARS: usize = 200;

/// The unguessable part of a token URL: 128 random bits as lowercase hex.
///
/// This is a newtype rather than a plain `String` so that `Debug` can be
/// redacted and there is no `Display`. Printing it takes an explicit
/// [`expose`](Self::expose) call, which makes accidental logging hard.
#[derive(Clone, PartialEq, Eq, sqlx::Type)]
#[sqlx(transparent)]
pub struct Secret(String);

impl Secret {
    /// Generates a secret from the operating system's random source.
    pub fn generate() -> Result<Self, getrandom::Error> {
        let mut bytes = [0u8; SECRET_BYTES];
        getrandom::fill(&mut bytes)?;
        Ok(Self(bytes.iter().map(|b| format!("{b:02x}")).collect()))
    }

    /// Parses untrusted input, returning `None` unless it has the exact shape
    /// of a generated secret.
    pub fn parse(input: &str) -> Option<Self> {
        let valid = input.len() == SECRET_BYTES * 2
            && input
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        valid.then(|| Self(input.to_owned()))
    }

    /// Returns the secret text. Never pass the result to a log macro.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(redacted)")
    }
}

/// How a token is delivered to whoever finds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type)]
#[sqlx(rename_all = "lowercase")]
pub enum TokenKind {
    Url,
    /// A Word document that requests the URL when opened.
    Docx,
}

/// A reminder of where a token was planted: one line of limited length.
///
/// A `Note` can only be built by parsing, so any function that receives one
/// knows it has already been validated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note(String);

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum NoteError {
    #[error("the note must not be empty")]
    Empty,
    #[error("the note must be at most {MAX_NOTE_CHARS} characters")]
    TooLong,
    #[error("the note must be a single line without control characters")]
    ControlCharacter,
}

impl Note {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for Note {
    type Err = NoteError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let note = input.trim();
        if note.is_empty() {
            return Err(NoteError::Empty);
        }
        // Counts characters, not bytes, so the limit is fair to non-English text.
        if note.chars().count() > MAX_NOTE_CHARS {
            return Err(NoteError::TooLong);
        }
        if note.chars().any(char::is_control) {
            return Err(NoteError::ControlCharacter);
        }
        Ok(Self(note.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_secrets_are_parseable_and_distinct() {
        let first = Secret::generate().unwrap();
        let second = Secret::generate().unwrap();

        assert_eq!(Secret::parse(first.expose()), Some(first.clone()));
        assert_ne!(first, second);
    }

    #[test]
    fn parse_rejects_anything_that_is_not_a_generated_secret() {
        let valid = "0123456789abcdef0123456789abcdef";
        assert!(Secret::parse(valid).is_some());

        for bad in [
            "",
            &valid[1..],
            &format!("{valid}0"),
            &valid.to_uppercase(),
            "0123456789abcdef0123456789abcdeg",
            "éééééééééééééééé", // 32 bytes, but not hex
        ] {
            assert!(Secret::parse(bad).is_none(), "accepted {bad:?}");
        }
    }

    #[test]
    fn debug_output_does_not_reveal_the_secret() {
        let secret = Secret::generate().unwrap();

        assert!(!format!("{secret:?}").contains(secret.expose()));
    }

    #[test]
    fn note_rejects_blank_long_and_multiline_input() {
        assert_eq!("  ".parse::<Note>(), Err(NoteError::Empty));
        assert_eq!("a\nb".parse::<Note>(), Err(NoteError::ControlCharacter));
        assert_eq!(
            "é".repeat(MAX_NOTE_CHARS + 1).parse::<Note>(),
            Err(NoteError::TooLong)
        );
        assert!("é".repeat(MAX_NOTE_CHARS).parse::<Note>().is_ok());
    }
}
