use super::generate_property_inputs;
use crate::domain::challenge::dto::{CreateChallengeRequest, UpdateChallengeRequest};
use crate::domain::challenge::entity::{Submission, SubmissionStatus};
use crate::models::state::AppState;
use diesel_async::pooled_connection::AsyncDieselConnectionManager;
use diesel_async::pooled_connection::deadpool::Pool;
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use uuid::Uuid;
use validator::Validate;

fn digest(inputs: &[String]) -> String {
    hex::encode(Sha256::digest(inputs.join("\0").as_bytes()))
}

#[test]
fn existing_specs_keep_generating_the_same_inputs() {
    for (spec, expected) in [
        (
            json!({"num_cases": 3, "seed": 12345, "lines": [{"count": 1, "min": -1000, "max": 1000}]}),
            vec!["802\n", "688\n", "574\n"],
        ),
        (
            json!({"num_cases": 2, "seed": 7, "lines": [
                {"count": 1, "min": 5, "max": 5}, {"count": 4}, {"count": 0},
                {"count": 2, "min": 10, "max": 3},
            ]}),
            vec!["5\n74 24 59 37\n\n10 10\n", "5\n48 93 11 5\n\n10 10\n"],
        ),
        (
            json!({"num_cases": 2, "seed": 3, "lines": [{"count": 2, "min": -4000000000000000000i64, "max": -1}]}),
            vec![
                "-1911640361280209194 -2008039896970070291\n",
                "-1871079024748645901 -3629543409274661370\n",
            ],
        ),
        (json!({"num_cases": 1}), vec![""]),
    ] {
        assert_eq!(generate_property_inputs(&spec), expected, "{spec}");
    }

    let example = generate_property_inputs(
        &json!({"num_cases": 20, "seed": 12345, "lines": [{"count": 1, "min": -1000, "max": 1000}]}),
    );
    assert_eq!(example.len(), 20);
    assert_eq!(
        digest(&example),
        "bf33d2334e1bc5dde11ad4708f11d24b80d69c582b65259437e480b2caf32926"
    );

    let lowered_to_200_cases = generate_property_inputs(&json!({
        "num_cases": 500, "seed": 99, "lines": [
            {"count": 1, "min": 1, "max": 50},
            {"count": 50, "min": -1000000000, "max": 1000000000},
        ],
    }));
    assert_eq!(lowered_to_200_cases.len(), 200);
    assert_eq!(
        digest(&lowered_to_200_cases),
        "05fc57b734cb92eda96f2875f7ba2a7c74515e5a7b98edb848b809dde2988c8c"
    );
}

#[test]
fn the_widest_ranges_are_supported() {
    for (min, max, expected) in [
        (
            i64::MIN,
            i64::MAX,
            [
                "-1416540772119019396 173536691264035611\n",
                "2624020564412543897 2552033178959444532\n",
            ],
        ),
        (
            i64::MIN,
            0,
            [
                "-1416540772119019396 -9049835345590740198\n",
                "-6599351472442231912 -6671338857895331277\n",
            ],
        ),
    ] {
        let spec = json!({"num_cases": 2, "lines": [{"count": 2, "min": min, "max": max}]});
        assert_eq!(generate_property_inputs(&spec), expected);
    }
}

fn create_payload(spec: Value) -> CreateChallengeRequest {
    serde_json::from_value(json!({
        "notebookId": Uuid::new_v4(), "slug": "sum", "title": "Sum",
        "statementMd": "", "languages": ["cpp"], "judgeMode": "property",
        "propertySpec": spec,
    }))
    .expect("create payload")
}

fn update_payload(spec: Value) -> UpdateChallengeRequest {
    serde_json::from_value(json!({ "propertySpec": spec })).expect("update payload")
}

#[test]
fn saving_refuses_specs_above_the_limits_with_a_clear_message() {
    let many_lines: Vec<Value> = (0..1_001).map(|_| json!({"count": 1})).collect();

    for (spec, expected) in [
        (json!({"lines": [{"count": 100_001}]}), "números por linha"),
        (json!({"lines": [{"count": u64::MAX}]}), "números por linha"),
        (json!({"lines": many_lines}), "linhas por caso"),
        (
            json!({"num_cases": 200, "lines": [{"count": 50_000, "min": 0, "max": 1000}]}),
            "somando todos os casos",
        ),
    ] {
        let created = create_payload(spec.clone()).validate();
        let updated = update_payload(spec).validate();
        for result in [created, updated] {
            let message = result.expect_err("must be refused").to_string();
            assert!(message.contains(expected), "{message}");
        }
    }
}

#[test]
fn saving_accepts_specs_within_the_limits() {
    let most_lines: Vec<Value> = (0..1_000).map(|_| json!({"count": 1})).collect();

    for spec in [
        json!({"num_cases": 20, "seed": 12345, "lines": [{"count": 1, "min": -1000, "max": 1000}]}),
        json!({"num_cases": 20, "lines": [{"count": 100_000, "min": 0, "max": 100_000}]}),
        json!({"num_cases": 200, "lines": most_lines}),
        json!({"lines": [{"count": 10, "min": i64::MIN, "max": i64::MAX}]}),
        json!({}),
        Value::Null,
    ] {
        assert!(create_payload(spec.clone()).validate().is_ok(), "{spec}");
        assert!(update_payload(spec).validate().is_ok());
    }
}

async fn judge_submission(state: Arc<AppState>, submission: Uuid) {
    let ticket = state.executions.admit(Uuid::new_v4()).expect("ticket");
    super::judge_submission(state, submission, ticket).await;
}

pub(in crate::domain::challenge) async fn state_with_database() -> Option<Arc<AppState>> {
    let url = crate::test_toolchain::database_url()?;
    crate::db_migrations::ensure_test_database_migrated(&url);
    let pool = Pool::builder(AsyncDieselConnectionManager::<AsyncPgConnection>::new(url))
        .max_size(2)
        .build()
        .expect("test pool");
    Some(crate::bootstrap::build_state(pool).expect("test state"))
}

pub(in crate::domain::challenge) async fn execute(state: &AppState, sql: String) {
    let mut conn = state.pool.get().await.expect("test connection");
    diesel::sql_query(sql)
        .execute(&mut conn)
        .await
        .expect("test statement");
}

/// Writes straight to the database, as a challenge saved before the limits.
pub(in crate::domain::challenge) async fn stored_submission(
    state: &AppState,
    judge_mode: &str,
    spec: Value,
) -> (Uuid, Uuid) {
    let challenge = Uuid::new_v4();
    let submission = Uuid::new_v4();
    execute(
        state,
        format!(
            "INSERT INTO challenges (id, slug, title, statement_md, judge_mode, property_spec) \
             VALUES ('{challenge}', '{challenge}', 'Test', '', '{judge_mode}', '{spec}')"
        ),
    )
    .await;
    execute(
        state,
        format!(
            "INSERT INTO challenge_submissions (id, challenge_id, language, code) \
             VALUES ('{submission}', '{challenge}', 'cpp', 'int main() {{ return 0; }}')"
        ),
    )
    .await;
    (challenge, submission)
}

pub(in crate::domain::challenge) async fn finished(
    state: &AppState,
    challenge: Uuid,
    submission: Uuid,
) -> Submission {
    let mut conn = state.pool.get().await.expect("test connection");
    let stored = super::repository::get_submission(&mut conn, submission)
        .await
        .expect("submission");
    drop(conn);
    execute(
        state,
        format!("DELETE FROM challenges WHERE id = '{challenge}'"),
    )
    .await;
    stored
}

#[tokio::test]
async fn judging_a_stored_spec_above_the_limits_ends_with_a_clear_error() {
    let Some(state) = state_with_database().await else {
        return;
    };
    let spec = json!({"num_cases": 1, "lines": [{"count": 100_001}]});
    let (challenge, submission) = stored_submission(&state, "property", spec).await;

    judge_submission(state.clone(), submission).await;

    let stored = finished(&state, challenge, submission).await;
    assert_eq!(stored.status, SubmissionStatus::Error);
    let message = stored.error_message.expect("message");
    assert!(message.contains("números por linha"), "{message}");
}

#[tokio::test]
async fn judging_too_many_stored_cases_ends_with_a_clear_error() {
    let Some(state) = state_with_database().await else {
        return;
    };
    let (challenge, submission) = stored_submission(&state, "io", json!({})).await;
    execute(
        &state,
        format!(
            "INSERT INTO challenge_test_cases (id, challenge_id, input, expected) \
             SELECT gen_random_uuid(), '{challenge}', '1', '1' FROM generate_series(1, 501)"
        ),
    )
    .await;

    judge_submission(state.clone(), submission).await;

    let stored = finished(&state, challenge, submission).await;
    assert_eq!(stored.status, SubmissionStatus::Error);
    let message = stored.error_message.expect("message");
    assert!(message.contains("500 casos de teste"), "{message}");
}

#[tokio::test]
async fn judging_the_widest_range_never_leaves_the_submission_pending() {
    let Some(state) = state_with_database().await else {
        return;
    };
    let spec = json!({"num_cases": 1, "lines": [{"min": i64::MIN, "max": i64::MAX}]});
    let (challenge, submission) = stored_submission(&state, "property", spec).await;

    tokio::spawn(judge_submission(state.clone(), submission))
        .await
        .ok();

    let stored = finished(&state, challenge, submission).await;
    assert!(
        !matches!(
            stored.status,
            SubmissionStatus::Queued | SubmissionStatus::Running
        ),
        "{:?}",
        stored.status
    );
}

#[tokio::test]
async fn the_api_refuses_a_case_above_the_limit() {
    let Some(owner) = crate::routes::test_support::Owner::create().await else {
        return;
    };
    let state = state_with_database().await.expect("test database");
    let (challenge, submission) = stored_submission(&state, "io", json!({})).await;
    execute(
        &state,
        format!(
            "UPDATE challenges SET notebook_id = '{}' WHERE id = '{challenge}'",
            owner.notebook_id
        ),
    )
    .await;
    execute(
        &state,
        format!(
            "INSERT INTO challenge_test_cases (id, challenge_id, input) \
             SELECT gen_random_uuid(), '{challenge}', '1' FROM generate_series(1, 499)"
        ),
    )
    .await;

    let path = format!("/api/challenge/{challenge}/test-cases");
    let case = json!({"input": "2 3", "expected": "5"});
    let (accepted, body) = owner.request("POST", &path, case.clone()).await;
    assert_eq!(accepted, hyper::StatusCode::CREATED, "{body}");
    let (refused, body) = owner.request("POST", &path, case).await;
    finished(&state, challenge, submission).await;

    assert_eq!(refused, hyper::StatusCode::BAD_REQUEST, "{body}");
    assert!(body.to_string().contains("500 casos de teste"), "{body}");
}

#[tokio::test]
async fn an_evaluation_past_the_total_time_ends_with_a_clear_error() {
    if !crate::test_toolchain::ready(crate::test_toolchain::CPP) {
        return;
    }
    let Some(mut state) = state_with_database().await else {
        return;
    };
    // Each case alone may take 30 s, so only the total can end this evaluation.
    Arc::get_mut(&mut state)
        .expect("state is not shared yet")
        .evaluation_limit = std::time::Duration::from_secs(6);

    let (challenge, submission) = stored_submission(&state, "io", json!({})).await;
    for statement in [
        format!("UPDATE challenges SET time_limit_ms = 30000 WHERE id = '{challenge}'"),
        format!(
            "UPDATE challenge_submissions SET code = \
             'int main() {{ volatile int i = 0; while (true) {{ i = i + 1; }} }}' \
             WHERE id = '{submission}'"
        ),
        format!(
            "INSERT INTO challenge_test_cases (id, challenge_id, input, expected) \
             SELECT gen_random_uuid(), '{challenge}', '1', '1' FROM generate_series(1, 2)"
        ),
    ] {
        execute(&state, statement).await;
    }

    judge_submission(state.clone(), submission).await;

    let stored = finished(&state, challenge, submission).await;
    assert_eq!(stored.status, SubmissionStatus::Error);
    let message = stored.error_message.expect("message");
    assert!(message.contains("tempo total permitido"), "{message}");
}

mod result_storage {
    use super::super::{Judgement, settle, truncate};
    use super::*;
    use crate::domain::challenge::entity::NewTestCase;
    use crate::domain::challenge::repository::{
        create_test_case_within_limits, list_test_cases, stored_cases_size,
    };
    use crate::domain::challenge::service::check_stored_cases;

    #[tokio::test]
    async fn an_interrupted_evaluation_still_stores_a_result() {
        let Some(state) = state_with_database().await else {
            return;
        };
        let (challenge, submission) = stored_submission(&state, "io", json!({})).await;

        settle(&state, submission, async {
            if submission != Uuid::nil() {
                panic!("expected by the test");
            }
            Judgement::error("unreachable")
        })
        .await;

        let stored = finished(&state, challenge, submission).await;
        assert_eq!(stored.status, SubmissionStatus::Error);
        assert_eq!(
            stored.error_message.as_deref(),
            Some("Falha interna ao avaliar a submissão")
        );
        assert!(stored.judged_at.is_some());
    }

    #[tokio::test]
    async fn adding_a_case_stops_at_the_limit_and_keeps_the_stored_ones() {
        let Some(state) = state_with_database().await else {
            return;
        };
        let (challenge, submission) = stored_submission(&state, "io", json!({})).await;
        execute(
            &state,
            format!(
                "INSERT INTO challenge_test_cases (id, challenge_id, input, expected) \
                 SELECT gen_random_uuid(), '{challenge}', 'é', NULL FROM generate_series(1, 499)"
            ),
        )
        .await;
        let new_case = || NewTestCase {
            id: Uuid::new_v4(),
            challenge_id: challenge,
            input: "2 3".to_string(),
            expected: Some("5".to_string()),
            is_hidden: true,
            weight: 1,
            ord: 0,
        };

        let mut conn = state.pool.get().await.expect("test connection");
        let last = create_test_case_within_limits(&mut conn, &new_case()).await;
        assert_eq!(last.expect("the last case fits").input, "2 3");
        assert_eq!(
            stored_cases_size(&mut conn, challenge).await.expect("size"),
            (500, 499 * 2 + 4)
        );

        let error = create_test_case_within_limits(&mut conn, &new_case())
            .await
            .expect_err("one case too many");
        assert!(error.to_string().contains("500 casos de teste"), "{error}");
        assert_eq!(
            list_test_cases(&mut conn, challenge)
                .await
                .expect("cases")
                .len(),
            500
        );
        drop(conn);
        finished(&state, challenge, submission).await;
    }

    #[test]
    fn stored_cases_are_limited_by_count_and_total_size() {
        let limit = 16 * 1024 * 1024;
        assert!(check_stored_cases(500, limit).is_ok());
        assert!(check_stored_cases(501, 0).is_err());
        assert!(check_stored_cases(1, limit + 1).is_err());
    }

    #[test]
    fn stored_messages_never_carry_nul() {
        assert_eq!(truncate("a\0b", 10).as_deref(), Some("a\u{FFFD}b"));
    }
}
