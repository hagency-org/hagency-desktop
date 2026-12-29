//! Native import and optional AI configuration share navigation, never grants.
use super::*;
use crate::i18n::{tr, text_for};
use std::path::Path;

const DESKTOP: bool = cfg!(any(target_os = "macos", target_os = "windows",
    all(target_os = "linux", not(target_env = "ohos"))));

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Mode {
    #[default]
    Off,
    Local,
    Remote,
}

type Choice = Result<Option<PathBuf>, &'static str>;

#[derive(Default)]
pub(super) struct ImportState {
    ai: bool,
    pub(super) manual: bool,
    mode: Mode,
    epoch: u64,
    picker: Option<Receiver<Choice>>,
    style: Option<(bool, Mode, u64)>,
}

impl ImportState {
    pub(super) fn invalidate_style(&mut self) {
        self.style = None;
    }
}

fn mode(status: &str) -> Mode {
    if status.starts_with("Assistant (your server)") || status.starts_with("Enter the server's") {
        Mode::Remote
    } else if status.starts_with("The assistant is off") {
        Mode::Off
    } else {
        Mode::Local
    }
}

fn service_status(language: Language, status: &str) -> String {
    let t = |key: &'static str| text_for(language, key);
    if status.starts_with("The assistant is off") {
        return t("AI service is off. Choose a mode to enable it.").into();
    }
    if status.starts_with("Enter the server's access token") {
        return t("Server saved. Enter the access token to reconnect.").into();
    }
    if status.starts_with("This Rinx build") || status.starts_with("This build has no local") {
        return t("The local AI runtime is unavailable in this build.").into();
    }
    if status.starts_with("OctoSense") {
        return t("AI access is managed by the host.").into();
    }
    let Some((source, rest)) = status.split_once(')') else {
        return t("AI service unavailable. Check your settings.").into();
    };
    let owner = match source {
        "Assistant (this device" => t("This device"),
        "Assistant (your server" => t("Octos server"),
        _ => t("Host AI service"),
    };
    let (model, state) = rest.split_once(": ").unwrap_or(("", ""));
    let description = match state.split(" · AI settings:").next().unwrap_or("") {
        "ready" => t("Ready"),
        "starts on first use" => t("Starts on first use"),
        _ if state.starts_with("failed:") => t("Could not start. Check your settings."),
        _ => t("AI service unavailable. Check your settings."),
    };
    format!("{owner}{model} · {description}")
}

pub(super) fn friendly_error(error: &str) -> &'static str {
    let key = match error {
        "empty_path" => "Choose a folder or paste its path first.",
        "missing_folder" => "Folder not found. Check the path and read permissions.",
        "missing_manifest" => "No manifest.json found. Choose the folder that contains it.",
        "missing_entry" => "The folder needs main.splash or page.card.",
        "Invalid Matrix room ID" | "Invalid room ID" => "Enter a valid room ID, such as !room:example.org.",
        "Enter a complete base URL" => "Enter a complete provider URL or leave it blank.",
        "Enter a complete server URL" => "Enter a complete server URL.",
        "Enter the server's profile name" => "Enter the server profile name.",
        "Enter the server's access token" => "Enter the server access token.",
        "Unknown provider name" | "Enter the provider and the model" => "Check the provider name and model.",
        "dialog_failed" => "Could not open the folder picker. Paste a path instead.",
        "dialog_busy" => "Finish choosing a folder in the open dialog first.",
        _ if error.starts_with("Log in to Matrix") => "Sign in to import or run local apps.",
        _ if error.contains("bundle digest") || error.contains("bundle_blake3") =>
            "The app files do not match bundle_blake3 in manifest.json. Verify the source and rebuild the package.",
        _ if error.contains("agent profile") || error.contains("AGENT.md") => super::super::library::AGENT_UNSUPPORTED,
        _ if error.contains("Import this local app again") || error.starts_with("Saved local") =>
            "The saved app could not be verified. Reconfigure it to review the original folder again.",
        _ if error.contains("changed") => "The app files changed. Read the folder again before running.",
        _ if error.contains("symlink") => "Choose a folder without symbolic links.",
        _ if error.contains("built-in") || error.contains("reserved") => "This ID is reserved for a built-in app.",
        _ if error.contains("32 MiB") => "The folder exceeds the 32 MiB limit.",
        _ if error.contains("runtime") => "The local AI runtime is unavailable in this build.",
        _ => "Could not load this app. Check manifest.json, the app files and folder permissions.",
    };
    tr(key)
}

fn permission_lines(capabilities: &[String], hosts: &[String]) -> String {
    let mut lines = Vec::new();
    for capability in capabilities {
        let description = match capability.as_str() {
            "storage" => tr("Local storage isolated by account"),
            "net" => tr("Network access"),
            "clipboard" => tr("Clipboard write during foreground interactions"),
            "images" => tr("Load images"),
            cap if cap.starts_with("matrix.") => tr("Matrix account and conversation access"),
            cap if cap.starts_with("octos.") => tr("Mini-app AI service (Octos)"),
            _ => "",
        };
        lines.push(if description.is_empty() { format!("• {capability}") }
            else { format!("• {description} ({capability})") });
    }
    if !hosts.is_empty() {
        lines.push(format!("{} · {}", tr("Declared network hosts"), hosts.join(", ")));
    }
    if capabilities.iter().any(|cap| cap == "net") {
        lines.push(tr("Network access is granted by capability. Requests may reach hosts outside this list.").into());
    }
    if lines.is_empty() {
        return tr("No extra permissions requested. This is a UI-only app.").into();
    }
    lines.join("\n")
}

#[cfg(any(target_os = "macos", target_os = "windows", all(target_os = "linux", not(target_env = "ohos"))))]
fn choose_folder(epoch: u64, tx: mpsc::Sender<Choice>) {
    static DIALOG: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let finish = move |choice| {
        let _ = tx.send(choice);
        SignalToUI::set_ui_signal();
    };
    let Ok(permit) = DIALOG.try_acquire() else {
        finish(Err("dialog_busy"));
        return;
    };
    let title = tr("Choose mini-app folder");
    #[cfg(target_os = "macos")]
    {
        use makepad_apple_sys::*;
        // Makepad drives AppKit itself. AsyncFileDialog's isRunning check
        // would fail here, so enqueue the synchronous panel on the main queue.
        let callback = std::sync::Mutex::new(Some(move || {
            let _permit = permit;
            let result = std::panic::catch_unwind(|| {
                if epoch != crate::account_session::epoch() || crate::account_session::is_closing() {
                    return None;
                }
                rfd::FileDialog::new().set_title(title).pick_folder()
            }).map_err(|_| "dialog_failed");
            finish(result);
        }));
        unsafe {
            let block = objc_block!(move || {
                if let Some(choose) = callback.lock().unwrap().take() { choose(); }
            });
            let queue: ObjcId = msg_send![class!(NSOperationQueue), mainQueue];
            let operation: ObjcId = msg_send![class!(NSBlockOperation),blockOperationWithBlock:&block];
            let (): () = msg_send![queue,addOperation:operation];
        }
    }
    #[cfg(not(target_os = "macos"))]
    crate::sliding_sync::backend_runtime().spawn(async move {
        let _permit = permit;
        if epoch != crate::account_session::epoch() { return; }
        let picked = rfd::AsyncFileDialog::new().set_title(title).pick_folder().await;
        finish(Ok(picked.map(|file| file.path().to_owned())));
    });
}

impl MiniAppsPanel {
    pub(super) fn sync_canvas(&self, cx: &mut Cx) {
        let running = self.lease.is_some() && !self.showing_hub && !self.showing_catalog
            && !self.about_open && !self.has_native_prompt() && !self.startup_failed
            && self.opening.is_none() && self.hub_start.is_none();
        self.view.view(cx, ids!(app_content)).set_visible(cx, running);
    }

    pub(super) fn reset_import(&mut self, cx: &mut Cx) {
        self.import_ui = ImportState {
            epoch: crate::account_session::epoch(),
            mode: mode(&crate::octos_service::status()),
            ..Default::default()
        };
        self.clear_import_secrets(cx);
        let (endpoint, profile) = crate::octos_service::saved_remote().unwrap_or_default();
        self.view.text_input(cx, ids!(import_form.core.endpoint)).set_text(cx, &endpoint);
        self.view.text_input(cx, ids!(import_form.core.profile)).set_text(cx, &profile);
        if self.package.is_none() {
            self.view.text_input(cx, ids!(import_form.room)).set_text(cx, "");
            self.view.text_input(cx, ids!(import_form.path)).set_text(cx, "");
        }
        self.import_feedback(cx, ids!(import_feedback), "");
        self.import_feedback(cx, ids!(run_feedback), "");
        self.import_feedback(cx, ids!(ai_feedback), "");
        self.view.view(cx, ids!(import_scroll)).set_scroll_pos(cx, dvec2(0., 0.));
    }

    pub(super) fn clear_import_secrets(&mut self, cx: &mut Cx) {
        self.import_ui.picker = None;
        for path in [ids!(import_form.core.local_key), ids!(import_form.core.token)] {
            self.view.text_input(cx, path).set_text(cx, "");
        }
    }

    fn import_feedback(&self, cx: &mut Cx, path: &[LiveId], message: &str) {
        let label = self.view.label(cx, path);
        label.set_text(cx, message);
        label.set_visible(cx, !message.is_empty());
    }

    pub(super) fn show_assistant_status(&self, cx: &mut Cx) {
        let text = service_status(crate::i18n::language(), &crate::octos_service::status());
        self.view.label(cx, ids!(import_form.assistant_status)).set_text(cx, &text);
    }

    pub(super) fn style_import(&mut self, cx: &mut Cx) {
        let state = &mut self.import_ui;
        let theme = crate::theme::snapshot(cx);
        let key = (state.ai, state.mode, theme.revision);
        if state.style == Some(key) { return; }
        state.style = Some(key);
        for (id, selected) in [(id!(local_tab), !state.ai), (id!(ai_tab), state.ai),
            (id!(mode_off), state.mode == Mode::Off), (id!(mode_local), state.mode == Mode::Local),
            (id!(mode_remote), state.mode == Mode::Remote)] {
            let mut button = self.view.button(cx, &[id]);
            let ink = if selected { theme.ink } else { theme.muted };
            let fill = if selected { theme.selected } else { theme.surface };
            script_apply_eval!(cx, button, {draw_bg +: {color: #(fill) color_focus: #(fill)} draw_text +: {color: #(ink)}});
        }
    }

    pub(super) fn present_import(&mut self, cx: &mut Cx) {
        let hosted = crate::octos_service::is_hosted();
        let state = &mut self.import_ui;
        state.ai &= !hosted;
        self.view.label(cx, ids!(import_title)).set_text(cx, tr(if hosted {
            "Local import"
        } else { "Mini-app settings" }));
        self.view.widget(cx, ids!(import_tabs)).set_visible(cx, !hosted);
        self.view.widget(cx, ids!(ai_tab)).set_visible(cx, !hosted);
        self.view.widget(cx, ids!(local_page)).set_visible(cx, !state.ai);
        self.view.widget(cx, ids!(import_form.core)).set_visible(cx, state.ai);
        self.view.widget(cx, ids!(browse_folder)).set_visible(cx, DESKTOP);
        self.view.widget(cx, ids!(saved_card)).set_visible(cx, !self.imported_apps.is_empty());
        let local = state.mode == Mode::Local && cfg!(feature = "octos-local");
        let remote = state.mode == Mode::Remote && cfg!(feature = "octos-remote");
        let off = state.mode == Mode::Off;
        for (id, visible) in [(id!(local_fields), local), (id!(use_local), local),
            (id!(local_buttons), local || off), (id!(off_hint), off), (id!(turn_off), off),
            (id!(remote_fields), remote)] {
            self.view.widget(cx, &[id]).set_visible(cx, visible);
        }
        let unavailable = match state.mode {
            Mode::Remote if !remote => tr("This build does not include remote Octos connections."),
            Mode::Local if !local => tr("The local AI runtime is unavailable in this build."),
            _ => "",
        };
        self.import_feedback(cx, ids!(ai_unavailable), unavailable);
        self.show_assistant_status(cx);

        let reviewed = self.package.as_ref().filter(|p| !p.is_verified() && p.builtin_id().is_none());
        self.view.widget(cx, ids!(permissions_card)).set_visible(cx, reviewed.is_some());
        let placeholder = reviewed.is_none() && !self.view.widget(cx, ids!(import_feedback)).visible();
        self.view.widget(cx, ids!(import_placeholder)).set_visible(cx, placeholder);
        let room = self.view.text_input(cx, ids!(import_form.room)).text();
        let room = room.trim();
        let needs_room = reviewed.is_some_and(|p| package_requests_room_access(&p.manifest.capabilities));
        let room_access = needs_room || !room.is_empty();
        self.view.widget(cx, ids!(room_access)).set_visible(cx, room_access);
        self.view.widget(cx, ids!(no_room_needed)).set_visible(cx, !room_access);
        self.view.widget(cx, ids!(manual_room)).set_visible(cx, self.import_ui.manual);
        self.view.button(cx, ids!(manual_room_toggle)).set_text(cx, tr(if self.import_ui.manual {
            "Hide room ID"
        } else { "Enter a room ID manually" }));
        self.view.label(cx, ids!(room_hint)).set_text(cx, tr(if room.is_empty() {
            "No room granted. Requests to access rooms or spaces will be denied."
        } else {
            "Only the selected room or space is allowed."
        }));
        if let Some(package) = reviewed {
            let app = &package.manifest;
            self.view.label(cx, ids!(import_name)).set_text(cx, &format!("{}  v{}", app.name, app.version));
            self.view.label(cx, ids!(import_id)).set_text(cx, &format!("{} · {}", tr("Local development package"), app.id));
            self.view.label(cx, ids!(import_permissions)).set_text(cx,
                &permission_lines(&app.capabilities, &app.network.hosts));
            let ai = !hosted && app.capabilities.iter().any(|cap| cap.starts_with("octos."))
                && mode(&crate::octos_service::status()) == Mode::Off;
            self.view.widget(cx, ids!(ai_invite)).set_visible(cx, ai);
        }
        self.view.redraw(cx);
    }

    fn switch_import_tab(&mut self, cx: &mut Cx, ai: bool) {
        self.import_ui.ai = ai && !crate::octos_service::is_hosted();
        self.clear_import_secrets(cx);
        cx.set_key_focus(Area::Empty);
        self.view.view(cx, ids!(import_scroll)).set_scroll_pos(cx, dvec2(0., 0.));
        self.present_import(cx);
    }

    fn reset_selection(&mut self, cx: &mut Cx) {
        self.package = None;
        self.reviewed_room.clear();
        self.review_notice.clear();
        self.import_ui.manual = false;
        self.view.text_input(cx, ids!(import_form.room)).set_text(cx, "");
        self.sync_import_room_picker(cx);
        self.import_feedback(cx, ids!(import_feedback), "");
        self.import_feedback(cx, ids!(run_feedback), "");
        self.publish_to_assistant();
        self.present_import(cx);
    }

    pub(super) fn inspect_folder(&mut self, cx: &mut Cx) {
        self.import_feedback(cx, ids!(run_feedback), "");
        self.import_feedback(cx, ids!(import_feedback), "");
        if let Err(error) = self.review(cx) {
            let target = if self.package.is_some() { ids!(run_feedback) } else { ids!(import_feedback) };
            self.import_feedback(cx, target, friendly_error(&error));
        }
        self.present_import(cx);
    }

    pub(super) fn pump_import(&mut self, cx: &mut Cx) {
        if !self.view.widget(cx, ids!(import_form)).visible() || self.lease.is_some() { return; }
        if self.import_ui.epoch != crate::account_session::epoch() || crate::account_session::is_closing() {
            self.clear_import_secrets(cx);
            self.show_catalog(cx);
            return;
        }
        let Some(rx) = &self.import_ui.picker else { return };
        let choice = match rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err("dialog_failed"),
        };
        self.import_ui.picker = None;
        match choice {
            Ok(Some(path)) => {
                self.reset_selection(cx);
                self.view.text_input(cx, ids!(import_form.path)).set_text(cx, &path.to_string_lossy());
                self.inspect_folder(cx);
            }
            Ok(None) => {}
            Err(error) => {
                self.import_feedback(cx, ids!(import_feedback), friendly_error(error));
                self.present_import(cx);
            }
        }
    }

    pub(super) fn refresh_review_room(&mut self, cx: &mut Cx) {
        if self.package.as_ref().is_some_and(|p| !p.is_verified() && p.builtin_id().is_none()) {
            if let Err(error) = self.sync_review(cx) {
                self.import_feedback(cx, ids!(run_feedback), friendly_error(&error));
            } else {
                self.import_feedback(cx, ids!(run_feedback), "");
            }
        }
        self.present_import(cx);
    }

    pub(super) fn import_actions(&mut self, cx: &mut Cx, actions: &Actions) {
        if self.import_ui.epoch != crate::account_session::epoch() || crate::account_session::is_closing() {
            self.show_catalog(cx);
            return;
        }
        let clicked = |id: LiveId| self.view.button(cx, &[id]).clicked(actions);
        let local_tab = clicked(id!(local_tab));
        if local_tab || clicked(id!(ai_tab)) || clicked(id!(setup_ai)) {
            if self.import_ui.ai == local_tab {
                self.switch_import_tab(cx, !local_tab);
            }
            return;
        }
        if self.import_ui.ai {
            for (id, choice) in [(id!(mode_off), Mode::Off), (id!(mode_local), Mode::Local),
                (id!(mode_remote), Mode::Remote)] {
                if clicked(id) {
                    if self.import_ui.mode == choice { return; }
                    self.import_ui.mode = choice;
                    cx.set_key_focus(Area::Empty);
                    self.clear_import_secrets(cx);
                    self.import_feedback(cx, ids!(ai_feedback), "");
                    self.present_import(cx);
                    return;
                }
            }
            let result = match self.import_ui.mode {
                Mode::Local if clicked(id!(use_local)) => self.use_local(cx),
                Mode::Remote if clicked(id!(connect)) => self.connect(cx),
                Mode::Off if clicked(id!(turn_off)) => crate::octos_service::turn_off(),
                _ => return,
            };
            let feedback = match result {
                Ok(()) => tr("AI service settings updated."),
                Err(e) if e.starts_with("Enter ") || e.contains("runtime") || e.contains("provider name") => friendly_error(&e),
                Err(_) => tr("Could not update the AI service. Check your settings and try again."),
            };
            self.import_feedback(cx, ids!(ai_feedback), feedback);
            self.present_import(cx);
            return;
        }
        #[cfg(any(target_os = "macos", target_os = "windows", all(target_os = "linux", not(target_env = "ohos"))))]
        if clicked(id!(browse_folder)) && self.import_ui.picker.is_none() {
            let (tx, rx) = mpsc::channel();
            self.import_ui.picker = Some(rx);
            choose_folder(self.import_ui.epoch, tx);
            return;
        }
        let path = self.view.text_input(cx, ids!(import_form.path));
        let inspect = clicked(id!(review)) || clicked(id!(reread)) || path.returned(actions).is_some();
        let run = clicked(id!(run));
        let toggle = clicked(id!(manual_room_toggle));
        if path.changed(actions).is_some() {
            self.reset_selection(cx);
        }
        if inspect {
            self.inspect_folder(cx);
        } else if toggle {
            self.import_ui.manual = !self.import_ui.manual;
            self.present_import(cx);
        } else if let Some(index) = self.view.drop_down(cx, ids!(import_form.room_picker)).selected(actions) {
            self.select_import_room(cx, index);
        } else if self.view.text_input(cx, ids!(import_form.room)).changed(actions).is_some() {
            self.sync_import_room_picker(cx);
            self.refresh_review_room(cx);
        } else if run && self.package.as_ref().is_some_and(|p| !p.is_verified() && p.builtin_id().is_none()) {
            self.refresh_review_room(cx);
            if self.view.widget(cx, ids!(run_feedback)).visible() { return; }
            if let Err(error) = self.run(cx) && !self.startup_failed {
                self.stop(cx);
                self.import_feedback(cx, ids!(run_feedback), friendly_error(&error));
                self.present_import(cx);
            }
        }
        for (key, row) in self.view.flat_list(cx, ids!(saved_apps)).items_with_actions(actions) {
            let Some(app) = self.imported_apps.iter().find(|app| LiveId::from_str(&app.id) == key) else { continue };
            let id = app.id.clone();
            let result = if row.button(cx, ids!(saved_open)).clicked(actions) {
                self.open_imported(cx, &id)
            } else if row.button(cx, ids!(saved_configure)).clicked(actions) {
                self.configure_imported(cx, &id)
            } else if row.button(cx, ids!(saved_remove)).clicked(actions) {
                let result = self.remove_imported(cx, &id);
                self.present_import(cx);
                result
            } else { continue };
            if let Err(error) = result && !self.startup_failed {
                if self.lease.is_some() { self.stop(cx); }
                self.import_feedback(cx, ids!(import_feedback), friendly_error(&error));
                self.present_import(cx);
                self.view.view(cx, ids!(import_scroll)).set_scroll_pos(cx, dvec2(0., 0.));
            }
            break;
        }
    }

    pub(super) fn draw_saved_apps(&self, cx: &mut Cx2d, list: &mut FlatList) {
        for app in &self.imported_apps {
            let Some(row) = list.item(cx, LiveId::from_str(&app.id), id!(Entry)) else { continue };
            row.label(cx, ids!(saved_name)).set_text(cx, &app.name);
            let room = app.room.as_deref().unwrap_or_else(|| tr("No room access"));
            row.label(cx, ids!(saved_meta)).set_text(cx, &format!("v{} · {room}", app.version));
            row.label(cx, ids!(saved_path)).set_text(cx, &app.source_path);
            row.draw_all(cx, &mut Scope::empty());
        }
        list.items.retain_visible();
    }
}

pub(super) fn folder(path: &str) -> Result<&Path, String> {
    let root = Path::new(path.trim());
    if path.trim().is_empty() { return Err("empty_path".into()); }
    if !root.is_dir() { return Err("missing_folder".into()); }
    if !root.join("manifest.json").is_file() { return Err("missing_manifest".into()); }
    if !root.join("main.splash").is_file() && !root.join("page.card").is_file() {
        return Err("missing_entry".into());
    }
    Ok(root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use makepad_widgets::makepad_draw::cx_draw::CxDraw;

    #[test]
    fn assistant_status_explains_modes_without_internal_names() {
        let off = "The assistant is off. Choose this device or a server in the assistant settings.";
        assert!(service_status(Language::Chinese, off).contains("未启用"));
        assert!(service_status(Language::English, off).contains("AI service is off"));
        assert!(service_status(Language::Chinese, "Assistant (this device): starts on first use").contains("首次使用"));
        let ready = "Assistant (your server) · provider/model: ready";
        assert!(service_status(Language::Chinese, ready).contains("provider/model · 就绪"));
        assert!(service_status(Language::English, ready).contains("provider/model · Ready"));
        assert!(!service_status(Language::Chinese, "Assistant (your server): failed: internal message").contains("internal"));
    }

    #[test]
    fn import_uses_full_panel_and_inspects_picker_result_before_ai_setup() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (mut panel, value) = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::i18n::install(vm);
            makepad_code_editor::script_mod(vm);
            crate::shared::script_mod(vm);
            crate::miniapps::script_mod(vm);
            let value = vm.eval(script! {use mod.prelude.widgets.* use mod.widgets.* MiniAppsPanel{}});
            (MiniAppsPanel::script_from_value(vm, value), value)
        });
        panel.open = true;
        panel.show_import(&mut cx);
        cx.with_vm(|vm| panel.script_apply(vm, &Apply::Rebake, &mut Scope::empty(), value));
        assert!(panel.view.widget(&cx, ids!(import_form)).visible());
        assert!(!panel.view.widget(&cx, ids!(app_content)).visible());
        assert!(panel.view.widget(&cx, ids!(local_page)).visible());
        assert!(!panel.view.widget(&cx, ids!(import_form.core)).visible());
        let size = dvec2(390., 760.);
        let pass = DrawPass::new(&mut cx);
        pass.set_size(&mut cx, size);
        let mut list = DrawList2d::new(&mut cx);
        {
            let event = DrawEvent::default();
            let mut draw = CxDraw::new(&mut cx, &event);
            let mut cx2d = Cx2d::new(&mut draw);
            cx2d.begin_pass(&pass, None);
            list.begin_always(&mut cx2d);
            cx2d.begin_root_turtle(size, Layout::flow_overlay());
            panel.draw_all(&mut cx2d, &mut Scope::empty());
            cx2d.end_pass_sized_turtle();
            list.end(&mut cx2d);
            cx2d.end_pass(&pass);
        }
        assert!(panel.view.view(&cx, ids!(import_form)).area().rect(&cx).size.y > 600.);
        let click = |panel: &mut MiniAppsPanel, cx: &mut Cx, path: &[LiveId]| {
            let uid = panel.view.button(cx, path).widget_uid();
            let actions = cx.capture_actions(|cx| cx.widget_action(uid, ButtonAction::Clicked(KeyModifiers::default())));
            panel.handle_event(cx, &Event::Actions(actions), &mut Scope::empty());
        };
        click(&mut panel, &mut cx, ids!(import_form.buttons.review));
        assert!(panel.view.widget(&cx, ids!(import_feedback)).visible());
        assert!(!panel.view.widget(&cx, ids!(permissions_card)).visible());
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/miniapps/matrix-octos-script");
        let (tx, rx) = mpsc::channel();
        panel.import_ui.picker = Some(rx);
        tx.send(Ok(Some(path.clone()))).unwrap();
        panel.pump_import(&mut cx);
        assert_eq!(panel.view.text_input(&cx, ids!(import_form.path)).text(), path.to_string_lossy());
        assert!(panel.view.widget(&cx, ids!(permissions_card)).visible());
        assert!(!panel.view.widget(&cx, ids!(import_feedback)).visible());
        assert!(panel.view.widget(&cx, ids!(import_form.buttons.review)).visible());

        click(&mut panel, &mut cx, ids!(ai_tab));
        assert!(panel.view.widget(&cx, ids!(import_form.core)).visible());
        assert!(!panel.view.widget(&cx, ids!(local_page)).visible());
        assert!(!panel.view.label(&cx, ids!(assistant_status)).text().is_empty());
        click(&mut panel, &mut cx, ids!(mode_local));
        assert_eq!(panel.view.widget(&cx, ids!(local_fields)).visible(), cfg!(feature = "octos-local"));
        assert!(!panel.view.widget(&cx, ids!(remote_fields)).visible());
        click(&mut panel, &mut cx, ids!(mode_remote));
        assert!(!panel.view.widget(&cx, ids!(local_fields)).visible());
        assert_eq!(panel.view.widget(&cx, ids!(remote_fields)).visible(), cfg!(feature = "octos-remote"));
        click(&mut panel, &mut cx, ids!(mode_off));
        assert!(panel.view.widget(&cx, ids!(local_buttons.turn_off)).visible());
        assert!(!panel.view.widget(&cx, ids!(remote_fields)).visible());
        click(&mut panel, &mut cx, ids!(local_tab));
        assert!(panel.view.widget(&cx, ids!(permissions_card)).visible());
        assert!(panel.package.is_some() && panel.lease.is_none());

        // The input may still own focus on Return. Validate its latest text even
        // when no TextInputAction::Changed was delivered before Run.
        let room = panel.view.text_input(&cx, ids!(import_form.room));
        room.set_text(&mut cx, "bad-id");
        assert_eq!(panel.run(&mut cx).unwrap_err(), "Invalid Matrix room ID");
        room.set_text(&mut cx, "!new:example.org");
        let _ = panel.run(&mut cx);
        assert_eq!(panel.reviewed_room, "!new:example.org");
        assert!(panel.review_notice.contains("Allowed room: !new:example.org"));
    }
}
