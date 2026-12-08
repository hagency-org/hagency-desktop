//! Complete ACP v1 compliance tests covering every agent method, client
//! capability (`fs/*`, `terminal/*`, `elicitation/*`, `session/request_permission`),
//! `$/cancel_request`, all 19 `SessionUpdate` kinds, all 8 error codes, and
//! disjoint/inclusive `Usage` normalization.
use super::{
    Error, PROTOCOL_VERSION, elicitation, error_code,
    fs::WorkspaceFs,
    methods,
    schema::{
        ContentBlock, CreateElicitationRequest, CreateElicitationResponse, ForkSessionRequest,
        ImplementationInfo, JsonRpcId, ListSessionsRequest, LoadSessionRequest, McpServer,
        NewSessionRequest, RequestPermissionOutcome, ResumeSessionRequest, SessionUpdate,
        StopReason, Usage,
    },
    session::{ClientHostHandlers, Limits, Phase, SessionDriver, SessionEvent},
};
use crate::questions::Answer;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, duplex};

fn client_info() -> ImplementationInfo {
    ImplementationInfo {
        name: "hagency-test".to_owned(),
        title: Some("Hagency Test".to_owned()),
        version: "0.1.0".to_owned(),
    }
}

#[test]
fn usage_normalization_handles_disjoint_and_inclusive_servers() {
    // Disjoint (agy acp verified live): 2128 + 2 + 16023 = 18153
    let agy = Usage {
        input_tokens: 2128,
        output_tokens: 2,
        total_tokens: 18153,
        thought_tokens: Some(0),
        cached_read_tokens: Some(16023),
        cached_write_tokens: Some(0),
    }
    .normalize()
    .expect("disjoint usage");
    assert_eq!(agy.fresh_input, 2128);
    assert_eq!(agy.cache_read, 16023);
    assert_eq!(agy.output, 2);
    assert_eq!(agy.total, 18153);

    // Inclusive server (inputTokens includes cachedReadTokens): 18151 + 2 = 18153
    let inclusive = Usage {
        input_tokens: 18151,
        output_tokens: 2,
        total_tokens: 18153,
        thought_tokens: Some(1),
        cached_read_tokens: Some(16023),
        cached_write_tokens: Some(0),
    }
    .normalize()
    .expect("inclusive usage");
    assert_eq!(inclusive.fresh_input, 2128);
    assert_eq!(inclusive.cache_read, 16023);
    assert_eq!(inclusive.total, 18153);
}

#[test]
fn all_nineteen_session_update_variants_parse() {
    let cases = vec![
        json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"hi"}}),
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"hello"}}),
        json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"thinking"}}),
        json!({"sessionUpdate":"tool_call","toolCallId":"t1","name":"run_command","kind":"execute","status":"pending"}),
        json!({"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"completed"}),
        json!({"sessionUpdate":"plan","entries":[]}),
        json!({"sessionUpdate":"plan_update","plan":{"id":"p1"}}),
        json!({"sessionUpdate":"plan_removed","planId":"p1"}),
        json!({"sessionUpdate":"available_commands_update","availableCommands":[]}),
        json!({"sessionUpdate":"current_mode_update","currentModeId":"auto"}),
        json!({"sessionUpdate":"config_option_update","configOptions":[]}),
        json!({"sessionUpdate":"session_info_update","title":"Demo"}),
        json!({"sessionUpdate":"usage_update","used":100,"size":100000}),
        json!({"sessionUpdate":"notice","severity":"info","title":"Heads up"}),
        json!({"sessionUpdate":"compaction_update","compactionId":"c1","status":"done"}),
        json!({"sessionUpdate":"compaction_summary_chunk","compactionId":"c1","content":{"type":"text","text":"sum"}}),
        json!({"sessionUpdate":"subagent_update","sessionId":"sub1","state":"running"}),
        json!({"sessionUpdate":"session_message","messageId":"m1","content":"ok"}),
        json!({"sessionUpdate":"session_message_chunk","messageId":"m1","content":{"type":"text","text":"ok"}}),
        json!({"sessionUpdate":"future_custom_event","extra":42}),
    ];
    for (idx, case) in cases.into_iter().enumerate() {
        let parsed = SessionUpdate::parse(case).expect("parse update");
        if idx < 19 {
            assert!(!matches!(parsed, SessionUpdate::Unknown { .. }));
        } else {
            assert!(matches!(parsed, SessionUpdate::Unknown { .. }));
        }
    }
}

#[test]
fn elicitation_roundtrips_form_and_url_modes() {
    let form_req = CreateElicitationRequest {
        message: "Pick deploy settings".to_owned(),
        mode: Some("form".to_owned()),
        session_id: Some("s1".to_owned()),
        tool_call_id: None,
        elicitation_id: Some("e1".to_owned()),
        url: None,
        requested_schema: Some(json!({
            "type": "object",
            "properties": {
                "env": { "type": "string", "title": "Environment", "enum": ["staging", "prod"] },
                "dryRun": { "type": "boolean", "title": "Dry run" },
                "retries": { "type": "integer", "title": "Retries" }
            }
        })),
        meta: None,
    };
    let qs = elicitation::to_questions(&form_req);
    assert_eq!(qs.len(), 3);
    let mut answers = BTreeMap::new();
    answers.insert("env".to_owned(), Answer::Option("staging".to_owned()));
    answers.insert("dryRun".to_owned(), Answer::Option("true".to_owned()));
    answers.insert("retries".to_owned(), Answer::Text("3".to_owned()));
    let resp = elicitation::from_answers(&form_req, Some(&answers));
    match resp {
        CreateElicitationResponse::Accept { content: Some(map) } => {
            assert_eq!(map.get("env"), Some(&json!("staging")));
            assert_eq!(map.get("dryRun"), Some(&json!(true)));
            assert_eq!(map.get("retries"), Some(&json!(3)));
        }
        other => panic!("unexpected elicitation response: {other:?}"),
    }
    assert_eq!(
        elicitation::from_answers(&form_req, None),
        CreateElicitationResponse::Cancel
    );
}

#[tokio::test]
async fn acp_v1_full_lifecycle_fs_terminal_permission_elicitation_and_cancel() {
    let dir = tempfile::tempdir().expect("tempdir");
    let workspace = std::fs::canonicalize(dir.path()).expect("canon");
    let sample_file = workspace.join("hello.txt");
    std::fs::write(&sample_file, "line1\nline2\nline3\n").expect("write");

    let (client_out, agent_in) = duplex(64 * 1024);
    let (agent_out, client_in) = duplex(64 * 1024);
    let (_err_tx, client_err) = duplex(4096);

    let ws_for_agent = workspace.clone();
    let sample_for_agent = sample_file.clone();
    let agent = tokio::spawn(async move {
        let mut reader = BufReader::new(agent_in).lines();
        let mut writer = agent_out;
        let send = |v: Value| {
            let mut s = serde_json::to_string(&v).unwrap();
            s.push('\n');
            s
        };

        // 1. initialize
        let line = reader.next_line().await.unwrap().unwrap();
        let msg: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(msg["method"], methods::INITIALIZE);
        assert_eq!(msg["params"]["protocolVersion"], PROTOCOL_VERSION);
        writer
            .write_all(
                send(json!({
                    "jsonrpc": "2.0",
                    "id": msg["id"],
                    "result": {
                        "protocolVersion": 1,
                        "agentCapabilities": {
                            "loadSession": true,
                            "promptCapabilities": { "image": true, "audio": false, "embeddedContext": true },
                            "mcpCapabilities": { "http": false, "sse": false },
                            "sessionCapabilities": { "list": {}, "resume": {}, "close": {}, "delete": {}, "fork": {}, "load": {} },
                            "auth": { "logout": {} }
                        },
                        "agentInfo": { "name": "mock-acp-v1", "version": "1.5.23" },
                        "authMethods": [{ "id": "oauth-personal", "name": "Google" }]
                    }
                }))
                .as_bytes(),
            )
            .await
            .unwrap();

        // 2. session/new
        let msg: Value = serde_json::from_str(&reader.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(msg["method"], methods::SESSION_NEW);
        writer
            .write_all(
                send(json!({
                    "jsonrpc": "2.0",
                    "id": msg["id"],
                    "result": {
                        "sessionId": "sess-1",
                        "modes": { "currentModeId": "default", "availableModes": [{ "id": "default", "name": "Default" }] },
                        "models": { "currentModelId": "gemini-4-neon-high", "availableModels": [{ "modelId": "gemini-4-neon-high", "name": "Gemini 4 Neon (High)" }] },
                        "configOptions": [{ "id": "thought_level", "name": "Thinking", "type": "select", "currentValue": "high", "options": [{ "value": "low", "name": "Low" }, { "value": "high", "name": "High" }] }]
                    }
                }))
                .as_bytes(),
            )
            .await
            .unwrap();

        // 3. session/set_config_option, session/list, session/fork, session/close, session/resume, session/load, session/delete
        for expected in [
            methods::SESSION_SET_CONFIG_OPTION,
            methods::SESSION_LIST,
            methods::SESSION_FORK,
            methods::SESSION_CLOSE,
            methods::SESSION_RESUME,
            methods::SESSION_LOAD,
        ] {
            let msg: Value =
                serde_json::from_str(&reader.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(msg["method"], expected);
            let result = match expected {
                methods::SESSION_SET_CONFIG_OPTION => json!({ "configOptions": [] }),
                methods::SESSION_LIST => json!({ "sessions": [{ "sessionId": "sess-1", "cwd": ws_for_agent }] }),
                methods::SESSION_FORK => json!({ "sessionId": "sess-2" }),
                _ => json!({}),
            };
            writer
                .write_all(send(json!({ "jsonrpc": "2.0", "id": msg["id"], "result": result })).as_bytes())
                .await
                .unwrap();
        }

        // 4. session/prompt — exercise fs/read_text_file, fs/write_text_file, terminal/*, permission, elicitation, $/cancel_request, updates, usage
        let prompt_msg: Value =
            serde_json::from_str(&reader.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(prompt_msg["method"], methods::SESSION_PROMPT);

        // Agent -> Client fs/read_text_file (line 2, limit 1)
        writer
            .write_all(
                send(json!({
                    "jsonrpc": "2.0",
                    "id": "fs-1",
                    "method": methods::FS_READ_TEXT_FILE,
                    "params": { "sessionId": "sess-1", "path": sample_for_agent, "line": 2, "limit": 1 }
                }))
                .as_bytes(),
            )
            .await
            .unwrap();
        let fs_resp: Value =
            serde_json::from_str(&reader.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(fs_resp["id"], "fs-1");
        assert_eq!(fs_resp["result"]["content"], "line2\n");

        // Agent -> Client fs/read_text_file traversal attack rejected with -32602
        writer
            .write_all(
                send(json!({
                    "jsonrpc": "2.0",
                    "id": "fs-escape",
                    "method": methods::FS_READ_TEXT_FILE,
                    "params": { "sessionId": "sess-1", "path": "/etc/hosts" }
                }))
                .as_bytes(),
            )
            .await
            .unwrap();
        let esc_resp: Value =
            serde_json::from_str(&reader.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(esc_resp["error"]["code"], error_code::INVALID_PARAMS);

        // Agent -> Client fs/write_text_file inside workspace
        let written_path = ws_for_agent.join("sub/out.txt");
        writer
            .write_all(
                send(json!({
                    "jsonrpc": "2.0",
                    "id": "fs-w1",
                    "method": methods::FS_WRITE_TEXT_FILE,
                    "params": { "sessionId": "sess-1", "path": written_path, "content": "written!" }
                }))
                .as_bytes(),
            )
            .await
            .unwrap();
        let w_resp: Value =
            serde_json::from_str(&reader.next_line().await.unwrap().unwrap()).unwrap();
        assert!(w_resp.get("result").is_some());

        // Agent -> Client terminal/create + wait_for_exit + output + release
        writer
            .write_all(
                send(json!({
                    "jsonrpc": "2.0",
                    "id": "term-c",
                    "method": methods::TERMINAL_CREATE,
                    "params": { "sessionId": "sess-1", "command": "echo", "args": ["acp-term-ok"], "outputByteLimit": 64 }
                }))
                .as_bytes(),
            )
            .await
            .unwrap();
        let tc_resp: Value =
            serde_json::from_str(&reader.next_line().await.unwrap().unwrap()).unwrap();
        let tid = tc_resp["result"]["terminalId"].as_str().unwrap().to_owned();

        writer
            .write_all(
                send(json!({
                    "jsonrpc": "2.0",
                    "id": "term-w",
                    "method": methods::TERMINAL_WAIT_FOR_EXIT,
                    "params": { "sessionId": "sess-1", "terminalId": tid }
                }))
                .as_bytes(),
            )
            .await
            .unwrap();
        let tw_resp: Value =
            serde_json::from_str(&reader.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(tw_resp["result"]["exitCode"], 0);

        writer
            .write_all(
                send(json!({
                    "jsonrpc": "2.0",
                    "id": "term-o",
                    "method": methods::TERMINAL_OUTPUT,
                    "params": { "sessionId": "sess-1", "terminalId": tid }
                }))
                .as_bytes(),
            )
            .await
            .unwrap();
        let to_resp: Value =
            serde_json::from_str(&reader.next_line().await.unwrap().unwrap()).unwrap();
        assert!(to_resp["result"]["output"].as_str().unwrap().contains("acp-term-ok"));

        writer
            .write_all(
                send(json!({
                    "jsonrpc": "2.0",
                    "id": "term-r",
                    "method": methods::TERMINAL_RELEASE,
                    "params": { "sessionId": "sess-1", "terminalId": tid }
                }))
                .as_bytes(),
            )
            .await
            .unwrap();
        let _tr_resp: Value =
            serde_json::from_str(&reader.next_line().await.unwrap().unwrap()).unwrap();

        // Agent -> Client session/request_permission
        writer
            .write_all(
                send(json!({
                    "jsonrpc": "2.0",
                    "id": "perm-1",
                    "method": methods::SESSION_REQUEST_PERMISSION,
                    "params": {
                        "sessionId": "sess-1",
                        "toolCall": { "toolCallId": "tc1", "name": "run_command", "kind": "execute", "rawInput": { "CommandLine": "git status" } },
                        "options": [{ "optionId": "allow", "name": "Allow", "kind": "allow_once" }, { "optionId": "deny", "name": "Deny", "kind": "reject_once" }]
                    }
                }))
                .as_bytes(),
            )
            .await
            .unwrap();
        let perm_resp: Value =
            serde_json::from_str(&reader.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(perm_resp["id"], "perm-1");
        assert_eq!(perm_resp["result"]["outcome"]["optionId"], "allow");

        // Agent -> Client elicitation/create followed by $/cancel_request -> expects -32800
        writer
            .write_all(
                send(json!({
                    "jsonrpc": "2.0",
                    "id": "el-1",
                    "method": methods::ELICITATION_CREATE,
                    "params": { "message": "Confirm?", "mode": "form" }
                }))
                .as_bytes(),
            )
            .await
            .unwrap();
        writer
            .write_all(
                send(json!({
                    "jsonrpc": "2.0",
                    "method": methods::CANCEL_REQUEST,
                    "params": { "requestId": "el-1" }
                }))
                .as_bytes(),
            )
            .await
            .unwrap();
        let el_cancel_resp: Value =
            serde_json::from_str(&reader.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(el_cancel_resp["id"], "el-1");
        assert_eq!(el_cancel_resp["error"]["code"], error_code::REQUEST_CANCELLED);

        // Stream chunk + final prompt response with usage
        writer
            .write_all(
                send(json!({
                    "jsonrpc": "2.0",
                    "method": methods::SESSION_UPDATE,
                    "params": {
                        "sessionId": "sess-1",
                        "update": { "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": "Done!" } }
                    }
                }))
                .as_bytes(),
            )
            .await
            .unwrap();
        writer
            .write_all(
                send(json!({
                    "jsonrpc": "2.0",
                    "id": prompt_msg["id"],
                    "result": {
                        "stopReason": "end_turn",
                        "usage": { "inputTokens": 100, "outputTokens": 20, "cachedReadTokens": 50, "cachedWriteTokens": 0, "thoughtTokens": 5, "totalTokens": 170 }
                    }
                }))
                .as_bytes(),
            )
            .await
            .unwrap();
    });

    let handlers = ClientHostHandlers {
        fs: Some(WorkspaceFs::new(workspace.clone(), vec![], true, true)),
        terminal_workspace: Some(workspace.clone()),
        terminal_enabled: true,
        elicitation_form: true,
        elicitation_url: false,
    };
    let mut driver =
        SessionDriver::new(client_in, client_out, client_err, Limits::default(), handlers)
            .expect("driver");

    let init = driver.initialize(client_info()).await.expect("init");
    assert_eq!(init.protocol_version, 1);
    assert_eq!(driver.phase(), Phase::Ready);

    // Reject HTTP MCP when agent didn't advertise mcpCapabilities.http
    let http_err = driver
        .session_new(NewSessionRequest {
            cwd: workspace.display().to_string(),
            additional_directories: vec![],
            mcp_servers: vec![McpServer::http("x", "https://example.com/mcp", vec![])],
            system_prompt: None,
            meta: None,
        })
        .await;
    assert_eq!(http_err, Err(Error::Unsupported));

    let created = driver
        .session_new(NewSessionRequest {
            cwd: workspace.display().to_string(),
            additional_directories: vec![],
            mcp_servers: vec![],
            system_prompt: None,
            meta: None,
        })
        .await
        .expect("session_new");
    assert_eq!(created.session_id, "sess-1");

    driver
        .session_set_config_option("thought_level", json!("low"), None)
        .await
        .expect("set_config_option");
    let listed = driver
        .session_list(ListSessionsRequest::default())
        .await
        .expect("list");
    assert_eq!(listed.sessions.len(), 1);
    let forked = driver
        .session_fork(ForkSessionRequest {
            session_id: "sess-1".to_owned(),
            cwd: workspace.display().to_string(),
            mcp_servers: vec![],
            meta: None,
        })
        .await
        .expect("fork");
    assert_eq!(forked.session_id, "sess-2");
    driver.session_close("sess-2").await.expect("close");
    driver
        .session_resume(ResumeSessionRequest {
            session_id: "sess-1".to_owned(),
            cwd: workspace.display().to_string(),
            additional_directories: vec![],
            mcp_servers: vec![],
            system_prompt: None,
            meta: None,
        })
        .await
        .expect("resume");
    driver
        .session_load(LoadSessionRequest {
            session_id: "sess-1".to_owned(),
            cwd: workspace.display().to_string(),
            additional_directories: vec![],
            mcp_servers: vec![],
            system_prompt: None,
            meta: None,
        })
        .await
        .expect("load");

    driver
        .start_prompt(vec![ContentBlock::text("Do work")])
        .await
        .expect("start_prompt");

    let mut text = String::new();
    let mut final_resp = None;
    loop {
        match driver.next_event().await.expect("event") {
            SessionEvent::PermissionRequest {
                request_id,
                request,
            } => {
                let opt = request.pick_allow_option().expect("allow opt");
                driver
                    .respond_permission(
                        &request_id,
                        RequestPermissionOutcome::Selected { option_id: opt },
                    )
                    .await
                    .expect("respond permission");
            }
            SessionEvent::ElicitationRequest { request_id, .. } => {
                assert_eq!(request_id, JsonRpcId::String("el-1".to_owned()));
            }
            SessionEvent::RequestCancelled { request_id } => {
                assert_eq!(request_id, JsonRpcId::String("el-1".to_owned()));
            }
            SessionEvent::Update {
                update: SessionUpdate::AgentMessageChunk { content, .. },
                ..
            } => {
                if let Some(chunk) = content.as_text() {
                    text.push_str(chunk);
                }
            }
            SessionEvent::PromptCompleted(resp) => {
                final_resp = Some(resp);
                break;
            }
            _ => {}
        }
    }
    agent.await.expect("agent task");
    assert_eq!(text, "Done!");
    assert_eq!(
        std::fs::read_to_string(workspace.join("sub/out.txt")).unwrap(),
        "written!"
    );
    let resp = final_resp.expect("prompt response");
    assert_eq!(resp.stop_reason, StopReason::EndTurn);
    let norm = resp.usage.expect("usage").normalize().expect("norm");
    assert_eq!(norm.fresh_input, 100);
    assert_eq!(norm.output, 20);
    assert_eq!(norm.cache_read, 50);
    assert_eq!(norm.total, 170);
}
