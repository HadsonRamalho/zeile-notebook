//! Quota and queue of the routes that run code, for accounts and for visitors.

use std::net::SocketAddr;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use axum::routing::post;
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use crate::executor::slots::MAX_ADMITTED_PER_USER;
use crate::middleware::rate_limit::{EXECUTION_USER, JUDGE};
use crate::routes::test_support::{Owner, body_as_text};
use crate::test_toolchain;

/// Refused by the source filter, so it needs no compiler.
const REFUSED_CPP: &str = "#include <unistd.h>\nint main() { return 0; }\n";

const SUM_CPP: &str = "#include <iostream>\nint main() { long a, b; std::cin >> a >> b; std::cout << a + b << std::endl; }\n";

fn address(user: Uuid, last: u8) -> SocketAddr {
    let [a, b, ..] = *user.as_bytes();
    SocketAddr::from(([11, a, b, last], 5000))
}

async fn run_refused(owner: &Owner, peer: SocketAddr) -> (StatusCode, Value) {
    let body = json!({ "code": REFUSED_CPP, "notebookId": owner.notebook_id });
    owner
        .request_from(peer, &[], "POST", "/api/run/cpp", body)
        .await
}

fn is_the_usual_refusal(status: StatusCode, body: &Value) -> bool {
    status == StatusCode::TOO_MANY_REQUESTS
        && body["errorCode"] == "RATE_LIMITED"
        && body["retryAfter"].as_u64().is_some_and(|secs| secs > 0)
}

#[tokio::test]
async fn accounts_behind_one_address_do_not_block_each_other() {
    let (Some(first), Some(second)) = (Owner::create().await, Owner::create().await) else {
        return;
    };
    let shared = address(first.user_id, 1);

    for owner in [&first, &second] {
        for i in 0..JUDGE.max {
            let (status, body) = run_refused(owner, shared).await;
            assert_eq!(status, StatusCode::OK, "request {i}: {body}");
            assert_eq!(body["errorCode"], "SECURITY_REJECTED", "{body}");
        }
    }
}

#[tokio::test]
async fn an_account_has_one_quota_for_every_address_and_route() {
    let Some(owner) = Owner::create().await else {
        return;
    };

    for i in 0..EXECUTION_USER.max {
        // Few requests per address, so only the account's quota can be reached.
        let peer = address(owner.user_id, (i / 5) as u8);
        let (status, body) = owner
            .request_from(peer, &[], "POST", "/api/run/go", json!({ "code": "" }))
            .await;
        assert_eq!(status, StatusCode::OK, "request {i}: {body}");
    }

    let challenge = Uuid::new_v4();
    for (last, path) in [
        "/api/run".to_string(),
        "/api/run/go".to_string(),
        "/api/run/cpp".to_string(),
        "/api/run/zig".to_string(),
        format!("/api/challenge/{challenge}/run"),
        format!("/api/challenge/{challenge}/submit"),
    ]
    .iter()
    .enumerate()
    {
        let peer = address(owner.user_id, 200 + last as u8);
        let (status, body) = owner
            .request_from(
                peer,
                &[],
                "POST",
                path,
                json!({ "code": "", "language": "cpp" }),
            )
            .await;
        assert!(
            is_the_usual_refusal(status, &body),
            "{path}: {status} {body}"
        );
    }
}

#[tokio::test]
async fn visitors_and_invalid_tokens_are_counted_by_address() {
    let app = axum::Router::new().route(
        "/run",
        post(|| async { "ran" }).route_layer(crate::execution_limit!("test-visitors")),
    );
    let send = |peer: SocketAddr, token: String| {
        let app = app.clone();
        async move {
            let request = Request::post("/run")
                .header(header::AUTHORIZATION, token)
                .extension(axum::extract::ConnectInfo(peer))
                .body(Body::empty())
                .expect("request");
            app.oneshot(request).await.expect("response")
        }
    };
    let visitor = address(Uuid::new_v4(), 1);

    for i in 0..JUDGE.max {
        let response = send(visitor, format!("Bearer invalid-{i}")).await;
        assert_eq!(response.status(), StatusCode::OK, "request {i}");
    }

    let refused = send(visitor, "Bearer another".to_string()).await;
    assert_eq!(refused.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(refused.headers().contains_key(header::RETRY_AFTER));
    assert!(body_as_text(refused).await.contains("RATE_LIMITED"));

    let neighbour = send(address(Uuid::new_v4(), 2), String::new()).await;
    assert_eq!(neighbour.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_full_queue_only_refuses_its_own_account() {
    let Some(owner) = Owner::create().await else {
        return;
    };
    let peer = address(owner.user_id, 1);
    let created = owner
        .request(
            "POST",
            "/api/challenge/create",
            json!({
                "notebookId": owner.notebook_id, "slug": format!("queue-{}", Uuid::new_v4()),
                "title": "Queue", "statementMd": "", "languages": ["cpp"], "judgeMode": "io",
            }),
        )
        .await
        .1;
    let challenge = created["id"].as_str().expect("challenge id");

    let mut tickets: Vec<_> = (0..MAX_ADMITTED_PER_USER)
        .map(|_| owner.state.executions.admit(owner.user_id).expect("ticket"))
        .collect();

    let (status, body) = run_refused(&owner, peer).await;
    assert!(is_the_usual_refusal(status, &body), "{status} {body}");

    for action in ["run", "submit"] {
        let (status, body) = owner
            .request(
                "POST",
                &format!("/api/challenge/{challenge}/{action}"),
                json!({ "language": "cpp", "code": SUM_CPP }),
            )
            .await;
        assert!(
            is_the_usual_refusal(status, &body),
            "{action}: {status} {body}"
        );
    }
    let (_, submissions) = owner
        .request(
            "GET",
            &format!("/api/challenge/{challenge}/submissions"),
            Value::Null,
        )
        .await;
    assert_eq!(submissions, json!([]), "a refused submission was stored");

    tickets.clear();
    let (status, body) = run_refused(&owner, peer).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn the_log_records_the_address_of_the_connection() {
    let Some(owner) = Owner::create().await else {
        return;
    };
    let peer = address(owner.user_id, 7);
    let body = json!({ "code": REFUSED_CPP, "notebookId": owner.notebook_id });

    owner
        .request_from(
            peer,
            &[("x-forwarded-for", "198.51.100.7")],
            "POST",
            "/api/run/cpp",
            body,
        )
        .await;

    let session = crate::http::execution_session(owner.user_id, owner.notebook_id);
    let record = std::fs::read_dir(format!("logs/{session}"))
        .expect("session log")
        .flatten()
        .map(|entry| std::fs::read_to_string(entry.path()).expect("record"))
        .collect::<String>();

    assert!(record.contains(&format!("IP: {}\n", peer.ip())), "{record}");
    assert!(!record.contains("198.51.100.7"), "{record}");
}

#[tokio::test]
async fn samples_past_the_total_time_are_reported_without_running() {
    if !test_toolchain::ready(test_toolchain::CPP) {
        return;
    }
    let Some(owner) =
        Owner::create_with(|state| state.evaluation_limit = std::time::Duration::ZERO).await
    else {
        return;
    };
    let post = async |path: String, body: Value| {
        let (status, body) = owner.request("POST", &path, body).await;
        assert!(status.is_success(), "{path}: {status} {body}");
        body
    };

    let created = post(
        "/api/challenge/create".to_string(),
        json!({
            "notebookId": owner.notebook_id, "slug": format!("samples-{}", Uuid::new_v4()),
            "title": "Samples", "statementMd": "", "languages": ["cpp"], "judgeMode": "io",
        }),
    )
    .await;
    let challenge = created["id"].as_str().expect("challenge id").to_string();
    post(
        format!("/api/challenge/{challenge}/test-cases"),
        json!({ "input": "2 3\n", "expected": "5\n", "isHidden": false }),
    )
    .await;

    let body = post(
        format!("/api/challenge/{challenge}/run"),
        json!({ "language": "cpp", "code": SUM_CPP }),
    )
    .await;

    assert_eq!(body["compileError"], Value::Null, "{body}");
    assert_eq!(body["results"][0]["verdict"], "TLE", "{body}");
    let message = body["results"][0]["stderr"].as_str().unwrap_or_default();
    assert!(message.contains("tempo total permitido"), "{body}");
}
