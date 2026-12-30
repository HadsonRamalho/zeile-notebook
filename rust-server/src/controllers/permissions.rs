use std::collections::HashSet;
use std::sync::Arc;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{Path, State};
use dashmap::DashMap;
use diesel::prelude::*;
use diesel_async::{AsyncPgConnection, RunQueryDsl, pooled_connection::deadpool::Pool};
use hyper::StatusCode;
use rustls::ClientConfig;
use rustls_platform_verifier::ConfigVerifierExt;
use serde::Serialize;
use uuid::Uuid;

use crate::controllers::sync::PresenceRegistry;
use crate::controllers::utils::get_conn;
use crate::domain::grants::{GrantEffect, GrantSubjectKind, GrantTargetKind, PermissionGrant};
use crate::domain::team::find_team_member_with_role;
use crate::extractors::{DbConn, OptionalAuthUser};
use crate::models::error::ApiError;
use crate::models::state::AppState;
use crate::schema::notebooks;
use crate::schema::permission_grants;
use crate::sec::catalog::catalog;

#[derive(Debug, Clone)]
pub struct NotebookCtx {
    pub notebook_id: Uuid,
    pub team_id: Option<Uuid>,
    pub owner_user_id: Option<Uuid>,
    pub is_public: bool,
}

#[derive(Debug, Clone, Default)]
pub struct TargetCtx {
    pub block_id: Option<Uuid>,
    pub block_type: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CapabilitySet {
    all: bool,
    grants: Vec<PermissionGrant>,
    ctx: NotebookCtx,
}

fn effective_keys(key: &str) -> HashSet<String> {
    let cat = catalog();
    let mut out = HashSet::new();
    let mut stack = vec![key.to_string()];
    while let Some(k) = stack.pop() {
        if out.insert(k.clone()) {
            for parent in cat.implied_by(&k) {
                stack.push(parent.clone());
            }
        }
    }
    out
}

impl CapabilitySet {
    #[cfg(test)]
    pub fn legacy(grants: Vec<PermissionGrant>, ctx: NotebookCtx, user: Option<Uuid>) -> Self {
        let mut caps = Self {
            all: user.is_some() && ctx.owner_user_id == user,
            grants,
            ctx,
        };
        caps.all = caps.all || caps.evaluate("team.manage", &TargetCtx::default());
        caps
    }

    pub fn ctx(&self) -> &NotebookCtx {
        &self.ctx
    }

    pub fn is_owner_or_admin(&self) -> bool {
        self.all
    }

    pub fn can(&self, key: &str, target: &TargetCtx) -> bool {
        if self.all {
            return true;
        }
        self.evaluate(key, target)
    }

    fn evaluate(&self, key: &str, target: &TargetCtx) -> bool {
        let keys = effective_keys(key);

        let mut best_level: i32 = -1;
        let mut deny_at_best = false;
        let mut allow_at_best = false;

        for grant in &self.grants {
            if !keys.contains(grant.permission_key.as_str()) {
                continue;
            }
            let level = match self.target_level(grant, target) {
                Some(level) => level as i32,
                None => continue,
            };
            if level > best_level {
                best_level = level;
                deny_at_best = grant.effect == GrantEffect::Deny;
                allow_at_best = grant.effect == GrantEffect::Allow;
            } else if level == best_level {
                match grant.effect {
                    GrantEffect::Deny => deny_at_best = true,
                    GrantEffect::Allow => allow_at_best = true,
                }
            }
        }

        if best_level < 0 {
            return false;
        }
        if deny_at_best {
            return false;
        }
        allow_at_best
    }

    fn target_level(&self, grant: &PermissionGrant, target: &TargetCtx) -> Option<u8> {
        match grant.target_kind {
            GrantTargetKind::Global => Some(0),
            GrantTargetKind::Team => Some(1),
            GrantTargetKind::Notebook => {
                if grant.target_id == Some(self.ctx.notebook_id) {
                    Some(2)
                } else {
                    None
                }
            }
            GrantTargetKind::BlockType => match (&grant.target_value, &target.block_type) {
                (Some(value), Some(kind)) if value == kind => Some(3),
                _ => None,
            },
            GrantTargetKind::Block => match (grant.target_id, target.block_id) {
                (Some(a), Some(b)) if a == b => Some(4),
                _ => None,
            },
            GrantTargetKind::Chat => None,
        }
    }
}

pub async fn resolve_capabilities(
    conn: &mut AsyncPgConnection,
    ctx: NotebookCtx,
    user_id: Option<Uuid>,
) -> Result<CapabilitySet, ApiError> {
    let owner = matches!(
        (ctx.owner_user_id, user_id),
        (Some(owner), Some(uid)) if owner == uid
    );

    let mut grants: Vec<PermissionGrant> = Vec::new();

    if let (Some(team_id), Some(uid)) = (ctx.team_id, user_id)
        && let Ok((_, role)) = find_team_member_with_role(conn, team_id, uid).await
    {
        let team_grants = permission_grants::table
            .filter(permission_grants::scope_team_id.eq(team_id))
            .filter(
                permission_grants::subject_kind
                    .eq(GrantSubjectKind::Role)
                    .and(permission_grants::subject_id.eq(role.id))
                    .or(permission_grants::subject_kind
                        .eq(GrantSubjectKind::User)
                        .and(permission_grants::subject_id.eq(uid))),
            )
            .select(PermissionGrant::as_select())
            .load(conn)
            .await
            .map_err(ApiError::from)?;
        grants.extend(team_grants);
    }

    if ctx.is_public {
        grants.push(PermissionGrant {
            id: Uuid::nil(),
            subject_kind: GrantSubjectKind::Principal,
            subject_id: None,
            subject_principal: Some("public_baseline".to_string()),
            scope_team_id: None,
            permission_key: "notebook.view".to_string(),
            target_kind: GrantTargetKind::Notebook,
            target_id: Some(ctx.notebook_id),
            target_value: None,
            effect: GrantEffect::Allow,
            created_at: chrono::Utc::now().naive_utc(),
        });

        let principal = match user_id {
            Some(_) => "authenticated",
            None => "anonymous",
        };
        let principal_grants = permission_grants::table
            .filter(permission_grants::subject_kind.eq(GrantSubjectKind::Principal))
            .filter(permission_grants::subject_principal.eq(principal))
            .filter(permission_grants::target_kind.eq(GrantTargetKind::Notebook))
            .filter(permission_grants::target_id.eq(ctx.notebook_id))
            .select(PermissionGrant::as_select())
            .load(conn)
            .await
            .map_err(ApiError::from)?;
        grants.extend(principal_grants);
    }

    let mut caps = CapabilitySet {
        all: owner,
        grants,
        ctx,
    };

    if !caps.all && caps.evaluate("team.manage", &TargetCtx::default()) {
        caps.all = true;
    }

    Ok(caps)
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct GrantView {
    pub permission_key: String,
    pub effect: GrantEffect,
    pub target_kind: GrantTargetKind,
    pub target_id: Option<Uuid>,
    pub target_value: Option<String>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct CapabilitySnapshot {
    pub all: bool,
    pub grants: Vec<GrantView>,
}

impl CapabilitySet {
    pub fn snapshot(&self) -> CapabilitySnapshot {
        CapabilitySnapshot {
            all: self.all,
            grants: self
                .grants
                .iter()
                .map(|g| GrantView {
                    permission_key: g.permission_key.clone(),
                    effect: g.effect,
                    target_kind: g.target_kind,
                    target_id: g.target_id,
                    target_value: g.target_value.clone(),
                })
                .collect(),
        }
    }
}

pub async fn require(
    pool: &Pool<AsyncPgConnection>,
    user_id: Option<Uuid>,
    notebook_id: Uuid,
    key: &str,
    target: &TargetCtx,
) -> Result<CapabilitySet, ApiError> {
    let caps = capabilities(pool, user_id, notebook_id).await?;
    if caps.can(key, target) {
        Ok(caps)
    } else {
        Err(ApiError::PermissionDenied(key.to_string()))
    }
}

/// Layer that checks a fixed permission `key` against the `{id}` path param,
/// before the handler runs — so a route wired through this can't repeat the
/// bug of Q51 (fetching the resource, then checking access to it).
pub fn require_permission(
    key: &'static str,
) -> impl Fn(
    State<Arc<AppState>>,
    Path<Uuid>,
    OptionalAuthUser,
    axum::extract::Request,
    axum::middleware::Next,
) -> futures_util::future::BoxFuture<'static, axum::response::Response>
+ Clone
+ Send
+ Sync
+ 'static {
    move |State(state), Path(notebook_id), OptionalAuthUser(user_id), request, next| {
        Box::pin(async move {
            match require(
                &state.pool,
                user_id,
                notebook_id,
                key,
                &TargetCtx::default(),
            )
            .await
            {
                Ok(_) => next.run(request).await,
                Err(e) => axum::response::IntoResponse::into_response(e),
            }
        })
    }
}

pub async fn require_team_permission(
    conn: &mut AsyncPgConnection,
    user_id: Uuid,
    team_id: Uuid,
    key: &str,
) -> Result<(), ApiError> {
    let ctx = NotebookCtx {
        notebook_id: Uuid::nil(),
        team_id: Some(team_id),
        owner_user_id: None,
        is_public: false,
    };
    let caps = resolve_capabilities(conn, ctx, Some(user_id)).await?;
    if caps.can(key, &TargetCtx::default()) {
        Ok(())
    } else {
        Err(ApiError::PermissionDenied(key.to_string()))
    }
}

pub const CRITICAL_TEAM_KEYS: &[&str] = &[
    "notebook.manage_privacy",
    "notebook.pages.delete",
    "team.invite_users",
    "team.remove_users",
];

pub async fn member_has_capability(
    conn: &mut AsyncPgConnection,
    team_id: Uuid,
    user_id: Uuid,
    key: &str,
) -> Result<bool, ApiError> {
    let ctx = NotebookCtx {
        notebook_id: Uuid::nil(),
        team_id: Some(team_id),
        owner_user_id: None,
        is_public: false,
    };
    let caps = resolve_capabilities(conn, ctx, Some(user_id)).await?;
    Ok(caps.can(key, &TargetCtx::default()))
}

pub async fn caller_role_in_team(
    conn: &mut AsyncPgConnection,
    team_id: Uuid,
    user_id: Uuid,
) -> Option<Uuid> {
    crate::domain::team::find_team_member_with_role(conn, team_id, user_id)
        .await
        .ok()
        .map(|(_, role)| role.id)
}

pub async fn ensure_team_not_locked(
    conn: &mut AsyncPgConnection,
    team_id: Uuid,
    exclude_user: Option<Uuid>,
) -> Result<(), ApiError> {
    let members = crate::domain::team::find_team_members_with_roles(conn, team_id).await?;
    for key in CRITICAL_TEAM_KEYS {
        let mut covered = false;
        for (member, _) in &members {
            if Some(member.user_id) == exclude_user {
                continue;
            }
            if member_has_capability(conn, team_id, member.user_id, key).await? {
                covered = true;
                break;
            }
        }
        if !covered {
            return Err(ApiError::Request(format!(
                "A operação deixaria o time sem nenhum membro com a permissão '{key}'",
            )));
        }
    }
    Ok(())
}

pub async fn capabilities(
    pool: &Pool<AsyncPgConnection>,
    user_id: Option<Uuid>,
    notebook_id: Uuid,
) -> Result<CapabilitySet, ApiError> {
    let conn = &mut get_conn(pool)
        .await
        .map_err(|e| ApiError::DatabaseConnection(e.1.0.to_string()))?;

    let notebook = crate::domain::notebook::find_notebook_by_id(conn, &notebook_id).await?;

    let ctx = NotebookCtx {
        notebook_id,
        team_id: notebook.team_id,
        owner_user_id: notebook.user_id,
        is_public: notebook.is_public,
    };

    resolve_capabilities(conn, ctx, user_id).await
}

// capabilities cache on connect, keyed by (user, notebook) with ttl + fan-out invalidation
const CAPS_TTL: Duration = Duration::from_secs(30);
const CAPS_CACHE_MAX: usize = 100_000;

type CapsCacheKey = (Option<Uuid>, Uuid);
type CapsCacheEntry = (CapabilitySet, Instant);

static CAPS_CACHE: LazyLock<DashMap<CapsCacheKey, CapsCacheEntry>> = LazyLock::new(DashMap::new);

pub async fn capabilities_cached(
    pool: &Pool<AsyncPgConnection>,
    user_id: Option<Uuid>,
    notebook_id: Uuid,
) -> Result<CapabilitySet, ApiError> {
    let key = (user_id, notebook_id);
    if let Some(entry) = CAPS_CACHE.get(&key)
        && entry.1.elapsed() < CAPS_TTL
    {
        return Ok(entry.0.clone());
    }

    let caps = capabilities(pool, user_id, notebook_id).await?;

    // clean up old entries if the ceiling is exceeded
    if CAPS_CACHE.len() >= CAPS_CACHE_MAX {
        CAPS_CACHE.retain(|_, v| v.1.elapsed() < CAPS_TTL);
    }
    CAPS_CACHE.insert(key, (caps.clone(), Instant::now()));
    Ok(caps)
}

pub fn invalidate_caps_cache(notebook_id: Uuid) {
    CAPS_CACHE.retain(|k, _| k.1 != notebook_id);
}

pub fn capabilities_updated_signal() -> String {
    serde_json::to_string(&crate::models::ws_message::WsServerMessage::CapabilitiesUpdated)
        .expect("WsServerMessage::CapabilitiesUpdated always serializes")
}

// invalidates the cache and pushes `capabilities_updated` to local rooms
pub async fn broadcast_capability_change_local(presence: &PresenceRegistry, notebook_id: Uuid) {
    invalidate_caps_cache(notebook_id);

    // collect the channels before sending, without holding a dashmap ref across the await
    let txs: Vec<tokio::sync::mpsc::Sender<String>> = match presence.get(&notebook_id) {
        Some(room) => room
            .subscribers
            .iter()
            .map(|m| m.value().tx.clone())
            .collect(),
        None => return,
    };

    for tx in txs {
        tx.send(capabilities_updated_signal()).await.ok();
    }
}

pub async fn broadcast_capability_change(
    pool: &Pool<AsyncPgConnection>,
    presence: &PresenceRegistry,
    notebook_id: Uuid,
) {
    broadcast_capability_change_local(presence, notebook_id).await;

    // notify other nodes (best-effort); notebook_id is a validated uuid
    if let Ok(mut conn) = get_conn(pool).await {
        diesel::sql_query(format!("SELECT pg_notify('zeile_caps', '{}')", notebook_id))
            .execute(&mut conn)
            .await
            .ok();
    }
}

// listens for NOTIFY zeile_caps and applies the local fan-out; reconnects on drop
pub async fn caps_listen_loop(db_url: String, presence: PresenceRegistry) {
    loop {
        if let Err(e) = run_caps_listener(&db_url, &presence).await {
            tracing::warn!("capabilities listener unavailable: {e}; retrying in 5s");
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

async fn run_caps_listener(
    db_url: &str,
    presence: &PresenceRegistry,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // one task drives the connection so we can read the notifications
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let (client, conn_task) = if crate::routes::database_tls_enabled() {
        let rustls_config = ClientConfig::with_platform_verifier()?;
        let tls = tokio_postgres_rustls::MakeRustlsConnect::new(rustls_config);
        let (client, mut connection) = tokio_postgres::connect(db_url, tls).await?;
        let conn_task = tokio::spawn(async move {
            let mut stream = futures_util::stream::poll_fn(move |cx| connection.poll_message(cx));
            while let Some(msg) = futures_util::StreamExt::next(&mut stream).await {
                match msg {
                    Ok(tokio_postgres::AsyncMessage::Notification(n)) => {
                        tx.send(n.payload().to_string()).ok();
                    }
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
        });
        (client, conn_task)
    } else {
        let (client, mut connection) =
            tokio_postgres::connect(db_url, tokio_postgres::NoTls).await?;
        let conn_task = tokio::spawn(async move {
            let mut stream = futures_util::stream::poll_fn(move |cx| connection.poll_message(cx));
            while let Some(msg) = futures_util::StreamExt::next(&mut stream).await {
                match msg {
                    Ok(tokio_postgres::AsyncMessage::Notification(n)) => {
                        tx.send(n.payload().to_string()).ok();
                    }
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
        });
        (client, conn_task)
    };

    client.batch_execute("LISTEN zeile_caps").await?;
    tracing::info!("LISTEN zeile_caps ativo");

    while let Some(payload) = rx.recv().await {
        if let Ok(notebook_id) = Uuid::parse_str(&payload) {
            broadcast_capability_change_local(presence, notebook_id).await;
        }
    }

    conn_task.abort();
    Ok(())
}

pub async fn broadcast_capability_change_for_team(
    pool: &Pool<AsyncPgConnection>,
    presence: &PresenceRegistry,
    team_id: Uuid,
) {
    let conn = &mut match get_conn(pool).await {
        Ok(conn) => conn,
        Err(_) => return,
    };

    let ids: Vec<Uuid> = notebooks::table
        .filter(notebooks::team_id.eq(team_id))
        .select(notebooks::id)
        .load(conn)
        .await
        .unwrap_or_default();

    for id in ids {
        broadcast_capability_change(pool, presence, id).await;
    }
}

#[utoipa::path(get, path = "/permissions/catalog", responses((status = OK, body = crate::sec::catalog::Catalog)))]
pub async fn api_get_permission_catalog()
-> (StatusCode, Json<&'static crate::sec::catalog::Catalog>) {
    (StatusCode::OK, Json(catalog()))
}

#[utoipa::path(get, path = "/team/{id}/capabilities", responses((status = OK, body = CapabilitySnapshot), (status = 401, body = ApiError)))]
pub async fn api_get_team_capabilities(
    Path(team_id): Path<Uuid>,
    OptionalAuthUser(user_id): OptionalAuthUser,
    DbConn(mut conn): DbConn,
) -> Result<(StatusCode, Json<CapabilitySnapshot>), ApiError> {
    let ctx = NotebookCtx {
        notebook_id: Uuid::nil(),
        team_id: Some(team_id),
        owner_user_id: None,
        is_public: false,
    };
    let caps = resolve_capabilities(&mut conn, ctx, user_id).await?;

    Ok((StatusCode::OK, Json(caps.snapshot())))
}

#[utoipa::path(get, path = "/notebook/{id}/capabilities", responses((status = OK, body = CapabilitySnapshot), (status = 401, body = ApiError)))]
pub async fn api_get_notebook_capabilities(
    State(state): State<Arc<AppState>>,
    Path(notebook_id): Path<Uuid>,
    OptionalAuthUser(user_id): OptionalAuthUser,
) -> Result<(StatusCode, Json<CapabilitySnapshot>), ApiError> {
    let caps = capabilities(&state.pool, user_id, notebook_id).await?;

    Ok((StatusCode::OK, Json(caps.snapshot())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> NotebookCtx {
        NotebookCtx {
            notebook_id: Uuid::nil(),
            team_id: Some(Uuid::nil()),
            owner_user_id: None,
            is_public: false,
        }
    }

    fn grant(
        key: &str,
        effect: GrantEffect,
        kind: GrantTargetKind,
        value: Option<&str>,
    ) -> PermissionGrant {
        PermissionGrant {
            id: Uuid::new_v4(),
            subject_kind: GrantSubjectKind::Role,
            subject_id: Some(Uuid::nil()),
            subject_principal: None,
            scope_team_id: Some(Uuid::nil()),
            permission_key: key.to_string(),
            target_kind: kind,
            target_id: match kind {
                GrantTargetKind::Notebook => Some(Uuid::nil()),
                _ => None,
            },
            target_value: value.map(|v| v.to_string()),
            effect,
            created_at: chrono::Utc::now().naive_utc(),
        }
    }

    fn caps(grants: Vec<PermissionGrant>) -> CapabilitySet {
        CapabilitySet {
            all: false,
            grants,
            ctx: ctx(),
        }
    }

    #[test]
    fn default_deny_when_no_grants() {
        let c = caps(vec![]);
        assert!(!c.can("notebook.view", &TargetCtx::default()));
    }

    #[test]
    fn general_grant_implies_granular() {
        let c = caps(vec![grant(
            "notebook.blocks.execute",
            GrantEffect::Allow,
            GrantTargetKind::Team,
            None,
        )]);
        assert!(c.can("notebook.blocks.rust.execute", &TargetCtx::default()));
    }

    #[test]
    fn deny_beats_allow_at_same_level() {
        let c = caps(vec![
            grant(
                "notebook.view",
                GrantEffect::Allow,
                GrantTargetKind::Team,
                None,
            ),
            grant(
                "notebook.view",
                GrantEffect::Deny,
                GrantTargetKind::Team,
                None,
            ),
        ]);
        assert!(!c.can("notebook.view", &TargetCtx::default()));
    }

    #[test]
    fn more_specific_allow_overrides_broader_deny() {
        let c = caps(vec![
            grant(
                "notebook.blocks.view",
                GrantEffect::Deny,
                GrantTargetKind::Team,
                None,
            ),
            grant(
                "notebook.blocks.rust.view",
                GrantEffect::Allow,
                GrantTargetKind::BlockType,
                Some("rust"),
            ),
        ]);
        let target = TargetCtx {
            block_id: None,
            block_type: Some("rust".to_string()),
        };
        assert!(c.can("notebook.blocks.rust.view", &target));
    }

    #[test]
    fn block_type_deny_hides_only_that_type() {
        let c = caps(vec![
            grant(
                "notebook.blocks.view",
                GrantEffect::Allow,
                GrantTargetKind::Team,
                None,
            ),
            grant(
                "notebook.blocks.go.view",
                GrantEffect::Deny,
                GrantTargetKind::BlockType,
                Some("go"),
            ),
        ]);
        let go = TargetCtx {
            block_id: None,
            block_type: Some("go".to_string()),
        };
        let rust = TargetCtx {
            block_id: None,
            block_type: Some("rust".to_string()),
        };
        assert!(!c.can("notebook.blocks.go.view", &go));
        assert!(c.can("notebook.blocks.rust.view", &rust));
    }

    #[test]
    fn public_baseline_allows_view_not_edit() {
        let c = caps(vec![grant(
            "notebook.view",
            GrantEffect::Allow,
            GrantTargetKind::Notebook,
            None,
        )]);
        assert!(c.can("notebook.view", &TargetCtx::default()));
        assert!(!c.can("notebook.edit", &TargetCtx::default()));
    }

    #[test]
    fn owner_can_everything() {
        let mut c = caps(vec![]);
        c.all = true;
        assert!(c.can("notebook.delete", &TargetCtx::default()));
    }

    /// One row of `contracts/permission-decisions.json`, which the TypeScript engine reads too.
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Case {
        name: String,
        all: bool,
        grants: Vec<CaseGrant>,
        key: String,
        target: CaseTarget,
        expected: bool,
    }

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct CaseGrant {
        permission_key: String,
        effect: GrantEffect,
        target_kind: GrantTargetKind,
        target_id: Option<Uuid>,
        target_value: Option<String>,
    }

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct CaseTarget {
        notebook_id: Uuid,
        block_id: Option<Uuid>,
        block_type: Option<String>,
    }

    impl Case {
        fn decide(&self) -> bool {
            let grants = self
                .grants
                .iter()
                .map(|g| PermissionGrant {
                    target_id: g.target_id,
                    ..grant(
                        &g.permission_key,
                        g.effect,
                        g.target_kind,
                        g.target_value.as_deref(),
                    )
                })
                .collect();
            let mut capabilities = caps(grants);
            capabilities.all = self.all;
            capabilities.ctx.notebook_id = self.target.notebook_id;

            capabilities.can(
                &self.key,
                &TargetCtx {
                    block_id: self.target.block_id,
                    block_type: self.target.block_type.clone(),
                },
            )
        }
    }

    #[test]
    fn decision_table_matches_engine() {
        let cases: Vec<Case> =
            serde_json::from_str(include_str!("../../../contracts/permission-decisions.json"))
                .expect("decision table");
        assert!(cases.len() > 30);

        let wrong: Vec<&str> = cases
            .iter()
            .filter(|case| case.decide() != case.expected)
            .map(|case| case.name.as_str())
            .collect();
        assert!(wrong.is_empty(), "wrong decisions: {wrong:#?}");
    }
}
