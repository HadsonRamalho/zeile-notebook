use std::net::SocketAddr;

use axum::extract::{ConnectInfo, Request};
use axum::http::HeaderMap;
use axum::response::IntoResponse;
use hmac::{Hmac, KeyInit, Mac};
use hyper::StatusCode;
use sha2::Sha256;

use crate::controllers::shutdown::{expected_token, is_direct_loopback};

pub const NONCE_HEADER: &str = "x-zeile-shell-nonce";
pub const PROOF_HEADER: &str = "x-zeile-shell-proof";

const NONCE_LEN: usize = 64;

/// The role is part of the signed message, so this endpoint cannot be used to obtain a proof
/// that `/internal/shutdown` would accept.
#[derive(Clone, Copy)]
pub enum Role {
    Backend,
    Shutdown,
}

impl Role {
    fn as_str(self) -> &'static str {
        match self {
            Role::Backend => "backend",
            Role::Shutdown => "shutdown",
        }
    }
}

fn mac(secret: &str, role: Role, nonce: &str) -> Hmac<Sha256> {
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC accepts keys of any length");
    mac.update(format!("zeile-shell/v1/{}/{nonce}", role.as_str()).as_bytes());
    mac
}

fn nonce_from(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(NONCE_HEADER)?
        .to_str()
        .ok()
        .filter(|nonce| nonce.len() == NONCE_LEN && nonce.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub fn carries_valid_proof(secret: &str, role: Role, headers: &HeaderMap) -> bool {
    let (Some(nonce), Some(proof)) = (nonce_from(headers), headers.get(PROOF_HEADER)) else {
        return false;
    };

    hex::decode(proof.as_bytes())
        .is_ok_and(|proof| mac(secret, role, nonce).verify_slice(&proof).is_ok())
}

/// Lets the desktop shell confirm that it is talking to the backend it started.
pub async fn identity(request: Request) -> impl IntoResponse {
    let Some(secret) = expected_token() else {
        return StatusCode::NOT_FOUND.into_response();
    };

    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|info| info.0);

    if !is_direct_loopback(peer.as_ref(), request.headers()) {
        return StatusCode::NOT_FOUND.into_response();
    }

    let Some(nonce) = nonce_from(request.headers()) else {
        return StatusCode::BAD_REQUEST.into_response();
    };

    let proof = hex::encode(mac(&secret, Role::Backend, nonce).finalize().into_bytes());

    (StatusCode::NO_CONTENT, [(PROOF_HEADER, proof)]).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_proof_matches_the_shared_contract() {
        let contract: serde_json::Value =
            serde_json::from_str(include_str!("../../../contracts/shell-identity.json")).unwrap();
        let text = |value: &serde_json::Value| value.as_str().unwrap().to_string();

        for (role, key) in [(Role::Backend, "backend"), (Role::Shutdown, "shutdown")] {
            let proof = mac(&text(&contract["secret"]), role, &text(&contract["nonce"]))
                .finalize()
                .into_bytes();
            assert_eq!(hex::encode(proof), text(&contract["proofs"][key]));
        }
    }
}
