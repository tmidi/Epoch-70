//! Which servers the agent talks to, and how: over TLS, directly, and never
//! somewhere a response points to.

use std::time::Duration;

pub use reqwest::Url;

/// How long opening a connection may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a request may take, from connecting to the last byte of the answer.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Why a server URL is refused. No variant holds the URL: it can hold a password.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TransportError {
    /// Not an absolute URL.
    #[error("the server URL is not a valid URL")]
    Invalid,
    /// Another scheme than `https`.
    #[error("the server URL must use https")]
    NotHttps,
    /// A user name or a password in the URL.
    #[error("the server URL must not hold a user name or a password")]
    UserInfo,
    /// `?` or `#` in the URL.
    #[error("the server URL must not have a query or a fragment")]
    QueryOrFragment,
    /// A path other than `/`.
    #[error("the server URL must not have a path: a path prefix is not supported")]
    Path,
}

/// Checks the URL of a server. It must have no path but `/`: the signature covers
/// the path that the agent sends, and the API verifies the one that it receives, so
/// behind a prefix a request would either find no route or fail its signature.
///
/// Only `https` passes. A debug build has a second argument that also lets `http`
/// through; a release build does not have it at all.
pub fn check_server_url(
    url: &str,
    #[cfg(debug_assertions)] allow_insecure_http: bool,
) -> Result<Url, TransportError> {
    let url = Url::parse(url).map_err(|_| TransportError::Invalid)?;
    let allowed = url.scheme() == "https";
    #[cfg(debug_assertions)]
    let allowed = allowed || (allow_insecure_http && url.scheme() == "http");
    if !allowed {
        return Err(TransportError::NotHttps);
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(TransportError::UserInfo);
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(TransportError::QueryOrFragment);
    }
    // `/` also when the text has none.
    if url.path() != "/" {
        return Err(TransportError::Path);
    }
    Ok(url)
}

/// The client for requests to `server`, a URL that [`check_server_url`] passed.
///
/// It follows no redirect, which could lead to another host or to plain HTTP with
/// a signed request. It uses no proxy of the environment and retries nothing: a
/// signed request is sent once. A release build sends over TLS only, whatever
/// `server` is.
pub(crate) fn http_client(server: &Url) -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .referer(false)
        .no_proxy()
        .https_only(cfg!(not(debug_assertions)) || server.scheme() == "https")
        .build()
}

/// The URL of the agent route `route` on `server`, a URL that [`check_server_url`]
/// passed.
pub(crate) fn endpoint(server: &Url, route: &str) -> Url {
    let mut url = server.clone();
    url.set_path(route);
    url
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_route_is_the_path_on_the_server() {
        for server in ["https://h.example:8443", "https://h.example:8443/"] {
            let url = endpoint(&Url::parse(server).unwrap(), "/agent/v1/checkin");
            assert_eq!(url.as_str(), "https://h.example:8443/agent/v1/checkin");
        }
    }
}
