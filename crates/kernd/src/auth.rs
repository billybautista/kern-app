use axum::extract::Query;
use axum::http::{HeaderMap, Uri, header::AUTHORIZATION};
use std::collections::HashMap;

use crate::config::AuthToken;

/// Compares without short-circuiting on the first differing byte. Only the
/// length is observable, which is fine for fixed-length random tokens.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

enum Credential {
    Absent,
    Present(Vec<u8>),
    Invalid,
}

fn bearer_credential(headers: &HeaderMap) -> Credential {
    let mut values = headers.get_all(AUTHORIZATION).iter();
    let Some(value) = values.next() else {
        return Credential::Absent;
    };
    if values.next().is_some() {
        return Credential::Invalid;
    }
    let Ok(text) = value.to_str() else {
        return Credential::Invalid;
    };
    match text.split_once(' ') {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("bearer") => {
            Credential::Present(rest.trim().as_bytes().to_vec())
        }
        _ => Credential::Invalid,
    }
}

fn query_credential(query: Option<&str>) -> Credential {
    let Some(query) = query else {
        return Credential::Absent;
    };
    let Ok(uri) = format!("/?{query}").parse::<Uri>() else {
        return Credential::Invalid;
    };
    let Ok(Query(mut params)) = Query::<HashMap<String, String>>::try_from_uri(&uri) else {
        return Credential::Invalid;
    };
    match params.remove("token") {
        Some(token) => Credential::Present(token.into_bytes()),
        None => Credential::Absent,
    }
}

/// True only when at least one credential is present and every credential
/// present (Bearer header, `?token=`) matches the configured token.
pub fn authorize(headers: &HeaderMap, query: Option<&str>, token: &AuthToken) -> bool {
    let credentials = [bearer_credential(headers), query_credential(query)];
    let mut any_present = false;
    let mut all_valid = true;
    for credential in &credentials {
        match credential {
            Credential::Absent => {}
            Credential::Present(value) => {
                any_present = true;
                // Evaluate every credential so timing does not depend on which fails.
                all_valid &= constant_time_eq(value, token.as_bytes());
            }
            Credential::Invalid => {
                any_present = true;
                all_valid = false;
            }
        }
    }
    any_present && all_valid
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::cli::Cli;
    use crate::config::resolve_config;
    use axum::http::HeaderValue;
    use clap::Parser;

    fn token() -> AuthToken {
        resolve_config(
            Cli::try_parse_from(["kernd", "--token", "s3cret", "--data-dir", "/tmp/x"]).unwrap(),
            None,
        )
        .unwrap()
        .token
    }

    fn headers(value: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, HeaderValue::from_str(value).unwrap());
        headers
    }

    #[test]
    fn bearer_correct() {
        assert!(authorize(&headers("Bearer s3cret"), None, &token()));
        assert!(authorize(&headers("bearer s3cret"), None, &token()));
    }

    #[test]
    fn query_correct() {
        assert!(authorize(&HeaderMap::new(), Some("token=s3cret"), &token()));
        assert!(authorize(
            &HeaderMap::new(),
            Some("a=1&token=s3cret"),
            &token()
        ));
    }

    #[test]
    fn no_credentials_rejected() {
        assert!(!authorize(&HeaderMap::new(), None, &token()));
        assert!(!authorize(&HeaderMap::new(), Some("a=1"), &token()));
    }

    #[test]
    fn wrong_credentials_rejected() {
        assert!(!authorize(&headers("Bearer nope"), None, &token()));
        assert!(!authorize(&HeaderMap::new(), Some("token=nope"), &token()));
        assert!(!authorize(&HeaderMap::new(), Some("token="), &token()));
    }

    #[test]
    fn both_correct_accepted() {
        assert!(authorize(
            &headers("Bearer s3cret"),
            Some("token=s3cret"),
            &token()
        ));
    }

    #[test]
    fn one_correct_one_wrong_rejected() {
        assert!(!authorize(
            &headers("Bearer s3cret"),
            Some("token=nope"),
            &token()
        ));
        assert!(!authorize(
            &headers("Bearer nope"),
            Some("token=s3cret"),
            &token()
        ));
    }

    #[test]
    fn other_schemes_rejected() {
        assert!(!authorize(&headers("Basic s3cret"), None, &token()));
        assert!(!authorize(&headers("s3cret"), None, &token()));
        assert!(!authorize(
            &headers("Basic s3cret"),
            Some("token=s3cret"),
            &token()
        ));
    }

    #[test]
    fn percent_encoded_query_is_decoded() {
        assert!(authorize(
            &HeaderMap::new(),
            Some("token=s%33cret"),
            &token()
        ));
    }

    #[test]
    fn constant_time_eq_handles_lengths() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"abcd"));
        assert!(!constant_time_eq(b"", b"a"));
        assert!(constant_time_eq(b"", b""));
    }
}
