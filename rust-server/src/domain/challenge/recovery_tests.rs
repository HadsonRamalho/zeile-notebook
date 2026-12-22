use std::sync::Arc;

use serde_json::json;
use tokio::sync::Mutex;
use uuid::Uuid;

use super::{INTERRUPTED, InProgress, renew_and_close};
use crate::domain::challenge::entity::{Submission, SubmissionStatus};
use crate::domain::challenge::judge::tests::{
    execute, finished, state_with_database, stored_submission,
};
use crate::domain::challenge::repository::finalize_submission;
use crate::models::state::AppState;

/// Closing looks at the whole table, so one test could close another's rows.
static TABLE: Mutex<()> = Mutex::const_new(());

struct Pending {
    state: Arc<AppState>,
    challenge: Uuid,
    submission: Uuid,
}

impl Pending {
    async fn new(status: &str, heartbeat: &str, created: &str) -> Option<Self> {
        let state = state_with_database().await?;
        let (challenge, submission) = stored_submission(&state, "io", json!({})).await;
        execute(
            &state,
            format!(
                "UPDATE challenge_submissions SET status = '{status}', \
                 heartbeat_at = {heartbeat}, created_at = {created} WHERE id = '{submission}'"
            ),
        )
        .await;
        Some(Self {
            state,
            challenge,
            submission,
        })
    }

    async fn after_check(self, judging: &InProgress) -> Submission {
        self.check(judging).await;
        finished(&self.state, self.challenge, self.submission).await
    }

    async fn check(&self, judging: &InProgress) {
        let mut conn = self.state.pool.get().await.expect("connection");
        renew_and_close(&mut conn, judging).await.expect("check");
    }
}

#[tokio::test]
async fn submissions_left_by_a_stopped_server_get_a_result() {
    let _table = TABLE.lock().await;

    for (status, heartbeat, created) in [
        ("queued", "now() - interval '3 minutes'", "now()"),
        ("running", "now() - interval '3 minutes'", "now()"),
        ("running", "NULL", "now() - interval '2 hours'"),
    ] {
        let Some(pending) = Pending::new(status, heartbeat, created).await else {
            return;
        };

        let stored = pending.after_check(&InProgress::default()).await;

        assert_eq!(stored.status, SubmissionStatus::Error, "{status}");
        assert_eq!(stored.error_message.as_deref(), Some(INTERRUPTED));
        assert!(stored.judged_at.is_some());
    }
}

#[tokio::test]
async fn submissions_held_by_another_server_are_left_alone() {
    let _table = TABLE.lock().await;

    for (heartbeat, created) in [
        // Waiting for a long time, but its server is alive.
        ("now()", "now() - interval '5 hours'"),
        // From a version that does not renew, during a deploy.
        ("NULL", "now() - interval '5 minutes'"),
    ] {
        let Some(pending) = Pending::new("queued", heartbeat, created).await else {
            return;
        };

        let stored = pending.after_check(&InProgress::default()).await;

        assert_eq!(stored.status, SubmissionStatus::Queued, "{heartbeat}");
    }
}

#[tokio::test]
async fn a_server_never_closes_its_own_submissions() {
    let _table = TABLE.lock().await;
    let Some(pending) = Pending::new(
        "running",
        "now() - interval '1 day'",
        "now() - interval '1 day'",
    )
    .await
    else {
        return;
    };
    let judging = InProgress::default();
    let tracked = judging.track(pending.submission);

    pending.check(&judging).await;
    drop(tracked);
    assert!(judging.ids().is_empty());

    let stored = pending.after_check(&judging).await;
    assert_eq!(
        stored.status,
        SubmissionStatus::Running,
        "the renewed heartbeat must still count"
    );
}

#[tokio::test]
async fn a_late_result_replaces_the_interruption() {
    let _table = TABLE.lock().await;
    let Some(pending) = Pending::new("running", "now() - interval '3 minutes'", "now()").await
    else {
        return;
    };
    pending.check(&InProgress::default()).await;

    let mut conn = pending.state.pool.get().await.expect("connection");
    finalize_submission(
        &mut conn,
        pending.submission,
        SubmissionStatus::Done,
        2,
        2,
        10,
        None,
    )
    .await
    .expect("late result");
    drop(conn);

    let stored = pending.after_check(&InProgress::default()).await;
    assert_eq!(stored.status, SubmissionStatus::Done);
    assert_eq!(stored.error_message, None);
}
