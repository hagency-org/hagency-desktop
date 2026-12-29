//! Account-scoped meeting workflow. Native callbacks and HTTP tasks never
//! borrow widgets. Only the UI event loop changes the meeting surface.
pub use super::desktop_screen_capture::{
    NativeCaptureTarget, TargetKind, screen_share_sources, screen_share_sources_with_thumbnails,
};
use super::desktop_screen_capture::{CaptureTier, ScreenCaptureProfile};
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
    ScreenShareQualityMode, ScreenShareQualityTier, ScreenShareSource, MeetingStageView,
    PreJoinLobbyView, JoinMeetingDialogView, ScheduleMeetingDialogView,
};
use hagency_rtc::{
    DecodedVideoFrame, MeetApiClient, PlatformMediaBackend, ResolvedMeetRegion, RtcClientEvent,
    RtcSessionController,
    media::{MediaBridge, VideoAccessUnit},
    rtp_h264::{parse_idr_pps_id, parse_pps_ids, parse_sps_id},
};
use makepad_widgets::{*, screen_cap::ScreenCapAction};
#[cfg(any(
    test,
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", not(target_env = "ohos"))
))]
use makepad_widgets::makepad_platform::audio::{AudioInfo, AudioBuffer};
use matrix_sdk::{Client, ruma::OwnedRoomId};
use std::{
    collections::{HashMap, HashSet, VecDeque},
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
use hagency_meet_ui::{UiAgentTaskProposal, UiPersonalAgentOption};

impl Coordinator {
    fn load_personal_agents(&mut self, cx: &mut Cx, state: &AppState) {
        // The registry is ordered by Matrix ID. Compare borrowed names on the
        // common event path so an unchanged roster costs no allocations.
        let registry = &state.agent_access.agent_registry;
        let entries = || {
            registry.agents().map(|(id, entry)| {
                let name = entry
                    .display_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| id.localpart());
                (id.as_str(), name)
            })
        };
        if registry.len() == self.personal_agents.len()
            && entries().eq(self
                .personal_agents
                .iter()
                .map(|a| (a.id.as_str(), a.name.as_str())))
        {
            return;
        }
        let previous = self.active_agents();
        self.personal_agents = entries()
            .map(|(id, name)| UiPersonalAgentOption {
                id: id.to_owned(),
                name: name.to_owned(),
                active: self.personal_agents.iter().any(|a| a.active && a.id == id),
            })
            .collect();
        if self.active_agents() != previous {
            self.publish_agents(cx);
        } else {
            self.refresh_controls(cx);
        }
    }

    fn active_agents(&self) -> Vec<String> {
        let names: Vec<_> = self
            .personal_agents
            .iter()
            .filter(|a| a.active)
            .map(|a| a.name.clone())
            .collect();
        hagency_meet_proto::sanitize_personal_agents(&names)
    }

    fn publish_agents(&mut self, cx: &mut Cx) {
        let agents = self.active_agents();
        if agents.is_empty() && self.media.bridge.audio.is_whisper_mode() {
            // Losing the final recipient is a cancellation. Mute before
            // changing routes so even a previously live mic stays private.
            self.media.action(cx, &MeetUiAction::SetMicrophone(false));
            self.set_private_whisper(cx, false);
            self.toast(cx, tr("Select an agent"), PopupKind::Warning);
        }
        if let Some(me) = self.peers.iter_mut().find(|p| p.peer_id == self.local) {
            me.personal_agent_count = agents.len() as u8;
            me.personal_agents.clone_from(&agents);
        }
        if self.connected {
            self.send(Signal::UpdatePersonalAgents { agents });
        }
        self.refresh_controls(cx);
    }

    fn sync_whisper(&self, cx: &mut Cx, stage: &mut MeetingStageView) {
        let audio = &self.media.bridge.audio;
        stage.set_private_whisper(
            cx,
            audio.is_whisper_mode(),
            perceptual_mic_level(audio.whisper_rms()),
            self.personal_agents.iter().filter(|a| a.active).count(),
        );
    }

    fn set_private_whisper(&mut self, cx: &mut Cx, on: bool) {
        if on && self.active_agents().is_empty() {
            let message = if self.personal_agents.is_empty() {
                tr("No active Agents owned by you are available.")
            } else {
                tr("Select an agent")
            };
            self.toast(cx, message, PopupKind::Warning);
            self.refresh_controls(cx);
            return;
        }
        if self.media.bridge.audio.is_whisper_mode() == on {
            return;
        }
        #[cfg(target_os = "macos")]
        if on && !self.media.authorize(cx, Permission::AudioInput) {
            // Granting a private request must never turn on the public mic.
            self.media.pending_mic_enable = false;
            let message = self
                .media
                .device_warning
                .take()
                .unwrap_or_else(|| access_warning(Permission::AudioInput, false));
            self.toast(cx, message, PopupKind::Warning);
            self.refresh_controls(cx);
            return;
        }
        // Isolate the public queue before enabling capture. AudioIo also
        // discards 150 ms on return to exclude the last private syllables.
        self.media.bridge.audio.set_whisper_mode(on);
        if DESKTOP {
            self.media.audio_devices(cx);
            if on {
                self.media.recover_input(cx, true, mic_clock_ms());
            }
        } else if self
            .media
            .backend()
            .set_microphone_muted(!on && !self.media.flags[0])
            .is_err()
        {
            self.media.bridge.audio.set_whisper_mode(false);
            self.toast(cx, tr("Meeting device unavailable"), PopupKind::Warning);
        }
        self.media_state(cx);
        if !on {
            let pcm = self.media.bridge.audio.take_whisper_pcm_16k();
            if !self.active_agents().is_empty() {
                self.private_insight(cx, &pcm);
            }
        }
    }

    fn private_insight(&mut self, cx: &mut Cx, pcm: &[i16]) {
        if pcm.len() < 4000 {
            return;
        }
        let seconds = pcm.len() as f32 / 16000.;
        let rms = (pcm
            .iter()
            .map(|&s| (s as f32 / 32768.).powi(2))
            .sum::<f32>()
            / pcm.len() as f32)
            .sqrt();
        if rms <= 0.0015 {
            return;
        }
        // Offline advice uses only existing meeting context. Never put PCM,
        // a transcript or private metadata into shared advisor memory/chat.
        let names = self.active_agents().join(", ");
        let Some(advisor) = &mut self.advisor else {
            return;
        };
        let request = AdvisorRequest::GiveOpinion {
            requester_name: display_name(),
            custom_prompt: None,
            include_screen_context: false,
        };
        if let Some(Ok(reply)) = advisor.request(request).now_or_never()
            && let Some(mut stage) = self.stage(cx).borrow_mut::<MeetingStageView>()
        {
            let title = format!(
                "🔒 {} ({seconds:.1}s · {})",
                tr("Private voice"),
                tr("Other participants could not hear this")
            );
            let body = format!(
                "{} {}\n\n{}",
                names,
                tr("Offline advice uses meeting context. Voice was not transcribed."),
                reply.detailed_markdown
            );
            stage.push_advisor_reply(cx, &title, &body, true);
        }
    }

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
                self.sync_screen_context();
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
        self.sync_screen_context();
        self.sync_advisor(cx);
    }
}

impl Coordinator {
    fn sync_screen_context(&mut self) {
        let presenter = self
            .peers
            .iter()
            .find(|p| p.screen_sharing && (p.peer_id != self.local || self.media.flags[2]))
            .map(|p| (p.peer_id.clone(), p.display_name.clone()))
            .or_else(|| self.media.flags[2].then(|| (self.local.clone(), display_name())));
        let title = self
            .meeting
            .as_ref()
            .map(|m| m.title.clone())
            .unwrap_or_default();
        if let Some(agent) = self.advisor.as_mut() {
            let (w, h) = self.stats.dimensions;
            agent.set_screen_context(presenter.as_ref().map(|(_, name)| ScreenContextHint {
                presenter_name: name.clone(),
                title_or_ocr_summary: title,
                width: w,
                height: h,
            }));
        }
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
static KNOWN_PASSCODES: LazyLock<Mutex<Passcodes>> =
    LazyLock::new(|| Mutex::new(Passcodes::load()));

const MAX_PASSCODES: usize = 256;

#[derive(serde::Serialize, serde::Deserialize)]
struct SavedPasscode {
    account: Option<String>,
    code: String,
    pin: String,
}

// Oldest first. The file is shared by local accounts, not their credentials.
// Environment hints are memory-only until a successful admission.
struct Passcodes {
    live_account: bool,
    path: Option<PathBuf>,
    account: Option<String>,
    saved: VecDeque<SavedPasscode>,
    hints: HashMap<String, String>,
}

impl Passcodes {
    fn load() -> Self {
        #[cfg(not(test))]
        let path = Some(crate::app_data_dir().join("meeting_passcodes.json"));
        #[cfg(test)]
        let path = None;
        let mut pins = Self::read(
            path,
            None,
            &std::env::var("HAGENCY_MEET_KNOWN_PINS").unwrap_or_default(),
        );
        pins.live_account = true;
        pins.refresh_account();
        pins
    }

    // Startup can touch this cache before Matrix has restored a session.
    fn refresh_account(&mut self) {
        if self.live_account {
            self.account = crate::sliding_sync::current_user_id().map(|id| id.to_string());
        }
    }

    fn read(path: Option<PathBuf>, account: Option<String>, hints: &str) -> Self {
        let mut saved: VecDeque<SavedPasscode> = path
            .as_ref()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        saved.retain(|entry| {
            validate_passcode(&entry.pin)
                && MeetingCode::parse(&entry.code).is_ok_and(|code| code.digits() == entry.code)
        });
        saved.drain(..saved.len().saturating_sub(MAX_PASSCODES));
        Self {
            live_account: false,
            path,
            account,
            saved,
            hints: parse_known_pins(hints),
        }
    }

    fn lookup(&self, account: Option<&str>, code: &str) -> Option<&str> {
        self.saved
            .iter()
            .rev()
            .find(|p| p.account.as_deref() == account && p.code == code)
            .map(|p| p.pin.as_str())
    }

    fn get(&self, code: &str) -> Option<&str> {
        self.lookup(self.account.as_deref(), code)
            .or_else(|| self.account.as_ref().and_then(|_| self.lookup(None, code)))
            .or_else(|| self.hints.get(code).map(String::as_str))
    }

    fn update(&mut self, code: &str, pin: Option<&str>) {
        self.hints.remove(code);
        // A verified guest fallback must become an account-specific entry.
        // A rejected PIN must not immediately reappear from the guest cache.
        if pin.is_some() && self.lookup(self.account.as_deref(), code) == pin {
            return;
        }
        let before = self.saved.len();
        self.saved.retain(|p| {
            p.code != code || (p.account != self.account && (pin.is_some() || p.account.is_some()))
        });
        if pin.is_none() && self.saved.len() == before {
            return;
        }
        if let Some(pin) = pin {
            if self.saved.len() == MAX_PASSCODES {
                self.saved.pop_front();
            }
            self.saved.push_back(SavedPasscode {
                account: self.account.clone(),
                code: code.to_owned(),
                pin: pin.to_owned(),
            });
        }
        if let Some(path) = &self.path
            && let Err(error) = self.save(path)
        {
            tracing::warn!("Could not save meeting passcodes: {error}");
        }
    }

    fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        use std::io::Write;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
        let mut options = std::fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        let result = (|| {
            file.write_all(&serde_json::to_vec(&self.saved)?)?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&tmp, path)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(tmp);
        }
        result
    }
}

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
    {
        pins.refresh_account();
        pins.update(code.digits(), Some(pin));
    }
}

fn forget_passcode(code: &str) {
    if let Ok(code) = MeetingCode::parse(code)
        && let Ok(mut pins) = KNOWN_PASSCODES.lock()
    {
        pins.refresh_account();
        pins.update(code.digits(), None);
    }
}

fn known_passcode(code: &str) -> Option<String> {
    let code = MeetingCode::parse(code).ok()?;
    let mut pins = KNOWN_PASSCODES.lock().ok()?;
    pins.refresh_account();
    pins.get(code.digits()).map(str::to_owned)
}

pub(super) fn fill_remembered_passcode(cx: &mut Cx, join: &WidgetRef) {
    if let Some(mut form) = join.borrow_mut::<JoinMeetingDialogView>()
        && let Some(code) = form.typed_meeting_code(cx)
        && let Some(pin) = known_passcode(code.digits())
    {
        form.set_remembered_passcode(cx, &code, &pin);
    }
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

struct CardBinding {
    card: makepad_widgets::widget::WidgetWeakRef,
    code: String,
    status: Option<LiveStatus>,
    cached_pin: bool,
}

// Several cards can show the same meeting. Only undo PINs we supplied,
// never a PIN embedded in the invite that set_invite just bound.
fn sync_card_status(cx: &mut Cx, card: &WidgetRef, code: &str, rebound: bool) {
    thread_local! {
        static LAST: std::cell::RefCell<HashMap<WidgetUid, CardBinding>> = Default::default();
    }
    let pin = known_passcode(code);
    let status = live_meeting_status(code);
    LAST.with_borrow_mut(|cache| {
        let uid = card.widget_uid();
        if cache.len() > 2048 && !cache.contains_key(&uid) {
            cache.retain(|_, binding| binding.card.upgrade().is_some());
        }
        if rebound {
            cache.remove(&uid);
        }
        let binding = cache.entry(uid).or_insert_with(|| CardBinding {
            card: card.downgrade(),
            code: code.to_owned(),
            status: None,
            cached_pin: false,
        });
        if binding.code != code {
            binding.code = code.to_owned();
            binding.status = None;
        }
        let sync_pin =
            binding.cached_pin || (pin.is_some() && !card.widget(cx, ids!(passcode_row)).visible());
        if let Some(mut view) = card.borrow_mut::<hagency_meet_ui::TimelineMeetingCard>() {
            if sync_pin {
                view.set_known_passcode(cx, pin.as_deref());
                binding.cached_pin = pin.is_some();
            }
            // set_live_status requests a redraw even for unchanged values.
            if let Some(status) = status
                && binding.status != Some(status)
            {
                view.set_live_status(cx, status.0, status.1);
                binding.status = Some(status);
            }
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
    info.passcode = if info.has_passcode {
        info.passcode
            .filter(|pin| validate_passcode(pin))
            .or_else(|| pass.filter(|pin| validate_passcode(pin)).map(str::to_owned))
            .or_else(|| known_passcode(&info.meeting_code))
    } else {
        None
    };
    // Never publish the resolved edge (potentially a raw address) to attendees.
    let base = call_link::override_base().unwrap_or_else(|| DEFAULT_FALLBACK_CALL_BASE.to_owned());
    info.join_url = format!("{base}/j/{}", info.meeting_code);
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
    match json.get("type")?.as_str()? {
        MATRIX_MEETING_INVITE_EVENT => MatrixMeetingInviteContent::parse(raw),
        "m.room.message" if json["content"]["msgtype"] == "m.text" => {
            MatrixMeetingInviteContent::parse(
                &json["content"]
                    .get(MATRIX_MEETING_INVITE_EVENT)?
                    .to_string(),
            )
        }
        _ => None,
    }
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
    requires_passcode: bool,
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
    // Hosts and token holders can be admitted without proving the typed PIN.
    // Replace the submission before building any reusable invite or stage state.
    fn admit(&mut self, meeting: &MeetingInfo, role: ParticipantRole) {
        self.requires_passcode = meeting.has_passcode;
        if !meeting.has_passcode {
            forget_passcode(&self.code);
            self.pass = None;
        } else {
            let verified = meeting
                .passcode
                .as_deref()
                .or_else(|| self.created.as_ref()?.passcode.as_deref())
                .or_else(|| {
                    if role != ParticipantRole::Host && self.token.is_none() {
                        self.pass.as_deref()
                    } else {
                        None
                    }
                })
                .filter(|pin| validate_passcode(pin));
            if let Some(pin) = verified {
                remember_passcode(&self.code, Some(pin));
            }
            self.pass = verified
                .map(str::to_owned)
                .or_else(|| known_passcode(&self.code));
        }
        if let Some(created) = &mut self.created {
            created.has_passcode = meeting.has_passcode;
            created.passcode = self.pass.clone();
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        let parsed = parse_invite_from_text(raw.trim());
        let code = parsed
            .meeting_code
            .or_else(|| MeetingCode::parse(raw.trim()).ok())?;
        Some(Self {
            code: code.digits().into(),
            pass: parsed.passcode.or_else(|| known_passcode(code.digits())),
            token: parsed.pwd_token,
            microphone: true,
            ..Default::default()
        })
    }
    fn from_info(info: MeetingInfo) -> Self {
        Self {
            code: info.meeting_code.clone(),
            requires_passcode: info.has_passcode,
            pass: if info.has_passcode {
                info.passcode
                    .clone()
                    .or_else(|| known_passcode(&info.meeting_code))
            } else {
                None
            },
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

const REGION_CACHE_TTL: Duration = Duration::from_secs(300);

static REGION_CACHE: LazyLock<Mutex<HashMap<(u64, String), (Instant, ResolvedMeetRegion)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

async fn regional_api(entry: &str) -> Result<(MeetApiClient, String), String> {
    if !entry.starts_with("https://") {
        return Ok((MeetApiClient::new(entry)?, entry.to_owned()));
    }
    let key = (account_session::epoch(), entry.to_owned());
    let cached = REGION_CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .filter(|(at, _)| at.elapsed() < REGION_CACHE_TTL)
        .map(|(_, region)| region.clone());
    let region = match cached {
        Some(region) => region,
        None => {
            let resolved = MeetApiClient::resolve_region(entry).await?;
            let mut cache = REGION_CACHE.lock().unwrap_or_else(|e| e.into_inner());
            cache.retain(|(ep, _), (at, _)| {
                *ep == key.0 && at.elapsed() < REGION_CACHE_TTL
            });
            cache.insert(key, (Instant::now(), resolved.clone()));
            resolved
        }
    };
    let badge = match region
        .node_label
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.eq_ignore_ascii_case("default"))
    {
        Some(label) => format!("{} · {label}", region.canonical_base_url),
        None => region.canonical_base_url.clone(),
    };
    Ok((MeetApiClient::from_resolved(&region)?, badge))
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

async fn join_or_preview(mut intent: Intent, name: String) -> Result<Reply, String> {
    if intent.requires_passcode && intent.pass.is_none() && intent.token.is_none() {
        return preview(intent).await;
    }
    match join(intent.clone(), name).await {
        Ok(outcome) => Ok(Reply::Joined(outcome, Some(intent))),
        Err(error) if ApiFailure::classify(&error) == ApiFailure::Passcode => {
            intent.pass = None;
            intent.token = None;
            intent.created = None;
            preview(intent).await
        }
        Err(error) => Err(error),
    }
}

async fn join(intent: Intent, name: String) -> Result<JoinMeetingOutcome, String> {
    let code = intent.code.clone();
    let result = submit_join(intent, name).await;
    // Evict before a preview retry can pick up the rejected credential.
    if matches!(&result, Err(e) if ApiFailure::classify(e) == ApiFailure::Passcode) {
        forget_passcode(&code);
    }
    result
}

async fn submit_join(intent: Intent, name: String) -> Result<JoinMeetingOutcome, String> {
    let (api, _) = regional_api(&intent.base).await?;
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
            resume_ticket: None,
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
    let Some(mut content) = MatrixMeetingInviteContent::from_meeting(meeting) else {
        notice("Meeting invitation could not be sent", PopupKind::Error);
        return;
    };
    content.body = text;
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
    let (api, _) = regional_api(&intent.base).await?;
    let preview = api
        .preview_meeting(&intent.code)
        .await?;
    intent.requires_passcode = preview.has_passcode;
    if !intent.requires_passcode {
        forget_passcode(&intent.code);
        intent.pass = None;
    } else if intent.pass.is_none() {
        intent.pass = known_passcode(&intent.code);
    }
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
        let (api, _) = regional_api(&base).await?;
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
        remember_passcode(&info.meeting_code, info.passcode.as_deref());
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

struct SourcePreviews {
    ticket: u64,
    receiver: oneshot::Receiver<Vec<NativeCaptureTarget>>,
}

#[derive(Default)]
struct ScreenQualityController {
    mode: ScreenShareQualityMode,
    profile: ScreenCaptureProfile,
    candidate: Option<ScreenShareQualityTier>,
    consecutive: u8,
    switched: Option<Instant>,
}

impl ScreenQualityController {
    fn set_mode(&mut self, mode: ScreenShareQualityMode) {
        self.mode = mode;
        self.candidate = None;
        self.consecutive = 0;
        self.switched = None;
        self.profile.set(match mode {
            ScreenShareQualityMode::Auto | ScreenShareQualityMode::Fhd1080p60 => {
                ScreenShareQualityTier::Fhd1080p60
            }
            ScreenShareQualityMode::Ultra2K => ScreenShareQualityTier::Ultra2K,
            ScreenShareQualityMode::Hd720p30 => ScreenShareQualityTier::Hd720p30,
        });
    }

    fn reset_share(&mut self) {
        // Detach an old worker before clearing its hardware ceiling.
        self.profile = ScreenCaptureProfile::default();
        self.set_mode(self.mode);
    }

    fn sample(
        &mut self,
        now: Instant,
        q: &hagency_meet_ui::UiNetworkQuality,
        uplink_bps: Option<u64>,
    ) {
        use ScreenShareQualityTier::*;
        if self.mode != ScreenShareQualityMode::Auto {
            return;
        }
        let tier = self.profile.tier();
        let rtt = q.rtt_ms;
        let loss = q.loss_up_pct.max(q.loss_down_pct);
        // Static slides may send very little. Only an actual RTC bandwidth
        // estimate can impose a capacity ceiling, never the traffic counter.
        let severe = matches!(q.bars, 1..=2)
            || rtt.is_some_and(|ms| ms > 180)
            || loss > 3.
            || uplink_bps.is_some_and(|bps| bps < 3_000_000);
        let moderate = q.bars == 3
            || rtt.is_some_and(|ms| ms > 95)
            || loss > 1.2
            || uplink_bps.is_some_and(|bps| bps < 8_500_000);
        let initial = self.switched.is_none();
        let (target, samples, cooldown) = if tier != Hd720p30 && severe {
            (Hd720p30, 2, 3)
        } else if tier == Ultra2K && moderate {
            (Fhd1080p60, 2, 3)
        } else if tier == Hd720p30
            && !severe
            && q.bars >= 3
            && rtt.is_some_and(|ms| ms <= 140)
            && loss < 2.
        {
            (Fhd1080p60, 6, 6)
        } else if tier == Fhd1080p60
            && !moderate
            && q.bars == 4
            && initial
            && rtt.is_some_and(|ms| ms <= 80)
            && loss < 1.
        {
            (Ultra2K, 5, 0)
        } else if tier == Fhd1080p60
            && !moderate
            && q.bars == 4
            && rtt.is_some_and(|ms| ms <= 75)
            && loss < 0.8
        {
            (Ultra2K, 6, 6)
        } else {
            self.candidate = None;
            self.consecutive = 0;
            return;
        };
        if self.candidate != Some(target) {
            self.candidate = Some(target);
            self.consecutive = 0;
        }
        self.consecutive = self.consecutive.saturating_add(1);
        if self.consecutive >= samples
            && self.switched.is_none_or(|last| {
                now.saturating_duration_since(last) >= Duration::from_secs(cooldown)
            })
        {
            self.profile.set(target);
            if self.profile.tier() != tier {
                self.switched = Some(now);
            }
            self.candidate = None;
            self.consecutive = 0;
        }
    }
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
    personal_agents: Vec<UiPersonalAgentOption>,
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
    auto_pip_for_share: bool,
    active_share_target: Option<TargetKind>,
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
    picker_open: bool,
    source_previews: Option<SourcePreviews>,
    #[cfg(test)]
    test_preview_queue: Option<std::sync::mpsc::Sender<oneshot::Sender<Vec<NativeCaptureTarget>>>>,
    displayed_quality: Option<(ScreenShareQualityMode, ScreenShareQualityTier)>,
    preview_generation: Arc<AtomicU64>,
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
    set_passcode_visible(
        cx,
        page,
        intent.requires_passcode && intent.token.is_none() && intent.pass.is_none(),
    );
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
            if page.widget(cx, ids!(stage_container)).visible() {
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
            dialog.set_screen_share_audio(cx, self.media.share_audio);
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
            let (api, badge) = regional_api(&base).await?;
            let items = api.list_meetings().await?;
            Ok(Reply::List(badge, items))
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
        self.agenda = meetings
            .into_iter()
            .map(|meeting| clean_meeting(meeting, None))
            .collect();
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
        // During HTTP admission keep feedback on the initiating surface.
        // Do not create a native window or change the lobby canvas here.
        let label = if action.is_some() {
            tr("Joining meeting…")
        } else {
            tr("Join Meeting")
        };
        if let Some(mut dialog) = self
            .dialog
            .as_ref()
            .and_then(|d| d.borrow_mut::<call_window::MeetDialogs>())
        {
            dialog.set_join_pending(cx, action.is_some(), label);
        }
        if let Some(page) = &self.surface
            && !self.direct_stage
        {
            let button = page.button(cx, ids!(lobby.enter));
            button.set_text(cx, label);
            button.set_enabled(cx, action.is_none());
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

    fn enter_stage(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let Some(page) = &self.surface else { return };
        self.direct_stage = true;
        if self.desktop {
            host(ui, cx).use_stage_canvas(cx);
        }
        page.widget(cx, ids!(preparation)).set_visible(cx, false);
        page.widget(cx, ids!(stage_container)).set_visible(cx, true);
        page.redraw(cx);
    }

    fn finish_join(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        self.set_busy(cx, ui, None);
        self.connecting(cx, None);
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
        if !direct_stage && let Some(info) = &intent.created {
            self.remember_meeting(info);
        }
        self.title = title;
        if direct_stage {
            self.enter_stage(cx, ui);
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

    fn sync_share_window(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if !self.desktop {
            return;
        }
        // Use the actual stream after permission fallback, never the requested ID.
        let target = self
            .media
            .capture
            .as_ref()
            .and_then(|capture| capture.stream.as_ref())
            .filter(|_| self.media.flags[2])
            .map(|stream| stream.target);
        self.share_target_changed(cx, ui, target);
    }

    fn share_target_changed(&mut self, cx: &mut Cx, ui: &WidgetRef, target: Option<TargetKind>) {
        let was_display = matches!(self.active_share_target, Some(TargetKind::Display(_)));
        self.active_share_target = target;
        if matches!(target, Some(TargetKind::Display(_))) {
            if !was_display && !self.pip {
                self.compact(cx, ui, true);
                self.auto_pip_for_share = self.pip;
            }
        } else if std::mem::take(&mut self.auto_pip_for_share) && self.pip {
            self.compact(cx, ui, false);
        }
    }

    fn compact(&mut self, cx: &mut Cx, ui: &WidgetRef, pip: bool) {
        // Explicit focus, minimize and restore take precedence over auto-PiP.
        self.auto_pip_for_share = false;
        let Some(page) = self.surface.as_ref() else {
            return;
        };
        if self.desktop {
            self.pip_view = host(ui, cx).compact(cx, pip);
        }
        self.pip = pip && (!self.desktop || self.pip_view.is_some());
        let show_stage = self.connected || self.direct_stage;
        page.widget(cx, ids!(preparation))
            .set_visible(cx, !show_stage);
        page.widget(cx, ids!(stage_container))
            .set_visible(cx, show_stage && (self.desktop || !pip));
        page.widget(cx, ids!(pip_container))
            .set_visible(cx, show_stage && !self.desktop && pip);
        if let Some(mut mini) = self.mini(cx).borrow_mut::<MeetingMiniPipView>() {
            mini.set_overlay(cx, !self.desktop);
            mini.set_muted(
                cx,
                !self.media.flags[0] || self.media.bridge.audio.is_whisper_mode(),
            );
            mini.set_screen_sharing(cx, self.media.flags[2]);
            mini.set_screen_share_request(cx, self.share_request.clone());
            if let Some(speaker) = self.speaker() {
                mini.set_speaker(cx, speaker.clone());
            }
        }
        self.media.roster_dirty = true;
        if !self.desktop || !self.pip {
            page.redraw(cx);
        }
    }

    fn mini(&self, cx: &Cx) -> WidgetRef {
        if self.desktop {
            return self.pip_view.clone().unwrap_or_default();
        }
        self.surface
            .as_ref()
            .map(|p| p.widget(cx, ids!(meeting_pip)))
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
        // Drop the entire decoder generation even if the surface is already gone.
        self.media.decode = None;
        if self.media.bridge.audio.is_whisper_mode() {
            self.media.publishing.store(false, Ordering::Release);
            self.set_private_whisper(cx, false);
        }
        self.personal_agents.clear();
        self.finish_join(cx, ui);
        if let Some((timer, _)) = self.agenda_retry.take() {
            cx.stop_timer(timer);
        }
        self.job = None;
        self.list = None;
        self.needs_hub = false;
        self.clipboard_request = None;
        self.close_dialog(cx, ui);
        self.stop_recording_on_leave(cx, ui);
        self.pip_view = None;
        self.entered_passcode = None;
        self.media.connect_audio = true;
        self.media.set_share_audio(false);
        self.sync_screen_audio(cx, true);
        self.media.share_audio = true;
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
        clean_meeting(info, self.entered_passcode.as_deref())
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
        self.auto_pip_for_share = false;
        self.active_share_target = None;
        self.cancel_source_previews();
        self.picker_open = false;
        self.displayed_quality = None;
        self.set_screen_share_quality(ScreenShareQualityMode::Auto);
        self.advisor = None;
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
        stage.set_personal_agents(cx, self.personal_agents.clone());
        stage.set_screen_share_audio(cx, self.media.share_audio, self.media.screen_audio_active);
        self.sync_whisper(cx, stage);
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
        // The RTC controller delivers remote PeerLeft and PeerMediaUpdated
        // as roster snapshots. Level-only updates must preserve references.
        if let Some(worker) = &self.media.decode {
            let mut ended = HashSet::new();
            ended_sources(&self.peers, &peers, |peer, share| {
                ended.insert((peer.to_owned(), share));
            });
            if !ended.is_empty() {
                worker
                    .fence
                    .lock()
                    .unwrap()
                    .reset(&ended, self.media.bridge.as_ref());
                worker.thread.unpark();
            }
        }
        self.role_changes
            .retain(|id, _| peers.iter().any(|p| &p.peer_id == id));
        for peer in &mut peers {
            if let Some(role) = self.role_changes.get(&peer.peer_id) {
                peer.role = *role;
            }
            if peer.peer_id == self.local {
                // Level-only snapshots may arrive before the RaiseHand echo.
                peer.hand_raised = self.hand_raised;
                peer.personal_agents = self.active_agents();
                peer.personal_agent_count = peer.personal_agents.len() as u8;
                peer.audio_muted |= self.media.bridge.audio.is_whisper_mode();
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

    fn cancel_source_previews(&mut self) {
        self.preview_generation.fetch_add(1, Ordering::AcqRel);
        self.source_previews = None;
    }

    fn request_source_previews(&mut self) {
        let (tx, receiver) = oneshot::channel();
        let generation = self.preview_generation.clone();
        let ticket = generation.fetch_add(1, Ordering::AcqRel) + 1;
        self.source_previews = Some(SourcePreviews { ticket, receiver });
        #[cfg(test)]
        if let Some(queue) = &self.test_preview_queue {
            queue.send(tx).unwrap();
            return;
        }
        if std::thread::Builder::new()
            .name("meeting-previews".into())
            .spawn(move || {
                let cancelled = || generation.load(Ordering::Acquire) != ticket || tx.is_closed();
                let sources = desktop_screen_capture::picker_sources(cancelled);
                if !cancelled() && tx.send(sources).is_ok() {
                    SignalToUI::set_ui_signal();
                }
            })
            .is_err()
        {
            self.source_previews = None;
        }
    }

    // A click can change the drawer without emitting a MeetUiAction.
    // Check after UI actions and on the timer, and consume results on Signal.
    fn refresh_share_sources(&mut self, cx: &mut Cx, stage_ref: &WidgetRef, force: bool) {
        if !self.connected || !DESKTOP {
            return;
        }
        let open = !self.pip
            && stage_ref
                .borrow::<MeetingStageView>()
                .is_some_and(|stage| stage.is_source_picker_open());
        if self.picker_open != open || (force && open) {
            self.cancel_source_previews();
            self.picker_open = open;
            self.sources_refreshed = None;
        }

        let sources = if let Some(batch) = self.source_previews.as_mut() {
            let ticket = batch.ticket;
            let result = batch.receiver.try_recv();
            if matches!(result, Err(oneshot::error::TryRecvError::Empty)) {
                return;
            }
            self.source_previews = None;
            if !open || ticket != self.preview_generation.load(Ordering::Acquire) {
                return;
            }
            let Ok(sources) = result else { return };
            sources
        } else {
            if self
                .sources_refreshed
                .is_some_and(|t| t.elapsed() < Duration::from_secs(3))
            {
                return;
            }
            self.sources_refreshed = Some(Instant::now());
            if open {
                self.request_source_previews();
                if self.source_previews.is_some() {
                    return;
                }
            }
            screen_share_sources()
        };
        if let Some(mut stage) = stage_ref.borrow_mut::<MeetingStageView>() {
            if open && !stage.is_source_picker_open() {
                self.cancel_source_previews();
                return;
            }
            self.source_count = sources.len();
            stage.set_screen_share_sources(
                cx,
                sources
                    .into_iter()
                    .map(|s| {
                        let source = ScreenShareSource::new(
                            s.id,
                            s.title,
                            matches!(s.kind, TargetKind::Display(_)),
                        );
                        match s.thumbnail_rgba {
                            Some(rgba) if open => {
                                source.with_thumbnail(s.thumbnail_width, s.thumbnail_height, rgba)
                            }
                            _ => source,
                        }
                    })
                    .collect(),
            );
        }
    }

    fn sync_screen_audio(&mut self, cx: &mut Cx, force: bool) {
        let active = self.media.screen_audio_live();
        if !force && active == self.media.screen_audio_active {
            return;
        }
        self.media.screen_audio_active = active;
        if let Some(rtc) = &self.rtc {
            rtc.set_screen_audio_enabled(active);
        }
        if let Some(mut stage) = self.stage(cx).borrow_mut::<MeetingStageView>() {
            stage.set_screen_share_audio(cx, self.media.share_audio, active);
        }
    }

    fn media_state(&mut self, cx: &mut Cx) {
        self.sync_screen_audio(cx, false);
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
        let mic = mic && !self.media.bridge.audio.is_whisper_mode();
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
            self.sync_screen_context();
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
                self.sync_whisper(cx, &mut stage);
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
                stage.set_media(
                    cx,
                    self.media.flags[0] && !self.media.bridge.audio.is_whisper_mode(),
                    self.media.flags[1],
                    false,
                );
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
        let mut refresh_picker = false;
        let active_room = || state.selected_room.as_ref().map(|r| r.room_id().clone());
        for action in actions {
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
                    self.set_busy(cx, ui, Some(&meeting_code));
                    let pass = passcode
                        .filter(|pin| validate_passcode(pin))
                        .or_else(|| known_passcode(&meeting_code));
                    self.media.connect_audio = true;
                    let service = self.service();
                    let name = display_name();
                    self.job = Some(Job::spawn(async move {
                        let intent = Intent {
                            code: meeting_code,
                            base: service.await,
                            pass,
                            // Legacy cards without credentials still need preview.
                            requires_passcode: true,
                            token: pwd_token,
                            microphone: true,
                            ..Default::default()
                        };
                        join_or_preview(intent, name).await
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
                } if self.job.is_none() && self.joining_code.is_none() && !self.connected => {
                    self.set_busy(cx, ui, Some(&meeting_code));
                    self.media.connect_audio = connect_audio;
                    let passcode = passcode
                        .filter(|pin| !pin.trim().is_empty())
                        .or_else(|| known_passcode(&meeting_code));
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
                    self.set_busy(cx, ui, Some("quick"));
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
                    // Agenda metadata is not a disposable creator credential.
                    intent.created = Option::None;
                    let service = self.service();
                    let name = display_name();
                    self.job = Some(Job::spawn(async move {
                        intent.base = service.await;
                        join_or_preview(intent, name).await
                    }));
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
                        pass: passcode.or_else(|| known_passcode(&code)),
                        code,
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
                    if let Some(pending) = &mut self.intent {
                        pending.pass = intent.pass.clone();
                    }
                    self.media.update(cx, microphone, camera, false);
                    self.set_busy(cx, ui, Some(&intent.code));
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
                TogglePersonalAgent { agent_id, active } => {
                    self.load_personal_agents(cx, state);
                    if let Some(agent) = self.personal_agents.iter_mut().find(|a| a.id == agent_id)
                    {
                        agent.active = active;
                        self.publish_agents(cx);
                    }
                }
                SetPrivateWhisper(on) if self.connected => {
                    self.load_personal_agents(cx, state);
                    self.set_private_whisper(cx, on);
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
                SetMicrophone(true) if self.media.bridge.audio.is_whisper_mode() => {
                    // Do not silently arm a previously muted public microphone.
                    self.media_state(cx);
                    self.toast(
                        cx,
                        tr("Finish private voice before unmuting."),
                        PopupKind::Info,
                    );
                }
                SetMicrophone(true) if self.connected && self.self_unmute_blocked => {
                    notice("The host has disabled self-unmute.", PopupKind::Warning);
                    self.media_state(cx);
                }
                RefreshScreenShareSources if self.connected && DESKTOP => refresh_picker = true,
                SetScreenShareAudio(enabled) => {
                    self.media.set_share_audio(enabled);
                    self.sync_screen_audio(cx, true);
                }
                SetLandscapeFullscreen(enabled) => {
                    if let Some(mut stage) = self.stage(cx).borrow_mut::<MeetingStageView>() {
                        stage.set_landscape_fullscreen(cx, enabled);
                    }
                }
                SetScreenShareQuality(mode) if self.connected && DESKTOP => {
                    self.set_screen_share_quality(mode);
                    self.sync_share_quality(cx);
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
            self.sync_share_window(cx, ui);
        }
        if self.connected && DESKTOP {
            let stage = self.stage(cx);
            if refresh_picker
                || self.picker_open
                || stage
                    .borrow::<MeetingStageView>()
                    .is_some_and(|s| s.is_source_picker_open())
            {
                self.refresh_share_sources(cx, &stage, refresh_picker);
            }
        }
    }

    pub(crate) fn event(&mut self, cx: &mut Cx, ui: &WidgetRef, state: &AppState, event: &Event) {
        if matches!(event, Event::Shutdown) {
            self.close(cx, ui);
            return;
        }
        if self.surface.is_some() {
            self.load_personal_agents(cx, state);
        }
        let account = (account_session::epoch(), state.logged_in);
        if self.agenda_account != Some(account) && !account_session::is_closing() {
            if self.agenda_account.is_some() && self.joining_code.is_some() {
                self.close(cx, ui);
            }
            if self.agenda_account.is_some() {
                self.host_passcodes.clear();
                if let Ok(mut pins) = KNOWN_PASSCODES.lock() {
                    *pins = Passcodes::load();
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
                    Ok(Reply::Joined(join, mut quick)) => {
                        // Waiting has no authoritative role or passcode requirement.
                        // Defer its verification until the admission event.
                        if let JoinMeetingOutcome::Joined {
                            meeting,
                            self_participant,
                            ..
                        } = &join
                            && let Some(intent) = quick.as_mut().or(self.intent.as_mut())
                        {
                            intent.admit(meeting, self_participant.role);
                            self.entered_passcode = intent.pass.clone();
                        }
                        if let Some(mut intent) = quick {
                            // Only narrow the submitted consent. A toggle may have
                            // changed between the original click and the form lock.
                            if let Some(dialog) = &self.dialog {
                                let join = dialog.widget(cx, ids!(join_dialog));
                                self.media.connect_audio &=
                                    join.check_box(cx, ids!(connect_audio)).active(cx);
                                intent.microphone &= self.media.connect_audio
                                    && join.check_box(cx, ids!(mic_on)).active(cx);
                                intent.video &= join.check_box(cx, ids!(camera_on)).active(cx);
                            }
                            if let Some(info) = intent.created.as_ref()
                                && let Some(pin) = info.host_passcode.as_deref()
                            {
                                self.remember_host_passcode(&info.meeting_code, pin);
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
                        } else {
                            // The admitted lobby already owns the preview devices.
                            self.enter_stage(cx, ui);
                        }
                        let detail = if matches!(join, JoinMeetingOutcome::Waiting { .. }) {
                            tr("Waiting for the host to admit you")
                        } else {
                            tr("Connecting to low-latency encrypted media channel…")
                        };
                        self.connecting(cx, Some(detail));
                        if let JoinMeetingOutcome::Joined { meeting, .. } = &join {
                            self.received_ms = now_unix_ms();
                            let info = self.joined_meeting(meeting.clone());
                            if let Some(mut stage) = self.stage(cx).borrow_mut::<MeetingStageView>()
                            {
                                stage.set_meeting(cx, info.clone());
                            }
                            self.meeting = Some(info);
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
                        self.finish_join(cx, ui);
                        let failure = ApiFailure::classify(&error);
                        if failure == ApiFailure::Passcode {
                            self.entered_passcode = None;
                            if let Some(dialog) = &self.dialog
                                && let Some(mut form) = dialog
                                    .widget(cx, ids!(join_dialog))
                                    .borrow_mut::<JoinMeetingDialogView>()
                            {
                                form.set_passcode(cx, "");
                                form.set_error(cx, tr("Incorrect meeting passcode."));
                                continue;
                            }
                        }
                        if let Some(page) = &self.surface
                            && self.rtc.is_none()
                        {
                            page.label(cx, ids!(heading)).set_text(cx, &self.title);
                            if failure == ApiFailure::Passcode {
                                // A rejected signed link must also allow a PIN retry.
                                if let Some(intent) = &mut self.intent {
                                    intent.token = None;
                                    intent.pass = None;
                                    intent.requires_passcode = true;
                                }
                                set_passcode_visible(cx, page, true);
                                page.text_input(cx, ids!(passcode)).set_text(cx, "");
                                page.label(cx, ids!(heading))
                                    .set_text(cx, tr("Incorrect meeting passcode."));
                            }
                        }
                        let text = match failure {
                            ApiFailure::Passcode => tr("Incorrect meeting passcode."),
                            ApiFailure::Unauthorized => {
                                tr("Your account authorization expired. Sign in again to continue.")
                            }
                            ApiFailure::Other => {
                                tr("Meeting unavailable. Check the meeting number and connection.")
                            }
                        };
                        self.toast(cx, text, PopupKind::Error);
                    }
                }
            }
        }
        if self.surface.is_some() {
            if self.timer.is_event(event).is_some() {
                self.pump(cx, ui);
                self.drain_frames(cx);
            } else if matches!(event, Event::Signal) {
                if self.source_previews.is_some() {
                    self.refresh_share_sources(cx, &self.stage(cx), false);
                }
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
            ServerSignalMsg::PeerAgentsUpdated {
                peer_id,
                personal_agent_count,
                personal_agents,
            } => {
                if let Some(peer) = self.peers.iter_mut().find(|p| p.peer_id == peer_id) {
                    peer.personal_agents = personal_agents;
                    peer.personal_agent_count = personal_agent_count;
                    self.refresh_controls(cx);
                }
            }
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
                let mute = ((audio_muted && !self.media.bridge.audio.is_whisper_mode())
                    || unmute_blocked)
                    && self.media.flags[0];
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
                for frame in self.media.take_frames() {
                    if self.media.flags[1] && !frame.is_screen_share && frame.peer_id.is_empty() {
                        let _ = lobby.set_frame(cx, &frame);
                    }
                }
            }
            return;
        }
        let stage_ref = (!self.desktop || !self.pip).then(|| self.stage(cx));
        let mini_ref = (!self.desktop || self.pip).then(|| self.mini(cx));
        if self.desktop && self.pip {
            self.stats
                .select(self.speaker().map(|p| (p.peer_id.clone(), false)));
        }
        // Snapshot the coalesced queue before GPU uploads. Frames arriving
        // during conversion belong to the next signal, not an unbounded draw.
        for mut frame in self.media.take_frames() {
            if frame.peer_id.is_empty() {
                if !self.media.flags[if frame.is_screen_share { 2 } else { 1 }] {
                    continue;
                }
                frame.peer_id = self.local.clone();
            }
            if let Some(stage_ref) = &stage_ref
                && let Some(mut stage) = stage_ref.borrow_mut::<MeetingStageView>()
                && stage.set_frame(cx, &frame).is_ok()
            {
                self.stats.select(stage.visible_tracks().into_iter().next());
                self.stats.rendered(&frame);
            }
            if let Some(mini_ref) = &mini_ref
                && let Some(mut mini) = mini_ref.borrow_mut::<MeetingMiniPipView>()
                && mini.set_frame(cx, &frame).is_ok()
                && self.desktop
            {
                self.stats.rendered(&frame);
            }
        }
    }

    fn set_screen_share_quality(&mut self, mode: ScreenShareQualityMode) {
        self.media.quality.set_mode(mode);
    }

    fn sync_share_quality(&mut self, cx: &mut Cx) {
        let quality = &self.media.quality;
        let current = (quality.mode, quality.profile.tier());
        if self.displayed_quality != Some(current)
            && let Some(mut stage) = self.stage(cx).borrow_mut::<MeetingStageView>()
        {
            stage.set_screen_share_quality(cx, current.0, current.1);
            self.displayed_quality = Some(current);
        }
    }

    fn network_hud(&mut self, cx: &mut Cx) {
        let Some(rtc) = &self.rtc else { return };
        let now = Instant::now();
        if let Some(mut stage) = self.stage(cx).borrow_mut::<MeetingStageView>() {
            if !self.desktop || !self.pip {
                self.stats.select(stage.visible_tracks().into_iter().next());
            }
            if let Some(quality) = self.stats.sample(now, || rtc.network_quality()) {
                if self.desktop && self.media.flags[2] {
                    self.media
                        .quality
                        .sample(now, &quality, rtc.estimated_uplink_bps());
                }
                stage.set_network_quality(cx, quality);
            }
        }
        // Also observe hardware fallback between the one-second HUD samples.
        if self.desktop {
            self.sync_share_quality(cx);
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
        if self.meeting.is_none()
            && let Some(intent) = &mut self.intent
        {
            intent.admit(&meeting, me.role);
            self.entered_passcode = intent.pass.clone();
        }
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
        if self.personal_agents.iter().any(|a| a.active) {
            self.publish_agents(cx);
        }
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

    fn check_capture_failures(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if self.media.capture.as_ref().is_some_and(Capture::failed) {
            self.stop_share(cx);
            self.sync_share_window(cx, ui);
            self.toast(
                cx,
                tr("Screen sharing stopped. Check the selected source."),
                PopupKind::Warning,
            );
        }
        if self
            .media
            .camera_capture
            .as_ref()
            .is_some_and(Capture::failed)
        {
            self.media.action(cx, &MeetUiAction::SetCamera(false));
            self.media_state(cx);
            self.toast(cx, tr("Meeting device unavailable"), PopupKind::Warning);
        }
    }

    fn pump(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let Some(page) = self.surface.clone() else {
            return;
        };
        self.check_capture_failures(cx, ui);
        self.sync_screen_audio(cx, false);
        let stage_ref = page.widget(cx, ids!(stage));
        let mini_ref = self.mini(cx);
        let stream = self.media.capture.as_mut().and_then(|c| c.stream.as_mut());
        #[cfg(target_os = "macos")]
        if let Some(stream) = stream.as_deref().filter(|s| s.is_app_window())
            && let Some(id) = ui.window(cx, ids!(main_window)).window_id()
        {
            let window = &cx.windows[id];
            let origin = window.get_position();
            let size = window.layout_vec2d_to_native_points(window.get_inner_size());
            stream.update_app_cursor([origin.x, origin.y, size.x, size.y]);
        }
        if stream.is_some_and(|s| s.needs_redraw()) {
            cx.redraw_all();
        }
        if self.media.bridge.audio.is_whisper_mode()
            && let Some(mut stage) = stage_ref.borrow_mut::<MeetingStageView>()
        {
            self.sync_whisper(cx, &mut stage);
        }
        if self.media.tick(cx) {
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
                    self.sync_screen_context();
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
        self.start_requested_share(cx);
        self.sync_share_window(cx, ui);
        self.clock(cx);
        self.refresh_share_sources(cx, &stage_ref, false);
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
    atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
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

const MAX_ENCODE_FAILURES: u8 = 8;

// An encoder and its applied options are one transaction. Failed changes
// leave both intact so the next compatible frame can use the old session.
struct EncoderSession<E> {
    active: Option<(VideoStreamEncoderOptions, E)>,
    failures: u8,
    failed: Arc<AtomicBool>,
}

impl<E> EncoderSession<E> {
    fn new(failed: Arc<AtomicBool>) -> Self {
        Self {
            active: None,
            failures: 0,
            failed,
        }
    }

    fn failure(&mut self) {
        self.failures = self.failures.saturating_add(1);
        if self.failures >= MAX_ENCODE_FAILURES {
            self.failed.store(true, Ordering::Release);
            SignalToUI::set_ui_signal();
        }
    }

    fn configure(
        &mut self,
        width: u32,
        height: u32,
        profile: Option<&ScreenCaptureProfile>,
        create: impl FnOnce(VideoStreamEncoderOptions) -> Option<E>,
        set_bitrate: impl FnOnce(&mut E, u32),
    ) -> bool {
        let tier = profile.map(ScreenCaptureProfile::tier);
        let (fps, bitrate_kbps) = if let Some(tier) = tier {
            let (max_w, max_h) = tier.limits();
            if width as usize > max_w || height as usize > max_h {
                return false; // Previous tier's frame was already in flight.
            }
            (tier.fps(), tier.bitrate_kbps())
        } else {
            (30, 2000)
        };
        if let Some((applied, encoder)) = &mut self.active
            && (width, height, fps) == (applied.width, applied.height, applied.fps)
        {
            if applied.bitrate_kbps != bitrate_kbps {
                set_bitrate(encoder, bitrate_kbps);
                applied.bitrate_kbps = bitrate_kbps;
            }
            return true;
        }
        let options = VideoStreamEncoderOptions {
            codec: StreamVideoCodec::H264,
            width,
            height,
            fps,
            keyint: fps * 2,
            low_latency: true,
            bitrate_kbps,
            ..Default::default()
        };
        if let Some(encoder) = create(options) {
            self.active = Some((options, encoder));
            return true;
        }
        if !profile
            .zip(tier)
            .is_some_and(|(profile, tier)| profile.reject(tier))
        {
            self.failure();
        }
        false
    }

    fn submit<T>(&mut self, push: impl FnOnce(&mut E) -> Option<T>) -> Option<T> {
        let result = push(&mut self.active.as_mut()?.1);
        if result.is_some() {
            self.failures = 0;
        } else {
            self.failure();
        }
        result
    }
}

struct Capture {
    encode_failed: Arc<AtomicBool>,
    mailbox: Arc<FrameMailbox>,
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
    fn failed(&self) -> bool {
        self.encode_failed.load(Ordering::Acquire)
            || self.stream.as_ref().is_some_and(|stream| stream.failed())
    }

    fn start(
        bridge: Arc<MediaBridge>,
        publishing: Arc<AtomicBool>,
        profile: Option<ScreenCaptureProfile>,
    ) -> Option<(Self, Arc<FrameMailbox>)> {
        let screen = profile.is_some();
        let tx = Arc::new(FrameMailbox::default());
        let rx = tx.clone();
        let active = Arc::new(AtomicBool::new(true));
        let running = active.clone();
        let encode_failed = Arc::new(AtomicBool::new(false));
        let failed = encode_failed.clone();
        std::thread::Builder::new()
            .name("meeting-encode".into())
            .spawn(move || {
                let mut session = EncoderSession::new(failed.clone());
                let mut pixels = Vec::new();
                while let Some((frame, was_live)) = rx.take(&running) {
                    if !running.load(Ordering::Acquire) {
                        break;
                    }
                    let pts = frame.pts_us;
                    let live = was_live && publishing.load(Ordering::Acquire);
                    if !live {
                        bridge.push_decoded(frame);
                        continue;
                    }
                    if !session.configure(
                        frame.width,
                        frame.height,
                        profile.as_ref(),
                        |options| {
                            let mut encoder = VideoStreamEncoder::new(options).ok()?;
                            encoder.request_keyframe();
                            Some(encoder)
                        },
                        VideoStreamEncoder::set_bitrate_kbps,
                    ) {
                        if failed.load(Ordering::Acquire) {
                            break;
                        }
                        continue;
                    }
                    pixels.clear();
                    pixels.extend_from_slice(&frame.y_plane);
                    pixels.extend_from_slice(&frame.uv_plane);
                    bridge.push_decoded(frame);
                    if let Some(packets) = session.submit(|encoder| {
                        if bridge.take_keyframe_request(screen) {
                            encoder.request_keyframe();
                        }
                        encoder
                            .push_frame_nv12(&pixels, pts.saturating_mul(10) as i64)
                            .ok()
                    }) {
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
                    if failed.load(Ordering::Acquire) {
                        break;
                    }
                }
            })
            .ok()?;
        Some((
            Self {
                active,
                encode_failed,
                mailbox: tx.clone(),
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
        profile: ScreenCaptureProfile,
    ) -> Option<Self> {
        let (mut capture, tx) = Self::start(bridge, publishing.clone(), Some(profile.clone()))?;
        capture.stream = Some(desktop_screen_capture::Stream::start(
            target,
            window_id,
            capture.active.clone(),
            profile,
            move |frame| {
                if publishing.load(Ordering::Acquire) {
                    tx.publish(frame, true);
                }
            },
        )?);
        Some(capture)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Binding {
    sps: u8,
    pps: u8,
    generation: u64,
}

#[derive(Debug, PartialEq, Eq)]
enum Prepare {
    Metadata,
    Decode,
    RequestPli,
}

// NAL types 1 and 2 carry the same three unsigned Exp-Golomb fields at
// the start of the slice header. Read only that prefix, skipping emulation
// prevention bytes on demand, with the same 16-zero bound as the IDR reader.
fn parse_delta_pps_id(nal: &[u8]) -> Option<u8> {
    let (&header, body) = nal.split_first()?;
    if header & 0x80 != 0 || !matches!(header & 31, 1 | 2) {
        return None;
    }
    let mut bytes = body.iter().copied();
    let (mut zeros, mut byte, mut bits) = (0, 0u8, 0);
    let mut bit = || {
        if bits == 0 {
            byte = bytes.next()?;
            if zeros == 2 {
                if byte < 3 {
                    return None;
                }
                if byte == 3 {
                    byte = bytes.next()?;
                    if byte > 3 {
                        return None;
                    }
                }
                zeros = 0;
            }
            zeros = if byte == 0 { zeros + 1 } else { 0 };
            bits = 8;
        }
        bits -= 1;
        Some(u32::from((byte >> bits) & 1))
    };
    let mut ue = || {
        let mut prefix = 0;
        while bit()? == 0 {
            prefix += 1;
            if prefix > 16 {
                return None;
            }
        }
        let mut value = 1;
        for _ in 0..prefix {
            value = (value << 1) | bit()?;
        }
        Some(value - 1)
    };
    let _first_mb = ue()?;
    if ue()? > 9 {
        return None;
    }
    u8::try_from(ue()?).ok()
}

// One chain per source. An ID reused for new bytes cannot resurrect a PPS
// from a previous generation, even if the old SPS later reappears.
#[derive(Default)]
struct References {
    generation: u64,
    sequences: HashMap<u8, (u64, Vec<u8>)>,
    pictures: HashMap<u8, (Binding, Vec<u8>)>,
    active: Option<Binding>,
}

impl References {
    fn sequence(&mut self, nal: &[u8]) -> Option<u8> {
        let Some(id) = parse_sps_id(nal) else {
            // A broken header may not even identify which ID was replaced.
            self.sequences.clear();
            self.pictures.clear();
            self.active = None;
            return None;
        };
        if !self
            .sequences
            .get(&id)
            .is_some_and(|(_, bytes)| bytes == nal)
        {
            self.generation += 1;
            self.sequences.insert(id, (self.generation, nal.to_vec()));
            self.pictures.retain(|_, (binding, _)| binding.sps != id);
            if self.active.is_some_and(|b| b.sps == id) {
                self.active = None;
            }
        }
        Some(id)
    }

    fn picture(&mut self, nal: &[u8]) -> Option<Binding> {
        let Some((pps, sps)) = parse_pps_ids(nal) else {
            self.pictures.clear();
            self.active = None;
            return None;
        };
        if let Some((binding, bytes)) = self.pictures.get(&pps)
            && bytes == nal
        {
            return Some(*binding);
        }
        // A remap to a missing SPS must remove the old mapping too.
        self.pictures.remove(&pps);
        if self.active.is_some_and(|b| b.pps == pps) {
            self.active = None;
        }
        let generation = self.sequences.get(&sps)?.0;
        let binding = Binding {
            sps,
            pps,
            generation,
        };
        self.pictures.insert(pps, (binding, nal.to_vec()));
        Some(binding)
    }

    fn prepare(&mut self, packet: &mut Vec<u8>) -> Prepare {
        let units = hagency_rtc::rtp_h264::split_annex_b(packet);
        let (mut sequence, mut picture, mut slice) = (None, None, None);
        let (mut vcl, mut invalid, mut strip) = (false, false, false);
        for &nal in &units {
            match nal[0] & 31 {
                7 => {
                    let id = self.sequence(nal);
                    invalid |= vcl || id.is_none() || (sequence.is_some() && sequence != id);
                    sequence = id;
                }
                8 => {
                    let binding = self.picture(nal);
                    invalid |=
                        vcl || binding.is_none() || (picture.is_some() && picture != binding);
                    picture = binding;
                }
                1..=5 => {
                    vcl = true;
                    let idr = nal[0] & 31 == 5;
                    // Only an IDR can install a binding. Delta slices need
                    // an already synchronized decoder and cannot change it.
                    let pps = if idr {
                        parse_idr_pps_id(nal)
                    } else {
                        parse_delta_pps_id(nal)
                    };
                    let header = pps.map(|pps| (idr, pps));
                    invalid |= header.is_none() || (slice.is_some() && slice != header);
                    slice = header;
                }
                9 | 12 => strip = true,
                _ => {}
            }
        }
        if !vcl {
            return Prepare::Metadata;
        }
        let selected = slice.and_then(|(idr, id)| {
            let (binding, pps) = self.pictures.get(&id)?;
            let (generation, sps) = self.sequences.get(&binding.sps)?;
            let bare = sequence.is_none() && picture.is_none();
            let complete = sequence == Some(binding.sps) && picture == Some(*binding);
            let install = self.active != Some(*binding);
            if invalid
                || binding.generation != *generation
                || (!bare && !complete)
                || (install && !idr)
            {
                return None;
            }
            Some((*binding, sps, pps, install, !bare))
        });
        let Some((binding, sps, pps, install, inline)) = selected else {
            self.active = None;
            return Prepare::RequestPli;
        };
        if strip || inline || install {
            let mut out = Vec::with_capacity(packet.len() + sps.len() + pps.len() + 8);
            if install {
                for set in [sps, pps] {
                    out.extend_from_slice(&[0, 0, 0, 1]);
                    out.extend_from_slice(set);
                }
            }
            for nal in units {
                if !matches!(nal[0] & 31, 7..=9 | 12) {
                    out.extend_from_slice(&[0, 0, 0, 1]);
                    out.extend_from_slice(nal);
                }
            }
            *packet = out;
        }
        self.active = Some(binding);
        Prepare::Decode
    }
}

fn ended_sources(
    previous: &[ParticipantSummary],
    next: &[ParticipantSummary],
    mut reset: impl FnMut(&str, bool),
) {
    for (i, peer) in previous.iter().enumerate() {
        let same_id = |p: &&ParticipantSummary| p.peer_id == peer.peer_id;
        let current = next
            .get(i)
            .filter(same_id)
            .or_else(|| next.iter().find(same_id));
        if current.is_none_or(|p| !peer.video_muted && p.video_muted) {
            reset(&peer.peer_id, false);
        }
        if current.is_none_or(|p| peer.screen_sharing && !p.screen_sharing) {
            reset(&peer.peer_id, true);
        }
    }
}

type DecoderTrack = (String, bool);

// Only the RTC engine can enqueue incoming units or consume recovery requests.
// Keep these endpoints separate from the local encoder's outgoing queue.
trait DecoderBridge {
    fn media(&self) -> &MediaBridge;
    fn incoming(&self) -> Option<VideoAccessUnit> {
        self.media().pop_encoded()
    }
    fn request_pli(&self, track: &DecoderTrack) {
        self.media().request_remote_pli(&track.0, track.1);
    }
}

impl DecoderBridge for MediaBridge {
    fn media(&self) -> &MediaBridge {
        self
    }
}

struct DecodeJob {
    track: DecoderTrack,
    epoch: u64,
    pts_us: u64,
    annex_b: Vec<u8>,
}

#[derive(Default)]
struct DecoderState {
    refs: References,
    decoder: Option<VideoStreamDecoder>,
}

type DecoderCache = VecDeque<(DecoderTrack, DecoderState)>;

const MAX_STAGED_JOBS: usize = 128;
const MAX_STAGED_BYTES: usize = 16 * 1024 * 1024;

// The UI resets sources and snapshots pixels under the same lock used to
// dequeue encoded input and commit decoded output. No codec or GPU work runs
// under this lock. A new meeting gets a fresh fence with its own bridge.
#[derive(Default)]
struct TrackFence {
    epochs: HashMap<DecoderTrack, u64>,
    dirty_resets: HashSet<DecoderTrack>,
    staged_encoded: VecDeque<DecodeJob>,
    staged_bytes: usize,
    last_pli: HashMap<DecoderTrack, Instant>,
    staged_frames: VecDeque<DecodedVideoFrame>,
}

impl TrackFence {
    fn epoch(&self, track: &DecoderTrack) -> u64 {
        self.epochs.get(track).copied().unwrap_or(0)
    }

    fn tag(&self, unit: VideoAccessUnit) -> DecodeJob {
        let track = (unit.peer_id, unit.is_screen_share);
        DecodeJob {
            epoch: self.epoch(&track),
            track,
            pts_us: unit.pts_us,
            annex_b: unit.annex_b,
        }
    }

    fn invalidate(&mut self, track: &DecoderTrack) {
        *self.epochs.entry(track.clone()).or_default() += 1;
        self.dirty_resets.insert(track.clone());
        // No later predictions from this chain can survive a missing AU.
        self.staged_encoded.retain(|job| {
            if &job.track == track {
                self.staged_bytes -= job.annex_b.capacity();
                false
            } else {
                true
            }
        });
    }

    fn overflow(&mut self, track: DecoderTrack, bridge: &impl DecoderBridge) {
        self.invalidate(&track);
        // RTC stops retrying on reassembly. This eviction may have lost
        // that refresh, so request once for the new epoch even mid-cooldown.
        bridge.request_pli(&track);
        self.last_pli.insert(track, Instant::now());
    }

    fn stage(&mut self, mut job: DecodeJob, bridge: &impl DecoderBridge) {
        // Account for the allocation retained by Vec, including spare capacity.
        let bytes = job.annex_b.capacity();
        if bytes > MAX_STAGED_BYTES {
            self.overflow(job.track, bridge);
            return;
        }
        while self.staged_encoded.len() >= MAX_STAGED_JOBS
            || self.staged_bytes > MAX_STAGED_BYTES - bytes
        {
            let oldest = self.staged_encoded.front().unwrap().track.clone();
            self.overflow(oldest, bridge);
        }
        // The incoming job may belong to the chain evicted above. It must
        // start with empty references even if a decode is still in flight.
        job.epoch = self.epoch(&job.track);
        self.staged_bytes += bytes;
        self.staged_encoded.push_back(job);
    }

    fn reset(&mut self, ended: &HashSet<DecoderTrack>, bridge: &impl DecoderBridge) {
        for track in ended {
            self.invalidate(track);
            self.last_pli.remove(track);
        }
        // Snapshot at most the capacity of each bridge mailbox. A hot producer
        // cannot keep the UI here indefinitely, and all pre-reset input is gone.
        for unit in std::iter::from_fn(|| bridge.incoming()).take(64) {
            let job = self.tag(unit);
            if !ended.contains(&job.track) {
                self.stage(job, bridge);
            }
        }
        let keep = |frame: &DecodedVideoFrame| {
            !ended.contains(&(frame.peer_id.clone(), frame.is_screen_share))
        };
        self.staged_frames.retain(keep);
        for frame in std::iter::from_fn(|| bridge.media().pop_frame())
            .take(66)
            .filter(keep)
        {
            // Preserve MediaBridge's latest-frame coalescing across resets.
            if let Some(slot) = self.staged_frames.iter_mut().find(|old| {
                old.peer_id == frame.peer_id && old.is_screen_share == frame.is_screen_share
            }) {
                *slot = frame;
            } else {
                self.staged_frames.push_back(frame);
            }
        }
    }

    fn take_frames(&mut self, bridge: &MediaBridge) -> Vec<DecodedVideoFrame> {
        self.staged_frames
            .drain(..self.staged_frames.len().min(66))
            .chain(std::iter::from_fn(|| bridge.pop_frame()))
            .take(66)
            .collect()
    }

    fn next(
        &mut self,
        bridge: &impl DecoderBridge,
        cache: &mut DecoderCache,
        retired: &mut Vec<DecoderState>,
    ) -> Option<DecodeJob> {
        for track in self.dirty_resets.drain() {
            if let Some(i) = cache.iter().position(|(key, _)| *key == track) {
                retired.push(cache.remove(i).unwrap().1);
            }
        }
        while let Some(job) = self.staged_encoded.pop_front() {
            self.staged_bytes -= job.annex_b.capacity();
            if job.epoch == self.epoch(&job.track) {
                return Some(job);
            }
        }
        bridge.incoming().map(|unit| self.tag(unit))
    }

    fn commit(
        &mut self,
        bridge: &impl DecoderBridge,
        cache: &mut DecoderCache,
        job: DecodeJob,
        mut state: DecoderState,
        outcome: Prepare,
        frame: Option<DecodedVideoFrame>,
    ) -> Option<VideoStreamDecoder> {
        if job.epoch != self.epoch(&job.track) {
            // Return the stale session for destruction on the worker after
            // releasing the fence. Never publish its pixels, refs or PLI.
            return state.decoder;
        }
        if let Some(frame) = frame
            && !bridge.media().push_decoded(frame)
        {
            state.refs.active = None;
        }
        let mut retired = None;
        if outcome == Prepare::Decode && state.refs.active.is_some() {
            self.last_pli.remove(&job.track);
        } else if outcome != Prepare::Metadata {
            retired = state.decoder.take();
            // Coalesce deltas within an epoch, but never permanently suppress
            // retries if the decoder remains unsynchronized.
            let now = Instant::now();
            if self
                .last_pli
                .get(&job.track)
                .is_none_or(|last| now.duration_since(*last) >= Duration::from_millis(250))
            {
                bridge.request_pli(&job.track);
                self.last_pli.insert(job.track.clone(), now);
            }
        }
        cache.push_front((job.track, state));
        retired
    }
}

struct DecoderWorker {
    fence: Arc<Mutex<TrackFence>>,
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
    let fence = Arc::new(Mutex::new(TrackFence::default()));
    let shared = fence.clone();
    let worker = std::thread::Builder::new()
        .name("meeting-decode".into())
        .spawn(move || {
            let mut decoders = DecoderCache::new();
            let mut retired = Vec::new();
            let mut warned = false;
            while running.load(Ordering::Acquire) {
                let Some(bridge) = weak.upgrade() else { break };
                let job = shared
                    .lock()
                    .unwrap()
                    .next(bridge.as_ref(), &mut decoders, &mut retired);
                retired.clear();
                let Some(mut job) = job else {
                    drop(bridge);
                    // unpark stores a permit even if receive races this park.
                    std::thread::park();
                    continue;
                };
                let mut state =
                    if let Some(i) = decoders.iter().position(|(key, _)| key == &job.track) {
                        decoders.remove(i).unwrap().1
                    } else {
                        if decoders.len() >= 16 {
                            decoders.pop_back();
                        }
                        DecoderState::default()
                    };
                // Retiring a native session can take time. Recheck the tag
                // before parsing, then validate again at the commit boundary.
                if shared.lock().unwrap().epoch(&job.track) != job.epoch {
                    continue;
                }
                let outcome = state.refs.prepare(&mut job.annex_b);
                let mut latest = None;
                if outcome == Prepare::Decode {
                    if state.decoder.is_none() {
                        state.decoder = VideoStreamDecoder::new(StreamVideoCodec::H264).ok();
                        if state.decoder.is_none() && !warned {
                            notice("Meeting device unavailable", PopupKind::Warning);
                            warned = true;
                        }
                    }
                    let frames = state.decoder.as_mut().and_then(|d| {
                        d.push_packet(&job.annex_b, job.pts_us.saturating_mul(10) as i64)
                            .ok()
                    });
                    if let Some(mut frames) = frames {
                        // The bridge coalesces per track, so split only the
                        // newest output plane and do it outside the fence.
                        if let Some(mut frame) = frames.pop() {
                            let pixels = frame.width as usize * frame.height as usize;
                            if pixels > frame.nv12.len() {
                                state.refs.active = None;
                            } else {
                                let uv_plane = frame.nv12.split_off(pixels);
                                latest = Some(DecodedVideoFrame {
                                    peer_id: job.track.0.clone(),
                                    is_screen_share: job.track.1,
                                    width: frame.width,
                                    height: frame.height,
                                    pts_us: frame.pts_100ns.max(0) as u64 / 10,
                                    rotation_deg: 0,
                                    y_plane: frame.nv12,
                                    uv_plane,
                                });
                            }
                        }
                    } else {
                        state.refs.active = None;
                    }
                }
                let old_decoder = shared.lock().unwrap().commit(
                    bridge.as_ref(),
                    &mut decoders,
                    job,
                    state,
                    outcome,
                    latest,
                );
                drop(old_decoder);
            }
        })
        .ok()?;
    let thread = worker.thread().clone();
    let wake = thread.clone();
    // The bridge owns only a thread handle, never a strong reference to itself.
    bridge.set_encoded_wake(Arc::new(move || wake.unpark()));
    Some(DecoderWorker {
        active,
        thread,
        fence,
    })
}

fn mic_clock_ms() -> u64 {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    START.elapsed().as_millis() as u64 + 1 // zero means no callback on this binding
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
    last_mic_cb_ms: Arc<AtomicU64>,
    voice_processing_fallback: bool,
    audio_timer: Option<Timer>,
    bound_audio: [Option<AudioDeviceId>; 2],
    bridge: Arc<MediaBridge>,
    publishing: Arc<AtomicBool>,
    window_id: Option<usize>,
    selected_source: Option<TargetKind>,
    share_audio: bool,
    screen_audio_active: bool,
    quality: ScreenQualityController,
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
            last_mic_cb_ms: Arc::default(),
            voice_processing_fallback: false,
            audio_timer: Default::default(),
            bound_audio: Default::default(),
            bridge: Default::default(),
            publishing: Default::default(),
            window_id: Default::default(),
            selected_source: Default::default(),
            share_audio: true,
            screen_audio_active: false,
            quality: Default::default(),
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
    fn take_frames(&self) -> Vec<DecodedVideoFrame> {
        if let Some(worker) = &self.decode {
            worker.fence.lock().unwrap().take_frames(&self.bridge)
        } else {
            std::iter::from_fn(|| self.bridge.pop_frame())
                .take(66)
                .collect()
        }
    }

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
            self.desktop = Some(media);
            cx.audio_input(0, self.input_callback());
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
                    bridge.audio.resample_playback_pcm_f32(
                        &mut resample,
                        info.sample_rate.round() as u32,
                        mono,
                    );
                }
                for ch in 1..out.channel_count() {
                    out.data.copy_within(..n, ch * n);
                }
            });
            self.audio_devices(cx);
        }
    }
    #[cfg(any(
        test,
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    fn input_callback(&self) -> impl FnMut(AudioInfo, &AudioBuffer) + Send + 'static {
        let input_bridge = self.bridge.clone();
        let heartbeat = self.last_mic_cb_ms.clone();
        let level = self.mic_level.clone();
        let publishing = self.publishing.clone();
        let mut resample = hagency_rtc::audio::Resampler::default();
        let mic_enabled = self.mic_enabled.clone();
        move |info: AudioInfo, input: &AudioBuffer| {
            heartbeat.store(mic_clock_ms(), Ordering::Release);
            let private = input_bridge.audio.is_whisper_mode();
            let enabled = mic_enabled.load(Ordering::Acquire);
            if (!enabled && !private) || input.channel_count() == 0 {
                level.store(0, Ordering::Relaxed);
                return;
            }
            let samples = input.channel(0);
            let public_level = if private {
                0.
            } else {
                perceptual_mic_level(hagency_rtc::audio::rms(samples))
            };
            level.store(public_level.to_bits(), Ordering::Relaxed);
            if !private && !publishing.load(Ordering::Acquire) {
                return;
            }
            if info.sample_rate == 48000. {
                input_bridge.audio.push_mic_pcm_f32(samples);
            } else {
                let mut buffer = [0.; 4096];
                for chunk in samples.chunks(512) {
                    let n = resample.process(chunk, &mut buffer, info.sample_rate as u32, 48000, 0);
                    input_bridge.audio.push_mic_pcm_f32(&buffer[..n]);
                }
            }
        }
    }

    fn level(&self) -> f32 {
        if self.flags[0] && !self.bridge.audio.is_whisper_mode() {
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
        if !self.active {
            return [None; 2];
        }
        std::array::from_fn(|i| {
            if !self.connect_audio && (i != 0 || !self.bridge.audio.is_whisper_mode()) {
                return None;
            }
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
        if self.bound_audio == desired {
            return;
        }
        if self.bound_audio[0] != desired[0] {
            self.last_mic_cb_ms.store(0, Ordering::Release);
            if self.bound_audio[0].is_some() {
                self.voice_processing_fallback = false;
            }
        }
        self.bound_audio = desired;
        self.audio_opened_at = (desired != [None; 2]).then(Instant::now);
        cx.use_audio_inputs_with_options(
            desired[0].as_slice(),
            AudioInputOptions {
                echo_cancellation: !self.voice_processing_fallback,
            },
        );
        cx.use_audio_outputs(desired[1].as_slice());
    }

    fn recover_input(&mut self, cx: &mut Cx, manual: bool, now_ms: u64) {
        if !DESKTOP || !self.active || self.bound_audio[0].is_none() {
            return;
        }
        let Some(opened) = self.audio_opened_at else {
            return;
        };
        let age = opened.elapsed().as_millis() as u64;
        // Never detach an input during CoreAudio's async instantiation.
        if age < 750 {
            return;
        }
        let last = self.last_mic_cb_ms.load(Ordering::Acquire);
        let stalled = if last == 0 {
            age
        } else {
            now_ms.saturating_sub(last)
        };
        if last == 0 && !self.voice_processing_fallback {
            if age < 900 && !manual {
                return;
            }
            self.voice_processing_fallback = true;
        } else if stalled < if manual { 450 } else { 1200 } {
            return;
        }
        cx.use_audio_inputs(&[]);
        self.bound_audio[0] = None;
        self.bridge.audio.clear_mic();
        self.audio_devices(cx);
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
        let Some((capture, tx)) = Capture::start(self.bridge.clone(), publishing.clone(), None)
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
                0 => self
                    .backend()
                    .set_microphone_muted(!*on && !self.bridge.audio.is_whisper_mode()),
                1 => self.backend().set_camera_enabled(*on),
                _ => self.backend().set_screen_share_enabled(*on),
            };
            if result.is_err() {
                *on = false;
                notice("Meeting device unavailable", PopupKind::Warning);
            }
        }
        if DESKTOP && prev[2] != flags[2] {
            self.quality.reset_share();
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
                    self.quality.profile.clone(),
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
        if flags[2] && !prev[2] {
            self.set_share_audio(self.share_audio);
        }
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
    fn set_share_audio(&mut self, enabled: bool) {
        self.share_audio = enabled;
        #[cfg(any(
            target_os = "macos",
            target_os = "windows",
            all(target_os = "linux", not(target_env = "ohos"))
        ))]
        if let Some(stream) = self.capture.as_mut().and_then(|c| c.stream.as_mut()) {
            stream.set_audio_enabled(enabled && self.flags[2], &self.bridge);
        }
    }

    fn screen_audio_live(&self) -> bool {
        #[cfg(any(
            target_os = "macos",
            target_os = "windows",
            all(target_os = "linux", not(target_env = "ohos"))
        ))]
        {
            self.share_audio
                && self.flags[2]
                && self.capture.as_ref()
                    .and_then(|c| c.stream.as_ref())
                    .is_some_and(|s| s.audio_active())
        }
        #[cfg(not(any(
            target_os = "macos",
            target_os = "windows",
            all(target_os = "linux", not(target_env = "ohos"))
        )))]
        {
            false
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
            MeetUiAction::SetMicrophone(value) => {
                self.update(cx, *value, camera, screen);
                if *value {
                    self.recover_input(cx, true, mic_clock_ms());
                }
            }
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
    fn tick(&mut self, cx: &mut Cx) -> bool {
        if DESKTOP {
            self.recover_input(cx, false, mic_clock_ms());
        }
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
        if self.bridge.audio.is_whisper_mode() || (publishing && self.flags[0]) {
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

// Baseline bitstreams with Exp-Golomb IDs 0 and 1.
#[cfg(test)]
const SPS0: &[u8] = &[0x67, 0x42, 0xe0, 0x2a, 0xda, 0x79];
#[cfg(test)]
const SPS0_NEW: &[u8] = &[0x67, 0x42, 0xe0, 0x2a, 0xda, 0x7b];
#[cfg(test)]
const SPS1: &[u8] = &[0x67, 0x42, 0xe0, 0x2a, 0x5a, 0x79];
#[cfg(test)]
const PPS0: &[u8] = &[0x68, 0xce, 0x3c, 0x80];
#[cfg(test)]
const PPS1: &[u8] = &[0x68, 0x4a, 0x3c, 0x80];
#[cfg(test)]
const IDR0: &[u8] = &[0x65, 0x88, 0x84, 0x21];
#[cfg(test)]
const IDR1: &[u8] = &[0x65, 0x88, 0x44, 0x21];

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
        let previous = known_passcode(code.digits());
        let raw = serde_json::json!({"type":MATRIX_MEETING_INVITE_EVENT,"content":invite});
        let mut visible = serde_json::json!({"type":"m.room.message","content":invite_fallback(&invite,"$source")});
        for event in [&raw, &visible] {
            assert_eq!(
                parse_timeline_invite(&event.to_string()).as_ref(),
                Some(&invite)
            );
        }
        assert_eq!(known_passcode(code.digits()), previous);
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
            personal_agent_count: 0,
            personal_agents: Vec::new(),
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

    fn annex(units: &[&[u8]]) -> Vec<u8> {
        let mut packet = Vec::new();
        for nal in units {
            packet.extend_from_slice(&[0, 0, 0, 1]);
            packet.extend_from_slice(nal);
        }
        packet
    }

    #[test]
    fn decoder_only_installs_changed_parameter_pairs_on_idr() {
        let mut refs = References::default();
        let mut first = annex(&[&[9, 1], SPS0, PPS0, IDR0, &[12, 0xff]]);
        assert_eq!(refs.prepare(&mut first), Prepare::Decode);
        assert_eq!(first, annex(&[SPS0, PPS0, IDR0]));
        let mut duplicate = annex(&[SPS0, PPS0, IDR0, IDR0]);
        assert_eq!(refs.prepare(&mut duplicate), Prepare::Decode);
        assert_eq!(duplicate, annex(&[IDR0, IDR0]));
        let prior = refs.active;
        assert_eq!(
            refs.prepare(&mut annex(&[&[6, 2], PPS0])),
            Prepare::Metadata
        );
        assert_eq!(refs.active, prior);

        // A replacement using the same SPS ID invalidates the old PPS.
        assert_eq!(refs.prepare(&mut annex(&[SPS0_NEW])), Prepare::Metadata);
        assert!(refs.pictures.is_empty());
        assert_eq!(refs.prepare(&mut annex(&[IDR0])), Prepare::RequestPli);
        assert_eq!(refs.prepare(&mut annex(&[PPS0])), Prepare::Metadata);
        let mut recovery = annex(&[IDR0]);
        assert_eq!(refs.prepare(&mut recovery), Prepare::Decode);
        assert_eq!(recovery, annex(&[SPS0_NEW, PPS0, IDR0]));
        assert_ne!(refs.active, prior);

        // Same IDs, changed PPS bytes also require installation exactly once.
        let changed = &[0x68, 0xce, 0x3c, 0x81];
        let mut updated = annex(&[SPS0_NEW, changed, IDR0]);
        assert_eq!(refs.prepare(&mut updated), Prepare::Decode);
        assert_eq!(updated, annex(&[SPS0_NEW, changed, IDR0]));
        assert_eq!(refs.prepare(&mut updated), Prepare::Decode);
        assert_eq!(updated, annex(&[IDR0]));
    }

    #[test]
    fn decoder_rejects_partial_switch_bad_second_slice_and_unknown_remap() {
        let mut refs = References::default();
        for invalid in [
            annex(&[SPS1, IDR1]),
            annex(&[SPS1, IDR0]),
            annex(&[PPS0, IDR0]),
            annex(&[SPS0, PPS0, IDR1]),
            annex(&[SPS0, PPS0, IDR0, IDR1]),
            annex(&[IDR0, &[0x65, 1]]),
            annex(&[&[0x65, 0xe0, 2, 3]]), // IDR carrying a P slice
            annex(&[SPS0, PPS0, SPS0_NEW, IDR0]),
        ] {
            assert_eq!(
                refs.prepare(&mut annex(&[SPS0, PPS0, IDR0])),
                Prepare::Decode
            );
            let mut packet = invalid.clone();
            assert_eq!(refs.prepare(&mut packet), Prepare::RequestPli);
            assert_eq!(packet, invalid);
            assert!(refs.active.is_none());
        }
        let mut switch = annex(&[SPS1, PPS1, IDR1]);
        assert_eq!(refs.prepare(&mut switch), Prepare::Decode);
        assert_eq!(switch, annex(&[SPS1, PPS1, IDR1]));
        assert_eq!(refs.prepare(&mut switch), Prepare::Decode);
        assert_eq!(switch, annex(&[IDR1]));

        let mut refs = References::default();
        assert_eq!(
            refs.prepare(&mut annex(&[SPS0, PPS0, IDR0])),
            Prepare::Decode
        );
        let remap = &[0x68, 0xa4, 0x3c, 0x80]; // PPS 0 now refers to absent SPS 1
        assert_eq!(refs.prepare(&mut annex(&[remap])), Prepare::Metadata);
        assert_eq!(refs.prepare(&mut annex(&[IDR0])), Prepare::RequestPli);
    }

    #[test]
    fn decoder_bounds_rbsp_ids_and_forgets_corrupt_sets() {
        assert_eq!(parse_sps_id(&[0x67, 0, 0, 3, 1, 0xc0]), Some(0));
        assert_eq!(parse_sps_id(&[0x67, 0, 0, 3, 4, 0xc0]), None);
        assert_eq!(parse_sps_id(&[0x67, 66, 0, 42, 0x04, 0x10]), Some(31));
        assert_eq!(parse_sps_id(&[0x67, 66, 0, 42, 0x04, 0x30]), None); // id 32
        assert_eq!(parse_sps_id(&[0x67, 66, 0, 42, 0x8e, 0x10]), None); // log2 minus 4 = 13
        assert_eq!(parse_pps_ids(&[0x68, 0, 0x80, 0xc0, 0x80]), None); // id 256
        assert_eq!(parse_idr_pps_id(&[0x65, 0xb0, 0x08, 0x0c]), None);
        let mut big_sps = SPS0.to_vec();
        let mut big_pps = PPS0.to_vec();
        big_sps.resize(4097, 42);
        big_pps.resize(4097, 42);
        for bad in [&[0x67, 66, 1][..], &[0x68, 1], &big_sps, &big_pps] {
            let mut refs = References::default();
            assert_eq!(
                refs.prepare(&mut annex(&[SPS0, PPS0, IDR0])),
                Prepare::Decode
            );
            assert_eq!(refs.prepare(&mut annex(&[bad])), Prepare::Metadata);
            assert!(refs.pictures.is_empty());
            assert_eq!(refs.prepare(&mut annex(&[IDR0])), Prepare::RequestPli);
        }
    }

    #[test]
    fn decoder_resets_only_ended_sources_across_roster_changes() {
        let mut presenter = participant("a");
        presenter.screen_sharing = true;
        let mut muted = presenter.clone();
        muted.video_muted = true;
        let mut stopped = participant("b");
        let mut sharing = stopped.clone();
        sharing.screen_sharing = true;
        stopped.speaking_level = 0.9;
        let previous = vec![presenter, sharing, participant("left")];
        let next = vec![stopped, muted];
        let mut resets = Vec::new();
        ended_sources(&previous, &next, |id, screen| {
            resets.push((id.to_owned(), screen))
        });
        assert_eq!(
            resets,
            vec![
                ("a".into(), false),
                ("b".into(), true),
                ("left".into(), false),
                ("left".into(), true)
            ]
        );
        ended_sources(&next, &next, |_, _| panic!("stable roster reset"));
    }

    // MediaBridge::receive and next_recovery are private to hagency-rtc.
    // Model those two RTC endpoints, using the real decoded-frame mailbox.
    #[derive(Default)]
    struct TestDecoderBridge {
        media: MediaBridge,
        input: std::cell::RefCell<VecDeque<VideoAccessUnit>>,
        requests: std::cell::RefCell<Vec<DecoderTrack>>,
    }

    impl DecoderBridge for TestDecoderBridge {
        fn media(&self) -> &MediaBridge {
            &self.media
        }

        fn incoming(&self) -> Option<VideoAccessUnit> {
            self.input.borrow_mut().pop_front()
        }

        fn request_pli(&self, track: &DecoderTrack) {
            self.requests.borrow_mut().push(track.clone());
            self.media.request_remote_pli(&track.0, track.1);
        }
    }

    impl TestDecoderBridge {
        fn enqueue(&self, screen: bool, pts_us: u64, units: &[&[u8]]) {
            self.input.borrow_mut().push_back(VideoAccessUnit {
                peer_id: "peer".into(),
                is_screen_share: screen,
                pts_us,
                annex_b: annex(units),
            });
        }
    }

    #[test]
    fn mute_fences_queued_and_in_flight_idr_and_keeps_other_tracks_ordered() {
        let bridge = TestDecoderBridge::default();
        let mut fence = TrackFence::default();
        let mut cache = DecoderCache::new();
        let mut retired = Vec::new();
        let camera = ("peer".to_owned(), false);
        let mut old = DecoderState::default();
        // Pause after prepare, exactly where a VT decode could straddle mute.
        bridge.enqueue(false, 1, &[SPS0, PPS0, IDR0]);
        let mut inflight = fence.next(&bridge, &mut cache, &mut retired).unwrap();
        assert_eq!(old.refs.prepare(&mut inflight.annex_b), Prepare::Decode);
        let mut pixels = small_frame(1);
        pixels.is_screen_share = false;
        assert!(bridge.media.push_decoded(pixels.clone()));
        assert!(bridge.media.push_decoded(small_frame(2)));
        bridge.enqueue(true, 2, &[SPS1, PPS1, IDR1]);
        bridge.enqueue(false, 3, &[SPS0, PPS0, IDR0]);
        bridge.enqueue(true, 4, &[IDR1]);

        fence.reset(&HashSet::from([camera.clone()]), &bridge);
        assert_eq!(fence.epoch(&camera), 1);
        bridge.enqueue(false, 5, &[IDR0]);
        drop(fence.commit(
            &bridge,
            &mut cache,
            inflight,
            old,
            Prepare::Decode,
            Some(pixels),
        ));
        assert!(cache.is_empty());
        assert!(bridge.media.pop_frame().is_none());
        let frames = fence.take_frames(&bridge.media);
        assert_eq!(frames.len(), 1);
        assert!(frames[0].is_screen_share && frames[0].pts_us == 2);

        for pts in [2, 4] {
            let job = fence.next(&bridge, &mut cache, &mut retired).unwrap();
            assert!(job.track.1 && job.epoch == 0 && job.pts_us == pts);
        }
        let mut fresh = fence.next(&bridge, &mut cache, &mut retired).unwrap();
        assert_eq!((fresh.epoch, fresh.pts_us), (1, 5));
        assert_eq!(fresh.track, camera);
        assert!(bridge.requests.borrow().is_empty());
        let mut state = DecoderState::default();
        let outcome = state.refs.prepare(&mut fresh.annex_b);
        assert_eq!(outcome, Prepare::RequestPli);
        drop(fence.commit(&bridge, &mut cache, fresh, state, outcome, None));
        assert_eq!(bridge.requests.borrow().as_slice(), &[camera]);
        assert!(fence.next(&bridge, &mut cache, &mut retired).is_none());
    }

    #[test]
    fn paused_decoder_caps_backlog_and_requests_one_refresh_per_overflow() {
        let bridge = TestDecoderBridge::default();
        let mut fence = TrackFence::default();
        let mut cache = DecoderCache::new();
        let mut retired = Vec::new();
        let camera = HashSet::from([("peer".to_owned(), false)]);
        let screen = ("peer".to_owned(), true);
        let mut old = DecoderState::default();
        assert_eq!(
            old.refs.prepare(&mut annex(&[SPS0, PPS0, IDR0])),
            Prepare::Decode
        );
        cache.push_back((screen.clone(), old));
        // The worker never runs between the unrelated roster changes.
        for batch in 0..5 {
            for i in 0..64 {
                bridge.enqueue(true, batch * 64 + i, &[IDR0]);
            }
            fence.reset(&camera, &bridge);
            assert!(fence.staged_encoded.len() <= MAX_STAGED_JOBS);
            assert!(fence.staged_bytes <= MAX_STAGED_BYTES);
            if batch == 1 {
                assert_eq!(fence.staged_encoded.len(), MAX_STAGED_JOBS);
                assert!(bridge.requests.borrow().is_empty());
            }
        }
        // 320 staged jobs cross the 128-job limit twice.
        assert_eq!(
            bridge.requests.borrow().as_slice(),
            &[screen.clone(), screen.clone()]
        );
        let mut job = fence.next(&bridge, &mut cache, &mut retired).unwrap();
        assert!(cache.is_empty() && retired.len() == 1);
        assert!(job.epoch > 0 && job.epoch == fence.epoch(&screen));
        let mut fresh = DecoderState::default();
        let outcome = fresh.refs.prepare(&mut job.annex_b);
        assert_eq!(outcome, Prepare::RequestPli);
        drop(fence.commit(&bridge, &mut cache, job, fresh, outcome, None));
        assert_eq!(bridge.requests.borrow().len(), 2);
        while fence.next(&bridge, &mut cache, &mut retired).is_some() {}
        assert_eq!(fence.staged_bytes, 0);

        bridge.enqueue(true, 321, &[SPS0, PPS0, IDR0]);
        let mut job = fence.next(&bridge, &mut cache, &mut retired).unwrap();
        let mut recovered = cache.pop_front().unwrap().1;
        let outcome = recovered.refs.prepare(&mut job.annex_b);
        assert_eq!(outcome, Prepare::Decode);
        drop(fence.commit(&bridge, &mut cache, job, recovered, outcome, None));
        assert!(!fence.last_pli.contains_key(&screen));

        // A full byte budget overflows at two jobs, well below the count limit.
        let mut big = fence.tag(VideoAccessUnit {
            peer_id: screen.0.clone(),
            is_screen_share: true,
            pts_us: 322,
            annex_b: Vec::with_capacity(MAX_STAGED_BYTES),
        });
        big.annex_b.extend_from_slice(IDR0);
        fence.stage(big, &bridge);
        assert_eq!(fence.staged_bytes, MAX_STAGED_BYTES);
        bridge.enqueue(true, 323, &[IDR0]);
        fence.reset(&camera, &bridge);
        assert_eq!(bridge.requests.borrow().len(), 3);
        assert_eq!(fence.staged_encoded.len(), 1);
        assert!(fence.staged_bytes < MAX_STAGED_BYTES);
        assert_eq!(
            fence
                .next(&bridge, &mut cache, &mut retired)
                .unwrap()
                .pts_us,
            323
        );
        assert!(cache.is_empty());
        assert_eq!(fence.staged_bytes, 0);
    }

    #[test]
    fn repeated_resets_purge_staging_and_prior_decoder_before_next_wake() {
        let bridge = TestDecoderBridge::default();
        let mut fence = TrackFence::default();
        let mut cache = DecoderCache::new();
        let mut retired = Vec::new();
        let screen = ("peer".to_owned(), true);
        let mut state = DecoderState::default();
        assert_eq!(
            state.refs.prepare(&mut annex(&[SPS0, PPS0, IDR0])),
            Prepare::Decode
        );
        cache.push_back((screen.clone(), state));
        bridge.enqueue(true, 1, &[SPS0, PPS0, IDR0]);
        assert!(bridge.media.push_decoded(small_frame(1)));
        fence.reset(&HashSet::from([("peer".to_owned(), false)]), &bridge);
        assert_eq!(fence.staged_encoded.len(), 1);
        assert_eq!(fence.staged_frames.len(), 1);
        fence.reset(&HashSet::from([screen.clone()]), &bridge);
        fence.reset(&HashSet::from([screen.clone()]), &bridge);
        assert_eq!(fence.epoch(&screen), 2);
        assert!(fence.next(&bridge, &mut cache, &mut retired).is_none());
        assert!(cache.is_empty() && retired.len() == 1);
        assert!(fence.take_frames(&bridge.media).is_empty());
    }

    #[test]
    fn evicting_the_staged_refresh_rearms_pli_and_coalesces_following_deltas() {
        let bridge = TestDecoderBridge::default();
        let mut fence = TrackFence::default();
        let camera = HashSet::from([("peer".to_owned(), false)]);
        let screen = ("peer".to_owned(), true);
        let delta = &[0x41, 0xe0, 9];
        // The decoder is paused. Unrelated camera resets move screen AUs
        // into staging in batches of at most 64.
        for pts in 0..=128 {
            bridge.enqueue(true, pts, &[delta]);
        }
        for _ in 0..3 {
            fence.reset(&camera, &bridge);
        }
        assert_eq!(bridge.requests.borrow().as_slice(), &[screen.clone()]);

        // RTC has now fulfilled the first PLI, but the refresh is still
        // behind the fence when the next chain is evicted.
        bridge.enqueue(true, 129, &[SPS0, PPS0, IDR0]);
        for pts in 130..256 {
            bridge.enqueue(true, pts, &[delta]);
        }
        fence.reset(&camera, &bridge);
        fence.reset(&camera, &bridge);
        assert_eq!(fence.staged_encoded.len(), MAX_STAGED_JOBS);
        assert_eq!(fence.staged_encoded[1].annex_b, annex(&[SPS0, PPS0, IDR0]));
        assert_eq!(bridge.requests.borrow().len(), 1);
        for pts in 256..260 {
            bridge.enqueue(true, pts, &[delta]);
        }
        fence.reset(&camera, &bridge);
        assert_eq!(fence.epoch(&screen), 2);
        assert_eq!(fence.staged_encoded.len(), 4);

        let mut cache = DecoderCache::new();
        let mut retired = Vec::new();
        let mut drain = |fence: &mut TrackFence| {
            while let Some(mut job) = fence.next(&bridge, &mut cache, &mut retired) {
                assert!(job.pts_us >= 256);
                let mut state = cache.pop_front().unwrap_or_default().1;
                let outcome = state.refs.prepare(&mut job.annex_b);
                assert_eq!(outcome, Prepare::RequestPli);
                drop(fence.commit(&bridge, &mut cache, job, state, outcome, None));
            }
        };
        drain(&mut fence);
        assert_eq!(
            bridge.requests.borrow().as_slice(),
            &[screen.clone(), screen.clone()]
        );
        // Advance past the cooldown without sleeping. Continued deltas
        // must be able to retry even if no further overflow occurs.
        fence
            .last_pli
            .insert(screen, Instant::now() - Duration::from_millis(251));
        bridge.enqueue(true, 260, &[delta]);
        bridge.enqueue(true, 261, &[delta]);
        drain(&mut fence);
        assert_eq!(bridge.requests.borrow().len(), 3);
    }

    #[test]
    fn decoder_validates_each_delta_slice_against_the_active_pps() {
        let mut refs = References::default();
        let delta0 = &[0x41, 0xe0, 9];
        let delta1 = &[0x41, 0xd4, 9];
        // Both bindings are cached. Only PPS0 is active for these deltas.
        assert_eq!(
            refs.prepare(&mut annex(&[SPS1, PPS1, IDR1])),
            Prepare::Decode
        );
        for mut bad in [
            annex(&[delta1]),
            annex(&[delta0, delta1]),
            annex(&[delta1, delta0]),
            annex(&[delta0, &[0x42, 0xd4, 9]]),
            annex(&[&[0x41, 0x8b, 0xc0]]),       // slice_type 10
            annex(&[&[0x41, 0xc0, 0x20, 0x30]]), // PPS 256
            annex(&[&[0x41, 0xc0]]),             // truncated PPS
            annex(&[&[0x41, 0, 0, 3, 4]]),       // invalid emulation prevention
        ] {
            assert_eq!(
                refs.prepare(&mut annex(&[SPS0, PPS0, IDR0])),
                Prepare::Decode
            );
            assert_eq!(refs.prepare(&mut annex(&[delta0, delta0])), Prepare::Decode);
            assert_eq!(refs.prepare(&mut bad), Prepare::RequestPli);
            assert!(refs.active.is_none());
        }
        assert_eq!(refs.prepare(&mut annex(&[IDR1])), Prepare::Decode);
        assert_eq!(refs.prepare(&mut annex(&[delta1])), Prepare::Decode);
        assert_eq!(parse_delta_pps_id(&[0x42, 0x8a, 0xc0]), Some(0));
        assert_eq!(parse_delta_pps_id(&[0x41, 0xc0, 0x20, 0x10]), Some(255));
    }

    #[test]
    fn decoder_waits_for_parameter_sets_and_idr_after_reference_loss() {
        let mut refs = References::default();
        let mut delta = annex(&[&[0x41, 0xe0, 9]]);
        assert_eq!(refs.prepare(&mut delta), Prepare::RequestPli);
        assert_eq!(refs.prepare(&mut annex(&[IDR0])), Prepare::RequestPli);
        assert_eq!(refs.prepare(&mut annex(&[SPS0, PPS0])), Prepare::Metadata);
        assert_eq!(refs.prepare(&mut delta), Prepare::RequestPli);
        let mut idr = annex(&[IDR0]);
        assert_eq!(refs.prepare(&mut idr), Prepare::Decode);
        assert_eq!(idr, annex(&[SPS0, PPS0, IDR0]));
        assert_eq!(refs.prepare(&mut delta), Prepare::Decode);
        refs.active = None;
        assert_eq!(refs.prepare(&mut delta), Prepare::RequestPli);
        assert_eq!(refs.prepare(&mut idr), Prepare::Decode);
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
    fn signal_delivers_latest_screen_without_timer() {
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

    fn agent_state(name: &str) -> AppState {
        let mut state = AppState::default();
        state.agent_access.agent_registry.register(
            matrix_sdk::ruma::UserId::parse("@bound:example.org").unwrap(),
            crate::agent_access::model::AgentEntry {
                display_name: Some(name.into()),
                ..Default::default()
            },
        );
        state
    }

    fn select_agent(cx: &mut Cx, c: &mut Coordinator, active: bool) {
        agent_action(
            cx,
            c,
            MeetUiAction::TogglePersonalAgent {
                agent_id: "@bound:example.org".into(),
                active,
            },
        );
    }

    fn agent_action(cx: &mut Cx, c: &mut Coordinator, action: MeetUiAction) {
        let actions: ActionsBuf = vec![Box::new(action)];
        c.actions(cx, &WidgetRef::empty(), &agent_state("Muse"), &actions);
    }

    #[test]
    fn registry_refresh_preserves_selection_by_id_and_retracts_removed_agents() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (mut c, rx) = stage_coordinator(&mut cx);
        meeting_action(&mut cx, &mut c, MeetUiAction::SetPrivateWhisper(true));
        assert!(c.personal_agents.is_empty() && !c.media.bridge.audio.is_whisper_mode());
        assert!(rx.try_recv().is_err());
        c.load_personal_agents(&mut cx, &agent_state(" "));
        assert_eq!(c.personal_agents[0].name, "bound");
        c.personal_agents[0].active = true;
        c.load_personal_agents(&mut cx, &agent_state("New name"));
        assert!(c.personal_agents[0].active);
        assert!(
            matches!(rx.try_recv(), Ok(Signal::UpdatePersonalAgents { agents }) if agents == ["New name"])
        );
        c.load_personal_agents(&mut cx, &agent_state("New name"));
        assert!(rx.try_recv().is_err());
        c.load_personal_agents(&mut cx, &AppState::default());
        assert!(c.personal_agents.is_empty());
        assert!(
            matches!(rx.try_recv(), Ok(Signal::UpdatePersonalAgents { agents }) if agents.is_empty())
        );
    }

    #[test]
    fn personal_agents_publish_the_tile_badge_and_accept_remote_rosters() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (mut c, rx) = stage_coordinator(&mut cx);
        let stage = c.stage(&cx);
        select_agent(&mut cx, &mut c, true);
        assert!(
            matches!(rx.try_recv(), Ok(Signal::UpdatePersonalAgents {agents}) if agents == ["Muse"])
        );
        assert_eq!(c.peers[0].personal_agent_count, 1);
        assert_eq!(c.peers[0].personal_agents, ["Muse"]);
        // Tile content is materialized by MeetingStageView during layout.
        {
            use makepad_widgets::makepad_draw::cx_draw::CxDraw;
            let size = dvec2(1180., 760.);
            cx.display_context.screen_size = size;
            let pass = DrawPass::new(&mut cx);
            pass.set_size(&mut cx, size);
            let mut list = DrawList2d::new(&mut cx);
            let event = DrawEvent {
                redraw_all: true,
                ..Default::default()
            };
            let mut draw = CxDraw::new(&mut cx, &event);
            let mut canvas = Cx2d::new(&mut draw);
            canvas.begin_pass(&pass, None);
            list.begin_always(&mut canvas);
            canvas.begin_root_turtle(size, Layout::flow_down());
            stage.draw_all(&mut canvas, &mut Scope::empty());
            canvas.end_pass_sized_turtle();
            list.end(&mut canvas);
            canvas.end_pass(&pass);
        }
        assert!(stage.widget(&cx, ids!(main_tile.agent_badge)).visible());
        assert_eq!(stage.widget(&cx, ids!(main_tile.agent_count)).text(), "1");
        c.update_roster(vec![participant("me"), participant("other")]);
        assert_eq!(c.peers[0].personal_agent_count, 1);
        c.apply_server_signal(
            &mut cx,
            ServerSignalMsg::PeerAgentsUpdated {
                peer_id: "other".into(),
                personal_agent_count: 2,
                personal_agents: vec!["Claude".into(), "WorkBuddy".into()],
            },
        );
        assert_eq!(c.peers[1].personal_agent_count, 2);
        assert_eq!(c.peers[1].personal_agents, ["Claude", "WorkBuddy"]);
        select_agent(&mut cx, &mut c, false);
        assert_eq!(c.peers[0].personal_agent_count, 0);
        assert!(
            matches!(rx.try_recv(),Ok(Signal::UpdatePersonalAgents {agents}) if agents.is_empty())
        );
    }

    #[test]
    fn whisper_requires_selection_and_discards_audio_when_last_recipient_disappears() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        for removed in [false, true] {
            let (mut c, rx) = stage_coordinator(&mut cx);
            let bridge = c.media.bridge.clone();
            agent_action(&mut cx, &mut c, MeetUiAction::SetPrivateWhisper(true));
            assert!(!c.personal_agents.is_empty() && !bridge.audio.is_whisper_mode());
            assert!(rx.try_recv().is_err());
            select_agent(&mut cx, &mut c, true);
            c.begin_advisor(&mut cx, "room");
            c.media.flags[0] = true;
            c.media.mic_enabled.store(true, Ordering::Release);
            c.media.publishing.store(true, Ordering::Release);
            agent_action(&mut cx, &mut c, MeetUiAction::SetPrivateWhisper(true));
            assert!(bridge.audio.is_whisper_mode());
            bridge.audio.push_mic_pcm_f32(&vec![0.25; 16000]);
            if removed {
                c.load_personal_agents(&mut cx, &AppState::default());
            } else {
                select_agent(&mut cx, &mut c, false);
            }
            assert!(!bridge.audio.is_whisper_mode());
            assert!(bridge.audio.take_whisper_pcm_16k().is_empty());
            assert!(!c.media.flags[0] && !c.media.mic_enabled.load(Ordering::Acquire));
            assert!(c.peers[0].audio_muted && c.peers[0].personal_agent_count == 0);
            assert!(rx.try_iter().all(|msg| matches!(
                msg,
                Signal::UpdatePersonalAgents { .. }
                    | Signal::UpdateMediaState {
                        audio_muted: true,
                        ..
                    }
            )));
            bridge.audio.push_mic_pcm_f32(&[0.25; 7200]);
            assert!(
                !bridge
                    .audio
                    .read_mic(&mut [0.; hagency_rtc::audio::SAMPLES])
            );
            let stage = c.stage(&cx);
            assert!(!stage.widget(&cx, ids!(whisper_banner)).visible());
            assert!(
                stage
                    .view(&cx, ids!(advisor_feed))
                    .borrow()
                    .unwrap()
                    .children
                    .is_empty()
            );
        }
    }

    #[test]
    fn whisper_never_publishes_audio_or_private_advice_and_guards_the_tail() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (mut c, rx) = stage_coordinator(&mut cx);
        select_agent(&mut cx, &mut c, true);
        assert!(matches!(
            rx.try_recv(),
            Ok(Signal::UpdatePersonalAgents { .. })
        ));
        c.begin_advisor(&mut cx, "room");
        let stage = c.stage(&cx);
        let bridge = c.media.bridge.clone();
        let mut block = [0.; hagency_rtc::audio::SAMPLES];
        c.media.flags[0] = true;
        let mut input = c.media.input_callback();
        let info = AudioInfo {
            device_id: AudioDeviceId::default(),
            time: None,
            sample_rate: 48000.,
        };
        let chunk = AudioBuffer::from_data(vec![0.2; 960], 1);
        input(info, &chunk);
        assert!(c.media.last_mic_cb_ms.load(Ordering::Acquire) > 0);
        assert!(!bridge.audio.read_mic(&mut block));
        c.media.mic_enabled.store(true, Ordering::Release);
        c.media.publishing.store(true, Ordering::Release);
        input(info, &chunk);
        agent_action(&mut cx, &mut c, MeetUiAction::SetPrivateWhisper(true));
        assert!(bridge.audio.is_whisper_mode() && c.peers[0].audio_muted);
        assert!(stage.widget(&cx, ids!(whisper_banner)).visible());
        assert!(matches!(
            rx.try_recv(),
            Ok(Signal::UpdateMediaState {
                audio_muted: true,
                ..
            })
        ));
        for _ in 0..15 {
            input(info, &chunk);
        }
        assert!(bridge.audio.whisper_rms() > 0.1 && !bridge.audio.read_mic(&mut block));
        agent_action(&mut cx, &mut c, MeetUiAction::SetPrivateWhisper(false));
        assert!(!bridge.audio.is_whisper_mode() && !c.peers[0].audio_muted);
        assert!(!stage.widget(&cx, ids!(whisper_banner)).visible());
        assert!(matches!(
            rx.try_recv(),
            Ok(Signal::UpdateMediaState {
                audio_muted: false,
                ..
            })
        ));
        let rows = stage
            .view(&cx, ids!(advisor_feed))
            .borrow()
            .unwrap()
            .children
            .clone();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].1.widget(&cx, ids!(insight_label)).text(),
            "私密补课"
        );
        assert!(
            rows[0]
                .1
                .widget(&cx, ids!(insight_title))
                .text()
                .contains("0.3s")
        );
        assert!(rx.try_recv().is_err());
        assert!(bridge.audio.take_whisper_pcm_16k().is_empty());
        bridge.audio.push_mic_pcm_f32(&[0.3; 7200]);
        assert!(!bridge.audio.read_mic(&mut block));
        bridge.audio.push_mic_pcm_f32(&[0.4; 960]);
        assert!(bridge.audio.read_mic(&mut block) && block.iter().all(|s| *s == 0.4));
        c.media.flags[0] = false;
        agent_action(&mut cx, &mut c, MeetUiAction::SetPrivateWhisper(true));
        c.media.mic_enabled.store(false, Ordering::Release);
        c.media.publishing.store(false, Ordering::Release);
        input(info, &chunk);
        assert_eq!(bridge.audio.take_whisper_pcm_16k().len(), 320);
        meeting_action(&mut cx, &mut c, MeetUiAction::SetMicrophone(true));
        assert!(!c.media.flags[0]);
        c.close(&mut cx, &WidgetRef::empty());
        assert!(!bridge.audio.is_whisper_mode() && !bridge.audio.read_mic(&mut block));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn requesting_whisper_permission_never_arms_public_unmute() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (mut c, rx) = stage_coordinator(&mut cx);
        select_agent(&mut cx, &mut c, true);
        assert!(matches!(
            rx.try_recv(),
            Ok(Signal::UpdatePersonalAgents { .. })
        ));
        c.media.test_access = Some([AvAccess::Requestable; 2]);
        agent_action(&mut cx, &mut c, MeetUiAction::SetPrivateWhisper(true));
        assert!(c.media.mic_request.is_some() && !c.media.pending_mic_enable);
        assert!(!c.media.bridge.audio.is_whisper_mode() && !c.media.flags[0]);
        assert!(rx.try_recv().is_err());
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
        c.sync_screen_context();
        assert!(c.advisor.as_ref().unwrap().memory().screen.is_some());
        c.media.flags[2] = false;
        c.sync_screen_context();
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
                assert_eq!(stage.widget(&cx, ids!(mute)).text(), "对外麦");
                let mut off = [-1.];
                stage
                    .button(&cx, ids!(mute))
                    .borrow()
                    .unwrap()
                    .draw_bg
                    .get_instance(&mut cx, id!(off_state), &mut off);
                assert_eq!(off, [1.]);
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
    fn screen_audio_is_opt_out_and_never_reports_live_without_a_source() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (mut c, _rx) = stage_coordinator(&mut cx);
        assert!(c.media.share_audio);
        for enabled in [false, true, false] {
            meeting_action(&mut cx, &mut c, MeetUiAction::SetScreenShareAudio(enabled));
            assert_eq!(c.media.share_audio, enabled);
            assert!(!c.media.screen_audio_active);
        }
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
        c.apply_agenda(&mut cx, &WidgetRef::default(), DEFAULT_FALLBACK_CALL_BASE, vec![info.clone()]);
        assert_eq!(c.agenda[0].passcode.as_deref(), Some("001234"));
        assert!(c.agenda[0].host_passcode.is_none());
        let clean = c.joined_meeting(info);
        let invite = MatrixMeetingInviteContent::from_meeting(&clean).unwrap();
        assert_eq!(invite.passcode.as_deref(), Some("001234"));
        assert!(clean.host_passcode.is_none());
        assert!(!serde_json::to_string(&invite).unwrap().contains("991100"));
        let text = invitation(&clean);
        assert!(!text.contains("991100"));
        assert!(text.contains("会议密码：001234") && text.contains("Passcode: 001234"));
        assert!(text.contains(&invite.join_url));
        let base = call_link::override_base().unwrap_or_else(|| "https://meeting.hagency.org".to_owned());
        assert_eq!(invite.join_url, format!("{base}/j/{}", code.digits()));
        let mut me = participant("me");
        c.connected_controls(&clean, &me);
        assert_eq!(c.entered_host_passcode.as_deref(), Some("991100"));
        me.role = ParticipantRole::Member;
        c.connected_controls(&clean, &me);
        assert!(c.entered_host_passcode.is_none());
    }

    #[test]
    fn guest_pins_survive_login_without_exposing_other_accounts() {
        let mut pins = Passcodes::read(None, None, "");
        let code = MeetingCode::from_prefix8("67219944").unwrap();
        let id = code.digits();
        pins.update(id, Some("012345"));
        pins.account = Some("@alice:example.org".into());
        pins.refresh_account();
        assert_eq!(pins.get(id), Some("012345"));
        pins.update(id, Some("012345"));
        assert_eq!(pins.lookup(pins.account.as_deref(), id), Some("012345"));
        pins.update(id, Some("112233"));
        assert_eq!(pins.get(id), Some("112233"));
        pins.account = Some("@bob:example.org".into());
        assert_eq!(pins.get(id), Some("012345"));
        pins.update(id, None);
        assert_eq!(pins.get(id), None);
        pins.account = Some("@alice:example.org".into());
        assert_eq!(pins.get(id), Some("112233"));
    }

    #[test]
    fn typed_code_fills_remembered_pin_and_editing_switches_meetings() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let ui = join_test_ui(&mut cx);
        let mut c = Coordinator::default();
        c.open_dialog(&mut cx, &ui, &AppState::default(), false, false);
        let dialog = c.dialog.as_ref().unwrap();
        let join = dialog.widget(&cx, ids!(join_dialog));
        let input = join.widget(&cx, ids!(code));
        let pin = join.widget(&cx, ids!(passcode));
        let type_code = |cx: &mut Cx, digits: &str| {
            input.set_text(cx, digits);
            let actions = cx.capture_actions(|cx| {
                cx.widget_action(input.widget_uid(), TextInputAction::Changed(digits.into()))
            });
            dialog.handle_event(cx, &Event::Actions(actions), &mut Scope::empty());
        };
        let code = MeetingCode::from_prefix8("67719944").unwrap();
        let other = MeetingCode::from_prefix8("67719945").unwrap();
        remember_passcode(code.digits(), Some("004321"));
        type_code(&mut cx, code.digits());
        assert_eq!(pin.text(), "004321");
        type_code(&mut cx, other.digits());
        assert!(pin.text().is_empty());
        pin.set_text(&mut cx, "995566");
        type_code(&mut cx, code.digits());
        assert_eq!(pin.text(), "995566");
        forget_passcode(code.digits());
        c.close_dialog(&mut cx, &ui);
    }

    #[test]
    fn saved_passcodes_survive_restart_are_private_and_evict_old_entries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("meeting_passcodes.json");
        let owner = Some("@alice:example.org".to_owned());
        let mut store = Passcodes::read(None, owner.clone(), "");
        let first = MeetingCode::from_prefix8("12345000").unwrap();
        for n in 0..MAX_PASSCODES {
            let code = MeetingCode::from_prefix8(&(12345000 + n).to_string()).unwrap();
            store.update(code.digits(), Some("000123"));
        }
        let latest = MeetingCode::from_prefix8("62182346").unwrap();
        store.path = Some(path.clone());
        store.update(latest.digits(), Some("001234"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let mut reloaded = Passcodes::read(Some(path.clone()), owner.clone(), "");
        assert_eq!(reloaded.saved.len(), MAX_PASSCODES);
        assert_eq!(reloaded.get(first.digits()), None);
        assert_eq!(reloaded.get(latest.digits()), Some("001234"));
        let other = Passcodes::read(
            Some(path.clone()),
            None,
            &format!("{}:013579", first.formatted()),
        );
        assert_eq!(other.get(latest.digits()), None);
        assert_eq!(other.get(first.digits()), Some("013579"));
        reloaded.update(latest.digits(), None);
        let again = Passcodes::read(Some(path), owner, "");
        assert_eq!(again.get(latest.digits()), None);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn hub_joins_without_preview_for_saved_pins_and_passwordless_rooms() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let ui = join_test_ui(&mut cx);
        let state = AppState::default();
        for (prefix, protected) in [("67893421", true), ("67893422", false)] {
            let mut info = agenda_meeting(prefix);
            info.has_passcode = protected;
            let code = MeetingCode::parse(&info.meeting_code).unwrap();
            if protected {
                remember_passcode(&code.formatted(), Some("035792"));
                assert_eq!(
                    Intent::parse(code.digits()).unwrap().pass.as_deref(),
                    Some("035792")
                );
            }
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut c = Coordinator {
                test_service: Some(format!("http://{}", listener.local_addr().unwrap())),
                agenda_account: Some((account_session::epoch(), state.logged_in)),
                ..Default::default()
            };
            let actions: ActionsBuf =
                vec![Box::new(MeetUiAction::EnterActiveMeeting(info.clone()))];
            c.actions(&mut cx, &ui, &state, &actions);
            assert!(c.surface.is_none());
            tokio::time::timeout(Duration::from_secs(5), async {
                let body = join_reply(
                    &listener,
                    &code,
                    "join-guest",
                    "200 OK",
                    serde_json::json!({
                        "state":"joined","session_ticket":"ticket","ws_url":"ws://127.0.0.1:1/ws",
                        "ice_servers":[],"meeting":info,"self_participant":participant("me")
                    }),
                )
                .await;
                assert_eq!(body["passcode"].as_str(), protected.then_some("035792"));
                (&mut c.job.as_mut().unwrap().task).await.unwrap();
            })
            .await
            .unwrap();
            c.event(&mut cx, &ui, &state, &Event::Signal);
            assert!(c.direct_stage && c.rtc.is_some());
            c.close(&mut cx, &ui);
            forget_passcode(code.digits());
        }
    }

    #[tokio::test]
    async fn bypassed_or_passwordless_admissions_never_publish_the_submitted_pin() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let ui = join_test_ui(&mut cx);
        let state = AppState::default();
        for (prefix, role, token, protected, saved) in [
            (
                "67893511",
                ParticipantRole::Host,
                None,
                true,
                Some("035792"),
            ),
            (
                "67893512",
                ParticipantRole::Member,
                Some("valid"),
                true,
                Some("035792"),
            ),
            ("67893513", ParticipantRole::Host, None, true, None),
            (
                "67893514",
                ParticipantRole::Guest,
                None,
                false,
                Some("035792"),
            ),
        ] {
            let mut meeting = agenda_meeting(prefix);
            meeting.has_passcode = protected;
            let code = MeetingCode::parse(&meeting.meeting_code).unwrap();
            remember_passcode(code.digits(), saved);
            let expected = saved.filter(|_| protected);
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut c = Coordinator {
                test_service: Some(format!("http://{}", listener.local_addr().unwrap())),
                agenda_account: Some((account_session::epoch(), state.logged_in)),
                ..Default::default()
            };
            let actions: ActionsBuf = vec![Box::new(MeetUiAction::JoinFromTimelineCard {
                meeting_code: code.digits().into(),
                passcode: Some("999999".into()),
                pwd_token: token.map(str::to_owned),
            })];
            c.actions(&mut cx, &ui, &state, &actions);
            assert!(c.entered_passcode.is_none());
            let mut me = participant("me");
            me.role = role;
            tokio::time::timeout(Duration::from_secs(5), async {
                let body = join_reply(
                    &listener,
                    &code,
                    "join-guest",
                    "200 OK",
                    serde_json::json!({
                        "state":"joined","session_ticket":"ticket","ws_url":"ws://127.0.0.1:1/ws",
                        "ice_servers":[],"meeting":meeting,"self_participant":me
                    }),
                )
                .await;
                assert_eq!(body["passcode"], "999999");
                assert_eq!(body["pwd_token"].as_str(), token);
                (&mut c.job.as_mut().unwrap().task).await.unwrap();
            })
            .await
            .unwrap();
            c.event(&mut cx, &ui, &state, &Event::Signal);
            let intent = c.intent.as_ref().unwrap();
            assert_eq!(intent.pass.as_deref(), expected);
            assert_eq!(
                intent.created.as_ref().unwrap().passcode.as_deref(),
                expected
            );
            assert_eq!(known_passcode(code.digits()).as_deref(), expected);
            assert_eq!(c.entered_passcode.as_deref(), expected);
            assert_eq!(c.meeting.as_ref().unwrap().passcode.as_deref(), expected);
            assert!(!invitation(c.meeting.as_ref().unwrap()).contains("999999"));
            c.close(&mut cx, &ui);
            forget_passcode(code.digits());
        }
    }

    #[test]
    fn creation_pin_survives_host_bypass_and_passwordless_lobby_drops_stale_pin() {
        let mut meeting = agenda_meeting("67893515");
        let mut created = meeting.clone();
        created.passcode = Some("123456".into());
        let mut intent = Intent::from_info(created);
        intent.pass = Some("999999".into());
        intent.admit(&meeting, ParticipantRole::Host);
        assert_eq!(known_passcode(&intent.code).as_deref(), Some("123456"));
        assert_eq!(intent.pass.as_deref(), Some("123456"));
        // Welcome is redacted, then a fresh roster arrives.
        let mut c = Coordinator { entered_passcode: intent.pass.clone(), ..Default::default() };
        c.meeting = Some(c.joined_meeting(meeting.clone()));
        c.update_roster(vec![participant("me")]);
        let live = c.meeting.as_ref().unwrap();
        assert!(invitation(live).contains("会议密码：123456"));
        assert!(invitation(live).contains("Passcode: 123456"));
        assert_eq!(MatrixMeetingInviteContent::from_meeting(live).unwrap().passcode, intent.pass);
        meeting.has_passcode = false;
        intent.admit(&meeting, ParticipantRole::Guest);
        assert!(intent.pass.is_none() && known_passcode(&intent.code).is_none());
        assert!(intent.created.unwrap().passcode.is_none());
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
        // A recycled card must retain its own embedded PIN after cache eviction.
        let mut info = agenda_meeting("99884411");
        info.passcode = Some("135790".into());
        let invite = MatrixMeetingInviteContent::from_meeting(&info).unwrap();
        card.borrow_mut::<hagency_meet_ui::TimelineMeetingCard>()
            .unwrap()
            .set_invite(&mut cx, &invite);
        sync_live_card(&mut cx, &card, code.digits(), true);
        forget_passcode(code.digits());
        sync_live_card(&mut cx, &card, code.digits(), false);
        assert_eq!(card.widget(&cx, ids!(passcode_value)).text(), "135790");
    }

    fn join_test_ui(cx: &mut Cx) -> WidgetRef {
        cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let v=script_eval!(vm,{mod.widgets.View {call_window_host := mod.widgets.CallWindowHost{} meeting_hub := mod.widgets.MeetingHubView{} invite := mod.widgets.TimelineMeetingCard{}}});
            WidgetRef::script_from_value(vm,v)
        })
    }

    #[tokio::test]
    async fn missing_timeline_meeting_retries_without_ever_opening_a_window() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let ui = join_test_ui(&mut cx);
        let windows = host(&ui, &mut cx);
        let state = AppState::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut c = Coordinator {
            test_service: Some(format!("http://{}", listener.local_addr().unwrap())),
            agenda_account: Some((account_session::epoch(), state.logged_in)),
            ..Default::default()
        };
        let code = MeetingCode::from_prefix8("61143578").unwrap();
        let actions: ActionsBuf = vec![Box::new(MeetUiAction::JoinFromTimelineCard {
            meeting_code: code.digits().to_owned(),
            passcode: Some("015678".into()),
            pwd_token: None,
        })];
        for _ in 0..2 {
            c.actions(&mut cx, &ui, &state, &actions);
            assert!(JOINING_CODE.with_borrow(|id| id.as_deref() == Some(code.digits())));
            assert!(c.surface.is_none() && windows.window_widget().is_none());
            tokio::time::timeout(Duration::from_secs(5), async {
                join_reply(
                    &listener,
                    &code,
                    "join-guest",
                    "404 Not Found",
                    serde_json::json!({"code":"meeting_not_found"}),
                )
                .await;
                (&mut c.job.as_mut().unwrap().task).await.unwrap();
            })
            .await
            .unwrap();
            c.event(&mut cx, &ui, &state, &Event::Signal);
            assert!(JOINING_CODE.with_borrow(Option::is_none));
            assert!(c.job.is_none() && c.joining_code.is_none());
            assert!(c.surface.is_none() && windows.window_widget().is_none());
        }
    }

    #[tokio::test]
    async fn lobby_rejects_bad_pin_in_place_and_promotes_same_window_on_success() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let ui = join_test_ui(&mut cx);
        let windows = host(&ui, &mut cx);
        let state = AppState::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let code = MeetingCode::from_prefix8("60143578").unwrap();
        let mut c = Coordinator {
            agenda_account: Some((account_session::epoch(), state.logged_in)),
            ..Default::default()
        };
        c.open(
            &mut cx,
            &ui,
            Intent {
                base: format!("http://{}", listener.local_addr().unwrap()),
                code: code.digits().to_owned(),
                requires_passcode: true,
                ..Default::default()
            },
            "Quick".into(),
            false,
        );
        let window = windows.window_widget().unwrap().widget_uid();
        let page = c.surface.clone().unwrap();
        let actions: ActionsBuf = vec![Box::new(MeetUiAction::Join {
            microphone: false,
            camera: false,
        })];
        for (pin, accepted) in [("123456", false), ("015678", true)] {
            page.text_input(&cx, ids!(passcode)).set_text(&mut cx, pin);
            c.actions(&mut cx, &ui, &state, &actions);
            windows.assert_canvas(&mut cx, false);
            assert_eq!(
                page.widget(&cx, ids!(lobby.enter)).text(),
                tr("Joining meeting…")
            );
            let (status, reply) = if accepted {
                (
                    "200 OK",
                    serde_json::json!({"state":"joined","session_ticket":"ticket","ws_url":"ws://127.0.0.1:1/ws","ice_servers":[],"meeting":agenda_meeting("60143578"),"self_participant":(ParticipantSummary {role:ParticipantRole::Guest, ..participant("me")})}),
                )
            } else {
                (
                    "403 Forbidden",
                    serde_json::json!({"code":"invalid_passcode"}),
                )
            };
            tokio::time::timeout(Duration::from_secs(5), async {
                let request = join_reply(&listener, &code, "join-guest", status, reply).await;
                assert_eq!(request["passcode"], pin);
                (&mut c.job.as_mut().unwrap().task).await.unwrap();
            })
            .await
            .unwrap();
            c.event(&mut cx, &ui, &state, &Event::Signal);
            assert_eq!(windows.window_widget().unwrap().widget_uid(), window);
            windows.assert_canvas(&mut cx, accepted);
            assert_eq!(page.widget(&cx, ids!(connecting_layer)).visible(), accepted);
            assert_eq!(c.direct_stage, accepted);
            assert_eq!(
                known_passcode(code.digits()).as_deref(),
                accepted.then_some(pin)
            );
            if !accepted {
                assert!(c.joining_code.is_none());
                assert_eq!(
                    page.widget(&cx, ids!(heading)).text(),
                    tr("Incorrect meeting passcode.")
                );
                assert_eq!(
                    page.widget(&cx, ids!(lobby.enter)).text(),
                    tr("Join Meeting")
                );
            }
        }
        c.close(&mut cx, &ui);
    }

    #[tokio::test]
    async fn timeline_card_joins_the_stage_or_reopens_an_empty_pin_lobby_after_403() {
        for reject in [false, true] {
            let mut cx = Cx::new(Box::new(|_, _| {}));
            let ui = join_test_ui(&mut cx);
            let windows = host(&ui, &mut cx);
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
            // The preceding successful admission primed the cache. Bind before
            // launching the rejection so eviction cannot race the initial draw.
            sync_live_card(&mut cx, &card, &digits, true);
            if reject {
                assert_eq!(card.widget(&cx, ids!(passcode_value)).text(), "015678");
            }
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
                        serde_json::json!({"state":"joined","session_ticket":"ticket","ws_url":"ws://127.0.0.1:1/ws","ice_servers":[],"meeting":info,"self_participant":(ParticipantSummary {role:ParticipantRole::Guest, ..participant("me")})}),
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
            sync_live_card(&mut cx, &card, &digits, false);
            assert_eq!(card.widget(&cx, ids!(join)).text(), "正在加入…");
            assert_eq!(hub.widget(&cx, ids!(join_now)).text(), "正在入会…");
            assert!(c.surface.is_none() && windows.window_widget().is_none());
            tokio::time::timeout(Duration::from_secs(5), &mut c.job.as_mut().unwrap().task)
                .await
                .unwrap()
                .unwrap();
            mock.await.unwrap();
            c.event(&mut cx, &ui, &state, &Event::Signal);
            windows.assert_canvas(&mut cx, !reject);
            let page = c.surface.as_ref().unwrap();
            let stage = c.stage(&cx);
            assert_eq!(stage.widget(&cx, ids!(connecting_layer)).visible(), !reject);
            assert!(c.media.flags[0] && !c.media.flags[1]);
            if reject {
                assert!(known_passcode(&digits).is_none());
                assert!(page.widget(&cx, ids!(passcode_group)).visible());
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
            if reject {
                assert!(!card.widget(&cx, ids!(passcode_row)).visible());
                assert!(card.widget(&cx, ids!(passcode_value)).text().is_empty());
                // Copy and join both read TimelineMeetingCard's stored PIN.
                let clicks = cx.capture_actions(|cx| {
                    for id in [id!(copy), id!(join)] {
                        let uid = card.button(cx, &[id]).widget_uid();
                        cx.widget_action(uid, ButtonAction::Clicked(KeyModifiers::default()));
                    }
                });
                let actions = cx.capture_actions(|cx| {
                    card.handle_event(cx, &Event::Actions(clicks), &mut Scope::empty())
                });
                assert!(actions.iter().any(|a| matches!(
                    a.downcast_ref::<MeetUiAction>(),
                    Some(MeetUiAction::JoinFromTimelineCard { passcode: None, .. })
                )));
            }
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
            requires_passcode: true,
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
        intent.pass = Some("035792".into());
        configure_lobby(&mut cx, &page, &intent, "Sync");
        assert_eq!(page.widget(&cx, ids!(passcode)).text(), "035792");
        assert!(!page.widget(&cx, ids!(passcode_group)).visible());
        intent.pass = None;
        intent.requires_passcode = false;
        configure_lobby(&mut cx, &page, &intent, "Sync");
        assert!(!page.widget(&cx, ids!(passcode_group)).visible());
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
        assert!(c.surface.is_none());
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
    fn quality_actions_and_estimated_uplink_keep_the_stage_and_encoder_in_sync() {
        use ScreenShareQualityMode as Mode;
        use ScreenShareQualityTier as Tier;
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (mut c, _rx) = stage_coordinator(&mut cx);
        c.desktop = true;
        let stage = c.stage(&cx);
        let profile = c.media.quality.profile.clone();
        for (mode, tier) in [
            (Mode::Ultra2K, Tier::Ultra2K),
            (Mode::Hd720p30, Tier::Hd720p30),
            (Mode::Fhd1080p60, Tier::Fhd1080p60),
            (Mode::Auto, Tier::Fhd1080p60),
        ] {
            meeting_action(&mut cx, &mut c, MeetUiAction::SetScreenShareQuality(mode));
            assert_eq!(
                stage
                    .borrow::<MeetingStageView>()
                    .unwrap()
                    .screen_share_quality_mode(),
                mode
            );
            assert_eq!(profile.tier(), tier);
        }
        let now = Instant::now();
        let excellent = hagency_meet_ui::UiNetworkQuality {
            bars: 4,
            rtt_ms: Some(10),
            ..Default::default()
        };
        for (range, bps, expected, label) in [
            (0..6, 2_000_000, Tier::Hd720p30, "720p"),
            (6..18, 6_000_000, Tier::Fhd1080p60, "1080p60"),
            (18..24, 15_000_000, Tier::Ultra2K, "2K"),
        ] {
            for i in range {
                c.media
                    .quality
                    .sample(now + Duration::from_secs(i), &excellent, Some(bps));
                c.sync_share_quality(&mut cx);
            }
            assert_eq!(profile.tier(), expected);
            assert!(
                stage
                    .widget(&cx, ids!(share_quality_btn))
                    .text()
                    .contains(label)
            );
        }
        assert!(profile.reject(Tier::Ultra2K));
        c.sync_share_quality(&mut cx);
        assert!(
            stage
                .widget(&cx, ids!(share_quality_btn))
                .text()
                .contains("1080p60")
        );
    }

    #[test]
    fn picker_open_and_refresh_deliver_only_current_previews_and_cancel_on_close() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (mut c, _rx) = stage_coordinator(&mut cx);
        c.desktop = true;
        let (queue, jobs) = std::sync::mpsc::channel();
        c.test_preview_queue = Some(queue);
        let stage = c.stage(&cx);
        stage
            .borrow_mut::<MeetingStageView>()
            .unwrap()
            .set_screen_share_sources(
                &mut cx,
                vec![
                    ScreenShareSource::new("a", "One", true),
                    ScreenShareSource::new("b", "Two", false),
                ],
            );
        let click = |cx: &mut Cx, c: &mut Coordinator, id: LiveId| {
            let uid = stage.button(cx, &[id]).widget_uid();
            let buttons = cx.capture_actions(|cx| {
                cx.widget_action(uid, ButtonAction::Clicked(KeyModifiers::default()))
            });
            let actions = cx.capture_actions(|cx| {
                stage.handle_event(cx, &Event::Actions(buttons), &mut Scope::empty())
            });
            c.actions(cx, &WidgetRef::empty(), &AppState::default(), &actions);
        };
        click(&mut cx, &mut c, id!(share));
        assert!(c.picker_open);
        let first = jobs.try_recv().unwrap();
        click(&mut cx, &mut c, id!(refresh_sources));
        let second = jobs.try_recv().unwrap();
        assert!(first.is_closed());
        let pixels: Arc<[u8]> = vec![255, 0, 0, 255].into();
        let weak = Arc::downgrade(&pixels);
        second
            .send(vec![NativeCaptureTarget {
                id: "a".into(),
                title: "Live".into(),
                kind: TargetKind::Display(1),
                thumbnail_width: 1,
                thumbnail_height: 1,
                thumbnail_rgba: Some(pixels),
            }])
            .unwrap();
        c.refresh_share_sources(&mut cx, &stage, false);
        assert!(weak.upgrade().is_some());
        let row = stage.view(&cx, ids!(displays)).borrow().unwrap().children[0]
            .1
            .clone();
        assert!(!row.widget(&cx, ids!(display_icon)).visible());
        assert_eq!(row.widget(&cx, ids!(source_title)).text(), "Live");
        meeting_action(&mut cx, &mut c, MeetUiAction::RefreshScreenShareSources);
        let pending = jobs.try_recv().unwrap();
        click(&mut cx, &mut c, id!(close_sources));
        assert!(!c.picker_open && pending.is_closed());
        assert!(c.source_previews.is_none() && weak.upgrade().is_none());
        meeting_action(&mut cx, &mut c, MeetUiAction::RefreshScreenShareSources);
        assert!(jobs.try_recv().is_err());
    }

    #[test]
    fn rejected_encoder_upgrade_preserves_session_and_caps_automatic_retries() {
        use ScreenShareQualityTier::*;
        let mut controller = ScreenQualityController::default();
        let profile = controller.profile.clone();
        let failed = Arc::new(AtomicBool::new(false));
        let mut session = EncoderSession::new(failed.clone());
        assert!(session.configure(1920, 1080, Some(&profile), |_| Some(17), |_, _| {}));
        profile.set(Ultra2K);
        assert!(!session.configure(
            2560,
            1440,
            Some(&profile),
            |opts| {
                assert_eq!(
                    (opts.width, opts.height, opts.bitrate_kbps),
                    (2560, 1440, 12000)
                );
                None
            },
            |_, _| {}
        ));
        let (old, id) = session.active.as_ref().unwrap();
        assert_eq!(
            (old.width, old.height, old.fps, old.bitrate_kbps, *id),
            (1920, 1080, 60, 6000, 17)
        );
        assert_eq!(profile.tier(), Fhd1080p60);
        assert!(session.configure(
            1920,
            1080,
            Some(&profile),
            |_| panic!("replaced working encoder"),
            |_, _| {}
        ));
        assert_eq!(session.submit(|id| Some(*id)), Some(17));
        let now = Instant::now();
        for i in 0..12 {
            controller.sample(
                now + Duration::from_secs(i),
                &hagency_meet_ui::UiNetworkQuality {
                    bars: 4,
                    rtt_ms: Some(20),
                    ..Default::default()
                },
                None,
            );
        }
        assert_eq!(profile.tier(), Fhd1080p60);
        assert!(!session.configure(1440, 900, Some(&profile), |_| None, |_, _| {}));
        assert_eq!(profile.tier(), Hd720p30);
        assert!(session.configure(
            1280,
            720,
            Some(&profile),
            |opts| {
                assert_eq!((opts.fps, opts.bitrate_kbps), (30, 2200));
                Some(18)
            },
            |_, _| {}
        ));
        assert_eq!(session.submit(|id| Some(*id)), Some(18));
        assert!(!failed.load(Ordering::Acquire));
        controller.reset_share();
        controller.profile.set(Ultra2K);
        assert_eq!(controller.profile.tier(), Ultra2K);
    }

    #[test]
    fn persistent_encoder_errors_stop_share_and_restore_automatic_pip() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let ui = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let value = script_eval!(vm, {mod.widgets.View { call_window_host := mod.widgets.CallWindowHost {} }});
            WidgetRef::script_from_value(vm, value)
        });
        let mut c = Coordinator {
            surface: host(&ui, &mut cx).open(&mut cx),
            desktop: true,
            connected: true,
            ..Default::default()
        };
        for initial_failure in [false, true] {
            let failed = Arc::new(AtomicBool::new(false));
            let mut session = EncoderSession::new(failed.clone());
            c.media.quality.set_mode(ScreenShareQualityMode::Hd720p30);
            let profile = c.media.quality.profile.clone();
            c.media.flags[2] = true;
            c.media.capture = Some(Capture {
                encode_failed: failed.clone(),
                mailbox: Default::default(),
                active: Arc::new(AtomicBool::new(true)),
                stream: None,
            });
            c.share_target_changed(&mut cx, &ui, Some(TargetKind::Display(1)));
            assert!(c.auto_pip_for_share && c.pip);
            for _ in 0..MAX_ENCODE_FAILURES {
                assert!(!failed.load(Ordering::Acquire));
                let ready = session.configure(
                    1280,
                    720,
                    Some(&profile),
                    |_| (!initial_failure).then_some(()),
                    |_, _| {},
                );
                assert_eq!(ready, !initial_failure);
                if ready {
                    assert!(session.submit(|_| None::<()>).is_none());
                }
            }
            assert!(failed.load(Ordering::Acquire));
            c.check_capture_failures(&mut cx, &ui);
            assert!(!c.media.flags[2] && c.media.capture.is_none());
            assert!(!c.pip && !c.auto_pip_for_share && c.pip_view.is_none());
        }
        host(&ui, &mut cx).close(&mut cx);
    }

    #[test]
    fn promotion_requires_measured_rtt_and_uninterrupted_share_history() {
        let mut controller = ScreenQualityController::default();
        let now = Instant::now();
        let mut reading = hagency_meet_ui::UiNetworkQuality {
            bars: 4,
            ..Default::default()
        };
        for i in 0..10 {
            controller.sample(now + Duration::from_secs(i), &reading, None);
        }
        assert_eq!(controller.consecutive, 0);
        reading.rtt_ms = Some(20);
        for i in 10..14 {
            controller.sample(now + Duration::from_secs(i), &reading, None);
        }
        assert_eq!(controller.consecutive, 4);
        controller.reset_share();
        controller.sample(now + Duration::from_secs(14), &reading, None);
        assert_eq!(controller.consecutive, 1);
        assert_eq!(
            controller.profile.tier(),
            ScreenShareQualityTier::Fhd1080p60
        );
    }

    #[test]
    fn closing_picker_and_resetting_meeting_cancel_old_thumbnail_tickets() {
        let mut c = Coordinator::default();
        let tickets = c.preview_generation.clone();
        let old = tickets.load(Ordering::Acquire);
        c.cancel_source_previews();
        let next = tickets.load(Ordering::Acquire);
        assert!(next > old);
        assert!(
            desktop_screen_capture::picker_sources(|| tickets.load(Ordering::Acquire) != old)
                .is_empty()
        );
        c.reset_controls();
        assert!(tickets.load(Ordering::Acquire) > next);
    }

    #[test]
    fn screen_quality_hysteresis_downgrades_fast_and_recovers_one_step_at_a_time() {
        use ScreenShareQualityTier::*;
        let mut controller = ScreenQualityController::default();
        let handle = controller.profile.clone();
        let start = Instant::now();
        let mut second = 0;
        let mut feed = |bars, rtt, up, down, count| {
            for _ in 0..count {
                second += 1;
                controller.sample(
                    start + Duration::from_secs(second),
                    &hagency_meet_ui::UiNetworkQuality {
                        bars,
                        rtt_ms: Some(rtt),
                        loss_up_pct: up,
                        loss_down_pct: down,
                        ..Default::default()
                    },
                    None,
                );
            }
            handle.tier()
        };
        assert_eq!(feed(4, 80, 0.9, 0., 4), Fhd1080p60);
        assert_eq!(feed(4, 80, 0.9, 0., 1), Ultra2K);
        // Two bad samples cannot bypass the three-second switch cooldown.
        assert_eq!(feed(2, 220, 4., 0., 2), Ultra2K);
        assert_eq!(feed(2, 220, 4., 0., 1), Hd720p30);
        assert_eq!(feed(3, 140, 0., 1.9, 5), Hd720p30);
        assert_eq!(feed(3, 140, 0., 2., 1), Hd720p30);
        assert_eq!(feed(3, 140, 0., 1.9, 5), Hd720p30);
        assert_eq!(feed(3, 140, 0., 1.9, 1), Fhd1080p60);
        assert_eq!(feed(4, 80, 0.9, 0., 6), Fhd1080p60);
        assert_eq!(feed(4, 75, 0.7, 0., 5), Fhd1080p60);
        assert_eq!(feed(4, 75, 0.7, 0., 1), Ultra2K);
        assert_eq!(feed(3, 100, 0., 0., 3), Fhd1080p60);
        assert_eq!(feed(4, 60, 0., 4., 3), Hd720p30);
        assert_eq!(feed(0, 0, 0., 0., 8), Hd720p30);
        assert_eq!(feed(4, 35, 0., 0., 6), Fhd1080p60);
        assert_eq!(feed(4, 220, 0., 0., 3), Hd720p30);
    }

    #[test]
    fn screen_quality_manual_presets_hold_until_auto_is_selected() {
        use ScreenShareQualityTier::*;
        let mut c = Coordinator::default();
        let handle = c.media.quality.profile.clone();
        let now = Instant::now();
        for (mode, expected) in [
            (ScreenShareQualityMode::Ultra2K, Ultra2K),
            (ScreenShareQualityMode::Fhd1080p60, Fhd1080p60),
            (ScreenShareQualityMode::Hd720p30, Hd720p30),
        ] {
            c.set_screen_share_quality(mode);
            for i in 0..16 {
                c.media.quality.sample(
                    now + Duration::from_secs(i),
                    &hagency_meet_ui::UiNetworkQuality {
                        bars: if i < 8 { 1 } else { 4 },
                        ..Default::default()
                    },
                    None,
                );
                assert_eq!(handle.tier(), expected);
            }
        }
        c.set_screen_share_quality(ScreenShareQualityMode::Auto);
        assert_eq!(handle.tier(), Fhd1080p60);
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
        for pip in [true, false, true, false] {
            session.compact(&mut cx, &ui, pip);
            assert_eq!(session.pip, pip);
            assert_eq!(session.pip_view.is_some(), pip);
            assert_eq!(
                ui.widget(&cx, ids!(pip_window))
                    .as_window()
                    .window_id()
                    .is_some(),
                pip
            );
            if !pip {
                assert_eq!(session.stage(&cx).widget_uid(), stage.widget_uid());
                continue;
            }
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
        let display = Some(TargetKind::Display(1));
        for target in [TargetKind::OsWindow(7), TargetKind::AppWindow] {
            session.share_target_changed(&mut cx, &ui, Some(target));
            assert!(!session.pip);
        }
        session.share_target_changed(&mut cx, &ui, display);
        assert!(session.pip && session.auto_pip_for_share);
        session.share_target_changed(&mut cx, &ui, None);
        assert!(!session.pip && session.pip_view.is_none());
        session.share_target_changed(&mut cx, &ui, display);
        session.compact(&mut cx, &ui, false);
        session.share_target_changed(&mut cx, &ui, display);
        assert!(!session.pip && !session.auto_pip_for_share);
        session.compact(&mut cx, &ui, true);
        session.share_target_changed(&mut cx, &ui, None);
        assert!(session.pip && !session.auto_pip_for_share);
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

    fn input_devices(id: AudioDeviceId) -> Devices {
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
        devices
    }

    #[test]
    fn input_watchdog_falls_back_then_recovers_stalls_and_manual_unmute() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let id = AudioDeviceId(id!(test_input));
        let mut d = input_devices(id);
        d.audio_devices(&mut cx);
        let old = Instant::now() - Duration::from_secs(2);
        assert!(!d.voice_processing_fallback);
        d.audio_opened_at = Some(old);
        d.tick(&mut cx);
        assert!(d.voice_processing_fallback);
        assert_ne!(d.audio_opened_at, Some(old));
        assert_eq!(d.bound_audio[0], Some(id));
        d.audio_opened_at = Some(old);
        d.last_mic_cb_ms.store(100, Ordering::Release);
        d.recover_input(&mut cx, false, 1299);
        assert_eq!(d.audio_opened_at, Some(old));
        d.recover_input(&mut cx, false, 1300);
        assert_ne!(d.audio_opened_at, Some(old));
        d.audio_opened_at = Some(old);
        d.last_mic_cb_ms.store(100, Ordering::Release);
        d.recover_input(&mut cx, true, 549);
        assert_eq!(d.audio_opened_at, Some(old));
        d.recover_input(&mut cx, true, 550);
        assert_ne!(d.audio_opened_at, Some(old));
        assert_eq!(d.last_mic_cb_ms.load(Ordering::Acquire), 0);
        assert_eq!(d.bound_audio[0], Some(id));
    }

    #[test]
    fn microphone_toggle_keeps_the_bound_device_and_close_waits() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let id = AudioDeviceId(id!(test_input));
        let mut devices = input_devices(id);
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
    async fn join_dialog_locks_after_dispatch_and_honors_late_device_opt_out() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let ui = join_test_ui(&mut cx);
        let state = AppState::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let code = MeetingCode::from_prefix8("60143578").unwrap();
        let mut c = Coordinator {
            test_service: Some(format!("http://{}", listener.local_addr().unwrap())),
            agenda_account: Some((account_session::epoch(), state.logged_in)),
            ..Default::default()
        };
        c.open_dialog(&mut cx, &ui, &state, false, false);
        let dialog = c.dialog.clone().unwrap();
        let join = dialog.widget(&cx, ids!(join_dialog));
        join.widget(&cx, ids!(code))
            .set_text(&mut cx, code.digits());
        join.widget(&cx, ids!(display_name))
            .set_text(&mut cx, "Alice");
        join.check_box(&cx, ids!(camera_on))
            .set_active(&mut cx, true, Animate::No);
        let submit = join.button(&cx, ids!(submit));
        let buttons = cx.capture_actions(|cx| {
            cx.widget_action(
                submit.widget_uid(),
                ButtonAction::Clicked(KeyModifiers::default()),
            )
        });
        let actions = cx.capture_actions(|cx| {
            dialog.handle_event(cx, &Event::Actions(buttons), &mut Scope::empty())
        });
        assert!(actions.iter().any(|a| matches!(
            a.downcast_ref::<MeetUiAction>(),
            Some(MeetUiAction::JoinDirect {
                microphone: true,
                camera: true,
                connect_audio: true,
                ..
            })
        )));
        // The original event is already queued, but the user opted out before dispatch.
        for id in [id!(camera_on), id!(connect_audio)] {
            join.check_box(&cx, &[id])
                .set_active(&mut cx, false, Animate::No);
        }
        c.actions(&mut cx, &ui, &state, &actions);
        for round in [actions, ActionsBuf::new()] {
            dialog.handle_event(&mut cx, &Event::Actions(round), &mut Scope::empty());
            assert!(!submit.borrow().unwrap().enabled());
            assert!(join.button(&cx, ids!(cancel)).borrow().unwrap().enabled());
            assert!(
                !join
                    .button(&cx, ids!(fill_code))
                    .borrow()
                    .unwrap()
                    .enabled()
            );
            for id in [id!(connect_audio), id!(mic_on), id!(camera_on)] {
                assert!(join.widget(&cx, &[id]).disabled(&cx));
            }
            for id in [id!(code), id!(passcode), id!(display_name)] {
                assert!(join.widget(&cx, &[id]).disabled(&cx));
                assert!(join.text_input(&cx, &[id]).is_read_only());
            }
        }
        tokio::time::timeout(Duration::from_secs(5), async {
            join_reply(&listener, &code, "join-guest", "200 OK", serde_json::json!({
                "state":"joined","session_ticket":"ticket","ws_url":"ws://127.0.0.1:1/ws",
                "ice_servers":[],"meeting":agenda_meeting("60143578"),"self_participant":participant("me")
            })).await;
            (&mut c.job.as_mut().unwrap().task).await.unwrap();
        }).await.unwrap();
        c.event(&mut cx, &ui, &state, &Event::Signal);
        assert!(c.dialog.is_none() && c.direct_stage);
        let intent = c.intent.as_ref().unwrap();
        assert!(!intent.microphone && !intent.video && !c.media.connect_audio);
        assert!(!c.media.flags[0] && !c.media.flags[1]);
        c.close(&mut cx, &ui);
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
        remember_passcode(&digits, Some("916623"));
        join.widget(&cx, ids!(passcode)).set_text(&mut cx, "916623");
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
            meeting_code: digits.clone(),
            display_name: "Alice".into(),
            passcode: None,
            connect_audio: false,
            microphone: true,
            camera: false,
            share_screen_immediately: true,
        })];
        c.actions(&mut cx, &ui, &state, &actions);
        assert!(!c.media.connect_audio);
        assert!(host(&ui, &mut cx).window_widget().is_none());
        assert_eq!(
            join.widget(&cx, ids!(submit)).text(),
            tr("Joining meeting…")
        );
        assert!(c.entered_passcode.is_none());
        tokio::time::timeout(Duration::from_secs(5), &mut c.job.as_mut().unwrap().task)
            .await
            .unwrap()
            .unwrap();
        mock.await.unwrap();
        c.event(&mut cx, &ui, &state, &Event::Signal);
        assert!(c.dialog.is_some());
        assert!(known_passcode(&digits).is_none());
        assert!(join.widget(&cx, ids!(passcode)).text().is_empty());
        assert_eq!(
            join.widget(&cx, ids!(error_note)).text(),
            tr("Incorrect meeting passcode.")
        );
        assert!(host(&ui, &mut cx).window_widget().is_none());
        assert_eq!(join.widget(&cx, ids!(submit)).text(), tr("Join Meeting"));
        let submit = join.button(&cx, ids!(submit));
        // The simulated request had no valid code in the live form.
        assert!(!submit.borrow().unwrap().enabled());
        assert!(!join.text_input(&cx, ids!(code)).is_read_only());
        assert!(!join.widget(&cx, ids!(mic_on)).disabled(&cx));
        let dialog = c.dialog.as_ref().unwrap();
        join.widget(&cx, ids!(code)).set_text(
            &mut cx,
            &MeetingCode::from_prefix8("12345678").unwrap().formatted(),
        );
        for (name, valid) in [("   ", false), ("Alice", true)] {
            join.widget(&cx, ids!(display_name)).set_text(&mut cx, name);
            dialog.handle_event(
                &mut cx,
                &Event::Actions(ActionsBuf::new()),
                &mut Scope::empty(),
            );
            assert_eq!(submit.borrow().unwrap().enabled(), valid);
        }
        c.actions(&mut cx, &ui, &state, &actions);
        assert!(c.job.is_some() && c.joining_code.is_some());
        let cancel = join.button(&cx, ids!(cancel)).widget_uid();
        let click = cx.capture_actions(|cx| {
            cx.widget_action(cancel, ButtonAction::Clicked(KeyModifiers::default()))
        });
        let actions = cx.capture_actions(|cx| {
            c.dialog
                .as_ref()
                .unwrap()
                .handle_event(cx, &Event::Actions(click), &mut Scope::empty())
        });
        c.actions(&mut cx, &ui, &state, &actions);
        assert!(c.job.is_none() && c.dialog.is_none() && c.joining_code.is_none());
        assert!(JOINING_CODE.with_borrow(Option::is_none));
        assert!(host(&ui, &mut cx).window_widget().is_none());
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
