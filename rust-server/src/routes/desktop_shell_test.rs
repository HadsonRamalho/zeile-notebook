//! Compiles the desktop shell's client side and runs it against the real router, without the
//! webview system libraries that `src-tauri` needs.

#[path = "../../../src-tauri/src/local_peer.rs"]
mod local_peer;
#[path = "../../../src-tauri/src/notice.rs"]
mod notice;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;

use self::local_peer::{Peer, Startup, Stop, await_peer, stop_backend};
use crate::controllers::shell_identity::{NONCE_HEADER, PROOF_HEADER};
use crate::models::state::AppState;
use crate::routes::shutdown_test::{ENV_LOCK, SessionToken, TOKEN};
use crate::routes::test_support::{post_from, router_and_state};

const TIMEOUT: Duration = Duration::from_secs(20);

fn contract(pointer: &str) -> String {
    let contract: serde_json::Value =
        serde_json::from_str(include_str!("../../../contracts/shell-identity.json")).unwrap();
    contract.pointer(pointer).unwrap().as_str().unwrap().into()
}

async fn serve() -> (u16, Arc<AppState>) {
    let (router, state) = router_and_state().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();

    tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });

    (port, state)
}

async fn identity(process_token: Option<&str>, peer: &str, nonce: &str) -> (StatusCode, String) {
    let _guard = ENV_LOCK.lock().await;
    let _token = SessionToken::set(process_token);
    let peer: SocketAddr = peer.parse().unwrap();

    let request = Request::builder()
        .uri("/internal/identity")
        .header(NONCE_HEADER, nonce)
        .extension(axum::extract::ConnectInfo(peer))
        .body(Body::empty())
        .unwrap();
    let response = router_and_state().await.0.oneshot(request).await.unwrap();
    let proof = response
        .headers()
        .get(PROOF_HEADER)
        .map(|value| value.to_str().unwrap().to_string())
        .unwrap_or_default();

    (response.status(), proof)
}

#[tokio::test]
async fn the_shell_confirms_and_stops_the_backend_it_started() {
    let _guard = ENV_LOCK.lock().await;
    let _token = SessionToken::set(Some(TOKEN));
    let (port, state) = serve().await;

    let (startup, stop) = tokio::task::spawn_blocking(move || {
        let peer = Peer::backend(port, TOKEN);
        let startup = await_peer(&peer, TIMEOUT, || true);
        let stop = stop_backend(&peer, TIMEOUT, || state.shutdown.is_triggered());
        (startup, stop)
    })
    .await
    .unwrap();

    assert_eq!(startup, Startup::Confirmed);
    assert_eq!(stop, Stop::Exited);
}

#[tokio::test]
async fn the_shell_refuses_a_backend_started_by_someone_else() {
    let _guard = ENV_LOCK.lock().await;
    let _token = SessionToken::set(Some("a-token-from-another-session"));
    let (port, state) = serve().await;

    let (startup, stop) = tokio::task::spawn_blocking(move || {
        let peer = Peer::backend(port, TOKEN);
        (
            await_peer(&peer, TIMEOUT, || true),
            stop_backend(&peer, TIMEOUT, || false),
        )
    })
    .await
    .unwrap();

    assert_eq!(startup, Startup::Unverified);
    assert_eq!(stop, Stop::Unverified);
    assert!(!state.shutdown.is_triggered());
}

#[tokio::test]
async fn identity_answers_loopback_with_the_contract_proof() {
    let (status, proof) = identity(Some(TOKEN), "127.0.0.1:52000", &contract("/nonce")).await;

    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(proof, contract("/proofs/backend"));
}

#[tokio::test]
async fn identity_does_not_exist_without_a_process_token() {
    let (status, proof) = identity(None, "127.0.0.1:52000", &contract("/nonce")).await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(proof.is_empty());
}

#[tokio::test]
async fn identity_does_not_exist_outside_loopback() {
    let (status, proof) = identity(Some(TOKEN), "192.168.0.10:52000", &contract("/nonce")).await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(proof.is_empty());
}

#[tokio::test]
async fn identity_refuses_a_malformed_nonce() {
    for nonce in ["", "abc", &"z".repeat(64), &"a".repeat(65)] {
        let (status, proof) = identity(Some(TOKEN), "127.0.0.1:52000", nonce).await;

        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(proof.is_empty());
    }
}

#[tokio::test]
async fn an_identity_proof_does_not_authorize_shutdown() {
    let _guard = ENV_LOCK.lock().await;
    let _token = SessionToken::set(Some(TOKEN));
    let nonce = contract("/nonce");

    for (role, expected) in [
        ("backend", StatusCode::FORBIDDEN),
        ("shutdown", StatusCode::ACCEPTED),
    ] {
        let (router, state) = router_and_state().await;
        let proof = contract(&format!("/proofs/{role}"));
        let headers = [(NONCE_HEADER, nonce.as_str()), (PROOF_HEADER, &proof)];

        let response = router
            .oneshot(post_from("/internal/shutdown", "127.0.0.1:52000", &headers))
            .await
            .unwrap();

        assert_eq!(response.status(), expected, "{role}");
        assert_eq!(
            state.shutdown.is_triggered(),
            expected == StatusCode::ACCEPTED
        );
    }
}
