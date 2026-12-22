//! Session carried by cookies the page cannot read. The site reaches the API
//! through its own address, so these are first-party, host-only cookies.

use axum::Json;
use axum::extract::Request;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use hyper::HeaderMap;
use hyper::header::{
    AUTHORIZATION, CACHE_CONTROL, COOKIE, HeaderValue, ORIGIN, SET_COOKIE, UPGRADE,
};

use crate::controllers::jwt::access_token_ttl_secs;
use crate::domain::user::{CookieSessionResponse, REFRESH_TOKEN_VALIDITY_DAYS, SessionResponse};
use crate::models::error::ApiError;

/// A client that sends `x-zeile-session: cookie` receives the session as cookies
/// and never sees the tokens.
pub const MODE_HEADER: &str = "x-zeile-session";
pub const COOKIE_MODE: &str = "cookie";

const OAUTH_TTL_SECS: i64 = 600;

/// Routes that start, renew or end a session. They cannot depend on the state of
/// the cookies already in the browser: a revoked one would block a new login.
const SESSION_ROUTES: [&str; 8] = [
    "/api/user/login",
    "/api/user/register",
    "/api/user/refresh",
    "/api/user/logout",
    "/api/user/oauth/exchange",
    "/api/user/request-password-reset",
    "/api/user/execute-password-reset",
    "/api/auth/providers",
];

pub fn is_session_route(path: &str) -> bool {
    SESSION_ROUTES.contains(&path)
        || path.starts_with("/api/user/login/")
        || path.starts_with("/api/user/auth/callback/")
}

#[derive(Clone, Copy)]
pub struct SessionCookies {
    secure: bool,
}

impl SessionCookies {
    pub fn from_env() -> Self {
        Self {
            secure: std::env::var("FRONTEND_URL").is_ok_and(|url| url.starts_with("https://")),
        }
    }

    /// `__Host-` makes the browser refuse the cookie unless it is secure, host-only
    /// and valid for the whole site, so no other host can plant one.
    fn name(self, base: &str) -> String {
        if self.secure {
            format!("__Host-{base}")
        } else {
            base.to_string()
        }
    }

    fn build(self, base: &str, value: &str, max_age: i64) -> String {
        let name = self.name(base);
        let secure = if self.secure { "; Secure" } else { "" };

        format!("{name}={value}; Path=/; Max-Age={max_age}; HttpOnly; SameSite=Strict{secure}")
    }

    fn read(self, base: &str, headers: &HeaderMap) -> Option<String> {
        let name = self.name(base);

        headers
            .get_all(COOKIE)
            .iter()
            .filter_map(|raw| raw.to_str().ok())
            .flat_map(|raw| raw.split(';'))
            .filter_map(|pair| pair.split_once('='))
            .find(|(key, _)| key.trim() == name)
            .map(|(_, value)| value.trim().to_string())
            .filter(|value| !value.is_empty())
    }

    pub fn access(self, headers: &HeaderMap) -> Option<String> {
        self.read(ACCESS, headers)
    }

    pub fn refresh(self, headers: &HeaderMap) -> Option<String> {
        self.read(REFRESH, headers)
    }

    pub fn oauth_nonce(self, headers: &HeaderMap) -> Option<String> {
        self.read(OAUTH, headers)
    }

    pub fn set_oauth_nonce(self, nonce: &str) -> String {
        self.build(OAUTH, nonce, OAUTH_TTL_SECS)
    }

    pub fn clear_oauth_nonce(self) -> String {
        self.build(OAUTH, "", 0)
    }

    fn set_session(self, session: &SessionResponse) -> [String; 2] {
        [
            self.build(ACCESS, &session.access_token, access_token_ttl_secs()),
            self.build(
                REFRESH,
                &session.refresh_token,
                REFRESH_TOKEN_VALIDITY_DAYS * 24 * 60 * 60,
            ),
        ]
    }

    fn clear_session(self) -> [String; 2] {
        [self.build(ACCESS, "", 0), self.build(REFRESH, "", 0)]
    }
}

const ACCESS: &str = "zeile_access";
const REFRESH: &str = "zeile_refresh";
const OAUTH: &str = "zeile_oauth";

pub fn cookie_mode_requested(headers: &HeaderMap) -> bool {
    headers
        .get(MODE_HEADER)
        .is_some_and(|value| value.as_bytes() == COOKIE_MODE.as_bytes())
}

/// The access token of the request. An `Authorization` header, even an invalid
/// one, is a client that manages its own token and never falls back to cookies.
pub fn access_token(headers: &HeaderMap) -> Option<String> {
    match headers.get(AUTHORIZATION) {
        Some(value) => value
            .to_str()
            .ok()?
            .strip_prefix("Bearer ")
            .map(|token| token.trim().to_string()),
        None => SessionCookies::from_env().access(headers),
    }
}

pub fn uses_cookies(headers: &HeaderMap) -> bool {
    let cookies = SessionCookies::from_env();

    !headers.contains_key(AUTHORIZATION)
        && (cookies.access(headers).is_some()
            || cookies.refresh(headers).is_some()
            || cookies.oauth_nonce(headers).is_some())
}

/// The access cookie lasts less than the refresh one. Answering such a request as
/// anonymous would silently downgrade someone who is signed in.
pub fn needs_renewal(headers: &HeaderMap) -> bool {
    !headers.contains_key(AUTHORIZATION) && SessionCookies::from_env().refresh(headers).is_some()
}

pub fn append_cookies(response: &mut Response, cookies: impl IntoIterator<Item = String>) {
    for cookie in cookies {
        match HeaderValue::from_str(&cookie) {
            Ok(value) => {
                response.headers_mut().append(SET_COOKIE, value);
            }
            Err(e) => tracing::error!("invalid session cookie: {e}"),
        }
    }
}

pub fn cookie_session(session: &SessionResponse) -> Response {
    let mut response = Json(CookieSessionResponse {
        expires_in_secs: session.expires_in_secs,
    })
    .into_response();

    append_cookies(
        &mut response,
        SessionCookies::from_env().set_session(session),
    );

    response
}

pub fn without_session(mut response: Response) -> Response {
    append_cookies(&mut response, SessionCookies::from_env().clear_session());
    response
}

fn is_websocket(headers: &HeaderMap) -> bool {
    headers
        .get(UPGRADE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("websocket"))
}

/// Browsers always send `Origin` on these requests, so a missing one is refused
/// for cookies. A WebSocket carries its own credential instead of cookies; there,
/// no `Origin` means it is not a browser.
fn origin_allowed(request: &Request, allowed: &[String]) -> bool {
    let headers = request.headers();
    let origin = headers.get(ORIGIN).map(|value| value.to_str().ok());
    let known = |origin: Option<&str>| origin.is_some_and(|o| allowed.iter().any(|a| a == o));

    if is_websocket(headers) && origin.is_some() && !origin.is_some_and(known) {
        return false;
    }

    if request.method().is_safe() {
        return true;
    }

    let guarded = uses_cookies(headers) || cookie_mode_requested(headers);

    !guarded || origin.is_some_and(known)
}

pub async fn guard_origin(
    axum::extract::State(allowed): axum::extract::State<std::sync::Arc<Vec<String>>>,
    request: Request,
    next: Next,
) -> Response {
    if !origin_allowed(&request, &allowed) {
        tracing::warn!("origin refused on {}", request.uri().path());
        return ApiError::PermissionDenied("origin not allowed".to_string()).into_response();
    }

    let private = uses_cookies(request.headers()) || cookie_mode_requested(request.headers());
    let mut response = next.run(request).await;

    // The site's CDN sits in front of these answers.
    if private {
        response
            .headers_mut()
            .entry(CACHE_CONTROL)
            .or_insert(HeaderValue::from_static("private, no-store"));
    }

    response
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECURE: SessionCookies = SessionCookies { secure: true };
    const PLAIN: SessionCookies = SessionCookies { secure: false };

    fn session() -> SessionResponse {
        SessionResponse {
            access_token: "access".to_string(),
            refresh_token: "refresh".to_string(),
            expires_in_secs: 900,
        }
    }

    fn headers_with(cookie: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(COOKIE, cookie.parse().expect("cookie"));
        headers
    }

    #[test]
    fn every_cookie_is_hidden_from_scripts_and_bound_to_the_host() {
        let cookies = SECURE
            .set_session(&session())
            .into_iter()
            .chain(SECURE.clear_session())
            .chain([SECURE.set_oauth_nonce("nonce"), SECURE.clear_oauth_nonce()]);

        for cookie in cookies {
            assert!(cookie.starts_with("__Host-zeile_"), "{cookie}");
            assert!(cookie.contains("; HttpOnly"), "{cookie}");
            assert!(cookie.contains("; SameSite=Strict"), "{cookie}");
            assert!(cookie.contains("; Secure"), "{cookie}");
            assert!(cookie.contains("; Path=/;"), "{cookie}");
            assert!(!cookie.contains("Domain"), "{cookie}");
        }
    }

    #[test]
    fn plain_http_keeps_the_cookies_hidden_from_scripts() {
        for cookie in PLAIN.set_session(&session()) {
            assert!(cookie.starts_with("zeile_"), "{cookie}");
            assert!(cookie.contains("; HttpOnly"), "{cookie}");
            assert!(!cookie.contains("Secure"), "{cookie}");
        }
    }

    #[test]
    fn an_unprefixed_cookie_is_ignored_on_a_secure_site() {
        let headers = headers_with("zeile_access=planted; other=1");

        assert_eq!(SECURE.access(&headers), None);
        assert_eq!(PLAIN.access(&headers).as_deref(), Some("planted"));
    }

    #[test]
    fn an_authorization_header_never_falls_back_to_cookies() {
        let mut headers = headers_with("zeile_access=cookie; __Host-zeile_access=cookie");
        assert_eq!(access_token(&headers).as_deref(), Some("cookie"));

        headers.insert(AUTHORIZATION, "Basic abc".parse().expect("header"));
        assert_eq!(access_token(&headers), None);

        headers.insert(AUTHORIZATION, "Bearer token".parse().expect("header"));
        assert_eq!(access_token(&headers).as_deref(), Some("token"));
    }
}
