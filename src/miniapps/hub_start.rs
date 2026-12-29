//! A separate subscription makes the pending launch local to one panel.
//! Back drops its receiver. Late replies cannot reach a later launch of the same app.
use super::*;
use crate::miniapps::catalog_worker::{Command, Outcome, Worker};
use crate::miniapps::library::account_library_root;
use crate::miniapps::package::PreparedPackage;
use rinx_miniapp_catalog::{App, Consent, VerifiedBundle};

pub(super) struct HubStart {
    pub(super) app: App,
    pub(super) account: String,
    epoch: u64,
    revision: u64,
    worker: Worker,
}

impl HubStart {
    pub(super) fn current(&self) -> bool {
        self.epoch == crate::account_session::epoch()
            && self.revision == crate::sliding_sync::client_revision()
            && crate::sliding_sync::current_user_id().is_some_and(|id| id.as_str() == self.account)
    }

    fn result(&self) -> Option<Result<PreparedPackage, String>> {
        loop {
            match self.worker.receive.try_recv() {
                Ok(reply) => match reply.result {
                    Ok(Outcome::Prepared(prepared)) if reply.job == 1 && prepared.0.manifest.id == self.app.id => {
                        return Some(Ok(prepared));
                    }
                    Ok(Outcome::Prepared(_)) | Ok(Outcome::Opened(_)) | Ok(Outcome::Updated) => continue,
                    Err(error) => return Some(Err(error)),
                },
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    return Some(Err("App Hub worker stopped; reopen Mini apps".into()));
                }
            }
        }
    }
}

impl MiniAppsPanel {
    pub(super) fn open_hub_app(&mut self, cx: &mut Cx, app: App, account: String) {
        if crate::sliding_sync::current_user_id().is_none_or(|id| id.as_str() != account) {
            return;
        }
        if matches!(app.status, rinx_miniapp_catalog::Status::Unavailable(_)) {
            return;
        }
        let worker = Worker::new(account_library_root(&account));
        let consent = Consent { id: app.id.clone(), entry: app.consent.clone() };
        let snapshots_dir = crate::app_data_dir().join("miniapps/imports");
        if let Err(error) = worker.request(1, Command::PrepareLaunch { consent, snapshots_dir }) {
            self.view.mini_app_library(cx, ids!(library)).launch_error(cx, &error);
            return;
        }
        self.stop(cx);
        self.view.mini_app_library(cx, ids!(library)).deactivate(cx);
        self.showing_hub = false;
        self.showing_catalog = false;
        self.return_to_hub = true;
        self.about = Some(AboutInfo::loading(&app));
        self.hub_start = Some(HubStart {
            app, account, worker,
            epoch: crate::account_session::epoch(),
            revision: crate::sliding_sync::client_revision(),
        });
        self.show_hub_loading(cx);
    }

    pub(super) fn show_hub_loading(&mut self, cx: &mut Cx) {
        let Some(start) = &self.hub_start else { return };
        for path in [ids!(library), ids!(catalog), ids!(import_form), ids!(app_content), ids!(notice)] {
            self.view.widget(cx, path).set_visible(cx, false);
        }
        self.view.view(cx, ids!(hub_loading)).set_visible(cx, true);
        self.view.widget(cx, ids!(hub_spinner)).set_visible(cx, true);
        self.view.label(cx, ids!(hub_name)).set_text(cx, &start.app.name);
        let image = self.view.image(cx, ids!(hub_image));
        let loaded = match start.app.icon.as_deref() {
            Some(url) if url.starts_with("https://") => image.load_image_http_by_url_async(cx, url).is_ok(),
            Some(path) if !path.is_empty() => image.load_image_file_by_path_async(cx, std::path::Path::new(path)).is_ok(),
            _ => false,
        };
        image.set_visible(cx, loaded);
        self.view.widget(cx, ids!(hub_fallback)).set_visible(cx, !loaded);
        self.view.redraw(cx);
    }

    pub(super) fn cancel_hub_start(&mut self, cx: &mut Cx) {
        if self.hub_start.take().is_some() {
            self.view.view(cx, ids!(hub_loading)).set_visible(cx, false);
            self.view.widget(cx, ids!(hub_spinner)).set_visible(cx, false);
        }
    }

    pub(super) fn advance_hub_start(&mut self, cx: &mut Cx) {
        let Some(start) = &self.hub_start else { return };
        if !start.current() {
            self.show_hub(cx);
            return;
        }
        if self.more_open || self.about_open { return; }
        if let Some(result) = start.result() {
            let origin = (
                start.app.id.clone(),
                start.app.publisher.clone(),
                start.app.repository.clone(),
            );
            match result {
                Ok(prepared) => self.mount_hub_prepared(cx, prepared, origin),
                Err(error) => self.hub_error(cx, &error),
            }
        }
    }

    fn mount_hub_prepared(
        &mut self,
        cx: &mut Cx,
        prepared: PreparedPackage,
        origin: (String, String, String),
    ) {
        self.return_to_hub = true;
        self.reviewed_room.clear();
        self.view.text_input(cx, ids!(import_form.room)).set_text(cx, "");
        self.sync_import_room_picker(cx);
        self.catalog_origin = Some(origin);
        self.package = Some((*prepared.0).clone());
        if let Err(error) = self.run(cx) && !self.startup_failed {
            self.hub_error(cx, &error);
        }
    }

    pub(super) fn mount_hub_bundle(&mut self, cx: &mut Cx, bundle: VerifiedBundle, room: Option<String>) {
        self.return_to_hub = true;
        self.reviewed_room = room.unwrap_or_default();
        self.view.text_input(cx, ids!(import_form.room)).set_text(cx, &self.reviewed_room);
        self.sync_import_room_picker(cx);
        self.catalog_origin = Some((bundle.manifest.id.clone(), bundle.publisher.clone(),
            self.view.mini_app_library(cx, ids!(library)).repository(&bundle.manifest.id).unwrap_or_default()));
        let result = Package::load_verified(bundle, &crate::app_data_dir().join("miniapps/imports"))
            .and_then(|package| {
                self.package = Some(package);
                self.run(cx)
            });
        if let Err(error) = result && !self.startup_failed {
            self.hub_error(cx, &error);
        }
    }

    fn hub_error(&mut self, cx: &mut Cx, error: &str) {
        self.show_hub(cx);
        self.view.mini_app_library(cx, ids!(library)).launch_error(cx, error);
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use makepad_widgets::makepad_draw::cx_draw::CxDraw;
    use rinx_miniapp_catalog::{Client, Source, Status, hub::HubKey};

    fn draw(cx: &mut Cx, panel: &mut MiniAppsPanel) {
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
    }

    #[test]
    fn hub_loading_is_full_bleed_and_back_and_close_discard_pending_launch() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut panel = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let value = vm.eval(script! {use mod.widgets.* MiniAppsPanel{}});
            MiniAppsPanel::script_from_value(vm, value)
        });
        let dir = tempfile::tempdir().unwrap();
        let pending = || {
            let root = dir.path().join("local");
            let source = Source::Directory(dir.path().join("hub"));
            let worker = Worker::connect(root, move |root, platform| {
                Client::new(root, source, HubKey::generate().public_hex(), platform)
            });
            HubStart {
                app: App {
                    id: "demo".into(), name: "Demo".into(), version: "1".into(),
                    subtitle: String::new(), description: String::new(), publisher: String::new(),
                    repository: String::new(), permissions: vec![],
                    needs_conversation_grant: false, icon: None,
                    status: Status::Available, installed: false, consent: String::new(),
                },
                account: "@reader:example.org".into(), epoch: crate::account_session::epoch(),
                revision: crate::sliding_sync::client_revision(), worker,
            }
        };
        panel.open = true;
        panel.return_to_hub = true;
        panel.hub_start = Some(pending());
        panel.show_hub_loading(&mut cx);
        panel.notice(&mut cx, "");
        draw(&mut cx, &mut panel);
        assert!(!panel.view.widget(&cx, ids!(notice)).visible());
        assert!(panel.view.label(&cx, ids!(header.title)).text().is_empty());
        let rect = panel.view.widget(&cx, ids!(hub_loading)).area().rect(&cx);
        assert_eq!((rect.pos.x, rect.size.x, rect.pos.y + rect.size.y), (0., 390., 844.));
        assert!(panel.view.widget(&cx, ids!(hub_spinner)).visible());
        panel.modal_host = true;
        draw(&mut cx, &mut panel);
        assert_eq!(panel.view.label(&cx, ids!(header.title)).text(), "Demo");
        assert_eq!(panel.view.widget(&cx, ids!(header)).area().rect(&cx).size.y, 44.);
        panel.tab_hosted = true;
        panel.modal_host = false;
        draw(&mut cx, &mut panel);
        assert!(!panel.view.widget(&cx, ids!(header)).visible());
        assert!(!panel.view.widget(&cx, ids!(header_line)).visible());
        assert_eq!(panel.view.widget(&cx, ids!(hub_loading)).area().rect(&cx).size.y, 844.);
        panel.set_more_open(&mut cx, true);
        assert!(panel.view.widget(&cx, ids!(more_about_tile)).visible());
        panel.set_more_open(&mut cx, false);
        assert!(!panel.navigate_back(&mut cx));
        assert!(panel.showing_hub && panel.hub_start.is_none());
        assert!(!panel.view.widget(&cx, ids!(hub_spinner)).visible());
        panel.hub_start = Some(pending());
        panel.close_panel(&mut cx);
        assert!(panel.hub_start.is_none());
    }

    #[test]
    fn desktop_splash_canvas_fills_the_surface_below_the_header() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut panel = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let value = vm.eval(script! {use mod.widgets.* MiniAppsPanel{}});
            MiniAppsPanel::script_from_value(vm, value)
        });
        panel.open = true;
        panel.showing_catalog = false;
        panel.view.view(&cx, ids!(catalog)).set_visible(&mut cx, false);
        panel.view.view(&cx, ids!(import_form)).set_visible(&mut cx, false);
        panel.view.view(&cx, ids!(app_content)).set_visible(&mut cx, true);
        let authority = rinx_miniapp_core::SessionAuthority::default();
        panel.lease = Some(authority.issue(
            InstanceId { app: "demo".into(), account: "alice".into(), room: None, generation: 1 },
            Default::default(), Default::default(), Instant::now() + Duration::from_secs(60),
        ));
        panel.notice(&mut cx, "");
        draw(&mut cx, &mut panel);
        let line = panel.view.widget(&cx, ids!(header_line)).area().rect(&cx);
        let canvas = panel.view.widget(&cx, ids!(app_content)).area().rect(&cx);
        assert_eq!(canvas.pos.y, line.pos.y + line.size.y);
        assert_eq!((canvas.pos.x, canvas.size.x, canvas.pos.y + canvas.size.y), (0., 390., 844.));
    }
}
