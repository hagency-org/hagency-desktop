//! "+" → New room: optional Space selector defaulting to the currently selected
//! Space when writable, safe fallback for read-only/unverified spaces, Agent
//! space privacy coupling, journaled recovery, and viewport-safe layout.
use super::*;
use crate::home::project_tree::ProjectTreeChanged;
use matrix_sdk::ruma::{room_id, user_id};

fn dialog(cx: &mut Cx) -> NewRoomDialog {
    cx.with_vm(|vm| {
        crate::theme::tests::install(vm, crate::theme::Selection::default());
        crate::app::register_widgets(vm);
        vm.bx.captured_errors = Some(Vec::new());
        let value = script_eval!(vm, {mod.widgets.NewRoomDialog {}});
        let dialog = NewRoomDialog::script_from_value(vm, value);
        assert!(vm.take_errors().is_empty(), "the dialog's DSL evaluates without errors");
        dialog
    })
}

fn space_name(id: &str, name: &str) -> RoomNameId {
    RoomNameId::new(
        matrix_sdk::RoomDisplayName::Named(name.into()),
        OwnedRoomId::try_from(id).unwrap(),
    )
}

fn space_choice(
    id: &str,
    name: &str,
    can_link: bool,
    project_id: Option<&str>,
    remote_kind: Option<RemoteKind>,
) -> SpaceChoice {
    SpaceChoice {
        name: space_name(id, name),
        can_link,
        can_edit: can_link,
        topic: String::new(),
        project_id: project_id.map(str::to_owned),
        remote_kind,
    }
}

fn snapshot(projects_known: bool, spaces: Vec<SpaceChoice>) -> Snapshot {
    let mut data = Snapshot::default();
    data.projects_known = projects_known;
    data.spaces = spaces;
    data
}

fn draw_dialog(cx: &mut Cx, dialog: &mut NewRoomDialog, viewport: DVec2) {
    use makepad_widgets::makepad_draw::cx_draw::CxDraw;
    cx.redraw_all();
    let pass = DrawPass::new(cx);
    pass.set_size(cx, viewport);
    let mut list = DrawList2d::new(cx);
    let overlay = Overlay {
        draw_list: DrawList::new(cx),
    };
    let event = DrawEvent {
        redraw_all: true,
        ..DrawEvent::default()
    };
    let mut draw = CxDraw::new(cx, &event);
    let mut cx2d = Cx2d::new(&mut draw);
    cx2d.begin_pass(&pass, None);
    list.begin_always(&mut cx2d);
    overlay.begin(&mut cx2d);
    cx2d.begin_root_turtle(viewport, Layout::flow_overlay());
    dialog.draw_all(&mut cx2d, &mut Scope::empty());
    overlay.end(&mut cx2d);
    cx2d.end_pass_sized_turtle();
    list.end(&mut cx2d);
    cx2d.end_pass(&pass);
}

#[test]
fn a_new_room_is_a_plain_unencrypted_room_without_a_parent_space() {
    let config = new_room_config("  Design review ", " Weekly ", false, false);
    assert_eq!((config.name.as_str(), config.topic.as_str()), ("Design review", "Weekly"));
    assert!(!config.space && config.parent.is_none() && !config.encrypted && !config.public);
    let request = config.request().expect("no space is needed to create a room");
    assert!(request.initial_state.is_empty(), "no encryption state unless asked for");
    assert!(request.creation_content.is_none(), "a room, not a space");
}

#[test]
fn encryption_is_opt_in_and_never_combined_with_public() {
    let encrypted = new_room_config("Secrets", "", false, true);
    assert!(encrypted.encrypted && encrypted.request().unwrap().initial_state.len() == 1);
    let public = new_room_config("Lobby", "", true, true);
    assert!(public.public && !public.encrypted, "public wins over the encrypted preset");
    assert!(public.request().is_ok());
    assert!(new_room_config("   ", "", false, false).request().is_err(), "a name is required");
}

#[test]
fn agent_space_rooms_always_force_private_and_carry_parent_space() {
    let parent = room_id!("!agent-space:example.org").to_owned();
    let config = new_room_config_in_space("Sprint", "Daily", true, false, Some(parent.clone()), true);
    assert!(!config.public, "Agent space rooms cannot be public");
    assert!(!config.encrypted);
    assert_eq!(config.parent.as_ref(), Some(&parent));
    assert!(config.request().is_ok());
}

#[test]
fn the_form_opens_blank_with_every_toggle_off_and_create_waits_for_a_name() {
    let mut cx = Cx::new(Box::new(|_, _| {}));
    let mut dialog = dialog(&mut cx);
    dialog.view.check_box(&mut cx, ids!(encrypted)).set_active(&mut cx, true, Animate::No);
    dialog.view.check_box(&mut cx, ids!(bring_agent)).set_active(&mut cx, true, Animate::No);
    dialog.bring_agent = true;
    dialog.view.text_input(&mut cx, ids!(room_name)).set_text(&mut cx, "Old");
    dialog.open(&mut cx);
    assert!(!dialog.view.check_box(&mut cx, ids!(encrypted)).active(&cx), "encryption is off by default");
    assert!(!dialog.view.check_box(&mut cx, ids!(public)).active(&cx));
    assert!(!dialog.view.check_box(&mut cx, ids!(bring_agent)).active(&cx), "no Agent joins unless the owner ticks it");
    assert!(!dialog.bring_agent);
    assert_eq!(dialog.view.drop_down(&mut cx, ids!(parent_space)).selected_item(), 0);
    assert!(!dialog.view.button(&mut cx, ids!(create)).borrow().is_some_and(|b| b.enabled()), "no name yet");
    dialog.view.text_input(&mut cx, ids!(room_name)).set_text(&mut cx, "Team");
    dialog.render_create(&mut cx);
    assert!(dialog.view.button(&mut cx, ids!(create)).borrow().is_some_and(|b| b.enabled()));
    let config = dialog.config(&mut cx);
    assert!(!config.space && config.parent.is_none() && !config.encrypted);
}

#[test]
fn opening_inside_a_writable_space_preselects_that_space_and_sets_parent() {
    let mut cx = Cx::new(Box::new(|_, _| {}));
    let mut dialog = dialog(&mut cx);
    let community = space_name("!community:example.org", "Hagency Community");
    let snapshot = snapshot(
        true,
        vec![
            space_choice("!alpha:example.org", "Alpha", true, None, None),
            space_choice("!community:example.org", "Hagency Community", true, None, None),
        ],
    );

    dialog.open_with_space(&mut cx, Some(community.clone()));
    dialog.apply_loaded_spaces(&mut cx, Ok(snapshot), false);

    assert_eq!(dialog.view.drop_down(&mut cx, ids!(parent_space)).selected_item(), 2);
    assert!(dialog.view.view(&mut cx, ids!(public_field)).visible());
    assert!(!dialog.view.label(&mut cx, ids!(space_hint)).visible());

    dialog.view.text_input(&mut cx, ids!(room_name)).set_text(&mut cx, "Announcements");
    dialog.view.check_box(&mut cx, ids!(public)).set_active(&mut cx, true, Animate::No);
    let config = dialog.config(&mut cx);
    assert_eq!(config.parent.as_ref(), Some(community.room_id()));
    assert!(config.public);
}

#[test]
fn opening_inside_an_agent_space_preselects_it_hides_public_and_shows_hint() {
    let mut cx = Cx::new(Box::new(|_, _| {}));
    let mut dialog = dialog(&mut cx);
    let project_space = space_name("!proj:example.org", "Hagency Core");
    let snapshot = snapshot(
        true,
        vec![space_choice(
            "!proj:example.org",
            "Hagency Core",
            true,
            Some("prj_01"),
            None,
        )],
    );

    dialog.open_with_space(&mut cx, Some(project_space.clone()));
    dialog.view.check_box(&mut cx, ids!(public)).set_active(&mut cx, true, Animate::No);
    dialog.apply_loaded_spaces(&mut cx, Ok(snapshot), false);

    assert_eq!(dialog.view.drop_down(&mut cx, ids!(parent_space)).selected_item(), 1);
    assert!(!dialog.view.view(&mut cx, ids!(public_field)).visible(), "Agent space rooms cannot be public");
    assert!(!dialog.view.check_box(&mut cx, ids!(public)).active(&cx));
    assert!(dialog.view.label(&mut cx, ids!(space_hint)).visible());
    assert!(dialog.view.label(&mut cx, ids!(space_hint)).text().contains("Agent space"));

    dialog.view.text_input(&mut cx, ids!(room_name)).set_text(&mut cx, "Release");
    let config = dialog.config(&mut cx);
    assert_eq!(config.parent.as_ref(), Some(project_space.room_id()));
    assert!(!config.public);
    // The server service invitation is independent of opting into a personal Agent.
    assert!(!dialog.view.check_box(&mut cx, ids!(bring_agent)).active(&cx));
    assert!(!crate::hagency::bring_agent::should_auto_join(dialog.bring_agent, Default::default()));
}

#[test]
fn opening_without_a_selected_space_defaults_to_standalone_and_allows_manual_space_choice() {
    let mut cx = Cx::new(Box::new(|_, _| {}));
    let mut dialog = dialog(&mut cx);
    let snapshot = snapshot(
        true,
        vec![space_choice("!team:example.org", "Team Space", true, None, None)],
    );

    dialog.open_with_space(&mut cx, None);
    dialog.apply_loaded_spaces(&mut cx, Ok(snapshot), false);
    assert_eq!(dialog.view.drop_down(&mut cx, ids!(parent_space)).selected_item(), 0);
    assert!(dialog.config(&mut cx).parent.is_none());

    dialog.select_space_index(&mut cx, 1);
    assert_eq!(
        dialog.config(&mut cx).parent.as_deref(),
        Some(room_id!("!team:example.org"))
    );
}

#[test]
fn unwritable_or_unverified_current_space_falls_back_to_standalone_with_hint() {
    let mut cx = Cx::new(Box::new(|_, _| {}));
    let mut dialog = dialog(&mut cx);
    let readonly = space_name("!readonly:example.org", "Read Only Community");

    // 1. No permission to send m.space.child
    dialog.open_with_space(&mut cx, Some(readonly.clone()));
    dialog.apply_loaded_spaces(
        &mut cx,
        Ok(snapshot(
            true,
            vec![
                space_choice("!readonly:example.org", "Read Only Community", false, None, None),
                space_choice("!mine:example.org", "My Space", true, None, None),
            ],
        )),
        false,
    );
    assert_eq!(dialog.view.drop_down(&mut cx, ids!(parent_space)).selected_item(), 0);
    assert!(dialog.config(&mut cx).parent.is_none());
    assert!(dialog.view.label(&mut cx, ids!(space_hint)).visible());
    assert!(dialog.view.label(&mut cx, ids!(space_hint)).text().contains("Read Only Community"));
    assert_eq!(dialog.writable_spaces.len(), 1, "read-only space is omitted from writable choices");

    // 2. Space types unavailable (projects_known == false): never silently treat as ordinary
    dialog.open_with_space(&mut cx, Some(space_name("!mine:example.org", "My Space")));
    dialog.apply_loaded_spaces(
        &mut cx,
        Ok(snapshot(
            false,
            vec![space_choice("!mine:example.org", "My Space", true, None, None)],
        )),
        false,
    );
    assert_eq!(dialog.view.drop_down(&mut cx, ids!(parent_space)).selected_item(), 0);
    assert!(dialog.writable_spaces.is_empty(), "never allow space room creation when projects_known is false");
    assert!(dialog.view.label(&mut cx, ids!(space_hint)).visible());

    // 3. Remote Agent space cannot register rooms from a federated client
    dialog.open_with_space(&mut cx, Some(space_name("!remote:other.org", "Remote Agents")));
    dialog.apply_loaded_spaces(
        &mut cx,
        Ok(snapshot(
            true,
            vec![space_choice(
                "!remote:other.org",
                "Remote Agents",
                true,
                None,
                Some(RemoteKind::Agent),
            )],
        )),
        false,
    );
    assert_eq!(dialog.view.drop_down(&mut cx, ids!(parent_space)).selected_item(), 0);
    assert!(dialog.writable_spaces.is_empty());
    assert!(dialog.view.label(&mut cx, ids!(space_hint)).visible());
    assert!(dialog.view.label(&mut cx, ids!(space_hint)).text().contains("home server"));
}

#[test]
fn pending_creation_journal_blocks_space_creation_and_offers_recovery_while_allowing_standalone() {
    let mut cx = Cx::new(Box::new(|_, _| {}));
    let mut dialog = dialog(&mut cx);
    let community = space_name("!community:example.org", "Hagency Community");
    dialog.open_with_space(&mut cx, Some(community));
    dialog.view.text_input(&mut cx, ids!(room_name)).set_text(&mut cx, "Design");
    dialog.apply_loaded_spaces(
        &mut cx,
        Ok(snapshot(
            true,
            vec![space_choice("!community:example.org", "Hagency Community", true, None, None)],
        )),
        true,
    );
    assert!(!dialog.view.button(&mut cx, ids!(create)).borrow().is_some_and(|b| b.enabled()));
    assert!(dialog.view.button(&mut cx, ids!(open_recovery)).visible());

    // Switching back to standalone unblocks standalone creation and hides recovery button.
    dialog.select_space_index(&mut cx, 0);
    assert!(dialog.view.button(&mut cx, ids!(create)).borrow().is_some_and(|b| b.enabled()));
    assert!(!dialog.view.button(&mut cx, ids!(open_recovery)).visible());
}

#[test]
fn a_failed_creation_keeps_the_form_open_with_the_reason() {
    let mut cx = Cx::new(Box::new(|_, _| {}));
    let mut dialog = dialog(&mut cx);
    dialog.open(&mut cx);
    let emitted = cx.capture_actions(|cx| {
        dialog.finish(
            cx,
            &CreatedOutcome::Failed {
                error: "M_FORBIDDEN".into(),
                blocks_space: false,
            },
        )
    });
    assert!(emitted.iter().all(|a| a.downcast_ref::<NewRoomAction>().is_none()), "stays open");
    assert!(dialog.view.label(&mut cx, ids!(status)).visible());
    assert!(dialog.view.label(&mut cx, ids!(status)).text().ends_with("M_FORBIDDEN"));
}

#[test]
fn partial_space_setup_keeps_saved_intent_for_retry_and_ready_emits_space_and_project_refresh() {
    let mut cx = Cx::new(Box::new(|_, _| {}));
    let mut dialog = dialog(&mut cx);
    dialog.open(&mut cx);
    let parent = room_id!("!agent-space:example.org").to_owned();
    let created_room = space_name("!newroom:example.org", "Roadmap");
    let intent = Intent {
        operation: uuid::Uuid::new_v4(),
        origin: "https://matrix.invalid/".into(),
        owner: "@alice:example.org".into(),
        config: new_room_config_in_space("Roadmap", "", false, false, Some(parent.clone()), true),
        agent_space: false,
        project: Some("prj_01".into()),
        project_folder: None,
        room: Some(created_room.room_id().clone()),
        complete: false,
    };

    let emitted = cx.capture_actions(|cx| {
        dialog.finish(
            cx,
            &CreatedOutcome::SetupPending {
                intent: intent.clone(),
                message: "Created, but setup is incomplete. Use Finish setup to retry.".into(),
            },
        )
    });
    assert!(emitted.iter().all(|a| a.downcast_ref::<NewRoomAction>().is_none()));
    assert!(dialog.pending_intent.is_some());
    assert_eq!(dialog.view.button(&mut cx, ids!(create)).text(), "Finish setup");
    assert!(dialog.view.button(&mut cx, ids!(create)).borrow().is_some_and(|b| b.enabled()));

    let owner = user_id!("@alice:example.org").to_owned();
    let emitted = cx.capture_actions(|cx| {
        dialog.finish(
            cx,
            &CreatedOutcome::Ready {
                room: created_room.clone(),
                owner: Some(owner.clone()),
                parent: Some(parent.clone()),
                project_identity: Some("svc_1".into()),
            },
        )
    });
    assert!(dialog.pending_intent.is_none());
    assert!(emitted.iter().any(|a| {
        a.downcast_ref::<SpaceManagementChanged>()
            .is_some_and(|c| c.owner == owner && c.parent.as_ref() == Some(&parent))
    }));
    assert!(emitted.iter().any(|a| {
        a.downcast_ref::<ProjectTreeChanged>()
            .is_some_and(|c| c.identity == "svc_1")
    }));
    assert!(emitted.iter().any(|a| matches!(a.downcast_ref::<NewRoomAction>(), Some(NewRoomAction::Close))));
}

#[test]
fn dropdown_width_syncs_and_buttons_stay_in_viewport_on_short_and_normal_windows() {
    let mut cx = Cx::new(Box::new(|_, _| {}));
    let mut dialog = dialog(&mut cx);
    let long_space = space_name(
        "!long:example.org",
        "Hagency Community · Very Long Cross-Functional Workspace Name For Layout Regression",
    );
    dialog.open_with_space(&mut cx, Some(long_space.clone()));
    dialog.apply_loaded_spaces(
        &mut cx,
        Ok(snapshot(
            true,
            vec![space_choice(
                "!long:example.org",
                "Hagency Community · Very Long Cross-Functional Workspace Name For Layout Regression",
                true,
                Some("prj_long"),
                None,
            )],
        )),
        false,
    );

    // 1. Standard desktop viewport (1280x800)
    draw_dialog(&mut cx, &mut dialog, dvec2(1280.0, 800.0));
    dialog.sync_space_menu_width(&mut cx);
    let picker_rect = dialog.view.drop_down(&mut cx, ids!(parent_space)).area().rect(&cx);
    assert!(
        picker_rect.size.x > 250.0 && picker_rect.size.x <= 480.0,
        "space picker should fill the modal column width: {picker_rect:?}"
    );
    assert!(
        (dialog.space_menu_width - picker_rect.size.x).abs() < 1.0,
        "overlay popup menu width should track picker width ({} vs {})",
        dialog.space_menu_width,
        picker_rect.size.x
    );
    let create_rect = dialog.view.button(&mut cx, ids!(create)).area().rect(&cx);
    let cancel_rect = dialog.view.button(&mut cx, ids!(cancel)).area().rect(&cx);
    assert!(create_rect.size.x > 60.0 && create_rect.size.y >= 36.0);
    assert!(cancel_rect.size.x > 40.0 && cancel_rect.size.y >= 36.0);
    assert!(create_rect.pos.y + create_rect.size.y <= 800.0);

    // 2. Short & narrow viewport (420x460): ScrollYView must keep Cancel/Create inside viewport
    draw_dialog(&mut cx, &mut dialog, dvec2(420.0, 460.0));
    dialog.sync_space_menu_width(&mut cx);
    let narrow_picker = dialog.view.drop_down(&mut cx, ids!(parent_space)).area().rect(&cx);
    let narrow_create = dialog.view.button(&mut cx, ids!(create)).area().rect(&cx);
    let narrow_cancel = dialog.view.button(&mut cx, ids!(cancel)).area().rect(&cx);
    assert!(
        narrow_picker.size.x > 180.0 && narrow_picker.pos.x + narrow_picker.size.x <= 420.0,
        "narrow picker must stay inside viewport: {narrow_picker:?}"
    );
    assert!(
        (dialog.space_menu_width - narrow_picker.size.x).abs() < 1.0,
        "overlay popup menu width must re-sync on resize ({} vs {})",
        dialog.space_menu_width,
        narrow_picker.size.x
    );
    assert!(
        narrow_create.pos.y + narrow_create.size.y <= 460.0,
        "Create button must stay visible inside short viewport: {narrow_create:?}"
    );
    assert!(
        narrow_cancel.pos.y + narrow_cancel.size.y <= 460.0,
        "Cancel button must stay visible inside short viewport: {narrow_cancel:?}"
    );
}
