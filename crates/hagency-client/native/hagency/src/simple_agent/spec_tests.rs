//! The Create agent dialog's choices (model, Thinking) reach the saved model
//! profile; callers that leave them out keep today's defaults.
use super::*;
use std::sync::Mutex;

struct Recorder(Mutex<Vec<Command>>);
impl CommandExecutor for Recorder {
    fn execute(&self, command: Command) -> CommandFuture<'_> {
        let reply = match &command {
            Command::Projects => json!({"projects":[{"id":"p1","spaceId":"!s:x","active":true}]}),
            Command::Agents => json!({"agents":[]}),
            Command::CreateAgent { .. } => json!({"creation":{"agent":{"id":"a1","puppetMxid":"@_hagency_agt_1:x"}},"commandState":"active"}),
            Command::RuntimeProvider { action: ProviderAction::UseLocal, runtime } if runtime == "antigravity" =>
                json!({"credentialRef":"antigravity-managed:shared-home:1"}),
            Command::RuntimeProvider { action: ProviderAction::Models, runtime } if runtime == "antigravity" =>
                json!({"models":[{"model":"gemini"}]}),
            Command::RuntimeProvider { action: ProviderAction::UseLocal, runtime } if runtime == "octos" =>
                json!({"credentialRef":"octos-managed:shared-home:1"}),
            Command::RuntimeProvider { action: ProviderAction::Models, runtime } if runtime == "octos" =>
                json!({"models":[
                    {"id":"coding","model":"gpt-5.4","displayName":"coding · gpt-5.4","credentialRef":"octos-managed:shared-home:1:coding"},
                    {"id":"review","model":"gpt-5.4","displayName":"review · gpt-5.4","credentialRef":"octos-managed:shared-home:1:review"}
                ]}),
            Command::RuntimeProvider { action: ProviderAction::UseLocal, .. } => json!({"credentialRef":"claude-managed:1"}),
            Command::RuntimeProvider { action: ProviderAction::Models, .. } => json!({"models":[{"model":"sonnet"},{"model":"opus"}]}),
            Command::Local { action: LocalAction::AgentModel, .. } => json!({"modelProfile":null}),
            Command::Local { action: LocalAction::AgentPolicy, .. } => json!({"policy":{"revision":1,"policy":{"requests":"AskOwner"}}}),
            Command::EnsureAgentOwnerDirect { .. } => json!({"ownerDirect":{"roomId":"!dm:x"}}),
            _ => json!({}),
        };
        self.0.lock().unwrap().push(command);
        Box::pin(async move { Ok(reply) })
    }
}
fn spec(model: Option<&str>, effort: Option<&str>) -> SimpleAgentSpec {
    SimpleAgentSpec { name: "ann-claude".into(), runtime: Runtime::Claude, model: model.map(str::to_owned), credential_ref: None, workspace_root: None, reservation: 0, daily_budget: DAILY_TOKEN_BUDGET, high_risk: HIGH_RISK_ASK_OWNER, reasoning_effort: effort.map(str::to_owned) }
}
async fn saved_profile(spec: &SimpleAgentSpec) -> Value {
    let recorder = Recorder(Mutex::new(vec![]));
    create_simple_agent(&recorder, spec).await.unwrap();
    let log = recorder.0.lock().unwrap();
    log.iter().find_map(|command| match command {
        Command::Local { action: LocalAction::SaveAgentModel, input: Some(input), .. } => Some(input["profile"].clone()),
        _ => None,
    }).expect("model profile saved")
}

#[tokio::test]
async fn chosen_model_and_thinking_reach_the_profile() {
    let profile = saved_profile(&spec(Some("opus"), Some("high"))).await;
    assert_eq!(profile["model"], "opus");
    assert_eq!(profile["reasoning_effort"], "high");
    assert_eq!(profile["credential_ref"], "claude-managed:1");
}
#[tokio::test]
async fn callers_without_choices_keep_first_model_and_medium() {
    let profile = saved_profile(&spec(None, None)).await;
    assert_eq!(profile["model"], "sonnet");
    assert_eq!(profile["reasoning_effort"], DEFAULT_REASONING_EFFORT);
}
#[test]
fn provider_commands_follow_the_runtime() {
    assert!(matches!(provider_command(&Runtime::Codex, ProviderAction::Models), Some(Command::Provider { action: ProviderAction::Models })));
    assert!(matches!(provider_command(&Runtime::Claude, ProviderAction::Status), Some(Command::RuntimeProvider { runtime, .. }) if runtime == "claude"));
    assert!(matches!(provider_command(&Runtime::Octos, ProviderAction::Models), Some(Command::RuntimeProvider { runtime, .. }) if runtime == "octos"));
    assert!(provider_command(&Runtime::OpenAiCompatible { endpoint: "http://x".into() }, ProviderAction::Models).is_none());
}

#[tokio::test]
async fn antigravity_connects_and_saves_its_own_model_and_credential() {
    let mut chosen = spec(Some("gemini"), Some("none"));
    chosen.runtime = "agy".parse().unwrap();
    assert_eq!(chosen.runtime, Runtime::Antigravity);
    assert_eq!(serde_json::to_value(&chosen.runtime).unwrap(), "antigravity");
    let profile = saved_profile(&chosen).await;
    assert_eq!(profile["credential_ref"], "antigravity-managed:shared-home:1");
    assert_eq!(profile["model"], "gemini");
    assert_eq!(profile["reasoning_effort"], "none");

    let recorder = Recorder(Mutex::new(vec![]));
    let error = connect_provider(&recorder, &chosen.runtime, Some("removed"), None).await.unwrap_err();
    assert_eq!(error.code, "provider_model_changed");
}

#[tokio::test]
async fn octos_selects_distinct_profile_credential_ref_and_fails_closed_when_stale() {
    let mut chosen = spec(Some("gpt-5.4"), Some("none"));
    chosen.runtime = "octos".parse().unwrap();
    chosen.credential_ref = Some("octos-managed:shared-home:1:review".into());
    assert_eq!(chosen.runtime, Runtime::Octos);
    assert_eq!(serde_json::to_value(&chosen.runtime).unwrap(), "octos");

    // Two profiles share model "gpt-5.4": selecting the second by credential_ref
    // saves that exact profile reference, never the bare home ref or first profile.
    let profile = saved_profile(&chosen).await;
    assert_eq!(profile["credential_ref"], "octos-managed:shared-home:1:review");
    assert_eq!(profile["model"], "gpt-5.4");
    assert_eq!(profile["reasoning_effort"], "none");

    // Without credential_ref, selecting by model still prefers the row's profile
    // credentialRef over the bare UseLocal home reference.
    let recorder = Recorder(Mutex::new(vec![]));
    let (model, cred) = connect_provider(&recorder, &Runtime::Octos, Some("gpt-5.4"), None).await.unwrap();
    assert_eq!(model, "gpt-5.4");
    assert_eq!(cred, "octos-managed:shared-home:1:coding");

    // A stale credential_ref or missing model fails closed with provider_model_changed.
    let err_ref = connect_provider(
        &recorder,
        &Runtime::Octos,
        Some("gpt-5.4"),
        Some("octos-managed:shared-home:1:deleted"),
    )
    .await
    .unwrap_err();
    assert_eq!(err_ref.code, "provider_model_changed");

    let err_model = connect_provider(&recorder, &Runtime::Octos, Some("removed"), None)
        .await
        .unwrap_err();
    assert_eq!(err_model.code, "provider_model_changed");
}
