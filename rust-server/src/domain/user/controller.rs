use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, State},
    response::{IntoResponse, Response},
};
use chrono::Duration;
use diesel_async::AsyncPgConnection;
use hyper::{HeaderMap, StatusCode};
use uuid::Uuid;
use validator::Validate;

use crate::{
    controllers::{
        email::send_password_reset_email,
        jwt::{extract_claims_from_header, generate_jwt},
        session_cookies::{SessionCookies, cookie_mode_requested, cookie_session, without_session},
        utils::{Sanitize, get_conn, hash_needs_migration, password_hash, password_verify},
    },
    models::{error::ApiError, state::AppState},
};

use super::dto::{
    LoginUser, RefreshPayload, RegisterUser, ResetPasswordPayload, SessionResponse, UpdateUser,
    UpdateUserPassword, UserAuthInfo, UserEmail,
};
use super::entity::{AuthProvider, NewUser, User};
use super::repository;
use super::service::get_user_notebook_permissions;

#[utoipa::path(post, path = "/user/register", request_body = RegisterUser, responses((status = CREATED, body = String), (status = 401, body = ApiError)))]
pub async fn api_register_user(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    input: Json<RegisterUser>,
) -> Result<Response, ApiError> {
    let mut user_input = input.0;
    user_input.sanitize();

    if let Err(errors) = user_input.validate() {
        return Err(ApiError::Request(errors.to_string()));
    }

    let new_user = user_input.into_account();

    let conn = &mut get_conn(&state.pool)
        .await
        .map_err(|e| ApiError::DatabaseConnection(e.1.0.to_string()))?;

    let user = repository::register_user(conn, &new_user)
        .await
        .map_err(ApiError::Database)?;
    let session = issue_session(conn, user).await?;

    Ok((StatusCode::CREATED, deliver(session, &headers)).into_response())
}

pub fn validated_account(mut new_user: NewUser) -> Result<NewUser, ApiError> {
    new_user.sanitize();

    if let Err(errors) = new_user.validate() {
        return Err(ApiError::Request(errors.to_string()));
    }

    Ok(new_user)
}

pub async fn issue_session(
    conn: &mut AsyncPgConnection,
    user: User,
) -> Result<SessionResponse, ApiError> {
    let user_id = user.id;
    let token = generate_jwt(UserAuthInfo::from(user))?;
    let (_, refresh) = repository::issue(conn, user_id).await?;

    Ok(SessionResponse {
        access_token: token,
        refresh_token: refresh,
        expires_in_secs: crate::controllers::jwt::access_token_ttl_secs(),
    })
}

fn deliver(session: SessionResponse, headers: &HeaderMap) -> Response {
    if cookie_mode_requested(headers) {
        cookie_session(&session)
    } else {
        Json(session).into_response()
    }
}

#[utoipa::path(post, path = "/user/login", responses((status = OK, body = String), (status = 401, body = ApiError)))]
pub async fn api_login_user(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(input): Json<LoginUser>,
) -> Result<Response, ApiError> {
    let mut user_input = input;
    user_input.sanitize();

    if let Err(errors) = user_input.validate() {
        return Err(ApiError::Request(errors.to_string()));
    }

    let conn = &mut get_conn(&state.pool)
        .await
        .map_err(|e| ApiError::DatabaseConnection(e.1.0.to_string()))?;

    let user = repository::find_user_by_email(conn, &user_input.email)
        .await
        .map_err(|_| ApiError::InvalidCredentials)?;

    if !user.is_active || user.deleted_at.is_some() {
        return Err(ApiError::NotActiveUser);
    }

    if user.primary_provider != AuthProvider::Email {
        return Err(ApiError::WrongProvider(format!(
            "{:?}",
            user.primary_provider
        )));
    }

    let current_hash = user.password_hash.clone();

    let password_valid = match &current_hash {
        Some(hash) => password_verify(&user_input.password, hash),
        None => false,
    };

    if !password_valid {
        return Err(ApiError::InvalidCredentials);
    }

    if current_hash.as_deref().is_some_and(hash_needs_migration) {
        let new_hash = password_hash(&user_input.password);

        if let Err(e) = repository::rehash_user_password(conn, &user.id, new_hash).await {
            tracing::warn!("failed to migrate password hash for user {}: {e}", user.id);
        }
    }

    let session = issue_session(conn, user).await?;

    Ok(deliver(session, &headers))
}

#[utoipa::path(post, path = "/user/refresh", request_body = RefreshPayload, responses((status = CREATED, body = SessionResponse), (status = 401, body = ApiError)))]
pub async fn api_refresh_session(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    payload: Option<Json<RefreshPayload>>,
) -> Result<Response, ApiError> {
    if let Some(Json(payload)) = payload {
        let session = renew(&state, &payload.refresh_token).await?;

        return Ok(deliver(session, &headers));
    }

    let token = SessionCookies::from_env()
        .refresh(&headers)
        .ok_or(ApiError::InvalidAuthorizationToken)?;

    // A token that arrived in a cookie never goes back in a body the page can read.
    match renew(&state, &token).await {
        Ok(session) => Ok(cookie_session(&session)),
        Err(e @ (ApiError::InvalidAuthorizationToken | ApiError::NotActiveUser)) => {
            Ok(without_session(e.into_response()))
        }
        Err(e) => Err(e),
    }
}

/// How long a rotated token may still be presented by another tab that read it
/// before the new one arrived. After that, it is a leaked token being reused.
const ROTATION_GRACE_SECS: i64 = 30;

async fn renew(state: &AppState, token: &str) -> Result<SessionResponse, ApiError> {
    let conn = &mut get_conn(&state.pool)
        .await
        .map_err(|e| ApiError::DatabaseConnection(e.1.0.to_string()))?;

    let current = repository::find_by_token(conn, token).await?;
    let now = chrono::Utc::now();
    let just_rotated = current.rotated_within(now, Duration::seconds(ROTATION_GRACE_SECS));
    let concurrent = just_rotated && repository::replacement_usable(conn, &current).await?;

    if !current.usable(now) && !concurrent {
        if current.replaced_by.is_some() && !just_rotated {
            tracing::warn!(
                "reuse of rotated refresh token for user {}; revoking sessions",
                current.user_id
            );
            repository::revoke_for_user(conn, current.user_id)
                .await
                .ok();
            state.sessions.invalidate(current.user_id);
        }

        return Err(ApiError::InvalidAuthorizationToken);
    }

    let user = repository::find_user_by_id(conn, &current.user_id).await?;

    if !user.is_active || user.deleted_at.is_some() {
        return Err(ApiError::NotActiveUser);
    }

    if concurrent {
        return issue_session(conn, user).await;
    }

    let (_, refresh) = repository::rotate(conn, &current).await?;
    let token = generate_jwt(UserAuthInfo::from(user))?;

    Ok(SessionResponse {
        access_token: token,
        refresh_token: refresh,
        expires_in_secs: crate::controllers::jwt::access_token_ttl_secs(),
    })
}

#[utoipa::path(post, path = "/user/logout", request_body = RefreshPayload, responses((status = CREATED), (status = 401, body = ApiError)))]
pub async fn api_logout(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    payload: Option<Json<RefreshPayload>>,
) -> Result<Response, ApiError> {
    let from_cookie = SessionCookies::from_env().refresh(&headers);
    let by_cookie = cookie_mode_requested(&headers) || from_cookie.is_some();
    let token = payload
        .map(|Json(payload)| payload.refresh_token)
        .or(from_cookie);

    let ended = match token {
        Some(token) => end_session(&state, &token).await,
        None if by_cookie => Ok(()),
        None => Err(ApiError::InvalidAuthorizationToken),
    };

    // The page cannot delete these cookies itself, so they go even on failure.
    if by_cookie {
        return Ok(without_session(
            ended.map(|()| StatusCode::OK).into_response(),
        ));
    }

    ended.map(|()| StatusCode::OK.into_response())
}

async fn end_session(state: &AppState, token: &str) -> Result<(), ApiError> {
    let conn = &mut get_conn(&state.pool)
        .await
        .map_err(|e| ApiError::DatabaseConnection(e.1.0.to_string()))?;

    if let Ok(current) = repository::find_by_token(conn, token).await {
        repository::revoke(conn, current.id).await?;
        state.sessions.invalidate(current.user_id);
    }

    Ok(())
}

#[utoipa::path(patch, path = "/user/update", request_body = UpdateUser, responses((status = OK), (status = 401, body = ApiError)))]
pub async fn api_update_user_data(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    input: Json<UpdateUser>,
) -> Result<StatusCode, ApiError> {
    let mut user_input = input.0;
    user_input.sanitize();

    if let Err(errors) = user_input.validate() {
        return Err(ApiError::Request(errors.to_string()));
    }

    let id = extract_claims_from_header(&headers).await?.1.id;

    let conn = &mut get_conn(&state.pool)
        .await
        .map_err(|e| ApiError::DatabaseConnection(e.1.0.to_string()))?;

    if repository::find_user_by_id(conn, &id).await.is_err() {
        return Err(ApiError::UserNotFound);
    }

    match repository::update_user_data(conn, &id, &user_input).await {
        Ok(_) => Ok(StatusCode::OK),
        Err(e) => Err(e),
    }
}

#[utoipa::path(get, path = "/user/me", responses((status = OK, body = User), (status = 401, body = ApiError)))]
pub async fn api_get_logged_user(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<User>, ApiError> {
    let id = extract_claims_from_header(&headers).await?.1.id;

    let conn = &mut get_conn(&state.pool)
        .await
        .map_err(|e| ApiError::DatabaseConnection(e.1.0.to_string()))?;

    let user = repository::find_user_by_id(conn, &id)
        .await
        .map_err(|_| ApiError::UserNotFound)?;

    Ok(Json(user))
}

#[utoipa::path(delete, path = "/user/", responses((status = OK), (status = 401, body = ApiError)))]
pub async fn api_delete_user(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let id = extract_claims_from_header(&headers).await?.1.id;

    let conn = &mut get_conn(&state.pool)
        .await
        .map_err(|e| ApiError::DatabaseConnection(e.1.0.to_string()))?;

    repository::delete_user(conn, &id).await?;

    Ok(StatusCode::OK)
}

#[utoipa::path(patch, path = "/user/password", request_body = UpdateUserPassword, responses((status = OK), (status = 401, body = ApiError)))]
pub async fn api_update_user_password(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    input: Json<UpdateUserPassword>,
) -> Result<StatusCode, ApiError> {
    let user_input = input.0;

    if let Err(errors) = user_input.validate() {
        return Err(ApiError::Request(errors.to_string()));
    }

    if user_input.confirm_password != user_input.new_password {
        return Err(ApiError::PasswordsDoNotMatch);
    }

    let id = extract_claims_from_header(&headers).await?.1.id;

    let conn = &mut get_conn(&state.pool)
        .await
        .map_err(|e| ApiError::DatabaseConnection(e.1.0.to_string()))?;

    let user = repository::find_user_by_id(conn, &id).await?;

    if user.primary_provider != AuthProvider::Email {
        return Err(ApiError::WrongProvider("E-mail".to_string()));
    }

    let is_current_password_valid = match &user.password_hash {
        Some(hash) => password_verify(&user_input.current_password, hash),
        None => false,
    };

    if !is_current_password_valid {
        return Err(ApiError::InvalidPassword);
    }

    let hashed = password_hash(&user_input.new_password);

    repository::update_user_password(conn, &id, hashed).await?;

    let revoked = repository::revoke_for_user(conn, id).await?;
    state.sessions.invalidate(id);

    tracing::info!("password changed; {revoked} session(s) revoked for user {id}");

    Ok(StatusCode::OK)
}

#[utoipa::path(get, path = "/notebook/{id}/permissions", responses((status = OK, body = crate::domain::team::TeamRoleView), (status = 401, body = ApiError)))]
pub async fn api_get_user_notebook_permissions(
    State(state): State<Arc<AppState>>,
    Path(notebook_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<crate::domain::team::TeamRoleView>, ApiError> {
    let id = match extract_claims_from_header(&headers).await {
        Ok(data) => Some(data.1.id),
        Err(_) => None,
    };

    get_user_notebook_permissions(&state.pool, &notebook_id, id).await
}

#[utoipa::path(post, path = "/user/request-password-reset", request_body = UserEmail, responses((status = CREATED), (status = 401, body = ApiError)))]
pub async fn api_request_password_reset(
    State(state): State<Arc<AppState>>,
    Json(input): Json<UserEmail>,
) -> Result<StatusCode, ApiError> {
    let mut email = input;
    email.sanitize();

    if let Err(errors) = email.validate() {
        return Err(ApiError::Request(errors.to_string()));
    }

    let conn = &mut get_conn(&state.pool)
        .await
        .map_err(|e| ApiError::DatabaseConnection(e.1.0.to_string()))?;

    let user = match repository::find_user_by_email(conn, &email.email).await {
        Ok(u) => u,
        Err(_) => return Ok(StatusCode::OK),
    };

    if user.primary_provider != AuthProvider::Email {
        return Err(ApiError::WrongProvider(format!(
            "{:?}",
            user.primary_provider
        )));
    }

    let reset_token = crate::controllers::jwt::generate_reset_token(user.id)?;
    let frontend_url = crate::controllers::utils::get_frontend_url_from_env()
        .unwrap_or_else(|_| "http://localhost:3000".to_string());

    let reset_link = format!("{}/reset-password?token={}", frontend_url, reset_token);

    send_password_reset_email(&user, &reset_link).await?;

    Ok(StatusCode::OK)
}

#[utoipa::path(post, path = "/user/execute-password-reset", request_body = ResetPasswordPayload, responses((status = CREATED), (status = 401, body = ApiError)))]
pub async fn api_execute_password_reset(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<ResetPasswordPayload>,
) -> Result<StatusCode, ApiError> {
    if let Err(errors) = payload.validate() {
        return Err(ApiError::Request(errors.to_string()));
    }

    let claims = crate::controllers::jwt::verify_reset_token(&payload.token)?;

    let conn = &mut get_conn(&state.pool)
        .await
        .map_err(|e| ApiError::DatabaseConnection(e.1.0.to_string()))?;

    let user = repository::find_user_by_id(conn, &claims.sub).await?;

    if crate::controllers::jwt::reset_token_was_consumed(&claims, user.password_changed_at) {
        return Err(ApiError::InvalidAuthorizationToken);
    }

    let hashed_password = crate::controllers::utils::password_hash(&payload.new_password);

    repository::update_user_password(conn, &claims.sub, hashed_password).await?;

    let revoked = repository::revoke_for_user(conn, claims.sub).await?;
    state.sessions.invalidate(claims.sub);

    tracing::info!(
        "password reset; {revoked} session(s) revoked for user {}",
        claims.sub
    );

    Ok(StatusCode::OK)
}
