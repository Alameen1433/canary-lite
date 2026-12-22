//! Settings types that are validated as they are parsed.

use std::str::FromStr;

use url::Url;

use crate::token::Secret;

/// The public address of the server, such as `https://example.com`.
#[derive(Debug, Clone)]
pub struct BaseUrl(Url);

#[derive(Debug, thiserror::Error)]
pub enum BaseUrlError {
    #[error(transparent)]
    Invalid(#[from] url::ParseError),
    #[error("the base URL must start with http:// or https://")]
    Scheme,
    #[error("the base URL must be only a scheme, host and optional port")]
    ExtraParts,
}

impl BaseUrl {
    /// Builds the full URL to plant for a token.
    pub fn token_url(&self, secret: &Secret) -> String {
        // `Url` always writes the root path, so this already ends in a slash.
        format!("{}{}", self.0, secret.expose())
    }
}

impl FromStr for BaseUrl {
    type Err = BaseUrlError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let url = Url::parse(input)?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(BaseUrlError::Scheme);
        }
        let only_origin = url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none()
            && url.username().is_empty()
            && url.password().is_none();
        if !only_origin {
            return Err(BaseUrlError::ExtraParts);
        }
        Ok(Self(url))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_url_is_the_same_with_or_without_a_trailing_slash() {
        let secret = Secret::generate().unwrap();
        let expected = format!("https://example.com:8443/{}", secret.expose());

        for base in ["https://example.com:8443", "https://example.com:8443/"] {
            let base: BaseUrl = base.parse().unwrap();
            assert_eq!(base.token_url(&secret), expected);
        }
    }

    #[test]
    fn base_url_rejects_values_that_would_build_broken_links() {
        for bad in [
            "",
            "example.com",
            "ftp://example.com",
            "https://example.com/path",
            "https://example.com/?q=1",
            "https://example.com/#top",
            "https://user:pass@example.com",
        ] {
            assert!(bad.parse::<BaseUrl>().is_err(), "accepted {bad:?}");
        }
    }
}
