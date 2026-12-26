//! Account-scoped meeting workflow. Native callbacks and HTTP tasks never
//! borrow widgets. Only the UI event loop changes the meeting surface.
pub use super::desktop_screen_capture::{NativeCaptureTarget, TargetKind, screen_share_sources};
use super::{
    desktop_screen_capture,
    call_window::{self, CallWindowAction, CallWindowHostRef, CallWindowHostWidgetRefExt},
    navigation_tab_bar::{NavigationBarAction, SelectedTab},
    room_call_banner::{DEFAULT_FALLBACK_CALL_BASE, read_room_msc3401_state},
    room_screen::call_link,
};
use crate::{
    account_session,
    app::AppState,
    i18n::tr,
    sliding_sync::get_client,
    shared::popup_list::{enqueue_popup_notification, PopupKind},
};
use hagency_meet_proto::{
    ClientSignalMsg as Signal, CreateMeetingRequest, GuestJoinPolicy,
    HostControlCommand as Control, InviteLocale, JoinGuestRequest, JoinMeetingRequest,
    JoinMeetingOutcome, MATRIX_MEETING_INVITE_EVENT, MatrixMeetingInviteContent, MediaTrackKind,
    MeetingCode, MeetingInfo, MeetingStatus, ParticipantRole, ParticipantSummary, ServerSignalMsg,
    VideoQualityLayer, format_invite_text, parse_invite_from_text, validate_passcode,
};
use hagency_meet_ui::{
    DeviceKind, MeetUiAction, MeetingHubView, MeetingMiniPipView, MeetingSecurity,
    MeetingStageView, PreJoinLobbyView, JoinMeetingDialogView, ScheduleMeetingDialogView,
};
use hagency_rtc::{
    DecodedVideoFrame, MeetApiClient, PlatformMediaBackend, RtcClientEvent, RtcSessionController,
    media::{MediaBridge, VideoAccessUnit},
};
use makepad_widgets::{*, screen_cap::ScreenCapAction};
use matrix_sdk::{Client, ruma::OwnedRoomId};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

use futures_util::FutureExt;
use hagency_meet_agent::{
    AdvisorReply, AdvisorRequest, ChatTurn, DispatchReceipt, MatrixAndWebhookDispatcher,
    MeetingAgentSession, ProposalStatus, ReplyAudience, ScreenContextHint,
};
use hagency_meet_ui::{UiAgentTaskProposal, VideoTexture};
use hagency_remote_desktop::{
    self as remote, AutopilotState, ControlGrantState as Grant, RemoteControlMode as Mode,
    RemoteCopilotUiAction as CopilotAction, RemoteDesktopCopilotView as CopilotView,
    RemoteDesktopMessage as Wire, RemoteDesktopSession,
};

impl Coordinator {
    fn begin_advisor(&mut self, cx: &mut Cx, room: &str) {
        // The embedded observer is distinct from the local human. The human's
        // own chat echo can wake the advisor too. Never change RTC media here.
        self.advisor = Some(MeetingAgentSession::new(
            room,
            format!("observer:{}", uuid::Uuid::new_v4()),
        ));
        self.sync_advisor(cx);
    }

    fn sync_advisor(&self, cx: &mut Cx) {
        let Some(agent) = &self.advisor else { return };
        let memory = agent.memory();
        if let Some(mut stage) = self.stage(cx).borrow_mut::<MeetingStageView>() {
            stage.set_advisor_state(
                cx,
                agent.is_listening(),
                agent.mode() == hagency_meet_agent::AgentPresenceMode::AwakenedAdvisor,
                &memory.current_topic,
            );
            stage.set_task_proposals(
                cx,
                memory
                    .proposals
                    .iter()
                    .filter(|p| p.status != ProposalStatus::Dismissed)
                    .map(|p| UiAgentTaskProposal {
                        proposal_id: p.proposal_id.clone(),
                        target_label: p.target.label().into(),
                        title: p.title.clone(),
                        detail: p.instruction.clone(),
                        meta: p.meta(),
                        dispatched: p.status == ProposalStatus::Dispatched,
                    })
                    .collect(),
            );
        }
    }

    fn advisor_reply(&self, cx: &mut Cx, result: Option<Result<Option<AdvisorReply>, String>>) {
        match result {
            Some(Ok(Some(reply))) => {
                // Recaps have no room transport. Public responses are shown
                // in the drawer without echoing every observer into chat.
                if let Some(mut stage) = self.stage(cx).borrow_mut::<MeetingStageView>() {
                    stage.push_advisor_reply(
                        cx,
                        &reply.spoken_brief,
                        &reply.detailed_markdown,
                        matches!(reply.audience, ReplyAudience::Private { .. }),
                    );
                }
            }
            Some(Ok(None)) => {}
            _ => self.toast(cx, tr("Meeting advisor unavailable."), PopupKind::Warning),
        }
        self.sync_advisor(cx);
    }

    fn chat_received(&mut self, cx: &mut Cx, sender: Option<&str>, name: String, text: String) {
        if let Some(raw) = text.strip_prefix(RDP_PREFIX) {
            // Never infer input authority from display names or JSON. RTC
            // adapters without sender IDs are only usable for human chat.
            if let Some(peer) = sender {
                self.receive_desktop(cx, peer, raw);
            } else if raw.len() <= 4096
                && self
                    .copilot
                    .missing_identity_at
                    .is_none_or(|t| t.elapsed() >= Duration::from_secs(30))
                && let Ok(packet) = serde_json::from_str::<DesktopPacket>(raw)
                && packet.to == self.local
                && matches!(
                    packet.message,
                    Wire::Control(Grant::RequestControl { .. } | Grant::RespondControl { .. })
                )
            {
                self.copilot.missing_identity_at = Some(Instant::now());
                self.toast(
                    cx,
                    tr("Desktop control requires verified participant identity."),
                    PopupKind::Warning,
                );
            }
            return;
        }
        if let Some(mut stage) = self.stage(cx).borrow_mut::<MeetingStageView>() {
            stage.push_chat(cx, &name, &text);
        }
        if text.starts_with("[任务派单 -> ") {
            return;
        }
        let Some(agent) = &mut self.advisor else {
            return;
        };
        // The pinned RuleAndContext backend is entirely synchronous. Poll it
        // once rather than blocking the render loop on a runtime or network.
        let result = agent
            .ingest_chat(ChatTurn {
                sender_peer_id: sender.unwrap_or_default().to_owned(),
                sender_name: name,
                text,
                elapsed_secs: self.elapsed.unwrap_or_default(),
            })
            .now_or_never();
        self.advisor_reply(cx, result);
    }

    fn advisor_action(
        &mut self,
        cx: &mut Cx,
        action: &MeetUiAction,
        selected: Option<OwnedRoomId>,
    ) {
        let Some(agent) = &mut self.advisor else {
            return;
        };
        match action {
            MeetUiAction::SetAdvisorListening(on) => {
                agent.set_listening(*on);
                self.sync_screen_context(cx);
            }
            MeetUiAction::AskMeetingAdvisor { .. } | MeetUiAction::RequestAdvisorCatchUp => {
                let name = self
                    .peers
                    .iter()
                    .find(|p| p.peer_id == self.local)
                    .map(|p| p.display_name.clone())
                    .unwrap_or_else(display_name);
                let request = if let MeetUiAction::AskMeetingAdvisor { prompt } = action {
                    AdvisorRequest::GiveOpinion {
                        requester_name: name,
                        custom_prompt: prompt.clone(),
                        include_screen_context: agent.memory().screen.is_some(),
                    }
                } else {
                    AdvisorRequest::CatchMeUp {
                        requester_peer_id: self.local.clone(),
                        requester_name: name,
                    }
                };
                let result = agent.request(request).now_or_never().map(|r| r.map(Some));
                self.advisor_reply(cx, result);
                return;
            }
            MeetUiAction::DismissAdvisorTask { proposal_id } => {
                let _ = agent.dismiss_proposal(proposal_id);
            }
            MeetUiAction::ApproveAdvisorTask { proposal_id } => {
                let Some(task) = agent.memory().proposals.iter().find(|p| {
                    p.proposal_id == *proposal_id && p.status == ProposalStatus::PendingApproval
                }) else {
                    return;
                };
                let target = task.target.label().to_owned();
                let text = format!("[任务派单 -> {target}] {}", task.title);
                let room = self
                    .intent
                    .as_ref()
                    .and_then(|i| i.room.as_ref().map(|r| r.0.clone()))
                    .or_else(|| {
                        self.meeting
                            .as_ref()?
                            .matrix_room_id
                            .as_deref()?
                            .try_into()
                            .ok()
                    })
                    .or(selected);
                let chat_sent = self.send(Signal::ChatMessage { text });
                let epoch = account_session::epoch();
                let agent = self.advisor.as_mut().unwrap();
                agent.set_dispatch_sink(MatrixAndWebhookDispatcher::new(move |payload| {
                    let id = payload.webhook_json["proposal_id"]
                        .as_str()
                        .ok_or("missing proposal")?
                        .to_owned();
                    if let Some(room) = room.as_ref().and_then(|id| get_client()?.get_room(id)) {
                        account_session::spawn(async move {
                            if epoch == account_session::epoch()
                                && room
                                    .send_raw("m.room.message", payload.matrix_content)
                                    .await
                                    .is_err()
                                && epoch == account_session::epoch()
                            {
                                notice("Could not send the task to Matrix.", PopupKind::Warning);
                                SignalToUI::set_ui_signal();
                            }
                        });
                    } else if !chat_sent {
                        return Err("No task transport".into());
                    }
                    Ok(DispatchReceipt { delivery_id: id })
                }));
                if agent.approve_proposal(proposal_id).is_ok() {
                    self.toast(
                        cx,
                        &format!("{} {target}", tr("Task dispatched to")),
                        PopupKind::Success,
                    );
                } else {
                    self.toast(cx, tr("Task dispatch failed."), PopupKind::Warning);
                }
            }
            _ => return,
        }
        self.sync_screen_context(cx);
        self.sync_advisor(cx);
    }
}

const RDP_PREFIX: &str = "\u{2063}hagency-rdp1:";
const LEASE_SECS: u32 = 120;

// No identity field: only the authenticated sender on the server signal
// may operate a grant. A fresh request nonce binds responses and sequence
// numbers to this instance of the share.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct DesktopPacket {
    to: String,
    grant: uuid::Uuid,
    sequence: u64,
    message: Wire,
}

struct ControlLink {
    peer: String,
    id: uuid::Uuid,
    requested: Mode,
    hosting: bool,
    approved: bool,
    deadline: Instant,
    tx: u64,
    rx: u64,
}
impl ControlLink {
    fn new(peer: String, id: uuid::Uuid, requested: Mode, hosting: bool) -> Self {
        Self {
            peer,
            id,
            requested,
            hosting,
            approved: false,
            deadline: Instant::now() + Duration::from_secs(30),
            tx: 0,
            rx: 0,
        }
    }
}

#[derive(Default)]
struct Copilot {
    session: Option<RemoteDesktopSession>,
    link: Option<ControlLink>,
    escape: remote::DoubleEscape,
    presenter: Option<String>,
    missing_identity_at: Option<Instant>,
    texture: VideoTexture,
    pending_frame: Option<DecodedVideoFrame>,
    next_step: Option<Instant>,
    mode: Mode,
    takeover: bool,
    live_input: bool,
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    worker: Option<oneshot::Receiver<DriverResult>>,
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    driver: Option<PathBuf>,
}

#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", not(target_env = "ohos"))
))]
enum DriverResult {
    Plan(PathBuf, Vec<remote::PlannedDesktopStep>),
    Preview(String),
    Finished(u64, bool),
    Failed,
}

impl Copilot {
    fn upload(&mut self, cx: &mut Cx, page: &WidgetRef, frame: &DecodedVideoFrame) {
        if !page.widget(cx, ids!(copilot_container)).visible() {
            return;
        }
        if self.texture.upload_nv12(cx, frame).is_ok()
            && let Some(texture) = self.texture.texture()
            && let Some(view) = page.widget(cx, ids!(copilot)).borrow::<CopilotView>()
        {
            view.set_screen(cx, texture.clone());
        }
    }

    fn start_session(&mut self, live: bool) {
        self.live_input = false;
        #[cfg(all(target_os = "macos", not(test)))]
        if live {
            use remote::DesktopInputInjector;
            let injector = remote::MacOsCgEventInjector::default();
            if injector.is_accessibility_trusted() {
                self.live_input = true;
                self.session = Some(RemoteDesktopSession::new(
                    remote::MacOsCgEventInjector::main_display(),
                    Arc::new(injector),
                ));
                return;
            }
        }
        let _ = live;
        self.session = Some(RemoteDesktopSession::new(
            remote::DisplayBounds {
                origin_x: 0,
                origin_y: 0,
                width: 1280,
                height: 720,
            },
            Arc::new(remote::RecordingDryRunInjector::default()),
        ));
    }

    fn preview(&mut self, peer: &str, goal: &str) -> bool {
        use remote::{PlannedDesktopStep as Step, DesktopAction as Op, RemoteInputEvent as Input};
        let Some(session) = self.session.as_mut() else {
            return false;
        };
        let mut steps = remote::scripted_plan(goal).unwrap_or_default();
        if steps.is_empty() || steps.iter().all(|s| matches!(s.action, Op::Preview)) {
            let mut click = Step::new(
                goal,
                Op::Click {
                    x_norm: 0.68,
                    y_norm: 0.42,
                },
            );
            click.requires_confirmation = true;
            steps = vec![
                Step::new(
                    tr("Locate target"),
                    Op::Input {
                        event: Input::MouseMove {
                            x_norm: 0.32,
                            y_norm: 0.35,
                        },
                    },
                ),
                click,
                Step::new(
                    tr("Preview typing"),
                    Op::Input {
                        event: Input::Text {
                            text: "Preview".into(),
                        },
                    },
                ),
            ];
        }
        session.start_task(peer, steps, true).is_ok()
    }

    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    fn plan(&mut self, peer: &str, goal: String) {
        let Some(mut guard) = self.session.as_mut().and_then(|s| s.task_guard(peer).ok()) else {
            return;
        };
        let (tx, rx) = oneshot::channel();
        self.worker = Some(rx);
        account_session::spawn(async move {
            let result = match remote::FreefallProbe::doctor().await {
                remote::FreefallStatus::Ready { path, .. } if guard.active() => {
                    let mut steps = Vec::new();
                    let runner = remote::FreefallCliRunner::new(path.clone());
                    let plan = runner
                        .plan(&mut guard, &goal, |step| {
                            if steps.len() < 257 {
                                steps.push(step)
                            }
                        })
                        .await;
                    if plan.is_err() || !guard.active() || steps.len() > 256 {
                        DriverResult::Failed
                    } else {
                        // Plain CLI output is descriptive, not a structured
                        // plan. Submit the actual single-turn command for review.
                        if steps
                            .iter()
                            .all(|s| matches!(s.action, remote::DesktopAction::Preview))
                        {
                            steps = vec![remote::PlannedDesktopStep::new(
                                "Freefall",
                                remote::DesktopAction::Cli { goal },
                            )];
                        }
                        for step in &mut steps {
                            step.requires_confirmation = true;
                        }
                        DriverResult::Plan(path, steps)
                    }
                }
                _ => DriverResult::Preview(goal),
            };
            let _ = tx.send(result);
        });
    }

    fn execute(&mut self, job: remote::ApprovedAction) {
        #[cfg(any(
            target_os = "macos",
            target_os = "windows",
            all(target_os = "linux", not(target_env = "ohos"))
        ))]
        if let Some(path) = self.driver.clone() {
            let (tx, rx) = oneshot::channel();
            self.worker = Some(rx);
            account_session::spawn(async move {
                let id = job.id();
                let ok = if matches!(job.action(), remote::DesktopAction::Mcp { .. }) {
                    if let Ok(mut mcp) = remote::FreefallMcpSession::start(&path).await {
                        let ok = mcp.execute(job).await.is_ok();
                        mcp.stop().await;
                        ok
                    } else {
                        false
                    }
                } else {
                    remote::FreefallCliRunner::new(path)
                        .execute(job, |_| {})
                        .await
                        .is_ok()
                };
                let _ = tx.send(DriverResult::Finished(id, ok));
            });
            return;
        }
        if let Some(session) = &mut self.session {
            let _ = session.complete_action(job.id(), false);
        }
    }
}

impl Coordinator {
    fn copilot_view(&self, cx: &Cx) -> WidgetRef {
        self.surface
            .as_ref()
            .map(|p| p.widget(cx, ids!(copilot)))
            .unwrap_or_default()
    }

    fn show_copilot(&mut self, cx: &mut Cx, show: bool) {
        if !show {
            self.stop_copilot(cx);
            self.copilot_notice_until.set(None);
            if let Some(page) = &self.surface {
                page.widget(cx, ids!(copilot_notice)).set_visible(cx, false);
                page.image(cx, ids!(copilot.screen)).set_texture(cx, None);
            }
        }
        if let Some(page) = &self.surface {
            page.widget(cx, ids!(stage)).set_visible(cx, !show);
            page.widget(cx, ids!(copilot_entry)).set_visible(cx, !show);
            page.widget(cx, ids!(copilot_container))
                .set_visible(cx, show);
            page.redraw(cx);
        }
        if show {
            self.sync_screen_context(cx);
            if let Some(frame) = self.copilot.pending_frame.take() {
                if let Some(page) = &self.surface {
                    self.copilot.upload(cx, page, &frame);
                }
            } else if let Some(texture) = self.copilot.texture.texture()
                && let Some(view) = self.copilot_view(cx).borrow::<CopilotView>()
            {
                view.set_screen(cx, texture.clone());
            }
        }
    }

    fn copilot_hint(&self, cx: &mut Cx, text: &str) {
        if let Some(page) = &self.surface {
            page.widget(cx, ids!(copilot_hint)).set_text(cx, text);
        }
    }

    fn clear_shared_frame(&mut self, cx: &mut Cx) {
        self.copilot.texture = VideoTexture::default();
        self.copilot.pending_frame = None;
        if let Some(page) = &self.surface {
            page.image(cx, ids!(copilot.screen)).set_texture(cx, None);
        }
    }

    fn sync_screen_context(&mut self, cx: &mut Cx) {
        let presenter = self
            .peers
            .iter()
            .find(|p| p.screen_sharing && (p.peer_id != self.local || self.media.flags[2]))
            .map(|p| (p.peer_id.clone(), p.display_name.clone()))
            .or_else(|| self.media.flags[2].then(|| (self.local.clone(), display_name())));
        let id = presenter.as_ref().map(|p| p.0.clone());
        if self.copilot.presenter != id
            || self
                .copilot
                .link
                .as_ref()
                .is_some_and(|l| !self.peers.iter().any(|p| p.peer_id == l.peer))
        {
            self.stop_copilot(cx);
            if self.copilot.presenter != id {
                self.clear_shared_frame(cx);
                self.copilot.presenter = id;
            }
        }
        let title = self
            .meeting
            .as_ref()
            .map(|m| m.title.clone())
            .unwrap_or_default();
        if let Some(agent) = self.advisor.as_mut() {
            let (w, h) = self.copilot.texture.size();
            agent.set_screen_context(presenter.as_ref().map(|(_, name)| ScreenContextHint {
                presenter_name: name.clone(),
                title_or_ocr_summary: title,
                width: w as u32,
                height: h as u32,
            }));
        }
        if self.copilot.mode == Mode::ViewOnly && self.copilot.link.is_none() {
            self.copilot_hint(
                cx,
                presenter
                    .as_ref()
                    .map(|p| p.1.as_str())
                    .unwrap_or(tr("Local desktop preview")),
            );
        }
    }

    fn copilot_buttons(&mut self, cx: &mut Cx, actions: &Actions) {
        let Some(page) = &self.surface else { return };
        if page.button(cx, ids!(open_copilot)).clicked(actions) {
            self.show_copilot(cx, true);
        } else if page.button(cx, ids!(close_copilot)).clicked(actions) {
            self.show_copilot(cx, false);
        } else {
            let approve = page.button(cx, ids!(approve_control)).clicked(actions);
            if approve || page.button(cx, ids!(deny_control)).clicked(actions) {
                self.respond_control(cx, approve);
            }
        }
    }

    fn set_copilot_mode(&mut self, cx: &mut Cx, mode: Mode, takeover: bool) {
        self.copilot.mode = mode;
        self.copilot.takeover = takeover;
        if let Some(mut view) = self.copilot_view(cx).borrow_mut::<CopilotView>() {
            view.set_mode(cx, mode, takeover);
        }
    }

    fn send_desktop(&mut self, msg: Wire) -> bool {
        let Some(link) = self.copilot.link.as_mut() else {
            return false;
        };
        link.tx += 1;
        let packet = DesktopPacket {
            to: link.peer.clone(),
            grant: link.id,
            sequence: link.tx,
            message: msg,
        };
        let Ok(body) = serde_json::to_string(&packet) else {
            return false;
        };
        if body.len() + RDP_PREFIX.len() > 4096 {
            return false;
        }
        self.send(Signal::ChatMessage {
            text: format!("{RDP_PREFIX}{body}"),
        })
    }

    fn stop_copilot(&mut self, cx: &mut Cx) {
        if let Some(mut session) = self.copilot.session.take() {
            session.emergency_stop();
        }
        if self.copilot.link.is_some() {
            self.send_desktop(Wire::Control(Grant::EmergencyStop));
        }
        let presenter = self.copilot.presenter.take();
        self.copilot = Copilot {
            presenter,
            texture: std::mem::take(&mut self.copilot.texture),
            pending_frame: self.copilot.pending_frame.take(),
            ..Default::default()
        };
        self.set_copilot_mode(cx, Mode::ViewOnly, false);
        if let Some(page) = &self.surface {
            page.widget(cx, ids!(control_prompt)).set_visible(cx, false);
        }
    }

    fn request_mode(&mut self, cx: &mut Cx, mode: Mode) {
        self.stop_copilot(cx);
        if mode == Mode::ViewOnly {
            return;
        }
        let request = Grant::RequestControl {
            controller_peer_id: self.local.clone(),
            controller_name: display_name(),
            requested_mode: mode,
            reason: String::new(),
        };
        if let Some(peer) = self.copilot.presenter.clone().filter(|p| *p != self.local) {
            self.copilot.link = Some(ControlLink::new(peer, uuid::Uuid::new_v4(), mode, false));
            if self.send_desktop(Wire::Control(request)) {
                self.copilot_hint(cx, tr("Control request sent."));
            } else {
                self.stop_copilot(cx);
            }
            return;
        }
        self.start_local_mode(cx, mode, &request, false);
    }

    fn start_local_mode(&mut self, cx: &mut Cx, mode: Mode, request: &Grant, live: bool) {
        self.copilot.start_session(live);
        if let Some(s) = &mut self.copilot.session
            && s.request_control(&self.local, request).is_ok()
            && s.respond_control(&self.local, true, mode, LEASE_SECS)
                .is_ok()
        {
            self.set_copilot_mode(cx, mode, false);
            if !self.copilot.live_input {
                self.copilot_hint(cx, tr("Preview only"));
            }
        }
    }

    fn respond_control(&mut self, cx: &mut Cx, approved: bool) {
        let Some(link) = self
            .copilot
            .link
            .as_mut()
            .filter(|l| l.hosting && !l.approved && l.deadline > Instant::now())
        else {
            return;
        };
        let Some(session) = &mut self.copilot.session else {
            return;
        };
        let mode = link.requested;
        let Ok(response) = session.respond_control(&link.peer, approved, mode, LEASE_SECS) else {
            return;
        };
        link.approved = approved;
        link.deadline = Instant::now() + Duration::from_secs(LEASE_SECS.into());
        if let Some(page) = &self.surface {
            page.widget(cx, ids!(control_prompt)).set_visible(cx, false);
        }
        let sent = self.send_desktop(Wire::Control(response));
        if !approved || !sent {
            self.copilot.link = None;
            self.stop_copilot(cx);
        } else {
            self.set_copilot_mode(cx, mode, false);
            if !self.copilot.live_input {
                self.copilot_hint(cx, tr("Preview only"));
            }
        }
    }
    fn receive_desktop(&mut self, cx: &mut Cx, sender: &str, raw: &str) {
        if !self.connected || sender == self.local || raw.len() > 4096 {
            return;
        }
        let Ok(packet) = serde_json::from_str::<DesktopPacket>(raw) else {
            return;
        };
        if packet.to != self.local {
            return;
        }
        let Some(peer) = self.peers.iter().find(|p| p.peer_id == sender) else {
            return;
        };
        if let Wire::Control(request @ Grant::RequestControl { requested_mode, .. }) =
            &packet.message
        {
            if !self.media.flags[2]
                || self.copilot.presenter.as_deref() != Some(&self.local)
                || self.copilot.link.is_some()
                || self.copilot.session.is_some()
                || packet.sequence != 1
            {
                return;
            }
            let name = peer.display_name.clone();
            let live = self.media.capture.as_ref().is_some_and(|c| c.main_display);
            self.copilot.start_session(live);
            if !self
                .copilot
                .session
                .as_mut()
                .is_some_and(|s| s.request_control(sender, request).is_ok())
            {
                self.copilot.session = None;
                return;
            }
            let mut link = ControlLink::new(sender.into(), packet.grant, *requested_mode, true);
            link.rx = packet.sequence;
            self.copilot.link = Some(link);
            self.show_copilot(cx, true);
            if let Some(page) = &self.surface {
                let title = if *requested_mode == Mode::FreefallAutopilot {
                    tr("Freefall request from")
                } else {
                    tr("Control requested by")
                };
                page.widget(cx, ids!(control_requester))
                    .set_text(cx, &format!("{title} · {name} ({sender})"));
                page.widget(cx, ids!(control_prompt)).set_visible(cx, true);
            }
            if !self.copilot.live_input {
                self.preview_notice(cx);
            }
            return;
        }
        let Some(link) = self.copilot.link.as_mut() else {
            return;
        };
        if link.peer != sender
            || packet.grant != link.id
            || packet.sequence <= link.rx
            || Instant::now() >= link.deadline
        {
            return;
        }
        if matches!(
            packet.message,
            Wire::Control(Grant::EmergencyStop | Grant::RevokeControl { .. })
        ) {
            self.copilot.link = None;
            self.stop_copilot(cx);
            return;
        }
        if packet.sequence != link.rx + 1 {
            self.stop_copilot(cx);
            return;
        }
        link.rx = packet.sequence;
        match packet.message {
            Wire::Control(Grant::RespondControl {
                approved,
                mode,
                lease_ttl_secs,
            }) if !link.hosting && !link.approved => {
                if approved && link.requested == mode && (1..=LEASE_SECS).contains(&lease_ttl_secs)
                {
                    link.approved = true;
                    link.deadline = Instant::now() + Duration::from_secs(lease_ttl_secs.into());
                    self.set_copilot_mode(cx, mode, false);
                    self.copilot_hint(
                        cx,
                        tr("Input is sent through meeting chat. Never type secrets."),
                    );
                } else {
                    self.copilot.link = None;
                    self.stop_copilot(cx);
                    self.copilot_hint(cx, tr("Control request declined."));
                }
            }
            Wire::Input(input)
                if link.hosting && link.approved && self.media.flags[2] && input.valid() =>
            {
                if let Some(s) = &mut self.copilot.session
                    && (s.human_input(sender, input).is_err() || s.mode() == Mode::ViewOnly)
                {
                    self.stop_copilot(cx);
                }
            }
            Wire::Telemetry(event) if !link.hosting && link.approved => {
                if let Some(mut view) = self.copilot_view(cx).borrow_mut::<CopilotView>() {
                    view.telemetry(cx, &event);
                }
            }
            // A controller cannot approve a host-side effect on its own.
            _ => {}
        }
    }

    fn preview_notice(&self, cx: &mut Cx) {
        let text = if cfg!(target_os = "macos") {
            tr(
                "Enable Accessibility for Hagency Desktop in macOS Privacy & Security to control this display. Preview only.",
            )
        } else {
            tr("Preview only")
        };
        self.copilot_hint(cx, text);
        self.toast(cx, text, PopupKind::Warning);
    }

    fn start_copilot_task(&mut self, cx: &mut Cx, goal: String, dry: bool) {
        if goal.trim().is_empty() || goal.len() > 4096 {
            return;
        }
        if self.copilot.link.as_ref().is_some_and(|link| link.hosting)
            || (!dry
                && self
                    .copilot
                    .presenter
                    .as_ref()
                    .is_some_and(|id| *id != self.local))
        {
            self.copilot_hint(cx, tr("Only the presenter can start a live task."));
            return;
        }
        if self.copilot.session.as_ref().is_some_and(|s| {
            !matches!(
                s.brake().state(),
                AutopilotState::Idle | AutopilotState::Finished | AutopilotState::Aborted
            )
        }) {
            return;
        }
        // A viewer can rehearse over a remote screen. Its goal stays on this
        // device and takeover input must never use a previous remote grant.
        self.stop_copilot(cx);
        let mode = Mode::FreefallAutopilot;
        self.start_local_mode(
            cx,
            mode,
            &Grant::RequestControl {
                controller_peer_id: self.local.clone(),
                controller_name: display_name(),
                requested_mode: mode,
                reason: String::new(),
            },
            !dry && DESKTOP,
        );
        if !dry && DESKTOP {
            #[cfg(any(
                target_os = "macos",
                target_os = "windows",
                all(target_os = "linux", not(target_env = "ohos"))
            ))]
            if !cfg!(target_os = "macos") || self.copilot.live_input {
                self.copilot_hint(cx, tr("Checking Freefall…"));
                self.copilot.plan(&self.local, goal);
                return;
            }
            self.preview_notice(cx);
        }
        if !self.copilot.preview(&self.local, &goal) {
            self.copilot_hint(cx, tr("Freefall task failed."));
        }
    }

    fn copilot_action(&mut self, cx: &mut Cx, action: CopilotAction) {
        if !self.connected {
            return;
        }
        match action {
            CopilotAction::EmergencyStop => {
                self.stop_copilot(cx);
                self.copilot_hint(cx, tr("Remote control stopped."));
                return;
            }
            CopilotAction::RequestMode(mode) => self.request_mode(cx, mode),
            CopilotAction::Input(event) => {
                if !event.valid() {
                    return;
                }
                if let Some(link) = &self.copilot.link {
                    if !link.hosting
                        && link.approved
                        && self.copilot.mode == Mode::HumanRemote
                        && !matches!(event, remote::RemoteInputEvent::ClipboardSync { .. })
                        && !self.send_desktop(Wire::Input(event))
                    {
                        self.stop_copilot(cx);
                    }
                } else if let Some(s) = self.copilot.session.as_mut() {
                    let _ = s.human_input(&self.local, event);
                }
            }
            CopilotAction::Start { goal, dry_run } => self.start_copilot_task(cx, goal, dry_run),
            CopilotAction::Decide {
                approval_id,
                decision,
            } => {
                if let Some(session) = self.copilot.session.as_mut()
                    && let Ok(Some(job)) = session.decide(&approval_id, decision)
                {
                    self.copilot.execute(job);
                }
            }
            CopilotAction::ResumeAutopilot => {
                if let Some(s) = &mut self.copilot.session {
                    let _ = s.resume_autopilot();
                }
            }
            CopilotAction::None => return,
        }
        self.sync_telemetry(cx);
    }

    fn sync_telemetry(&mut self, cx: &mut Cx) {
        let Some(s) = self.copilot.session.as_ref() else {
            return;
        };
        let mode = s.mode();
        let takeover = matches!(s.brake().state(), AutopilotState::HumanTakeover);
        if (mode, takeover) != (self.copilot.mode, self.copilot.takeover) {
            self.set_copilot_mode(cx, mode, takeover);
        }
        let widget = self.copilot_view(cx);
        while let Some(event) = self
            .copilot
            .session
            .as_mut()
            .and_then(|s| s.pop_telemetry())
        {
            if let Some(mut view) = widget.borrow_mut::<CopilotView>() {
                view.telemetry(cx, &event);
            }
            if self
                .copilot
                .link
                .as_ref()
                .is_some_and(|l| l.hosting && l.approved)
            {
                self.send_desktop(Wire::Telemetry(event));
            }
        }
    }

    fn copilot_tick(&mut self, cx: &mut Cx) {
        let now = Instant::now();
        if self
            .copilot_notice_until
            .get()
            .is_some_and(|deadline| now >= deadline)
        {
            self.copilot_notice_until.set(None);
            if let Some(page) = &self.surface {
                page.widget(cx, ids!(copilot_notice)).set_visible(cx, false);
            }
        }
        if self
            .copilot
            .link
            .as_ref()
            .is_some_and(|l| now >= l.deadline)
            || self.copilot.session.as_mut().is_some_and(|s| s.poll())
        {
            let unanswered = self
                .copilot
                .link
                .as_ref()
                .is_some_and(|l| !l.hosting && !l.approved);
            self.stop_copilot(cx);
            if unanswered {
                self.toast(
                    cx,
                    tr("No control response. Both clients need verified participant identities."),
                    PopupKind::Warning,
                );
            }
            self.copilot_hint(cx, tr("Remote control stopped."));
            return;
        }
        #[cfg(any(
            target_os = "macos",
            target_os = "windows",
            all(target_os = "linux", not(target_env = "ohos"))
        ))]
        if let Some(rx) = self.copilot.worker.as_mut() {
            let result = match rx.try_recv() {
                Ok(result) => result,
                Err(oneshot::error::TryRecvError::Empty) => return,
                Err(_) => DriverResult::Failed,
            };
            self.copilot.worker = None;
            let ok = match result {
                DriverResult::Plan(path, steps) => {
                    self.copilot.driver = Some(path);
                    self.copilot
                        .session
                        .as_mut()
                        .is_some_and(|s| s.start_task(&self.local, steps, false).is_ok())
                }
                DriverResult::Preview(goal) => {
                    self.copilot_hint(cx, tr("Freefall is unavailable. Running a preview."));
                    self.copilot.preview(&self.local, &goal)
                }
                DriverResult::Finished(id, ok) => {
                    self.copilot
                        .session
                        .as_mut()
                        .is_some_and(|s| s.complete_action(id, ok).is_ok())
                        && ok
                }
                DriverResult::Failed => false,
            };
            if !ok {
                if let Some(s) = self.copilot.session.as_mut() {
                    s.abort();
                }
                self.copilot_hint(cx, tr("Freefall task failed."));
            }
        }
        if let Some(s) = self.copilot.session.as_mut()
            && matches!(s.brake().state(), AutopilotState::Running)
            && self
                .copilot
                .next_step
                .is_none_or(|deadline| now >= deadline)
        {
            self.copilot.next_step = Some(now + Duration::from_millis(650));
            if let Ok(Some(job)) = s.advance() {
                self.copilot.execute(job);
            }
        }
        self.sync_telemetry(cx);
    }
}

const DESKTOP: bool = cfg!(any(
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", not(target_env = "ohos"))
));
type LiveStatus = (MeetingStatus, usize);
static LIVE_MEETINGS: LazyLock<Mutex<HashMap<String, LiveStatus>>> =
    LazyLock::new(Default::default);

// Participant credentials are separate from the host-only session cache.
static KNOWN_PASSCODES: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(|| {
    Mutex::new(parse_known_pins(
        &std::env::var("HAGENCY_MEET_KNOWN_PINS").unwrap_or_default(),
    ))
});

fn parse_known_pins(raw: &str) -> HashMap<String, String> {
    raw.split(',')
        .filter_map(|entry| {
            let (raw, pin) = entry.trim().split_once(':')?;
            let code = MeetingCode::parse(raw.trim()).ok()?;
            let pin = pin.trim();
            validate_passcode(pin).then(|| (code.digits().to_owned(), pin.to_owned()))
        })
        .collect()
}

fn remember_passcode(code: &str, pin: Option<&str>) {
    if let Some(pin) = pin.filter(|p| validate_passcode(p))
        && let Ok(code) = MeetingCode::parse(code)
        && let Ok(mut pins) = KNOWN_PASSCODES.lock()
        && !pins.get(code.digits()).is_some_and(|v| v == pin)
    {
        pins.insert(code.digits().to_owned(), pin.to_owned());
    }
}

fn known_passcode(code: &str) -> Option<String> {
    let code = MeetingCode::parse(code).ok()?;
    KNOWN_PASSCODES.lock().ok()?.get(code.digits()).cloned()
}

pub(crate) fn live_meeting_status(raw_code: &str) -> Option<LiveStatus> {
    let code = MeetingCode::parse(raw_code).ok()?;
    LIVE_MEETINGS.lock().ok()?.get(code.digits()).copied()
}

// The timeline draws outside Coordinator but on the same UI thread.
thread_local! {
    static JOINING_CODE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

pub(crate) fn sync_live_card(cx: &mut Cx, card: &WidgetRef, code: &str, rebound: bool) {
    sync_card_status(cx, card, code, rebound);
    // set_live_status resets joining. Apply it last and only on a transition,
    // because set_joining requests a redraw even when the flag is unchanged.
    let joining = JOINING_CODE.with_borrow(|active| {
        active
            .as_ref()
            .is_some_and(|id| MeetingCode::parse(code).is_ok_and(|code| code.digits() == id))
    });
    if card
        .button(cx, ids!(join))
        .borrow()
        .is_some_and(|b| b.enabled() == joining)
        && let Some(mut view) = card.borrow_mut::<hagency_meet_ui::TimelineMeetingCard>()
    {
        view.set_joining(cx, joining);
    }
}

// TimelineMeetingCard::set_live_status requests a redraw. Cache by widget
// as two invite events for a single meeting can be visible at once.
fn sync_card_status(cx: &mut Cx, card: &WidgetRef, code: &str, rebound: bool) {
    thread_local! {
        static LAST: std::cell::RefCell<HashMap<WidgetUid,(String, LiveStatus)>> = Default::default();
    }
    if let Some(pin) = known_passcode(code)
        && let Some(mut view) = card.borrow_mut::<hagency_meet_ui::TimelineMeetingCard>()
    {
        view.set_known_passcode(cx, Some(&pin));
    }
    let Some(status) = live_meeting_status(code) else {
        return;
    };
    LAST.with_borrow_mut(|cache| {
        let uid = card.widget_uid();
        if !rebound
            && cache
                .get(&uid)
                .is_some_and(|(id, prev)| id == code && *prev == status)
        {
            return;
        }
        if let Some(mut view) = card.borrow_mut::<hagency_meet_ui::TimelineMeetingCard>() {
            if cache.len() > 2048 {
                cache.clear();
            }
            view.set_live_status(cx, status.0, status.1);
            cache.insert(uid, (code.to_owned(), status));
        }
    });
}

fn update_live(cx: &mut Cx, code: &str, status: MeetingStatus, count: usize) {
    if let Ok(code) = MeetingCode::parse(code)
        && let Ok(mut live) = LIVE_MEETINGS.lock()
        && live.insert(code.digits().to_owned(), (status, count)) != Some((status, count))
    {
        cx.redraw_all();
    }
}

fn now_unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn clean_meeting(mut info: MeetingInfo, pass: Option<&str>) -> MeetingInfo {
    info.host_passcode = None;
    info.passcode = info
        .passcode
        .filter(|pin| validate_passcode(pin))
        .or_else(|| pass.filter(|pin| validate_passcode(pin)).map(str::to_owned))
        .or_else(|| known_passcode(&info.meeting_code));
    info.join_url = hagency_meet_proto::strip_pwd_from_join_url(&info.join_url);
    info.deep_link_url = hagency_meet_proto::strip_pwd_from_join_url(&info.deep_link_url);
    info.pwd_token = None;
    info
}

static EXTERNAL: Mutex<Option<Intent>> = Mutex::new(None);

/// Accept a cold or warm launch. A link selects a code, never the server to
/// which a Matrix identity is disclosed. Always ask the user before joining.
pub fn enqueue_external_meet_link(raw_url_or_code: &str) {
    if let Some(intent) = Intent::parse(raw_url_or_code) {
        *EXTERNAL.lock().unwrap_or_else(|e| e.into_inner()) = Some(intent);
        SignalToUI::set_ui_signal();
    }
}

pub(super) fn timeline_invite(
    event: &matrix_sdk_ui::timeline::EventTimelineItem,
) -> Option<MatrixMeetingInviteContent> {
    if event.content().is_redacted() {
        return None;
    }
    parse_timeline_invite(event.original_json()?.json().get())
}

fn parse_timeline_invite(raw: &str) -> Option<MatrixMeetingInviteContent> {
    if !raw.contains(MATRIX_MEETING_INVITE_EVENT) {
        return None;
    }
    let json: serde_json::Value = serde_json::from_str(raw).ok()?;
    let invite = match json.get("type")?.as_str()? {
        MATRIX_MEETING_INVITE_EVENT => MatrixMeetingInviteContent::parse(raw),
        "m.room.message" if json["content"]["msgtype"] == "m.text" => {
            MatrixMeetingInviteContent::parse(
                &json["content"]
                    .get(MATRIX_MEETING_INVITE_EVENT)?
                    .to_string(),
            )
        }
        _ => None,
    }?;
    remember_passcode(&invite.meeting_code, invite.passcode.as_deref());
    Some(invite)
}

// The SDK's default timeline filter drops unknown message-like types.
// Keep the canonical event for interoperating clients and reference it from
// a visible text message containing only the participant invitation.
fn invite_fallback(content: &MatrixMeetingInviteContent, event_id: &str) -> serde_json::Value {
    serde_json::json!({
        "msgtype": "m.text", "body": content.body,
        (MATRIX_MEETING_INVITE_EVENT): content,
        "m.relates_to": {"rel_type":"m.reference", "event_id":event_id}
    })
}

#[derive(Clone, Default)]
struct Intent {
    code: String,
    pass: Option<String>,
    token: Option<String>,
    room: Option<(OwnedRoomId, String)>,
    screen: bool,
    microphone: bool,
    video: bool,
    base: String,
    created: Option<MeetingInfo>,
}
impl Intent {
    fn parse(raw: &str) -> Option<Self> {
        let parsed = parse_invite_from_text(raw.trim());
        let code = parsed
            .meeting_code
            .or_else(|| MeetingCode::parse(raw.trim()).ok())?;
        Some(Self {
            code: code.digits().into(),
            pass: parsed.passcode,
            token: parsed.pwd_token,
            microphone: true,
            ..Default::default()
        })
    }
    fn from_info(info: MeetingInfo) -> Self {
        Self {
            code: info.meeting_code.clone(),
            pass: info.passcode.clone(),
            token: info.pwd_token.clone(),
            created: Some(info),
            ..Default::default()
        }
    }
}

fn host(ui: &WidgetRef, cx: &mut Cx) -> CallWindowHostRef {
    ui.widget(cx, ids!(call_window_host)).as_call_window_host()
}
#[derive(Clone, Debug)]
struct MeetingNotice(String, PopupKind);
fn notice(message: &'static str, kind: PopupKind) {
    Cx::post_action(MeetingNotice(tr(message).to_owned(), kind));
}
#[cfg(target_os = "macos")]
pub(super) fn screen_permission_notice() {
    notice(
        "Grant Screen Recording permission in macOS System Settings to share your full desktop; sharing Hagency window meanwhile.",
        PopupKind::Warning,
    );
}
fn failed() {
    notice(
        "Meeting unavailable. Check the meeting number and connection.",
        PopupKind::Error,
    );
}

fn display_name() -> String {
    crate::sliding_sync::current_user_id()
        .map(|u| u.localpart().to_owned())
        .unwrap_or_else(|| tr("Guest").to_owned())
}

async fn server(client: Option<&Client>) -> String {
    if let Some(base) = call_link::override_base() {
        return base;
    }
    if let Some(client) = client
        && let Some(base) = call_link::fetch_well_known_call_base(client).await
    {
        return base;
    }
    DEFAULT_FALLBACK_CALL_BASE.to_owned()
}

async fn openid(client: Option<&Client>, base: &str) -> Option<(String, String)> {
    // LAN testing is guest-only. Never transmit a real OpenID token over HTTP.
    if !base.starts_with("https://") {
        return None;
    }
    let response = client?.account().request_openid_token().await.ok()?;
    Some((
        response.access_token,
        response.matrix_server_name.to_string(),
    ))
}

// MeetApiClient reports "HTTP <status> <reason> <code>". Match the
// status and trailing server code separately, never a substring of a URL.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ApiFailure {
    Passcode,
    Unauthorized,
    Other,
}

impl ApiFailure {
    fn classify(error: &str) -> Self {
        let Some(status) = error.strip_prefix("HTTP ") else {
            return Self::Other;
        };
        if status.ends_with(" invalid_passcode") {
            Self::Passcode
        } else if status.split_ascii_whitespace().next() == Some("401") {
            Self::Unauthorized
        } else {
            Self::Other
        }
    }
}

async fn join(intent: Intent, name: String) -> Result<JoinMeetingOutcome, String> {
    let api = MeetApiClient::new(&intent.base)?;
    // Only /join consumes the disposable creator credential. Never use
    // a token from a pasted invite to claim ownership of an anonymous room.
    if intent.created.as_ref().is_some_and(|m| {
        m.host_user_id.is_none() && m.pwd_token.is_some() && m.pwd_token == intent.token
    }) {
        return api
            .join_as_matrix_user(
                &intent.code,
                &JoinMeetingRequest {
                    display_name: name,
                    openid_access_token: None,
                    matrix_server_name: None,
                    passcode: intent.pass,
                    pwd_token: intent.token,
                    device_id: None,
                },
            )
            .await;
    }
    let client = get_client();
    let (openid_access_token, matrix_server_name) =
        openid(client.as_ref(), &intent.base).await.unzip();
    join_with_credentials(
        &api,
        &intent.code,
        JoinMeetingRequest {
            display_name: name,
            openid_access_token,
            matrix_server_name,
            passcode: intent.pass,
            pwd_token: intent.token,
            device_id: client.and_then(|c| c.device_id().map(|d| d.as_str().to_owned())),
        },
    )
    .await
}

async fn join_with_credentials(
    api: &MeetApiClient,
    code: &str,
    request: JoinMeetingRequest,
) -> Result<JoinMeetingOutcome, String> {
    if request.openid_access_token.is_some() {
        let result = api.join_as_matrix_user(code, &request).await;
        let has_invite = [request.passcode.as_deref(), request.pwd_token.as_deref()]
            .into_iter()
            .flatten()
            .any(|s| !s.trim().is_empty());
        if !has_invite
            || !matches!(&result, Err(e) if ApiFailure::classify(e) == ApiFailure::Unauthorized)
        {
            return result;
        }
    }
    // Rebuild the guest body so no OpenID token, server or device ID crosses over.
    api.join_as_guest(
        code,
        &JoinGuestRequest {
            display_name: request.display_name,
            passcode: request.passcode,
            pwd_token: request.pwd_token,
        },
    )
    .await
}

fn invitation(info: &MeetingInfo) -> String {
    format!(
        "{}\n\n{}",
        format_invite_text(info, InviteLocale::ZhCn),
        format_invite_text(info, InviteLocale::EnUs)
    )
}

fn share(
    coordinator: &Coordinator,
    cx: &mut Cx,
    meeting: &MeetingInfo,
    room_id: Option<OwnedRoomId>,
) {
    let clean = clean_meeting(meeting.clone(), None);
    let meeting = &clean;
    let text = invitation(meeting);
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    let copied = arboard::Clipboard::new()
        .and_then(|mut board| board.set_text(text.clone()))
        .is_ok();
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    )))]
    let copied = false;
    if !copied {
        cx.copy_to_clipboard(&text);
    }
    coordinator.toast(
        cx,
        tr("Meeting invitation copied to clipboard."),
        PopupKind::Success,
    );
    let Some(id) = room_id else {
        return;
    };
    let Some(room) = get_client().and_then(|c| c.get_room(&id)) else {
        notice("Meeting invitation could not be sent", PopupKind::Error);
        return;
    };
    let Some(content) = MatrixMeetingInviteContent::from_meeting(meeting) else {
        notice("Meeting invitation could not be sent", PopupKind::Error);
        return;
    };
    let epoch = account_session::epoch();
    account_session::spawn(async move {
        if epoch != account_session::epoch() {
            return;
        }
        let sent = match room
            .send_raw(MATRIX_MEETING_INVITE_EVENT, serde_json::json!(content))
            .await
        {
            Ok(response) if epoch == account_session::epoch() => room
                .send_raw(
                    "m.room.message",
                    invite_fallback(&content, response.response.event_id.as_str()),
                )
                .await
                .is_ok(),
            _ => false,
        };
        if !sent && epoch == account_session::epoch() {
            notice("Meeting invitation could not be sent", PopupKind::Error);
            SignalToUI::set_ui_signal();
        }
    });
}

enum Reply {
    Lobby(Intent, String),
    Scheduled(MeetingInfo, bool, Option<OwnedRoomId>),
    Joined(JoinMeetingOutcome, Option<Intent>),
    List(String, Vec<MeetingInfo>),
}
struct Job {
    epoch: u64,
    rx: oneshot::Receiver<Result<Reply, String>>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Job {
    fn spawn(f: impl std::future::Future<Output = Result<Reply, String>> + Send + 'static) -> Self {
        let epoch = account_session::epoch();
        let (tx, rx) = oneshot::channel();
        let task = account_session::spawn(async move {
            let value = f.await;
            if tx.send(value).is_ok() {
                SignalToUI::set_ui_signal();
            }
        });
        Self { epoch, rx, task }
    }
    fn take(slot: &mut Option<Self>) -> Option<Result<Reply, String>> {
        let job = slot.as_mut()?;
        if job.epoch != account_session::epoch() {
            *slot = None;
            return None;
        }
        let value = match job.rx.try_recv() {
            Ok(result) => Some(result),
            Err(oneshot::error::TryRecvError::Empty) => return None,
            Err(oneshot::error::TryRecvError::Closed) => {
                Some(Err("Meeting request cancelled".into()))
            }
        };
        *slot = None;
        value
    }
}

async fn preview(mut intent: Intent) -> Result<Reply, String> {
    if intent.base.is_empty() {
        intent.base = server(get_client().as_ref()).await;
    }
    let preview = MeetApiClient::new(&intent.base)?
        .preview_meeting(&intent.code)
        .await?;
    Ok(Reply::Lobby(intent, preview.title))
}

struct Create {
    title: String,
    policy: GuestJoinPolicy,
    pmi: bool,
    pass: Option<String>,
    host_passcode: Option<String>,
    when: Option<(i64, u32)>,
    room: Option<OwnedRoomId>,
    share: bool,
    video: bool,
    direct_join: bool,
}
impl Create {
    fn quick(name: &str, pmi: bool, video: bool) -> Self {
        let title = format!("{name}{}", tr("'s Quick Meeting"));
        Self {
            title,
            pmi,
            video,
            policy: GuestJoinPolicy::PasscodeDirect,
            pass: None,
            host_passcode: None,
            when: None,
            room: None,
            share: false,
            direct_join: true,
        }
    }
    async fn run(self) -> Result<Reply, String> {
        let client = get_client();
        let base = server(client.as_ref()).await;
        self.create_at(client.as_ref(), base).await
    }

    async fn create_at(self, client: Option<&Client>, base: String) -> Result<Reply, String> {
        let api = MeetApiClient::new(&base)?;
        let (start, end) = self
            .when
            .map(|(s, m)| (Some(s), s.checked_add(i64::from(m) * 60_000)))
            .unwrap_or_default();
        let mut request = CreateMeetingRequest {
            title: self.title.clone(),
            use_pmi: self.pmi,
            passcode: self.pass,
            host_passcode: self.host_passcode,
            guest_join_policy: self.policy,
            scheduled_start_ms: start,
            scheduled_end_ms: end,
            matrix_room_id: self.room.as_ref().map(ToString::to_string),
            openid_access_token: openid(client, &base).await.map(|v| v.0),
            host_display_name: Some(display_name()),
        };
        let info = create_with_fallback(&api, &mut request, client, &base).await?;
        if self.when.is_some() {
            return Ok(Reply::Scheduled(info, self.share, self.room));
        }
        let mut intent = Intent::from_info(info);
        intent.base = base;
        intent.video = self.video;
        intent.microphone = !self.direct_join;
        intent.room = self.room.map(|r| (r, self.title.clone()));
        if self.direct_join {
            let outcome = join(intent.clone(), display_name()).await?;
            Ok(Reply::Joined(outcome, Some(intent)))
        } else {
            Ok(Reply::Lobby(intent, self.title))
        }
    }
}

// Only repeat a rejected POST. An ambiguous transport failure might
// already have created the meeting. PMI always requires a real identity.
async fn create_with_fallback(
    api: &MeetApiClient,
    request: &mut CreateMeetingRequest,
    client: Option<&Client>,
    base: &str,
) -> Result<MeetingInfo, String> {
    let mut refreshed = false;
    loop {
        match api.create_meeting(request).await {
            Err(e)
                if request.openid_access_token.is_some()
                    && ApiFailure::classify(&e) == ApiFailure::Unauthorized =>
            {
                request.openid_access_token = if refreshed {
                    None
                } else {
                    openid(client, base).await.map(|t| t.0)
                };
                refreshed = true;
                if request.use_pmi && request.openid_access_token.is_none() {
                    return Err(e);
                }
            }
            result => return result,
        }
    }
}

async fn room_call(
    room: OwnedRoomId,
    title: String,
    link: String,
    video: bool,
) -> Result<Reply, String> {
    let client = get_client();
    let mut intent = Intent::parse(&link);
    if intent.is_none()
        && let Some(client) = client.as_ref()
    {
        let current = read_room_msc3401_state(client, &room).await;
        intent = current
            .advertised_focus_url
            .as_deref()
            .and_then(Intent::parse);
    }
    if let Some(mut intent) = intent {
        intent.room = Some((room, title));
        intent.video = video;
        return preview(intent).await;
    }
    Create {
        title,
        pmi: false,
        video,
        policy: GuestJoinPolicy::PasscodeDirect,
        pass: None,
        host_passcode: None,
        when: None,
        room: Some(room),
        share: false,
        direct_join: false,
    }
    .run()
    .await
}

struct Recording {
    uid: WidgetUid,
    code: String,
    leaving: bool,
    stopping: bool,
}

fn save_recording(tmp: &Path, dir: &Path, code: &str) -> std::io::Result<PathBuf> {
    let code = MeetingCode::parse(code).map_err(|_| std::io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(dir)?;
    let stem = format!("Hagency-Meet-{}-{}", code.digits(), now_unix_ms() / 1000);
    let mut path = dir.join(format!("{stem}.mp4"));
    let mut suffix = 1;
    while path.try_exists()? {
        path = dir.join(format!("{stem}-{suffix}.mp4"));
        suffix += 1;
    }
    if let Err(err) = std::fs::rename(tmp, &path) {
        if err.kind() != std::io::ErrorKind::CrossesDevices {
            return Err(err);
        }
        std::fs::copy(tmp, &path)?;
        std::fs::remove_file(tmp)?;
    }
    Ok(path)
}

#[derive(Default)]
struct RenderStats {
    sampled_at: Option<Instant>,
    primary: Option<(String, bool)>,
    dimensions: (u32, u32),
    frames: u32,
}

impl RenderStats {
    fn select(&mut self, primary: Option<(String, bool)>) {
        if self.primary != primary {
            self.primary = primary;
            self.frames = 0;
            self.dimensions = (0, 0);
        }
    }

    fn rendered(&mut self, frame: &DecodedVideoFrame) {
        if self
            .primary
            .as_ref()
            .is_some_and(|(id, screen)| *id == frame.peer_id && *screen == frame.is_screen_share)
        {
            self.frames += 1;
            self.dimensions = if frame.rotation_deg % 180 == 90 {
                (frame.height, frame.width)
            } else {
                (frame.width, frame.height)
            };
        }
    }

    fn sample(
        &mut self,
        now: Instant,
        read: impl FnOnce() -> hagency_rtc::NetworkQualitySnapshot,
    ) -> Option<hagency_meet_ui::UiNetworkQuality> {
        let elapsed = self.sampled_at.map(|t| now.saturating_duration_since(t));
        if elapsed.is_some_and(|d| d < Duration::from_secs(1)) {
            return None;
        }
        self.sampled_at = Some(now);
        let fps = elapsed.map_or(0, |d| (self.frames as f64 / d.as_secs_f64()).round() as u32);
        self.frames = 0;
        let q = read();
        Some(hagency_meet_ui::UiNetworkQuality {
            bars: q.bars,
            rtt_ms: q.rtt_ms,
            jitter_ms: q.jitter_ms,
            loss_up_pct: q.loss_up_pct,
            loss_down_pct: q.loss_down_pct,
            bitrate_up_kbps: q.bitrate_up_kbps,
            bitrate_down_kbps: q.bitrate_down_kbps,
            width: self.dimensions.0,
            height: self.dimensions.1,
            fps,
            transport: q.transport,
        })
    }
}

#[derive(Default)]
pub(crate) struct Coordinator {
    stats: RenderStats,
    advisor: Option<MeetingAgentSession>,
    copilot: Copilot,
    copilot_notice_until: std::cell::Cell<Option<Instant>>,
    joining_code: Option<String>,
    job: Option<Job>,
    list: Option<Job>,
    intent: Option<Intent>,
    surface: Option<WidgetRef>,
    dialog: Option<WidgetRef>,
    pip_view: Option<WidgetRef>,
    entered_passcode: Option<String>,
    entered_host_passcode: Option<String>,
    host_passcodes: HashMap<String, String>,
    received_ms: i64,
    elapsed: Option<u64>,
    pending_share_source: Option<Option<String>>,
    share_request: Option<(String, String)>,
    auto_share: bool,
    local_recording: bool,
    room_recording_active: bool,
    recorder_name: Option<String>,
    recording: Option<Recording>,
    agenda_account: Option<(u64, bool)>,
    agenda: Vec<MeetingInfo>,
    recently_ended: HashMap<String, Instant>,
    desktop: bool,
    pip: bool,
    connected: bool,
    direct_stage: bool,
    secure_signaling: bool,
    timer: Timer,
    agenda_retry: Option<(Timer, String)>,
    rtc: Option<RtcSessionController>,
    #[cfg(test)]
    signal_sink: Option<std::sync::mpsc::Sender<Signal>>,
    #[cfg(test)]
    test_service: Option<String>,
    media: Devices,
    local: String,
    local_role: ParticipantRole,
    hand_raised: bool,
    guest_screen_share_allowed: bool,
    self_unmute_blocked: bool,
    mute_all_blocks_unmute: bool,
    // HostControlApplied is separate from the RTC roster. The latter
    // retains the role from Welcome/PeerJoined even after promotion.
    role_changes: std::collections::HashMap<String, ParticipantRole>,
    sources_refreshed: Option<Instant>,
    source_count: usize,
    meeting: Option<MeetingInfo>,
    peers: Vec<ParticipantSummary>,
    waiting: Vec<(String, String)>,
    subscriptions: Vec<(String, bool, VideoQualityLayer)>,
    pending_subscriptions: std::collections::VecDeque<Signal>,
    needs_hub: bool,
    clipboard_request: Option<u64>,
    title: String,
}

fn set_passcode_visible(cx: &mut Cx, page: &WidgetRef, visible: bool) {
    page.widget(cx, ids!(passcode_group))
        .set_visible(cx, visible);
    page.widget(cx, ids!(passcode)).set_visible(cx, visible);
}

fn configure_lobby(cx: &mut Cx, page: &WidgetRef, intent: &Intent, title: &str) {
    let name = display_name();
    page.widget(cx, ids!(heading)).set_text(cx, title);
    page.text_input(cx, ids!(display_name)).set_text(cx, &name);
    page.text_input(cx, ids!(passcode))
        .set_text(cx, intent.pass.as_deref().unwrap_or(""));
    set_passcode_visible(cx, page, intent.token.is_none());
    let badge = page.widget(cx, ids!(meeting_code_badge));
    if !badge.is_empty() {
        let formatted = MeetingCode::parse(&intent.code).map(|code| code.formatted());
        badge.set_visible(cx, formatted.is_ok());
        if let Ok(code) = formatted {
            let prefix = tr("Meeting ID:");
            let gap = if prefix.ends_with('：') { "" } else { " " };
            badge.set_text(cx, &format!("{prefix}{gap}{code}"));
        }
    }
    if let Some(mut lobby) = page
        .widget(cx, ids!(lobby))
        .borrow_mut::<PreJoinLobbyView>()
    {
        lobby.set_display_name(cx, &name);
        lobby.set_devices_enabled(cx, intent.microphone, intent.video);
    }
}

fn end_message(reason: &str) -> &'static str {
    match reason {
        "ended_by_host" | "host_ended" => "The host has ended the meeting.",
        _ => "Meeting ended",
    }
}

impl Coordinator {
    fn toast(&self, cx: &mut Cx, text: &str, kind: PopupKind) {
        let error = matches!(kind, PopupKind::Error | PopupKind::Warning);
        if let Some(dialog) = &self.dialog {
            let join = dialog.widget(cx, ids!(join_dialog));
            if join.visible() {
                if let Some(mut v) = join.borrow_mut::<JoinMeetingDialogView>() {
                    v.set_error(cx, text);
                }
            } else if let Some(mut v) = dialog
                .widget(cx, ids!(schedule_dialog))
                .borrow_mut::<ScheduleMeetingDialogView>()
            {
                v.set_error(cx, text);
            }
            return;
        }
        if let Some(page) = &self.surface {
            if page.widget(cx, ids!(copilot_container)).visible() {
                let banner = page.widget(cx, ids!(copilot_notice));
                banner.set_text(cx, text);
                banner.set_visible(cx, true);
                self.copilot_notice_until
                    .set(Some(Instant::now() + Duration::from_secs(6)));
            } else if page.widget(cx, ids!(stage_container)).visible() {
                if let Some(mut v) = page
                    .widget(cx, ids!(stage))
                    .borrow_mut::<MeetingStageView>()
                {
                    v.show_toast(cx, text, error);
                }
            } else if let Some(mut v) = page
                .widget(cx, ids!(lobby))
                .borrow_mut::<PreJoinLobbyView>()
            {
                v.show_toast(cx, text, error);
            }
            return;
        }
        enqueue_popup_notification(text.to_owned(), kind, Some(5.));
    }

    fn close_dialog(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if self.dialog.take().is_none() {
            return;
        }
        if DESKTOP {
            host(ui, cx).close_dialog(cx);
        } else if self.surface.is_none() {
            let overlay = ui.view(cx, ids!(meeting_overlay));
            if let Some(mut v) = overlay.borrow_mut() {
                v.children.clear();
                cx.widget_tree_mark_dirty(v.widget_uid());
            }
            overlay.set_visible(cx, false);
        }
    }

    fn open_dialog(
        &mut self,
        cx: &mut Cx,
        ui: &WidgetRef,
        state: &AppState,
        schedule: bool,
        share: bool,
    ) {
        let page = if DESKTOP {
            let Some(dialog) = host(ui, cx).open_dialog(cx) else {
                failed();
                return;
            };
            dialog
        } else {
            let page = cx.with_vm(|vm| {
                let v = script_eval!(vm,{mod.widgets.MeetDialogs {}});
                WidgetRef::script_from_value(vm, v)
            });
            let overlay = ui.view(cx, ids!(meeting_overlay));
            if let Some(mut v) = overlay.borrow_mut() {
                v.children.clear();
                v.children.push((id!(dialogs), page.clone()));
                cx.widget_tree_mark_dirty(v.widget_uid());
            }
            overlay.set_visible(cx, true);
            page
        };
        let join = page.widget(cx, ids!(join_dialog));
        let plan = page.widget(cx, ids!(schedule_dialog));
        join.set_visible(cx, !schedule);
        plan.set_visible(cx, schedule);
        if schedule {
            let room = state.selected_room.as_ref().map(|r| {
                (
                    r.room_id().to_string(),
                    r.room_name().display().into_owned(),
                )
            });
            if let Some(mut dialog) = plan.borrow_mut::<ScheduleMeetingDialogView>() {
                dialog.set_matrix_room(
                    cx,
                    room.as_ref().map(|(id, name)| (id.as_str(), name.as_str())),
                );
            }
        } else if let Some(mut dialog) = join.borrow_mut::<JoinMeetingDialogView>() {
            dialog.prepare(cx, &display_name(), share);
            #[cfg(any(
                target_os = "macos",
                target_os = "windows",
                all(target_os = "linux", not(target_env = "ohos"))
            ))]
            dialog.set_clipboard_hint(
                cx,
                &arboard::Clipboard::new()
                    .and_then(|mut b| b.get_text())
                    .unwrap_or_default(),
            );
            if !DESKTOP {
                self.clipboard_request = Some(cx.read_clipboard());
            }
        }
        self.dialog = Some(page);
    }

    // Resolve away from the UI thread. Tests use a per-coordinator loopback
    // service so no process-wide URL or account setting has to change.
    fn service(&self) -> impl std::future::Future<Output = String> + Send + 'static + use<> {
        #[cfg(test)]
        let test_service = self.test_service.clone();
        async move {
            #[cfg(test)]
            if let Some(url) = test_service {
                return url;
            }
            server(get_client().as_ref()).await
        }
    }

    fn prepare_entry(&mut self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        if self.joining_code.is_some() {
            return false;
        }
        if self.connected {
            self.compact(cx, ui, false);
            let message = tr(
                "You are already in an active meeting. Leave it first to start or join another.",
            );
            self.toast(cx, message, PopupKind::Info);
            return false;
        }
        if self.surface.is_some() {
            self.close(cx, ui);
        }
        if self.job.is_some() {
            self.toast(
                cx,
                tr("A meeting request is already in progress."),
                PopupKind::Info,
            );
            return false;
        }
        self.close_dialog(cx, ui);
        self.entered_passcode = None;
        self.media.connect_audio = true;
        true
    }

    fn refresh(&mut self, cx: &mut Cx, ui: &WidgetRef, state: &AppState) {
        self.needs_hub = true;
        self.hub(cx, ui, state);
        self.reload_agenda(None);
    }

    fn reload_agenda(&mut self, base: Option<String>) {
        self.list = Some(Job::spawn(async move {
            let base = match base {
                Some(base) => base,
                None => server(get_client().as_ref()).await,
            };
            let items = MeetApiClient::new(&base)?.list_meetings().await?;
            Ok(Reply::List(base, items))
        }));
    }
    fn apply_agenda(
        &mut self,
        cx: &mut Cx,
        ui: &WidgetRef,
        base: &str,
        mut meetings: Vec<MeetingInfo>,
    ) {
        // A list fetched during WebSocket shutdown can still contain the last
        // snapshot of a dissolved meeting. Filter before updating chat cards too.
        self.recently_ended
            .retain(|_, at| at.elapsed() < Duration::from_secs(3));
        meetings.retain(|m| {
            m.status != MeetingStatus::Ended && !self.recently_ended.contains_key(&m.meeting_code)
        });
        if let Ok(mut live) = LIVE_MEETINGS.lock() {
            for v in live.values_mut() {
                *v = (MeetingStatus::Ended, 0);
            }
            for m in &meetings {
                if let Ok(code) = MeetingCode::parse(&m.meeting_code) {
                    live.insert(code.digits().to_owned(), (m.status, m.participant_count));
                }
            }
            if self.connected
                && let Some(m) = &self.meeting
            {
                live.insert(
                    m.meeting_code.clone(),
                    (MeetingStatus::Live, self.peers.len().max(1)),
                );
            }
        }
        self.agenda = meetings;
        if let Some(mut hub) = ui
            .widget(cx, ids!(meeting_hub))
            .borrow_mut::<MeetingHubView>()
        {
            hub.set_server_url(cx, base);
            hub.set_meetings(cx, self.agenda.clone());
        }
        cx.redraw_all();
    }

    fn hub(&mut self, cx: &mut Cx, ui: &WidgetRef, state: &AppState) {
        let widget = ui.widget(cx, ids!(meeting_hub));
        if let Some(mut hub) = widget.borrow_mut::<MeetingHubView>() {
            let initial_base =
                call_link::override_base().unwrap_or_else(|| DEFAULT_FALLBACK_CALL_BASE.to_owned());
            hub.set_server_url(cx, &initial_base);
            hub.set_meetings(cx, self.agenda.clone());
            hub.set_busy_action(cx, self.joining_code.as_deref());
            let room = state.selected_room.as_ref().map(|r| {
                (
                    r.room_id().to_string(),
                    r.room_name().display().into_owned(),
                )
            });
            hub.set_matrix_room(
                cx,
                room.as_ref()
                    .map(|(id, title)| (id.as_str(), title.as_str())),
            );
            #[cfg(any(
                target_os = "macos",
                target_os = "windows",
                all(target_os = "linux", not(target_env = "ohos"))
            ))]
            hub.set_clipboard_hint(
                cx,
                &arboard::Clipboard::new()
                    .and_then(|mut b| b.get_text())
                    .unwrap_or_default(),
            );
            if !DESKTOP {
                self.clipboard_request = Some(cx.read_clipboard());
            }
            self.needs_hub = false;
        }
    }

    fn mount_surface(&mut self, cx: &mut Cx, ui: &WidgetRef) -> WidgetRef {
        if let Some(page) = &self.surface {
            return page.clone();
        }
        let desktop = DESKTOP.then(|| host(ui, cx).open(cx)).flatten();
        self.desktop = desktop.is_some();
        let page = desktop.unwrap_or_else(|| {
            let page = cx.with_vm(|vm| {
                let value = script_eval!(vm,{mod.widgets.MeetSurface {}});
                WidgetRef::script_from_value(vm, value)
            });
            let overlay = ui.view(cx, ids!(meeting_overlay));
            if let Some(mut v) = overlay.borrow_mut() {
                v.children.clear();
                v.children.push((id!(meeting_surface), page.clone()));
                cx.widget_tree_mark_dirty(v.widget_uid());
            }
            overlay.set_visible(cx, true);
            page
        });
        self.surface = Some(page.clone());
        page
    }

    fn set_busy(&mut self, cx: &mut Cx, ui: &WidgetRef, action: Option<&str>) {
        if self.joining_code.as_deref() == action {
            return;
        }
        self.joining_code = action.map(str::to_owned);
        JOINING_CODE.set(
            action
                .and_then(|code| MeetingCode::parse(code).ok())
                .map(|code| code.digits().to_owned()),
        );
        if let Some(mut hub) = ui
            .widget(cx, ids!(meeting_hub))
            .borrow_mut::<MeetingHubView>()
        {
            hub.set_busy_action(cx, action);
        }
        cx.redraw_all();
    }

    fn connecting(&self, cx: &mut Cx, detail: Option<&str>) {
        if let Some(mut stage) = self.stage(cx).borrow_mut::<MeetingStageView>() {
            stage.set_connecting_state(cx, detail.is_some(), detail.unwrap_or_default());
        }
    }

    fn begin_join(&mut self, cx: &mut Cx, ui: &WidgetRef, action: &str) {
        self.set_busy(cx, ui, Some(action));
        // Mount once before awaiting HTTP. Open hardware only after admission,
        // or keep the existing preview devices when joining from the lobby.
        let page = self.mount_surface(cx, ui);
        self.direct_stage = true;
        page.widget(cx, ids!(preparation)).set_visible(cx, false);
        page.widget(cx, ids!(stage_container)).set_visible(cx, true);
        self.connecting(
            cx,
            Some(tr("Connecting to low-latency encrypted media channel…")),
        );
    }

    fn finish_join(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        self.set_busy(cx, ui, None);
        self.connecting(cx, None);
    }

    fn restore_after_error(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        self.finish_join(cx, ui);
        if !self.direct_stage {
            return;
        }
        self.direct_stage = false;
        if self.intent.is_some() {
            // Preserve the pre-join name, PIN field and preview on retry.
            self.compact(cx, ui, false);
            return;
        }
        self.surface = None;
        if self.desktop {
            host(ui, cx).close(cx);
            if self.dialog.is_some() {
                let _ = host(ui, cx).open_dialog(cx);
            }
        } else {
            let overlay = ui.view(cx, ids!(meeting_overlay));
            if let Some(mut v) = overlay.borrow_mut() {
                v.children.clear();
                if let Some(dialog) = &self.dialog {
                    v.children.push((id!(dialogs), dialog.clone()));
                }
                cx.widget_tree_mark_dirty(v.widget_uid());
            }
            overlay.set_visible(cx, self.dialog.is_some());
        }
    }

    fn open(
        &mut self,
        cx: &mut Cx,
        ui: &WidgetRef,
        intent: Intent,
        title: String,
        direct_stage: bool,
    ) {
        self.close_dialog(cx, ui);
        #[cfg(target_os = "macos")]
        let intent =
            if !direct_stage && self.media.access(Permission::AudioInput) != AvAccess::Granted {
                Intent {
                    microphone: false,
                    ..intent
                }
            } else {
                intent
            };
        let page = self.mount_surface(cx, ui);
        if let Some(info) = &intent.created {
            self.remember_meeting(info);
        }
        self.entered_passcode = intent.pass.clone();
        self.title = title;
        self.direct_stage = direct_stage;
        page.widget(cx, ids!(preparation))
            .set_visible(cx, !direct_stage);
        page.widget(cx, ids!(stage_container))
            .set_visible(cx, direct_stage);
        page.widget(cx, ids!(pip_container)).set_visible(cx, false);
        if direct_stage {
            if let Some(info) = &intent.created
                && let Some(mut stage) = page
                    .widget(cx, ids!(stage))
                    .borrow_mut::<MeetingStageView>()
            {
                stage.set_meeting(
                    cx,
                    clean_meeting(info.clone(), self.entered_passcode.as_deref()),
                );
                stage.set_media(cx, intent.microphone, intent.video, false);
            }
        } else {
            configure_lobby(cx, &page, &intent, &self.title);
        }
        self.media.open(cx, ui);
        self.media.sync_lobby(cx, &page);
        self.media
            .update(cx, intent.microphone, intent.video, false);
        self.intent = Some(intent);
        self.media_state(cx);
        self.timer = cx.start_interval(1. / 30.);
        cx.redraw_all();
    }

    fn compact(&mut self, cx: &mut Cx, ui: &WidgetRef, pip: bool) {
        if pip {
            self.show_copilot(cx, false);
        }
        let Some(page) = self.surface.as_ref() else {
            return;
        };
        self.pip = pip;
        if self.desktop {
            self.pip_view = host(ui, cx).compact(cx, pip);
        }
        let show_stage = self.connected || self.direct_stage;
        page.widget(cx, ids!(preparation))
            .set_visible(cx, !show_stage);
        page.widget(cx, ids!(stage_container))
            .set_visible(cx, show_stage && (self.desktop || !pip));
        page.widget(cx, ids!(pip_container))
            .set_visible(cx, show_stage && !self.desktop && pip);
        if let Some(mut mini) = self.mini(cx).borrow_mut::<MeetingMiniPipView>() {
            mini.set_overlay(cx, !self.desktop);
            mini.set_muted(cx, !self.media.flags[0]);
            mini.set_screen_sharing(cx, self.media.flags[2]);
            mini.set_screen_share_request(cx, self.share_request.clone());
            if let Some(speaker) = self.speaker() {
                mini.set_speaker(cx, speaker.clone());
            }
        }
        self.media.roster_dirty = true;
        page.redraw(cx);
    }

    fn mini(&self, cx: &Cx) -> WidgetRef {
        self.pip_view
            .clone()
            .or_else(|| {
                self.surface
                    .as_ref()
                    .map(|p| p.widget(cx, ids!(meeting_pip)))
            })
            .unwrap_or_default()
    }

    fn last_quick_participant(&self) -> bool {
        self.connected
            && self.peers.len() <= 1
            && self.meeting.as_ref().is_some_and(|meeting| {
                meeting.scheduled_start_ms.is_none()
                    && meeting.scheduled_end_ms.is_none()
                    && !meeting.meeting_code.starts_with('9')
                    && meeting.status != MeetingStatus::Ended
            })
    }

    fn leave(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if self.surface.is_none() {
            return;
        }
        let end_quick = self.last_quick_participant();
        if self.connected
            && let Some(meeting) = &self.meeting
        {
            let code = &meeting.meeting_code;
            if end_quick || meeting.status == MeetingStatus::Ended {
                update_live(cx, code, MeetingStatus::Ended, 0);
                self.recently_ended.insert(code.clone(), Instant::now());
                self.agenda.retain(|m| &m.meeting_code != code);
                if let Some(mut hub) = ui
                    .widget(cx, ids!(meeting_hub))
                    .borrow_mut::<MeetingHubView>()
                {
                    hub.set_meetings(cx, self.agenda.clone());
                }
            } else {
                update_live(cx, code, meeting.status, self.peers.len().saturating_sub(1));
            }
        }
        if end_quick {
            self.stop_recording_on_leave(cx, ui);
            if self.send(Signal::HostControl {
                command: Control::EndMeetingForAll,
            }) && let Some(rtc) = self.rtc.take()
            {
                // Dropping the controller immediately can cancel its queued write.
                // Give the server a short chance to acknowledge without delaying UI cleanup.
                account_session::spawn(async move {
                    let _ = tokio::time::timeout(Duration::from_millis(450), rtc.closed()).await;
                });
            }
        }
        let base = self.intent.as_ref().map(|i| i.base.clone());
        self.close(cx, ui);
        if let Some(base) = base {
            self.reload_agenda(Some(base.clone()));
            // Last-peer removal can lag behind closing the WebSocket.
            self.agenda_retry = Some((cx.start_timeout(0.5), base));
        }
    }

    pub(crate) fn close(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        self.finish_join(cx, ui);
        if let Some((timer, _)) = self.agenda_retry.take() {
            cx.stop_timer(timer);
        }
        self.job = None;
        self.list = None;
        self.needs_hub = false;
        self.clipboard_request = None;
        self.close_dialog(cx, ui);
        self.show_copilot(cx, false);
        self.copilot_view(cx)
            .widget(cx, ids!(goal))
            .set_text(cx, "");
        self.stop_recording_on_leave(cx, ui);
        self.pip_view = None;
        self.entered_passcode = None;
        self.media.connect_audio = true;
        self.reset_controls();
        if self.surface.take().is_none() {
            return;
        }
        if self.media.active {
            cx.stop_timer(self.timer);
            self.media.close(cx);
        }
        self.rtc = None;
        call_window::left();
        if self.desktop {
            host(ui, cx).close(cx);
        } else {
            let overlay = ui.view(cx, ids!(meeting_overlay));
            if let Some(mut v) = overlay.borrow_mut() {
                v.children.clear();
                cx.widget_tree_mark_dirty(v.widget_uid());
            }
            overlay.set_visible(cx, false);
        }
        self.connected = false;
        self.direct_stage = false;
        self.pip = false;
        self.local.clear();
        self.intent = None;
        self.peers.clear();
        self.waiting.clear();
        self.subscriptions.clear();
        self.pending_subscriptions.clear();
        cx.redraw_all();
    }

    fn send(&self, msg: Signal) -> bool {
        #[cfg(test)]
        if let Some(sink) = &self.signal_sink {
            return sink.send(msg).is_ok();
        }
        let Some(rtc) = &self.rtc else { return false };
        let result = match msg {
            Signal::ClaimHost { host_passcode } => {
                rtc.claim_host(host_passcode).map_err(|e| e.to_string())
            }
            Signal::RequestScreenShare => rtc.request_screen_share(),
            Signal::RespondScreenShareRequest {
                request_id,
                approved,
            } => rtc.respond_screen_share_request(request_id, approved),
            other => rtc.send(other),
        };
        if result.is_err() {
            failed();
            return false;
        }
        true
    }

    fn remember_host_passcode(&mut self, code: &str, pin: &str) {
        if !validate_passcode(pin) {
            return;
        }
        if self.host_passcodes.len() >= 128 && !self.host_passcodes.contains_key(code) {
            self.host_passcodes.clear();
        }
        self.host_passcodes.insert(code.to_owned(), pin.to_owned());
    }

    fn remember_meeting(&mut self, info: &MeetingInfo) {
        remember_passcode(&info.meeting_code, info.passcode.as_deref());
        if let Some(pin) = &info.host_passcode {
            self.remember_host_passcode(&info.meeting_code, pin);
        }
    }

    fn joined_meeting(&mut self, info: MeetingInfo) -> MeetingInfo {
        if let Some(pin) = &info.host_passcode {
            self.remember_host_passcode(&info.meeting_code, pin);
        }
        let clean = clean_meeting(info, self.entered_passcode.as_deref());
        remember_passcode(&clean.meeting_code, clean.passcode.as_deref());
        clean
    }

    fn connected_controls(&mut self, meeting: &MeetingInfo, me: &ParticipantSummary) {
        self.reset_controls();
        self.local_role = me.role;
        self.self_unmute_blocked = me.unmute_blocked;
        self.guest_screen_share_allowed = meeting.guest_screen_share_allowed;
        if me.role == ParticipantRole::Host {
            self.entered_host_passcode = self.host_passcodes.get(&meeting.meeting_code).cloned();
        }
    }

    fn reset_controls(&mut self) {
        self.stats = RenderStats::default();
        self.advisor = None;
        self.copilot = Copilot::default();
        self.entered_host_passcode = None;
        self.elapsed = None;
        self.auto_share = false;
        self.share_request = None;
        self.pending_share_source = None;
        self.room_recording_active = false;
        self.recorder_name = None;
        self.hand_raised = false;
        self.local_role = ParticipantRole::default();
        self.guest_screen_share_allowed = false;
        self.self_unmute_blocked = false;
        self.mute_all_blocks_unmute = false;
        self.role_changes.clear();
        self.sources_refreshed = None;
        self.source_count = 0;
        self.meeting = None;
    }

    fn is_moderator(&self) -> bool {
        matches!(
            self.local_role,
            ParticipantRole::Host | ParticipantRole::CoHost
        )
    }

    fn can_share_screen(&self) -> bool {
        self.local_role != ParticipantRole::Guest || self.guest_screen_share_allowed
    }

    fn sync_stage_controls(&self, cx: &mut Cx, stage: &mut MeetingStageView) {
        stage.set_local_role(cx, self.local_role);
        stage.set_host_passcode(
            cx,
            if self.local_role == ParticipantRole::Host {
                self.entered_host_passcode.as_deref()
            } else {
                None
            },
        );
        stage.set_self_unmute_blocked(cx, self.self_unmute_blocked);
        stage.set_guest_screen_share_allowed(cx, self.guest_screen_share_allowed);
        stage.set_hand_raised(cx, self.hand_raised);
    }

    fn update_roster(&mut self, mut peers: Vec<ParticipantSummary>) {
        self.role_changes
            .retain(|id, _| peers.iter().any(|p| &p.peer_id == id));
        for peer in &mut peers {
            if let Some(role) = self.role_changes.get(&peer.peer_id) {
                peer.role = *role;
            }
            if peer.peer_id == self.local {
                // Level-only snapshots may arrive before the RaiseHand echo.
                peer.hand_raised = self.hand_raised;
                self.local_role = peer.role;
                self.self_unmute_blocked = peer.unmute_blocked;
            }
        }
        self.peers = peers;
    }

    fn refresh_controls(&self, cx: &mut Cx) {
        if let Some(page) = &self.surface
            && let Some(mut stage) = page
                .widget(cx, ids!(stage))
                .borrow_mut::<MeetingStageView>()
        {
            stage.set_participants(cx, self.peers.clone());
            self.sync_stage_controls(cx, &mut stage);
        }
    }

    fn set_hand_raised(&mut self, cx: &mut Cx, raised: bool) {
        if !self.connected || self.hand_raised == raised {
            return;
        }
        if !self.send(Signal::RaiseHand { raised }) {
            // Restore the optimistic button state if the command queue is full.
            self.refresh_controls(cx);
            return;
        }
        self.hand_raised = raised;
        if let Some(me) = self.peers.iter_mut().find(|p| p.peer_id == self.local) {
            me.hand_raised = raised;
        }
        self.refresh_controls(cx);
    }

    fn update_meeting(&mut self, cx: &mut Cx, update: impl Fn(&mut MeetingInfo)) {
        if let Some(created) = self.intent.as_mut().and_then(|i| i.created.as_mut()) {
            update(created);
        }
        if let Some(meeting) = &mut self.meeting {
            update(meeting);
            if let Some(page) = &self.surface
                && let Some(mut stage) = page
                    .widget(cx, ids!(stage))
                    .borrow_mut::<MeetingStageView>()
            {
                stage.set_meeting(cx, meeting.clone());
            }
        }
    }

    fn apply_host_control(&mut self, cx: &mut Cx, command: Control) {
        match command {
            Control::AdmitWaiting { wait_id } | Control::RejectWaiting { wait_id } => {
                self.waiting.retain(|(id, _)| id != &wait_id);
            }
            Control::AdmitAllWaiting => self.waiting.clear(),
            Control::SetLocked { locked } => self.update_meeting(cx, |m| m.locked = locked),
            Control::SetWaitingRoom { enabled } => self.update_meeting(cx, |m| {
                m.guest_join_policy = if enabled {
                    GuestJoinPolicy::WaitingRoom
                } else {
                    GuestJoinPolicy::PasscodeDirect
                };
            }),
            Control::MuteAll { allow_self_unmute } => {
                self.mute_all_blocks_unmute = !allow_self_unmute;
                for peer in &mut self.peers {
                    if !matches!(peer.role, ParticipantRole::Host | ParticipantRole::CoHost) {
                        peer.unmute_blocked = !allow_self_unmute;
                        peer.audio_muted = true;
                        peer.speaking_level = 0.;
                    }
                }
                if !self.is_moderator() {
                    self.self_unmute_blocked = !allow_self_unmute;
                    self.media.action(cx, &MeetUiAction::SetMicrophone(false));
                    self.media_state(cx);
                }
                self.refresh_controls(cx);
            }
            Control::SetPeerUnmuteAllowed {
                peer_id,
                allow_self_unmute,
            } => {
                if let Some(peer) = self.peers.iter_mut().find(|p| p.peer_id == peer_id) {
                    peer.unmute_blocked = !allow_self_unmute;
                    if !allow_self_unmute {
                        peer.audio_muted = true;
                        peer.speaking_level = 0.;
                    }
                }
                if peer_id == self.local {
                    self.self_unmute_blocked = !allow_self_unmute;
                    if allow_self_unmute {
                        self.toast(
                            cx,
                            tr("The host allowed you to unmute your microphone."),
                            PopupKind::Info,
                        );
                    } else {
                        self.media.action(cx, &MeetUiAction::SetMicrophone(false));
                        self.media_state(cx);
                        self.toast(
                            cx,
                            tr("The host has disabled self-unmute."),
                            PopupKind::Warning,
                        );
                    }
                }
                self.refresh_controls(cx);
            }
            Control::MutePeer { peer_id } if peer_id == self.local => {
                self.media.action(cx, &MeetUiAction::SetMicrophone(false));
                self.media_state(cx);
            }
            Control::RequestUnmute { peer_id } => {
                // Permission to unmute is not consent to activate the mic.
                if let Some(peer) = self.peers.iter_mut().find(|p| p.peer_id == peer_id) {
                    peer.unmute_blocked = false;
                }
                if peer_id == self.local {
                    self.self_unmute_blocked = false;
                    self.toast(
                        cx,
                        tr("The host asked you to unmute your microphone."),
                        PopupKind::Info,
                    );
                }
                self.refresh_controls(cx);
            }
            Control::SetGuestScreenShare { allowed } => {
                self.guest_screen_share_allowed = allowed;
                if !self.can_share_screen() {
                    if self.pending_share_source.take().is_some() {
                        self.toast(
                            cx,
                            tr("The host disabled screen sharing for guests."),
                            PopupKind::Warning,
                        );
                    }
                    self.auto_share = false;
                }
                if !self.can_share_screen() && self.media.flags[2] {
                    self.media
                        .action(cx, &MeetUiAction::SetScreenSharing(false));
                    if let Some(me) = self.peers.iter_mut().find(|p| p.peer_id == self.local) {
                        me.screen_sharing = false;
                    }
                    self.media_state(cx);
                    notice(
                        "The host disabled screen sharing for guests.",
                        PopupKind::Warning,
                    );
                }
                self.update_meeting(cx, |m| m.guest_screen_share_allowed = allowed);
                self.refresh_controls(cx);
            }
            Control::SetCoHost { peer_id, is_cohost } => {
                let role = if is_cohost {
                    ParticipantRole::CoHost
                } else {
                    ParticipantRole::Member
                };
                if peer_id == self.local && self.local_role != ParticipantRole::Host {
                    self.local_role = role;
                    self.self_unmute_blocked = !is_cohost && self.mute_all_blocks_unmute;
                }
                if let Some(peer) = self.peers.iter_mut().find(|p| p.peer_id == peer_id) {
                    if peer.role == ParticipantRole::Host {
                        return;
                    }
                    peer.role = role;
                    peer.unmute_blocked = !is_cohost && self.mute_all_blocks_unmute;
                }
                self.role_changes.insert(peer_id, role);
                self.refresh_controls(cx);
            }
            // PeerLeft and MeetingEnded arrive via the RTC event queue.
            Control::MutePeer { .. } | Control::KickPeer { .. } | Control::EndMeetingForAll => {}
        }
    }

    fn refresh_share_sources(&mut self, cx: &mut Cx, stage_ref: &WidgetRef) {
        if !self.connected
            || !DESKTOP
            || self
                .sources_refreshed
                .is_some_and(|t| t.elapsed() < Duration::from_secs(3))
        {
            return;
        }
        if let Some(mut stage) = stage_ref.borrow_mut::<MeetingStageView>() {
            self.sources_refreshed = Some(Instant::now());
            let sources = screen_share_sources();
            self.source_count = sources.len();
            stage.set_screen_share_sources(
                cx,
                sources
                    .into_iter()
                    .map(|s| hagency_meet_ui::ScreenShareSource {
                        id: s.id,
                        title: s.title,
                        is_display: matches!(s.kind, TargetKind::Display(_)),
                    })
                    .collect(),
            );
        }
    }

    fn media_state(&mut self, cx: &mut Cx) {
        let [mic, camera, share] = if let Some(state) = self.media.mobile_state {
            // A native stop acknowledgement may trail a host revocation.
            [
                !state.mic_muted && self.media.flags[0],
                state.camera_on,
                state.screen_on && self.media.flags[2],
            ]
        } else {
            self.media.flags
        };
        if self.connected {
            if let Some(me) = self.peers.iter_mut().find(|p| p.peer_id == self.local) {
                me.audio_muted = !mic;
                me.video_muted = !camera;
                me.screen_sharing = share;
                if !mic {
                    me.speaking_level = 0.;
                }
            }
            self.send(Signal::UpdateMediaState {
                audio_muted: !mic,
                video_muted: !camera,
                screen_sharing: share,
            });
        }
        if self.connected {
            self.sync_screen_context(cx);
        }
        if let Some(message) = self.media.device_warning.take() {
            self.toast(cx, message, PopupKind::Warning);
        }
        if let Some(page) = &self.surface {
            if DESKTOP
                && let Some(mut lobby) = page
                    .widget(cx, ids!(lobby))
                    .borrow_mut::<PreJoinLobbyView>()
            {
                lobby.set_devices_enabled(cx, mic, camera);
            }
            if let Some(mut stage) = page
                .widget(cx, ids!(stage))
                .borrow_mut::<MeetingStageView>()
            {
                stage.set_participants(cx, self.peers.clone());
                stage.set_media(cx, mic, camera, share);
                stage.set_audio_route(cx, self.media.route);
            }
            if let Some(mut mini) = self.mini(cx).borrow_mut::<MeetingMiniPipView>() {
                mini.set_muted(cx, !mic);
                mini.set_screen_sharing(cx, share);
            }
        }
    }

    fn stage(&self, cx: &Cx) -> WidgetRef {
        self.surface
            .as_ref()
            .map(|p| p.widget(cx, ids!(stage)))
            .unwrap_or_default()
    }

    fn refresh_recording(&self, cx: &mut Cx) {
        if let Some(mut stage) = self.stage(cx).borrow_mut::<MeetingStageView>() {
            stage.set_recording_state(
                cx,
                self.local_recording,
                self.room_recording_active,
                self.recorder_name.as_deref(),
            );
        }
    }

    fn toggle_recording(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if self.recording.as_ref().is_some_and(|r| r.stopping) {
            return;
        }
        let window = if self.desktop {
            host(ui, cx).window_widget()
        } else {
            Some(ui.widget(cx, ids!(main_window)))
        };
        let Some(window) = window else { return };
        // ScreenCap emits a widget action synchronously on start. Capture its
        // UID so unrelated main-window recordings never enter this meeting.
        let emitted = cx.capture_actions(|cx| {
            if let Some(mut win) = window.borrow_mut::<Window>() {
                win.toggle_recording(cx);
            }
        });
        if let Some(r) = self.recording.as_mut() {
            r.stopping = true;
        }
        for a in emitted {
            if let Some(w) = a.as_widget_action()
                && let Some(ScreenCapAction::Started(_)) =
                    w.action.downcast_ref::<ScreenCapAction>()
            {
                self.recording = Some(Recording {
                    uid: w.widget_uid,
                    code: self
                        .intent
                        .as_ref()
                        .map(|i| i.code.clone())
                        .unwrap_or_default(),
                    leaving: false,
                    stopping: false,
                });
                self.local_recording = true;
                if let Some(rtc) = &self.rtc {
                    let _ = rtc.set_recording_state(true);
                }
                self.refresh_recording(cx);
                self.toast(cx, tr("Meeting recording started."), PopupKind::Info);
            } else {
                cx.extend_actions(vec![a]);
            }
        }
    }

    fn stop_recording_on_leave(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if !self.local_recording {
            return;
        }
        self.toggle_recording(cx, ui);
        if let Some(r) = &mut self.recording {
            r.leaving = true;
        }
        if let Some(rtc) = &self.rtc {
            let _ = rtc.set_recording_state(false);
        }
        self.local_recording = false;
        if self.desktop {
            host(ui, cx).park_recording(cx);
        }
    }

    fn recording_done(
        &mut self,
        cx: &mut Cx,
        ui: &WidgetRef,
        uid: WidgetUid,
        event: &ScreenCapAction,
    ) {
        if !self.recording.as_ref().is_some_and(|r| r.uid == uid)
            || !matches!(
                event,
                ScreenCapAction::Finished(_) | ScreenCapAction::Failed(_)
            )
        {
            return;
        }
        let Some(r) = self.recording.take() else {
            return;
        };
        if r.leaving {
            host(ui, cx).finish_recording(cx);
        } else {
            self.local_recording = false;
            if let Some(rtc) = &self.rtc {
                let _ = rtc.set_recording_state(false);
            }
            self.refresh_recording(cx);
        }
        if let ScreenCapAction::Finished(tmp) = event {
            let tmp = tmp.clone();
            let dir = crate::app_data_dir().join("recordings");
            std::thread::spawn(move || {
                let (text, kind) = match save_recording(tmp.as_path(), &dir, &r.code) {
                    Ok(path) => (
                        format!("{} {}", tr("Meeting recording saved to"), path.display()),
                        PopupKind::Success,
                    ),
                    Err(_) => (
                        format!(
                            "{} {}",
                            tr("Could not move the recording. Original file:"),
                            tmp.display()
                        ),
                        PopupKind::Error,
                    ),
                };
                Cx::post_action(MeetingNotice(text, kind));
            });
        } else {
            self.toast(cx, tr("Meeting recording failed."), PopupKind::Error);
        }
    }

    fn sync_share_request(&mut self, cx: &mut Cx, request: Option<(String, String)>) {
        self.share_request = request.clone();
        if let Some(mut stage) = self.stage(cx).borrow_mut::<MeetingStageView>() {
            stage.set_screen_share_request(cx, request.clone());
        }
        if let Some(mut pip) = self.mini(cx).borrow_mut::<MeetingMiniPipView>() {
            pip.set_screen_share_request(cx, request);
        }
    }

    fn stop_share(&mut self, cx: &mut Cx) {
        self.pending_share_source = None;
        self.media
            .action(cx, &MeetUiAction::SetScreenSharing(false));
        self.media_state(cx);
        self.sync_share_request(cx, None);
    }

    fn start_requested_share(&mut self, cx: &mut Cx) {
        if !self.peers.is_empty() && std::mem::take(&mut self.auto_share) {
            self.request_share(cx, None);
            if !self.media.flags[2] {
                self.media_state(cx);
            }
        }
    }
    fn begin_share(&mut self, cx: &mut Cx, source: Option<String>) {
        // A controller's lease is scoped to one particular capture.
        if self.media.flags[2] && source.is_some() {
            self.stop_copilot(cx);
            self.clear_shared_frame(cx);
        }
        self.media.start_screen_share(cx, source.as_deref());
        self.media_state(cx);
    }

    fn request_share(&mut self, cx: &mut Cx, source: Option<String>) {
        if !self.connected || !self.can_share_screen() {
            return;
        }
        if self
            .peers
            .iter()
            .any(|p| p.peer_id != self.local && p.screen_sharing)
        {
            if self.pending_share_source.is_none() {
                if !self.send(Signal::RequestScreenShare) {
                    return;
                }
                self.pending_share_source = Some(source);
            }
            // The stage optimistically toggles its share button. No screen is
            // being captured while permission is pending.
            if let Some(mut stage) = self.stage(cx).borrow_mut::<MeetingStageView>() {
                stage.set_media(cx, self.media.flags[0], self.media.flags[1], false);
            }
            self.toast(
                cx,
                tr("Sent screen-share takeover request, waiting for approval…"),
                PopupKind::Info,
            );
        } else {
            self.begin_share(cx, source);
        }
    }

    fn share_result(&mut self, cx: &mut Cx, approved: bool, reason: Option<&str>) {
        let Some(source) = self.pending_share_source.take() else {
            return;
        };
        if !self.can_share_screen() || reason == Some("guest_screen_share_disabled") {
            self.toast(
                cx,
                tr("The host disabled screen sharing for guests."),
                PopupKind::Warning,
            );
        } else if approved && source.is_none() && DESKTOP && self.source_count > 1 {
            // Use the stage's own picker action. The public UI API exposes the
            // source list but not the private drawer state.
            if self.pip {
                cx.action(MeetUiAction::RestoreFromPiP);
            }
            let uid = self.stage(cx).button(cx, ids!(share)).widget_uid();
            cx.widget_action(uid, ButtonAction::Clicked(KeyModifiers::default()));
            self.toast(
                cx,
                tr("Screen share approved. Select a screen or window to share."),
                PopupKind::Info,
            );
        } else if approved {
            self.begin_share(cx, source);
        } else {
            self.toast(
                cx,
                tr("Your screen share request was declined."),
                PopupKind::Warning,
            );
        }
    }

    fn clock(&mut self, cx: &mut Cx) {
        if let Some(m) = &self.meeting {
            let secs = hagency_meet_proto::compute_meeting_elapsed_secs(
                m.live_started_at_ms,
                m.server_now_ms,
                self.received_ms,
                now_unix_ms(),
            );
            if self.elapsed != Some(secs)
                && let Some(mut stage) = self.stage(cx).borrow_mut::<MeetingStageView>()
            {
                stage.set_elapsed(cx, secs);
                self.elapsed = Some(secs);
            }
        }
    }

    pub(crate) fn actions(
        &mut self,
        cx: &mut Cx,
        ui: &WidgetRef,
        state: &AppState,
        actions: &Actions,
    ) {
        if !self.connected
            && !self.direct_stage
            && let Some(page) = &self.surface
            && let Some(name) = page.text_input(cx, ids!(display_name)).changed(actions)
            && let Some(mut lobby) = page
                .widget(cx, ids!(lobby))
                .borrow_mut::<PreJoinLobbyView>()
        {
            lobby.set_display_name(cx, name.trim());
        }
        if self.connected {
            self.copilot_buttons(cx, actions);
        }
        let active_room = || state.selected_room.as_ref().map(|r| r.room_id().clone());
        for action in actions {
            if self.connected
                && let Some(command) = action.downcast_ref::<CopilotAction>()
            {
                self.copilot_action(cx, command.clone());
                continue;
            }
            if let Some(notification) = action.downcast_ref::<MeetingNotice>() {
                self.toast(cx, &notification.0, notification.1);
                continue;
            }
            if let Some(w) = action.as_widget_action()
                && let Some(cap) = w.action.downcast_ref::<ScreenCapAction>()
            {
                self.recording_done(cx, ui, w.widget_uid, cap);
                continue;
            }
            if let Some(NavigationBarAction::TabSelected(SelectedTab::Meetings)) =
                action.downcast_ref()
            {
                self.refresh(cx, ui, state);
            }
            if let Some(req) = action.downcast_ref::<crate::matrix_links::MeetDeepLinkRequested>() {
                let _ = crate::matrix_links::take_pending_meet_deep_link();
                let intent = Intent {
                    code: req.meeting_code.clone(),
                    pass: req.passcode.clone(),
                    token: req.pwd_token.clone(),
                    microphone: true,
                    ..Default::default()
                };
                if self.surface.is_some() {
                    self.compact(cx, ui, false);
                } else if self.job.is_none() {
                    self.job = Some(Job::spawn(preview(intent)));
                }
            }
            if let Some(action) = action.downcast_ref::<CallWindowAction>() {
                match action {
                    CallWindowAction::HangUp => self.leave(cx, ui),
                    CallWindowAction::Focus => self.compact(cx, ui, false),
                    CallWindowAction::Join {
                        room_id,
                        room_name,
                        call_url,
                        with_video,
                    } => {
                        if self.surface.is_some() {
                            self.compact(cx, ui, false);
                        } else if self.job.is_none() {
                            self.job = Some(Job::spawn(room_call(
                                room_id.clone(),
                                room_name.clone(),
                                call_url.clone(),
                                *with_video,
                            )));
                        }
                    }
                }
            }
            let Some(action) = action.downcast_ref::<MeetUiAction>() else {
                continue;
            };
            use MeetUiAction::*;
            if matches!(
                action,
                StartQuickMeeting { .. }
                    | OpenJoinDialog { .. }
                    | ScheduleMeetingRequested
                    | EnterActiveMeeting(_)
                    | JoinFromTimelineCard { .. }
                    | OpenPreJoin { .. }
            ) && !self.prepare_entry(cx, ui)
            {
                continue;
            }
            match action.clone() {
                OpenJoinDialog {
                    share_screen_immediately,
                }
                | OpenPreJoin {
                    meeting_code: Option::None,
                    share_screen_immediately,
                    ..
                } => self.open_dialog(cx, ui, state, false, share_screen_immediately),
                ScheduleMeetingRequested => self.open_dialog(cx, ui, state, true, false),
                CloseModalDialog => {
                    if self.dialog.is_some() {
                        if self.joining_code.is_some() {
                            self.close(cx, ui);
                            continue;
                        }
                        self.job = Option::None;
                        self.close_dialog(cx, ui);
                        self.media.connect_audio = true;
                        self.entered_passcode = Option::None;
                    }
                }
                JoinFromTimelineCard {
                    meeting_code,
                    passcode,
                    pwd_token,
                } => {
                    self.begin_join(cx, ui, &meeting_code);
                    remember_passcode(&meeting_code, passcode.as_deref());
                    let pass = passcode
                        .filter(|pin| validate_passcode(pin))
                        .or_else(|| known_passcode(&meeting_code));
                    self.entered_passcode = pass.clone();
                    self.media.connect_audio = true;
                    let service = self.service();
                    let name = display_name();
                    self.job = Some(Job::spawn(async move {
                        let intent = Intent {
                            code: meeting_code,
                            base: service.await,
                            pass,
                            token: pwd_token,
                            microphone: true,
                            ..Default::default()
                        };
                        if intent.pass.is_none() && intent.token.is_none() {
                            return preview(intent).await;
                        }
                        match join(intent.clone(), name).await {
                            Ok(outcome) => Ok(Reply::Joined(outcome, Some(intent))),
                            Err(e) if ApiFailure::classify(&e) == ApiFailure::Passcode => {
                                preview(Intent {
                                    pass: Option::None,
                                    token: Option::None,
                                    ..intent
                                })
                                .await
                            }
                            Err(e) => Err(e),
                        }
                    }));
                }
                JoinDirect {
                    meeting_code,
                    display_name,
                    passcode,
                    connect_audio,
                    microphone,
                    camera,
                    share_screen_immediately,
                } if self.job.is_none() && !self.connected => {
                    self.begin_join(cx, ui, &meeting_code);
                    self.media.connect_audio = connect_audio;
                    self.entered_passcode = passcode.clone();
                    let service = self.service();
                    self.job = Some(Job::spawn(async move {
                        let base = service.await;
                        let intent = Intent {
                            code: meeting_code,
                            base,
                            pass: passcode,
                            screen: share_screen_immediately,
                            video: camera,
                            microphone: microphone && connect_audio,
                            ..Default::default()
                        };
                        let result = join(intent.clone(), display_name).await?;
                        Ok(Reply::Joined(result, Some(intent)))
                    }));
                }
                ToggleRecording if self.connected => self.toggle_recording(cx, ui),
                RespondScreenShareTakeover {
                    request_id,
                    approved,
                } if self
                    .share_request
                    .as_ref()
                    .is_some_and(|r| r.0 == request_id) =>
                {
                    if self.send(Signal::RespondScreenShareRequest {
                        request_id,
                        approved,
                    }) {
                        if approved {
                            self.stop_share(cx);
                        } else {
                            self.sync_share_request(cx, Option::None);
                        }
                    }
                }
                StartQuickMeeting {
                    use_pmi,
                    with_video,
                } => {
                    self.begin_join(cx, ui, "quick");
                    let request = Create::quick(&display_name(), use_pmi, with_video);
                    let service = self.service();
                    self.job = Some(Job::spawn(async move {
                        let base = service.await;
                        request.create_at(get_client().as_ref(), base).await
                    }));
                }
                Schedule {
                    title,
                    start_ms,
                    duration_minutes,
                    passcode,
                    host_passcode,
                    policy,
                    share_to_matrix,
                    matrix_room_id,
                } if self.job.is_none() => {
                    let room = if share_to_matrix {
                        matrix_room_id
                            .and_then(|id| OwnedRoomId::try_from(id).ok())
                            .or_else(active_room)
                    } else {
                        Option::None
                    };
                    let request = Create {
                        title,
                        policy,
                        pmi: false,
                        pass: (!passcode.is_empty()).then_some(passcode),
                        host_passcode,
                        when: Some((start_ms, duration_minutes)),
                        room,
                        share: share_to_matrix,
                        direct_join: false,
                        video: false,
                    };
                    self.job = Some(Job::spawn(request.run()));
                }
                EnterActiveMeeting(info) => {
                    self.set_busy(cx, ui, Some(&info.meeting_code));
                    let mut intent = Intent::from_info(info);
                    intent.microphone = true;
                    self.job = Some(Job::spawn(preview(intent)));
                }
                OpenPreJoin {
                    meeting_code: Some(code),
                    passcode,
                    pwd_token,
                    with_video,
                    share_screen_immediately,
                } => {
                    self.set_busy(cx, ui, Some(&code));
                    self.job = Some(Job::spawn(preview(Intent {
                        code,
                        pass: passcode,
                        token: pwd_token,
                        microphone: true,
                        video: with_video,
                        screen: share_screen_immediately,
                        ..Default::default()
                    })));
                }
                Join { microphone, camera } if self.job.is_none() && self.rtc.is_none() => {
                    let (Some(mut intent), Some(page)) =
                        (self.intent.clone(), self.surface.as_ref())
                    else {
                        continue;
                    };
                    // Older lobby widgets supply neither editable field. Keep
                    // the account name and any credentials from the invitation.
                    let input = page.widget(cx, ids!(display_name));
                    let name = if input.is_empty() {
                        display_name()
                    } else {
                        input.text().trim().to_owned()
                    };
                    if name.trim().is_empty() {
                        failed();
                        continue;
                    }
                    let field = page.widget(cx, ids!(passcode));
                    if !field.is_empty() && field.visible() {
                        let pass = field.text();
                        intent.pass = (!pass.trim().is_empty()).then(|| pass.trim().to_owned());
                    }
                    self.entered_passcode = intent.pass.clone();
                    self.media.update(cx, microphone, camera, false);
                    self.begin_join(cx, ui, &intent.code);
                    self.media_state(cx);
                    self.job = Some(Job::spawn(async move {
                        join(intent, name)
                            .await
                            .map(|result| Reply::Joined(result, Option::None))
                    }));
                }
                CancelPreJoin => self.close(cx, ui),
                MinimizeToPiP => self.compact(cx, ui, true),
                RestoreFromPiP => self.compact(cx, ui, false),
                ShareInviteToMatrixRoom { meeting } => {
                    let pass = self
                        .meeting
                        .as_ref()
                        .filter(|m| m.meeting_id == meeting.meeting_id)
                        .and(self.entered_passcode.as_deref());
                    let clean = clean_meeting(meeting, pass);
                    let source = &clean;
                    share(
                        self,
                        cx,
                        source,
                        self.intent
                            .as_ref()
                            .and_then(|i| i.room.as_ref().map(|(id, _)| id.clone()))
                            .or_else(active_room)
                            .or_else(|| {
                                source
                                    .matrix_room_id
                                    .as_deref()
                                    .and_then(|id| OwnedRoomId::try_from(id).ok())
                            }),
                    );
                }
                // Keep the authenticated socket alive until MeetingEnded is
                // delivered. Dropping the controller here can cancel the send.
                LeaveOrEndMeeting { end_for_all: true }
                    if self.connected && !self.last_quick_participant() =>
                {
                    self.send(Signal::HostControl {
                        command: Control::EndMeetingForAll,
                    });
                }
                LeaveOrEndMeeting { .. } => self.leave(cx, ui),
                ClaimHost { host_passcode } if self.connected => {
                    self.send(Signal::ClaimHost { host_passcode });
                }
                HostControl(command) => {
                    self.send(Signal::HostControl { command });
                }
                SetAdvisorListening(_)
                | AskMeetingAdvisor { .. }
                | RequestAdvisorCatchUp
                | ApproveAdvisorTask { .. }
                | DismissAdvisorTask { .. }
                    if self.connected =>
                {
                    self.advisor_action(cx, action, active_room())
                }
                SendChat(text) => {
                    self.send(Signal::ChatMessage { text });
                }
                SetHandRaised(raised) => self.set_hand_raised(cx, raised),
                SetScreenSharing(true) | StartScreenShareWithSource { .. }
                    if !self.connected || !self.can_share_screen() =>
                {
                    if self.connected {
                        notice(
                            "The host disabled screen sharing for guests.",
                            PopupKind::Warning,
                        );
                        self.media_state(cx);
                    }
                }
                SetMicrophone(true) if self.connected && self.self_unmute_blocked => {
                    notice("The host has disabled self-unmute.", PopupKind::Warning);
                    self.media_state(cx);
                }
                StartScreenShareWithSource { source_id } if self.connected && DESKTOP => {
                    self.request_share(cx, Some(source_id))
                }
                SetScreenSharing(true) => self.request_share(cx, Option::None),
                SetScreenSharing(false) => self.stop_share(cx),
                SetMicrophone(_)
                | SetCamera(_)
                | FlipCamera
                | SetAudioRoute(_)
                | SelectDevice(_)
                | PickDevice { .. }
                    if self.surface.is_some() =>
                {
                    self.media.action(cx, action);
                    if matches!(action, PickDevice { .. } | SelectDevice(_))
                        && let Some(page) = &self.surface
                    {
                        self.media.sync_lobby(cx, page);
                    }
                    self.media_state(cx);
                }
                _ => {}
            }
        }
    }

    pub(crate) fn event(&mut self, cx: &mut Cx, ui: &WidgetRef, state: &AppState, event: &Event) {
        if self.connected
            && let Event::KeyDown(k) = event
            && k.key_code == KeyCode::Escape
            && !k.is_repeat
            && self.copilot.escape.press(Instant::now())
        {
            self.copilot_action(cx, CopilotAction::EmergencyStop);
        }
        if matches!(event, Event::Shutdown) {
            self.close(cx, ui);
            return;
        }
        let account = (account_session::epoch(), state.logged_in);
        if self.agenda_account != Some(account) && !account_session::is_closing() {
            if self.agenda_account.is_some() && self.joining_code.is_some() {
                self.close(cx, ui);
            }
            if self.agenda_account.is_some() {
                self.host_passcodes.clear();
                if let Ok(mut pins) = KNOWN_PASSCODES.lock() {
                    *pins = parse_known_pins(
                        &std::env::var("HAGENCY_MEET_KNOWN_PINS").unwrap_or_default(),
                    );
                }
            }
            self.agenda_account = Some(account);
            self.agenda.clear();
            self.recently_ended.clear();
            if let Ok(mut live) = LIVE_MEETINGS.lock() {
                live.clear();
            }
            self.reload_agenda(None);
        }
        if let Some((timer, _)) = &self.agenda_retry
            && timer.is_event(event).is_some()
            && let Some((_, base)) = self.agenda_retry.take()
        {
            self.reload_agenda(Some(base));
        }
        #[cfg(target_os = "macos")]
        if let Event::PermissionResult(result) = event
            && self
                .media
                .permission_result(cx, result, self.self_unmute_blocked)
        {
            self.media_state(cx);
        }
        let previous_flags = self.media.flags;
        self.media.event(cx, event);
        if previous_flags != self.media.flags {
            self.media_state(cx);
        }
        if matches!(event, Event::AudioDevices(_) | Event::VideoInputs(_))
            && let Some(page) = &self.surface
        {
            self.media.sync_lobby(cx, page);
        }
        if let Event::Clipboard(response) = event
            && self.clipboard_request == Some(response.request)
        {
            self.clipboard_request = None;
            if let Some(dialog) = &self.dialog
                && let Some(mut join) = dialog
                    .widget(cx, ids!(join_dialog))
                    .borrow_mut::<JoinMeetingDialogView>()
            {
                join.set_clipboard_hint(cx, response.content.text.as_deref().unwrap_or_default());
            }
            if state.selected_tab == SelectedTab::Meetings
                && let Some(mut hub) = ui
                    .widget(cx, ids!(meeting_hub))
                    .borrow_mut::<MeetingHubView>()
            {
                hub.set_clipboard_hint(cx, response.content.text.as_deref().unwrap_or_default());
            }
        }
        if self.needs_hub
            && matches!(
                event,
                Event::NextFrame(_) | Event::Signal | Event::Actions(_)
            )
        {
            self.hub(cx, ui, state);
        }
        if state.selected_tab == SelectedTab::Meetings
            && matches!(event, Event::WindowGotFocus(_) | Event::Foreground)
        {
            self.refresh(cx, ui, state);
        }
        if matches!(
            event,
            Event::Signal | Event::Startup | Event::Foreground | Event::AppOpen(_)
        ) {
            if let Some(intent) = EXTERNAL
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
                .or_else(|| {
                    crate::matrix_links::take_pending_meet_deep_link().map(|req| Intent {
                        code: req.meeting_code,
                        pass: req.passcode,
                        token: req.pwd_token,
                        microphone: true,
                        ..Default::default()
                    })
                })
            {
                if self.surface.is_some() {
                    self.compact(cx, ui, false);
                } else if self.job.is_none() {
                    self.job = Some(Job::spawn(preview(intent)));
                }
            }
            // A background agenda failure must not reject a PIN, close a
            // dialog, or present a join error over an active meeting.
            for result in [
                Job::take(&mut self.job),
                Job::take(&mut self.list).filter(Result::is_ok),
            ]
            .into_iter()
            .flatten()
            {
                match result {
                    Ok(Reply::Lobby(intent, title)) => {
                        self.finish_join(cx, ui);
                        self.open(cx, ui, intent, title, false);
                    }
                    Ok(Reply::Scheduled(info, send, room)) => {
                        self.remember_meeting(&info);
                        self.close_dialog(cx, ui);
                        if send {
                            share(self, cx, &info, room);
                        } else {
                            notice("Meeting created", PopupKind::Success);
                        }
                        self.refresh(cx, ui, state);
                    }
                    Ok(Reply::List(base, meetings)) => self.apply_agenda(cx, ui, &base, meetings),
                    Ok(Reply::Joined(join, quick)) => {
                        self.close_dialog(cx, ui);
                        if let Some(mut intent) = quick {
                            if let Some(info) = intent.created.as_ref() {
                                self.remember_meeting(info);
                            }
                            if let JoinMeetingOutcome::Joined { meeting, .. } = &join {
                                intent.created =
                                    Some(clean_meeting(meeting.clone(), intent.pass.as_deref()));
                            }
                            self.reload_agenda(Some(intent.base.clone()));
                            let title = intent
                                .created
                                .as_ref()
                                .map(|info| info.title.clone())
                                .unwrap_or_default();
                            self.open(cx, ui, intent, title, true);
                        }
                        let detail = if matches!(join, JoinMeetingOutcome::Waiting { .. }) {
                            tr("Waiting for the host to admit you")
                        } else {
                            tr("Connecting to low-latency encrypted media channel…")
                        };
                        self.connecting(cx, Some(detail));
                        if let JoinMeetingOutcome::Joined { meeting, .. } = &join {
                            self.received_ms = now_unix_ms();
                            self.meeting = Some(self.joined_meeting(meeting.clone()));
                            self.clock(cx);
                        }
                        self.secure_signaling = match &join {
                            JoinMeetingOutcome::Waiting { ws_url, .. }
                            | JoinMeetingOutcome::Joined { ws_url, .. } => {
                                ws_url.starts_with("wss://")
                            }
                        };
                        match RtcSessionController::start(join, self.media.bridge.clone(), None) {
                            Ok(rtc) => self.rtc = Some(rtc),
                            Err(_) => {
                                failed();
                                self.leave(cx, ui);
                            }
                        }
                    }
                    Err(error) => {
                        self.restore_after_error(cx, ui);
                        let failure = ApiFailure::classify(&error);
                        if self.dialog.is_some() {
                            let text = match failure {
                                ApiFailure::Passcode => tr("Incorrect meeting passcode."),
                                ApiFailure::Unauthorized => tr(
                                    "Your account authorization expired. Sign in again to continue.",
                                ),
                                _ => tr(
                                    "Meeting unavailable. Check the meeting number and connection.",
                                ),
                            };
                            self.toast(cx, text, PopupKind::Error);
                            continue;
                        }
                        if let Some(page) = &self.surface
                            && self.rtc.is_none()
                        {
                            page.label(cx, ids!(heading)).set_text(cx, &self.title);
                            if failure == ApiFailure::Passcode {
                                // A rejected signed link must also allow a PIN retry.
                                if let Some(intent) = &mut self.intent {
                                    intent.token = None;
                                }
                                set_passcode_visible(cx, page, true);
                                page.text_input(cx, ids!(passcode)).set_text(cx, "");
                                page.label(cx, ids!(heading))
                                    .set_text(cx, tr("Incorrect meeting passcode."));
                            }
                        }
                        match failure {
                            ApiFailure::Passcode => {
                                notice("Incorrect meeting passcode.", PopupKind::Error)
                            }
                            ApiFailure::Unauthorized => notice(
                                "Your account authorization expired. Sign in again to continue.",
                                PopupKind::Error,
                            ),
                            ApiFailure::Other => failed(),
                        }
                    }
                }
            }
        }
        if self.surface.is_some() {
            if self.timer.is_event(event).is_some() {
                self.pump(cx, ui);
                self.drain_frames(cx);
            } else if matches!(event, Event::Signal) {
                self.drain_frames(cx);
            }
        }
    }

    fn apply_role(&mut self, cx: &mut Cx, peer_id: String, role: ParticipantRole) {
        let moderator = matches!(role, ParticipantRole::Host | ParticipantRole::CoHost);
        if let Some(peer) = self.peers.iter_mut().find(|p| p.peer_id == peer_id) {
            peer.role = role;
            if moderator {
                peer.unmute_blocked = false;
            }
        }
        if peer_id == self.local {
            self.local_role = role;
            if role != ParticipantRole::Host {
                self.entered_host_passcode = None;
            }
            if moderator {
                self.self_unmute_blocked = false;
            }
        }
        self.role_changes.insert(peer_id, role);
        self.refresh_controls(cx);
    }

    fn apply_server_signal(&mut self, cx: &mut Cx, signal: ServerSignalMsg) {
        let waiting_changed = matches!(
            &signal,
            ServerSignalMsg::WaitingGuestArrived { .. }
                | ServerSignalMsg::HostControlApplied {
                    command: Control::AdmitWaiting { .. }
                        | Control::RejectWaiting { .. }
                        | Control::AdmitAllWaiting,
                    ..
                }
        );
        match signal {
            ServerSignalMsg::ChatBroadcast {
                sender_peer_id,
                sender_name,
                text,
                ..
            } => self.chat_received(cx, Some(&sender_peer_id), sender_name, text),
            ServerSignalMsg::WaitingGuestArrived {
                wait_id,
                display_name,
                ..
            } => {
                self.waiting.retain(|(id, _)| id != &wait_id);
                self.waiting.push((wait_id, display_name));
            }
            ServerSignalMsg::HostControlApplied { command, .. } => {
                self.apply_host_control(cx, command);
            }
            ServerSignalMsg::ScreenShareRequested {
                request_id,
                requester_name,
                ..
            } => self.sync_share_request(cx, Some((request_id, requester_name))),
            ServerSignalMsg::ScreenShareRequestResult {
                approved, reason, ..
            } => self.share_result(cx, approved, reason.as_deref()),
            ServerSignalMsg::PeerMediaUpdated {
                peer_id,
                audio_muted,
                unmute_blocked,
                screen_sharing,
                ..
            } if peer_id == self.local => {
                self.self_unmute_blocked = unmute_blocked;
                if let Some(me) = self.peers.iter_mut().find(|p| p.peer_id == peer_id) {
                    me.unmute_blocked = unmute_blocked;
                }
                let mute = (audio_muted || unmute_blocked) && self.media.flags[0];
                if mute {
                    self.media.action(cx, &MeetUiAction::SetMicrophone(false));
                }
                if !screen_sharing && self.media.flags[2] {
                    self.stop_share(cx);
                    self.toast(cx, tr("Your screen share was stopped."), PopupKind::Warning);
                } else if mute {
                    self.media_state(cx);
                }
                self.refresh_controls(cx);
            }
            ServerSignalMsg::PeerRoleUpdated { peer_id, role } => {
                self.apply_role(cx, peer_id, role)
            }
            ServerSignalMsg::HostClaimResult {
                approved,
                host_passcode,
                reason,
            } => {
                if approved {
                    if let Some(pin) = host_passcode {
                        if let Some(code) = self.meeting.as_ref().map(|m| m.meeting_code.clone()) {
                            self.remember_host_passcode(&code, &pin);
                        }
                        self.entered_host_passcode = Some(pin);
                    }
                    self.apply_role(cx, self.local.clone(), ParticipantRole::Host);
                    self.toast(cx, tr("You are now the meeting host."), PopupKind::Success);
                } else {
                    self.toast(
                        cx,
                        if reason.as_deref() == Some("too_many_attempts") {
                            tr("Too many host passcode attempts. Try again later.")
                        } else {
                            tr("Incorrect host passcode.")
                        },
                        PopupKind::Warning,
                    );
                }
            }
            ServerSignalMsg::RecordingStateChanged {
                recording_active,
                by_peer_id,
                by_name,
            } => {
                self.room_recording_active = recording_active;
                if let Some(m) = &mut self.meeting {
                    m.recording_active = recording_active;
                    m.recording_by_name = by_name.clone();
                }
                self.recorder_name = by_name;
                self.refresh_recording(cx);
                if by_peer_id.as_deref() != Some(self.local.as_str()) {
                    self.toast(
                        cx,
                        if recording_active {
                            tr("Another participant started recording.")
                        } else {
                            tr("Another participant stopped recording.")
                        },
                        PopupKind::Info,
                    );
                }
            }
            ServerSignalMsg::Error { .. } => failed(),
            _ => return,
        }
        if waiting_changed && let Some(mut stage) = self.stage(cx).borrow_mut::<MeetingStageView>()
        {
            stage.set_waiting(cx, self.waiting.clone());
        }
    }

    fn drain_frames(&mut self, cx: &mut Cx) {
        let Some(page) = self.surface.as_ref() else {
            return;
        };
        if !self.connected {
            if !self.direct_stage
                && let Some(mut lobby) = page
                    .widget(cx, ids!(lobby))
                    .borrow_mut::<PreJoinLobbyView>()
            {
                while let Some(frame) = self.media.bridge.pop_frame() {
                    if self.media.flags[1] && !frame.is_screen_share && frame.peer_id.is_empty() {
                        let _ = lobby.set_frame(cx, &frame);
                    }
                }
            }
            return;
        }
        let stage_ref = self.stage(cx);
        let mini_ref = self.mini(cx);
        // Snapshot the coalesced queue before GPU uploads. Frames arriving
        // during conversion belong to the next signal, not an unbounded draw.
        let frames: Vec<_> = std::iter::from_fn(|| self.media.bridge.pop_frame())
            .take(66)
            .collect();
        for mut frame in frames {
            if frame.peer_id.is_empty() {
                if !self.media.flags[if frame.is_screen_share { 2 } else { 1 }] {
                    continue;
                }
                frame.peer_id = self.local.clone();
            }
            if let Some(mut stage) = stage_ref.borrow_mut::<MeetingStageView>()
                && stage.set_frame(cx, &frame).is_ok()
            {
                self.stats.select(stage.visible_tracks().into_iter().next());
                self.stats.rendered(&frame);
            }
            if let Some(mut mini) = mini_ref.borrow_mut::<MeetingMiniPipView>() {
                let _ = mini.set_frame(cx, &frame);
            }
            if frame.is_screen_share && self.copilot.presenter.as_deref() == Some(&frame.peer_id) {
                if page.widget(cx, ids!(copilot_container)).visible() {
                    self.copilot.upload(cx, page, &frame);
                } else {
                    // Keep just the latest NV12 buffer. No second conversion
                    // or GPU upload until the user actually opens Freefall.
                    self.copilot.pending_frame = Some(frame);
                }
            }
        }
    }

    fn network_hud(&mut self, cx: &mut Cx) {
        let Some(rtc) = &self.rtc else { return };
        if let Some(mut stage) = self.stage(cx).borrow_mut::<MeetingStageView>() {
            self.stats.select(stage.visible_tracks().into_iter().next());
            if let Some(quality) = self.stats.sample(Instant::now(), || rtc.network_quality()) {
                stage.set_network_quality(cx, quality);
            }
        }
    }

    fn on_rtc_connected(
        &mut self,
        cx: &mut Cx,
        ui: &WidgetRef,
        meeting: MeetingInfo,
        me: ParticipantSummary,
    ) {
        let stage_ref = self.stage(cx);
        self.connected = true;
        self.finish_join(cx, ui);
        self.recently_ended.remove(&meeting.meeting_code);
        let meeting = self.joined_meeting(meeting);
        self.connected_controls(&meeting, &me);
        if me.unmute_blocked {
            self.media.action(cx, &MeetUiAction::SetMicrophone(false));
        }
        self.received_ms = now_unix_ms();
        self.room_recording_active = meeting.recording_active;
        self.recorder_name = meeting.recording_by_name.clone();
        update_live(
            cx,
            &meeting.meeting_code,
            MeetingStatus::Live,
            meeting.participant_count.max(1),
        );
        self.local = me.peer_id.clone();
        self.begin_advisor(cx, &meeting.meeting_id);
        // Wait for the full roster before taking over an active share.
        self.meeting = Some(meeting.clone());
        if !self.can_share_screen()
            && let Some(intent) = &mut self.intent
            && std::mem::take(&mut intent.screen)
        {
            notice(
                "The host disabled screen sharing for guests.",
                PopupKind::Warning,
            );
        }
        // The first participant snapshot determines whether another presenter must consent.
        self.auto_share = self
            .intent
            .as_mut()
            .is_some_and(|i| std::mem::take(&mut i.screen));
        self.media.on_connected();
        if let Some(intent) = &self.intent {
            if let Some((id, title)) = &intent.room {
                if call_window::active_local_call_for_room(id).is_none() {
                    call_window::joined(
                        id.clone(),
                        title.clone(),
                        &intent.base,
                        &intent.code,
                        self.media.flags[1],
                    );
                    if let Some(created) = &intent.created {
                        share(self, cx, created, Some(id.clone()));
                    }
                }
            }
            if let Some(mut stage) = stage_ref.borrow_mut::<MeetingStageView>() {
                stage.set_meeting(cx, meeting);
                self.sync_stage_controls(cx, &mut stage);
                stage.set_local_peer(cx, &me.peer_id);
                stage.set_security(
                    cx,
                    if self.secure_signaling && intent.base.starts_with("https://") {
                        MeetingSecurity::Tls
                    } else {
                        MeetingSecurity::Unknown
                    },
                );
                stage.set_supports_camera_flip(cx, !DESKTOP);
            }
        }
        // Avoid an initial "not sharing" echo racing the first
        // automatic share. Publish together with the first roster.
        if !self.auto_share {
            self.media_state(cx);
        }
        self.refresh_recording(cx);
        self.compact(cx, ui, false);
        self.network_hud(cx);
    }

    fn pump(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let Some(page) = self.surface.clone() else {
            return;
        };
        let stage_ref = page.widget(cx, ids!(stage));
        let mini_ref = self.mini(cx);
        let stream = self.media.capture.as_ref().and_then(|c| c.stream.as_ref());
        if stream.is_some_and(|s| s.needs_redraw()) {
            cx.redraw_all();
        }
        if stream.is_some_and(|s| s.failed()) {
            self.media
                .action(cx, &MeetUiAction::SetScreenSharing(false));
            self.media_state(cx);
            notice(
                "Screen sharing stopped. Check the selected source.",
                PopupKind::Warning,
            );
        }
        if self.media.tick() {
            self.media_state(cx);
        }
        if !self.connected
            && !self.direct_stage
            && let Some(mut lobby) = page
                .widget(cx, ids!(lobby))
                .borrow_mut::<PreJoinLobbyView>()
        {
            lobby.set_microphone_level(cx, self.media.level());
        }
        while let Some(event) = self.rtc.as_ref().and_then(|r| r.pop_event()) {
            match event {
                RtcClientEvent::Connected {
                    meeting,
                    self_participant: me,
                } => {
                    self.on_rtc_connected(cx, ui, meeting, me);
                }
                RtcClientEvent::WaitingForHost { .. } => {
                    self.connecting(cx, Some(tr("Waiting for the host to admit you")));
                }
                RtcClientEvent::ParticipantsChanged(peers) => {
                    self.media.roster_dirty |= self
                        .peers
                        .iter()
                        .map(|p| &p.peer_id)
                        .ne(peers.iter().map(|p| &p.peer_id));
                    self.update_roster(peers);
                    self.sync_screen_context(cx);
                    if let Some(m) = &self.meeting {
                        update_live(cx, &m.meeting_code, MeetingStatus::Live, self.peers.len());
                    }
                    self.sync_local_level();
                    if let Some(mut stage) = stage_ref.borrow_mut::<MeetingStageView>() {
                        stage.set_participants(cx, self.peers.clone());
                    }
                    if let Some(speaker) = self.speaker()
                        && let Some(mut mini) = mini_ref.borrow_mut::<MeetingMiniPipView>()
                    {
                        mini.set_speaker(cx, speaker.clone());
                    }
                }
                RtcClientEvent::ChatReceived {
                    sender_name, text, ..
                } => self.chat_received(cx, None, sender_name, text),
                RtcClientEvent::LocalAudioLevel(level) => {
                    if let Some(mut lobby) = page
                        .widget(cx, ids!(lobby))
                        .borrow_mut::<PreJoinLobbyView>()
                    {
                        lobby.set_microphone_level(cx, perceptual_mic_level(level));
                    }
                }
                // The RTC controller maps ServerSignalMsg::MeetingEnded
                // to Disconnected and preserves the server reason.
                RtcClientEvent::Disconnected { reason } => {
                    if self.connected {
                        if matches!(
                            reason.as_str(),
                            "host_ended" | "ended_by_host" | "ended" | "last_participant_left"
                        ) && let Some(m) = &mut self.meeting
                        {
                            m.status = MeetingStatus::Ended;
                        }
                        notice(end_message(&reason), PopupKind::Info);
                    } else {
                        failed();
                    }
                    // A disconnected socket cannot accept an end command.
                    self.rtc = None;
                    self.leave(cx, ui);
                    return;
                }
            }
        }
        if self.connected
            && self.sync_local_level()
            && let Some(mut stage) = stage_ref.borrow_mut::<MeetingStageView>()
        {
            stage.set_participants(cx, self.peers.clone());
        }
        while let Some(signal) = self.rtc.as_ref().and_then(|r| r.pop_signal()) {
            self.apply_server_signal(cx, signal);
        }
        if !self.connected {
            return;
        }
        self.copilot_tick(cx);
        self.start_requested_share(cx);
        self.clock(cx);
        self.refresh_share_sources(cx, &stage_ref);
        self.network_hud(cx);
        let Some(rtc) = &self.rtc else {
            return;
        };
        if let Some(stage) = stage_ref.borrow::<MeetingStageView>() {
            let mut tracks = stage.visible_tracks();
            if self.pip {
                tracks = self
                    .speaker()
                    .map(|p| vec![(p.peer_id.clone(), false)])
                    .unwrap_or_default();
            }
            let budget = self.media.mobile.backend().state().policy.budget();
            let mut wanted = Vec::new();
            for (id, screen) in tracks {
                if id == self.local || (!DESKTOP && wanted.len() >= budget.max_tiles) {
                    continue;
                }
                let layer = if screen || DESKTOP {
                    VideoQualityLayer::High
                } else {
                    budget.layer
                };
                wanted.push((id, screen, layer));
            }
            if wanted != self.subscriptions || self.media.roster_dirty {
                self.pending_subscriptions.clear();
                for peer in self.peers.iter().filter(|p| p.peer_id != self.local) {
                    for screen in [false, true] {
                        let entry = wanted
                            .iter()
                            .find(|(id, s, _)| id == &peer.peer_id && *s == screen);
                        self.pending_subscriptions
                            .push_back(Signal::SetSubscription {
                                peer_id: peer.peer_id.clone(),
                                track_kind: if screen {
                                    MediaTrackKind::ScreenShare
                                } else {
                                    MediaTrackKind::Camera
                                },
                                layer: entry.map_or(VideoQualityLayer::Low, |e| e.2),
                                enabled: entry.is_some(),
                            });
                    }
                }
                self.subscriptions = wanted;
                self.media.roster_dirty = false;
            }
        }
        // The controller has a bounded channel shared with mute, chat and
        // moderation. Pace large rosters and retry on the next timer tick.
        for _ in 0..16 {
            let Some(next) = self.pending_subscriptions.front() else {
                break;
            };
            if rtc.send(next.clone()).is_err() {
                break;
            }
            self.pending_subscriptions.pop_front();
        }
    }
    fn sync_local_level(&mut self) -> bool {
        let Some(peer) = self.peers.iter_mut().find(|p| p.peer_id == self.local) else {
            return false;
        };
        let level =
            if peer.audio_muted || self.media.mobile_state.is_some_and(|state| state.mic_muted) {
                0.
            } else {
                self.media.level().clamp(0., 1.)
            };
        if peer.speaking_level == level {
            return false;
        }
        peer.speaking_level = level;
        true
    }

    fn speaker(&self) -> Option<&ParticipantSummary> {
        self.peers.iter().max_by(|a, b| {
            let rank = |p: &ParticipantSummary| (p.peer_id != self.local, !p.video_muted);
            rank(a)
                .cmp(&rank(b))
                .then_with(|| a.speaking_level.total_cmp(&b.speaking_level))
        })
    }
}

use makepad_widgets::makepad_platform::{
    audio::{
        AudioDeviceDesc, AudioDeviceId, AudioDevicesEvent, AudioInputOptions, AudioDeviceType,
    },
    video::{CameraFrameOwned, CameraFrameRef, VideoInputsEvent, VideoPixelFormat},
    video_file::{
        VideoStreamDecoder, VideoStreamEncoder, VideoStreamEncoderOptions, StreamVideoCodec,
    },
};
use std::sync::{
    atomic::{AtomicBool, AtomicU32, Ordering},
    Condvar,
};

// Keep OS codec objects on their owning threads. The pinned HAL's generic
// Cx video_decoder_start_box is a stub. The stream API accepts Annex B and
// has VideoToolbox, Media Foundation and Linux implementations.
#[derive(Default)]
struct FrameMailbox {
    latest: Mutex<Option<(DecodedVideoFrame, bool)>>,
    ready: Condvar,
}

impl FrameMailbox {
    fn publish(&self, frame: DecodedVideoFrame, live: bool) {
        let old = self.latest.lock().unwrap().replace((frame, live));
        self.ready.notify_one();
        drop(old);
    }
    fn take(&self, active: &AtomicBool) -> Option<(DecodedVideoFrame, bool)> {
        let mut slot = self
            .ready
            .wait_while(self.latest.lock().unwrap(), |s| {
                s.is_none() && active.load(Ordering::Acquire)
            })
            .unwrap();
        slot.take()
    }
}

struct Capture {
    mailbox: Arc<FrameMailbox>,
    main_display: bool,
    active: Arc<AtomicBool>,
    stream: Option<desktop_screen_capture::Stream>,
}
impl Drop for Capture {
    fn drop(&mut self) {
        let mut slot = self.mailbox.latest.lock().unwrap();
        self.active.store(false, Ordering::Release);
        *slot = None;
        self.mailbox.ready.notify_one();
    }
}
impl Capture {
    fn start(
        bridge: Arc<MediaBridge>,
        publishing: Arc<AtomicBool>,
        screen: bool,
    ) -> Option<(Self, Arc<FrameMailbox>)> {
        let tx = Arc::new(FrameMailbox::default());
        let rx = tx.clone();
        let active = Arc::new(AtomicBool::new(true));
        let running = active.clone();
        std::thread::Builder::new()
            .name("meeting-encode".into())
            .spawn(move || {
                let mut encoder = None;
                let mut size = (0, 0);
                let mut pixels = Vec::new();
                while let Some((frame, was_live)) = rx.take(&running) {
                    if !running.load(Ordering::Acquire) {
                        break;
                    }
                    let pts = frame.pts_us;
                    let live = was_live && publishing.load(Ordering::Acquire);
                    if live {
                        pixels.clear();
                        pixels.extend_from_slice(&frame.y_plane);
                        pixels.extend_from_slice(&frame.uv_plane);
                        if size != (frame.width, frame.height) {
                            size = (frame.width, frame.height);
                            encoder = VideoStreamEncoder::new(VideoStreamEncoderOptions {
                                codec: StreamVideoCodec::H264,
                                width: frame.width,
                                height: frame.height,
                                fps: 30,
                                keyint: 60,
                                low_latency: true,
                                bitrate_kbps: if screen { 3000 } else { 1500 },
                                ..Default::default()
                            })
                            .ok();
                            if encoder.is_none() {
                                notice("Meeting device unavailable", PopupKind::Warning);
                            }
                        }
                    }
                    bridge.push_decoded(frame);
                    if !live {
                        continue;
                    }
                    let Some(encoder) = encoder.as_mut() else {
                        continue;
                    };
                    if bridge.take_keyframe_request(screen) {
                        encoder.request_keyframe();
                    }
                    if let Ok(packets) =
                        encoder.push_frame_nv12(&pixels, pts.saturating_mul(10) as i64)
                    {
                        for packet in packets {
                            if running.load(Ordering::Acquire) && publishing.load(Ordering::Acquire)
                            {
                                bridge.push_encoded(VideoAccessUnit {
                                    peer_id: String::new(),
                                    is_screen_share: screen,
                                    pts_us: packet.pts_100ns.max(0) as u64 / 10,
                                    annex_b: packet.data,
                                });
                            }
                        }
                    }
                }
            })
            .ok()?;
        Some((
            Self {
                active,
                mailbox: tx.clone(),
                main_display: false,
                stream: None,
            },
            tx,
        ))
    }

    fn screen(
        target: TargetKind,
        window_id: Option<usize>,
        bridge: Arc<MediaBridge>,
        publishing: Arc<AtomicBool>,
    ) -> Option<Self> {
        let (mut capture, tx) = Self::start(bridge, publishing.clone(), true)?;
        #[cfg(target_os = "macos")]
        {
            // App-window fallback must not grant control over the whole desktop.
            #[link(name = "CoreGraphics", kind = "framework")]
            unsafe extern "C" {
                fn CGPreflightScreenCaptureAccess() -> bool;
            }
            // SAFETY: a synchronous, parameterless permission check.
            capture.main_display = matches!(target, TargetKind::Display(_))
                && target == desktop_screen_capture::default_target()
                && unsafe { CGPreflightScreenCaptureAccess() };
        }
        capture.stream = Some(desktop_screen_capture::Stream::start(
            target,
            window_id,
            capture.active.clone(),
            move |frame| {
                if publishing.load(Ordering::Acquire) {
                    tx.publish(frame, true);
                }
            },
        )?);
        Some(capture)
    }
}

// Each decoder owns an independent reference chain. Parameter sets can be
// delivered separately from the first IDR, including after a PLI.
#[derive(Default)]
struct References {
    synchronized: bool,
    sps: Vec<u8>,
    pps: Vec<u8>,
}

impl References {
    fn prepare(&mut self, packet: &mut Vec<u8>) -> bool {
        let (mut idr, mut sps, mut pps) = (false, false, false);
        for nal in hagency_rtc::rtp_h264::split_annex_b(packet) {
            match nal[0] & 31 {
                5 => idr = true,
                7 | 8 if nal.len() <= 65535 => {
                    let dst = if nal[0] & 31 == 7 {
                        sps = true;
                        &mut self.sps
                    } else {
                        pps = true;
                        &mut self.pps
                    };
                    dst.clear();
                    dst.extend_from_slice(&[0, 0, 0, 1]);
                    dst.extend_from_slice(nal);
                }
                _ => {}
            }
        }
        if self.synchronized {
            return true;
        }
        if !idr || self.sps.is_empty() || self.pps.is_empty() {
            return false;
        }
        if !sps || !pps {
            *packet = [self.sps.as_slice(), self.pps.as_slice(), packet.as_slice()].concat();
        }
        self.synchronized = true;
        true
    }
}

struct DecoderWorker {
    active: Arc<AtomicBool>,
    thread: std::thread::Thread,
}

impl Drop for DecoderWorker {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Release);
        self.thread.unpark();
    }
}

fn decoder_worker(bridge: &Arc<MediaBridge>) -> Option<DecoderWorker> {
    let active = Arc::new(AtomicBool::new(true));
    let running = active.clone();
    let weak = Arc::downgrade(bridge);
    let worker = std::thread::Builder::new()
        .name("meeting-decode".into())
        .spawn(move || {
            let mut decoders = std::collections::VecDeque::new();
            let mut warned = false;
            while running.load(Ordering::Acquire) {
                let Some(bridge) = weak.upgrade() else { break };
                let Some(mut unit) = bridge.pop_encoded() else {
                    drop(bridge);
                    // unpark stores a permit even if receive races this park.
                    std::thread::park();
                    continue;
                };
                let track = (unit.peer_id, unit.is_screen_share);
                let (_, mut refs, mut decoder) =
                    if let Some(i) = decoders.iter().position(|(key, _, _)| key == &track) {
                        decoders.remove(i).unwrap()
                    } else {
                        if decoders.len() >= 16 {
                            decoders.pop_back();
                        }
                        (
                            track.clone(),
                            References::default(),
                            None::<VideoStreamDecoder>,
                        )
                    };
                if refs.prepare(&mut unit.annex_b) {
                    if decoder.is_none() {
                        decoder = VideoStreamDecoder::new(StreamVideoCodec::H264).ok();
                        if decoder.is_none() && !warned {
                            notice("Meeting device unavailable", PopupKind::Warning);
                            warned = true;
                        }
                    }
                    let frames = decoder.as_mut().and_then(|d| {
                        d.push_packet(&unit.annex_b, unit.pts_us.saturating_mul(10) as i64)
                            .ok()
                    });
                    if let Some(frames) = frames {
                        for mut frame in frames {
                            let pixels = frame.width as usize * frame.height as usize;
                            if pixels > frame.nv12.len() {
                                refs.synchronized = false;
                                break;
                            }
                            let uv_plane = frame.nv12.split_off(pixels);
                            if !bridge.push_decoded(DecodedVideoFrame {
                                peer_id: track.0.clone(),
                                is_screen_share: track.1,
                                width: frame.width,
                                height: frame.height,
                                pts_us: frame.pts_100ns.max(0) as u64 / 10,
                                rotation_deg: 0,
                                y_plane: frame.nv12,
                                uv_plane,
                            }) {
                                refs.synchronized = false;
                                break;
                            }
                        }
                    } else {
                        refs.synchronized = false;
                    }
                }
                if !refs.synchronized {
                    decoder = None;
                    bridge.request_remote_pli(&track.0, track.1);
                }
                decoders.push_front((track, refs, decoder));
            }
        })
        .ok()?;
    let thread = worker.thread().clone();
    let wake = thread.clone();
    // The bridge owns only a thread handle, never a strong reference to itself.
    bridge.set_encoded_wake(Arc::new(move || wake.unpark()));
    Some(DecoderWorker { active, thread })
}

fn perceptual_mic_level(raw_rms: f32) -> f32 {
    if !raw_rms.is_finite() || raw_rms <= 0.0015 {
        return 0.;
    }
    ((raw_rms - 0.0015) * 14.).sqrt().clamp(0., 1.)
}

#[cfg(target_os = "macos")]
use makepad_widgets::makepad_platform::permission::{Permission, PermissionResult, PermissionStatus};

#[cfg(target_os = "macos")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AvAccess {
    Granted,
    Requestable,
    Denied,
    MissingUsage,
}

#[cfg(target_os = "macos")]
fn access_warning(permission: Permission, missing_usage: bool) -> &'static str {
    match (permission, missing_usage) {
        (Permission::Camera, true) => tr(
            "This unbundled CLI process cannot request macOS camera permission. Launch Hagency Desktop via its .app bundle to authorize the camera.",
        ),
        (Permission::Camera, false) => tr(
            "Camera access is not authorized. Enable Hagency Desktop in macOS System Settings → Privacy & Security → Camera, then try again.",
        ),
        (Permission::AudioInput, true) => tr(
            "This unbundled CLI process cannot request macOS microphone permission. Launch Hagency Desktop via its .app bundle to authorize the microphone.",
        ),
        _ => tr(
            "Microphone access is not authorized. Enable Hagency Desktop in macOS System Settings → Privacy & Security → Microphone, then try again.",
        ),
    }
}

struct Devices {
    #[cfg(target_os = "macos")]
    camera_request: Option<i32>,
    #[cfg(target_os = "macos")]
    mic_request: Option<i32>,
    #[cfg(target_os = "macos")]
    pending_camera_enable: bool,
    #[cfg(target_os = "macos")]
    pending_mic_enable: bool,
    #[cfg(all(test, target_os = "macos"))]
    test_access: Option<[AvAccess; 2]>,
    device_warning: Option<&'static str>,
    video_primed: bool,
    mic_enabled: Arc<AtomicBool>,
    connect_audio: bool,
    connect_audio_atomic: Arc<AtomicBool>,
    audio_opened_at: Option<Instant>,
    audio_timer: Option<Timer>,
    bound_audio: [Option<AudioDeviceId>; 2],
    bridge: Arc<MediaBridge>,
    publishing: Arc<AtomicBool>,
    window_id: Option<usize>,
    selected_source: Option<TargetKind>,
    camera_capture: Option<Capture>,
    capture: Option<Capture>,
    decode: Option<DecoderWorker>,
    mobile_state: Option<hagency_rtc_mobile::MobileState>,
    mobile: hagency_rtc_mobile::MobileMediaAdapter,
    flags: [bool; 3],
    route: hagency_rtc::AudioOutputRoute,
    audio: Option<AudioDevicesEvent>,
    video: Option<VideoInputsEvent>,
    selected: [usize; 3],
    mic_level: Arc<AtomicU32>,
    active: bool,
    roster_dirty: bool,
    decoders: Vec<(String, bool)>,
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    desktop: Option<Arc<hagency_rtc::desktop::DesktopMediaBackend>>,
}

impl Default for Devices {
    fn default() -> Self {
        Self {
            #[cfg(target_os = "macos")]
            camera_request: None,
            #[cfg(target_os = "macos")]
            mic_request: None,
            #[cfg(target_os = "macos")]
            pending_camera_enable: false,
            #[cfg(target_os = "macos")]
            pending_mic_enable: false,
            #[cfg(all(test, target_os = "macos"))]
            test_access: Some([AvAccess::Granted; 2]),
            device_warning: None,
            video_primed: false,
            mic_enabled: Default::default(),
            connect_audio: true,
            connect_audio_atomic: Default::default(),
            audio_opened_at: Default::default(),
            audio_timer: Default::default(),
            bound_audio: Default::default(),
            bridge: Default::default(),
            publishing: Default::default(),
            window_id: Default::default(),
            selected_source: Default::default(),
            camera_capture: Default::default(),
            capture: Default::default(),
            decode: Default::default(),
            mobile_state: Default::default(),
            mobile: Default::default(),
            flags: Default::default(),
            route: Default::default(),
            audio: Default::default(),
            video: Default::default(),
            selected: Default::default(),
            mic_level: Default::default(),
            active: Default::default(),
            roster_dirty: Default::default(),
            decoders: Default::default(),
            #[cfg(any(
                target_os = "macos",
                target_os = "windows",
                all(target_os = "linux", not(target_env = "ohos"))
            ))]
            desktop: None,
        }
    }
}

fn frame_nv12(
    src: CameraFrameRef<'_>,
    peer_id: String,
    is_screen_share: bool,
) -> Option<DecodedVideoFrame> {
    let mut i420 = CameraFrameOwned::default();
    if src.width % 2 != 0 || src.height % 2 != 0 || !i420.convert_to_i420(src) {
        return None;
    }
    let [y, u, v] = i420.planes;
    let uv_plane = u
        .bytes
        .into_iter()
        .zip(v.bytes)
        .flat_map(|(u, v)| [u, v])
        .collect();
    Some(DecodedVideoFrame {
        peer_id,
        is_screen_share,
        width: src.width as u32,
        height: src.height as u32,
        y_plane: y.bytes,
        uv_plane,
        rotation_deg: 0,
        pts_us: src.timestamp_ns / 1000,
    })
}

#[cfg(target_os = "macos")]
impl Devices {
    fn access(&self, permission: Permission) -> AvAccess {
        #[cfg(test)]
        if let Some(access) = self.test_access {
            return access[usize::from(permission == Permission::Camera)];
        }
        use makepad_apple_sys::*;
        // SAFETY: synchronous AVFoundation and NSBundle queries on the UI
        // thread. The returned usage string and bundle are borrowed here.
        unsafe {
            let (media_type, key) = match permission {
                Permission::Camera => (AVMediaTypeVideo, "NSCameraUsageDescription"),
                Permission::AudioInput => (AVMediaTypeAudio, "NSMicrophoneUsageDescription"),
                _ => return AvAccess::Denied,
            };
            let status: isize =
                msg_send![class!(AVCaptureDevice), authorizationStatusForMediaType: media_type];
            match status {
                3 => AvAccess::Granted,
                0 => {
                    let bundle: ObjcId = msg_send![class!(NSBundle), mainBundle];
                    let key = str_to_nsstring(key);
                    let usage: ObjcId = msg_send![bundle, objectForInfoDictionaryKey: key];
                    if usage.is_null() {
                        AvAccess::MissingUsage
                    } else {
                        AvAccess::Requestable
                    }
                }
                _ => AvAccess::Denied,
            }
        }
    }

    fn authorize(&mut self, cx: &mut Cx, permission: Permission) -> bool {
        match self.access(permission) {
            AvAccess::Granted => return true,
            AvAccess::Requestable => {
                let (pending, request) = if permission == Permission::Camera {
                    (&mut self.pending_camera_enable, &mut self.camera_request)
                } else {
                    (&mut self.pending_mic_enable, &mut self.mic_request)
                };
                *pending = true;
                request.get_or_insert_with(|| cx.request_permission(permission));
            }
            access => {
                self.device_warning =
                    Some(access_warning(permission, access == AvAccess::MissingUsage))
            }
        }
        false
    }

    fn permission_result(&mut self, cx: &mut Cx, result: &PermissionResult, blocked: bool) -> bool {
        let wanted = match result.permission {
            Permission::Camera if self.camera_request == Some(result.request_id) => {
                self.camera_request = None;
                std::mem::take(&mut self.pending_camera_enable)
            }
            Permission::AudioInput if self.mic_request == Some(result.request_id) => {
                self.mic_request = None;
                std::mem::take(&mut self.pending_mic_enable) && !blocked && self.connect_audio
            }
            _ => return false,
        };
        if !self.active || !wanted {
            return false;
        }
        let [mic, camera, screen] = self.flags;
        let granted = result.status == PermissionStatus::Granted;
        if !granted {
            self.device_warning = Some(access_warning(result.permission, false));
        }
        if result.permission == Permission::Camera {
            if granted {
                self.prime_video(cx);
            }
            self.update(cx, mic, granted, screen);
        } else {
            self.update(cx, granted, camera, screen);
        }
        true
    }
}

impl Devices {
    fn backend(&self) -> &dyn PlatformMediaBackend {
        #[cfg(any(
            target_os = "macos",
            target_os = "windows",
            all(target_os = "linux", not(target_env = "ohos"))
        ))]
        if let Some(backend) = &self.desktop {
            return backend.as_ref();
        }
        &self.mobile
    }

    fn event(&mut self, cx: &mut Cx, event: &Event) {
        if self
            .audio_timer
            .as_ref()
            .is_some_and(|t| t.is_event(event).is_some())
        {
            self.audio_timer = None;
            self.audio_devices(cx);
        }
        match event {
            Event::AudioDevices(devices) if DESKTOP => {
                self.audio = Some(devices.clone());
                if self.active {
                    self.audio_devices(cx);
                }
            }
            Event::VideoInputs(devices) if DESKTOP => {
                self.video = Some(devices.clone());
                if self.flags[1] {
                    self.camera(cx);
                }
            }
            Event::Background if !DESKTOP => self
                .mobile
                .backend()
                .on_lifecycle(hagency_rtc_mobile::rotation::Lifecycle::BackgroundAudio),
            Event::Foreground if !DESKTOP => self
                .mobile
                .backend()
                .on_lifecycle(hagency_rtc_mobile::rotation::Lifecycle::Foreground),
            Event::WindowGeomChange(change) if !DESKTOP => {
                let size = change.new_geom.inner_size;
                let geometry = self.mobile.backend().state().policy.geometry;
                self.mobile.backend().on_geometry(
                    size.x as u32,
                    size.y as u32,
                    geometry.posture,
                    geometry.rotation_deg.into(),
                );
            }
            _ => {}
        }
    }
    fn open(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        self.window_id = ui
            .window(cx, ids!(main_window))
            .window_id()
            .map(|id| id.id());
        self.bridge = Arc::new(MediaBridge::default());
        self.bridge
            .set_decoded_wake(Arc::new(|| SignalToUI::set_ui_signal()));
        if DESKTOP {
            self.decode = decoder_worker(&self.bridge);
            if self.decode.is_none() {
                notice("Meeting device unavailable", PopupKind::Warning);
            }
        }
        self.publishing = Arc::default();
        self.active = true;
        self.mic_enabled = Arc::default();
        self.connect_audio_atomic = Arc::new(AtomicBool::new(self.connect_audio));
        self.mic_level = Arc::default();
        self.route = Default::default();
        if !DESKTOP {
            self.mobile.backend().start_call();
            let state = self.mobile.backend().state();
            self.route = state.route;
            self.mobile_state = Some(state);
            return;
        }
        #[cfg(any(
            target_os = "macos",
            target_os = "windows",
            all(target_os = "linux", not(target_env = "ohos"))
        ))]
        {
            self.prime_video(cx);
            let media = Arc::new(hagency_rtc::desktop::DesktopMediaBackend::new(
                self.bridge.clone(),
            ));
            self.desktop = Some(media.clone());
            let level = self.mic_level.clone();
            let publishing = self.publishing.clone();
            let mut resample = hagency_rtc::audio::Resampler::default();
            let mic_enabled = self.mic_enabled.clone();
            cx.audio_input(0, move |info, input| {
                if !mic_enabled.load(Ordering::Relaxed) {
                    level.store(0.0f32.to_bits(), Ordering::Relaxed);
                    return;
                }
                if input.channel_count() == 0 {
                    return;
                }
                let samples = input.channel(0);
                level.store(
                    perceptual_mic_level(hagency_rtc::audio::rms(samples)).to_bits(),
                    Ordering::Relaxed,
                );
                if !publishing.load(Ordering::Acquire) {
                    return;
                }
                if info.sample_rate == 48000. {
                    media.push_mic_pcm_f32(samples);
                } else {
                    let mut buffer = [0.; 4096];
                    for chunk in samples.chunks(512) {
                        let n =
                            resample.process(chunk, &mut buffer, info.sample_rate as u32, 48000, 0);
                        media.push_mic_pcm_f32(&buffer[..n]);
                    }
                }
            });
            let bridge = self.bridge.clone();
            let mut resample = hagency_rtc::audio::Resampler::default();
            let connect_audio = self.connect_audio_atomic.clone();
            cx.audio_output(0, move |info, out| {
                out.zero();
                if !connect_audio.load(Ordering::Relaxed) {
                    return;
                }
                let n = out.frame_count();
                if n == 0 || out.channel_count() == 0 || info.sample_rate <= 0. {
                    return;
                }
                let mono = out.channel_mut(0);
                if info.sample_rate == 48000. {
                    bridge.audio.mix_playback_pcm_f32(mono);
                } else {
                    for block in mono.chunks_mut(512) {
                        let mut buf = [0.; 4096];
                        let len = ((block.len() as f64 * 48000. / info.sample_rate).round()
                            as usize)
                            .min(buf.len());
                        bridge.audio.mix_playback_pcm_f32(&mut buf[..len]);
                        resample.process(&buf[..len], block, 48000, info.sample_rate as u32, 0);
                    }
                }
                for ch in 1..out.channel_count() {
                    out.data.copy_within(..n, ch * n);
                }
            });
            self.audio_devices(cx);
        }
    }
    fn level(&self) -> f32 {
        if self.flags[0] {
            f32::from_bits(self.mic_level.load(Ordering::Relaxed))
        } else {
            0.
        }
    }
    fn audio_options(&self, input: bool) -> Vec<&AudioDeviceDesc> {
        let mut options: Vec<_> = self
            .audio
            .iter()
            .flat_map(|a| &a.descs)
            .filter(|d| {
                !d.has_failed
                    && if input {
                        d.device_type == AudioDeviceType::Input
                    } else {
                        d.device_type.is_output()
                    }
            })
            .collect();
        options.sort_by_key(|d| !d.is_default);
        options
    }

    fn desired_audio(&self) -> [Option<AudioDeviceId>; 2] {
        if !self.active || !self.connect_audio {
            return [None; 2];
        }
        std::array::from_fn(|i| {
            // Muting keeps an authorized input bound, but opening the lobby
            // must never cause CoreAudio to request permission on its own.
            #[cfg(target_os = "macos")]
            if i == 0 && self.access(Permission::AudioInput) != AvAccess::Granted {
                return None;
            }
            let options = self.audio_options(i == 0);
            options
                .get(self.selected[i] % options.len().max(1))
                .map(|d| d.device_id)
        })
    }

    fn audio_devices(&mut self, cx: &mut Cx) {
        let desired = self.desired_audio();
        if let Some(t) = self.audio_timer.take() {
            cx.stop_timer(t);
        }
        // CoreAudio's asynchronous completion looks up the original device ID.
        // Keep both bindings through the startup interval, including on a
        // rapid close, device switch, or reopen. The timer rechecks intent.
        if self.bound_audio != desired
            && let Some(opened) = self.audio_opened_at
        {
            let wait = Duration::from_millis(650).saturating_sub(opened.elapsed());
            if !wait.is_zero() {
                self.audio_timer = Some(cx.start_timeout(wait.as_secs_f64()));
                return;
            }
        }
        if desired == [None; 2] && self.bound_audio == desired {
            return;
        }
        self.bound_audio = desired;
        self.audio_opened_at = (desired != [None; 2]).then(Instant::now);
        cx.use_audio_inputs_with_options(
            desired[0].as_slice(),
            AudioInputOptions {
                echo_cancellation: !cfg!(target_os = "macos"),
            },
        );
        cx.use_audio_outputs(desired[1].as_slice());
    }

    fn sync_lobby(&self, cx: &mut Cx, page: &WidgetRef) {
        if let Some(mut lobby) = page
            .widget(cx, ids!(lobby))
            .borrow_mut::<PreJoinLobbyView>()
        {
            for (slot, kind) in [
                DeviceKind::Microphone,
                DeviceKind::Speaker,
                DeviceKind::Camera,
            ]
            .into_iter()
            .enumerate()
            {
                let names: Vec<String> = if slot == 2 {
                    self.video
                        .iter()
                        .flat_map(|v| &v.descs)
                        .map(|d| d.name.clone())
                        .collect()
                } else {
                    self.audio_options(slot == 0)
                        .iter()
                        .map(|d| d.name.clone())
                        .collect()
                };
                // set_device_options also sets the active label and provides
                // the localized system-default label for empty lists.
                let selected = self.selected[slot] % names.len().max(1);
                lobby.set_device_options(cx, kind, names, selected);
            }
        }
    }

    fn prime_video(&mut self, cx: &mut Cx) -> bool {
        // Apple HAL asks AVFoundation for access even on an empty device list.
        #[cfg(target_os = "macos")]
        if self.access(Permission::Camera) != AvAccess::Granted {
            return false;
        }
        if !self.video_primed {
            cx.use_video_input(&[]);
            self.video_primed = true;
            if let Some(descs) = cx.video_inputs() {
                self.video = Some(VideoInputsEvent { descs });
            }
        }
        true
    }

    fn camera(&mut self, cx: &mut Cx) {
        self.camera_capture = None;
        if self.video_primed {
            cx.use_video_input(&[]);
            cx.camera_frame_input(0, |_| {});
        }
        if !self.flags[1] {
            return;
        }
        if !self.prime_video(cx) {
            #[cfg(target_os = "macos")]
            self.camera_unavailable(access_warning(Permission::Camera, false));
            return;
        }
        // HAL enumerates asynchronously. The avatar stays visible while
        // waiting for VideoInputs and the first real frame.
        let Some(devices) = &self.video else { return };
        let Some(camera) = devices
            .descs
            .get(self.selected[2] % devices.descs.len().max(1))
        else {
            self.camera_unavailable(tr("Meeting device unavailable"));
            return;
        };
        let Some(format) = camera
            .formats
            .iter()
            .filter(|f| {
                matches!(
                    f.pixel_format,
                    VideoPixelFormat::NV12 | VideoPixelFormat::YUV420 | VideoPixelFormat::YUY2
                )
            })
            .min_by_key(|f| {
                (
                    f.width.abs_diff(1280) + f.height.abs_diff(720),
                    f.pixel_format != VideoPixelFormat::NV12,
                    (f.frame_rate.unwrap_or(30.) as u32).abs_diff(30),
                )
            })
        else {
            self.camera_unavailable(tr("Meeting device unavailable"));
            return;
        };
        let (input_id, format_id) = (camera.input_id, format.format_id);
        let publishing = self.publishing.clone();
        let Some((capture, tx)) = Capture::start(self.bridge.clone(), publishing.clone(), false)
        else {
            self.camera_unavailable(tr("Meeting device unavailable"));
            return;
        };
        self.camera_capture = Some(capture);
        cx.camera_frame_input(0, move |frame| {
            let live = publishing.load(Ordering::Acquire);
            if let Some(frame) = frame_nv12(frame, String::new(), false) {
                tx.publish(frame, live);
            }
        });
        cx.use_video_input(&[(input_id, format_id)]);
    }

    fn camera_unavailable(&mut self, message: &'static str) {
        self.flags[1] = false;
        let _ = self.backend().set_camera_enabled(false);
        self.device_warning = Some(message);
    }

    fn update(&mut self, cx: &mut Cx, mic: bool, camera: bool, screen: bool) {
        let prev = self.flags;
        let mut flags = [mic && self.connect_audio, camera, screen];
        #[cfg(target_os = "macos")]
        {
            if flags[0] && !prev[0] {
                flags[0] = self.authorize(cx, Permission::AudioInput);
                if flags[0] && self.bound_audio[0].is_none() {
                    self.audio_devices(cx);
                }
            }
            if flags[1] && !prev[1] {
                flags[1] = self.authorize(cx, Permission::Camera);
            }
        }
        for (i, on) in flags.iter_mut().enumerate() {
            if *on == prev[i] {
                continue;
            }
            let result = match i {
                0 => self.backend().set_microphone_muted(!*on),
                1 => self.backend().set_camera_enabled(*on),
                _ => self.backend().set_screen_share_enabled(*on),
            };
            if result.is_err() {
                *on = false;
                notice("Meeting device unavailable", PopupKind::Warning);
            }
        }
        if DESKTOP && prev[2] != flags[2] {
            self.capture = if flags[2] {
                let target = self
                    .selected_source
                    .take()
                    .unwrap_or_else(desktop_screen_capture::default_target);
                if let Some(capture) = Capture::screen(
                    target,
                    self.window_id,
                    self.bridge.clone(),
                    self.publishing.clone(),
                ) {
                    cx.redraw_all();
                    Some(capture)
                } else {
                    flags[2] = false;
                    let _ = self.backend().set_screen_share_enabled(false);
                    notice("Meeting device unavailable", PopupKind::Warning);
                    None
                }
            } else {
                None
            };
        }
        self.flags = flags;
        if DESKTOP {
            self.mic_enabled.store(flags[0], Ordering::Release);
            if !flags[0] {
                self.mic_level.store(0, Ordering::Relaxed);
            }
            if prev[1] != flags[1] {
                self.camera(cx);
            }
        }
    }
    fn on_connected(&mut self) {
        self.bridge.audio.clear_mic();
        self.publishing.store(true, Ordering::Release);
    }

    // The source picker can pass an ID from screen_share_sources. An expired
    // window selection must never silently widen to the primary display.
    fn start_screen_share(&mut self, cx: &mut Cx, source_id: Option<&str>) {
        let [mic, camera, sharing] = self.flags;
        if let Some(id) = source_id.filter(|_| DESKTOP) {
            let Some(target) = screen_share_sources().into_iter().find(|s| s.id == id) else {
                notice(
                    "Screen sharing stopped. Check the selected source.",
                    PopupKind::Warning,
                );
                return;
            };
            if sharing {
                self.update(cx, mic, camera, false);
            }
            self.selected_source = Some(target.kind);
        }
        self.update(cx, mic, camera, true);
    }
    fn action(&mut self, cx: &mut Cx, action: &MeetUiAction) {
        #[cfg(target_os = "macos")]
        match action {
            MeetUiAction::SetMicrophone(false) => self.pending_mic_enable = false,
            MeetUiAction::SetCamera(false) => self.pending_camera_enable = false,
            _ => {}
        }
        // A native prompt may have been denied since the last UI request.
        // Let an explicit retry reach the permission queue again.
        if let Some(state) = self.mobile_state {
            match action {
                MeetUiAction::SetCamera(true) if !state.camera_on => self.flags[1] = false,
                MeetUiAction::SetMicrophone(true) if state.mic_muted => self.flags[0] = false,
                MeetUiAction::SetScreenSharing(true) if !state.screen_on => self.flags[2] = false,
                _ => {}
            }
        }
        let [mic, camera, screen] = self.flags;
        match action {
            MeetUiAction::SetCamera(value) => self.update(cx, mic, *value, screen),
            MeetUiAction::SetMicrophone(value) => self.update(cx, *value, camera, screen),
            MeetUiAction::SetScreenSharing(true) => self.start_screen_share(cx, None),
            MeetUiAction::SetScreenSharing(false) => self.update(cx, mic, camera, false),
            MeetUiAction::FlipCamera => {
                let _ = self.backend().flip_camera();
            }
            MeetUiAction::SetAudioRoute(route) => {
                if self.backend().set_audio_route(*route).is_ok() {
                    self.route = *route;
                }
            }
            MeetUiAction::SelectDevice(kind) | MeetUiAction::PickDevice { kind, .. } => {
                let index = match kind {
                    DeviceKind::Microphone => 0,
                    DeviceKind::Speaker => 1,
                    DeviceKind::Camera => 2,
                };
                self.selected[index] = match action {
                    MeetUiAction::PickDevice { index, .. } => *index,
                    _ => self.selected[index].wrapping_add(1),
                };
                if DESKTOP {
                    if index == 2 {
                        self.camera(cx);
                    } else {
                        self.audio_devices(cx);
                    }
                } else if index == 2 {
                    let _ = self.mobile.flip_camera();
                }
            }
            _ => {}
        }
    }
    fn close(&mut self, cx: &mut Cx) {
        self.mic_enabled.store(false, Ordering::Release);
        self.connect_audio_atomic.store(false, Ordering::Release);
        self.active = false;
        #[cfg(target_os = "macos")]
        {
            self.pending_camera_enable = false;
            self.pending_mic_enable = false;
            self.camera_request = None;
            self.mic_request = None;
        }
        self.device_warning = None;
        self.publishing.store(false, Ordering::Release);
        self.update(cx, false, false, false);
        if DESKTOP {
            self.audio_devices(cx);
            cx.audio_input(0, |_, _| {});
            cx.audio_output(0, |_, out| out.zero());
            self.video_primed = false;
            self.decode = None;
        } else {
            self.mobile.backend().end_call();
            self.mobile_state = None;
        }
        #[cfg(any(
            target_os = "macos",
            target_os = "windows",
            all(target_os = "linux", not(target_env = "ohos"))
        ))]
        {
            self.desktop = None;
        }
        self.decoders.clear();
        self.connect_audio = true;
        self.bridge = Arc::default();
    }
    fn tick(&mut self) -> bool {
        if !DESKTOP {
            self.mobile_tick();
            let state = self.mobile.backend().state();
            if self.mobile_state.replace(state) != Some(state) {
                self.route = state.route;
                return true;
            }
        }
        false
    }
    fn mobile_tick(&mut self) {
        use hagency_rtc_mobile::ring::{Source, H264Packet};
        let rings = &self.mobile.backend().rings;
        let mut block = [0i16; 4800];
        let n = rings.pop_mic_pcm16(&mut block);
        let mut pcm = [0f32; 4800];
        for (f, s) in pcm.iter_mut().zip(&block[..n]) {
            *f = *s as f32 / 32768.;
        }
        self.mic_level.store(
            perceptual_mic_level(hagency_rtc::audio::rms(&pcm[..n])).to_bits(),
            Ordering::Relaxed,
        );
        let publishing = self.publishing.load(Ordering::Acquire);
        if publishing && self.flags[0] {
            self.bridge.audio.push_mic_pcm_f32(&pcm[..n]);
        }
        let n = self.bridge.audio.playback_depth().min(pcm.len());
        pcm[..n].fill(0.);
        if self.connect_audio {
            self.bridge.audio.mix_playback_pcm_f32(&mut pcm[..n]);
        }
        for (s, f) in block.iter_mut().zip(&pcm[..n]) {
            *s = (*f * 32767.) as i16;
        }
        rings.push_speaker_pcm16(&block[..n]);
        for source in [Source::Camera, Source::Screen] {
            while let Some(unit) = rings.pop_encoded_h264(source) {
                if !publishing || !self.flags[if source == Source::Screen { 2 } else { 1 }] {
                    continue;
                }
                self.bridge.push_encoded(VideoAccessUnit {
                    peer_id: String::new(),
                    is_screen_share: source == Source::Screen,
                    pts_us: unit.pts_us,
                    annex_b: unit.bytes.to_vec(),
                });
            }
        }
        while let Some(unit) = self.bridge.pop_encoded() {
            let track = (unit.peer_id, unit.is_screen_share);
            let index = self
                .decoders
                .iter()
                .position(|t| t == &track)
                .unwrap_or_else(|| {
                    self.decoders.push(track);
                    self.decoders.len() - 1
                });
            rings.push_h264(H264Packet {
                bytes: unit.annex_b.into(),
                pts_us: unit.pts_us,
                source: if unit.is_screen_share {
                    Source::Screen
                } else {
                    Source::Camera
                },
                stream_id: index as u32 + 1,
            });
        }
        for frame in [
            rings.pop_nv12(Source::Camera),
            rings.pop_nv12(Source::Screen),
            rings.pop_decoded_nv12(),
        ]
        .into_iter()
        .flatten()
        {
            let (y, uv) = frame.planes();
            let peer_id = if frame.stream_id == 0 {
                String::new()
            } else if let Some(track) = self.decoders.get(frame.stream_id as usize - 1) {
                track.0.clone()
            } else {
                continue;
            };
            self.bridge.push_decoded(DecodedVideoFrame {
                peer_id,
                is_screen_share: frame.source == Source::Screen,
                width: frame.width,
                height: frame.height,
                y_plane: y.to_vec(),
                uv_plane: uv.to_vec(),
                rotation_deg: frame.orientation.rotation_deg,
                pts_us: frame.pts_us,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_invitation_keeps_credentials_but_never_selects_the_origin() {
        let code = MeetingCode::from_prefix8("12345678").unwrap();
        for raw in [
            code.formatted(),
            format!("hagency://meet/{}?pwd=xyz_123", code.digits()),
            format!(
                "https://untrusted.example.org/j/{}?pwd=xyz_123",
                code.digits()
            ),
        ] {
            let intent = Intent::parse(&raw).unwrap();
            assert_eq!(intent.code, code.digits());
            assert!(intent.base.is_empty());
            if raw.contains('?') {
                assert_eq!(intent.token.as_deref(), Some("xyz_123"));
            }
        }
        assert!(Intent::parse("hagency://meet/no-such-code").is_none());
    }

    #[test]
    fn invite_and_timeline_fallback_validate_the_same_link() {
        let code = MeetingCode::from_prefix8("12345678").unwrap();
        let invite = MatrixMeetingInviteContent {
            meeting_id: "sample".into(),
            meeting_code: code.digits().to_owned(),
            title: "Team".into(),
            host_user_id: "@guest:example.org".into(),
            host_display_name: "Guest".into(),
            scheduled_start_ts: None,
            scheduled_end_ts: None,
            has_passcode: true,
            passcode: Some("013579".into()),
            pwd_token: Some("xyz_123".into()),
            join_url: format!("https://meet.hagency.org/j/{}?pwd=xyz_123", code.digits()),
            body: "Team".into(),
        };
        let raw = serde_json::json!({"type":MATRIX_MEETING_INVITE_EVENT,"content":invite});
        let mut visible = serde_json::json!({"type":"m.room.message","content":invite_fallback(&invite,"$source")});
        for event in [&raw, &visible] {
            assert_eq!(
                parse_timeline_invite(&event.to_string()).as_ref(),
                Some(&invite)
            );
        }
        visible["content"][MATRIX_MEETING_INVITE_EVENT]["pwd_token"] = serde_json::json!("wrong");
        assert!(parse_timeline_invite(&visible.to_string()).is_none());
    }

    #[test]
    fn first_hub_sync_sets_the_service_without_an_http_reply() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let ui = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let value =
                script_eval!(vm,{mod.widgets.View {meeting_hub := mod.widgets.MeetingHubView {}}});
            WidgetRef::script_from_value(vm, value)
        });
        let mut coordinator = Coordinator::default();
        coordinator.hub(&mut cx, &ui, &AppState::default());
        let expected =
            call_link::override_base().unwrap_or_else(|| DEFAULT_FALLBACK_CALL_BASE.to_owned());
        assert_eq!(ui.widget(&cx, ids!(meeting_hub.server)).text(), expected);
        assert!(coordinator.list.is_none());
    }

    async fn join_reply(
        listener: &tokio::net::TcpListener,
        code: &MeetingCode,
        route: &str,
        status: &str,
        reply: serde_json::Value,
    ) -> serde_json::Value {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let body = loop {
            let mut block = [0u8; 4096];
            let n = socket.read(&mut block).await.unwrap();
            assert!(n > 0 && request.len() < 8192);
            request.extend_from_slice(&block[..n]);
            let raw = String::from_utf8_lossy(&request);
            if let Some((head, body)) = raw.split_once("\r\n\r\n")
                && let Ok(json) = serde_json::from_str::<serde_json::Value>(body)
            {
                let path = if route.is_empty() {
                    "/api/v1/meetings".to_owned()
                } else {
                    format!("/api/v1/meetings/{}/{route}", code.digits())
                };
                assert!(head.starts_with(&format!("POST {path} ")));
                assert!(!head.to_lowercase().contains("authorization:"));
                break json;
            }
        };
        let reply = reply.to_string();
        let headers = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            reply.len()
        );
        socket.write_all(headers.as_bytes()).await.unwrap();
        socket.write_all(reply.as_bytes()).await.unwrap();
        body
    }

    fn participant(id: &str) -> ParticipantSummary {
        ParticipantSummary {
            peer_id: id.into(),
            user_id: None,
            display_name: id.into(),
            avatar_url: None,
            role: ParticipantRole::Host,
            audio_muted: false,
            unmute_blocked: false,
            video_muted: false,
            screen_sharing: false,
            hand_raised: false,
            speaking_level: 0.15,
        }
    }

    fn small_frame(pts_us: u64) -> DecodedVideoFrame {
        DecodedVideoFrame {
            peer_id: "peer".into(),
            is_screen_share: true,
            width: 2,
            height: 2,
            rotation_deg: 0,
            pts_us,
            y_plane: vec![16; 4],
            uv_plane: vec![128; 2],
        }
    }

    #[test]
    fn encoder_mailbox_keeps_the_newest_frame_and_publish_state() {
        let mailbox = FrameMailbox::default();
        let active = AtomicBool::new(true);
        mailbox.publish(small_frame(1), false);
        mailbox.publish(small_frame(2), false);
        mailbox.publish(small_frame(3), true);
        let (frame, live) = mailbox.take(&active).unwrap();
        assert!(live && frame.pts_us == 3);
        active.store(false, Ordering::Release);
        assert!(mailbox.take(&active).is_none());
    }

    #[test]
    fn decoder_waits_for_parameter_sets_and_idr_after_reference_loss() {
        let mut refs = References::default();
        let mut delta = vec![0, 0, 1, 0x41, 9];
        assert!(!refs.prepare(&mut delta));
        assert!(!refs.prepare(&mut vec![0, 0, 1, 0x65, 7]));
        assert!(!refs.prepare(&mut vec![0, 0, 1, 0x67, 1, 0, 0, 1, 0x68, 2]));
        assert!(!refs.prepare(&mut delta));
        let mut idr = vec![0, 0, 0, 1, 0x65, 7];
        assert!(refs.prepare(&mut idr));
        assert_eq!(hagency_rtc::rtp_h264::split_annex_b(&idr).len(), 3);
        assert!(refs.prepare(&mut delta));
        refs.synchronized = false;
        assert!(!refs.prepare(&mut delta));
        assert!(refs.prepare(&mut idr));
        let bridge = Arc::new(MediaBridge::default());
        let weak = Arc::downgrade(&bridge);
        let worker = decoder_worker(&bridge).unwrap();
        drop(worker);
        drop(bridge);
        // The parked worker and its registered wake callback must not own a bridge cycle.
        let deadline = Instant::now() + Duration::from_secs(1);
        while weak.strong_count() != 0 && Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert_eq!(weak.strong_count(), 0);
    }

    #[test]
    fn signal_delivers_latest_screen_without_timer_and_opens_copilot_on_first_frame() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (mut c, _rx) = stage_coordinator(&mut cx);
        let mut presenter = participant("peer");
        presenter.screen_sharing = true;
        c.peers.push(presenter);
        c.media_state(&mut cx);
        c.agenda_account = Some((account_session::epoch(), false));
        for pts in [1, 2] {
            assert!(c.media.bridge.push_decoded(small_frame(pts)));
        }
        c.event(
            &mut cx,
            &WidgetRef::empty(),
            &AppState::default(),
            &Event::Signal,
        );
        assert!(c.media.bridge.pop_frame().is_none());
        assert_eq!(c.stats.frames, 1);
        assert_eq!(c.stats.dimensions, (2, 2));
        assert_eq!(c.copilot.pending_frame.as_ref().unwrap().pts_us, 2);
        c.show_copilot(&mut cx, true);
        assert!(c.copilot.pending_frame.is_none());
        assert!(c.copilot.texture.texture().is_some());
        c.show_copilot(&mut cx, false);
        c.show_copilot(&mut cx, true);
        assert_eq!(c.copilot.texture.size(), (2, 2));
        c.show_copilot(&mut cx, false);
        assert!(c.media.bridge.push_decoded(small_frame(3)));
        c.drain_frames(&mut cx);
        assert!(c.copilot.pending_frame.is_some());
        c.peers[1].screen_sharing = false;
        let mut next = participant("next");
        next.screen_sharing = true;
        c.peers.push(next);
        c.show_copilot(&mut cx, true);
        assert!(c.copilot.pending_frame.is_none());
        assert!(c.copilot.texture.texture().is_none());
    }

    #[test]
    fn hud_samples_only_the_primary_track_once_per_second() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (mut c, _rx) = stage_coordinator(&mut cx);
        let now = Instant::now();
        let stats = &mut c.stats;
        stats.select(Some(("peer".into(), true)));
        stats.sample(now, Default::default).unwrap();
        assert!(
            stats
                .sample(now + Duration::from_millis(990), || panic!("early read"))
                .is_none()
        );
        for i in 0..30 {
            let mut frame = small_frame(i);
            stats.rendered(&frame);
            frame.is_screen_share = false;
            stats.rendered(&frame);
        }
        let q = stats
            .sample(now + Duration::from_secs(1), || {
                hagency_rtc::NetworkQualitySnapshot {
                    bars: 4,
                    rtt_ms: Some(23),
                    jitter_ms: Some(3),
                    loss_up_pct: 0.2,
                    loss_down_pct: 0.4,
                    bitrate_up_kbps: 100,
                    bitrate_down_kbps: 2300,
                    transport: "UDP".into(),
                }
            })
            .unwrap();
        assert_eq!((q.width, q.height, q.fps), (2, 2, 30));
        let stage = c.stage(&cx);
        stage
            .borrow_mut::<MeetingStageView>()
            .unwrap()
            .set_network_quality(&mut cx, q);
        assert_eq!(stage.widget(&cx, ids!(net_pill)).text(), "23 ms");
        assert_eq!(
            stage.widget(&cx, ids!(net_media)).text(),
            "2×2 @ 30fps  ·  UDP"
        );
        assert_eq!(
            stage.widget(&cx, ids!(net_loss)).text(),
            "↑ 0.2%  /  ↓ 0.4%"
        );
    }

    #[test]
    fn perceptual_meter_rejects_noise_and_makes_speech_visible() {
        for noise in [f32::NAN, f32::INFINITY, -1., 0., 0.0015] {
            assert_eq!(perceptual_mic_level(noise), 0.);
        }
        assert!(perceptual_mic_level(0.012) > 0.35);
        assert!((0.35..0.6).contains(&perceptual_mic_level(0.02)));
        assert!(perceptual_mic_level(0.04) > 0.7);
        assert_eq!(perceptual_mic_level(1.), 1.);
    }

    fn stage_coordinator(cx: &mut Cx) -> (Coordinator, std::sync::mpsc::Receiver<Signal>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let page = meeting_surface(cx);
        page.widget(cx, ids!(preparation)).set_visible(cx, false);
        page.widget(cx, ids!(stage_container)).set_visible(cx, true);
        let mut me = participant("me");
        me.role = ParticipantRole::Member;
        me.audio_muted = true;
        me.video_muted = true;
        let c = Coordinator {
            surface: Some(page),
            connected: true,
            local_role: me.role,
            local: me.peer_id.clone(),
            peers: vec![me],
            signal_sink: Some(tx),
            ..Default::default()
        };
        c.stage(cx)
            .borrow_mut::<MeetingStageView>()
            .unwrap()
            .set_local_peer(cx, "me");
        c.refresh_controls(cx);
        (c, rx)
    }

    fn meeting_action(cx: &mut Cx, c: &mut Coordinator, action: MeetUiAction) {
        let actions: ActionsBuf = vec![Box::new(action)];
        c.actions(cx, &WidgetRef::empty(), &AppState::default(), &actions);
    }

    #[test]
    fn advisor_listens_wakes_keeps_recaps_private_and_dispatches_once() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (mut c, rx) = stage_coordinator(&mut cx);
        c.begin_advisor(&mut cx, "room");
        let stage = c.stage(&cx);
        let feed = stage.view(&cx, ids!(advisor_feed));
        c.chat_received(&mut cx, None, "Lin".into(), "团队决定周五发布".into());
        assert_eq!(
            c.advisor.as_ref().unwrap().mode(),
            hagency_meet_agent::AgentPresenceMode::ShadowListener
        );
        assert!(feed.borrow().unwrap().children.is_empty());
        c.media.flags[2] = true;
        c.sync_screen_context(&mut cx);
        assert!(c.advisor.as_ref().unwrap().memory().screen.is_some());
        c.media.flags[2] = false;
        c.sync_screen_context(&mut cx);
        assert!(c.advisor.as_ref().unwrap().memory().screen.is_none());
        c.chat_received(&mut cx, Some("p"), "Lin".into(), "@Claude 如何推进".into());
        assert_eq!(feed.borrow().unwrap().children.len(), 1);
        meeting_action(
            &mut cx,
            &mut c,
            MeetUiAction::AskMeetingAdvisor {
                prompt: Some("给出建议".into()),
            },
        );
        meeting_action(&mut cx, &mut c, MeetUiAction::RequestAdvisorCatchUp);
        let rows = feed.borrow().unwrap().children.clone();
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows[0].1.widget(&cx, ids!(insight_label)).text(),
            "私密补课"
        );
        assert!(rx.try_recv().is_err());
        assert!(!c.media.flags[0]);
        for task in ["请 Muse 做一张海报", "Work Buddy 修一下登录问题"] {
            c.chat_received(&mut cx, Some("p"), "Lin".into(), task.into());
        }
        assert!(stage.widget(&cx, ids!(advisor_dot)).visible());
        let ids: Vec<_> = c
            .advisor
            .as_ref()
            .unwrap()
            .memory()
            .proposals
            .iter()
            .map(|p| p.proposal_id.clone())
            .collect();
        assert_eq!(ids.len(), 2);
        for _ in 0..2 {
            meeting_action(
                &mut cx,
                &mut c,
                MeetUiAction::ApproveAdvisorTask {
                    proposal_id: ids[0].clone(),
                },
            );
        }
        meeting_action(
            &mut cx,
            &mut c,
            MeetUiAction::DismissAdvisorTask {
                proposal_id: ids[1].clone(),
            },
        );
        assert!(
            matches!(rx.try_recv(),Ok(Signal::ChatMessage{text}) if text.starts_with("[任务派单 -> "))
        );
        assert!(rx.try_recv().is_err());
        let proposals = &c.advisor.as_ref().unwrap().memory().proposals;
        assert_eq!(proposals[0].status, ProposalStatus::Dispatched);
        assert_eq!(proposals[1].status, ProposalStatus::Dismissed);
        assert!(!stage.widget(&cx, ids!(advisor_dot)).visible());
        meeting_action(&mut cx, &mut c, MeetUiAction::SetAdvisorListening(false));
        assert!(!c.advisor.as_ref().unwrap().is_listening());
        c.reset_controls();
        assert!(c.advisor.is_none());
    }

    fn click_copilot_button(cx: &mut Cx, c: &mut Coordinator, root: &WidgetRef, id: LiveId) {
        let uid = root.button(cx, &[id]).widget_uid();
        let actions = cx.capture_actions(|cx| {
            cx.widget_action(uid, ButtonAction::Clicked(KeyModifiers::default()))
        });
        let actions = if root.borrow::<CopilotView>().is_some() {
            cx.capture_actions(|cx| {
                root.handle_event(cx, &Event::Actions(actions), &mut Scope::empty())
            })
        } else {
            actions
        };
        c.actions(cx, &WidgetRef::empty(), &AppState::default(), &actions);
    }

    #[test]
    fn copilot_mobile_takeover_resume_and_double_escape() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (mut c, _rx) = stage_coordinator(&mut cx);
        let page = c.surface.clone().unwrap();
        let panel = page.widget(&cx, ids!(copilot_container));
        assert!(!panel.visible());
        click_copilot_button(&mut cx, &mut c, &page, id!(open_copilot));
        assert!(panel.visible());
        assert!(!c.stage(&cx).visible());
        let frame = DecodedVideoFrame {
            peer_id: "p".into(),
            is_screen_share: true,
            width: 2,
            height: 2,
            y_plane: vec![16, 16, 235, 235],
            uv_plane: vec![128, 128],
            rotation_deg: 0,
            pts_us: 1,
        };
        c.copilot.upload(&mut cx, &page, &frame);
        let pixels = c.copilot.texture.texture().unwrap().take_vec_u32(&mut cx);
        assert_eq!(pixels, [0xff000000, 0xff000000, 0xffffffff, 0xffffffff]);
        let root = c.copilot_view(&cx);
        {
            let mut view = root.borrow_mut::<CopilotView>().unwrap();
            view.set_viewport_width(&mut cx, 720.);
            assert!(!view.is_mobile_layout());
            view.set_viewport_width(&mut cx, 375.);
            assert!(view.is_mobile_layout());
        }
        c.copilot_action(
            &mut cx,
            CopilotAction::Start {
                goal: "删除草稿".into(),
                dry_run: true,
            },
        );
        c.copilot_tick(&mut cx);
        c.copilot.next_step = None;
        c.copilot_tick(&mut cx);
        assert!(matches!(
            c.copilot.session.as_ref().unwrap().brake().state(),
            AutopilotState::PausedForApproval { .. }
        ));
        click_copilot_button(&mut cx, &mut c, &root, id!(takeover));
        assert!(c.copilot.takeover);
        assert!(root.borrow::<CopilotView>().unwrap().viewport().zoom >= 2.5);
        click_copilot_button(&mut cx, &mut c, &root, id!(resume));
        assert_eq!(c.copilot.mode, Mode::FreefallAutopilot);
        assert!(!c.copilot.takeover);
        c.agenda_account = Some((account_session::epoch(), false));
        let esc = Event::KeyDown(KeyEvent {
            key_code: KeyCode::Escape,
            ..Default::default()
        });
        for stopped in [false, true] {
            c.event(&mut cx, &WidgetRef::empty(), &AppState::default(), &esc);
            assert_eq!(c.copilot.session.is_none(), stopped);
        }
        click_copilot_button(&mut cx, &mut c, &page, id!(close_copilot));
        assert!(!panel.visible());
        assert!(c.stage(&cx).visible());
    }

    #[test]
    fn preview_brakes_until_approved_then_finishes_without_live_input() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (mut c, rx) = stage_coordinator(&mut cx);
        let mut presenter = participant("other");
        presenter.screen_sharing = true;
        c.peers.push(presenter);
        c.show_copilot(&mut cx, true);
        c.copilot_action(
            &mut cx,
            CopilotAction::Start {
                goal: "支付订单".into(),
                dry_run: false,
            },
        );
        assert!(c.copilot.session.is_none());
        c.copilot_action(
            &mut cx,
            CopilotAction::Start {
                goal: "支付订单".into(),
                dry_run: true,
            },
        );
        assert!(!c.copilot.live_input);
        assert!(rx.try_recv().is_err());
        for _ in 0..3 {
            c.copilot.next_step = None;
            c.copilot_tick(&mut cx);
        }
        let root = c.copilot_view(&cx);
        assert!(matches!(
            c.copilot.session.as_ref().unwrap().brake().state(),
            AutopilotState::PausedForApproval { .. }
        ));
        click_copilot_button(&mut cx, &mut c, &root, id!(approve));
        c.copilot.next_step = None;
        c.copilot_tick(&mut cx);
        assert!(matches!(
            c.copilot.session.as_ref().unwrap().brake().state(),
            AutopilotState::Finished
        ));
        c.copilot_action(&mut cx, CopilotAction::EmergencyStop);
        assert!(c.copilot.session.is_none());
    }

    #[test]
    fn desktop_packets_are_hidden_and_require_authenticated_sender_and_consent() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (mut c, rx) = stage_coordinator(&mut cx);
        c.begin_advisor(&mut cx, "room");
        c.peers.push(participant("peer"));
        c.peers.push(participant("other"));
        c.media.flags[2] = true;
        c.peers[0].screen_sharing = true;
        c.sync_screen_context(&mut cx);
        let mut packet = DesktopPacket {
            to: "me".into(),
            grant: uuid::Uuid::new_v4(),
            sequence: 1,
            message: Wire::Control(Grant::RequestControl {
                controller_peer_id: "peer".into(),
                controller_name: "Lin".into(),
                requested_mode: Mode::HumanRemote,
                reason: String::new(),
            }),
        };
        let text = format!("{RDP_PREFIX}{}", serde_json::to_string(&packet).unwrap());
        for sender in [None, Some("other")] {
            c.chat_received(&mut cx, sender, "Lin".into(), text.clone());
            assert!(c.copilot.link.is_none());
        }
        c.apply_server_signal(
            &mut cx,
            ServerSignalMsg::ChatBroadcast {
                sender_peer_id: "peer".into(),
                sender_name: "Lin".into(),
                text,
                sent_at_ms: 1,
            },
        );
        assert!(c.advisor.as_ref().unwrap().memory().turns.is_empty());
        assert!(c.stage(&cx).widget(&cx, ids!(chat_empty)).visible());
        assert!(!c.copilot.link.as_ref().unwrap().approved);
        assert_eq!(c.copilot.mode, Mode::ViewOnly);
        c.respond_control(&mut cx, true);
        assert!(
            matches!(rx.try_recv(),Ok(Signal::ChatMessage{text}) if text.starts_with(RDP_PREFIX))
        );
        assert_eq!(c.copilot.mode, Mode::HumanRemote);
        packet.sequence = 2;
        packet.message = Wire::Control(Grant::EmergencyStop);
        let raw = serde_json::to_string(&packet).unwrap();
        c.receive_desktop(&mut cx, "other", &raw);
        assert!(c.copilot.link.is_some());
        c.receive_desktop(&mut cx, "peer", &raw);
        assert!(c.copilot.link.is_none());
        assert_eq!(c.copilot.mode, Mode::ViewOnly);
    }

    #[test]
    fn optimistic_camera_and_mic_update_the_stage_before_any_server_echo() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (mut c, _rx) = stage_coordinator(&mut cx);
        c.media.open(&mut cx, &WidgetRef::empty());
        meeting_action(&mut cx, &mut c, MeetUiAction::SetMicrophone(true));
        meeting_action(&mut cx, &mut c, MeetUiAction::SetCamera(true));
        assert!(!c.peers[0].audio_muted && !c.peers[0].video_muted);
        assert!(
            c.stage(&cx)
                .borrow::<MeetingStageView>()
                .unwrap()
                .visible_tracks()
                .contains(&("me".into(), false))
        );
        assert!(c.media.camera_capture.is_none());
        assert!(c.media.bridge.pop_frame().is_none());
        meeting_action(&mut cx, &mut c, MeetUiAction::SetCamera(false));
        meeting_action(&mut cx, &mut c, MeetUiAction::SetMicrophone(false));
        assert!(c.media.camera_capture.is_none());
        assert!(c.peers[0].audio_muted && c.peers[0].video_muted);
        assert_eq!(c.peers[0].speaking_level, 0.);
        c.media.close(&mut cx);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn denied_and_unbundled_media_roll_back_and_explain_every_click() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (mut c, _rx) = stage_coordinator(&mut cx);
        c.media.test_access = Some([AvAccess::Denied; 2]);
        c.media.open(&mut cx, &WidgetRef::empty());
        let stage = c.stage(&cx);
        let toast = stage.widget(&cx, ids!(toast_text));
        let lobby = c.surface.as_ref().unwrap().widget(&cx, ids!(lobby));
        for access in [AvAccess::Denied, AvAccess::MissingUsage] {
            c.media.test_access = Some([access; 2]);
            for _ in 0..2 {
                lobby
                    .borrow_mut::<PreJoinLobbyView>()
                    .unwrap()
                    .set_devices_enabled(&mut cx, true, true);
                toast.set_text(&mut cx, "");
                meeting_action(&mut cx, &mut c, MeetUiAction::SetCamera(true));
                assert_eq!(
                    toast.text(),
                    access_warning(Permission::Camera, access == AvAccess::MissingUsage)
                );
                assert_eq!(stage.widget(&cx, ids!(camera)).text(), "开启视频");
                assert!(!lobby.check_box(&cx, ids!(video_on)).active(&cx));
                assert!(c.peers[0].video_muted && !c.media.flags[1]);
                toast.set_text(&mut cx, "");
                meeting_action(&mut cx, &mut c, MeetUiAction::SetMicrophone(true));
                assert_eq!(
                    toast.text(),
                    access_warning(Permission::AudioInput, access == AvAccess::MissingUsage)
                );
                assert_eq!(stage.widget(&cx, ids!(mute)).text(), "解除静音");
                assert!(!lobby.check_box(&cx, ids!(audio_on)).active(&cx));
                assert!(c.peers[0].audio_muted && !c.media.mic_enabled.load(Ordering::Acquire));
            }
        }
        assert!(c.media.camera_request.is_none() && c.media.mic_request.is_none());
        assert!(!c.media.video_primed && c.media.camera_capture.is_none());
        assert!(c.media.bridge.pop_frame().is_none());
        c.media.close(&mut cx);
    }

    #[cfg(target_os = "macos")]
    fn permission_event(
        cx: &mut Cx,
        c: &mut Coordinator,
        permission: Permission,
        status: PermissionStatus,
    ) {
        let state = AppState::default();
        c.agenda_account = Some((account_session::epoch(), state.logged_in));
        let request_id = if permission == Permission::Camera {
            c.media.camera_request
        } else {
            c.media.mic_request
        }
        .unwrap();
        c.media.test_access.as_mut().unwrap()[usize::from(permission == Permission::Camera)] =
            if status == PermissionStatus::Granted {
                AvAccess::Granted
            } else {
                AvAccess::Denied
            };
        c.event(
            cx,
            &WidgetRef::empty(),
            &state,
            &Event::PermissionResult(PermissionResult {
                permission,
                request_id,
                status,
            }),
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn lobby_waits_for_permission_then_syncs_the_real_media_switches() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let _ = meeting_surface(&mut cx);
        let mut c = Coordinator::default();
        c.media.test_access = Some([AvAccess::Requestable; 2]);
        c.open(
            &mut cx,
            &WidgetRef::empty(),
            Intent {
                microphone: true,
                ..Default::default()
            },
            "Lobby".into(),
            false,
        );
        let lobby = c.surface.as_ref().unwrap().widget(&cx, ids!(lobby));
        let mic = lobby.check_box(&cx, ids!(audio_on));
        let camera = lobby.check_box(&cx, ids!(video_on));
        assert!(!mic.active(&cx) && !camera.active(&cx));
        assert!(c.media.mic_request.is_none() && c.media.camera_request.is_none());
        assert!(!c.media.video_primed);
        meeting_action(&mut cx, &mut c, MeetUiAction::SetCamera(true));
        let first = c.media.camera_request.unwrap();
        meeting_action(&mut cx, &mut c, MeetUiAction::SetCamera(true));
        assert_eq!(c.media.camera_request, Some(first));
        assert!(c.media.pending_camera_enable && !camera.active(&cx));
        permission_event(
            &mut cx,
            &mut c,
            Permission::Camera,
            PermissionStatus::DeniedPermanent,
        );
        assert!(!camera.active(&cx) && !c.media.pending_camera_enable);
        assert_eq!(
            lobby.widget(&cx, ids!(toast_text)).text(),
            access_warning(Permission::Camera, false)
        );
        c.media.test_access = Some([AvAccess::Requestable; 2]);
        meeting_action(&mut cx, &mut c, MeetUiAction::SetCamera(true));
        permission_event(
            &mut cx,
            &mut c,
            Permission::Camera,
            PermissionStatus::Granted,
        );
        assert!(c.media.video_primed && camera.active(&cx));
        assert!(c.media.bridge.pop_frame().is_none());
        c.event(
            &mut cx,
            &WidgetRef::empty(),
            &AppState::default(),
            &Event::VideoInputs(VideoInputsEvent { descs: Vec::new() }),
        );
        assert!(!camera.active(&cx) && !c.media.flags[1]);
        assert!(c.media.camera_capture.is_none() && c.media.bridge.pop_frame().is_none());
        meeting_action(&mut cx, &mut c, MeetUiAction::SetMicrophone(true));
        assert!(c.media.pending_mic_enable && !mic.active(&cx));
        permission_event(
            &mut cx,
            &mut c,
            Permission::AudioInput,
            PermissionStatus::Granted,
        );
        assert!(mic.active(&cx) && c.media.mic_enabled.load(Ordering::Acquire));
        c.close(&mut cx, &WidgetRef::empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn late_microphone_grant_respects_host_mute_and_closed_calls() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (mut c, _rx) = stage_coordinator(&mut cx);
        c.media.test_access = Some([AvAccess::Requestable; 2]);
        c.media.open(&mut cx, &WidgetRef::empty());
        meeting_action(&mut cx, &mut c, MeetUiAction::SetMicrophone(true));
        c.self_unmute_blocked = true;
        permission_event(
            &mut cx,
            &mut c,
            Permission::AudioInput,
            PermissionStatus::Granted,
        );
        assert!(!c.media.flags[0] && !c.media.pending_mic_enable);
        meeting_action(&mut cx, &mut c, MeetUiAction::SetCamera(true));
        let request_id = c.media.camera_request.unwrap();
        c.close(&mut cx, &WidgetRef::empty());
        assert!(!c.media.permission_result(
            &mut cx,
            &PermissionResult {
                permission: Permission::Camera,
                request_id,
                status: PermissionStatus::Granted
            },
            false
        ));
        assert!(!c.media.flags[1] && !c.media.video_primed);
    }

    fn agenda_meeting(prefix: &str) -> MeetingInfo {
        let code = MeetingCode::from_prefix8(prefix).unwrap();
        serde_json::from_value(serde_json::json!({
            "meeting_id":"quick","meeting_code":code.digits(),"formatted_code":code.formatted(),
            "title":"Quick","host_display_name":"Lin","status":"live","guest_join_policy":"passcode_direct",
            "locked":false,"has_passcode":true,"guest_screen_share_allowed":true,
            "join_url":"https://meet.example.org","deep_link_url":"hagency://meet","participant_count":1
        })).unwrap()
    }

    #[test]
    fn last_quick_peer_ends_and_hides_the_meeting_despite_a_stale_agenda() {
        for exit in [None, Some(false), Some(true)] {
            let mut cx = Cx::new(Box::new(|_, _| {}));
            let (mut c, rx) = stage_coordinator(&mut cx);
            let ui = cx.with_vm(|vm| {
                let value = script_eval!(vm,{mod.widgets.View {meeting_hub := mod.widgets.MeetingHubView {}}});
                WidgetRef::script_from_value(vm,value)
            });
            let base = "http://127.0.0.1:1";
            let meeting = agenda_meeting("32145067");
            let code = &meeting.meeting_code;
            c.intent = Some(Intent {
                base: base.into(),
                code: code.clone(),
                ..Default::default()
            });
            c.meeting = Some(meeting.clone());
            c.apply_agenda(&mut cx, &ui, base, vec![meeting.clone()]);
            let empty = ui.widget(&cx, ids!(meeting_hub.empty_card));
            assert!(!empty.is_empty() && !empty.visible());
            let actions: ActionsBuf = match exit {
                None => vec![Box::new(CallWindowAction::HangUp)],
                Some(end_for_all) => {
                    vec![Box::new(MeetUiAction::LeaveOrEndMeeting { end_for_all })]
                }
            };
            c.actions(&mut cx, &ui, &AppState::default(), &actions);
            assert!(matches!(
                rx.try_recv(),
                Ok(Signal::HostControl {
                    command: Control::EndMeetingForAll
                })
            ));
            assert!(c.agenda_retry.is_some() && c.surface.is_none() && empty.visible());
            assert_eq!(live_meeting_status(code), Some((MeetingStatus::Ended, 0)));
            c.apply_agenda(&mut cx, &ui, base, vec![meeting.clone()]);
            assert!(empty.visible());
            assert_eq!(live_meeting_status(code), Some((MeetingStatus::Ended, 0)));
            c.recently_ended
                .insert(code.clone(), Instant::now() - Duration::from_secs(4));
            c.apply_agenda(&mut cx, &ui, base, vec![meeting.clone()]);
            assert!(!empty.visible());
            let mut ended = meeting;
            ended.status = MeetingStatus::Ended;
            c.apply_agenda(&mut cx, &ui, base, vec![ended]);
            assert!(empty.visible());
        }
    }

    #[test]
    fn leaving_scheduled_personal_and_multi_peer_rooms_does_not_end_them() {
        for (prefix, scheduled, multiple) in [
            ("92145067", false, false),
            ("32145068", true, false),
            ("32145069", false, true),
        ] {
            let mut cx = Cx::new(Box::new(|_, _| {}));
            let (mut c, rx) = stage_coordinator(&mut cx);
            let mut meeting = agenda_meeting(prefix);
            if scheduled {
                meeting.scheduled_start_ms = Some(10);
            }
            if multiple {
                c.peers.push(participant("other"));
            }
            c.meeting = Some(meeting.clone());
            c.agenda.push(meeting);
            c.leave(&mut cx, &WidgetRef::empty());
            assert!(rx.try_recv().is_err() && c.recently_ended.is_empty());
            assert_eq!(c.agenda.len(), 1);
        }
    }

    #[test]
    fn hard_mute_host_claim_and_role_transfer_sync_the_private_controls() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (mut c, rx) = stage_coordinator(&mut cx);
        let stage = c.stage(&cx);
        c.media.flags[0] = true;
        let permission = |allow_self_unmute| Control::SetPeerUnmuteAllowed {
            peer_id: "me".into(),
            allow_self_unmute,
        };
        c.apply_host_control(&mut cx, permission(false));
        assert!(c.self_unmute_blocked && c.peers[0].unmute_blocked && c.peers[0].audio_muted);
        assert!(!c.media.flags[0]);
        meeting_action(&mut cx, &mut c, MeetUiAction::SetMicrophone(true));
        assert!(!c.media.flags[0]);
        c.apply_host_control(&mut cx, permission(true));
        assert!(!c.self_unmute_blocked && !c.peers[0].unmute_blocked && !c.media.flags[0]);
        c.media.flags[0] = true;
        c.apply_server_signal(
            &mut cx,
            ServerSignalMsg::PeerMediaUpdated {
                peer_id: "me".into(),
                audio_muted: true,
                unmute_blocked: true,
                video_muted: true,
                screen_sharing: false,
                hand_raised: false,
                speaking_level: 0.,
            },
        );
        assert!(c.self_unmute_blocked && !c.media.flags[0]);
        meeting_action(
            &mut cx,
            &mut c,
            MeetUiAction::ClaimHost {
                host_passcode: "006699".into(),
            },
        );
        assert!(
            rx.try_iter().any(
                |msg| matches!(msg,Signal::ClaimHost {host_passcode} if host_passcode=="006699")
            )
        );
        c.apply_server_signal(
            &mut cx,
            ServerSignalMsg::HostClaimResult {
                approved: false,
                host_passcode: None,
                reason: Some("too_many_attempts".into()),
            },
        );
        assert_eq!(
            stage.widget(&cx, ids!(toast_text)).text(),
            tr("Too many host passcode attempts. Try again later.")
        );
        assert!(!c.is_moderator());
        c.apply_server_signal(
            &mut cx,
            ServerSignalMsg::HostClaimResult {
                approved: true,
                host_passcode: Some("006699".into()),
                reason: None,
            },
        );
        assert_eq!(c.local_role, ParticipantRole::Host);
        assert!(!c.self_unmute_blocked && !c.peers[0].unmute_blocked);
        assert!(stage.widget(&cx, ids!(host_controls)).visible());
        assert!(stage.widget(&cx, ids!(host_pin)).text().ends_with("006699"));
        let role_update = |role| ServerSignalMsg::PeerRoleUpdated {
            peer_id: "me".into(),
            role,
        };
        c.apply_server_signal(&mut cx, role_update(ParticipantRole::CoHost));
        c.update_roster(vec![participant("me")]);
        assert_eq!(c.local_role, ParticipantRole::CoHost);
        assert_eq!(c.peers[0].role, ParticipantRole::CoHost);
        assert!(c.entered_host_passcode.is_none());
        assert!(stage.widget(&cx, ids!(host_pin)).text().is_empty());
        c.apply_server_signal(&mut cx, role_update(ParticipantRole::Host));
        assert_eq!(c.local_role, ParticipantRole::Host);
        assert_eq!(c.peers[0].role, ParticipantRole::Host);
    }

    #[test]
    fn returning_host_recovers_private_pin_without_putting_it_in_matrix() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (mut c, _rx) = stage_coordinator(&mut cx);
        let code = MeetingCode::from_prefix8("71098456").unwrap();
        let mut info: MeetingInfo = serde_json::from_value(serde_json::json!({
            "meeting_id":"private","meeting_code":code.digits(),"formatted_code":code.formatted(),
            "title":"Scheduled meeting","host_display_name":"Lin","status":"scheduled",
            "guest_join_policy":"passcode_direct","locked":false,"guest_screen_share_allowed":true,
            "has_passcode":true,"has_host_passcode":true,"passcode":"001234","host_passcode":"991100",
            "join_url":format!("https://meet.example.org/j/{}",code.digits()),
            "deep_link_url":"hagency://meet","participant_count":0
        })).unwrap();
        c.remember_meeting(&info);
        info.host_passcode = None;
        info.passcode = None;
        let clean = c.joined_meeting(info);
        let invite = MatrixMeetingInviteContent::from_meeting(&clean).unwrap();
        assert_eq!(invite.passcode.as_deref(), Some("001234"));
        assert!(clean.host_passcode.is_none());
        assert!(!serde_json::to_string(&invite).unwrap().contains("991100"));
        assert!(!invitation(&clean).contains("991100"));
        let mut me = participant("me");
        c.connected_controls(&clean, &me);
        assert_eq!(c.entered_host_passcode.as_deref(), Some("991100"));
        me.role = ParticipantRole::Member;
        c.connected_controls(&clean, &me);
        assert!(c.entered_host_passcode.is_none());
    }

    #[test]
    fn known_pins_validate_credentials_and_fill_cards_without_live_status() {
        let code = MeetingCode::from_prefix8("99884411").unwrap();
        let parsed = parse_known_pins(&format!(
            "{}:012345,broken:123456,{}:1234xy",
            code.formatted(),
            code.digits()
        ));
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[code.digits()], "012345");
        remember_passcode(code.digits(), Some("012345"));
        remember_passcode(code.digits(), Some("invalid"));
        assert_eq!(known_passcode(&code.formatted()).as_deref(), Some("012345"));
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let card = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let v = script_eval!(vm,{ mod.widgets.TimelineMeetingCard {} });
            WidgetRef::script_from_value(vm, v)
        });
        assert!(live_meeting_status(code.digits()).is_none());
        sync_live_card(&mut cx, &card, code.digits(), true);
        assert_eq!(card.widget(&cx, ids!(passcode_value)).text(), "012345");
    }

    #[tokio::test]
    async fn timeline_card_joins_the_stage_or_reopens_an_empty_pin_lobby_after_403() {
        for reject in [false, true] {
            let mut cx = Cx::new(Box::new(|_, _| {}));
            let ui = cx.with_vm(|vm| {
                makepad_widgets::script_mod(vm);
                crate::app::register_widgets(vm);
                let v=script_eval!(vm,{mod.widgets.View {call_window_host := mod.widgets.CallWindowHost{} meeting_hub := mod.widgets.MeetingHubView{} invite := mod.widgets.TimelineMeetingCard{}}});
                WidgetRef::script_from_value(vm,v)
            });
            let state = AppState::default();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let mut c = Coordinator {
                test_service: Some(base),
                agenda_account: Some((account_session::epoch(), state.logged_in)),
                ..Default::default()
            };
            let code = MeetingCode::from_prefix8("62143578").unwrap();
            let digits = code.digits().to_owned();
            let info = agenda_meeting("62143578");
            let card = ui.widget(&cx, ids!(invite));
            let hub = ui.widget(&cx, ids!(meeting_hub));
            hub.borrow_mut::<MeetingHubView>()
                .unwrap()
                .set_meetings(&mut cx, vec![info.clone()]);
            card.borrow_mut::<hagency_meet_ui::TimelineMeetingCard>()
                .unwrap()
                .set_invite(
                    &mut cx,
                    &MatrixMeetingInviteContent::from_meeting(&info).unwrap(),
                );
            let mock = tokio::spawn(async move {
                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                let info = serde_json::json!({
                    "meeting_id":"m","meeting_code":code.digits(),"formatted_code":code.formatted(),
                    "title":"Team","host_display_name":"Lin","status":"live","guest_join_policy":"passcode_direct",
                    "locked":false,"has_passcode":true,"guest_screen_share_allowed":true,
                    "join_url":"https://meet.example.org","deep_link_url":"hagency://meet","participant_count":2
                });
                let (status, reply) = if reject {
                    (
                        "403 Forbidden",
                        serde_json::json!({"code":"invalid_passcode"}),
                    )
                } else {
                    (
                        "200 OK",
                        serde_json::json!({"state":"joined","session_ticket":"ticket","ws_url":"ws://127.0.0.1:1/ws","ice_servers":[],"meeting":info,"self_participant":participant("me")}),
                    )
                };
                let body = join_reply(&listener, &code, "join-guest", status, reply).await;
                assert_eq!(body["passcode"], "015678");
                if reject {
                    let (mut conn, _) = listener.accept().await.unwrap();
                    let mut buf = [0u8; 2048];
                    let n = conn.read(&mut buf).await.unwrap();
                    assert!(
                        String::from_utf8_lossy(&buf[..n]).starts_with(&format!(
                            "GET /api/v1/meetings/{}/preview ",
                            code.digits()
                        ))
                    );
                    let data = info.to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
                        data.len()
                    );
                    conn.write_all(resp.as_bytes()).await.unwrap();
                }
            });
            let actions: ActionsBuf = vec![Box::new(MeetUiAction::JoinFromTimelineCard {
                meeting_code: digits.clone(),
                passcode: (!reject).then(|| "015678".to_string()),
                pwd_token: None,
            })];
            c.actions(&mut cx, &ui, &state, &actions);
            sync_live_card(&mut cx, &card, &digits, true);
            assert_eq!(card.widget(&cx, ids!(join)).text(), "正在加入…");
            assert_eq!(hub.widget(&cx, ids!(join_now)).text(), "正在入会…");
            let stage = c.stage(&cx);
            assert!(stage.widget(&cx, ids!(connecting_layer)).visible());
            assert!(
                !c.surface
                    .as_ref()
                    .unwrap()
                    .widget(&cx, ids!(preparation))
                    .visible()
            );
            tokio::time::timeout(Duration::from_secs(5), &mut c.job.as_mut().unwrap().task)
                .await
                .unwrap()
                .unwrap();
            mock.await.unwrap();
            c.event(&mut cx, &ui, &state, &Event::Signal);
            let page = c.surface.as_ref().unwrap();
            assert_eq!(page.widget(&cx, ids!(preparation)).visible(), reject);
            assert_eq!(page.widget(&cx, ids!(stage_container)).visible(), !reject);
            assert!(c.media.flags[0] && !c.media.flags[1]);
            if reject {
                assert!(
                    c.entered_passcode.is_none()
                        && page.widget(&cx, ids!(passcode)).text().is_empty()
                );
                assert!(page.check_box(&cx, ids!(audio_on)).active(&cx));
            } else {
                assert_eq!(known_passcode(&digits).as_deref(), Some("015678"));
                c.on_rtc_connected(&mut cx, &ui, info, participant("me"));
                assert!(c.stats.sampled_at.is_some());
                assert_eq!(c.rtc.as_ref().unwrap().network_quality().bars, 0);
                assert_eq!(stage.widget(&cx, ids!(net_status)).text(), "测速中");
            }
            sync_live_card(&mut cx, &card, &digits, false);
            assert!(c.joining_code.is_none());
            assert!(!stage.widget(&cx, ids!(connecting_layer)).visible());
            assert_eq!(card.widget(&cx, ids!(join)).text(), "立即加入");
            assert_eq!(hub.widget(&cx, ids!(join_now)).text(), "立即加入");
            c.close(&mut cx, &ui);
        }
    }

    #[test]
    fn host_controls_and_hand_raise_survive_rtc_roster_updates() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (tx, rx) = std::sync::mpsc::channel();
        let mut me = participant("me");
        me.role = ParticipantRole::Member;
        me.audio_muted = true;
        let mut roster = vec![participant("host"), me];
        let page = meeting_surface(&mut cx);
        let controls = page.widget(&cx, ids!(host_controls));
        assert!(!controls.is_empty() && !controls.visible());
        let mut c = Coordinator {
            surface: Some(page),
            connected: true,
            local: "me".into(),
            peers: roster.clone(),
            signal_sink: Some(tx),
            ..Default::default()
        };
        c.apply_host_control(
            &mut cx,
            Control::MuteAll {
                allow_self_unmute: false,
            },
        );
        assert!(c.self_unmute_blocked);
        assert!(matches!(
            rx.try_recv(),
            Ok(Signal::UpdateMediaState {
                audio_muted: true,
                ..
            })
        ));
        c.apply_host_control(
            &mut cx,
            Control::RequestUnmute {
                peer_id: "other".into(),
            },
        );
        assert!(c.self_unmute_blocked);
        c.apply_host_control(
            &mut cx,
            Control::RequestUnmute {
                peer_id: "me".into(),
            },
        );
        assert!(!c.self_unmute_blocked && !c.media.flags[0]);
        assert!(rx.try_recv().is_err());

        c.set_hand_raised(&mut cx, true);
        assert!(matches!(
            rx.try_recv(),
            Ok(Signal::RaiseHand { raised: true })
        ));
        assert!(c.hand_raised && c.peers[1].hand_raised && !c.peers[0].hand_raised);
        c.apply_host_control(
            &mut cx,
            Control::SetCoHost {
                peer_id: "me".into(),
                is_cohost: true,
            },
        );
        c.update_roster(roster.clone());
        assert!(controls.visible());
        assert!(c.is_moderator() && c.peers[1].hand_raised);
        assert_eq!(c.peers[1].role, ParticipantRole::CoHost);
        c.apply_host_control(
            &mut cx,
            Control::MuteAll {
                allow_self_unmute: false,
            },
        );
        assert!(rx.try_recv().is_err());
        c.apply_host_control(
            &mut cx,
            Control::SetCoHost {
                peer_id: "me".into(),
                is_cohost: false,
            },
        );
        roster[1].unmute_blocked = true;
        c.update_roster(roster);
        assert!(!controls.visible());
        assert!(!c.is_moderator() && c.self_unmute_blocked);
        assert_eq!(c.peers[1].role, ParticipantRole::Member);
        assert_eq!(c.peers[0].role, ParticipantRole::Host);
        c.set_hand_raised(&mut cx, false);
        assert!(matches!(
            rx.try_recv(),
            Ok(Signal::RaiseHand { raised: false })
        ));
        assert!(!c.hand_raised && !c.peers[1].hand_raised);
        c.set_hand_raised(&mut cx, true);
        c.leave(&mut cx, &WidgetRef::empty());
        assert!(!c.connected && !c.hand_raised && c.role_changes.is_empty());
    }

    #[test]
    fn host_revocation_stops_guest_sharing_and_clears_waiting_guests() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (tx, rx) = std::sync::mpsc::channel();
        let mut me = participant("me");
        me.role = ParticipantRole::Guest;
        me.screen_sharing = true;
        let mut c = Coordinator {
            connected: true,
            local: "me".into(),
            local_role: me.role,
            peers: vec![me],
            signal_sink: Some(tx),
            guest_screen_share_allowed: true,
            waiting: vec![
                ("1".into(), "A".into()),
                ("2".into(), "B".into()),
                ("3".into(), "C".into()),
            ],
            ..Default::default()
        };
        c.media.flags[2] = true;
        c.apply_host_control(&mut cx, Control::SetGuestScreenShare { allowed: false });
        assert!(!c.can_share_screen() && !c.media.flags[2] && !c.peers[0].screen_sharing);
        assert!(matches!(
            rx.try_recv(),
            Ok(Signal::UpdateMediaState {
                screen_sharing: false,
                ..
            })
        ));
        c.apply_host_control(&mut cx, Control::SetGuestScreenShare { allowed: true });
        assert!(c.can_share_screen() && !c.media.flags[2]);
        c.local_role = ParticipantRole::Member;
        c.media.flags[2] = true;
        c.apply_host_control(&mut cx, Control::SetGuestScreenShare { allowed: false });
        assert!(c.can_share_screen() && c.media.flags[2]);
        assert!(rx.try_recv().is_err());
        c.apply_host_control(
            &mut cx,
            Control::AdmitWaiting {
                wait_id: "1".into(),
            },
        );
        c.apply_host_control(
            &mut cx,
            Control::RejectWaiting {
                wait_id: "2".into(),
            },
        );
        assert_eq!(c.waiting, vec![("3".into(), "C".into())]);
        c.apply_host_control(&mut cx, Control::AdmitAllWaiting);
        assert!(c.waiting.is_empty());
    }

    #[test]
    fn local_meter_follows_capture_and_clears_on_mute_without_changing_remote_levels() {
        let mut c = Coordinator {
            local: "self".into(),
            peers: vec![participant("remote"), participant("self")],
            ..Default::default()
        };
        c.media.flags[0] = true;
        c.media
            .mic_level
            .store(0.61_f32.to_bits(), Ordering::Relaxed);
        assert!(c.sync_local_level());
        assert_eq!(c.peers[1].speaking_level, 0.61);
        assert!(!c.sync_local_level());
        c.peers[1].audio_muted = true;
        assert!(c.sync_local_level());
        assert_eq!(c.peers[1].speaking_level, 0.);
        assert_eq!(c.peers[0].speaking_level, 0.15);
    }

    #[test]
    fn lobby_badge_credentials_and_end_notice_follow_the_locale() {
        use crate::i18n::{Language, set_language};
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let page = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let value = script_eval!(vm,{mod.widgets.View{
                heading := mod.widgets.Label {}
                meeting_code_badge := mod.widgets.Label {visible:false}
                display_name := mod.widgets.TextInput {}
                passcode_group := mod.widgets.View {passcode := mod.widgets.TextInput {}}
            }});
            WidgetRef::script_from_value(vm, value)
        });
        let code = MeetingCode::from_prefix8("12345678").unwrap();
        let mut intent = Intent {
            code: code.digits().into(),
            token: Some("signed".into()),
            ..Default::default()
        };
        configure_lobby(&mut cx, &page, &intent, "Sync");
        let badge = page.widget(&cx, ids!(meeting_code_badge));
        assert!(badge.visible());
        assert_eq!(badge.text(), format!("Meeting ID: {code}"));
        assert!(!page.widget(&cx, ids!(passcode_group)).visible());
        assert!(!page.widget(&cx, ids!(passcode)).visible());
        assert_eq!(end_message("host_ended"), end_message("ended_by_host"));
        assert_eq!(end_message("closed"), "Meeting ended");
        set_language(&mut cx, Language::Chinese).unwrap();
        intent.token = None;
        configure_lobby(&mut cx, &page, &intent, "Sync");
        assert_eq!(badge.text(), format!("会议号：{code}"));
        assert!(page.widget(&cx, ids!(passcode_group)).visible());
        assert!(page.widget(&cx, ids!(passcode)).visible());
        assert_eq!(Create::quick("Lin", false, false).title, "Lin 的快速会议");
        assert_eq!(tr(end_message("ended_by_host")), "主持人已结束会议。");
        set_language(&mut cx, Language::English).unwrap();
    }

    #[tokio::test]
    async fn quick_meeting_creates_and_joins_in_one_job_with_invitation_and_camera_choice() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let code = MeetingCode::from_prefix8("12345678").unwrap();
        let server = tokio::spawn(async move {
            let info = serde_json::json!({
                "meeting_id":"m","meeting_code":code.digits(),"formatted_code":code.formatted(),
                "title":"Lin's Quick Meeting","host_user_id":null,"host_display_name":"Lin","passcode":"916623",
                "status":"live","guest_join_policy":"passcode_direct","locked":false,
                "guest_screen_share_allowed":false,"has_passcode":true,"pwd_token":"signed",
                "join_url":"https://meet.example.org","deep_link_url":"hagency://meet","participant_count":0
            });
            let request = join_reply(&listener, &code, "", "200 OK", info.clone()).await;
            assert!(
                request["title"]
                    .as_str()
                    .unwrap()
                    .ends_with(tr("'s Quick Meeting"))
            );
            assert!(request.get("openid_access_token").is_none());
            let reply = serde_json::json!({"state":"joined","session_ticket":"ticket","ws_url":"ws://127.0.0.1/ws","ice_servers":[],"meeting":info,"self_participant":participant("self")});
            let body = join_reply(&listener, &code, "join", "200 OK", reply).await;
            assert!(body.get("openid_access_token").is_none());
            assert_eq!(body["pwd_token"], "signed");
        });
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut c = Coordinator {
            test_service: Some(base),
            surface: Some(meeting_surface(&mut cx)),
            ..Default::default()
        };
        let actions: ActionsBuf = vec![Box::new(MeetUiAction::StartQuickMeeting {
            use_pmi: false,
            with_video: true,
        })];
        let ui = cx.with_vm(|vm| {
            let v =
                script_eval!(vm,{mod.widgets.View { meeting_hub := mod.widgets.MeetingHubView{} }});
            WidgetRef::script_from_value(vm, v)
        });
        c.actions(&mut cx, &ui, &AppState::default(), &actions);
        assert_eq!(ui.widget(&cx, ids!(meeting_hub.quick)).text(), "正在创建…");
        assert!(c.stage(&cx).widget(&cx, ids!(connecting_layer)).visible());
        assert_eq!(c.joining_code.as_deref(), Some("quick"));
        let reply = tokio::time::timeout(Duration::from_secs(5), &mut c.job.as_mut().unwrap().rx)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let Reply::Joined(JoinMeetingOutcome::Joined { .. }, Some(intent)) = reply else {
            panic!("expected direct join");
        };
        c.close(&mut cx, &ui);
        assert_eq!(ui.widget(&cx, ids!(meeting_hub.quick)).text(), "快速会议");
        assert!(intent.video && intent.created.is_some());
        assert_eq!(intent.pass.as_deref(), Some("916623"));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn expired_creation_token_retries_without_identity_only_for_disposable_rooms() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let code = MeetingCode::from_prefix8("12345678").unwrap();
        let mock = tokio::spawn(async move {
            let first = join_reply(
                &listener,
                &code,
                "",
                "401 Unauthorized",
                serde_json::json!({"code":"invalid_openid"}),
            )
            .await;
            assert_eq!(first["openid_access_token"], "stale");
            let retry=join_reply(&listener,&code,"","200 OK",serde_json::json!({
                "meeting_id":"m","meeting_code":code.digits(),"formatted_code":code.formatted(),"title":"Test",
                "host_display_name":"Lin","status":"live","guest_join_policy":"passcode_direct","locked":false,
                "guest_screen_share_allowed":true,"has_passcode":true,"pwd_token":"signed",
                "join_url":"https://meet.example.org","deep_link_url":"hagency://meet","participant_count":0
            })).await;
            assert!(retry.get("openid_access_token").is_none());
            let pmi = join_reply(
                &listener,
                &code,
                "",
                "401 Unauthorized",
                serde_json::json!({"code":"invalid_openid"}),
            )
            .await;
            assert_eq!(pmi["use_pmi"], true);
        });
        let api = MeetApiClient::new(&base).unwrap();
        let mut req = CreateMeetingRequest {
            title: "Test".into(),
            use_pmi: false,
            guest_join_policy: GuestJoinPolicy::PasscodeDirect,
            scheduled_start_ms: None,
            scheduled_end_ms: None,
            matrix_room_id: None,
            host_display_name: Some("Lin".into()),
            passcode: None,
            host_passcode: None,
            openid_access_token: Some("stale".into()),
        };
        assert!(
            create_with_fallback(&api, &mut req, None, &base)
                .await
                .is_ok()
        );
        req.use_pmi = true;
        req.openid_access_token = Some("stale".into());
        let err = create_with_fallback(&api, &mut req, None, &base)
            .await
            .unwrap_err();
        assert_eq!(ApiFailure::classify(&err), ApiFailure::Unauthorized);
        mock.await.unwrap();
    }

    #[tokio::test]
    async fn lan_guest_join_posts_only_the_display_name_and_invitation() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let code = MeetingCode::from_prefix8("12345678").unwrap();
        let intent = Intent {
            base,
            code: code.digits().into(),
            token: Some("test_token".into()),
            ..Default::default()
        };
        let server = tokio::spawn(async move {
            let reply = serde_json::json!({"state":"waiting","wait_id":"id","wait_ticket":"ticket","ws_url":"ws://127.0.0.1/ws","meeting_title":"Sample"});
            join_reply(&listener, &code, "join-guest", "200 OK", reply).await
        });
        let response = join(intent, "Guest".into()).await.unwrap();
        assert!(matches!(response, JoinMeetingOutcome::Waiting { .. }));
        assert_eq!(
            server.await.unwrap(),
            serde_json::json!({"display_name":"Guest","pwd_token":"test_token"})
        );
    }

    #[tokio::test]
    async fn only_rejected_openid_with_invitation_retries_and_guest_keeps_no_identity() {
        for (status, code, pass, token, retry) in [
            (
                "401 Unauthorized",
                "invalid_openid",
                Some("112233"),
                None,
                true,
            ),
            (
                "401 Unauthorized",
                "invalid_openid",
                None,
                Some("signed"),
                true,
            ),
            ("401 Unauthorized", "invalid_openid", None, None, false),
            (
                "403 Forbidden",
                "invalid_passcode",
                Some("112233"),
                None,
                false,
            ),
            (
                "503 Unavailable",
                "unavailable",
                Some("112233"),
                None,
                false,
            ),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let api =
                MeetApiClient::new(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
            let meeting = MeetingCode::from_prefix8("12345678").unwrap();
            let digits = meeting.digits().to_owned();
            let server = tokio::spawn(async move {
                let matrix = join_reply(
                    &listener,
                    &meeting,
                    "join",
                    status,
                    serde_json::json!({"code":code}),
                )
                .await;
                assert_eq!(matrix["openid_access_token"], "expired");
                if retry {
                    let guest = join_reply(
                        &listener,
                        &meeting,
                        "join-guest",
                        "403 Forbidden",
                        serde_json::json!({"code":"invalid_passcode"}),
                    )
                    .await;
                    assert_eq!(guest["display_name"], "Guest");
                    assert_eq!(guest["passcode"].as_str(), pass);
                    assert_eq!(guest["pwd_token"].as_str(), token);
                    assert_eq!(guest.as_object().unwrap().len(), 2);
                }
            });
            let error = join_with_credentials(
                &api,
                &digits,
                JoinMeetingRequest {
                    display_name: "Guest".into(),
                    openid_access_token: Some("expired".into()),
                    matrix_server_name: Some("example.org".into()),
                    device_id: Some("test-device".into()),
                    passcode: pass.map(str::to_owned),
                    pwd_token: token.map(str::to_owned),
                },
            )
            .await
            .unwrap_err();
            let expected = if retry || code == "invalid_passcode" {
                ApiFailure::Passcode
            } else if code == "invalid_openid" {
                ApiFailure::Unauthorized
            } else {
                ApiFailure::Other
            };
            assert_eq!(ApiFailure::classify(&error), expected, "{error}");
            server.await.unwrap();
        }
    }

    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    #[test]
    fn hub_share_starts_on_connect_and_stays_off_after_stop_and_reconnect() {
        use makepad_widgets::makepad_platform::screen_capture::deliver_capture_frame;
        use std::time::Duration;
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut media = Devices {
            // Exercise the app-only path without accessing a real screen.
            window_id: Some(789124),
            selected_source: Some(TargetKind::AppWindow),
            ..Default::default()
        };
        media.desktop = Some(Arc::new(hagency_rtc::desktop::DesktopMediaBackend::new(
            media.bridge.clone(),
        )));
        let mut coordinator = Coordinator {
            media,
            connected: true,
            local: "me".into(),
            peers: vec![participant("me")],
            auto_share: true,
            ..Default::default()
        };
        coordinator.media.on_connected();
        coordinator.start_requested_share(&mut cx);
        let media = &mut coordinator.media;
        assert!(media.flags[2] && media.publishing.load(Ordering::Acquire));
        assert!(media.desktop.as_ref().unwrap().capture_state()[2]);
        deliver_capture_frame(media.window_id, 128, 96, &vec![255; 128 * 96 * 4]);
        let start = Instant::now();
        let preview = loop {
            if let Some(frame) = media.bridge.pop_frame() {
                break frame;
            }
            assert!(
                start.elapsed() < Duration::from_secs(4),
                "no shared preview"
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(preview.is_screen_share && preview.valid_nv12());
        media.action(&mut cx, &MeetUiAction::SetScreenSharing(false));
        assert!(!media.flags[2] && media.capture.is_none());
        assert!(!coordinator.auto_share);
        coordinator.media.on_connected();
        coordinator.start_requested_share(&mut cx);
        assert!(!coordinator.media.flags[2]);
    }

    #[test]
    fn window_share_crops_odd_edges_without_mixing_rows() {
        let mut rgba = vec![0; 3 * 3 * 4];
        rgba[12..20].fill(255);
        let frame = desktop_screen_capture::to_nv12(&rgba, 3, 3, 12, [0, 1, 2], 4).unwrap();
        assert!(frame.valid_nv12() && frame.is_screen_share);
        assert_eq!((frame.width, frame.height, frame.pts_us), (2, 2, 4));
        assert!(frame.y_plane[0] < frame.y_plane[2]);
        assert_eq!(frame.y_plane[2], frame.y_plane[3]);
    }

    fn meeting_surface(cx: &mut Cx) -> WidgetRef {
        cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            vm.capture_errors();
            let value = script_eval!(vm,{mod.widgets.MeetSurface {}});
            let page = WidgetRef::script_from_value(vm, value);
            let errors = vm.take_errors();
            assert!(errors.is_empty(), "{errors:?}");
            page
        })
    }

    #[test]
    fn meeting_surface_contains_live_widgets_and_only_lobby_starts_visible() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let page = meeting_surface(&mut cx);
        assert!(
            page.widget(&cx, ids!(lobby))
                .borrow::<PreJoinLobbyView>()
                .is_some()
        );
        assert!(
            page.widget(&cx, ids!(stage))
                .borrow::<MeetingStageView>()
                .is_some()
        );
        assert!(
            page.widget(&cx, ids!(meeting_pip))
                .borrow::<MeetingMiniPipView>()
                .is_some()
        );
        assert!(page.widget(&cx, ids!(preparation)).visible());
        assert!(!page.widget(&cx, ids!(stage_container)).visible());
        assert!(!page.widget(&cx, ids!(pip_container)).visible());
    }

    #[test]
    fn native_window_reuses_the_stage_when_toggling_pip() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let ui = cx.with_vm(|vm|{
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let value=script_eval!(vm, {mod.widgets.View { call_window_host := mod.widgets.CallWindowHost {} }});
            WidgetRef::script_from_value(vm,value)
        });
        let page = host(&ui, &mut cx).open(&mut cx).unwrap();
        let stage = page.widget(&cx, ids!(stage));
        assert!(stage.borrow::<MeetingStageView>().is_some());
        let mut session = Coordinator {
            surface: Some(page.clone()),
            desktop: true,
            connected: true,
            ..Default::default()
        };
        for pip in [true, false] {
            session.compact(&mut cx, &ui, pip);
            assert!(page.widget(&cx, ids!(stage_container)).visible());
            assert!(!page.widget(&cx, ids!(pip_container)).visible());
            let mini = session.pip_view.as_ref().unwrap();
            assert!(mini.borrow::<MeetingMiniPipView>().is_some());
            assert_ne!(
                mini.widget_uid(),
                page.widget(&cx, ids!(meeting_pip)).widget_uid()
            );
            let floating = ui.widget(&cx, ids!(pip_window));
            #[cfg(target_os = "macos")]
            {
                use makepad_widgets::makepad_platform::{
                    MacosWindowKind, MacosWindowChrome, MacosWindowLevel,
                };
                let config = &cx.windows[floating.as_window().window_id().unwrap()].macos;
                assert_eq!(config.kind, MacosWindowKind::FloatingPanel);
                assert_eq!(config.chrome, MacosWindowChrome::Borderless);
                assert_eq!(config.level, MacosWindowLevel::Floating);
                assert!(
                    config.join_all_spaces && config.full_screen_auxiliary && !config.resizable
                );
            }
            assert_ne!(
                floating.as_window().window_id(),
                host(&ui, &mut cx)
                    .window_widget()
                    .unwrap()
                    .as_window()
                    .window_id()
            );
            assert_eq!(
                stage.widget_uid(),
                host(&ui, &mut cx)
                    .open(&mut cx)
                    .unwrap()
                    .widget(&cx, ids!(stage))
                    .widget_uid()
            );
        }
        host(&ui, &mut cx).close(&mut cx);
    }

    #[test]
    fn finalized_recordings_are_moved_without_overwriting_previous_takes() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("recordings");
        let code = MeetingCode::from_prefix8("12345678").unwrap();
        let input = tmp.path().join("capture.mp4");
        let mut paths = Vec::new();
        for data in [b"first".as_slice(), b"second".as_slice()] {
            std::fs::write(&input, data).unwrap();
            let dest = save_recording(&input, &dir, &code.formatted()).unwrap();
            assert!(!input.exists());
            assert_eq!(dest.parent(), Some(dir.as_path()));
            assert!(
                dest.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(&format!("Hagency-Meet-{}-", code.digits()))
            );
            assert_eq!(std::fs::read(&dest).unwrap(), data);
            paths.push(dest);
        }
        assert_ne!(paths[0], paths[1]);
        assert_eq!(std::fs::read(&paths[0]).unwrap(), b"first");
    }

    #[test]
    fn microphone_toggle_keeps_the_bound_device_and_close_waits() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let id = AudioDeviceId(id!(test_input));
        let mut devices = Devices {
            active: true,
            audio: Some(AudioDevicesEvent {
                descs: vec![AudioDeviceDesc {
                    device_id: id,
                    device_type: AudioDeviceType::Input,
                    is_default: true,
                    has_failed: false,
                    channel_count: 1,
                    name: "Built-in".into(),
                }],
            }),
            ..Default::default()
        };
        #[cfg(any(
            target_os = "macos",
            target_os = "windows",
            all(target_os = "linux", not(target_env = "ohos"))
        ))]
        {
            devices.desktop = Some(Arc::new(hagency_rtc::desktop::DesktopMediaBackend::new(
                devices.bridge.clone(),
            )));
        }
        let opened = Instant::now();
        devices.audio_opened_at = Some(opened);
        devices.bound_audio = [Some(id), None];
        for on in [true, false, true, false] {
            devices.action(&mut cx, &MeetUiAction::SetMicrophone(on));
            assert_eq!(devices.mic_enabled.load(Ordering::Acquire), on);
            assert_eq!(devices.desired_audio(), [Some(id), None]);
            assert_eq!(devices.audio_opened_at, Some(opened));
        }
        devices.close(&mut cx);
        assert!(!devices.mic_enabled.load(Ordering::Relaxed));
        assert!(devices.audio_timer.is_some());
        assert_eq!(devices.bound_audio[0], Some(id));
        devices.audio_opened_at = Some(opened - Duration::from_secs(1));
        devices.audio_devices(&mut cx);
        assert!(devices.audio_timer.is_none() && devices.bound_audio == [None; 2]);
    }

    #[tokio::test]
    async fn standalone_join_and_schedule_dialog_replace_an_unjoined_lobby() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let ui=cx.with_vm(|vm|{
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let v=script_eval!(vm,{mod.widgets.View {call_window_host := mod.widgets.CallWindowHost{}}});
            WidgetRef::script_from_value(vm,v)
        });
        let mut c = Coordinator {
            desktop: true,
            surface: host(&ui, &mut cx).open(&mut cx),
            ..Default::default()
        };
        assert!(c.prepare_entry(&mut cx, &ui));
        assert!(c.surface.is_none());
        let state = AppState::default();
        let actions: ActionsBuf = vec![Box::new(MeetUiAction::OpenJoinDialog {
            share_screen_immediately: true,
        })];
        c.actions(&mut cx, &ui, &state, &actions);
        let join = c.dialog.as_ref().unwrap().widget(&cx, ids!(join_dialog));
        assert!(join.visible() && join.borrow::<JoinMeetingDialogView>().is_some());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        c.test_service = Some(format!("http://{}", listener.local_addr().unwrap()));
        c.agenda_account = Some((account_session::epoch(), state.logged_in));
        let code = MeetingCode::from_prefix8("12345678").unwrap();
        let digits = code.digits().to_owned();
        let mock = tokio::spawn(async move {
            let req = join_reply(
                &listener,
                &code,
                "join-guest",
                "403 Forbidden",
                serde_json::json!({"code":"invalid_passcode"}),
            )
            .await;
            assert_eq!(req["display_name"], "Alice");
            assert_eq!(req["passcode"], "916623");
        });
        let actions: ActionsBuf = vec![Box::new(MeetUiAction::JoinDirect {
            meeting_code: digits,
            display_name: "Alice".into(),
            passcode: Some("916623".into()),
            connect_audio: false,
            microphone: true,
            camera: false,
            share_screen_immediately: true,
        })];
        c.actions(&mut cx, &ui, &state, &actions);
        assert!(!c.media.connect_audio);
        assert_eq!(c.entered_passcode.as_deref(), Some("916623"));
        tokio::time::timeout(Duration::from_secs(5), &mut c.job.as_mut().unwrap().task)
            .await
            .unwrap()
            .unwrap();
        mock.await.unwrap();
        c.event(&mut cx, &ui, &state, &Event::Signal);
        assert!(c.dialog.is_some());
        assert_eq!(
            join.widget(&cx, ids!(error_note)).text(),
            tr("Incorrect meeting passcode.")
        );
        let actions: ActionsBuf = vec![Box::new(MeetUiAction::ScheduleMeetingRequested)];
        c.actions(&mut cx, &ui, &state, &actions);
        assert!(
            c.dialog
                .as_ref()
                .unwrap()
                .widget(&cx, ids!(schedule_dialog))
                .visible()
        );
        c.close_dialog(&mut cx, &ui);
        assert!(c.dialog.is_none());
    }

    #[test]
    fn takeover_waits_for_permission_before_starting_capture() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (tx, rx) = std::sync::mpsc::channel();
        let mut peer = participant("other");
        peer.screen_sharing = true;
        let mut c = Coordinator {
            connected: true,
            signal_sink: Some(tx),
            local: "me".into(),
            peers: vec![peer],
            ..Default::default()
        };
        c.request_share(&mut cx, Some("app".into()));
        assert!(matches!(rx.try_recv(), Ok(Signal::RequestScreenShare)));
        assert_eq!(c.pending_share_source, Some(Some("app".into())));
        assert!(!c.media.flags[2]);
        c.share_result(&mut cx, false, None);
        assert!(c.pending_share_source.is_none() && !c.media.flags[2]);
        c.sync_share_request(&mut cx, Some(("id".into(), "Lin".into())));
        let actions: ActionsBuf = vec![Box::new(MeetUiAction::RespondScreenShareTakeover {
            request_id: "id".into(),
            approved: true,
        })];
        c.actions(&mut cx, &WidgetRef::empty(), &AppState::default(), &actions);
        assert!(matches!(
            rx.try_recv(),
            Ok(Signal::RespondScreenShareRequest { approved: true, .. })
        ));
        assert!(c.share_request.is_none());
    }

    #[test]
    fn live_invite_and_elapsed_use_the_server_snapshot() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let code = MeetingCode::from_prefix8("89114293").unwrap();
        let info:MeetingInfo=serde_json::from_value(serde_json::json!({
            "meeting_id":"m","meeting_code":code.digits(),"formatted_code":code.formatted(),"title":"Test",
            "host_display_name":"Lin","status":"live","guest_join_policy":"passcode_direct","locked":false,
            "guest_screen_share_allowed":true,"has_passcode":true,"pwd_token":"secret",
            "join_url":format!("https://meet.example.org/j/{}?pwd=secret",code.digits()),
            "deep_link_url":"hagency://meet?pwd=secret","participant_count":3,
            "live_started_at_ms":1000,"server_now_ms":121000
        })).unwrap();
        let clean = clean_meeting(info, Some("916623"));
        assert_eq!(clean.passcode.as_deref(), Some("916623"));
        assert!(clean.pwd_token.is_none() && !invitation(&clean).contains("secret"));
        assert!(invitation(&clean).contains("916623"));
        let mut c = Coordinator {
            surface: Some(meeting_surface(&mut cx)),
            meeting: Some(clean),
            received_ms: now_unix_ms(),
            ..Default::default()
        };
        c.clock(&mut cx);
        assert_eq!(c.elapsed, Some(120));
        update_live(&mut cx, code.digits(), MeetingStatus::Live, 3);
        assert_eq!(
            live_meeting_status(&code.formatted()),
            Some((MeetingStatus::Live, 3))
        );
        update_live(&mut cx, code.digits(), MeetingStatus::Ended, 0);
        assert_eq!(
            live_meeting_status(code.digits()),
            Some((MeetingStatus::Ended, 0))
        );
    }

    #[test]
    fn stride_padded_camera_frame_reaches_nv12_preview() {
        use makepad_widgets::makepad_platform::video::{CameraFrameLayout, CameraFramePlaneRef};
        let mut frame = CameraFrameRef::empty();
        frame.width = 2;
        frame.height = 2;
        frame.plane_count = 2;
        frame.layout = CameraFrameLayout::NV12;
        frame.planes[0] = CameraFramePlaneRef {
            bytes: &[1, 2, 0, 0, 3, 4, 0, 0],
            row_stride: 4,
            pixel_stride: 1,
        };
        frame.planes[1] = CameraFramePlaneRef {
            bytes: &[120, 150, 0, 0],
            row_stride: 4,
            pixel_stride: 2,
        };
        let frame = frame_nv12(frame, "local".into(), false).unwrap();
        assert_eq!(frame.y_plane, [1, 2, 3, 4]);
        assert_eq!(frame.uv_plane, [120, 150]);
        assert!(frame.valid_nv12());
    }
}
