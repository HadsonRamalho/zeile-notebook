//! What a client may decide in a request body, and what stays up to the server.

use axum::http::{HeaderMap, StatusCode};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::controllers::jwt::extract_claims_from_header;
use crate::controllers::metrics::authorized_to_scrape;
use crate::domain::user::oauth::controller::finish_login;
use crate::domain::user::oauth::provider::{OAuthIdentity, Provider};
use crate::domain::user::{
    AuthProvider, User, UserAuthInfo, UserRole, find_user_by_email, find_user_by_provider_id,
};
use crate::routes::test_support::Owner;

const PASSWORD: &str = "a-long-enough-password";

async fn connection() -> AsyncPgConnection {
    let url = crate::test_toolchain::database_url().expect("database");
    AsyncPgConnection::establish(&url)
        .await
        .expect("connection")
}

async fn sql(statement: String) {
    diesel::sql_query(statement)
        .execute(&mut connection().await)
        .await
        .expect("statement");
}

fn new_email() -> String {
    format!("account_{}@example.test", Uuid::new_v4())
}

async fn register(owner: &Owner, body: Value) -> (StatusCode, Value) {
    owner.request("POST", "/api/user/register", body).await
}

async fn stored(email: &str) -> User {
    find_user_by_email(&mut connection().await, email)
        .await
        .expect("account")
}

async fn login_status(owner: &Owner, email: &str) -> StatusCode {
    owner
        .request(
            "POST",
            "/api/user/login",
            json!({ "email": email, "password": PASSWORD }),
        )
        .await
        .0
}

/// Finishes a provider login and returns the account the session belongs to.
async fn provider_login(owner: &Owner, external_id: &str, email: &str) -> Uuid {
    let identity = OAuthIdentity {
        external_id: external_id.to_string(),
        name: "Provider".to_string(),
        email: email.to_string(),
        email_verified: true,
        avatar_url: None,
    };
    let response = finish_login(owner.state.clone(), Provider::Google, identity, None).await;
    let location = response.headers()["location"].to_str().expect("location");
    let token = location
        .split_once("token=")
        .and_then(|(_, rest)| rest.split('&').next())
        .unwrap_or_else(|| panic!("no session in {location}"));

    let mut headers = HeaderMap::new();
    headers.insert("authorization", format!("Bearer {token}").parse().unwrap());
    extract_claims_from_header(&headers)
        .await
        .expect("claims")
        .1
        .id
}

#[tokio::test]
async fn the_signup_form_creates_an_account_that_can_log_in() {
    let Some(owner) = Owner::create().await else {
        return;
    };
    let email = new_email();

    let (status, session) = register(
        &owner,
        json!({
            "name": " Ada ",
            "email": email.to_uppercase(),
            "password": PASSWORD,
            "confirmPassword": PASSWORD,
            "passwordHash": PASSWORD,
            "primaryProvider": "Email",
        }),
    )
    .await;

    assert_eq!(status, StatusCode::CREATED, "{session}");
    assert!(session["accessToken"].is_string());
    assert!(session["refreshToken"].is_string());

    let user = stored(&email).await;
    assert_eq!(user.name, "Ada");
    assert_ne!(user.password_hash.as_deref(), Some(PASSWORD));
    assert_eq!(login_status(&owner, &email).await, StatusCode::OK);
}

#[tokio::test]
async fn fields_the_server_decides_are_ignored_at_signup() {
    let Some(owner) = Owner::create().await else {
        return;
    };

    for provider in ["Email", "Google", "Github"] {
        let email = new_email();
        let external_id = Uuid::new_v4().to_string();

        let (status, body) = register(
            &owner,
            json!({
                "name": "Ada",
                "email": email,
                "passwordHash": PASSWORD,
                "primaryProvider": provider,
                "githubId": external_id,
                "googleId": external_id,
                "avatarUrl": "https://example.test/a.png",
                "role": "Admin",
                "isActive": false,
                "id": Uuid::nil(),
            }),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{provider}: {body}");

        let user = stored(&email).await;
        assert_eq!(user.primary_provider, AuthProvider::Email, "{provider}");
        assert_eq!(user.github_id, None);
        assert_eq!(user.google_id, None);
        assert_eq!(user.avatar_url, None);
        assert_eq!(user.role, UserRole::User);
        assert!(user.is_active);
        assert_ne!(user.id, Uuid::nil());
        assert_ne!(user.password_hash.as_deref(), Some(PASSWORD), "{provider}");
        assert_eq!(login_status(&owner, &email).await, StatusCode::OK);
    }
}

#[tokio::test]
async fn signup_requires_a_password() {
    let Some(owner) = Owner::create().await else {
        return;
    };

    for password in [Value::Null, json!("")] {
        let email = new_email();
        let (status, _) = register(
            &owner,
            json!({
                "name": "Ada",
                "email": email,
                "passwordHash": password,
                "primaryProvider": "Google",
            }),
        )
        .await;

        assert!(status.is_client_error(), "{password}: {status}");
        assert!(
            find_user_by_email(&mut connection().await, &email)
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn a_provider_login_reaches_the_account_of_that_identity() {
    let Some(owner) = Owner::create().await else {
        return;
    };
    let external_id = Uuid::new_v4().to_string();
    let (form_email, provider_email) = (new_email(), new_email());

    let (status, _) = register(
        &owner,
        json!({
            "name": "Ada",
            "email": form_email,
            "passwordHash": PASSWORD,
            "primaryProvider": "Email",
            "googleId": external_id,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let first = provider_login(&owner, &external_id, &provider_email).await;
    let again = provider_login(&owner, &external_id, &provider_email).await;

    let user = stored(&provider_email).await;
    assert_eq!(first, user.id);
    assert_eq!(again, user.id);
    assert_ne!(first, stored(&form_email).await.id);
    assert_eq!(user.primary_provider, AuthProvider::Google);
    assert_eq!(user.password_hash, None);
    assert_eq!(
        find_user_by_provider_id(&mut connection().await, AuthProvider::Google, &external_id)
            .await
            .expect("linked account")
            .id,
        user.id
    );
}

#[tokio::test]
async fn an_admin_scrapes_the_metrics_through_a_proxy() {
    let Some(owner) = Owner::create().await else {
        return;
    };
    let peer = "127.0.0.1:9100".parse().unwrap();

    for (role, allowed) in [(UserRole::User, false), (UserRole::Admin, true)] {
        if role == UserRole::Admin {
            sql(format!(
                "UPDATE users SET role = 'admin' WHERE id = '{}'",
                owner.user_id
            ))
            .await;
        }
        let token = crate::controllers::jwt::generate_jwt(UserAuthInfo {
            id: owner.user_id,
            public_id: 1,
            email: new_email(),
            role,
        })
        .expect("token");
        let mut headers = HeaderMap::new();
        headers.insert("authorization", format!("Bearer {token}").parse().unwrap());
        headers.insert("x-forwarded-for", "203.0.113.7".parse().unwrap());

        assert_eq!(
            authorized_to_scrape(&owner.state.pool, &headers, Some(&peer), None).await,
            allowed,
            "{role:?}"
        );
    }
}

async fn create_team(owner: &Owner) -> (String, Vec<Value>) {
    let (status, team) = owner
        .request("POST", "/api/team", json!({ "name": "Test team" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{team}");
    let team_id = team["id"].as_str().expect("team id").to_string();

    (team_id.clone(), roles(owner, &team_id).await)
}

async fn roles(owner: &Owner, team_id: &str) -> Vec<Value> {
    let (status, roles) = owner
        .request("GET", &format!("/api/team/{team_id}/roles"), Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK, "{roles}");
    roles.as_array().expect("roles").clone()
}

fn role_id(roles: &[Value], name: &str) -> Value {
    roles
        .iter()
        .find(|role| role["name"] == name)
        .expect("role")["id"]
        .clone()
}

#[tokio::test]
async fn a_team_only_uses_its_own_roles() {
    let (Some(owner), Some(other)) = (Owner::create().await, Owner::create().await) else {
        return;
    };
    let (team, own_roles) = create_team(&owner).await;
    let (other_team, other_roles) = create_team(&other).await;
    let path = format!("/api/team/{team}/roles");

    let edit = |id: Value| json!({ "id": id, "name": "Renamed", "canManageTeam": true });

    let (status, _) = owner
        .request("PATCH", &path, edit(role_id(&own_roles, "Member")))
        .await;
    assert_eq!(status, StatusCode::OK);

    let foreign = role_id(&other_roles, "Member");
    let (status, _) = owner.request("PATCH", &path, edit(foreign.clone())).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let after = roles(&other, &other_team).await;
    assert_eq!(role_id(&after, "Member"), foreign);

    let (status, _) = owner
        .request(
            "POST",
            &format!("/api/team/{team}/invites"),
            json!({ "email": new_email(), "roleId": foreign }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn saving_content_keeps_the_visibility_rule() {
    let (Some(owner), Some(member)) = (Owner::create().await, Owner::create().await) else {
        return;
    };
    let (team, team_roles) = create_team(&owner).await;
    let member_role = role_id(&team_roles, "Member");
    sql(format!(
        "INSERT INTO team_members (team_id, user_id, role_id) VALUES ('{team}', '{}', '{}')",
        member.user_id,
        member_role.as_str().expect("role id")
    ))
    .await;

    let (status, page) = owner
        .request(
            "POST",
            &format!("/api/team/{team}/notebooks"),
            json!({ "title": "Page" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    let page = page.as_str().expect("page id");
    let path = format!("/api/notebook/{page}/content");

    // The title tells whether the content was saved; the last column is the stored visibility.
    for (caller, title, sent, stored) in [
        (&member, "first", false, false),
        (&member, "second", true, false),
        (&owner, "third", true, true),
        (&member, "fourth", false, true),
        (&owner, "fifth", false, false),
    ] {
        let (status, body) = caller
            .request(
                "PUT",
                &path,
                json!({ "title": title, "blocks": [], "isPublic": sent }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{title}: {body}");

        let (_, notebook) = owner
            .request("GET", &format!("/api/notebook/{page}"), Value::Null)
            .await;
        assert_eq!(notebook["title"], title);
        assert_eq!(notebook["isPublic"], stored, "{title}");
    }

    let outsider = Owner::create().await.expect("database");
    let (status, _) = outsider
        .request(
            "PUT",
            &path,
            json!({ "title": "sixth", "blocks": [], "isPublic": false }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}
