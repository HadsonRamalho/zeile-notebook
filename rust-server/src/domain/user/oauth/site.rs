//! OAuth for a client that keeps the session in cookies. The callback lands on
//! the API's own address, where the site's cookies do not exist, so it answers
//! with a one-time code that only the browser that started the flow can redeem.

use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Redirect, Response},
};
use uuid::Uuid;

use crate::{
    controllers::{
        jwt::extract_claims_from_header,
        session_cookies::{SessionCookies, append_cookies, cookie_session},
        shutdown::tokens_match,
        utils::get_conn,
    },
    domain::user::{
        controller::issue_session,
        dto::{CookieSessionResponse, OAuthCodePayload},
        repository::{self, token_hash},
    },
    models::{error::ApiError, state::AppState},
};

use super::provider::{OAuthIdentity, Provider};
use super::service::frontend_url;

pub struct PendingLogin {
    pub user_id: Uuid,
    pub nonce_hash: String,
}

pub struct PendingLink {
    pub user_id: Uuid,
    pub provider: Provider,
    pub external_id: String,
    pub avatar_url: Option<String>,
    pub nonce_hash: String,
}

pub fn redirect_with_login_code(state: &AppState, user_id: Uuid, nonce_hash: String) -> Response {
    let code = state.oauth_logins.issue(PendingLogin {
        user_id,
        nonce_hash,
    });

    Redirect::to(&format!("{}/auth-callback?code={code}", frontend_url())).into_response()
}

pub fn redirect_with_link_code(
    state: &AppState,
    user_id: Uuid,
    provider: Provider,
    identity: OAuthIdentity,
    nonce_hash: String,
) -> Response {
    let code = state.oauth_links.issue(PendingLink {
        user_id,
        provider,
        external_id: identity.external_id,
        avatar_url: identity.avatar_url,
        nonce_hash,
    });

    Redirect::to(&format!(
        "{}/profile?link_code={code}&provider={}",
        frontend_url(),
        provider.slug()
    ))
    .into_response()
}

fn started_here(headers: &HeaderMap, nonce_hash: &str) -> bool {
    SessionCookies::from_env()
        .oauth_nonce(headers)
        .is_some_and(|nonce| tokens_match(nonce_hash, &token_hash(&nonce)))
}

#[utoipa::path(post, path = "/user/oauth/exchange", request_body = OAuthCodePayload, responses((status = OK, body = CookieSessionResponse), (status = 401, body = ApiError)))]
pub async fn api_oauth_exchange(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(payload): Json<OAuthCodePayload>,
) -> Result<Response, ApiError> {
    let pending = state
        .oauth_logins
        .take(&payload.code)
        .filter(|pending| started_here(&headers, &pending.nonce_hash))
        .ok_or(ApiError::InvalidAuthorizationToken)?;

    let conn = &mut get_conn(&state.pool)
        .await
        .map_err(|e| ApiError::DatabaseConnection(e.1.0.to_string()))?;

    let user = repository::find_user_by_id(conn, &pending.user_id).await?;

    if !user.is_active || user.deleted_at.is_some() {
        return Err(ApiError::NotActiveUser);
    }

    let mut response = cookie_session(&issue_session(conn, user).await?);
    append_cookies(
        &mut response,
        [SessionCookies::from_env().clear_oauth_nonce()],
    );

    Ok(response)
}

#[utoipa::path(post, path = "/user/link/{provider}/confirm", request_body = OAuthCodePayload, responses((status = NO_CONTENT), (status = 401, body = ApiError), (status = 409, body = ApiError)))]
pub async fn api_link_confirm(
    State(state): State<Arc<AppState>>,
    Path(slug): Path<String>,
    headers: HeaderMap,
    Json(payload): Json<OAuthCodePayload>,
) -> Result<Response, ApiError> {
    let user_id = extract_claims_from_header(&headers).await?.1.id;

    let pending = state
        .oauth_links
        .take(&payload.code)
        .filter(|pending| {
            pending.user_id == user_id
                && pending.provider.slug() == slug
                && started_here(&headers, &pending.nonce_hash)
        })
        .ok_or_else(|| ApiError::Request("invalid link code".to_string()))?;

    let conn = &mut get_conn(&state.pool)
        .await
        .map_err(|e| ApiError::DatabaseConnection(e.1.0.to_string()))?;

    let provider = pending.provider.auth_provider();

    if let Ok(owner) =
        repository::find_user_by_provider_id(conn, provider, &pending.external_id).await
        && owner.id != user_id
    {
        return Err(ApiError::UniqueViolation(
            "provider account already linked".to_string(),
        ));
    }

    repository::link_provider_account(
        conn,
        &user_id,
        provider,
        &pending.external_id,
        pending.avatar_url,
    )
    .await?;

    let mut response = StatusCode::NO_CONTENT.into_response();
    append_cookies(
        &mut response,
        [SessionCookies::from_env().clear_oauth_nonce()],
    );

    Ok(response)
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::body::Body;
    use axum::extract::Query;
    use axum::http::{Request, header};
    use serde_json::{Value, json};
    use tower::ServiceExt;

    use super::super::controller::{api_oauth_login, finish_login};
    use super::super::entity::LoginOptions;
    use super::super::state::{self, Purpose};
    use super::*;
    use crate::routes::test_support::Owner;

    const SITE: &str = "http://localhost:3000";

    /// What the browser holds between leaving for the provider and coming back.
    struct Browser {
        cookie: String,
        nonce_hash: String,
    }

    fn browser(purpose: Purpose, user_id: Option<Uuid>) -> Browser {
        let challenge = state::issue_for_site(Provider::Google, purpose, user_id).expect("state");

        assert!(challenge.set_cookie.contains("; HttpOnly"));
        let cookie = challenge.set_cookie.split(';').next().expect("cookie");

        let nonce_hash = state::site_nonce_hash(&challenge.state, Provider::Google, purpose)
            .expect("valid state")
            .expect("started by the site");
        let nonce = cookie.split_once('=').expect("cookie").1;
        assert_ne!(nonce, nonce_hash, "the state must not reveal the secret");

        Browser {
            cookie: cookie.to_string(),
            nonce_hash,
        }
    }

    fn identity() -> OAuthIdentity {
        let id = Uuid::new_v4();

        OAuthIdentity {
            external_id: id.to_string(),
            name: "OAuth".to_string(),
            email: format!("oauth_{id}@example.test"),
            email_verified: true,
            avatar_url: None,
        }
    }

    fn location(response: &Response) -> String {
        response.headers()[header::LOCATION]
            .to_str()
            .expect("location")
            .to_string()
    }

    fn code_in(location: &str) -> String {
        let query = location.split_once('?').expect("query").1;

        query
            .split('&')
            .find_map(|pair| {
                pair.strip_prefix("code=")
                    .or(pair.strip_prefix("link_code="))
            })
            .expect("code")
            .to_string()
    }

    async fn redeem(router: &Router, path: &str, headers: &[(&str, &str)], code: &str) -> Response {
        let [a, b, c, ..] = *Uuid::new_v4().as_bytes();
        let peer = std::net::SocketAddr::from(([10, a, b, c], 5000));
        let mut request = Request::builder()
            .method("POST")
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ORIGIN, SITE)
            .extension(axum::extract::ConnectInfo(peer));

        for (name, value) in headers {
            request = request.header(*name, *value);
        }

        router
            .clone()
            .oneshot(
                request
                    .body(Body::from(json!({ "code": code }).to_string()))
                    .expect("request"),
            )
            .await
            .expect("response")
    }

    async fn login_code(owner: &Owner, browser: &Browser, identity: OAuthIdentity) -> String {
        let response = finish_login(
            owner.state.clone(),
            Provider::Google,
            identity,
            Some(browser.nonce_hash.clone()),
        )
        .await;
        let destination = location(&response);

        assert!(destination.starts_with(&format!("{SITE}/auth-callback?code=")));
        assert!(!destination.contains("token="));
        assert!(!destination.contains("refresh="));

        code_in(&destination)
    }

    const EXCHANGE: &str = "/api/user/oauth/exchange";

    #[tokio::test]
    async fn a_code_becomes_a_session_only_once() {
        let Some(owner) = Owner::create().await else {
            return;
        };
        let browser = browser(Purpose::Login, None);
        let code = login_code(&owner, &browser, identity()).await;
        let headers = [("cookie", browser.cookie.as_str())];

        let first = redeem(&owner.router, EXCHANGE, &headers, &code).await;
        assert_eq!(first.status(), StatusCode::OK);

        let cookies: Vec<String> = first
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .map(|value| value.to_str().expect("cookie").to_string())
            .collect();
        for name in ["zeile_access=", "zeile_refresh="] {
            assert!(
                cookies
                    .iter()
                    .any(|c| c.starts_with(name) && !c.contains("Max-Age=0")),
                "{cookies:?}"
            );
        }

        let body = crate::routes::test_support::body_as_text(first).await;
        let body: Value = serde_json::from_str(&body).expect("json");
        assert!(body.get("accessToken").is_none());

        let second = redeem(&owner.router, EXCHANGE, &headers, &code).await;
        assert_eq!(second.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn a_code_is_worth_nothing_in_another_browser() {
        let Some(owner) = Owner::create().await else {
            return;
        };
        let started_by = browser(Purpose::Login, None);
        let other = browser(Purpose::Login, None);

        for headers in [vec![], vec![("cookie", other.cookie.as_str())]] {
            let code = login_code(&owner, &started_by, identity()).await;
            let response = redeem(&owner.router, EXCHANGE, &headers, &code).await;

            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            assert!(!response.headers().contains_key(header::SET_COOKIE));
        }
    }

    #[tokio::test]
    async fn a_login_started_the_old_way_still_gets_its_tokens() {
        let Some(owner) = Owner::create().await else {
            return;
        };

        let response = finish_login(owner.state.clone(), Provider::Google, identity(), None).await;

        assert!(location(&response).starts_with(&format!("{SITE}/auth-callback?token=")));
    }

    #[tokio::test]
    async fn linking_needs_the_same_user_and_browser() {
        let (Some(owner), Some(other)) = (Owner::create().await, Owner::create().await) else {
            return;
        };
        let browser = browser(Purpose::Link, Some(owner.user_id));
        let path = "/api/user/link/google/confirm";
        let own = format!("Bearer {}", owner.access_token());
        let foreign = format!("Bearer {}", other.access_token());

        let new_code = || {
            code_in(&location(&redirect_with_link_code(
                &owner.state,
                owner.user_id,
                Provider::Google,
                identity(),
                browser.nonce_hash.clone(),
            )))
        };

        for headers in [
            vec![("authorization", own.as_str())],
            vec![
                ("authorization", foreign.as_str()),
                ("cookie", browser.cookie.as_str()),
            ],
        ] {
            let refused = redeem(&owner.router, path, &headers, &new_code()).await;
            assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
        }

        let headers = [
            ("authorization", own.as_str()),
            ("cookie", browser.cookie.as_str()),
        ];
        let code = new_code();
        let linked = redeem(&owner.router, path, &headers, &code).await;
        assert_eq!(linked.status(), StatusCode::NO_CONTENT);

        let again = redeem(&owner.router, path, &headers, &code).await;
        assert_eq!(again.status(), StatusCode::BAD_REQUEST);

        let (_, methods) = owner
            .request("GET", "/api/user/auth/methods", Value::Null)
            .await;
        assert_eq!(methods["providers"], json!(["google"]));
    }

    #[tokio::test]
    async fn an_account_linked_elsewhere_is_not_taken_over() {
        let (Some(owner), Some(other)) = (Owner::create().await, Owner::create().await) else {
            return;
        };
        let external = identity().external_id;
        let mut conn = owner.state.pool.get().await.expect("connection");
        repository::link_provider_account(
            &mut conn,
            &other.user_id,
            Provider::Google.auth_provider(),
            &external,
            None,
        )
        .await
        .expect("link");

        let browser = browser(Purpose::Link, Some(owner.user_id));
        let code = code_in(&location(&redirect_with_link_code(
            &owner.state,
            owner.user_id,
            Provider::Google,
            OAuthIdentity {
                external_id: external,
                ..identity()
            },
            browser.nonce_hash.clone(),
        )));
        let own = format!("Bearer {}", owner.access_token());

        let response = redeem(
            &owner.router,
            "/api/user/link/google/confirm",
            &[
                ("authorization", own.as_str()),
                ("cookie", browser.cookie.as_str()),
            ],
            &code,
        )
        .await;

        assert_eq!(response.status(), StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn an_unknown_provider_is_reported_in_both_modes() {
        for session in [None, Some("cookie".to_string())] {
            let response =
                api_oauth_login(Path("gitlab".to_string()), Query(LoginOptions { session })).await;

            assert!(location(&response).contains("auth_error=unknown_provider"));
        }
    }
}
