//! The Create agent dialog widget. Opening it checks which local harnesses
//! answer with models; Create runs `quick_setup::create_spec` (one-click
//! defaults plus Model and Thinking) and opens the Agent's private chat.
use super::{DialogState, harness_label, probe_models, taken_names};
use crate::hagency::{backend::{LocalAgentHost, Service}, quick_setup, ui::no_local_host_text};
use crate::hagency::provisioning::{AgentProvisioningAction, ProvisioningStage};
use crate::sliding_sync::{current_user_id, spawn_async_task};
use ::hagency::native_owner::{Command, ProviderAction};
use ::hagency::simple_agent;
use makepad_widgets::*;
use serde_json::Value;
use std::sync::atomic::{AtomicU64, Ordering};

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*
    let Text = Label {width: Fill height: Fit flow: Flow.Right{wrap: true} draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_regular{font_size: (12 * mod.widgets.RINX_TEXT_SCALE)}}}
    let Hint = Text {draw_text +: {color: mod.widgets.RINX_MUTED text_style.font_size: (10.5 * mod.widgets.RINX_TEXT_SCALE)}}
    let Field = View {width: Fill height: Fit flow: Down spacing: 4}
    let Input = RobrixTextInput {
        width: Fill height: 40 margin: 0 padding: Inset{left: 12 right: 12 top: 8 bottom: 8}
        draw_text.text_style: theme.font_regular{font_size: (12 * mod.widgets.RINX_TEXT_SCALE)}
    }
    let Select = RobrixSettingsDropDown {
        width: Fill height: 40 margin: 0
        popup_menu_position: PopupMenuPosition.BelowInput
        draw_text.text_style: theme.font_regular{font_size: (12 * mod.widgets.RINX_TEXT_SCALE)}
        popup_menu: RobrixSettingsPopupMenu {width: 420 menu_item: RobrixSettingsPopupMenuItem {height: 36 draw_text.text_style: theme.font_regular{font_size: (12 * mod.widgets.RINX_TEXT_SCALE)}}}
    }
    let Tick = CheckBox {visible: false width: Fill text: ""}
    let Action = RobrixNeutralIconButton {height: 40 icon_walk: Walk{width: 0 height: 0} spacing: 0 padding: Inset{left: 14 right: 14 top: 0 bottom: 0}}
    let Primary = RobrixIconButton {height: 40 icon_walk: Walk{width: 0 height: 0} spacing: 0 padding: Inset{left: 14 right: 14 top: 0 bottom: 0}}

    mod.widgets.CreateAgentDialog = #(CreateAgentDialog::register_widget(vm)) {
        ..mod.widgets.SmallModal
        width: Fill{max: 480} spacing: 14
        ModalTitle {text: #(crate::i18n::tr("Create agent")) i18n_text: "Create agent" margin: Inset{bottom: 6}}
        // Fields scroll; the title and the Cancel/Create row stay visible on short windows
        fields := ScrollYView {width: Fill height: Fit{max: FitBound.Rel{base: Base.Full, factor: 0.68}} flow: Down spacing: 14
        Field {Text {text: #(crate::i18n::tr("Name")) i18n_text: "Name"} name := Input {empty_text: #(crate::i18n::tr("Agent display name")) i18n_empty_text: "Agent display name"}}
        Field {
            Text {text: #(crate::i18n::tr("Harness")) i18n_text: "Harness"}
            harness := Select {labels: [#(crate::i18n::tr("Checking this Mac's logins…"))]}
        }
        View {width: Fill height: Fit flow: Right spacing: 12
            Field {Text {text: #(crate::i18n::tr("Model")) i18n_text: "Model"} model := Select {labels: [#(crate::i18n::tr("Checking model choices…"))]}}
            Field {width: 150 Text {text: #(crate::i18n::tr("Thinking")) i18n_text: "Thinking"} thinking := Select {labels: [#(crate::i18n::tr("Low")) #(crate::i18n::tr("Medium")) #(crate::i18n::tr("High"))]}}
        }
        runs_on := Hint {}
        Field {
            rooms_heading := Text {text: #(crate::i18n::tr("Add to rooms")) i18n_text: "Add to rooms"}
            room_0 := Tick {} room_1 := Tick {} room_2 := Tick {} room_3 := Tick {} room_4 := Tick {} room_5 := Tick {} room_6 := Tick {} room_7 := Tick {}
            rooms_hint := Hint {}
        }
        }
        // Shown only with a line to say; an empty one would cost the buttons a row.
        status := Text {visible: false}
        ModalButtonsRow {
            padding: Inset{top: 4 bottom: 0}
            cancel := Action {text: #(crate::i18n::tr("Cancel")) i18n_text: "Cancel"}
            create := Primary {text: #(crate::i18n::tr("Create agent")) i18n_text: "Create agent"}
        }
    }
}

/// Opens or closes the dialog; the app shell owns its modal.
#[derive(Clone, Debug)]
pub enum CreateAgentAction {
    /// Shows the dialog; one already open or creating keeps what it holds.
    Open,
    /// Cancel, Escape or Back. Ignored while a creation runs: a closed `Modal`
    /// passes no actions to its content, so the creation's result would be
    /// lost and the dialog stay busy. It closes when the creation finishes or
    /// fails (a few seconds; each setup step has its own time limit).
    Close,
    /// The session ended: forget the opening, a late result included.
    Discard,
}
#[derive(Debug)]
struct Probed { request: u64, index: usize, result: Result<Value, String> }
#[derive(Debug)]
struct Created { request: u64, identity: String, result: Result<Value, String> }
/// The owner's Agents, read when the dialog opens to keep the default name free.
#[derive(Debug)]
struct Listed { request: u64, result: Result<Value, String> }
static REQUEST: AtomicU64 = AtomicU64::new(1);
fn next_request() -> u64 { REQUEST.fetch_add(1, Ordering::Relaxed) }
/// Whether Close may close the dialog: not while a creation runs (see
/// [`CreateAgentAction::Close`]).
pub(super) fn close_allowed(busy: bool) -> bool { !busy }
/// Whether an Open starts a fresh form: not while a creation runs, and not
/// when the dialog is already on screen (a second route opening it, such as
/// the first-run check, must not wipe what the owner typed).
pub(super) fn open_resets(busy: bool, shown: bool) -> bool { !busy && !shown }

#[path = "rooms.rs"]
mod rooms;

#[derive(Script, ScriptHook, Widget)]
pub struct CreateAgentDialog {
    #[source] source: ScriptObjectRef,
    #[deref] view: View,
    #[rust] state: DialogState,
    #[rust] request: u64,
    #[rust] busy: bool,
    #[rust] identity: String,
    #[rust] host: Option<LocalAgentHost>,
    #[rust] timer: Timer,
    /// The running setup's own step record (a newer setup gets a new one).
    #[rust] progress: std::sync::Arc<simple_agent::SetupProgress>,
    /// What the Local agents list shows of the running setup (its last report).
    #[rust] provisioning: Option<AgentProvisioningAction>,
}
impl Widget for CreateAgentDialog {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        self.view.handle_event(cx, event, scope);
        if self.timer.is_event(event).is_some() && self.busy {
            let line = simple_agent::progress_text(self.progress.current_step());
            self.set_status(cx, crate::i18n::tr(line));
            self.report(cx, ProvisioningStage::of_setup_step(self.progress.current_step()));
            self.timer = cx.start_timeout(0.5);
        }
        if let Event::Actions(actions) = event {
            self.handle_actions(cx, actions);
        }
    }
    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        self.view.draw_walk(cx, scope, walk)
    }
}

impl CreateAgentDialog {
    fn handle_actions(&mut self, cx: &mut Cx, actions: &Actions) {
        for action in actions {
            if let Some(probed) = action.downcast_ref::<Probed>() && probed.request == self.request {
                let models = probed.result.as_ref().map_err(Clone::clone).and_then(probe_models);
                let before = self.state.name_runtime();
                self.state.record_probe(probed.index, models);
                self.render(cx);
                if self.state.harness_changed(&localpart(), &before) {
                    self.view.text_input(cx, ids!(name)).set_text(cx, &self.state.name);
                    self.render_create(cx);
                }
            }
            if let Some(created) = action.downcast_ref::<Created>() && created.request == self.request {
                self.finish(cx, &created.identity, &created.result);
            }
            if let Some(listed) = action.downcast_ref::<Listed>() && listed.request == self.request
                && let Ok(value) = &listed.result
                && self.state.names_listed(&localpart(), taken_names(value))
            {
                self.view.text_input(cx, ids!(name)).set_text(cx, &self.state.name);
                self.render_create(cx);
            }
        }
        self.handle_room_actions(cx, actions);
        if self.view.button(cx, ids!(cancel)).clicked(actions) { cx.action(CreateAgentAction::Close); }
        if self.view.button(cx, ids!(create)).clicked(actions) { self.create(cx); }
        if let Some(name) = self.view.text_input(cx, ids!(name)).changed(actions) { self.state.name = name; self.render_create(cx); }
        if let Some(index) = self.view.drop_down(cx, ids!(harness)).selected(actions) { self.choose_harness(cx, index); }
        if let Some(index) = self.view.drop_down(cx, ids!(model)).selected(actions) { self.state.model = index; self.state.reset_thinking(); self.render(cx); }
        if let Some(index) = self.view.drop_down(cx, ids!(thinking)).selected(actions) { self.state.thinking = index; }
    }

    fn set_status(&mut self, cx: &mut Cx, text: &str) {
        self.view.label(cx, ids!(status)).set_text(cx, text);
        self.view.label(cx, ids!(status)).set_visible(cx, !text.is_empty());
    }

    fn show_host(&mut self, cx: &mut Cx, host: LocalAgentHost) {
        let previous = self.host.replace(host);
        self.view.widget(cx, ids!(fields)).set_visible(cx, host == LocalAgentHost::Here);
        if let Some(reason) = no_local_host_text(host) {
            self.set_status(cx, crate::i18n::tr(reason));
        } else if previous != Some(host) {
            self.set_status(cx, "");
        }
        self.render_create(cx);
    }

    fn check_host(&mut self, cx: &mut Cx) -> Option<Service> {
        let checked = Service::for_current().and_then(|service| {
            if !self.identity.is_empty() && self.identity != service.identity_str() {
                return Err("matrix_account_changed".into());
            }
            Ok((service.local_agent_host()?, service))
        });
        match checked {
            Ok((host, service)) => {
                self.identity = service.identity();
                self.show_host(cx, host);
                (host == LocalAgentHost::Here).then_some(service)
            }
            Err(code) => {
                self.host = None;
                self.view.widget(cx, ids!(fields)).set_visible(cx, false);
                self.set_status(cx, &super::failure_message("setup", &code));
                self.render_create(cx);
                None
            }
        }
    }

    fn open(&mut self, cx: &mut Cx, shown: bool) {
        if self.busy { return; }
        let reset = open_resets(self.busy, shown);
        if reset { self.identity.clear(); }
        let was_ready = self.host == Some(LocalAgentHost::Here);
        let Some(service) = self.check_host(cx) else {
            self.request = next_request();
            return;
        };
        if !reset && was_ready {
            self.render(cx);
            return;
        }
        self.request = next_request();
        self.busy = false;
        self.state = DialogState::new(|runtime| super::default_name(&localpart(), runtime));
        self.view.text_input(cx, ids!(name)).set_text(cx, &self.state.name);
        self.view.drop_down(cx, ids!(thinking)).set_selected_item(cx, self.state.thinking);
        self.set_status(cx, "");
        self.list_names(service.clone());
        self.probe(service);
        self.load_rooms(cx);
        self.render(cx);
    }
    /// Read-only: the owner's Agent names, so the default name is a free one.
    fn list_names(&self, service: Service) {
        let request = self.request;
        spawn_async_task(async move {
            let result = service.execute(Command::Agents).await;
            Cx::post_action(Listed { request, result });
        });
    }
    /// Read-only: lists each harness's models without connecting a login.
    fn probe(&self, service: Service) {
        for (index, runtime) in DialogState::probe_commands() {
            let (request, service) = (self.request, service.clone());
            let Some(command) = simple_agent::provider_command(&runtime, ProviderAction::Models) else { continue };
            spawn_async_task(async move {
                let result = service.execute(command).await;
                Cx::post_action(Probed { request, index, result });
            });
        }
    }

    fn choose_harness(&mut self, cx: &mut Cx, index: usize) {
        let before = self.state.name_runtime();
        self.state.harness = index;
        self.state.model = 0;
        self.state.reset_thinking();
        if self.state.harness_changed(&localpart(), &before) {
            self.view.text_input(cx, ids!(name)).set_text(cx, &self.state.name);
        }
        self.render(cx);
    }

    fn render(&mut self, cx: &mut Cx) {
        let available = self.state.available();
        self.state.harness = self.state.harness.min(available.len().saturating_sub(1));
        let labels: Vec<String> = if available.is_empty() {
            vec![crate::i18n::tr(self.state.unavailable().0).into()]
        } else {
            available.iter().map(|i| format!("{} · {}", crate::i18n::tr("Local"), harness_label(&super::HARNESSES[*i]))).collect()
        };
        self.view.drop_down(cx, ids!(harness)).set_labels(cx, labels);
        self.view.drop_down(cx, ids!(harness)).set_selected_item(cx, self.state.harness);
        let models: Vec<String> = self.state.models().iter().map(|m| m.label.clone()).collect();
        self.state.model = self.state.model.min(models.len().saturating_sub(1));
        let empty = vec![crate::i18n::tr(if self.state.checking() { "Checking model choices…" } else { "No models" }).into()];
        self.view.drop_down(cx, ids!(model)).set_labels(cx, if models.is_empty() { empty } else { models });
        self.view.drop_down(cx, ids!(model)).set_selected_item(cx, self.state.model);
        let is_octos = self.state.runtime() == Some(simple_agent::Runtime::Octos);
        let efforts = self.state.efforts().into_iter().map(|level| crate::i18n::tr(match level {
            "none" if is_octos => "Use profile settings",
            "none" => "Default",
            "low" => "Low",
            "medium" => "Medium",
            "high" => "High",
            other => other,
        }).to_owned()).collect();
        self.view.drop_down(cx, ids!(thinking)).set_labels(cx, efforts);
        self.view.drop_down(cx, ids!(thinking)).set_selected_item(cx, self.state.thinking);
        self.render_lines(cx);
        self.render_create(cx);
    }
    fn render_lines(&mut self, cx: &mut Cx) {
        let runs_on = match self.state.runtime() {
            Some(simple_agent::Runtime::Octos) => crate::i18n::tr(
                "Octos runs the selected local profile. Provider credentials stay in Octos; reasoning uses the profile's settings.",
            ).to_owned(),
            Some(runtime) => crate::i18n::tr("Runs on this Mac with your {harness} login; usage counts against that account.").replace("{harness}", harness_label(&runtime)),
            None => crate::i18n::tr(self.state.unavailable().1).into(),
        };
        self.view.label(cx, ids!(runs_on)).set_text(cx, &runs_on);
    }
    fn render_create(&mut self, cx: &mut Cx) {
        let ready = !self.busy && self.host == Some(LocalAgentHost::Here) && self.state.spec(quick_setup::default_spec).is_ok();
        self.view.button(cx, ids!(create)).set_enabled(cx, ready);
        self.view.button(cx, ids!(cancel)).set_enabled(cx, !self.busy);
        self.view.redraw(cx);
    }

    fn create(&mut self, cx: &mut Cx) {
        if self.busy { return; }
        let Some(service) = self.check_host(cx) else { return };
        let spec = match self.state.spec(quick_setup::default_spec) {
            Ok(spec) => spec,
            Err(reason) => { self.set_status(cx, crate::i18n::tr(reason)); return; }
        };
        self.busy = true;
        self.render_create(cx);
        self.set_status(cx, crate::i18n::tr("Creating…"));
        self.timer = cx.start_timeout(0.5);
        let (request, identity) = (self.request, service.identity());
        let model = self.state.models().get(self.state.model).map(|m| m.label.clone()).unwrap_or_default();
        self.provisioning = Some(AgentProvisioningAction {
            identity: identity.clone(),
            task: format!("dialog:{request}"),
            display_name: self.state.name.trim().to_owned(),
            runtime_label: self.state.runtime().map(|r| harness_label(&r).to_owned()).unwrap_or_default(),
            model_label: model,
            stage: ProvisioningStage::Identity,
        });
        if let Some(started) = self.provisioning.clone() { cx.action(started); }
        let progress = std::sync::Arc::new(simple_agent::SetupProgress::default());
        self.progress = progress.clone();
        spawn_async_task(async move {
            let result = quick_setup::create_spec(service, spec, progress).await;
            Cx::post_action(Created { request, identity, result });
        });
    }
    /// Same follow-up as the Agents panel: refresh the tree, then open the private chat.
    fn finish(&mut self, cx: &mut Cx, identity: &str, result: &Result<Value, String>) {
        self.busy = false;
        cx.stop_timer(self.timer);
        match result {
            Ok(value) => {
                let agent_id = value["creation"]["agent"]["id"].as_str().filter(|id| !id.is_empty()).map(str::to_owned);
                self.report(cx, ProvisioningStage::Succeeded { agent_id });
                crate::hagency::agent_presence::set_has_agent(true);
                self.bind_ticked(value);
                cx.action(crate::home::project_tree::ProjectTreeChanged { identity: identity.to_owned() });
                if let Some(room_id) = value["quickSetup"]["ownerDirectRoomId"].as_str().and_then(|id| matrix_sdk::ruma::OwnedRoomId::try_from(id).ok()) {
                    cx.action(crate::hagency::ui::OpenAgentChat { room_id });
                }
                cx.action(CreateAgentAction::Close);
            }
            Err(code) => {
                if code == "owner_daemon_hosting_required" {
                    self.check_host(cx);
                }
                let step = self.progress.last_failed_step().unwrap_or("setup");
                let message = super::failure_message(step, code);
                self.report(cx, ProvisioningStage::Failed { message: message.clone() });
                self.set_status(cx, &message);
                self.render_create(cx);
            }
        }
    }
    /// Tell the Local agents list the setup's stage when it changes.
    fn report(&mut self, cx: &mut Cx, stage: ProvisioningStage) {
        let Some(card) = self.provisioning.as_mut() else { return };
        if card.stage == stage { return; }
        card.stage = stage;
        let update = card.clone();
        if !update.stage.running() { self.provisioning = None; }
        cx.action(update);
    }
}

fn localpart() -> String {
    current_user_id().map(|id| id.localpart().to_owned()).unwrap_or_else(|| "my".into())
}

impl CreateAgentDialogRef {
    pub fn action(&self, cx: &mut Cx, modal: ModalRef, action: &CreateAgentAction) {
        let Some(mut inner) = self.borrow_mut() else { return };
        match action {
            CreateAgentAction::Open => {
                inner.open(cx, modal.is_open());
                modal.open(cx);
            }
            CreateAgentAction::Close => {
                if !close_allowed(inner.busy) { return; }
                // Late probe results of this opening are ignored.
                inner.request = next_request();
                cx.stop_timer(inner.timer);
                modal.close(cx);
            }
            CreateAgentAction::Discard => {
                // A late probe or creation result for this opening is ignored.
                inner.request = next_request();
                inner.busy = false;
                cx.stop_timer(inner.timer);
                modal.close(cx);
            }
        }
    }
}

#[cfg(test)]
mod provisioning_tests {
    use super::*;

    fn dialog(cx: &mut Cx) -> CreateAgentDialog {
        cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let value = script_eval!(vm, { mod.widgets.CreateAgentDialog {} });
            CreateAgentDialog::script_from_value(vm, value)
        })
    }
    fn reports(cx: &mut Cx, f: impl FnOnce(&mut Cx)) -> Vec<AgentProvisioningAction> {
        let actions = cx.capture_actions(f);
        actions.iter().filter_map(|a| a.downcast_ref::<AgentProvisioningAction>().cloned()).collect()
    }

    #[test]
    fn quick_create_requires_this_accounts_local_host_even_with_a_ready_model() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut dialog = dialog(&mut cx);
        dialog.state = DialogState::new(|_| "my-agent".into());
        dialog.state.record_probe(0, Ok(vec![super::super::ModelChoice {
            model: "m".into(), label: "Model".into(), credential_ref: None,
            efforts: vec!["medium".into()], default_effort: "medium".into(),
        }]));
        for host in [LocalAgentHost::HostingNotSetUp, LocalAgentHost::Here, LocalAgentHost::OtherAccount] {
            dialog.show_host(&mut cx, host);
            let enabled = host == LocalAgentHost::Here;
            assert_eq!(dialog.view.button(&mut cx, ids!(create)).borrow().unwrap().enabled(), enabled);
            assert_eq!(dialog.view.widget(&mut cx, ids!(fields)).visible(), enabled);
            if let Some(reason) = no_local_host_text(host) {
                assert!(reason.contains("Agent → Hosting"));
                assert_eq!(dialog.view.label(&mut cx, ids!(status)).text(), crate::i18n::tr(reason));
            }
        }
    }

    /// The dialog tells the Local agents list each new step of its setup,
    /// once, and how it ended.
    #[test]
    fn the_dialog_reports_each_new_step_and_the_failure_to_the_list() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut dialog = dialog(&mut cx);
        dialog.provisioning = Some(AgentProvisioningAction {
            identity: "@me:s".into(),
            task: "dialog:7".into(),
            display_name: "me-claude".into(),
            runtime_label: "Claude".into(),
            model_label: "Sonnet".into(),
            stage: ProvisioningStage::Identity,
        });
        assert!(reports(&mut cx, |cx| dialog.report(cx, ProvisioningStage::Identity)).is_empty(), "no change, no report");
        let sent = reports(&mut cx, |cx| dialog.report(cx, ProvisioningStage::of_setup_step(Some("save-model"))));
        assert_eq!(sent.len(), 1);
        assert_eq!((sent[0].task.as_str(), &sent[0].stage), ("dialog:7", &ProvisioningStage::Configure));
        assert!(sent[0].from_dialog());
        dialog.busy = true;
        let sent = reports(&mut cx, |cx| dialog.finish(cx, "@me:s", &Err("provider_models_unavailable".into())));
        assert_eq!(sent.len(), 1);
        assert!(matches!(&sent[0].stage, ProvisioningStage::Failed { message } if !message.is_empty()));
        assert!(dialog.provisioning.is_none(), "an ended setup reports nothing more");
        assert!(reports(&mut cx, |cx| dialog.report(cx, ProvisioningStage::StartService)).is_empty());
    }
}
