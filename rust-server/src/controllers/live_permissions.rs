use std::sync::Mutex;

use diesel_async::{AsyncPgConnection, pooled_connection::deadpool::Pool};
use uuid::Uuid;

use crate::controllers::permissions::{CapabilitySet, TargetCtx, capabilities_cached};
use crate::models::error::ApiError;

/// What the user behind an open socket may do right now. A socket outlives the grants it
/// was opened with, so every privileged message asks again.
pub struct LivePermissions {
    pool: Pool<AsyncPgConnection>,
    user_id: Option<Uuid>,
    notebook_id: Uuid,
    last_known: Mutex<CapabilitySet>,
}

impl LivePermissions {
    pub async fn open(
        pool: Pool<AsyncPgConnection>,
        user_id: Option<Uuid>,
        notebook_id: Uuid,
    ) -> Result<Self, ApiError> {
        let capabilities = capabilities_cached(&pool, user_id, notebook_id).await?;

        Ok(Self {
            pool,
            user_id,
            notebook_id,
            last_known: Mutex::new(capabilities),
        })
    }

    pub async fn can(&self, key: &str) -> bool {
        match capabilities_cached(&self.pool, self.user_id, self.notebook_id).await {
            Ok(current) => {
                let allowed = current.can(key, &TargetCtx::default());
                *self.last_known.lock().unwrap() = current;
                allowed
            }
            // A database outage must not disconnect everyone who is editing: with the
            // database down nobody can revoke a permission either.
            Err(ApiError::DatabaseConnection(_) | ApiError::Database(_)) => self
                .last_known
                .lock()
                .unwrap()
                .can(key, &TargetCtx::default()),
            Err(_) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controllers::permissions::invalidate_caps_cache;
    use crate::routes::test_support::{Owner, router_and_state};

    #[tokio::test]
    async fn an_unreachable_database_keeps_the_last_known_permissions() {
        let Some(owner) = Owner::create().await else {
            return;
        };
        let pool = owner.state.pool.clone();
        let mut live = LivePermissions::open(pool, Some(owner.user_id), owner.notebook_id)
            .await
            .expect("permissions");
        live.pool = router_and_state().await.1.pool.clone();
        invalidate_caps_cache(owner.notebook_id);

        assert!(live.can("notebook.edit").await);
    }

    #[tokio::test]
    async fn a_deleted_notebook_allows_nothing() {
        let Some(owner) = Owner::create().await else {
            return;
        };
        let pool = owner.state.pool.clone();
        let live = LivePermissions::open(pool, Some(owner.user_id), owner.notebook_id)
            .await
            .expect("permissions");
        owner
            .sql(format!(
                "DELETE FROM notebooks WHERE id = '{}'",
                owner.notebook_id
            ))
            .await;
        invalidate_caps_cache(owner.notebook_id);

        assert!(!live.can("notebook.view").await);
    }
}
