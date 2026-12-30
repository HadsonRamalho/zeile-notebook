use axum::body::Body;
use axum::http::{Request, Response};
use http_body_util::BodyExt;
use tower::ServiceExt;

use crate::bootstrap;
use crate::routes::build_router;

static CRYPTO: std::sync::Once = std::sync::Once::new();

pub async fn router_and_state() -> (axum::Router, std::sync::Arc<crate::models::state::AppState>) {
    CRYPTO.call_once(|| {
        bootstrap::install_crypto_provider().expect("crypto provider");
    });

    let pool = bootstrap::build_pool(
        "postgres://user:password@127.0.0.1:1/database-that-does-not-exist".to_string(),
    )
    .expect("pool is lazy and must be built without connecting");

    let state = bootstrap::build_state(pool).expect("state");

    (build_router(state.clone()).await, state)
}

pub async fn router_with_unreachable_database() -> axum::Router {
    router_and_state().await.0
}

pub async fn respond(request: Request<Body>) -> Response<Body> {
    router_with_unreachable_database()
        .await
        .oneshot(request)
        .await
        .expect("response")
}

pub async fn body_as_text(response: Response<Body>) -> String {
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();

    String::from_utf8_lossy(&bytes).to_string()
}

pub fn get(path: &str) -> Request<Body> {
    Request::builder()
        .uri(path)
        .body(Body::empty())
        .expect("request")
}

pub fn get_with_headers(path: &str, headers: &[(&str, &str)]) -> Request<Body> {
    let mut builder = Request::builder().uri(path);

    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }

    builder.body(Body::empty()).expect("request")
}

pub fn post_from(path: &str, peer: &str, headers: &[(&str, &str)]) -> Request<Body> {
    let peer: std::net::SocketAddr = peer.parse().expect("peer address");

    let mut builder = Request::builder()
        .method("POST")
        .uri(path)
        .extension(axum::extract::ConnectInfo(peer));

    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }

    builder.body(Body::empty()).expect("request")
}

/// A real user owning a real notebook, so requests go through authentication
/// and permission checks exactly like production ones.
pub struct Owner {
    pub user_id: uuid::Uuid,
    pub notebook_id: uuid::Uuid,
    pub router: axum::Router,
    pub state: std::sync::Arc<crate::models::state::AppState>,
    token: String,
}

impl Owner {
    /// `None` when there is no test database, in which case the test is skipped.
    pub async fn create() -> Option<Self> {
        Self::create_with(|_| {}).await
    }

    pub async fn create_with(
        configure: impl FnOnce(&mut crate::models::state::AppState),
    ) -> Option<Self> {
        use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};

        let url = crate::test_toolchain::database_url()?;
        let migration_url = url.clone();
        tokio::task::spawn_blocking(move || {
            crate::db_migrations::ensure_test_database_migrated(&migration_url)
        })
        .await
        .expect("migrations");

        let mut conn = AsyncPgConnection::establish(&url)
            .await
            .expect("test database connection");

        let user_id = uuid::Uuid::new_v4();
        let notebook_id = uuid::Uuid::new_v4();
        let public_id = rand::random::<u32>() as i32 & i32::MAX;
        let email = format!("test_{user_id}@example.test");

        for statement in [
            format!(
                "INSERT INTO users (id, public_id, name, email, primary_provider, role, is_active) \
                 VALUES ('{user_id}', {public_id}, 'Test', '{email}', 'email', 'user', true)"
            ),
            format!(
                "INSERT INTO notebooks (id, user_id, title) \
                 VALUES ('{notebook_id}', '{user_id}', 'Test notebook')"
            ),
        ] {
            diesel::sql_query(statement)
                .execute(&mut conn)
                .await
                .expect("insert test fixture");
        }

        // Same value the OAuth state tests use: they share this process.
        unsafe { std::env::set_var("JWT_SECRET", "test-secret-for-reset") };

        let token = crate::controllers::jwt::generate_jwt(crate::domain::user::UserAuthInfo {
            id: user_id,
            public_id,
            email,
            role: crate::domain::user::UserRole::User,
        })
        .expect("token");

        CRYPTO.call_once(|| {
            bootstrap::install_crypto_provider().expect("crypto provider");
        });
        let mut state =
            bootstrap::build_state(bootstrap::build_pool(url).expect("pool")).expect("state");

        configure(std::sync::Arc::get_mut(&mut state).expect("state is not shared yet"));

        Some(Self {
            user_id,
            notebook_id,
            router: build_router(state.clone()).await,
            state,
            token,
        })
    }

    pub async fn sql(&self, statement: String) {
        use diesel_async::RunQueryDsl;

        let mut conn = self.state.pool.get().await.expect("test connection");
        diesel::sql_query(statement)
            .execute(&mut conn)
            .await
            .expect("test statement");
    }

    /// Creates a team administered by this user, as the app does.
    pub async fn team(&self) -> Team<'_> {
        let team = Team {
            admin: self,
            id: uuid::Uuid::new_v4(),
            notebook_id: uuid::Uuid::new_v4(),
        };
        self.sql(format!(
            "INSERT INTO teams (id, name) VALUES ('{}', 'Test team')",
            team.id
        ))
        .await;
        self.sql(format!(
            "INSERT INTO notebooks (id, team_id, title) VALUES ('{}', '{}', 'Team notebook')",
            team.notebook_id, team.id
        ))
        .await;
        team.join(self, &["team.manage"]).await;
        team
    }

    pub fn access_token(&self) -> &str {
        &self.token
    }

    pub async fn request(
        &self,
        method: &str,
        path: &str,
        body: serde_json::Value,
    ) -> (axum::http::StatusCode, serde_json::Value) {
        // Rate limits are per origin; one address per user keeps tests independent.
        let [a, b, c, ..] = *self.user_id.as_bytes();
        let peer = std::net::SocketAddr::from(([10, a, b, c], 5000));

        self.request_from(peer, &[], method, path, body).await
    }

    pub async fn request_from(
        &self,
        peer: std::net::SocketAddr,
        headers: &[(&str, &str)],
        method: &str,
        path: &str,
        body: serde_json::Value,
    ) -> (axum::http::StatusCode, serde_json::Value) {
        let mut request = Request::builder().method(method).uri(path);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }

        let request = request
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", self.token))
            .extension(axum::extract::ConnectInfo(peer))
            .body(Body::from(body.to_string()))
            .expect("request");

        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .expect("response");
        let status = response.status();
        let text = body_as_text(response).await;
        let json =
            serde_json::from_str(&text).unwrap_or_else(|_| serde_json::Value::String(text.clone()));

        (status, json)
    }
}

pub struct Team<'a> {
    admin: &'a Owner,
    pub id: uuid::Uuid,
    pub notebook_id: uuid::Uuid,
}

impl Team<'_> {
    pub async fn role(&self, keys: &[&str]) -> uuid::Uuid {
        let role = uuid::Uuid::new_v4();
        self.admin
            .sql(format!(
                "INSERT INTO team_roles (id, team_id, name) VALUES ('{role}', '{}', 'Role {role}')",
                self.id
            ))
            .await;
        for key in keys {
            self.grant(role, key, "team", None, "allow").await;
        }
        role
    }

    /// Adds `user` with a role of its own holding `keys` on the whole team.
    pub async fn join(&self, user: &Owner, keys: &[&str]) -> uuid::Uuid {
        let role = self.role(keys).await;
        self.admin
            .sql(format!(
                "INSERT INTO team_members (team_id, user_id, role_id) \
                 VALUES ('{}', '{}', '{role}')",
                self.id, user.user_id
            ))
            .await;
        role
    }

    pub async fn grant(
        &self,
        role: uuid::Uuid,
        key: &str,
        target_kind: &str,
        target_id: Option<uuid::Uuid>,
        effect: &str,
    ) {
        let target_id = target_id.map_or("NULL".to_string(), |id| format!("'{id}'"));
        self.admin
            .sql(format!(
                "INSERT INTO permission_grants \
                 (subject_kind, subject_id, scope_team_id, permission_key, target_kind, target_id, effect) \
                 VALUES ('role', '{role}', '{}', '{key}', '{target_kind}', {target_id}, '{effect}')",
                self.id
            ))
            .await;
    }

    pub async fn allowed(&self, user: &Owner, key: &str) -> bool {
        crate::controllers::permissions::capabilities(
            &self.admin.state.pool,
            Some(user.user_id),
            self.notebook_id,
        )
        .await
        .expect("capabilities")
        .can(key, &crate::controllers::permissions::TargetCtx::default())
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        let session = crate::http::execution_session(self.user_id, self.notebook_id);

        for dir in ["files", "files/go", "files/cpp", "files/zig", "logs"] {
            std::fs::remove_dir_all(format!("{dir}/{session}")).ok();
        }
    }
}
