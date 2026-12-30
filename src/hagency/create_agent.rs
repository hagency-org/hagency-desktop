//! The one-screen Create agent dialog (Buzz style): Name, Harness, Model and
//! Thinking, then the same setup as one-click creation
//! (`quick_setup`). This file is the dialog's state and its mapping to a
//! `SimpleAgentSpec`; the widget lives in `create_agent/dialog.rs`.
mod dialog;
pub use dialog::{CreateAgentAction, CreateAgentDialog, CreateAgentDialogWidgetRefExt, script_mod};

use ::hagency::simple_agent::{DEFAULT_REASONING_EFFORT, Runtime, SimpleAgentSpec};
use serde_json::Value;

/// Local harnesses in dialog order.
const HARNESSES: [Runtime; 4] = [Runtime::Claude, Runtime::Codex, Runtime::Octos, Runtime::Antigravity];
/// Thinking levels offered; each is the model profile's `reasoning_effort`.
pub(crate) const THINKING: [&str; 3] = ["low", "medium", "high"];
/// The server's Agent display-name limit (owned_agents `Create`).
const NAME_MAX_CHARS: usize = 64;

/// One model the harness's provider lists, as the dialog shows it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ModelChoice {
    pub model: String,
    pub label: String,
    pub credential_ref: Option<String>,
    pub efforts: Vec<String>,
    pub default_effort: String,
}

/// The provider's model list (`Provider`/`RuntimeProvider` `Models` reply),
/// the provider's default model first.
pub(crate) fn parse_models(reply: &Value) -> Vec<ModelChoice> {
    let rows = reply["models"].as_array().cloned().unwrap_or_default();
    let mut models: Vec<(bool, ModelChoice)> = rows.iter().filter_map(|row| {
        let model = row["model"].as_str().filter(|m| !m.is_empty())?.to_owned();
        let efforts = row["supportedReasoningEfforts"].as_array().map(|list| {
            list.iter().filter_map(|e| e["reasoningEffort"].as_str().map(str::to_owned)).collect()
        }).unwrap_or_default();
        let credential_ref = row["credentialRef"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        Some((row["isDefault"] == true, ModelChoice {
            label: row["displayName"].as_str().filter(|l| !l.is_empty()).unwrap_or(&model).to_owned(),
            default_effort: row["defaultReasoningEffort"].as_str().unwrap_or_default().to_owned(),
            model,
            credential_ref,
            efforts,
        }))
    }).collect();
    models.sort_by_key(|(default, _)| !*default); // stable: provider order otherwise
    models.into_iter().map(|(_, choice)| choice).collect()
}

/// Keep provider diagnostics distinct from a successful, empty catalog.
fn probe_models(reply: &Value) -> Result<Vec<ModelChoice>, String> {
    if reply["state"] == "signed_out" {
        return Err("local_provider_not_signed_in".into());
    }
    let models = parse_models(reply);
    if models.is_empty()
        && reply["authenticated"] == false
        && matches!(reply["runtime"].as_str(), Some("antigravity" | "octos"))
    {
        return Err("local_provider_not_signed_in".into());
    }
    if models.is_empty() && reply["authenticated"] == false {
        return Err("provider_connection_required".into());
    }
    Ok(models)
}

/// The Thinking level to save: the chosen one when the model offers it,
/// otherwise the model's own default (a model that lists nothing takes it as is).
pub(crate) fn effort_for(choice: &ModelChoice, wanted: &str) -> String {
    if choice.efforts.is_empty() || choice.efforts.iter().any(|e| e == wanted) {
        return wanted.to_owned();
    }
    [&choice.default_effort, &choice.efforts[0]].into_iter().find(|e| !e.is_empty()).cloned().unwrap_or_default()
}

/// Same rule as the server: non-blank, at most 64 characters, no control characters.
pub(crate) fn validate_name(name: &str) -> Result<String, &'static str> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Enter a name for the agent.");
    }
    if name.chars().count() > NAME_MAX_CHARS || name.chars().any(char::is_control) {
        return Err("Use at most 64 characters, without line breaks.");
    }
    Ok(name.to_owned())
}

/// What the dialog shows when setup stops: the step, the code and, for the
/// codes an owner can act on, what to do. Never a bare code.
pub(crate) fn failure_message(step: &str, code: &str) -> String {
    if code == "owner_daemon_hosting_required" {
        return crate::i18n::tr(super::ui::hosting_required_text()).to_owned();
    }
    let stopped = crate::i18n::tr("Create agent stopped at step");
    let hint = match code {
        "invalid_arguments" => "The request was refused as malformed; update Hagency or report this.",
        "device_setup_required" => "This Mac is not set up to run Agents yet; open the Agent's Hosting tab once.",
        "local_provider_not_signed_in" | "provider_models_unavailable" | "provider_credential_unavailable" => "Sign in to Claude Code, Codex, Octos or Antigravity on this Mac, then try again.",
        "octos_binary_unavailable" => "Octos is not installed or could not be started. Check the local installation.",
        "octos_profiles_unavailable" => "No usable Octos profiles were found. Configure a local Octos profile, then refresh.",
        "antigravity_binary_unavailable" => "Antigravity is not installed or could not be started. Check the local agy installation.",
        "antigravity_version_unsupported" => "Update Antigravity CLI to version 1.5.16 or newer, then retry.",
        "antigravity_account_unavailable" => "Check your local Antigravity sign-in, then connect the account again.",
        "provider_model_changed" => "Reopen this dialog and choose an available model.",
        "codex_version_unsupported" => "Update the Codex CLI to 0.167.0 or newer, or choose Claude.",
        "sign_in_required" | "matrix_oauth_sign_in_required" => "Sign in again, then retry.",
        "agent_name_taken" => "You already have an Agent with this name. Choose another name, or open that Agent from the Agents list.",
        "agent_on_another_device" => "This Agent runs on another of your devices. To move it here, use the Agents page.",
        _ => match crate::host::hagency::errors::message(code) {
            // A save the owner engine took but has not confirmed (e.g. the
            // policy save's receipt): the shared message says where to check it.
            Some(message) => return format!("{stopped} \"{step}\": {code}. {message}"),
            None => "Try again; the Agent may already exist in your list.",
        },
    };
    format!("{stopped} \"{step}\": {code}. {}", crate::i18n::tr(hint))
}

pub(crate) fn harness_label(runtime: &Runtime) -> &'static str {
    match runtime {
        Runtime::Claude => "Claude",
        Runtime::Codex => "Codex",
        Runtime::Octos => "Octos",
        Runtime::Antigravity => "Antigravity",
        Runtime::OpenAiCompatible { .. } => "OpenAI-compatible",
    }
}
/// "ann-claude": the owner's name and the harness, like the demo Agents.
pub(crate) fn default_name(localpart: &str, runtime: &Runtime) -> String {
    format!("{localpart}-{}", harness_label(runtime).to_ascii_lowercase())
}

/// `base`, or `base-2`, `base-3`… when the owner already has an Agent named so.
pub(crate) fn free_name(base: &str, taken: &[String]) -> String {
    let free = |name: &String| !taken.contains(name);
    std::iter::once(base.to_owned()).chain((2u32..).map(|n| format!("{base}-{n}"))).find(free).unwrap_or_default()
}

/// The display names of the owner's Agents (`Agents` reply) that Create would
/// not reuse: every Agent except one that is gone.
pub(crate) fn taken_names(reply: &Value) -> Vec<String> {
    let rows = reply["agents"].as_array().cloned().unwrap_or_default();
    rows.iter()
        .filter(|a| !matches!(a["state"].as_str(), Some("retired" | "removed" | "deleted" | "failed" | "cancelled")))
        .filter_map(|a| a["displayName"].as_str().map(str::to_owned))
        .collect()
}

/// What the dialog holds between draws. Harness probes arrive one by one.
#[derive(Default)]
pub(crate) struct DialogState {
    /// Per `HARNESSES` entry: `None` while checking, then the models or the error code.
    pub probes: [Option<Result<Vec<ModelChoice>, String>>; HARNESSES.len()],
    pub harness: usize,
    pub model: usize,
    pub thinking: usize,
    pub name: String,
    /// Names of the owner's Agents, once listed; the default name avoids them.
    pub taken: Vec<String>,
    /// "Add to rooms": the checklist rows and the room the app showed on opening.
    pub rooms: Vec<crate::hagency::bring_agent::RoomChoice>,
    pub current_room: Option<String>,
}
impl DialogState {
    pub fn new(name_for: impl Fn(&Runtime) -> String) -> Self {
        let mut state = Self { thinking: THINKING.iter().position(|t| *t == DEFAULT_REASONING_EFFORT).unwrap_or(1), ..Self::default() };
        state.name = name_for(&HARNESSES[0]);
        state
    }
    /// The default name for `runtime`, made free among the owner's Agents.
    pub fn default_for(&self, localpart: &str, runtime: &Runtime) -> String {
        free_name(&default_name(localpart, runtime), &self.taken)
    }
    /// The owner's Agent names arrived. A name still at its default moves to a
    /// free one (`ann-claude-2`); a name the owner typed is kept. True when the
    /// name changed.
    pub fn names_listed(&mut self, localpart: &str, taken: Vec<String>) -> bool {
        let runtime = self.name_runtime();
        let untouched = self.name == self.default_for(localpart, &runtime);
        self.taken = taken;
        let free = self.default_for(localpart, &runtime);
        if !untouched || self.name == free {
            return false;
        }
        self.name = free;
        true
    }
    /// The harness the default name is made for: the shown one, or the first
    /// while no harness has answered.
    pub fn name_runtime(&self) -> Runtime {
        self.runtime().unwrap_or_else(|| HARNESSES[0].clone())
    }
    /// The shown harness may have changed under the name: a probe made another
    /// harness the default, or the owner chose one. A name still at `before`'s
    /// default follows the shown harness (`ann-codex`); a name the owner typed
    /// is kept. True when the name changed.
    pub fn harness_changed(&mut self, localpart: &str, before: &Runtime) -> bool {
        let after = self.name_runtime();
        if after == *before || self.name != self.default_for(localpart, before) {
            return false;
        }
        self.name = self.default_for(localpart, &after);
        true
    }
    pub fn probe_commands() -> impl Iterator<Item = (usize, Runtime)> {
        HARNESSES.into_iter().enumerate()
    }
    // The dropdown indexes only successful probes. Keep its selection by
    // runtime when an earlier entry finishes after the user has made a choice.
    pub fn record_probe(&mut self, index: usize, models: Result<Vec<ModelChoice>, String>) {
        let previous = self.runtime();
        self.probes[index] = Some(models);
        if let Some(runtime) = previous {
            self.harness = self.available().iter().position(|i| HARNESSES[*i] == runtime).unwrap_or(0);
        } else {
            self.reset_thinking();
        }
    }

    pub fn efforts(&self) -> Vec<&str> {
        if matches!(self.runtime(), Some(Runtime::Antigravity | Runtime::Octos)) {
            return self.models().get(self.model).filter(|m| !m.efforts.is_empty())
                .map(|m| m.efforts.iter().map(String::as_str).collect()).unwrap_or_else(|| vec!["none"]);
        }
        THINKING.to_vec()
    }

    pub fn reset_thinking(&mut self) {
        let default = if matches!(self.runtime(), Some(Runtime::Antigravity | Runtime::Octos)) {
            self.models().get(self.model).map(|m| m.default_effort.as_str()).unwrap_or("none")
        } else {
            DEFAULT_REASONING_EFFORT
        };
        self.thinking = self.efforts().iter().position(|e| *e == default).unwrap_or(0);
    }

    /// Harnesses whose provider answered with at least one model, as indexes into `HARNESSES`.
    pub fn available(&self) -> Vec<usize> {
        (0..HARNESSES.len()).filter(|i| matches!(&self.probes[*i], Some(Ok(models)) if !models.is_empty())).collect()
    }
    pub fn checking(&self) -> bool {
        self.probes.iter().any(Option::is_none)
    }
    /// Never expose raw backend errors (which may contain local paths).
    fn unavailable(&self) -> (&'static str, &'static str) {
        if self.checking() {
            return ("Checking this Mac's logins…", "");
        }
        let mut errors = self.probes.iter().filter_map(|p| p.as_ref()?.as_ref().err().map(String::as_str));
        if errors.clone().any(|e| matches!(e, "matrix_oauth_sign_in_required" | "matrix_authorization_required" | "matrix_sign_in_required"
            | "sign_in_required" | "owner_authorization_required" | "device_authorization_required")) {
            return ("Matrix sign-in required", "Close this dialog and sign in again with the same Matrix account to restore Agent access.");
        }
        if errors.clone().any(|e| matches!(e, "native_resume_missing" | "native_resume_revoked")) {
            return ("Hagency authorization required", "Close this dialog and reauthorize this device in the Agent panel.");
        }
        if errors.clone().any(|e| matches!(e, "matrix_authorization_unavailable" | "native_resume_unavailable"
            | "matrix_account_changed" | "matrix_account_changing" | "matrix_account_mismatch")) {
            return ("Cannot verify Hagency access", "Check your account and connection, then reopen this dialog.");
        }
        if errors.clone().any(|e| e == "antigravity_version_unsupported") {
            return ("Antigravity", "Update Antigravity CLI to version 1.5.16 or newer, then retry.");
        }
        if errors.clone().any(|e| e == "antigravity_account_unavailable") {
            return ("Antigravity", "Check your local Antigravity sign-in, then connect the account again.");
        }
        let binary = |e: &str| matches!(
            e,
            "codex_binary_unavailable"
                | "claude_binary_unavailable"
                | "octos_binary_unavailable"
                | "antigravity_binary_unavailable"
                | "local_provider_home_unavailable"
        );
        if errors.clone().count() == self.probes.len() {
            if errors.clone().all(binary) {
                return ("Local tools unavailable", "Check that Claude Code, Codex, Octos or Antigravity is installed and can run on this Mac.");
            }
            if errors.all(|e| {
                binary(e)
                    || matches!(
                        e,
                        "local_provider_not_signed_in"
                            | "local_codex_account_not_signed_in"
                            | "octos_profiles_unavailable"
                    )
            }) {
                return ("No Claude Code, Codex, Octos or Antigravity login found", "Sign in on this Mac first: run `claude login`, `codex login`, `octos init` or `agy login` in a terminal, then reopen this dialog.");
            }
        }
        ("No models available", "Check the local provider connection and model list, then reopen this dialog.")
    }
    pub fn runtime(&self) -> Option<Runtime> {
        self.available().get(self.harness).map(|i| HARNESSES[*i].clone())
    }
    pub fn models(&self) -> &[ModelChoice] {
        match self.available().get(self.harness).and_then(|i| self.probes[*i].as_ref()) {
            Some(Ok(models)) => models,
            _ => &[],
        }
    }
    /// The spec to create: one-click defaults plus the chosen model and Thinking.
    pub fn spec(&self, defaults: impl Fn(String, Runtime) -> SimpleAgentSpec) -> Result<SimpleAgentSpec, &'static str> {
        let name = validate_name(&self.name)?;
        let runtime = self.runtime().ok_or_else(|| self.unavailable().1)?;
        let choice = self.models().get(self.model).ok_or("Choose a model.")?;
        let mut spec = defaults(name, runtime);
        spec.model = Some(choice.model.clone());
        spec.credential_ref = choice.credential_ref.clone();
        spec.reasoning_effort = Some(effort_for(choice, self.efforts().get(self.thinking).ok_or("Choose a model.")?));
        Ok(spec)
    }
}

#[cfg(test)]
mod tests;
