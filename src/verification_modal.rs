use std::borrow::Cow;

use makepad_widgets::*;
use matrix_sdk::{encryption::verification::Verification, ruma::{events::key::verification::cancel::CancelCode, UserId}};

use crate::{
    home::navigation_tab_bar::NavigationBarAction,
    profile::user_profile_cache,
    settings::crypto_settings::{CryptoSettingsAction, CryptoSettingsFocusTarget},
    verification::{
        ScopedVerificationAction, VerificationAction, VerificationRequestActionState,
        VerificationScope, VerificationUserResponse,
    },
};

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*


    mod.widgets.VerificationEmojiCell = View {
        width: Fit, height: Fit
        flow: Down
        align: Align{x: 0.5}
        padding: Inset{top: 6, right: 6, bottom: 6, left: 6}
        spacing: 4

        symbol := RinxLabel {
            width: 72, height: Fit
            align: Align{x: 0.5}
            draw_text +: {
                text_style: REGULAR_TEXT {font_size: (30 * mod.widgets.RINX_TEXT_SCALE)}, // style-size: glyph
                color: mod.widgets.RINX_INK
            }
        }
        description := RinxLabel {
            width: 72, height: Fit
            flow: Flow.Right{wrap: true}
            align: Align{x: 0.5}
            draw_text +: {
                text_style: REGULAR_TEXT {font_size: mod.widgets.RINX_META_SIZE},
                color: mod.widgets.RINX_INK
            }
        }
    }

    mod.widgets.VerificationModal = set_type_default() do #(VerificationModal::register_widget(vm)) {
        ..mod.widgets.SmallModal

        title := ModalTitle {
            text: #(crate::i18n::tr("Verification Request")) i18n_text: "Verification Request"
        }

        body := ModalBody {}

        // SAS V1 always produces exactly 7 emojis.
        emojis_view := View {
            width: Fill, height: Fit
            flow: Flow.Right{wrap: true}
            align: Align{x: 0.5}
            spacing: 10
            margin: Inset{top: 15, bottom: 5}
            visible: false

            emoji0 := mod.widgets.VerificationEmojiCell {}
            emoji1 := mod.widgets.VerificationEmojiCell {}
            emoji2 := mod.widgets.VerificationEmojiCell {}
            emoji3 := mod.widgets.VerificationEmojiCell {}
            emoji4 := mod.widgets.VerificationEmojiCell {}
            emoji5 := mod.widgets.VerificationEmojiCell {}
            emoji6 := mod.widgets.VerificationEmojiCell {}
        }

        buttons_view := ModalButtonsRow {
            margin: Inset{top: 30}
            wrap_spacing: 10

            cancel_button := RobrixNegativeIconButton {
                align: Align{x: 0.5, y: 0.5}
                padding: Inset{left: 15 right: 15 top: 0 bottom: 0},
                draw_icon.svg: (ICON_FORBIDDEN)
                icon_walk: Walk{width: 16, height: 16, margin: Inset{left: -2, right: -1} }
                text: #(crate::i18n::tr("Cancel")) i18n_text: "Cancel"
            }

            cant_confirm_button := RobrixNeutralIconButton {
                visible: false
                align: Align{x: 0.5, y: 0.5}
                padding: Inset{left: 15 right: 15 top: 0 bottom: 0},
                spacing: 0
                icon_walk: Walk{width: 0, height: 0, margin: 0}
                text: "Can't confirm"
            }

            use_recovery_key_button := RobrixPositiveIconButton {
                visible: false
                align: Align{x: 0.5, y: 0.5}
                padding: Inset{left: 15 right: 15 top: 0 bottom: 0},
                draw_icon.svg: (ICON_CHECKMARK)
                icon_walk: Walk{width: 16, height: 16, margin: Inset{left: -2, right: -1} }
                text: "Use recovery key"
            }

            accept_button := RobrixPositiveIconButton {
                align: Align{x: 0.5, y: 0.5}
                padding: Inset{left: 15 right: 15 top: 0 bottom: 0},
                draw_icon.svg: (ICON_CHECKMARK)
                icon_walk: Walk{width: 16, height: 16, margin: Inset{left: -2, right: -1} }
                text: #(crate::i18n::tr("Yes")) i18n_text: "Yes"
            }
        }
    }
}

#[derive(Script, ScriptHook, Widget)]
pub struct VerificationModal {
    #[deref] view: View,
    #[rust] state: Option<VerificationRequestActionState>,
    #[rust] active_scope: Option<VerificationScope>,
    /// Whether the modal is in a "final" state,
    /// meaning that the verification process has ended
    /// and that any further interaction with it should close the modal.
    #[rust(false)] is_final: bool,
    /// Whether the emoji/decimal comparison is currently being shown,
    /// which deetermines what the cancel button text shows.
    #[rust(false)] is_comparing_keys: bool,
}

/// Actions emitted by the `VerificationModal`.
#[derive(Clone, Copy, Debug)]
pub enum VerificationModalAction {
    Close,
}

impl Widget for VerificationModal {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        if self.active_scope.as_ref().is_some_and(|scope| !scope.is_current()) {
            self.reset_state();
            cx.action(VerificationModalAction::Close);
            return;
        }
        self.view.handle_event(cx, event, scope);
        self.widget_match_event(cx, event, scope);
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        self.view.draw_walk(cx, scope, walk)
    }
}

impl WidgetMatchEvent for VerificationModal {
    fn handle_actions(&mut self, cx: &mut Cx, actions: &Actions, _scope: &mut Scope) {
        let accept_button = self.button(cx, ids!(accept_button));
        let cancel_button = self.button(cx, ids!(cancel_button));
        let use_recovery_key_button = self.button(cx, ids!(use_recovery_key_button));
        let cant_confirm_button = self.button(cx, ids!(cant_confirm_button));

        let use_recovery_clicked = use_recovery_key_button.clicked(actions);
        let cant_confirm_clicked = cant_confirm_button.clicked(actions);
        if use_recovery_clicked || cant_confirm_clicked {
            let Some(scope) = self.active_scope.clone().filter(VerificationScope::is_current) else {
                self.reset_state();
                cx.action(VerificationModalAction::Close);
                return;
            };
            if let Some(sender) = self.state.as_ref().and_then(|s| s.response_sender.as_ref()) {
                let _ = sender.send(VerificationUserResponse::Cancel);
            }
            let target = if use_recovery_clicked {
                CryptoSettingsFocusTarget::RecoveryKey
            } else {
                CryptoSettingsFocusTarget::ResetIdentity
            };
            self.reset_state();
            cx.action(VerificationModalAction::Close);
            cx.action(NavigationBarAction::OpenOwnProfile);
            cx.action(CryptoSettingsAction {
                pin: scope.session,
                target,
            });
            return;
        }

        let cancel_button_clicked = cancel_button.clicked(actions);
        let modal_dismissed = actions
            .iter()
            .any(|a| matches!(a.downcast_ref(), Some(ModalAction::Dismissed)));

        if cancel_button_clicked || modal_dismissed {
            if let Some(sender) = self.state.as_ref().and_then(|s| s.response_sender.as_ref()) {
                // Clicking "no" should send a key mismatch response,
                // but dismissing the modal should just cancel the verification.
                let response = if self.is_comparing_keys && cancel_button_clicked {
                    VerificationUserResponse::Mismatch
                } else {
                    VerificationUserResponse::Cancel
                };
                let _ = sender.send(response);
            }
            self.reset_state();

            // If the modal was dismissed by clicking outside of it, we MUST NOT emit
            // a `VerificationModalAction::Close` action, as that would cause
            // an infinite action feedback loop.
            if !modal_dismissed {
                cx.action(VerificationModalAction::Close);
            }
        }

        if accept_button.clicked(actions) {
            if self.is_final {
                cx.action(VerificationModalAction::Close);
                self.reset_state();
            } else if let Some(sender) = self.state.as_ref().and_then(|s| s.response_sender.as_ref()) {
                let _ = sender.send(VerificationUserResponse::Accept);
                self.is_comparing_keys = false;
                accept_button.set_enabled(cx, false);
            }
        }

        let mut needs_redraw = false;
        for action in actions {
            // `VerificationAction`s come from a background thread, so they are NOT widget actions.
            if let Some(scoped) = action.downcast_ref::<ScopedVerificationAction>() {
                if !scoped.scope.is_current() || self.active_scope.as_ref()!=Some(&scoped.scope) {continue;}
                let verification_action = &scoped.action;
                // `RequestReceived` is handled by the top-level app.
                if matches!(verification_action, VerificationAction::RequestReceived(_)) {
                    continue;
                }
                // The emoji grid and local-recovery shortcuts are hidden when verification advances.
                self.view.view(cx, ids!(emojis_view)).set_visible(cx, false);
                self.hide_local_recovery_buttons(cx);
                match verification_action {
                    VerificationAction::RequestCancelled(cancel_info) => {
                        let text: Cow<'static, str> = match cancel_info.cancel_code() {
                            CancelCode::Timeout => Cow::from(
                                "The verification process timed out.\n\n\
                                Each step must be completed fairly quickly. Try again."
                            ),
                            CancelCode::Accepted => Cow::from(
                                "You handled this request on a different device."
                            ),
                            CancelCode::MismatchedSas => Cow::from(
                                "The emoji did not match, so nothing was verified.\n\n\
                                If you're sure you compared them correctly, your connection may be compromised."
                            ),
                            CancelCode::User if cancel_info.cancelled_by_us() => Cow::from(
                                "Verification was cancelled on this device.\n\n\
                                You might have started another verification request jointly, \
                                or there was a different Matrix error. Please try again."
                            ),
                            CancelCode::User => Cow::from(
                                "Verification was cancelled on the other device."
                            ),
                            _ => Cow::from(format!(
                                "Verification was cancelled by {}: {}",
                                if cancel_info.cancelled_by_us() { "this device" } else { "another device" },
                                cancel_info.reason(),
                            )),
                        };
                        self.label(cx, ids!(body)).set_text(cx, &text);
                        self.transition_to_final_state(cx, &accept_button, &cancel_button);
                    }

                    VerificationAction::RequestAccepted => {
                        self.label(cx, ids!(body)).set_text(
                            cx,
                            "You successfully accepted the verification request.\n\n\
                            Waiting for the other device to agree on verification methods…"
                        );
                        self.transition_to_waiting_state(cx, &accept_button, &cancel_button);
                    }

                    VerificationAction::RequestAcceptError(error) => {
                        self.label(cx, ids!(body)).set_text(cx,
                            &format!(
                                "Error accepting verification request: {}\n\n\
                                Please try the verification process again.",
                                error,
                            ),
                        );
                        self.transition_to_final_state(cx, &accept_button, &cancel_button);
                    }

                    VerificationAction::RequestCancelError(error) => {
                        self.label(cx, ids!(body)).set_text(
                            cx,
                            &format!("Error cancelling verification request: {}.", error)
                        );
                        self.transition_to_final_state(cx, &accept_button, &cancel_button);
                    }

                    VerificationAction::RequestTransitionedToUnsupportedMethod(method) => {
                        self.label(cx, ids!(body)).set_text(
                            cx,
                            &format!(
                                "Verification request transitioned to unsupported method: {}\n\nPlease try the verification process again.",
                                match method {
                                    Verification::SasV1(_) => "Short Authentication String",
                                    // Verification::QrV1(_) => "QR Code",
                                    _other => "Unknown",
                                },
                            )
                        );
                        self.transition_to_final_state(cx, &accept_button, &cancel_button);
                    }

                    VerificationAction::SasAccepted(_accepted_protocols) => {
                        self.label(cx, ids!(body)).set_text(
                            cx,
                            "Both sides have accepted the same verification method(s).\n\n\
                            Waiting for both devices to exchange keys…"
                        );
                        self.transition_to_waiting_state(cx, &accept_button, &cancel_button);
                    }

                    VerificationAction::KeysExchanged { emojis, decimals } => {
                        if let Some(emoji_list) = emojis {
                            self.label(cx, ids!(body)).set_text(
                                cx,
                                "Keys have been exchanged. Please verify the following emoji:\n\n\
                                Do the emoji names match?",
                            );
                            let emoji_cell_paths: &[&[LiveId]] = ids_array!(
                                emoji0,
                                emoji1,
                                emoji2,
                                emoji3,
                                emoji4,
                                emoji5,
                                emoji6,
                            );
                            for (emoji, cell) in emoji_list.emojis.iter().zip(
                                self.view_set(cx, emoji_cell_paths).iter()
                            ) {
                                cell.label(cx, ids!(symbol)).set_text(cx, emoji.symbol);
                                cell.label(cx, ids!(description)).set_text(cx, emoji.description);
                            }
                            self.view.view(cx, ids!(emojis_view)).set_visible(cx, true);
                        } else {
                            let text = format!(
                                "Keys have been exchanged. Please verify the following numbers:\n\
                                \n   {}\n   {}\n   {}\n\n\
                                Do these number keys match?",
                                decimals.0, decimals.1, decimals.2,
                            );
                            self.label(cx, ids!(body)).set_text(cx, &text);
                        }
                        self.is_final = false;
                        self.is_comparing_keys = true;
                        accept_button.set_visible(cx, true);
                        accept_button.set_enabled(cx, true);
                        accept_button.set_text(cx, crate::i18n::tr("Yes"));
                        cancel_button.set_text(cx, "No");
                        cancel_button.set_enabled(cx, true);
                        cancel_button.set_visible(cx, true);
                    }

                    VerificationAction::SasConfirmed => {
                        self.label(cx, ids!(body)).set_text(
                            cx,
                            "You successfully confirmed the Short Auth String keys.\n\n\
                            Waiting for the other device to confirm…"
                        );
                        self.transition_to_waiting_state(cx, &accept_button, &cancel_button);
                    }

                    VerificationAction::SasConfirmationError(error) => {
                        self.label(cx, ids!(body)).set_text(
                            cx,
                            &format!("Error confirming keys: {}\n\nPlease retry the verification process.", error)
                        );
                        self.transition_to_final_state(cx, &accept_button, &cancel_button);
                    }

                    VerificationAction::RequestCompleted => {
                        let text = match self.state.as_ref() {
                            Some(state) if !state.is_self_verification() => Cow::from(crate::i18n::format("Verification completed successfully!\n\n{user} is now verified.", &[("user", get_user_name_and_id(cx, state.other_user_id()))])),
                            _ => Cow::from(crate::i18n::tr("Verification completed. The compared keys matched. Encrypted history still requires its room keys.")),
                        };
                        self.label(cx, ids!(body)).set_text(cx, &text);
                        self.transition_to_final_state(cx, &accept_button, &cancel_button);
                    }

                    // Skipped above. Listed explicitly instead of a `_` catch-all so that a
                    // new action variant is a compile error here rather than a silent no-op.
                    VerificationAction::RequestReceived(_) => { }
                }
                // If we received a `VerificationAction`, we need to redraw the modal content.
                needs_redraw = true;
            }
        }

        if needs_redraw {
            self.redraw(cx);
        }
    }
}

impl VerificationModal {
    fn reset_state(&mut self) {
        self.state = None;
        self.active_scope = None;
        self.is_final = false;
        self.is_comparing_keys = false;
    }

    fn hide_local_recovery_buttons(&mut self, cx: &mut Cx) {
        let use_recovery_key_button = self.button(cx, ids!(use_recovery_key_button));
        let cant_confirm_button = self.button(cx, ids!(cant_confirm_button));
        use_recovery_key_button.set_visible(cx, false);
        use_recovery_key_button.set_enabled(cx, false);
        cant_confirm_button.set_visible(cx, false);
        cant_confirm_button.set_enabled(cx, false);
    }

    /// The verification flow is waiting on another device.
    fn transition_to_waiting_state(&mut self, cx: &mut Cx, accept_button: &ButtonRef, cancel_button: &ButtonRef) {
        self.is_final = false;
        self.is_comparing_keys = false;
        self.hide_local_recovery_buttons(cx);
        accept_button.set_enabled(cx, false);
        accept_button.set_text(cx, crate::i18n::tr("Waiting…"));
        cancel_button.set_text(cx, crate::i18n::tr("Cancel"));
        cancel_button.set_enabled(cx, true);
        cancel_button.set_visible(cx, true);
    }

    /// The verification flow is in its final state.
    fn transition_to_final_state(&mut self, cx: &mut Cx, accept_button: &ButtonRef, cancel_button: &ButtonRef) {
        self.hide_local_recovery_buttons(cx);
        accept_button.set_visible(cx, true);
        accept_button.set_enabled(cx, true);
        accept_button.set_text(cx, crate::i18n::tr("Okay"));
        cancel_button.set_visible(cx, false);
        self.is_final = true;
        self.is_comparing_keys = false;
    }

    fn initialize_with_data(
        &mut self,
        cx: &mut Cx,
        state: VerificationRequestActionState,
    ) {
        log!("Initializing verification modal with state: {:?}", state);
        // `we_started` means this is an outgoing request we just sent, so we don't need
        // to accept it, but rather just wait for another device to accept & respond.
        let we_started = state.we_started();
        let local_recovery = state.local_recovery();
        let is_single_session = local_recovery.is_some_and(|opts| opts.single_session);
        let title_text = if is_single_session {
            crate::i18n::tr("Verify this Device")
        } else {
            crate::i18n::tr("Verification Request")
        };
        self.label(cx, ids!(title)).set_text(cx, title_text);

        let prompt_text = if let Some(opts) = local_recovery.filter(|opts| opts.single_session) {
            if opts.recovery_configured {
                Cow::from(
                    "This is the only session signed into this account.\n\n\
                    Use your recovery key on this device to verify this session and restore encrypted history.\n\n\
                    If you no longer have your recovery key, choose Can't confirm to review resetting your encryption identity. \
                    Messages whose keys exist only in the old backup may become permanently unreadable.",
                )
            } else {
                Cow::from(
                    "This is the only session signed into this account, and no recovery key is configured.\n\n\
                    Sign in on another verified device if you still have one, or choose Can't confirm to review resetting your encryption identity. \
                    Messages whose keys exist only in the old backup may become permanently unreadable.",
                )
            }
        } else if we_started && state.is_self_verification() {
            if local_recovery.is_some_and(|opts| opts.recovery_configured) {
                Cow::from(
                    "We just sent a verification request to your other logged-in devices.\n\n\
                    Accept the request on another device, or use your recovery key on this device.",
                )
            } else {
                Cow::from(
                    "We just sent a verification request to your other logged-in devices.\n\n\
                    Accept the request on another device to continue…",
                )
            }
        } else if we_started {
            crate::i18n::format("We just sent a verification request to {user}.\n\nWaiting for them to accept it…", &[("user", get_user_name_and_id(cx, state.other_user_id()))]).into()
        } else if state.is_self_verification() {
            Cow::from("Do you wish to verify your own device?")
        } else {
            crate::i18n::format("Do you wish to verify {user}?", &[("user", get_user_name_and_id(cx, state.other_user_id()))]).into()
        };
        self.label(cx, ids!(body)).set_text(cx, &prompt_text);
        self.view.view(cx, ids!(emojis_view)).set_visible(cx, false);

        let accept_button = self.button(cx, ids!(accept_button));
        let cancel_button = self.button(cx, ids!(cancel_button));
        let use_recovery_key_button = self.button(cx, ids!(use_recovery_key_button));
        let cant_confirm_button = self.button(cx, ids!(cant_confirm_button));

        let show_use_recovery = local_recovery.is_some_and(|opts| opts.recovery_configured);
        let show_cant_confirm = local_recovery.is_some_and(|opts| opts.can_reset_identity);
        use_recovery_key_button.set_visible(cx, show_use_recovery);
        use_recovery_key_button.set_enabled(cx, show_use_recovery);
        cant_confirm_button.set_visible(cx, show_cant_confirm);
        cant_confirm_button.set_enabled(cx, show_cant_confirm);

        accept_button.set_text(cx, crate::i18n::tr("Yes"));
        accept_button.set_enabled(cx, !we_started);
        accept_button.set_visible(cx, !we_started);
        cancel_button.set_text(cx, crate::i18n::tr("Cancel"));
        cancel_button.set_enabled(cx, true);
        cancel_button.set_visible(cx, true);

        self.active_scope=Some(state.scope.clone());
        self.state = Some(state);
        self.is_final = false;
        self.is_comparing_keys = false;
    }
}

impl VerificationModalRef {
    pub(crate) fn clear(&self,cx:&mut Cx) {
        if let Some(mut inner)=self.borrow_mut() {inner.reset_state();inner.view.redraw(cx);}
    }
    pub fn initialize_with_data(
        &self,
        cx: &mut Cx, 
        state: VerificationRequestActionState,
    ) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.initialize_with_data(cx, state);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::crypto_settings::test_support::{Server, install_link_client};

    #[test]
    fn queued_verification_results_require_the_exact_session_peer_and_flow() {
        const NAME: &str = "verification_modal::tests::queued_verification_results_require_the_exact_session_peer_and_flow";
        if std::env::var("HAGENCY_VERIFY_SCOPE_TEST").as_deref() != Ok(NAME) {
            let profile = tempfile::tempdir().unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", NAME, "--nocapture", "--test-threads=1"])
                .env("HAGENCY_VERIFY_SCOPE_TEST", NAME)
                .env("HAGENCY_DESKTOP_DATA_DIR", profile.path()).output().unwrap();
            assert!(output.status.success(), "{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
            return;
        }
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let server = Server::with_handler(false, std::sync::Arc::new(|_| None));
            let first = server.room().await.client();
            install_link_client(Some(first.clone()));
            let scope = VerificationScope {
                session: crate::matrix_context::SessionPin::capture(&first).unwrap(),
                peer: matrix_sdk::ruma::user_id!("@alice:example.org").to_owned(),
                flow_id: "second-flow".into(),
            };
            let mut cx = Cx::new(Box::new(|_, _| {}));
            let mut modal = cx.with_vm(|vm| {
                makepad_widgets::script_mod(vm);
                crate::app::register_widgets(vm);
                let value = script_eval!(vm, { mod.widgets.VerificationModal {} });
                VerificationModal::script_from_value(vm, value)
            });
            modal.active_scope = Some(scope.clone());
            let send = |modal: &mut VerificationModal, cx: &mut Cx, incoming: VerificationScope| {
                let actions = cx.capture_actions(|cx| cx.action(ScopedVerificationAction {
                    scope: incoming, action: VerificationAction::RequestCompleted,
                }));
                modal.handle_event(cx, &Event::Actions(actions), &mut Scope::empty());
            };
            let mut old_flow = scope.clone(); old_flow.flow_id = "first-flow".into();
            send(&mut modal, &mut cx, old_flow);
            assert!(!modal.is_final, "old transaction cannot finish a new modal");
            let mut wrong_peer = scope.clone(); wrong_peer.peer = matrix_sdk::ruma::user_id!("@bob:example.org").to_owned();
            send(&mut modal, &mut cx, wrong_peer);
            assert!(!modal.is_final, "peer is part of the transaction identity");
            send(&mut modal, &mut cx, scope.clone());
            assert!(modal.is_final, "current exact completion is rendered");
            modal.is_final = false;
            let second = server.room().await.client();
            assert_eq!(first.user_id(), second.user_id());
            assert_eq!(first.device_id(), second.device_id());
            install_link_client(Some(second.clone()));
            send(&mut modal, &mut cx, scope.clone());
            assert!(!modal.is_final, "same IDs after re-login do not authorize old SDK results");
            let current = VerificationScope {session: crate::matrix_context::SessionPin::capture(&second).unwrap(), ..scope};
            modal.active_scope = Some(current.clone());
            send(&mut modal, &mut cx, current);
            assert!(modal.is_final);
            modal.reset_state();
            assert!(modal.active_scope.is_none());
            install_link_client(None);
        });
    }

    #[test]
    fn single_session_recovery_prompt_actions_and_scope_isolation() {
        const NAME: &str = "verification_modal::tests::single_session_recovery_prompt_actions_and_scope_isolation";
        if std::env::var("HAGENCY_VERIFY_SCOPE_TEST").as_deref() != Ok(NAME) {
            let profile = tempfile::tempdir().unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", NAME, "--nocapture", "--test-threads=1"])
                .env("HAGENCY_VERIFY_SCOPE_TEST", NAME)
                .env("HAGENCY_DESKTOP_DATA_DIR", profile.path()).output().unwrap();
            assert!(output.status.success(), "{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
            return;
        }
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            use crate::verification::LocalRecoveryOptions;

            let server = Server::with_handler(false, std::sync::Arc::new(|_| None));
            let first = server.room().await.client();
            install_link_client(Some(first.clone()));
            let first_pin = crate::matrix_context::SessionPin::capture(&first).unwrap();
            let own_user = matrix_sdk::ruma::user_id!("@alice:example.org").to_owned();
            let scope = VerificationScope {
                session: first_pin.clone(),
                peer: own_user.clone(),
                flow_id: "local-recovery-prompt".into(),
            };

            let mut cx = Cx::new(Box::new(|_, _| {}));
            let mut modal = cx.with_vm(|vm| {
                makepad_widgets::script_mod(vm);
                crate::app::register_widgets(vm);
                let value = script_eval!(vm, { mod.widgets.VerificationModal {} });
                VerificationModal::script_from_value(vm, value)
            });

            let click_button = |modal: &mut VerificationModal, cx: &mut Cx, button: &[LiveId; 1]| {
                let uid = modal.button(cx, button).widget_uid();
                let incoming = cx.capture_actions(|cx| {
                    cx.widget_action(uid, ButtonAction::Clicked(KeyModifiers::default()));
                });
                cx.capture_actions(|cx| {
                    modal.handle_event(cx, &Event::Actions(incoming), &mut Scope::empty());
                })
            };

            // Recovery configured: both "Use recovery key" and "Can't confirm" are shown.
            modal.initialize_with_data(
                &mut cx,
                VerificationRequestActionState::local_recovery_prompt(
                    scope.clone(),
                    own_user.clone(),
                    LocalRecoveryOptions {
                        recovery_configured: true,
                        single_session: true,
                        can_reset_identity: true,
                    },
                ),
            );
            assert!(modal.button(&cx, ids!(use_recovery_key_button)).visible());
            assert!(modal.button(&cx, ids!(cant_confirm_button)).visible());
            assert!(!modal.button(&cx, ids!(accept_button)).visible());
            assert!(modal.button(&cx, ids!(cancel_button)).visible());

            let emitted = click_button(&mut modal, &mut cx, ids!(use_recovery_key_button));
            assert!(emitted.iter().any(|a| matches!(a.downcast_ref(), Some(VerificationModalAction::Close))));
            assert!(emitted.iter().any(|a| matches!(a.downcast_ref(), Some(NavigationBarAction::OpenOwnProfile))));
            assert!(emitted.iter().any(|a| matches!(
                a.downcast_ref::<CryptoSettingsAction>(),
                Some(CryptoSettingsAction { pin, target: CryptoSettingsFocusTarget::RecoveryKey }) if *pin == first_pin
            )));
            assert!(modal.active_scope.is_none());

            // Without recovery configured: only "Can't confirm" and "Cancel" are shown.
            modal.initialize_with_data(
                &mut cx,
                VerificationRequestActionState::local_recovery_prompt(
                    scope.clone(),
                    own_user.clone(),
                    LocalRecoveryOptions {
                        recovery_configured: false,
                        single_session: true,
                        can_reset_identity: true,
                    },
                ),
            );
            assert!(!modal.button(&cx, ids!(use_recovery_key_button)).visible());
            assert!(modal.button(&cx, ids!(cant_confirm_button)).visible());

            let emitted = click_button(&mut modal, &mut cx, ids!(cant_confirm_button));
            assert!(emitted.iter().any(|a| matches!(a.downcast_ref(), Some(VerificationModalAction::Close))));
            assert!(emitted.iter().any(|a| matches!(a.downcast_ref(), Some(NavigationBarAction::OpenOwnProfile))));
            assert!(emitted.iter().any(|a| matches!(
                a.downcast_ref::<CryptoSettingsAction>(),
                Some(CryptoSettingsAction { pin, target: CryptoSettingsFocusTarget::ResetIdentity }) if *pin == first_pin
            )));

            // Account switch invalidates an open prompt before any local recovery action can fire.
            modal.initialize_with_data(
                &mut cx,
                VerificationRequestActionState::local_recovery_prompt(
                    scope.clone(),
                    own_user,
                    LocalRecoveryOptions {
                        recovery_configured: true,
                        single_session: true,
                        can_reset_identity: true,
                    },
                ),
            );
            let second = server.room().await.client();
            install_link_client(Some(second));
            let emitted = click_button(&mut modal, &mut cx, ids!(use_recovery_key_button));
            assert!(emitted.iter().any(|a| matches!(a.downcast_ref(), Some(VerificationModalAction::Close))));
            assert!(!emitted.iter().any(|a| a.downcast_ref::<CryptoSettingsAction>().is_some()));
            assert!(modal.active_scope.is_none());
            install_link_client(None);
        });
    }
}

/// Returns the given user's display name and user ID, or just their user ID if we don't know their name.
fn get_user_name_and_id(cx: &mut Cx, user_id: &UserId) -> String {
    match user_profile_cache::get_user_display_name_for_room(cx, user_id.to_owned(), None, false).as_deref() {
        Some(name) if !name.is_empty() => format!("{name} ({user_id})"),
        _ => user_id.to_string(),
    }
}
