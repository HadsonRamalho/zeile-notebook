//! Gives a result to submissions whose server stopped before judging them.
//!
//! Several servers may share the database, so a pending submission alone does
//! not mean it was abandoned. Each server renews `heartbeat_at` on the ones it
//! holds, queued or running, and only those nobody renews are closed. A result
//! that still arrives later replaces the error.

use std::sync::Arc;
use std::time::Duration;

use dashmap::DashSet;
use diesel_async::AsyncPgConnection;
use tracing::{error, info};
use uuid::Uuid;

use crate::models::error::ApiError;
use crate::models::state::AppState;

use super::repository;

const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);

pub const INTERRUPTED: &str =
    "A avaliação foi interrompida por uma reinicialização do servidor. Envie a solução novamente.";

/// Submissions this server is responsible for.
#[derive(Default, Clone)]
pub struct InProgress(Arc<DashSet<Uuid>>);

pub struct Tracked {
    submission: Uuid,
    all: InProgress,
}

impl InProgress {
    pub fn track(&self, submission: Uuid) -> Tracked {
        self.0.insert(submission);
        Tracked {
            submission,
            all: self.clone(),
        }
    }

    fn ids(&self) -> Vec<Uuid> {
        self.0.iter().map(|id| *id).collect()
    }
}

impl Drop for Tracked {
    fn drop(&mut self) {
        self.all.0.remove(&self.submission);
    }
}

/// Renews this server's submissions before closing abandoned ones, so it never
/// closes its own.
async fn renew_and_close(
    conn: &mut AsyncPgConnection,
    judging: &InProgress,
) -> Result<usize, ApiError> {
    repository::renew_heartbeats(conn, &judging.ids()).await?;
    repository::close_abandoned_submissions(conn, INTERRUPTED).await
}

pub async fn keep_submissions_alive(state: Arc<AppState>) {
    loop {
        match state.pool.get().await {
            Ok(mut conn) => match renew_and_close(&mut conn, &state.judging).await {
                Ok(0) => {}
                Ok(closed) => info!("judge: {closed} abandoned submission(s) closed"),
                Err(e) => error!("judge: failed to look for abandoned submissions: {e}"),
            },
            Err(e) => error!("judge: no connection to look for abandoned submissions: {e}"),
        }

        tokio::time::sleep(HEARTBEAT_INTERVAL).await;
    }
}

#[cfg(test)]
#[path = "recovery_tests.rs"]
mod tests;
