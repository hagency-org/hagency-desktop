//! A cold built-in start belongs to the panel that drew its opening page.
//! The frame token is issued *after* that draw, never in the click handler.
use super::*;
use crate::system_apps::{PackedApp, SPACE_PULSE_ID};
use crate::miniapps::palpo::APP_ID;

pub(super) struct BuiltinStart {
    pub(super) app: &'static PackedApp,
    pub(super) frame: NextFrame,
    epoch: u64,
    client_revision: u64,
}

impl MiniAppsPanel {
    pub(super) fn open_builtin(&mut self, cx: &mut Cx, index: usize) -> Result<(), String> {
        let app = crate::system_apps::apps()
            .get(index)
            .ok_or("Unknown built-in app")?;
        let id = app.manifest.id.as_str();
        if app.native.is_some() {
            self.stop(cx);
            cx.action(MiniAppsAction::Close);
            crate::system_apps::launch_native(cx, app);
            return Ok(());
        }
        if self
            .opening
            .as_ref()
            .is_some_and(|start| start.app.manifest.id == id)
        {
            return Ok(());
        }
        self.sweep_parked(cx, Instant::now());
        if id == APP_ID && self.parked.is_some() && self.is_builtin_panel() {
            // Keep the sealed package and the heap. run still checks the package,
            // issues fresh authority and validates the heap before resuming.
            return self
                .run(cx)
                .inspect_err(|error| self.builtin_error(cx, error));
        }
        self.stop(cx);
        self.restyle_card = false;
        self.package = None;
        self.review_notice.clear();
        self.reviewed_room.clear();
        self.view
            .text_input(cx, ids!(import_form.room))
            .set_text(cx, "");
        self.publish_to_assistant();
        if !matches!(id, APP_ID | SPACE_PULSE_ID) {
            let package =
                Package::load_builtin(id, &crate::app_data_dir().join("miniapps/imports"))?;
            self.show_import(cx);
            return self.review_package(cx, package);
        }
        // A room board's host needs a synchronous Result to fall back to chat.
        if self.board.is_some() {
            return self.start_builtin(cx, app).inspect_err(|_| self.stop(cx));
        }
        if id != APP_ID {
            self.direct_agent = false;
        }
        self.showing_catalog = false;
        self.showing_hub = false;
        self.header_cache = None;
        self.view.mini_app_library(cx, ids!(library)).deactivate(cx);
        self.opening = Some(BuiltinStart {
            app,
            frame: NextFrame::default(),
            epoch: crate::account_session::epoch(),
            client_revision: crate::sliding_sync::client_revision(),
        });
        self.show_opening(cx);
        Ok(())
    }

    pub(super) fn set_opening_visible(&self, cx: &mut Cx, visible: bool) {
        self.view
            .view(cx, ids!(builtin_loading))
            .set_visible(cx, visible);
        // The spinner also receives timers while its parent is hidden.
        self.view
            .widget(cx, ids!(opening_spinner))
            .set_visible(cx, visible);
    }

    pub(super) fn show_opening(&mut self, cx: &mut Cx) {
        let Some(start) = &self.opening else { return };
        for path in [
            ids!(library),
            ids!(catalog),
            ids!(import_form),
            ids!(app_content),
            ids!(hagency_review),
            ids!(notice),
        ] {
            self.view.widget(cx, path).set_visible(cx, false);
        }
        self.set_opening_visible(cx, true);
        let agent = start.app.manifest.id == APP_ID;
        self.view
            .widget(cx, ids!(loading_agent))
            .set_visible(cx, agent);
        self.view
            .widget(cx, ids!(loading_pulse))
            .set_visible(cx, !agent);
        self.view.redraw(cx);
    }

    pub(super) fn advance_opening(&mut self, cx: &mut Cx, event: &Event) {
        if !self
            .opening
            .as_ref()
            .is_some_and(|start| start.frame.is_event(event).is_some())
        {
            return;
        }
        let start = self.opening.take().unwrap();
        self.set_opening_visible(cx, false);
        if start.epoch != crate::account_session::epoch()
            || crate::account_session::is_closing()
            || crate::sliding_sync::account_changing()
            || crate::logout::logout_state_machine::is_logout_in_progress()
            || start.client_revision != crate::sliding_sync::client_revision()
        {
            self.show_catalog(cx);
            return;
        }
        if let Err(error) = self.start_builtin(cx, start.app) {
            if start.app.manifest.id == APP_ID {
                self.builtin_error(cx, &error);
            } else {
                if self.return_to_hub {
                    self.show_hub(cx);
                } else {
                    self.show_catalog(cx);
                }
                self.notice(cx, &error);
            }
        }
        self.view.redraw(cx);
    }

    fn start_builtin(&mut self, cx: &mut Cx, app: &PackedApp) -> Result<(), String> {
        // These sealed apps start without a review or import-room picker.
        self.package = Some(Package::load_builtin(
            &app.manifest.id,
            &crate::app_data_dir().join("miniapps/imports"),
        )?);
        self.run(cx)
    }

    fn builtin_error(&mut self, cx: &mut Cx, error: &str) {
        self.stop(cx);
        // Package admission can fail before there is a package to identify.
        if self.package.is_none() {
            self.direct_agent = true;
        }
        self.notice(cx, error);
        self.present_review_controls(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use makepad_widgets::makepad_draw::cx_draw::CxDraw;

    fn fixture() -> (Cx, MiniAppsPanelRef) {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let panel = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::i18n::install(vm);
            makepad_code_editor::script_mod(vm);
            crate::shared::script_mod(vm);
            crate::miniapps::script_mod(vm);
            vm.bx.captured_errors = Some(Vec::new());
            let template = script_eval!(vm, { mod.widgets.MiniAppsPanel { modal_host: true } });
            let widget = WidgetRef::script_from_value(vm, template);
            widget.register_as_ui_root(vm);
            let errors = vm.take_errors();
            assert!(errors.is_empty(), "{errors:?}");
            widget.as_mini_apps_panel()
        });
        (cx, panel)
    }

    fn draw(cx: &mut Cx, panel: &MiniAppsPanelRef) -> NextFrame {
        let mut panel = panel.borrow_mut().unwrap();
        let size = dvec2(390.0, 844.0);
        let pass = DrawPass::new(cx);
        pass.set_size(cx, size);
        let mut list = DrawList2d::new(cx);
        let event = DrawEvent::default();
        let mut draw = CxDraw::new(cx, &event);
        let mut cx2d = Cx2d::new(&mut draw);
        cx2d.begin_pass(&pass, None);
        list.begin_always(&mut cx2d);
        cx2d.begin_root_turtle(size, Layout::flow_overlay());
        panel.draw_all(&mut cx2d, &mut Scope::empty());
        cx2d.end_pass_sized_turtle();
        list.end(&mut cx2d);
        cx2d.end_pass(&pass);
        let frame = panel.opening.as_ref().unwrap().frame;
        assert_ne!(frame, NextFrame::default());
        frame
    }

    fn frame(token: NextFrame) -> Event {
        Event::NextFrame(NextFrameEvent {
            set: [token].into_iter().collect(),
            ..Default::default()
        })
    }

    #[test]
    fn opening_is_draw_gated_idempotent_and_cancelled_on_close_or_replacement() {
        struct ResetLanguage(Language);
        impl Drop for ResetLanguage {
            fn drop(&mut self) {
                let mut cx = Cx::new(Box::new(|_, _| {}));
                let _ = crate::i18n::set_language(&mut cx, self.0);
            }
        }

        let _language = ResetLanguage(crate::i18n::language());
        let (mut cx, panel) = fixture();
        crate::i18n::set_language(&mut cx, Language::Chinese).unwrap();
        panel.action(&mut cx, ModalRef::default(), &MiniAppsAction::OpenAgent);
        assert_eq!(panel.current_app().unwrap().0, APP_ID);
        {
            let mut inner = panel.borrow_mut().unwrap();
            assert_eq!(inner.current_header_title(&cx), "Agent");
            assert!(inner.palpo_action.is_none());
            assert!(inner.view.view(&cx, ids!(builtin_loading)).visible());
            assert!(!inner.view.view(&cx, ids!(import_form)).visible());
            assert!(!inner.view.view(&cx, ids!(catalog)).visible());
            assert_eq!(inner.opening.as_ref().unwrap().frame, NextFrame::default());
            let unrelated = cx.new_next_frame();
            inner.handle_event(&mut cx, &frame(unrelated), &mut Scope::empty());
            assert!(inner.package.is_none() && inner.lease.is_none());
        }
        let first = draw(&mut cx, &panel);
        panel.action(&mut cx, ModalRef::default(), &MiniAppsAction::OpenAgent);
        for (action, target) in [
            (MiniAppsAction::OpenPalpo("link".into()), "link"),
            (MiniAppsAction::OpenPalpo("newer".into()), "newer"),
            (MiniAppsAction::OpenAgent, "newer"),
        ] {
            panel.action(&mut cx, ModalRef::default(), &action);
            let inner = panel.borrow().unwrap();
            assert_eq!(inner.palpo_action.as_deref(), Some(target));
            assert_eq!(inner.opening.as_ref().unwrap().frame, first);
        }
        assert_eq!(draw(&mut cx, &panel), first);
        {
            let inner = panel.borrow().unwrap();
            assert_eq!(
                inner.view.label(&cx, ids!(header.title)).text(),
                crate::i18n::tr("Agent")
            );
            assert!(
                inner
                    .view
                    .widget(&cx, ids!(loading_agent))
                    .area()
                    .rect(&cx)
                    .size
                    .x
                    > 0.0
            );
            assert!(inner.package.is_none());
        }
        panel.script_visibility(&mut cx, false);
        panel
            .borrow_mut()
            .unwrap()
            .handle_event(&mut cx, &frame(first), &mut Scope::empty());
        assert!(panel.borrow().unwrap().package.is_none());
        panel.script_visibility(&mut cx, true);
        let second = draw(&mut cx, &panel);
        assert_ne!(first, second);
        panel.action(&mut cx, ModalRef::default(), &MiniAppsAction::Close);
        assert!(!panel.is_opening());
        panel.action(
            &mut cx,
            ModalRef::default(),
            &MiniAppsAction::OpenPalpo("link".into()),
        );
        let third = draw(&mut cx, &panel);
        let mut inner = panel.borrow_mut().unwrap();
        inner.handle_event(&mut cx, &frame(second), &mut Scope::empty());
        assert_eq!(inner.opening.as_ref().unwrap().frame, third);
        assert!(inner.package.is_none());
        let pulse = crate::system_apps::apps()
            .iter()
            .position(|a| a.manifest.id == SPACE_PULSE_ID)
            .unwrap();
        inner.open_builtin(&mut cx, pulse).unwrap();
        inner.handle_event(&mut cx, &frame(third), &mut Scope::empty());
        assert_eq!(
            inner.opening.as_ref().unwrap().app.manifest.id,
            SPACE_PULSE_ID
        );
        inner.show_catalog(&mut cx);
        assert!(inner.opening.is_none());
        assert!(!inner.view.view(&cx, ids!(builtin_loading)).visible());
    }

    #[test]
    fn opening_does_not_cross_a_client_change() {
        let (mut cx, panel) = fixture();
        panel.action(
            &mut cx,
            ModalRef::default(),
            &MiniAppsAction::OpenPalpo("link".into()),
        );
        let token = draw(&mut cx, &panel);
        let mut inner = panel.borrow_mut().unwrap();
        // Change only the captured revision, never another test's client.
        inner.opening.as_mut().unwrap().client_revision ^= 1;
        inner.handle_event(&mut cx, &frame(token), &mut Scope::empty());
        assert!(inner.opening.is_none() && inner.package.is_none() && inner.lease.is_none());
        assert!(inner.palpo_action.is_none() && inner.showing_catalog);
        assert!(!inner.view.view(&cx, ids!(builtin_loading)).visible());
    }

    #[test]
    fn failed_start_leaves_loading_and_retry_uses_a_new_frame() {
        let (mut cx, panel) = fixture();
        panel.action(
            &mut cx,
            ModalRef::default(),
            &MiniAppsAction::OpenPalpo("link".into()),
        );
        let token = draw(&mut cx, &panel);
        let mut inner = panel.borrow_mut().unwrap();
        // No signed-in Matrix account in this fixture.
        inner.handle_event(&mut cx, &frame(token), &mut Scope::empty());
        assert!(inner.opening.is_none());
        assert!(!inner.view.view(&cx, ids!(builtin_loading)).visible());
        assert!(!inner.view.widget(&cx, ids!(opening_spinner)).visible());
        assert!(inner.view.view(&cx, ids!(hagency_review)).visible());
        assert!(!inner.notice_text.is_empty());
        let retry = inner.view.button(&cx, ids!(hagency_run)).widget_uid();
        let actions = cx.capture_actions(|cx| {
            cx.widget_action(retry, ButtonAction::Clicked(KeyModifiers::default()))
        });
        inner.handle_event(&mut cx, &Event::Actions(actions), &mut Scope::empty());
        assert!(inner.opening_agent());
        assert!(!inner.view.view(&cx, ids!(hagency_review)).visible());
        drop(inner);
        assert_ne!(draw(&mut cx, &panel), token);
    }

    #[test]
    fn cold_start_installs_shipped_root_and_parked_reopen_skips_loading() {
        struct RestoreClient(Option<matrix_sdk::Client>);
        impl Drop for RestoreClient {
            fn drop(&mut self) {
                crate::sliding_sync::test_set_current_client(self.0.take());
            }
        }
        let client = crate::sliding_sync::backend_runtime().block_on(async {
            let client = matrix_sdk::Client::builder()
                .homeserver_url("http://127.0.0.1:1")
                .sliding_sync_version_builder(matrix_sdk::sliding_sync::VersionBuilder::Native)
                .server_versions([ruma::api::MatrixVersion::V1_11])
                .build()
                .await
                .unwrap();
            client.matrix_auth().restore_session(serde_json::from_value(json!({
                "access_token": "fixture", "user_id": "@startup:example.org", "device_id": "START"
            })).unwrap(), Default::default()).await.unwrap();
            client
        });
        let _reset = RestoreClient(crate::sliding_sync::test_set_current_client(Some(client)));
        let (mut cx, panel) = fixture();
        let click = Instant::now();
        panel.action(
            &mut cx,
            ModalRef::default(),
            &MiniAppsAction::OpenPalpo("link".into()),
        );
        let token = draw(&mut cx, &panel);
        let drawn = click.elapsed();
        let (card, heap) = {
            let mut inner = panel.borrow_mut().unwrap();
            // Stop before pumping service requests. No live backend is involved.
            let launch = Instant::now();
            inner.advance_opening(&mut cx, &frame(token));
            eprintln!(
                "Agent modal loading draw: {drawn:?}, deferred start: {:?}",
                launch.elapsed()
            );
            assert!(inner.lease.is_some(), "{}", inner.notice_text);
            assert!(inner.opening.is_none());
            assert!(!inner.view.view(&cx, ids!(builtin_loading)).visible());
            assert!(inner.view.view(&cx, ids!(app_content)).visible());
            let card = inner.view.splash(&cx, ids!(card));
            assert!(hagency_root_installed(&card));
            // The real script requested service reads, so use a quiescent body
            // with exactly one refresh timer to exercise the panel's park path.
            card.set_text(&mut cx, "");
            card.set_text(
                &mut cx,
                "start_timeout(15, ||{}) draft := Label{text: \"kept\"}",
            );
            let heap = card.isolate_heap_key(&mut cx).unwrap();
            (card, heap)
        };
        panel.action(&mut cx, ModalRef::default(), &MiniAppsAction::Close);
        assert!(panel.parked_for_reopen());
        panel.action(
            &mut cx,
            ModalRef::default(),
            &MiniAppsAction::OpenPalpo("link".into()),
        );
        assert!(!panel.is_opening());
        assert!(panel.borrow().unwrap().lease.is_some());
        assert_eq!(card.isolate_heap_key(&mut cx), Some(heap));
        panel.borrow_mut().unwrap().stop(&mut cx);
    }
}
