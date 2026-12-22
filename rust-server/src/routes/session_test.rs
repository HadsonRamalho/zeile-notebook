use std::net::SocketAddr;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode, header};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tower::ServiceExt;

use crate::routes::test_support::{Owner, body_as_text, router_with_unreachable_database};

const SITE: &str = "http://localhost:3000";
const ELSEWHERE: &str = "https://elsewhere.test";
const PASSWORD: &str = "a-long-test-password";
const PROXY_SECRET: &str = "a-secret-shared-with-the-site-server";

struct Answer {
    status: StatusCode,
    body: Value,
    set_cookies: Vec<String>,
}

impl Answer {
    fn cookie(&self, name: &str) -> Option<String> {
        self.set_cookies.iter().find_map(|cookie| {
            let (key, value) = cookie.split(';').next()?.split_once('=')?;
            (key == name && !value.is_empty()).then(|| value.to_string())
        })
    }

    fn jar(&self) -> String {
        format!(
            "zeile_access={}; zeile_refresh={}",
            self.cookie("zeile_access").expect("access cookie"),
            self.cookie("zeile_refresh").expect("refresh cookie"),
        )
    }

    fn clears_the_session(&self) -> bool {
        ["zeile_access=;", "zeile_refresh=;"].iter().all(|cleared| {
            self.set_cookies
                .iter()
                .any(|cookie| cookie.starts_with(cleared) && cookie.contains("Max-Age=0"))
        })
    }
}

/// Limits are per address, so each test calls from its own.
fn new_address() -> SocketAddr {
    let [a, b, c, ..] = *uuid::Uuid::new_v4().as_bytes();
    SocketAddr::from(([10, a, b, c], 5000))
}

async fn call(
    router: &Router,
    peer: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> Answer {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .extension(ConnectInfo(peer));

    for (name, value) in headers {
        request = request.header(*name, *value);
    }

    let body = match body {
        Some(body) => {
            request = request.header(header::CONTENT_TYPE, "application/json");
            Body::from(body.to_string())
        }
        None => Body::empty(),
    };

    let response = router
        .clone()
        .oneshot(request.body(body).expect("request"))
        .await
        .expect("response");

    let status = response.status();
    let set_cookies = response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|value| value.to_str().expect("cookie").to_string())
        .collect();
    let text = body_as_text(response).await;

    Answer {
        status,
        body: serde_json::from_str(&text).unwrap_or(Value::String(text)),
        set_cookies,
    }
}

const COOKIE_MODE: (&str, &str) = ("x-zeile-session", "cookie");
const FROM_SITE: (&str, &str) = ("origin", SITE);

struct Account {
    router: Router,
    peer: SocketAddr,
    email: String,
}

impl Account {
    /// `None` when there is no test database, in which case the test is skipped.
    async fn create() -> Option<Self> {
        let owner = Owner::create().await?;
        let email = format!("session_{}@example.test", uuid::Uuid::new_v4());
        let account = Self {
            router: owner.router.clone(),
            peer: new_address(),
            email,
        };

        let created = account
            .post("/api/user/register", &[], Some(account.registration()))
            .await;
        assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);

        Some(account)
    }

    fn registration(&self) -> Value {
        json!({
            "name": "Session",
            "email": self.email,
            "passwordHash": PASSWORD,
            "primaryProvider": "Email",
        })
    }

    async fn post(&self, path: &str, headers: &[(&str, &str)], body: Option<Value>) -> Answer {
        call(&self.router, self.peer, "POST", path, headers, body).await
    }

    async fn login(&self, headers: &[(&str, &str)]) -> Answer {
        let credentials = json!({ "email": self.email, "password": PASSWORD });

        self.post("/api/user/login", headers, Some(credentials))
            .await
    }

    async fn login_with_cookies(&self) -> Answer {
        let answer = self.login(&[COOKIE_MODE, FROM_SITE]).await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
        answer
    }

    async fn refresh(&self, jar: &str) -> Answer {
        self.post(
            "/api/user/refresh",
            &[COOKIE_MODE, FROM_SITE, ("cookie", jar)],
            None,
        )
        .await
    }

    async fn me(&self, headers: &[(&str, &str)]) -> Answer {
        call(
            &self.router,
            self.peer,
            "GET",
            "/api/user/me",
            headers,
            None,
        )
        .await
    }

    async fn sql(&self, statement: &str) {
        let url = crate::test_toolchain::database_url().expect("database");
        let mut conn = AsyncPgConnection::establish(&url)
            .await
            .expect("connection");

        diesel::sql_query(statement.replace("$EMAIL", &self.email))
            .execute(&mut conn)
            .await
            .expect("statement");
    }
}

fn assert_no_token(answer: &Answer) {
    for field in ["accessToken", "refreshToken"] {
        assert!(answer.body.get(field).is_none(), "the body carries {field}");
    }
}

fn bearer(answer: &Answer) -> String {
    format!(
        "Bearer {}",
        answer.body["accessToken"].as_str().expect("access token")
    )
}

fn refresh_body(answer: &Answer) -> Value {
    json!({ "refreshToken": answer.body["refreshToken"] })
}

#[tokio::test]
async fn tokens_in_the_body_keep_working_as_before() {
    let Some(account) = Account::create().await else {
        return;
    };

    let session = account.login(&[]).await;
    assert_eq!(session.status, StatusCode::OK);
    assert!(session.set_cookies.is_empty());

    // From any origin: this client manages its own token.
    let me = account
        .me(&[("authorization", &bearer(&session)), ("origin", ELSEWHERE)])
        .await;
    assert_eq!(me.status, StatusCode::OK);

    let renewed = account
        .post("/api/user/refresh", &[], Some(refresh_body(&session)))
        .await;
    assert_eq!(renewed.status, StatusCode::OK);
    assert!(renewed.set_cookies.is_empty());

    let logout = account
        .post("/api/user/logout", &[], Some(refresh_body(&renewed)))
        .await;
    assert_eq!(logout.status, StatusCode::OK);

    let after = account
        .post("/api/user/refresh", &[], Some(refresh_body(&renewed)))
        .await;
    assert_eq!(after.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_session_in_cookies_never_shows_the_tokens() {
    let Some(account) = Account::create().await else {
        return;
    };

    let session = account.login_with_cookies().await;
    assert_no_token(&session);
    assert_eq!(session.set_cookies.len(), 2);
    for cookie in &session.set_cookies {
        assert!(cookie.contains("; HttpOnly"), "{cookie}");
        assert!(cookie.contains("; SameSite=Strict"), "{cookie}");
    }

    let me = account.me(&[("cookie", &session.jar())]).await;
    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(me.body["email"], json!(account.email));
}

#[tokio::test]
async fn a_session_in_cookies_works_through_the_site_server() {
    let Some(account) = Account::create().await else {
        return;
    };
    const FORWARDED: [(&str, &str); 5] = [
        ("x-forwarded-for", "203.0.113.7"),
        ("x-forwarded-host", "site.example.test"),
        ("x-forwarded-proto", "https"),
        ("x-real-ip", "203.0.113.7"),
        ("via", "1.1 site"),
    ];
    let through_site = |extra: &[(&'static str, &'static str)]| [&FORWARDED[..], extra].concat();

    let session = account
        .login(&through_site(&[COOKIE_MODE, FROM_SITE]))
        .await;
    assert_eq!(session.status, StatusCode::OK, "{}", session.body);
    assert_no_token(&session);

    let jar = session.jar();
    let mut headers: Vec<(&str, &str)> = through_site(&[]);
    headers.push(("cookie", &jar));
    assert_eq!(account.me(&headers).await.status, StatusCode::OK);

    headers.extend([COOKIE_MODE, FROM_SITE]);
    let renewed = account.post("/api/user/refresh", &headers, None).await;
    assert_eq!(renewed.status, StatusCode::OK, "{}", renewed.body);
    assert_no_token(&renewed);
}

#[tokio::test]
async fn registering_can_start_a_session_in_cookies() {
    let Some(mut account) = Account::create().await else {
        return;
    };
    account.email = format!("second_{}", account.email);

    let session = account
        .post(
            "/api/user/register",
            &[COOKIE_MODE, FROM_SITE],
            Some(account.registration()),
        )
        .await;

    assert_eq!(session.status, StatusCode::CREATED);
    assert_no_token(&session);
    assert_eq!(
        account.me(&[("cookie", &session.jar())]).await.status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn renewing_by_cookie_never_shows_the_tokens() {
    let Some(account) = Account::create().await else {
        return;
    };
    let session = account.login_with_cookies().await;

    // Without asking for cookies: the answer must not depend on it.
    let renewed = account
        .post(
            "/api/user/refresh",
            &[FROM_SITE, ("cookie", &session.jar())],
            None,
        )
        .await;

    assert_eq!(renewed.status, StatusCode::OK);
    assert_no_token(&renewed);
    assert_ne!(
        renewed.cookie("zeile_refresh"),
        session.cookie("zeile_refresh")
    );
    assert_eq!(
        account.me(&[("cookie", &renewed.jar())]).await.status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn an_existing_session_moves_to_cookies() {
    let Some(account) = Account::create().await else {
        return;
    };
    let old = account.login(&[]).await;

    let moved = account
        .post(
            "/api/user/refresh",
            &[COOKIE_MODE, FROM_SITE],
            Some(refresh_body(&old)),
        )
        .await;

    assert_eq!(moved.status, StatusCode::OK);
    assert_no_token(&moved);
    assert_eq!(
        account.me(&[("cookie", &moved.jar())]).await.status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn two_tabs_renewing_at_the_same_time_stay_signed_in() {
    let Some(account) = Account::create().await else {
        return;
    };
    let jar = account.login_with_cookies().await.jar();

    let first = account.refresh(&jar).await;
    let second = account.refresh(&jar).await;

    assert_eq!(first.status, StatusCode::OK);
    assert_eq!(second.status, StatusCode::OK);

    for tab in [first, second] {
        assert_eq!(account.refresh(&tab.jar()).await.status, StatusCode::OK);
    }
}

#[tokio::test]
async fn two_tabs_renewing_with_tokens_in_the_body_stay_signed_in() {
    let Some(account) = Account::create().await else {
        return;
    };
    let session = account.login(&[]).await;

    let first = account
        .post("/api/user/refresh", &[], Some(refresh_body(&session)))
        .await;
    let second = account
        .post("/api/user/refresh", &[], Some(refresh_body(&session)))
        .await;

    assert_eq!(first.status, StatusCode::OK);
    assert_eq!(second.status, StatusCode::OK);

    let again = account
        .post("/api/user/refresh", &[], Some(refresh_body(&first)))
        .await;
    assert_eq!(again.status, StatusCode::OK);
}

#[tokio::test]
async fn a_spent_token_reused_later_ends_every_session() {
    let Some(account) = Account::create().await else {
        return;
    };
    let session = account.login(&[]).await;
    let renewed = account
        .post("/api/user/refresh", &[], Some(refresh_body(&session)))
        .await;

    account
        .sql(
            "UPDATE refresh_tokens SET revoked_at = NOW() - INTERVAL '1 minute' \
             WHERE replaced_by IS NOT NULL \
             AND user_id = (SELECT id FROM users WHERE email = '$EMAIL')",
        )
        .await;

    let reused = account
        .post("/api/user/refresh", &[], Some(refresh_body(&session)))
        .await;
    assert_eq!(reused.status, StatusCode::UNAUTHORIZED);

    let current = account
        .post("/api/user/refresh", &[], Some(refresh_body(&renewed)))
        .await;
    assert_eq!(current.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn logging_out_clears_the_cookies_and_ends_the_session() {
    let Some(account) = Account::create().await else {
        return;
    };
    let before = account.login_with_cookies().await.jar();
    let jar = account.refresh(&before).await.jar();

    let logout = account
        .post("/api/user/logout", &[FROM_SITE, ("cookie", &jar)], None)
        .await;
    assert_eq!(logout.status, StatusCode::OK);
    assert!(logout.clears_the_session());

    // Neither the current token nor the one it had just replaced comes back.
    for spent in [jar, before] {
        let answer = account.refresh(&spent).await;
        assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
        assert!(answer.clears_the_session());
    }
}

#[tokio::test]
async fn a_session_waiting_for_renewal_is_not_taken_for_a_guest() {
    let router = router_with_unreachable_database().await;
    let peer = new_address();
    let waiting = [("cookie", "zeile_refresh=token")];

    let signed_in = call(&router, peer, "GET", "/api/common", &waiting, None).await;
    let guest = call(&router, peer, "GET", "/api/common", &[], None).await;

    assert_eq!(signed_in.status, StatusCode::UNAUTHORIZED);
    assert_eq!(signed_in.body["code"], json!("INVALID_AUTH_TOKEN"));
    assert_eq!(guest.status, StatusCode::OK);
}

#[tokio::test]
async fn a_revoked_cookie_does_not_block_a_new_login() {
    let Some(account) = Account::create().await else {
        return;
    };
    let jar = account.login_with_cookies().await.jar();
    account
        .sql(
            "UPDATE users SET password_changed_at = NOW() + INTERVAL '1 second' \
             WHERE email = '$EMAIL'",
        )
        .await;
    tokio::time::sleep(Duration::from_secs(6)).await;

    assert_eq!(
        account.me(&[("cookie", &jar)]).await.status,
        StatusCode::UNAUTHORIZED
    );

    let again = account
        .login(&[COOKIE_MODE, FROM_SITE, ("cookie", &jar)])
        .await;
    assert_eq!(again.status, StatusCode::OK);
}

#[tokio::test]
async fn a_change_authenticated_by_cookie_needs_a_known_origin() {
    let Some(account) = Account::create().await else {
        return;
    };
    let jar = account.login_with_cookies().await.jar();
    let update = json!({ "name": "Renamed", "email": account.email });

    for origin in [Some(ELSEWHERE), Some("null"), None, Some(SITE)] {
        let mut headers = vec![("cookie", jar.as_str())];
        headers.extend(origin.map(|origin| ("origin", origin)));

        let answer = call(
            &account.router,
            account.peer,
            "PATCH",
            "/api/user/update",
            &headers,
            Some(update.clone()),
        )
        .await;

        let expected = if origin == Some(SITE) {
            StatusCode::OK
        } else {
            StatusCode::FORBIDDEN
        };
        assert_eq!(answer.status, expected, "origin {origin:?}");
    }
}

#[tokio::test]
async fn another_site_cannot_start_a_session_in_cookies() {
    let Some(account) = Account::create().await else {
        return;
    };

    for headers in [vec![COOKIE_MODE, ("origin", ELSEWHERE)], vec![COOKIE_MODE]] {
        let answer = account.login(&headers).await;

        assert_eq!(answer.status, StatusCode::FORBIDDEN);
        assert!(answer.set_cookies.is_empty());
    }
}

#[tokio::test]
async fn login_quota_follows_the_address_proven_by_the_site() {
    // Constant for the whole process: only requests that send it are affected.
    unsafe { std::env::set_var("ZEILE_PROXY_SECRET", PROXY_SECRET) };
    let router = router_with_unreachable_database().await;
    let max = crate::middleware::rate_limit::LOGIN.max;

    let proven = new_address();
    for i in 0..max + 1 {
        let ip = format!("198.51.100.{i}");
        let headers = [
            ("x-zeile-proxy-secret", PROXY_SECRET),
            ("x-real-ip", ip.as_str()),
        ];
        let answer = call(
            &router,
            proven,
            "POST",
            "/api/user/login",
            &headers,
            Some(json!({})),
        )
        .await;

        assert_ne!(answer.status, StatusCode::TOO_MANY_REQUESTS, "visitor {i}");
    }

    let same_visitor = [
        ("x-zeile-proxy-secret", PROXY_SECRET),
        ("x-real-ip", "198.51.100.200"),
    ];
    let mut last = StatusCode::OK;
    for _ in 0..max + 1 {
        last = call(
            &router,
            new_address(),
            "POST",
            "/api/user/login",
            &same_visitor,
            Some(json!({})),
        )
        .await
        .status;
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn an_address_without_proof_is_ignored() {
    unsafe { std::env::set_var("ZEILE_PROXY_SECRET", PROXY_SECRET) };
    let router = router_with_unreachable_database().await;

    for secret in [None, Some("another-secret-with-the-same-size-ok")] {
        let peer = new_address();
        let mut last = StatusCode::OK;

        for i in 0..crate::middleware::rate_limit::LOGIN.max + 1 {
            let ip = format!("198.51.100.{i}");
            let mut headers = vec![
                ("x-real-ip", ip.as_str()),
                ("x-forwarded-for", ip.as_str()),
                ("x-vercel-forwarded-for", ip.as_str()),
            ];
            headers.extend(secret.map(|secret| ("x-zeile-proxy-secret", secret)));

            last = call(
                &router,
                peer,
                "POST",
                "/api/user/login",
                &headers,
                Some(json!({})),
            )
            .await
            .status;
        }

        assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
    }
}

/// How the server answers a WebSocket handshake for the notebook: the status,
/// and whether an accepted connection was kept open rather than closed at once.
struct Socket {
    status: u16,
    open: bool,
}

async fn listen(router: &Router) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("listener");
    let address = listener.local_addr().expect("address");
    let service = router
        .clone()
        .into_make_service_with_connect_info::<SocketAddr>();

    tokio::spawn(async move { axum::serve(listener, service).await });

    address
}

async fn open_socket(server: SocketAddr, notebook: uuid::Uuid, headers: &[(&str, &str)]) -> Socket {
    let mut stream = tokio::net::TcpStream::connect(server)
        .await
        .expect("connect");

    let mut request = format!(
        "GET /api/notebook/ws/combined/{notebook} HTTP/1.1\r\nHost: {server}\r\n\
         Connection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n"
    );
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).await.expect("request");

    let mut received = Vec::new();
    let first_frame = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let head = received
                .windows(4)
                .position(|window| window == b"\r\n\r\n")
                .map(|end| end + 4);

            if let Some(head) = head {
                if !received.starts_with(b"HTTP/1.1 101") {
                    return None;
                }
                if let Some(frame) = received.get(head) {
                    return Some(*frame);
                }
            }

            if stream.read_buf(&mut received).await.expect("read") == 0 {
                return None;
            }
        }
    })
    .await
    .expect("the server answers in time");

    const CLOSE_FRAME: u8 = 0x88;

    Socket {
        status: String::from_utf8_lossy(&received[9..12])
            .parse()
            .expect("status"),
        open: first_frame.is_some_and(|frame| frame != CLOSE_FRAME),
    }
}

async fn ticket_for(owner: &Owner, notebook: uuid::Uuid) -> String {
    let (status, body) = owner
        .request(
            "POST",
            &format!("/api/notebook/{notebook}/ws-ticket"),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    body["ticket"].as_str().expect("ticket").to_string()
}

#[tokio::test]
async fn a_socket_still_opens_with_the_access_token() {
    let Some(owner) = Owner::create().await else {
        return;
    };
    let server = listen(&owner.router).await;
    let protocol = format!("access_token, {}", owner.access_token());

    for origin in [Some(SITE), None] {
        let mut headers = vec![("sec-websocket-protocol", protocol.as_str())];
        headers.extend(origin.map(|origin| ("origin", origin)));

        let socket = open_socket(server, owner.notebook_id, &headers).await;
        assert_eq!(socket.status, 101);
        assert!(socket.open, "origin {origin:?}");
    }

    let guest = open_socket(server, owner.notebook_id, &[FROM_SITE]).await;
    assert_eq!(guest.status, 101);
    assert!(!guest.open, "a guest has no access to a private notebook");
}

#[tokio::test]
async fn a_ticket_opens_one_socket() {
    let Some(owner) = Owner::create().await else {
        return;
    };
    let server = listen(&owner.router).await;
    let ticket = ticket_for(&owner, owner.notebook_id).await;
    let protocol = format!("zeile_ticket, {ticket}");
    let headers = [FROM_SITE, ("sec-websocket-protocol", protocol.as_str())];

    let first = open_socket(server, owner.notebook_id, &headers).await;
    assert_eq!(first.status, 101);
    assert!(first.open);

    let second = open_socket(server, owner.notebook_id, &headers).await;
    assert_eq!(second.status, 401);

    // Reconnecting asks for another ticket.
    let protocol = format!(
        "zeile_ticket, {}",
        ticket_for(&owner, owner.notebook_id).await
    );
    let headers = [FROM_SITE, ("sec-websocket-protocol", protocol.as_str())];
    assert!(
        open_socket(server, owner.notebook_id, &headers).await.open,
        "a new ticket opens a new socket"
    );
}

#[tokio::test]
async fn a_ticket_is_worth_nothing_on_another_notebook() {
    let Some(owner) = Owner::create().await else {
        return;
    };
    let server = listen(&owner.router).await;
    let ticket = ticket_for(&owner, uuid::Uuid::new_v4()).await;
    let protocol = format!("zeile_ticket, {ticket}");

    let socket = open_socket(
        server,
        owner.notebook_id,
        &[FROM_SITE, ("sec-websocket-protocol", &protocol)],
    )
    .await;

    assert_eq!(socket.status, 401);
}

#[tokio::test]
async fn a_socket_from_another_site_is_refused() {
    let Some(owner) = Owner::create().await else {
        return;
    };
    let server = listen(&owner.router).await;
    let protocol = format!("access_token, {}", owner.access_token());

    for origin in [ELSEWHERE, "null"] {
        let socket = open_socket(
            server,
            owner.notebook_id,
            &[("origin", origin), ("sec-websocket-protocol", &protocol)],
        )
        .await;

        assert_eq!(socket.status, 403, "origin {origin}");
    }
}

#[tokio::test]
async fn a_socket_does_not_read_session_cookies() {
    let Some(owner) = Owner::create().await else {
        return;
    };
    let server = listen(&owner.router).await;
    let cookie = format!("zeile_access={}", owner.access_token());

    let socket = open_socket(server, owner.notebook_id, &[FROM_SITE, ("cookie", &cookie)]).await;

    assert!(!socket.open);
}

#[tokio::test]
async fn a_ticket_needs_a_signed_in_user() {
    let router = router_with_unreachable_database().await;
    let path = format!("/api/notebook/{}/ws-ticket", uuid::Uuid::new_v4());

    let answer = call(&router, new_address(), "POST", &path, &[], None).await;

    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
}
