//! Permissions through the routes and sockets the app uses, against a real database.

use std::net::SocketAddr;
use std::time::Duration;

use automerge::sync::{State as SyncState, SyncDoc};
use automerge::{AutoCommit, ReadDoc, transaction::Transactable};
use axum::http::StatusCode;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};
use uuid::Uuid;

use super::test_support::{Owner, Team};

async fn two_users() -> Option<(Owner, Owner)> {
    Some((Owner::create().await?, Owner::create().await?))
}

async fn edit_role(caller: &Owner, team: &Team<'_>, body: Value) -> StatusCode {
    let path = format!("/api/team/{}/roles", team.id);
    caller.request("PATCH", &path, body).await.0
}

#[tokio::test]
async fn renaming_a_role_does_not_allow_changing_its_permissions() {
    let Some((admin, member)) = two_users().await else {
        return;
    };
    let team = admin.team().await;
    let own_role = team.join(&member, &["team.roles.edit_role_name"]).await;
    let other_role = team.role(&["notebook.view"]).await;

    for role in [own_role, other_role] {
        let body = json!({ "id": role, "name": "Renamed", "canManageTeam": true });
        assert_eq!(edit_role(&member, &team, body).await, StatusCode::FORBIDDEN);
    }
    assert!(!team.allowed(&member, "team.manage").await);

    let rename = json!({ "id": other_role, "name": "Renamed" });
    assert_eq!(edit_role(&member, &team, rename).await, StatusCode::OK);
}

#[tokio::test]
async fn nobody_changes_the_permissions_of_their_own_role() {
    let Some((admin, member)) = two_users().await else {
        return;
    };
    let team = admin.team().await;
    let own_role = team
        .join(&member, &["team.roles.edit_role_permissions"])
        .await;
    let other_role = team.role(&["notebook.view"]).await;

    let body = json!({ "id": own_role, "canManageTeam": true });
    assert_eq!(edit_role(&member, &team, body).await, StatusCode::FORBIDDEN);
    assert!(!team.allowed(&member, "team.manage").await);

    let body = json!({ "id": other_role, "canWrite": true });
    assert_eq!(edit_role(&member, &team, body).await, StatusCode::OK);
}

#[tokio::test]
async fn editing_a_role_cannot_leave_the_team_without_an_admin() {
    let Some((admin, member)) = two_users().await else {
        return;
    };
    let team = admin.team().await;
    let role = team
        .join(&member, &["team.roles.edit_role_permissions"])
        .await;
    let admin_role = team.role(&["team.manage"]).await;
    admin
        .sql(format!(
            "UPDATE team_members SET role_id = '{admin_role}' \
             WHERE team_id = '{}' AND user_id = '{}'",
            team.id, admin.user_id
        ))
        .await;
    assert_ne!(role, admin_role);

    let body = json!({ "id": admin_role, "canManageTeam": false });
    assert_eq!(
        edit_role(&member, &team, body).await,
        StatusCode::BAD_REQUEST
    );
    assert!(
        team.allowed(&admin, "team.manage").await,
        "a refused change writes nothing"
    );
}

#[tokio::test]
async fn toggling_a_flag_keeps_granular_grants() {
    let Some((admin, member)) = two_users().await else {
        return;
    };
    let team = admin.team().await;
    let role = team
        .join(&member, &["notebook.view", "chat.view", "notebook.export"])
        .await;
    let notebook = Some(team.notebook_id);
    team.grant(role, "comment.view", "team", None, "deny").await;
    team.grant(role, "chat.view", "notebook", notebook, "deny")
        .await;

    let body = json!({ "id": role, "canWrite": true });
    assert_eq!(edit_role(&admin, &team, body).await, StatusCode::OK);

    assert!(team.allowed(&member, "notebook.edit").await);
    assert!(team.allowed(&member, "notebook.export").await);
    assert!(!team.allowed(&member, "comment.view").await);
    assert!(!team.allowed(&member, "chat.view").await);

    let body = json!({ "id": role, "canWrite": false });
    assert_eq!(edit_role(&admin, &team, body).await, StatusCode::OK);
    assert!(!team.allowed(&member, "notebook.edit").await);
    assert!(team.allowed(&member, "notebook.view").await);
}

#[tokio::test]
async fn a_grant_on_one_notebook_does_not_become_a_team_wide_flag() {
    let Some((admin, member)) = two_users().await else {
        return;
    };
    let team = admin.team().await;
    let other_team_notebook = Uuid::new_v4();
    let role = team.join(&member, &[]).await;
    team.grant(
        role,
        "notebook.view",
        "notebook",
        Some(other_team_notebook),
        "allow",
    )
    .await;

    let body = json!({ "id": role, "canInviteUsers": true });
    assert_eq!(edit_role(&admin, &team, body).await, StatusCode::OK);

    assert!(team.allowed(&member, "team.invite_users").await);
    assert!(!team.allowed(&member, "notebook.view").await);
}

#[tokio::test]
async fn turning_a_flag_on_beats_a_team_wide_deny_of_the_same_key() {
    let Some((admin, member)) = two_users().await else {
        return;
    };
    let team = admin.team().await;
    let role = team.join(&member, &[]).await;
    team.grant(role, "notebook.view", "team", None, "deny")
        .await;

    let body = json!({ "id": role, "canRead": true });
    assert_eq!(edit_role(&admin, &team, body).await, StatusCode::OK);
    assert!(team.allowed(&member, "notebook.view").await);
}

#[tokio::test]
async fn members_who_execute_code_can_answer_in_typescript() {
    let Some((admin, member)) = two_users().await else {
        return;
    };
    let team = admin.team().await;
    team.join(&member, &["notebook.view", "notebook.blocks.execute"])
        .await;
    let reader = Owner::create().await.expect("third user");
    team.join(&reader, &["notebook.view"]).await;

    let (status, challenge) = admin
        .request(
            "POST",
            "/api/challenge/create",
            json!({
                "notebookId": team.notebook_id,
                "slug": format!("ts-{}", Uuid::new_v4()),
                "title": "Sum",
                "statementMd": "Print the sum.",
                "languages": ["typescript"],
                "timeLimitMs": 1000,
                "memLimitKb": 65536,
            }),
        )
        .await;
    assert!(status.is_success(), "{challenge}");
    let id = challenge["id"].as_str().expect("challenge id");

    for action in ["run", "submit"] {
        let path = format!("/api/challenge/{id}/{action}");
        let body = json!({ "language": "typescript", "code": "console.log(1)" });

        let (status, answer) = member.request("POST", &path, body.clone()).await;
        assert!(status.is_success(), "{action}: {status} {answer}");

        let (status, _) = reader.request("POST", &path, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{action}");
    }
}

type Stream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// The app's side of a notebook socket: an Automerge document kept in sync.
struct Client {
    stream: Stream,
    doc: AutoCommit,
    sync: SyncState,
}

impl Client {
    async fn connect(server: &Owner, user: &Owner, path: &str) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("listener");
        let address = listener.local_addr().expect("address");
        let service = server
            .router
            .clone()
            .into_make_service_with_connect_info::<SocketAddr>();
        tokio::spawn(async move { axum::serve(listener, service).await });

        let mut request = format!("ws://{address}/api/notebook/ws/{path}")
            .into_client_request()
            .expect("request");
        request.headers_mut().insert(
            "sec-websocket-protocol",
            format!("access_token, {}", user.access_token())
                .parse()
                .expect("header"),
        );
        let (stream, _) = tokio_tungstenite::connect_async(request)
            .await
            .expect("handshake");

        Self {
            stream,
            doc: AutoCommit::new(),
            sync: SyncState::new(),
        }
    }

    async fn send_pending(&mut self) {
        while let Some(message) = self.doc.sync().generate_sync_message(&mut self.sync) {
            if self
                .stream
                .send(Message::Binary(message.encode().into()))
                .await
                .is_err()
            {
                return;
            }
        }
    }

    /// Exchanges messages until the socket is quiet. `false` when the server closed it.
    async fn settle(&mut self) -> bool {
        self.send_pending().await;
        loop {
            match tokio::time::timeout(Duration::from_millis(400), self.stream.next()).await {
                Err(_) => return true,
                Ok(Some(Ok(Message::Binary(data)))) => {
                    let message = automerge::sync::Message::decode(&data).expect("sync message");
                    self.doc
                        .sync()
                        .receive_sync_message(&mut self.sync, message)
                        .expect("sync");
                    self.send_pending().await;
                }
                Ok(Some(Ok(Message::Close(_)) | Err(_)) | None) => return false,
                Ok(Some(Ok(_))) => {}
            }
        }
    }

    async fn write(&mut self, key: &str) -> bool {
        self.doc
            .put(automerge::ROOT, key, "written")
            .expect("local edit");
        self.settle().await
    }

    async fn chat(&mut self, text: &str) {
        let message = json!({ "type": "chat", "name": "Someone", "text": text });
        self.stream
            .send(Message::Text(message.to_string().into()))
            .await
            .expect("chat");
    }

    /// Whether a text message containing `needle` arrives.
    async fn hears(&mut self, needle: &str) -> bool {
        while let Ok(Some(Ok(message))) =
            tokio::time::timeout(Duration::from_millis(600), self.stream.next()).await
        {
            if message.is_text() && message.to_text().expect("text").contains(needle) {
                return true;
            }
        }
        false
    }
}

async fn server_has(owner: &Owner, notebook: Uuid, key: &str) -> bool {
    let Some(active) = owner.state.sync_registry.get(&notebook).map(|n| n.clone()) else {
        return false;
    };
    let inner = active.inner.lock().await;
    inner.doc.get(automerge::ROOT, key).expect("read").is_some()
}

async fn deny(admin: &Owner, team: &Team<'_>, role: Uuid, key: &str) {
    let (status, body) = admin
        .request(
            "POST",
            &format!("/api/team/{}/grants", team.id),
            json!({
                "subjectKind": "role",
                "subjectId": role,
                "permissionKey": key,
                "targetKind": "team",
                "effect": "deny",
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

fn socket_paths(notebook: Uuid) -> [String; 2] {
    [notebook.to_string(), format!("combined/{notebook}")]
}

#[tokio::test]
async fn revoked_editor_cannot_send_changes_on_an_open_socket() {
    let Some((admin, member)) = two_users().await else {
        return;
    };
    for kind in 0..2 {
        let team = admin.team().await;
        let role = team
            .join(&member, &["notebook.view", "notebook.edit"])
            .await;
        let path = &socket_paths(team.notebook_id)[kind];
        let mut client = Client::connect(&admin, &member, path).await;

        assert!(client.settle().await);
        assert!(client.write("before").await);
        assert!(server_has(&admin, team.notebook_id, "before").await);

        deny(&admin, &team, role, "notebook.edit").await;

        assert!(!client.write("after").await, "{path}: the socket closes");
        assert!(!server_has(&admin, team.notebook_id, "after").await);
    }
}

#[tokio::test]
async fn revoked_reader_stops_receiving_on_an_open_socket() {
    let Some((admin, member)) = two_users().await else {
        return;
    };
    for kind in 0..2 {
        let team = admin.team().await;
        let role = team.join(&member, &["notebook.view"]).await;
        let path = &socket_paths(team.notebook_id)[kind];
        let mut reader = Client::connect(&admin, &member, path).await;
        assert!(reader.settle().await);

        deny(&admin, &team, role, "notebook.view").await;

        // Written straight on the shared document, as another editor would.
        let active = admin
            .state
            .sync_registry
            .get(&team.notebook_id)
            .map(|n| n.clone());
        if let Some(active) = active {
            active
                .inner
                .lock()
                .await
                .doc
                .put(automerge::ROOT, "secret", "text")
                .expect("edit");
            crate::controllers::websocket::trigger_broadcast(active);
        }

        assert!(!reader.settle().await, "{path}: the socket closes");
        assert!(
            reader
                .doc
                .get(automerge::ROOT, "secret")
                .expect("read")
                .is_none()
        );
    }
}

#[tokio::test]
async fn revoked_chat_stops_on_an_open_socket() {
    let Some((admin, member)) = two_users().await else {
        return;
    };
    for kind in ["presence", "combined"] {
        let team = admin.team().await;
        let role = team
            .join(
                &member,
                &["notebook.view", "chat.view", "chat.messages.send"],
            )
            .await;
        let path = format!("{kind}/{}", team.notebook_id);
        let mut one = Client::connect(&admin, &member, &path).await;
        let mut two = Client::connect(&admin, &member, &path).await;
        assert!(one.hears("init").await && two.hears("init").await);

        one.chat("first").await;
        assert!(two.hears("first").await, "{kind}");

        deny(&admin, &team, role, "chat.messages.send").await;
        one.chat("second").await;
        assert!(!two.hears("second").await, "{kind}: sending was revoked");

        admin
            .sql(format!(
                "DELETE FROM permission_grants WHERE subject_id = '{role}' AND effect = 'deny'"
            ))
            .await;
        deny(&admin, &team, role, "chat.view").await;
        one.chat("third").await;
        assert!(!two.hears("third").await, "{kind}: reading was revoked");
    }
}

#[tokio::test]
async fn making_a_notebook_private_drops_its_guests() {
    let Some((owner, guest)) = two_users().await else {
        return;
    };
    let path = format!("/api/notebook/{}/visibility", owner.notebook_id);
    let visibility = |visible: bool| json!({ "isVisible": visible });
    let (status, body) = owner.request("PATCH", &path, visibility(true)).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let mut client =
        Client::connect(&owner, &guest, &format!("combined/{}", owner.notebook_id)).await;
    assert!(client.settle().await, "a public notebook opens");

    let (status, _) = owner.request("PATCH", &path, visibility(false)).await;
    assert_eq!(status, StatusCode::OK);

    assert!(!client.settle().await, "the guest is disconnected");
}

async fn may(server: &Owner, user: Option<&Owner>, notebook: Uuid, key: &str) -> bool {
    crate::controllers::permissions::capabilities(
        &server.state.pool,
        user.map(|user| user.user_id),
        notebook,
    )
    .await
    .expect("capabilities")
    .can(key, &crate::controllers::permissions::TargetCtx::default())
}

async fn publish(owner: &Owner, public: bool) {
    owner
        .sql(format!(
            "UPDATE notebooks SET is_public = {public} WHERE id = '{}'",
            owner.notebook_id
        ))
        .await;
}

#[tokio::test]
async fn a_private_notebook_ignores_leftover_public_grants() {
    let Some((owner, guest)) = two_users().await else {
        return;
    };
    publish(&owner, true).await;
    let (status, body) = owner
        .request(
            "POST",
            &format!("/api/notebook/{}/public-grants", owner.notebook_id),
            json!({ "permissionKey": "notebook.edit", "effect": "allow" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let notebook = owner.notebook_id;
    for (key, signed_in, anonymous) in [
        ("notebook.view", true, true),
        ("notebook.edit", true, false),
        ("notebook.delete", false, false),
    ] {
        assert_eq!(may(&owner, Some(&guest), notebook, key).await, signed_in);
        assert_eq!(may(&owner, None, notebook, key).await, anonymous);
    }

    publish(&owner, false).await;
    for key in ["notebook.view", "notebook.edit"] {
        assert!(!may(&owner, Some(&guest), notebook, key).await, "{key}");
        assert!(!may(&owner, None, notebook, key).await, "{key}");
        assert!(may(&owner, Some(&owner), notebook, key).await, "{key}");
    }
}

#[tokio::test]
async fn a_deny_on_the_user_beats_the_allow_of_the_role() {
    let Some((admin, member)) = two_users().await else {
        return;
    };
    let team = admin.team().await;
    team.join(&member, &["notebook.view", "notebook.edit"])
        .await;
    admin
        .sql(format!(
            "INSERT INTO permission_grants \
             (subject_kind, subject_id, scope_team_id, permission_key, target_kind, effect) \
             VALUES ('user', '{}', '{}', 'notebook.edit', 'team', 'deny')",
            member.user_id, team.id
        ))
        .await;

    assert!(team.allowed(&member, "notebook.view").await);
    assert!(!team.allowed(&member, "notebook.edit").await);
}

#[tokio::test]
async fn a_role_grants_nothing_in_another_team() {
    let Some((admin, member)) = two_users().await else {
        return;
    };
    let (team, other) = (admin.team().await, admin.team().await);
    team.join(&member, &["team.manage"]).await;

    assert!(team.allowed(&member, "notebook.delete").await);
    assert!(!other.allowed(&member, "notebook.view").await);

    other.join(&member, &["notebook.view"]).await;
    assert!(other.allowed(&member, "notebook.view").await);
    assert!(!other.allowed(&member, "notebook.delete").await);
}

#[tokio::test]
async fn the_capabilities_json_keeps_its_shape() {
    let Some((admin, member)) = two_users().await else {
        return;
    };
    let team = admin.team().await;
    team.join(&member, &["notebook.view"]).await;
    let team_path = format!("/api/team/{}/capabilities", team.id);
    let notebook_path = format!("/api/notebook/{}/capabilities", admin.notebook_id);
    let team_grant = |key: &str| {
        json!({
            "permissionKey": key,
            "effect": "allow",
            "targetKind": "team",
            "targetId": null,
            "targetValue": null,
        })
    };

    let (_, body) = member.request("GET", &team_path, Value::Null).await;
    assert_eq!(
        body,
        json!({ "all": false, "grants": [team_grant("notebook.view")] })
    );
    let (_, body) = admin.request("GET", &team_path, Value::Null).await;
    assert_eq!(
        body,
        json!({ "all": true, "grants": [team_grant("team.manage")] })
    );

    let (_, body) = admin.request("GET", &notebook_path, Value::Null).await;
    assert_eq!(body, json!({ "all": true, "grants": [] }));
    publish(&admin, true).await;
    let (_, body) = member.request("GET", &notebook_path, Value::Null).await;
    assert_eq!(
        body,
        json!({ "all": false, "grants": [{
            "permissionKey": "notebook.view",
            "effect": "allow",
            "targetKind": "notebook",
            "targetId": admin.notebook_id,
            "targetValue": null,
        }] })
    );
}

/// Two admins, each with a role of their own.
async fn two_admins<'a>(first: &'a Owner, second: &Owner) -> (Team<'a>, Uuid, Uuid) {
    let team = first.team().await;
    let second_role = team.join(second, &["team.manage"]).await;
    let first_role = team.role(&["team.manage"]).await;
    first
        .sql(format!(
            "UPDATE team_members SET role_id = '{first_role}' \
             WHERE team_id = '{}' AND user_id = '{}'",
            team.id, first.user_id
        ))
        .await;
    (team, first_role, second_role)
}

#[tokio::test]
async fn two_admins_demoting_each_other_at_once_leave_one() {
    let Some((one, two)) = two_users().await else {
        return;
    };
    for round in 0..8 {
        let (team, role_one, role_two) = two_admins(&one, &two).await;
        let reader = team.role(&["notebook.view"]).await;
        let by_role = round % 2 == 0;
        let (path, demote_two, demote_one) = if by_role {
            (
                format!("/api/team/{}/roles", team.id),
                json!({ "id": role_two, "canManageTeam": false }),
                json!({ "id": role_one, "canManageTeam": false }),
            )
        } else {
            (
                format!("/api/team/{}/members", team.id),
                json!({ "userId": two.user_id, "roleId": reader }),
                json!({ "userId": one.user_id, "roleId": reader }),
            )
        };

        let (first, second) = tokio::join!(
            one.request("PATCH", &path, demote_two),
            two.request("PATCH", &path, demote_one),
        );

        assert!(
            team.allowed(&one, "team.manage").await || team.allowed(&two, "team.manage").await,
            "round {round}: {first:?} {second:?}"
        );
    }
}

#[tokio::test]
async fn a_refused_change_writes_nothing() {
    let Some((admin, member)) = two_users().await else {
        return;
    };
    let team = admin.team().await;
    let manager = team
        .join(
            &member,
            &["team.roles.edit_role_permissions", "team.remove_users"],
        )
        .await;
    let grants_path = format!("/api/team/{}/grants", team.id);
    let (_, before) = admin.request("GET", &grants_path, Value::Null).await;
    let admin_grant = before
        .as_array()
        .expect("grants")
        .iter()
        .find(|grant| grant["permissionKey"] == "team.manage")
        .expect("admin grant")
        .clone();
    let members_path = format!("/api/team/{}/members", team.id);
    let grant_id = admin_grant["id"].as_str().expect("id");

    for (method, path, body) in [
        ("DELETE", format!("{grants_path}/{grant_id}"), Value::Null),
        (
            "POST",
            grants_path.clone(),
            json!({
                "subjectKind": "role",
                "subjectId": admin_grant["subjectId"],
                "permissionKey": "team.manage",
                "targetKind": "team",
                "effect": "deny",
            }),
        ),
        (
            "PATCH",
            members_path.clone(),
            json!({ "userId": admin.user_id, "roleId": manager }),
        ),
        ("DELETE", members_path, json!(admin.user_id)),
    ] {
        let (status, answer) = member.request(method, &path, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{method} {path}: {answer}");
    }

    let by_id = |grants: &Value| {
        let mut ids: Vec<String> = grants
            .as_array()
            .expect("grants")
            .iter()
            .map(|grant| grant["id"].to_string())
            .collect();
        ids.sort();
        ids
    };
    let (_, after) = admin.request("GET", &grants_path, Value::Null).await;
    assert_eq!(by_id(&after), by_id(&before));
    assert!(team.allowed(&admin, "team.manage").await);
}
