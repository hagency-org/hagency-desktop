//! Exercise the actual SDK requests and journal against a loopback homeserver.
//! Only the final Hagency adoption command is replaced by a fixture.
use super::*;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path, path_regex},
};

const OWNER: &str = "@alice:example.org";
const SERVICE: &str = "@_hagency_service:example.org";
const ROOM: &str = "!opaque";
const DISCOVERY: &str = "/hagency/api/v1/discovery";

fn config() -> CreateRoomConfig {
    CreateRoomConfig {
        name: "Sprint".into(),
        parent: Some("!parent:example.org".try_into().unwrap()),
        ..Default::default()
    }
}

async fn discovery(server: &MockServer, name: &str, service: Value) {
    let body = json!({
        "product":"hagency-server","version":"1.0.0","protocolVersion":3,
        "capabilities":["pasion-oauth","owner-agent-appservice-v1","global-agent-identity-v2",
            "execution-device-v1","owner-direct-v1"],
        "homeserver":format!("{}/",server.uri()),"issuer":format!("{}/auth/",server.uri()),
        "serverName":name,"serviceMxid":service
    });
    Mock::given(method("GET"))
        .and(path(DISCOVERY))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server)
        .await;
}

// Restoring the SDK session can also start unrelated key and account requests.
async fn room_requests(server: &MockServer) -> Vec<wiremock::Request> {
    server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|request| {
            let path = request.url.path();
            path == DISCOVERY || path.ends_with("/createRoom") || path.contains("/rooms/")
        })
        .collect()
}

async fn create_endpoint(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path_regex(".*/createRoom$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"room_id":ROOM})))
        .mount(server)
        .await;
}

fn state(creator: &str, membership: &str, service_level: u8) -> Vec<Value> {
    let mut events = vec![
        json!({"type":"m.room.create","state_key":"","sender":creator,"content":{"room_version":"12"}}),
        json!({"type":"m.room.name","state_key":"","content":{"name":"Sprint"}}),
        json!({"type":"m.room.join_rules","state_key":"","content":{"join_rule":"invite"}}),
        json!({"type":"m.room.member","state_key":OWNER,"content":{"membership":"join"}}),
        json!({"type":"m.room.power_levels","state_key":"","content":{"invite":50,"users":{(SERVICE):service_level}}}),
    ];
    if !membership.is_empty() {
        events.push(json!({"type":"m.room.member","state_key":SERVICE,"content":{"membership":membership}}));
    }
    events
}

async fn finish(client: &Client, config: &CreateRoomConfig) -> Result<()> {
    let room: OwnedRoomId = ROOM.try_into()?;
    assert!(room.server_name().is_none());
    project_service::finish(client, &room, config, "p".into(), |command| async move {
        let crate::hagency::model::Command::AdoptRoom { project_id, room_id } = command else {
            panic!("only AdoptRoom is permitted")
        };
        assert_eq!(project_id, "p");
        assert_eq!(room_id, ROOM);
        Ok(json!({"room":{"projectId":project_id,"roomId":room_id,"active":true}}))
    })
    .await
}

#[test]
fn project_room_invitation_and_legacy_recovery_over_http() {
    // Isolate the current SDK session from other UI tests.
    const NAME: &str =
        "home::creation_journal::project_tests::project_room_invitation_and_legacy_recovery_over_http";
    if std::env::var_os("HAGENCY_PROJECT_ROOM_CHILD").is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME, "--test-threads=1", "--nocapture"])
            .env("HAGENCY_PROJECT_ROOM_CHILD", "1")
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let server = MockServer::start().await;
        let client = Client::builder()
            .homeserver_url(server.uri())
            .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11])
            .build()
            .await
            .unwrap();
        client
            .matrix_auth()
            .restore_session(
                serde_json::from_value(json!({
                    "access_token":"fixture","user_id":OWNER,"device_id":"CREATION"
                }))
                .unwrap(),
                Default::default(),
            )
            .await
            .unwrap();
        crate::sliding_sync::test_set_current_client(Some(client.clone()));
        let root = tempfile::tempdir().unwrap();
        let mut journal = Journal::for_client(&client).unwrap();
        journal.root = root.path().join("private/journal");
        preflight_and_create(&client, &server, &journal).await;
        excluded_rooms(&client, &server, &journal).await;
        recovery(&client, &server, &journal).await;
        crate::sliding_sync::test_set_current_client(None);
    });
}

async fn preflight_and_create(client: &Client, server: &MockServer, journal: &Journal) {
    for (name, id) in [
        ("", Value::Null), // discovery endpoint absent (HTTP 404)
        ("example.org", Value::Null),
        ("example.org", json!("@_hagency_service:other.org")),
        ("invalid server", json!("@_hagency_service:invalid server")),
    ] {
        server.reset().await;
        if !name.is_empty() {
            discovery(server, name, id).await;
        }
        assert!(
            create_in(client, config(), false, Some("p".into()), None, journal)
                .await
                .is_err()
        );
        assert!(!journal.root.join("current.json").exists());
        let requests = room_requests(server).await;
        assert_eq!(requests.len(), 1, "discovery only for {name}");
        assert_eq!(requests[0].url.path(), DISCOVERY);
    }
    server.reset().await;
    discovery(server, "example.org", json!(SERVICE)).await;
    create_endpoint(server).await;
    let intent = create_in(client, config(), false, Some("p".into()), None, journal)
        .await
        .unwrap();
    assert_eq!(intent.room.as_deref().unwrap().as_str(), ROOM);
    let mut events = state(OWNER, "invite", 0);
    events.push(json!({"type":MARKER,"state_key":"","sender":OWNER,"content":intent.marker()}));
    Mock::given(method("GET"))
        .and(path_regex(".*/rooms/.*/state$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(events))
        .mount(server)
        .await;
    finish(client, &intent.config).await.unwrap();
    let original = recover_in(client, &intent, "", journal).await.unwrap();
    assert_eq!(original.operation, intent.operation);
    finish(client, &original.config).await.unwrap();
    let requests = room_requests(server).await;
    let posts: Vec<_> = requests.iter().filter(|r| r.method.as_str() == "POST").collect();
    assert_eq!(posts.len(), 1);
    assert!(posts[0].url.path().ends_with("/createRoom"));
    let body: Value = serde_json::from_slice(&posts[0].body).unwrap();
    assert_eq!(body["invite"], json!([SERVICE]));
    assert!(body.get("power_level_content_override").is_none());
    assert!(body.get("power_levels_content_override").is_none());
    assert_eq!(body["initial_state"][0]["content"], intent.marker());
    journal.completed(intent.operation).await.unwrap();
}

async fn excluded_rooms(client: &Client, server: &MockServer, journal: &Journal) {
    for (room, project, federated) in [
        (config(), None, false),
        (
            CreateRoomConfig {
                parent: None,
                ..config()
            },
            None,
            false,
        ),
        (
            CreateRoomConfig {
                space: true,
                ..config()
            },
            None,
            false,
        ),
        (
            CreateRoomConfig {
                encrypted: true,
                ..config()
            },
            Some("p"),
            false,
        ),
        (config(), Some("p"), true),
    ] {
        server.reset().await;
        create_endpoint(server).await;
        if federated {
            discovery(server, "other.org", json!("@_hagency_service:other.org")).await;
        }
        let intent = create_in(client, room, false, project.map(str::to_owned), None, journal)
            .await
            .unwrap();
        let requests = room_requests(server).await;
        assert_eq!(requests.len(), if federated { 2 } else { 1 });
        let body: Value = serde_json::from_slice(&requests.last().unwrap().body).unwrap();
        assert!(body["invite"].is_null() || body["invite"] == json!([]));
        assert!(body.get("power_level_content_override").is_none());
        if intent.config.encrypted {
            finish(client, &intent.config).await.unwrap();
            assert_eq!(room_requests(server).await.len(), 1);
        }
        journal.completed(intent.operation).await.unwrap();
    }

    // A linked room encrypted after creation is also excluded. This path
    // reads server state and must not even require discovery to be available.
    server.reset().await;
    let mut events = state(OWNER, "", 50);
    events.push(
        json!({"type":"m.room.encryption","state_key":"","content":{"algorithm":"m.megolm.v1.aes-sha2"}}),
    );
    Mock::given(method("GET"))
        .and(path_regex(".*/rooms/.*/state$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(events))
        .mount(server)
        .await;
    finish(client, &config()).await.unwrap();
    let requests = room_requests(server).await;
    assert_eq!(requests.len(), 1);
    assert!(requests[0].url.path().ends_with("/state"));
}

async fn recovery(client: &Client, server: &MockServer, journal: &Journal) {
    // A record from before service discovery contains neither the service nor
    // an invitation flag. Match its original marker byte-for-byte.
    let old = journal.begin(config(), false, Some("p".into())).await.unwrap();
    let bytes = br#"[{"name":"Sprint","topic":"","public":false,"encrypted":false,"space":false,"parent":"!parent:example.org"},false,"p"]"#;
    assert_eq!(old.marker()["intent"], blake3::hash(bytes).to_hex().to_string());
    for (creator, membership, power, expected, invites) in [
        (OWNER, "invite", 0, None, 0),
        (OWNER, "join", 0, None, 0),
        (OWNER, "ban", 0, Some("agent_service_banned"), 0),
        (OWNER, "", 0, Some("agent_service_invite_permission_required"), 0),
        ("@bob:example.org", "", 50, Some("matrix_permission_denied"), 0),
        ("@bob:other.org", "", 50, None, 0),
        (OWNER, "", 50, None, 1),
    ] {
        server.reset().await;
        discovery(server, "example.org", json!(SERVICE)).await;
        let mut events = state(creator, membership, power);
        events.push(json!({"type":MARKER,"state_key":"","sender":OWNER,"content":old.marker()}));
        let current = std::sync::Arc::new(std::sync::Mutex::new(events));
        let get = current.clone();
        Mock::given(method("GET"))
            .and(path_regex(".*/rooms/.*/state$"))
            .respond_with(move |_: &wiremock::Request| {
                ResponseTemplate::new(200).set_body_json(get.lock().unwrap().clone())
            })
            .mount(server)
            .await;
        Mock::given(method("POST"))
            .and(path_regex(".*/rooms/.*/invite$"))
            .respond_with(move |_: &wiremock::Request| {
                current.lock().unwrap().push(
                    json!({"type":"m.room.member","state_key":SERVICE,"content":{"membership":"invite"}}),
                );
                ResponseTemplate::new(200).set_body_json(json!({}))
            })
            .mount(server)
            .await;
        if creator == OWNER {
            let saved = journal.pending().await.unwrap().unwrap();
            assert_eq!(
                recover_in(client, &saved, ROOM, journal).await.unwrap().operation,
                old.operation
            );
        }
        for _ in 0..2 {
            let result = finish(client, &old.config).await;
            assert_eq!(result.err().map(|e| e.to_string()).as_deref(), expected);
        }
        let requests = room_requests(server).await;
        let writes: Vec<_> = requests.iter().filter(|r| r.method.as_str() != "GET").collect();
        assert_eq!(writes.len(), invites);
        for request in writes {
            assert!(request.url.path().ends_with("/invite"));
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            assert_eq!(body["user_id"], SERVICE);
        }
    }

    // Permissions may change between the snapshot and the single invite.
    server.reset().await;
    discovery(server, "example.org", json!(SERVICE)).await;
    Mock::given(method("GET"))
        .and(path_regex(".*/rooms/.*/state$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(state(OWNER, "", 50)))
        .mount(server)
        .await;
    Mock::given(method("POST"))
        .and(path_regex(".*/rooms/.*/invite$"))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({
            "errcode":"M_FORBIDDEN","error":"denied"
        })))
        .mount(server)
        .await;
    assert_eq!(
        finish(client, &old.config).await.unwrap_err().to_string(),
        "matrix_permission_denied"
    );
    let requests = room_requests(server).await;
    let writes: Vec<_> = requests.iter().filter(|r| r.method.as_str() != "GET").collect();
    assert_eq!(writes.len(), 1);
    assert!(writes[0].url.path().ends_with("/invite"));
}
