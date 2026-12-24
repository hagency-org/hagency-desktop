use super::*;
use crate::hagency::quick_setup::default_spec;
use serde_json::json;

fn claude_models() -> Value {
    json!({"models":[
        {"model":"sonnet","displayName":"Claude Sonnet","defaultReasoningEffort":"medium","supportedReasoningEfforts":[{"reasoningEffort":"medium"},{"reasoningEffort":"low"},{"reasoningEffort":"high"}]},
        {"model":"opus","displayName":"Claude Opus","defaultReasoningEffort":"medium","supportedReasoningEfforts":[{"reasoningEffort":"medium"},{"reasoningEffort":"high"},{"reasoningEffort":"max"}]}]})
}
fn codex_models() -> Value {
    json!({"models":[
        {"model":"gpt-mini","displayName":"","supportedReasoningEfforts":[{"reasoningEffort":"low"}]},
        {"model":"gpt-6.1","displayName":"GPT-6.1","isDefault":true,"defaultReasoningEffort":"medium","supportedReasoningEfforts":[{"reasoningEffort":"medium"},{"reasoningEffort":"high"}]}]})
}
fn ready(claude: Option<Value>, codex: Option<Value>) -> DialogState {
    let mut state = DialogState::new(|runtime| default_name("ann", runtime));
    let probe = |reply: Option<Value>| Some(reply.map(|r| parse_models(&r)).ok_or_else(|| "local_provider_not_signed_in".to_owned()));
    state.probes = [probe(claude), probe(codex), probe(None), probe(None)];
    state
}

#[test]
fn provider_default_model_comes_first_and_labels_fall_back_to_the_id() {
    let models = parse_models(&codex_models());
    assert_eq!(models.iter().map(|m| m.model.as_str()).collect::<Vec<_>>(), ["gpt-6.1", "gpt-mini"]);
    assert_eq!(models[1].label, "gpt-mini");
    assert!(parse_models(&json!({})).is_empty());
}
#[test]
fn defaults_are_claude_first_model_and_medium() {
    let spec = ready(Some(claude_models()), Some(codex_models())).spec(default_spec).unwrap();
    assert_eq!(spec.name, "ann-claude");
    assert_eq!(spec.runtime, Runtime::Claude);
    assert_eq!(spec.model.as_deref(), Some("sonnet"));
    assert_eq!(spec.reasoning_effort.as_deref(), Some("medium"));
    // One-click policy defaults are kept.
    assert_eq!(spec.high_risk, ::hagency::simple_agent::HIGH_RISK_ASK_OWNER);
}
#[test]
fn only_harnesses_with_models_are_offered() {
    let state = ready(None, Some(codex_models()));
    assert_eq!(state.available(), vec![1]);
    let spec = state.spec(default_spec).unwrap();
    assert_eq!(spec.runtime, Runtime::Codex);
    assert_eq!(spec.model.as_deref(), Some("gpt-6.1"));
    let none = ready(None, None);
    assert!(none.available().is_empty() && !none.checking());
    assert!(none.spec(default_spec).is_err());
}
#[test]
fn chosen_model_and_thinking_map_to_the_profile() {
    let mut state = ready(Some(claude_models()), Some(codex_models()));
    state.model = 1;
    state.thinking = 2;
    let spec = state.spec(default_spec).unwrap();
    assert_eq!(spec.model.as_deref(), Some("opus"));
    assert_eq!(spec.reasoning_effort.as_deref(), Some("high"));
}
#[test]
fn unsupported_thinking_falls_back_to_the_model_default() {
    let models = parse_models(&claude_models());
    assert_eq!(effort_for(&models[1], "low"), "medium");
    let codex = parse_models(&codex_models());
    assert_eq!(effort_for(&codex[0], "low"), "medium");
    assert_eq!(effort_for(&codex[1], "high"), "low"); // no default listed: first offered
    let open = ModelChoice { model: "m".into(), label: "m".into(), credential_ref: None, efforts: vec![], default_effort: String::new() };
    assert_eq!(effort_for(&open, "high"), "high");
}
#[test]
fn names_follow_the_server_rule() {
    assert_eq!(validate_name("  ann-claude ").unwrap(), "ann-claude");
    assert!(validate_name("   ").is_err());
    assert!(validate_name(&"a".repeat(65)).is_err());
    assert!(validate_name(&"界".repeat(64)).is_ok());
    assert!(validate_name("two\nlines").is_err());
    let mut state = ready(Some(claude_models()), None);
    state.name = String::new();
    assert!(state.spec(default_spec).is_err());
}
#[test]
fn checking_until_every_probe_answers() {
    let mut state = DialogState::new(|runtime| default_name("ann", runtime));
    assert!(state.checking());
    state.probes[0] = Some(Ok(parse_models(&claude_models())));
    assert!(state.checking());
    assert_eq!(state.available(), vec![0]);
}
#[test]
fn default_names_follow_the_harness() {
    assert_eq!(default_name("ben", &Runtime::Codex), "ben-codex");
    assert_eq!(THINKING[DialogState::new(|_| String::new()).thinking], ::hagency::simple_agent::DEFAULT_REASONING_EFFORT);
}

/// Before the owner edits it, the name follows the harness the dialog shows:
/// when only Codex answers, or Claude answers later, or the owner picks one.
#[test]
fn the_default_name_follows_the_detected_harness_until_edited() {
    let probe = |reply: Value| Some(Ok(parse_models(&reply)));
    let mut state = DialogState::new(|runtime| default_name("ann", runtime));
    assert_eq!(state.name, "ann-claude");

    let before = state.name_runtime();
    state.probes[1] = probe(codex_models());
    assert!(state.harness_changed("ann", &before), "Codex is the only harness shown");
    assert_eq!(state.name, "ann-codex");

    let before = state.name_runtime();
    state.probes[0] = probe(claude_models());
    assert!(state.harness_changed("ann", &before), "Claude answered and is shown first");
    assert_eq!(state.name, "ann-claude");

    let before = state.name_runtime();
    state.harness = 1;
    assert!(state.harness_changed("ann", &before));
    assert_eq!(state.name, "ann-codex");

    state.name = "helper".into();
    let before = state.name_runtime();
    state.harness = 0;
    assert!(!state.harness_changed("ann", &before));
    assert_eq!(state.name, "helper", "a typed name is kept");
}

#[test]
fn failures_name_the_step_and_say_what_to_do() {
    let message = failure_message("start-service", "invalid_arguments");
    assert!(message.contains("\"start-service\"") && message.contains("invalid_arguments") && message.contains("malformed"), "{message}");
    assert!(failure_message("models", "zzz").contains("Try again"));
}

/// An unconfirmed policy save points the owner at the unfinished request
/// (the save's receipt recovery) instead of suggesting a blind retry.
#[test]
fn an_unconfirmed_policy_save_says_where_to_check_it() {
    let message = failure_message("save-policy", "agent_policy_recovery_required");
    assert!(message.contains("\"save-policy\"") && message.contains("agent_policy_recovery_required"), "{message}");
    assert!(!message.contains("Try again; the Agent may already exist"), "{message}");
    assert!(message.contains(crate::host::hagency::errors::message("agent_policy_recovery_required").unwrap()), "{message}");
}

/// Creation cannot be called back, and each run uses a fresh idempotency key.
/// A closed `Modal` passes no actions to its content, so a creation's result
/// would be lost if Close went through while it runs: Close waits for it, and
/// a second Open (the first-run check) neither wipes a running creation nor
/// what the owner typed in an open dialog.
#[test]
fn closing_or_reopening_while_creating_keeps_the_running_creation() {
    assert!(!dialog::close_allowed(true), "a running creation keeps the dialog open");
    assert!(dialog::close_allowed(false));
    assert!(!dialog::open_resets(true, true), "reopening shows the running creation");
    assert!(!dialog::open_resets(false, true), "an Open of the dialog on screen keeps the form");
    assert!(dialog::open_resets(false, false));
}

/// The default name is the first free one among the owner's Agents, and
/// arriving names never replace a name the owner typed.
#[test]
fn the_default_name_avoids_the_owners_agents() {
    let taken = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
    assert_eq!(free_name("ann-claude", &taken(&[])), "ann-claude");
    assert_eq!(free_name("ann-claude", &taken(&["ann-claude"])), "ann-claude-2");
    assert_eq!(free_name("ann-claude", &taken(&["ann-claude", "ann-claude-2"])), "ann-claude-3");
    let listed = json!({"agents":[
        {"displayName":"ann-claude","state":"active"},
        {"displayName":"ann-codex","state":"retired"},
        {"displayName":"old","state":"suspended"}]});
    assert_eq!(taken_names(&listed), taken(&["ann-claude", "old"]));

    let mut state = ready(Some(claude_models()), Some(codex_models()));
    assert!(state.names_listed("ann", taken_names(&listed)));
    assert_eq!(state.name, "ann-claude-2");
    assert_eq!(state.default_for("ann", &Runtime::Codex), "ann-codex", "a retired Agent's name is free");

    let mut typed = ready(Some(claude_models()), Some(codex_models()));
    typed.name = "helper".into();
    assert!(!typed.names_listed("ann", taken_names(&listed)));
    assert_eq!(typed.name, "helper");
}

#[test]
fn a_taken_name_says_what_to_do() {
    for code in ["agent_name_taken", "agent_on_another_device"] {
        let message = failure_message("agents", code);
        assert!(message.contains(code) && !message.contains("may already exist"), "{message}");
    }
}

#[test]
fn model_probe_preserves_account_errors_and_never_exposes_raw_details() {
    let mut state = ready(None, None);
    assert_eq!(state.unavailable().0, "No Claude Code, Codex, Octos or Antigravity login found");
    for code in ["native_resume_revoked", "native_resume_missing"] {
        for index in 0..HARNESSES.len() {
            let mut denied = ready(None, None);
            denied.probes[index] = Some(Err(code.into()));
            assert_eq!(denied.unavailable().0, "Hagency authorization required");
            assert_eq!(denied.spec(default_spec).err(), Some(denied.unavailable().1));
        }
    }
    state.probes[1] = Some(Err("matrix_authorization_required".into()));
    assert_eq!(state.unavailable().0, "Matrix sign-in required");
    state.probes[1] = Some(Err("matrix_authorization_unavailable".into()));
    assert_eq!(state.unavailable().0, "Cannot verify Hagency access");
    state.probes[1] = Some(Err("private detail".into()));
    assert_eq!(state.unavailable().0, "No models available");
    assert!(!state.unavailable().1.contains("private detail"));
    state.probes = [
        Some(Err("claude_binary_unavailable".into())),
        Some(Err("codex_binary_unavailable".into())),
        Some(Err("octos_binary_unavailable".into())),
        Some(Err("antigravity_binary_unavailable".into())),
    ];
    assert_eq!(state.unavailable().0, "Local tools unavailable");
    state.probes[1] = Some(probe_models(&json!({"models":[]})));
    assert_eq!(state.unavailable().0, "No models available");
    state.probes[1] = Some(probe_models(&json!({"state":"signed_out","models":[{"model":"cached"}]})));
    assert_eq!(state.unavailable().0, "No Claude Code, Codex, Octos or Antigravity login found");
    state.probes[1] = Some(probe_models(&codex_models()));
    assert_eq!(state.runtime(), Some(Runtime::Codex));
}

#[test]
fn antigravity_preserves_the_selected_model_and_effort_across_late_probes() {
    let mut state = DialogState::new(|r| default_name("ann", r));
    let before = state.name_runtime();
    let reply = json!({"runtime":"antigravity","models":[
        {"model":"fast","supportedReasoningEfforts":[{"reasoningEffort":"none"}]},
        {"model":"pro","isDefault":true,"defaultReasoningEffort":"high",
         "supportedReasoningEfforts":[{"reasoningEffort":"low"},{"reasoningEffort":"high"},{"reasoningEffort":"max"}]}
    ]});
    state.record_probe(3, probe_models(&reply));
    assert!(state.harness_changed("ann", &before));
    assert_eq!(state.name, "ann-antigravity");
    assert_eq!(state.efforts(), vec!["low", "high", "max"]);
    assert_eq!(state.thinking, 1);
    state.thinking = 2;
    state.record_probe(2, Err("octos_binary_unavailable".into()));
    state.record_probe(1, probe_models(&codex_models()));
    state.record_probe(0, probe_models(&claude_models()));
    assert!(!state.checking());
    assert_eq!(state.available(), vec![0, 1, 3]);
    let spec = state.spec(default_spec).unwrap();
    assert_eq!(spec.runtime, Runtime::Antigravity);
    assert_eq!(spec.model.as_deref(), Some("pro"));
    assert_eq!(spec.reasoning_effort.as_deref(), Some("max"));
    state.model = 1;
    state.reset_thinking();
    assert_eq!(state.efforts(), vec!["none"]);
    assert_eq!(state.spec(default_spec).unwrap().reasoning_effort.as_deref(), Some("none"));
}

#[test]
fn signed_out_antigravity_does_not_hide_usable_codex() {
    let mut state = ready(None, Some(codex_models()));
    let reply = json!({"runtime":"antigravity","authenticated":false,"models":[]});
    state.record_probe(3, probe_models(&reply));
    assert_eq!(state.available(), vec![1]);
    assert_eq!(state.runtime(), Some(Runtime::Codex));
    state.record_probe(1, Err("codex_binary_unavailable".into()));
    assert!(state.unavailable().1.contains("agy login"));
}

#[test]
fn octos_multiple_profiles_preserve_distinct_labels_and_credential_refs() {
    let mut state = DialogState::new(|r| default_name("ann", r));
    let before = state.name_runtime();
    let reply = json!({"runtime":"octos","authenticated":true,"models":[
        {"id":"coding","model":"claude-sonnet-4-6","displayName":"coding · claude-sonnet-4-6",
         "credentialRef":"octos-managed:shared-home:abc:coding",
         "defaultReasoningEffort":"none","supportedReasoningEfforts":[{"reasoningEffort":"none"}]},
        {"id":"default","model":"claude-sonnet-4-6","displayName":"default · claude-sonnet-4-6",
         "isDefault":true,"credentialRef":"octos-managed:shared-home:abc:default",
         "defaultReasoningEffort":"none","supportedReasoningEfforts":[{"reasoningEffort":"none"}]}
    ]});
    state.record_probe(2, probe_models(&reply));
    assert!(state.harness_changed("ann", &before));
    assert_eq!(state.name, "ann-octos");
    assert_eq!(state.runtime(), Some(Runtime::Octos));
    assert_eq!(state.efforts(), vec!["none"]);
    assert_eq!(state.models().len(), 2);
    assert_eq!(state.models()[0].label, "default · claude-sonnet-4-6");
    assert_eq!(state.models()[1].label, "coding · claude-sonnet-4-6");

    let first_spec = state.spec(default_spec).unwrap();
    assert_eq!(first_spec.runtime, Runtime::Octos);
    assert_eq!(first_spec.model.as_deref(), Some("claude-sonnet-4-6"));
    assert_eq!(first_spec.credential_ref.as_deref(), Some("octos-managed:shared-home:abc:default"));
    assert_eq!(first_spec.reasoning_effort.as_deref(), Some("none"));

    state.model = 1;
    state.reset_thinking();
    let second_spec = state.spec(default_spec).unwrap();
    assert_eq!(second_spec.runtime, Runtime::Octos);
    assert_eq!(second_spec.model.as_deref(), Some("claude-sonnet-4-6"));
    assert_eq!(second_spec.credential_ref.as_deref(), Some("octos-managed:shared-home:abc:coding"));
    assert_eq!(second_spec.reasoning_effort.as_deref(), Some("none"));
}

#[test]
fn unconfigured_octos_does_not_hide_usable_harnesses_and_guides_when_all_unavailable() {
    for octos_probe in [
        Err("octos_profiles_unavailable".into()),
        Err("local_provider_home_unavailable".into()),
        probe_models(&json!({"runtime":"octos","authenticated":false,"models":[]})),
    ] {
        let mut state = ready(None, Some(codex_models()));
        state.record_probe(2, octos_probe.clone());
        assert_eq!(state.available(), vec![1]);
        assert_eq!(state.runtime(), Some(Runtime::Codex));

        // When all 4 harnesses lack login/profiles, guidance stays actionable.
        state.record_probe(1, Err("codex_binary_unavailable".into()));
        let (title, body) = state.unavailable();
        assert_eq!(title, "No Claude Code, Codex, Octos or Antigravity login found");
        assert!(body.contains("octos init"), "{body}");
    }

    // All 4 missing binaries / local homes -> "Local tools unavailable".
    let mut missing = DialogState::new(|r| default_name("ann", r));
    missing.probes = [
        Some(Err("claude_binary_unavailable".into())),
        Some(Err("codex_binary_unavailable".into())),
        Some(Err("local_provider_home_unavailable".into())),
        Some(Err("antigravity_binary_unavailable".into())),
    ];
    assert_eq!(missing.unavailable().0, "Local tools unavailable");
    assert!(missing.unavailable().1.contains("Octos"));

    // Octos failure messages map cleanly.
    assert!(failure_message("models", "octos_binary_unavailable").contains("Octos is not installed"));
    assert!(failure_message("models", "octos_profiles_unavailable").contains("No usable Octos profiles"));
}
