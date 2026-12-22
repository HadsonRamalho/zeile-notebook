use crate::controllers::one_time::OneTimeStore;
use crate::controllers::sync::{PresenceRegistry, SyncRegistry};
use crate::domain::challenge::recovery::InProgress;
use crate::executor::slots::ExecutionSlots;
use axum::extract::FromRef;
use diesel_async::{AsyncPgConnection, pooled_connection::deadpool::Pool};
use std::sync::Arc;
use std::time::Duration;
use web_push::{HyperWebPushClient, PartialVapidSignatureBuilder};

#[derive(Clone)]
pub struct PushState {
    pub client: HyperWebPushClient,
    pub vapid_builder: PartialVapidSignatureBuilder,
    pub subject: String,
}

pub struct AppState {
    pub pool: Pool<AsyncPgConnection>,
    pub sync_registry: SyncRegistry,
    pub presence_registry: PresenceRegistry,
    pub push: Option<PushState>,
    pub executions: ExecutionSlots,
    /// Ceiling for judging one submission, compilation included.
    pub evaluation_limit: Duration,
    pub judging: InProgress,
    pub shutdown: crate::shutdown::Shutdown,
    pub sessions: Arc<crate::controllers::session::SessionCache>,
    pub ws_tickets: OneTimeStore<crate::controllers::websocket::WsTicket>,
    pub oauth_logins: OneTimeStore<crate::domain::user::oauth::PendingLogin>,
    pub oauth_links: OneTimeStore<crate::domain::user::oauth::PendingLink>,
}

impl FromRef<AppState> for Pool<AsyncPgConnection> {
    fn from_ref(state: &AppState) -> Self {
        state.pool.clone()
    }
}
