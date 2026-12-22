//! Proves that whoever answers a loopback port is the process this shell started.
//!
//! The shell sends a random nonce and the peer answers with
//! `HMAC-SHA256(secret, "zeile-shell/v1/<role>/<nonce>")` (RFC 2104). The secret only travels
//! through the child's environment, never through the socket. The role is part of the message
//! so that a proof obtained for one purpose is useless for another.
//!
//! This file must stay free of Tauri: `rust-server` compiles it into its test suite to exercise
//! it against the real router without the webview system libraries.

use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

pub const FRONTEND_PORT: u16 = 3000;
pub const BACKEND_PORT: u16 = 3099;

const NONCE_HEADER: &str = "x-zeile-shell-nonce";
const PROOF_HEADER: &str = "x-zeile-shell-proof";
const SHUTDOWN_PATH: &str = "/internal/shutdown";
const SHUTDOWN_ROLE: &str = "shutdown";

const CONNECT_TIMEOUT: Duration = Duration::from_millis(500);
const REPLY_TIMEOUT: Duration = Duration::from_secs(2);
const POLL_STEP: Duration = Duration::from_millis(100);
const MAX_HEAD_BYTES: usize = 16 * 1024;

pub struct Peer {
    port: u16,
    path: &'static str,
    role: &'static str,
    secret: String,
}

impl Peer {
    pub fn backend(port: u16, secret: &str) -> Self {
        Self {
            port,
            path: "/internal/identity",
            role: "backend",
            secret: secret.to_string(),
        }
    }

    pub fn frontend(port: u16, secret: &str) -> Self {
        Self {
            port,
            path: "/api/internal/identity",
            role: "frontend",
            secret: secret.to_string(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Startup {
    /// The peer proved it holds the secret.
    Confirmed,
    /// Something holds the port and could not prove it is ours.
    Unverified,
    /// Nobody is listening on the port.
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    Exited,
    Unverified,
    Refused(u16),
    TimedOut,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    PortInUse(u16),
    FrontendUnavailable,
}

/// An unavailable backend does not block the window: cloud accounts work without it. A port
/// held by something else does, because the page would talk to it.
pub fn blocking_notice(backend: Startup, frontend: Startup) -> Option<Notice> {
    match (backend, frontend) {
        (Startup::Unverified, _) => Some(Notice::PortInUse(BACKEND_PORT)),
        (_, Startup::Unverified) => Some(Notice::PortInUse(FRONTEND_PORT)),
        (_, Startup::Unavailable) => Some(Notice::FrontendUnavailable),
        (_, Startup::Confirmed) => None,
    }
}

pub fn await_peer(peer: &Peer, timeout: Duration, mut running: impl FnMut() -> bool) -> Startup {
    let deadline = Instant::now() + timeout;

    loop {
        let alive = running();
        let give_up = !alive || Instant::now() >= deadline;

        match challenge(peer) {
            Challenge::Confirmed => return Startup::Confirmed,
            Challenge::Failed => return Startup::Unverified,
            Challenge::Silent if give_up => return Startup::Unverified,
            Challenge::Closed if give_up => return Startup::Unavailable,
            Challenge::Silent | Challenge::Closed => std::thread::sleep(POLL_STEP),
        }
    }
}

pub fn stop_backend(peer: &Peer, budget: Duration, mut exited: impl FnMut() -> bool) -> Stop {
    let deadline = Instant::now() + budget;
    let mut accepted = false;

    loop {
        if exited() {
            return Stop::Exited;
        }
        if Instant::now() >= deadline {
            return Stop::TimedOut;
        }

        if !accepted {
            match challenge(peer) {
                Challenge::Confirmed => match request_shutdown(peer) {
                    Some(status) if (200..300).contains(&status) => accepted = true,
                    Some(status) => return Stop::Refused(status),
                    None => {}
                },
                Challenge::Failed => return Stop::Unverified,
                Challenge::Silent | Challenge::Closed => {}
            }
        }

        std::thread::sleep(POLL_STEP);
    }
}

enum Challenge {
    Confirmed,
    Failed,
    Silent,
    Closed,
}

fn challenge(peer: &Peer) -> Challenge {
    let nonce = fresh_nonce();
    let request = format!(
        "GET {} HTTP/1.1\r\n\
         Host: 127.0.0.1:{}\r\n\
         {NONCE_HEADER}: {nonce}\r\n\
         Connection: close\r\n\r\n",
        peer.path, peer.port
    );

    match exchange(peer.port, &request) {
        Reply::Head(head) => {
            let proven = status_of(&head).is_some_and(|status| (200..300).contains(&status))
                && header(&head, PROOF_HEADER)
                    .is_some_and(|proof| proves(&peer.secret, peer.role, &nonce, proof));

            if proven {
                Challenge::Confirmed
            } else {
                Challenge::Failed
            }
        }
        Reply::NotHttp => Challenge::Failed,
        Reply::Silent => Challenge::Silent,
        Reply::Closed => Challenge::Closed,
    }
}

fn request_shutdown(peer: &Peer) -> Option<u16> {
    let nonce = fresh_nonce();
    let proof = hex::encode(
        mac(&peer.secret, SHUTDOWN_ROLE, &nonce)
            .finalize()
            .into_bytes(),
    );
    let request = format!(
        "POST {SHUTDOWN_PATH} HTTP/1.1\r\n\
         Host: 127.0.0.1:{}\r\n\
         {NONCE_HEADER}: {nonce}\r\n\
         {PROOF_HEADER}: {proof}\r\n\
         Content-Length: 0\r\n\
         Connection: close\r\n\r\n",
        peer.port
    );

    match exchange(peer.port, &request) {
        Reply::Head(head) => status_of(&head),
        Reply::NotHttp | Reply::Silent | Reply::Closed => None,
    }
}

fn fresh_nonce() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

fn mac(secret: &str, role: &str, nonce: &str) -> Hmac<Sha256> {
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC accepts keys of any length");
    mac.update(format!("zeile-shell/v1/{role}/{nonce}").as_bytes());
    mac
}

fn proves(secret: &str, role: &str, nonce: &str, proof: &str) -> bool {
    hex::decode(proof).is_ok_and(|proof| mac(secret, role, nonce).verify_slice(&proof).is_ok())
}

enum Reply {
    Head(String),
    NotHttp,
    Silent,
    Closed,
}

/// Reads only the response head, under one deadline for the whole reply, so a peer that drips
/// bytes cannot hold the shell.
fn exchange(port: u16, request: &str) -> Reply {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = match TcpStream::connect_timeout(&address, CONNECT_TIMEOUT) {
        Ok(stream) => stream,
        // On Unix a full accept queue times out instead of refusing, so someone does hold the
        // port. Windows also times out on a free port, because it retries the refused connection.
        Err(error) if cfg!(unix) && error.kind() == ErrorKind::TimedOut => return Reply::Silent,
        Err(_) => return Reply::Closed,
    };

    let deadline = Instant::now() + REPLY_TIMEOUT;
    if stream.set_write_timeout(Some(REPLY_TIMEOUT)).is_err()
        || stream.write_all(request.as_bytes()).is_err()
    {
        return Reply::Silent;
    }

    let mut head = Vec::new();
    let mut chunk = [0u8; 1024];

    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() || stream.set_read_timeout(Some(remaining)).is_err() {
            return Reply::Silent;
        }

        match stream.read(&mut chunk) {
            Ok(0) if head.is_empty() => return Reply::Silent,
            Ok(0) => return Reply::NotHttp,
            Ok(read) => head.extend_from_slice(&chunk[..read]),
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return Reply::Silent,
        }

        if let Some(end) = head.windows(4).position(|window| window == b"\r\n\r\n") {
            return match std::str::from_utf8(&head[..end]) {
                Ok(text) if text.starts_with("HTTP/1.") => Reply::Head(text.to_string()),
                _ => Reply::NotHttp,
            };
        }
        if head.len() > MAX_HEAD_BYTES {
            return Reply::NotHttp;
        }
    }
}

fn status_of(head: &str) -> Option<u16> {
    head.split_whitespace().nth(1)?.parse().ok()
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines()
        .skip(1)
        .filter_map(|line| line.split_once(':'))
        .find(|(key, _)| key.trim().eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    const SECRET: &str = "3f6b1e2c-0000-4000-8000-abcdefabcdef";
    const SHORT: Duration = Duration::from_millis(400);
    const LONG: Duration = Duration::from_secs(20);

    struct FakePeer {
        port: u16,
        received: Arc<Mutex<String>>,
    }

    impl FakePeer {
        fn on(listener: TcpListener, reply: impl Fn(&str) -> String + Send + 'static) -> Self {
            let port = listener.local_addr().unwrap().port();
            let received = Arc::new(Mutex::new(String::new()));
            let log = received.clone();

            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { return };
                    let mut buffer = [0u8; 4096];
                    let read = stream.read(&mut buffer).unwrap_or(0);
                    let request = String::from_utf8_lossy(&buffer[..read]).to_string();
                    log.lock().unwrap().push_str(&request);
                    if stream.write_all(reply(&request).as_bytes()).is_err() {
                        continue;
                    }
                }
            });

            Self { port, received }
        }

        fn new(reply: impl Fn(&str) -> String + Send + 'static) -> Self {
            Self::on(TcpListener::bind("127.0.0.1:0").unwrap(), reply)
        }

        fn received(&self) -> String {
            self.received.lock().unwrap().clone()
        }
    }

    fn proof(role: &str, nonce: &str) -> String {
        hex::encode(mac(SECRET, role, nonce).finalize().into_bytes())
    }

    fn signed(role: &'static str) -> impl Fn(&str) -> String + Send + 'static {
        move |request| {
            let nonce = header(request, NONCE_HEADER).unwrap_or_default();
            format!(
                "HTTP/1.1 204 No Content\r\nX-Zeile-Shell-Proof: {}\r\n\r\n",
                proof(role, nonce)
            )
        }
    }

    fn free_port() -> u16 {
        TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    #[test]
    fn the_proof_matches_the_shared_contract() {
        let contract: serde_json::Value =
            serde_json::from_str(include_str!("../../contracts/shell-identity.json")).unwrap();
        let nonce = contract["nonce"].as_str().unwrap();

        for role in ["backend", "frontend", "shutdown"] {
            let expected = contract["proofs"][role].as_str().unwrap();
            assert!(proves(SECRET, role, nonce, expected), "{role}");
        }
    }

    #[test]
    fn our_own_peers_are_confirmed() {
        let backend = FakePeer::new(signed("backend"));
        let frontend = FakePeer::new(signed("frontend"));

        assert_eq!(
            await_peer(&Peer::backend(backend.port, SECRET), LONG, || true),
            Startup::Confirmed
        );
        assert_eq!(
            await_peer(&Peer::frontend(frontend.port, SECRET), LONG, || true),
            Startup::Confirmed
        );
    }

    #[test]
    fn another_program_on_the_port_is_refused_and_learns_no_secret() {
        let page =
            || FakePeer::new(|_| "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi".to_string());
        let (on_backend, on_frontend) = (page(), page());

        assert_eq!(
            await_peer(&Peer::backend(on_backend.port, SECRET), LONG, || true),
            Startup::Unverified
        );
        assert_eq!(
            await_peer(&Peer::frontend(on_frontend.port, SECRET), LONG, || true),
            Startup::Unverified
        );

        for peer in [on_backend, on_frontend] {
            assert!(!peer.received().is_empty());
            assert!(!peer.received().contains(SECRET));
        }
    }

    #[test]
    fn a_proof_made_for_another_nonce_is_refused() {
        let recorded = proof("backend", &fresh_nonce());
        let peer = FakePeer::new(move |_| {
            format!("HTTP/1.1 204 No Content\r\n{PROOF_HEADER}: {recorded}\r\n\r\n")
        });

        assert_eq!(
            await_peer(&Peer::backend(peer.port, SECRET), LONG, || true),
            Startup::Unverified
        );
    }

    #[test]
    fn a_proof_made_for_another_role_is_refused() {
        let peer = FakePeer::new(signed("backend"));

        assert_eq!(
            await_peer(&Peer::frontend(peer.port, SECRET), LONG, || true),
            Startup::Unverified
        );
    }

    #[test]
    fn a_program_that_does_not_speak_http_is_refused() {
        let peer = FakePeer::new(|_| "220 ready\r\n\r\n".to_string());

        assert_eq!(
            await_peer(&Peer::backend(peer.port, SECRET), LONG, || true),
            Startup::Unverified
        );
    }

    #[test]
    fn a_silent_program_on_the_port_does_not_hang_the_shell() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let started = Instant::now();

        assert_eq!(
            await_peer(&Peer::backend(port, SECRET), SHORT, || true),
            Startup::Unverified
        );
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_slow_start_within_the_deadline_is_confirmed() {
        let port = free_port();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(700));
            let listener = TcpListener::bind(("127.0.0.1", port)).unwrap();
            FakePeer::on(listener, signed("backend"));
        });

        assert_eq!(
            await_peer(&Peer::backend(port, SECRET), LONG, || true),
            Startup::Confirmed
        );
    }

    #[test]
    fn a_dead_child_with_a_free_port_is_reported_without_waiting_for_the_deadline() {
        let started = Instant::now();

        assert_eq!(
            await_peer(&Peer::backend(free_port(), SECRET), LONG, || false),
            Startup::Unavailable
        );
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn shutdown_is_requested_without_sending_the_secret() {
        let stopped = Arc::new(AtomicBool::new(false));
        let flag = stopped.clone();
        let identity = signed("backend");
        let peer = FakePeer::new(move |request| {
            if !request.starts_with("POST /internal/shutdown ") {
                return identity(request);
            }
            let nonce = header(request, NONCE_HEADER).unwrap();
            assert_eq!(
                header(request, PROOF_HEADER),
                Some(proof("shutdown", nonce).as_str())
            );
            flag.store(true, Ordering::SeqCst);
            "HTTP/1.1 202 Accepted\r\n\r\n".to_string()
        });

        let outcome = stop_backend(&Peer::backend(peer.port, SECRET), LONG, || {
            stopped.load(Ordering::SeqCst)
        });

        assert_eq!(outcome, Stop::Exited);
        assert!(!peer.received().contains(SECRET));
    }

    #[test]
    fn shutdown_is_not_requested_from_another_program() {
        let peer = FakePeer::new(|_| "HTTP/1.1 202 Accepted\r\n\r\n".to_string());

        let outcome = stop_backend(&Peer::backend(peer.port, SECRET), LONG, || false);

        assert_eq!(outcome, Stop::Unverified);
        assert!(!peer.received().contains("/internal/shutdown"));
        assert!(!peer.received().contains(SECRET));
    }

    #[test]
    fn a_backend_that_already_exited_is_not_contacted() {
        let peer = FakePeer::new(signed("backend"));

        let outcome = stop_backend(&Peer::backend(peer.port, SECRET), LONG, || true);

        assert_eq!(outcome, Stop::Exited);
        assert!(peer.received().is_empty());
    }

    #[test]
    fn a_backend_that_never_exits_is_given_up_on_after_the_budget() {
        let peer = FakePeer::new(signed("backend"));

        assert_eq!(
            stop_backend(&Peer::backend(peer.port, SECRET), SHORT, || false),
            Stop::TimedOut
        );
    }

    #[test]
    fn the_window_only_opens_when_no_port_is_held_by_someone_else() {
        use Startup::{Confirmed, Unavailable, Unverified};

        assert_eq!(blocking_notice(Confirmed, Confirmed), None);
        assert_eq!(blocking_notice(Unavailable, Confirmed), None);
        assert_eq!(
            blocking_notice(Unverified, Confirmed),
            Some(Notice::PortInUse(BACKEND_PORT))
        );
        assert_eq!(
            blocking_notice(Confirmed, Unverified),
            Some(Notice::PortInUse(FRONTEND_PORT))
        );
        assert_eq!(
            blocking_notice(Confirmed, Unavailable),
            Some(Notice::FrontendUnavailable)
        );
    }
}
