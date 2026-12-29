//! In-app reader for ordinary chat links, backed by the platform browser.
use makepad_widgets::*;
use crate::shared::system_browser::{NativeSystemBrowserNavigation, SystemBrowserCx, SystemBrowserCx2d, SystemBrowserId};
use url::Url;
use std::sync::Arc;
use ruma::{OwnedEventId, OwnedRoomId, OwnedUserId};
use crate::article_app::{ArticleAction, ArticlePanelWidgetRefExt};
use crate::shared::navigation_bar_button::{NavigationBarButtonAction, NavigationBarButtonWidgetExt};
use super::attachment_download::{DownloadableAttachment, MediaDownloadResult, markdown_source};
use super::document_preview::DocumentPreview;
use super::web_browser_session::{http_url, ReaderSession, ReaderTab};

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum ReaderHost {
    Workspace,
    Window,
    #[default]
    Modal,
    Call,
}

#[derive(Debug)]
pub(crate) struct ReaderDismiss(pub WidgetUid);

const MAX_RESTORED_TABS: usize = 32;
const NATIVE_BROWSER: bool = cfg!(any(
    target_os = "macos", target_os = "ios", target_os = "android", target_os = "windows"
));
const CAPTION_PADDING: f64 = if cfg!(target_os = "macos") { 28.0 } else { 0.0 };

/// A document made in the app itself, which the reader tab that shows it can save as a file.
/// A chat attachment needs none: its message has the button that downloads it.
#[derive(Clone, Debug)]
pub struct SavedCopy {
    pub filename: String,
    pub bytes: Arc<[u8]>,
}

#[derive(Clone, Debug)]
pub enum WebBrowserAction {
    Open(Url),
    OpenMarkdown {
        title: String,
        source: Arc<str>,
        account: Option<OwnedUserId>,
        attachment: Option<DownloadableAttachment>,
        save: Option<SavedCopy>,
    },
    OpenAttachment {
        title: String,
        preview: DocumentPreview,
        account: Option<OwnedUserId>,
        epoch: u64,
        save: Option<SavedCopy>,
    },
    ReadArticle {
        room: OwnedRoomId,
        event: OwnedEventId,
    },
    Restore {
        session: ReaderSession,
        account: Option<OwnedUserId>,
    },
    Close,
}

impl WebBrowserAction {
    pub fn allowed(&self) -> bool {
        let account = match self {
            Self::OpenMarkdown { account, .. } | Self::Restore { account, .. } => account,
            Self::OpenAttachment { account, epoch, .. } if *epoch == crate::account_session::epoch() => account,
            Self::OpenAttachment { .. } => return false,
            _ => return true,
        };
        account.as_ref() == crate::sliding_sync::current_user_id().as_ref()
            && !crate::logout::logout_state_machine::is_logout_in_progress()
    }
}

#[derive(Clone, Debug)]
struct RestoredMarkdown {
    tab: LiveId,
    account: Option<OwnedUserId>,
    result: Result<Arc<str>, String>,
}

/// Matrix links are resolved by the caller first. Other schemes retain their
/// existing OS handler; only HTTP(S) pages belong in this reader.
pub fn open_chat_link(cx: &mut Cx, address: &str) -> bool {
    if let Some(id) = crate::miniapps::palpo::route(address) {
        cx.action(crate::miniapps::MiniAppsAction::OpenPalpo(id));
        return true;
    }
    let Some(url) = http_url(address) else {
        return false;
    };
    cx.action(WebBrowserAction::Open(url));
    true
}

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    mod.widgets.WebBrowserIconButton = NavigationBarButton {
        width: 32 height: 32 padding: 7
        draw_bg +: {color_hover: mod.widgets.RINX_FIELD color_active: mod.widgets.RINX_PRESSED border_radius: 6}
        icon := Icon {icon_walk: Walk{width: 18 height: 18} draw_icon.color: mod.widgets.RINX_INK}
    }

    mod.widgets.WebBrowser = #(WebBrowser::register_widget(vm)) {
        ..mod.widgets.SolidView
        width: Fill height: Fill flow: Down
        draw_bg.color: mod.widgets.RINX_SURFACE
        padding: Inset{top: mod.widgets.SAFE_INSET_PAD_TOP + #(CAPTION_PADDING) bottom: mod.widgets.SAFE_INSET_PAD_BOTTOM}
        tab_strip := View {
            width: Fill height: 32 visible: false
            web_tabs := TabBar {
                height: 32
                draw_bg +: {color: mod.widgets.RINX_FIELD color_dither: 0 border_size: 0}
                draw_fill +: {color: mod.widgets.RINX_FIELD color_2: vec4(-1, -1, -1, -1) border_size: 0}
                CloseableTab := Tab {
                    closeable: true height: 32 margin: 0
                    padding: Inset{left: 10 right: 14 top: 0 bottom: 0}
                    draw_text +: {
                        color: mod.widgets.RINX_MUTED color_active: mod.widgets.RINX_INK color_hover: mod.widgets.RINX_INK
                        text_style: theme.font_regular {font_size: (11 * mod.widgets.RINX_TEXT_SCALE)}
                    }
                    draw_bg +: {
                        color: mod.widgets.RINX_FIELD color_hover: mod.widgets.RINX_HOVER color_active: mod.widgets.RINX_SURFACE
                        color_2: vec4(-1, -1, -1, -1) border_size: 0 color_dither: 0
                    }
                    close_button +: {
                        width: 18 height: 18 margin: Inset{right: 8 left: 0}
                        draw_button +: {color: mod.widgets.RINX_MUTED color_hover: mod.widgets.RINX_INK}
                    }
                }
            }
        }
        toolbar := SolidView {
            width: Fill height: 44 flow: Right spacing: 2 padding: Inset{left: 6 right: 6} align: Align{y: 0.5}
            draw_bg.color: mod.widgets.RINX_SURFACE
            web_close := mod.widgets.WebBrowserIconButton {icon.draw_icon.svg: (ICON_CLOSE)}
            web_back := mod.widgets.WebBrowserIconButton {icon.draw_icon.svg: crate_resource("self://resources/icons/web_back.svg")}
            back_disabled := Icon {
                width: 32 height: 32 align: Align{x: 0.5 y: 0.5}
                icon_walk: Walk{width: 18 height: 18}
                draw_icon +: {color: mod.widgets.RINX_MUTED svg: crate_resource("self://resources/icons/web_back.svg")}
            }
            web_forward := mod.widgets.WebBrowserIconButton {icon.draw_icon.svg: crate_resource("self://resources/icons/web_forward.svg")}
            forward_disabled := Icon {
                width: 32 height: 32 align: Align{x: 0.5 y: 0.5}
                icon_walk: Walk{width: 18 height: 18}
                draw_icon +: {color: mod.widgets.RINX_MUTED svg: crate_resource("self://resources/icons/web_forward.svg")}
            }
            web_reopen := mod.widgets.WebBrowserIconButton {icon.draw_icon.svg: crate_resource("self://resources/icons/article_refresh.svg")}
            web_stop := mod.widgets.WebBrowserIconButton {icon.draw_icon.svg: (ICON_CLOSE)}
            address := RoundedView {
                width: Fill height: 30 flow: Right align: Align{y: 0.5} spacing: 7 padding: Inset{left: 9 right: 2}
                draw_bg +: {color: mod.widgets.RINX_FIELD border_color: mod.widgets.RINX_BORDER_SUBTLE border_size: 1 border_radius: mod.widgets.RINX_RADIUS_SM}
                web_scheme := Label {
                    width: Fit max_lines: 1 padding: 0
                    draw_text +: {color: mod.widgets.RINX_MUTED text_style: theme.font_regular {font_size: (9 * mod.widgets.RINX_TEXT_SCALE)}}
                }
                web_address := Label {
                    width: Fill max_lines: 1 text_overflow: Ellipsis padding: 0
                    draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_regular {font_size: (11 * mod.widgets.RINX_TEXT_SCALE)}}
                }
                web_copy := mod.widgets.WebBrowserIconButton {
                    width: 26 height: 26 padding: 6
                    icon +: {icon_walk: Walk{width: 14 height: 14} draw_icon.svg: (ICON_COPY)}
                }
            }
            web_title := Label {
                width: Fill max_lines: 1 text_overflow: Ellipsis padding: Inset{left: 6}
                draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_bold {font_size: (12 * mod.widgets.RINX_TEXT_SCALE)}}
            }
            web_save := mod.widgets.WebBrowserIconButton {visible: false icon.draw_icon.svg: (ICON_DOWNLOAD)}
            web_external := mod.widgets.WebBrowserIconButton {icon.draw_icon.svg: (ICON_GLOBE)}
        }
        web_rule := View {
            width: Fill height: 1 flow: Overlay
            SolidView {width: Fill height: Fill draw_bg.color: mod.widgets.RINX_BORDER_SUBTLE}
            web_progress := SolidView {visible: false width: Fill height: Fill draw_bg.color: mod.widgets.RINX_ACCENT}
        }
        web_surface := SolidView {
            width: Fill height: Fill flow: Overlay draw_bg.color: mod.widgets.RINX_SURFACE
            native_page := View {width: Fill height: Fill}
            recovery := View {
                visible: false width: Fill height: Fill padding: 18 align: Align{x: 0.5 y: 0.5}
                RoundedView {
                    width: Fill height: Fit flow: Down spacing: 12 padding: 16
                    draw_bg +: {color: mod.widgets.RINX_FIELD border_radius: mod.widgets.RINX_RADIUS_SM}
                    web_status := Label {
                        width: Fill height: Fit flow: Flow.Right{wrap: true}
                        draw_text.color: mod.widgets.RINX_INK
                    }
                    retry := RinxPrimaryButton {width: Fill height: 36}
                    retry_external := RinxButton {width: Fill height: 36}
                }
            }
        }
        web_tooltip := Tooltip {
            abs_pos: vec2(0, 0)
            content +: {padding: 7 tooltip_label +: {width: Fit draw_text.text_style.font_size: (10 * mod.widgets.RINX_TEXT_SCALE)}}
        }
    }
}

#[derive(Script, Widget)]
pub struct WebBrowser {
    #[deref]
    view: View,
    #[rust]
    host: ReaderHost,
    #[rust]
    tabs: Vec<WebTab>,
    #[rust]
    active_tab: Option<usize>,
    #[rust]
    session_account: Option<OwnedUserId>,
    #[rust]
    preserve_session: bool,
    #[rust]
    restore_after_theme: bool,
    #[rust]
    host_hidden: bool,
    /// Native browser views sit above the GPU surface, including its modals.
    #[rust]
    overlay_occluded: bool,
}

impl ScriptHook for WebBrowser {
    fn on_after_apply(
        &mut self,
        vm: &mut ScriptVm,
        apply: &Apply,
        scope: &mut Scope,
        _value: ScriptValue,
    ) {
        if self.host != ReaderHost::Modal {
            self.view.layout.padding = Default::default();
        }
        if apply.is_script_reapply() {
            for tab in &mut self.tabs {
                if let Some(panel) = &mut tab.article {
                    let value = script_eval!(vm, { mod.widgets.ArticlePanel {padding: 0 tabbed_reader: true} });
                    panel.script_apply(vm, apply, scope, value);
                }
            }
            self.restore_after_theme = true;
        }
    }
}

#[derive(Default)]
struct WebTab {
    cold: bool,
    navigation: NativeSystemBrowserNavigation,
    last_valid: Option<Url>,
    id: LiveId,
    original_url: Option<Url>,
    article: Option<WidgetRef>,
    title: String,
    spawned: bool,
    location: Option<ReaderTab>,
    status: Option<String>,
    preview: Option<DocumentPreview>,
    save: Option<SavedCopy>,
}

impl WebTab {
    fn spawn(&mut self, cx: &mut Cx, account: Option<&OwnedUserId>) {
        let Some(url) = self.preview.as_ref().map(DocumentPreview::url)
            .or(self.last_valid.as_ref()).or(self.original_url.as_ref()) else { return };
        if !NATIVE_BROWSER && self.preview.is_none() {
            self.status = Some(crate::i18n::tr(
                "In-app browsing is unavailable on this platform. Use Open in browser."
            ).into());
            return;
        }
        WebBrowser::spawn_webview(cx, self.id, url, account);
        self.navigation = cx.system_browser(self.id).snapshot().unwrap_or_default();
        self.spawned = true;
        self.status = None;
    }

    fn current_url(&self) -> Option<Url> {
        self.original_url.as_ref()?;
        if self.preview.is_some() { return None; }
        http_url(&self.navigation.url)
    }

    fn export_url(&self) -> Option<Url> {
        // A preview's loopback capability must never leave its private tab.
        if self.preview.is_some() || self.original_url.is_none() { return None; }
        if self.navigation.url.is_empty() {
            return self.last_valid.clone().or_else(|| self.original_url.clone());
        }
        self.current_url()
    }

    fn title(&self) -> String {
        if let Some(url) = &self.original_url {
            let title = shorten_title(&self.navigation.title);
            if !title.is_empty() { return title; }
            return host_label(self.current_url().as_ref().unwrap_or(url));
        }
        let title = self
            .article
            .as_ref()
            .map(|panel| panel.as_article_panel().reader_title())
            .unwrap_or_default();
        if title.is_empty() {
            self.title.clone()
        } else {
            title
        }
    }

    fn close(&self, cx: &mut Cx) {
        if self.spawned {
            cx.system_browser(self.id).blur();
            cx.system_browser(self.id).close();
        }
        if let Some(panel) = &self.article {
            panel
                .as_article_panel()
                .action(cx, ModalRef::default(), &ArticleAction::Close);
        }
    }
}

impl WebBrowser {
    pub(crate) fn spawn_webview(cx: &mut Cx, id: LiveId, url: &Url, _account: Option<&OwnedUserId>) {
        #[cfg(target_os = "windows")]
        {
            let root = crate::app_data_dir();
            let account = _account
                .map(|user| crate::accounts::account_dir(root, user.as_ref()))
                .unwrap_or_else(|| root.join("webview-unattached"));
            cx.system_browser(id).set_data_directory(account.join("webview2"));
        }
        cx.system_browser(id).spawn_navigable(url.as_str());
    }

    fn session(&self) -> ReaderSession {
        let mut session = ReaderSession::default();
        if self.host == ReaderHost::Call { return session; }
        for (index, tab) in self.tabs.iter().enumerate() {
            if let Some(location) = &tab.location {
                if self.active_tab.is_some_and(|active| index <= active) {
                    session.active = session.tabs.len();
                }
                session.tabs.push(location.clone());
            }
        }
        session
    }

    fn save_session(&self) {
        if let Some(account) = &self.session_account
            && crate::sliding_sync::current_user_id().as_ref() == Some(account)
            && let Err(error) = self.persist(|session| session.save(account))
        {
            error!("Could not save reader tabs: {error}");
        }
    }

    fn persist(&self, write: impl FnOnce(ReaderSession) -> anyhow::Result<()>) -> anyhow::Result<()> {
        if self.host != ReaderHost::Call && !self.preserve_session {
            write(self.session())?;
        }
        Ok(())
    }

    fn prepare_shutdown(&mut self) {
        self.save_session();
        // Window teardown must release resources without overwriting the session
        // with an empty tab list. Explicit reader/tab closes still save normally.
        self.preserve_session = true;
    }

    fn active(&self) -> Option<&WebTab> {
        self.active_tab.and_then(|index| self.tabs.get(index))
    }

    fn browser_id(&self) -> Option<SystemBrowserId> {
        self.active()
            .filter(|tab| tab.spawned)
            .map(|tab| SystemBrowserId(tab.id))
    }

    fn close(&mut self, cx: &mut Cx) {
        for tab in self.tabs.drain(..) {
            tab.close(cx);
        }
        self.active_tab = None;
        self.save_session();
        self.session_account = None;
        self.attach_document(cx);
        self.tooltip(cx, ids!(web_tooltip)).hide(cx);
        self.redraw(cx);
    }

    fn open(&mut self, cx: &mut Cx, url: Url) {
        if http_url(url.as_str()).is_none() { return; }
        if self.host == ReaderHost::Call {
            if self.active().is_some_and(|t| t.status.is_none() && t.original_url.as_ref() == Some(&url)) { return; }
            self.close(cx);
        } else if let Some(index) = self.tabs.iter().position(|tab| {
            tab.current_url().as_ref() == Some(&url)
                || (tab.navigation.url.is_empty() && (tab.cold || tab.navigation.loading)
                    && tab.last_valid.as_ref().or(tab.original_url.as_ref()) == Some(&url))
        }) {
            self.select_tab(cx, index);
            return;
        }
        let mut tab = WebTab {
            id: LiveId::from_str(&format!("rinx.web_browser.tab.{}", LiveId::unique().0)),
            location: (self.host != ReaderHost::Call).then(|| ReaderTab::Web { url: url.to_string() }),
            original_url: Some(url),
            ..Default::default()
        };
        tab.spawn(cx, self.session_account.as_ref());
        self.tabs.push(tab);
        self.select_tab(cx, self.tabs.len() - 1);
    }

    fn new_article_panel(cx: &mut Cx) -> WidgetRef {
        cx.with_vm(|vm| {
            let template = script_eval!(vm, {
                use mod.prelude.widgets.*
                use mod.widgets.*
                ArticlePanel { padding: 0 tabbed_reader: true }
            });
            WidgetRef::script_from_value(vm, template)
        })
    }

    fn open_attachment(&mut self, cx: &mut Cx, title: String, preview: DocumentPreview, save: Option<SavedCopy>) {
        let id = LiveId::from_str(&format!("rinx.document.tab.{}", LiveId::unique().0));
        let mut tab = WebTab {
            id, title, preview: Some(preview), save,
            ..Default::default()
        };
        tab.spawn(cx, self.session_account.as_ref());
        self.tabs.push(tab);
        self.select_tab(cx, self.tabs.len() - 1);
    }

    fn open_document(
        &mut self,
        cx: &mut Cx,
        panel: WidgetRef,
        title: String,
        location: Option<ReaderTab>,
        save: Option<SavedCopy>,
    ) {
        self.tabs.push(WebTab {
            id: LiveId::from_str(&format!("rinx.document.tab.{}", LiveId::unique().0)),
            original_url: None,
            article: Some(panel),
            title,
            spawned: false,
            location,
            status: None,
            preview: None,
            save,
            ..Default::default()
        });
        self.select_tab(cx, self.tabs.len() - 1);
    }

    fn open_article(&mut self, cx: &mut Cx, room: OwnedRoomId, event: OwnedEventId) {
        let panel = Self::new_article_panel(cx);
        panel.as_article_panel().action(
            cx,
            ModalRef::default(),
            &ArticleAction::Read {
                room: room.clone(),
                event: event.clone(),
            },
        );
        self.open_document(
            cx,
            panel,
            crate::i18n::tr("Read full article").into(),
            Some(ReaderTab::Article { room, event }),
            None,
        );
    }

    fn restore(&mut self, cx: &mut Cx, session: &ReaderSession) {
        if self.host == ReaderHost::Call || !self.tabs.is_empty() { return; }
        let session = session.filtered(MAX_RESTORED_TABS);
        self.session_account = crate::sliding_sync::current_user_id();
        for location in session.tabs {
            let (original_url, title) = match &location {
                ReaderTab::Web { url } => (http_url(url), String::new()),
                ReaderTab::Article { .. } => (None, crate::i18n::tr("Read full article").to_owned()),
                ReaderTab::Markdown { attachment } => (None, attachment.filename.clone()),
            };
            self.tabs.push(WebTab {
                id: LiveId::from_str(&format!("rinx.web_browser.tab.{}", LiveId::unique().0)),
                original_url, title, location: Some(location), cold: true,
                ..Default::default()
            });
        }
        self.preserve_session = true;
        self.select_tab(cx, session.active);
        self.preserve_session = false;
    }

    // Only drawing an unobscured host starts a restored document or download.
    fn ensure_active(&mut self, cx: &mut Cx) {
        if self.host_hidden || self.overlay_occluded { return; }
        let Some(index) = self.active_tab else { return };
        let tab = &mut self.tabs[index];
        if !std::mem::take(&mut tab.cold) { return; }
        let id = tab.id;
        let Some(location) = &tab.location else { return };
        match location {
            ReaderTab::Web { .. } => {
                tab.spawn(cx, self.session_account.as_ref());
            }
            ReaderTab::Article { room, event } => {
                let panel = Self::new_article_panel(cx);
                panel.as_article_panel().action(cx, ModalRef::default(), &ArticleAction::Read {
                    room: room.clone(), event: event.clone(),
                });
                tab.article = Some(panel);
            }
            ReaderTab::Markdown { attachment } => {
                tab.status = Some(crate::i18n::tr("Loading file preview...").into());
                let account = self.session_account.clone();
                crate::sliding_sync::submit_async_request(
                    crate::sliding_sync::MatrixRequest::DownloadMedia {
                        media_source: attachment.media_source.clone(),
                        filename: attachment.filename.clone(),
                        max_bytes: crate::attachment_transport::MARKDOWN_LIMIT,
                        on_download_result: Box::new(move |result| {
                            let result = match result {
                                MediaDownloadResult::Downloaded(bytes) => {
                                    bytes.read_small(crate::attachment_transport::MARKDOWN_LIMIT).and_then(markdown_source)
                                }
                                MediaDownloadResult::Failed(error) => Err(error),
                                MediaDownloadResult::Cancelled => {
                                    Err("Download cancelled".into())
                                }
                            };
                            Cx::post_action(RestoredMarkdown {
                                tab: id,
                                account,
                                result,
                            });
                        }),
                    },
                );
            }
        }
        self.attach_document(cx);
        self.update_header(cx);
    }

    fn finish_markdown_restore(&mut self, cx: &mut Cx, result: &RestoredMarkdown) {
        if result.account != crate::sliding_sync::current_user_id()
            || crate::logout::logout_state_machine::is_logout_in_progress()
        {
            return;
        }
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == result.tab) else {
            return;
        };
        match &result.result {
            Ok(source) => {
                let panel = Self::new_article_panel(cx);
                match panel
                    .as_article_panel()
                    .read_markdown(cx, &tab.title, source)
                {
                    Ok(()) => {
                        tab.article = Some(panel);
                        tab.status = None;
                    }
                    Err(error) => tab.status = Some(error),
                }
            }
            Err(error) => tab.status = Some(error.clone()),
        }
        self.attach_document(cx);
        self.update_header(cx);
        self.redraw(cx);
    }

    fn attach_document(&mut self, cx: &mut Cx) {
        let panel = self.active().and_then(|tab| tab.article.clone());
        if let Some(mut slot) = self.view(cx, ids!(native_page)).borrow_mut() {
            slot.children.clear();
            if let Some(panel) = panel {
                slot.children.push((id!(article_page), panel));
            }
            cx.widget_tree_mark_dirty(slot.widget_uid());
            slot.redraw(cx);
        }
    }

    fn select_tab(&mut self, cx: &mut Cx, index: usize) {
        if index >= self.tabs.len() || self.active_tab == Some(index) {
            return;
        }
        if let Some(id) = self.browser_id() {
            // Detach only the native view. Its document, history, form inputs,
            // and scroll position remain alive until the tab is closed.
            cx.system_browser(id).detach();
        }
        self.active_tab = Some(index);
        self.save_session();
        self.attach_document(cx);
        self.update_header(cx);
        self.tooltip(cx, ids!(web_tooltip)).hide(cx);
        self.redraw(cx);
    }

    fn close_tab(&mut self, cx: &mut Cx, id: LiveId) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        let tab = self.tabs.remove(index);
        tab.close(cx);
        if self.tabs.is_empty() {
            self.active_tab = None;
            self.dismiss(cx);
        } else if let Some(active) = self.active_tab {
            // Closing a background tab must leave the current page selected.
            self.active_tab = Some(if index < active {
                active - 1
            } else if index == active {
                index.min(self.tabs.len() - 1)
            } else {
                active
            });
            self.update_header(cx);
        }
        self.attach_document(cx);
        self.tooltip(cx, ids!(web_tooltip)).hide(cx);
        self.save_session();
        self.redraw(cx);
    }

    fn dismiss(&self, cx: &mut Cx) {
        match self.host {
            ReaderHost::Workspace | ReaderHost::Window | ReaderHost::Modal => {
                cx.action(ReaderDismiss(self.widget_uid()));
            }
            ReaderHost::Call => {}
        }
    }

    fn shows_tabs(&self) -> bool {
        self.host != ReaderHost::Call && self.tabs.len() > 1
    }

    fn update_header(&mut self, cx: &mut Cx) {
        let controls = self.host != ReaderHost::Call;
        self.widget(cx, ids!(tab_strip)).set_visible(cx, self.shows_tabs());
        self.widget(cx, ids!(toolbar)).set_visible(cx, controls);
        self.widget(cx, ids!(web_rule)).set_visible(cx, controls);
        self.widget(cx, ids!(web_close)).set_visible(cx, self.host == ReaderHost::Modal);
        if let Some(mut toolbar) = self.view(cx, ids!(toolbar)).borrow_mut() {
            toolbar.walk.height = Size::Fixed(if self.host == ReaderHost::Modal { 44. } else { 40. });
        }
        let Some(tab) = self.active() else { return };
        let web = tab.original_url.is_some();
        let current = tab.current_url();
        let nav = &tab.navigation;
        let status = if web && !NATIVE_BROWSER {
            Some(crate::i18n::tr("In-app browsing is unavailable on this platform. Use Open in browser."))
        } else {
            tab.status.as_deref()
        };
        let loading = web && nav.loading && status.is_none();
        let failed = status.is_some() && (web || tab.preview.is_some());
        let external = controls && tab.export_url().is_some();
        let back = web && nav.can_back;
        let forward = web && nav.can_forward;
        for (path, visible) in [
            (ids!(web_back), back),
            (ids!(back_disabled), web && !back),
            (ids!(web_forward), forward),
            (ids!(forward_disabled), web && !forward),
            (ids!(web_reopen), web && !loading),
            (ids!(web_stop), loading),
            (ids!(web_progress), loading),
            (ids!(address), web),
            (ids!(web_title), !web),
            (ids!(web_save), tab.save.is_some()),
            (ids!(web_copy), current.is_some()),
            (ids!(web_external), external),
            (ids!(recovery), status.is_some()),
            (ids!(web_status), status.is_some()),
            (ids!(retry), failed),
            (ids!(retry_external), failed && external),
        ] {
            let widget = self.widget(cx, path);
            if !visible && widget.area() != Area::Empty && cx.has_key_focus(widget.area()) {
                cx.set_key_focus(Area::Empty);
            }
            widget.set_visible(cx, visible);
        }
        if web {
            let protocol = match current.as_ref().map(Url::scheme) {
                Some("https") => "HTTPS",
                Some("http") => crate::i18n::tr("HTTP (unencrypted)"),
                _ if !nav.url.is_empty() => crate::i18n::tr("Unknown origin"),
                _ => crate::i18n::tr("Connecting…"),
            };
            self.label(cx, ids!(web_scheme)).set_text(cx, protocol);
            self.label(cx, ids!(web_address)).set_text(cx, &current.as_ref().map(host_label).unwrap_or_default());
        } else {
            self.label(cx, ids!(web_title)).set_text(cx, &shorten_title(&tab.title()));
        }
        if let Some(message) = status {
            self.label(cx, ids!(web_status)).set_text(cx, message);
            self.button(cx, ids!(retry)).set_text(cx, crate::i18n::tr("Reload"));
            self.button(cx, ids!(retry_external)).set_text(cx, crate::i18n::tr(external_label()));
        }
    }

    fn retry(&mut self, cx: &mut Cx) {
        let Some(index) = self.active_tab else { return };
        let tab = &mut self.tabs[index];
        if tab.status.is_none() { return; }
        tab.spawn(cx, self.session_account.as_ref());
        self.update_header(cx);
        self.redraw(cx);
    }

    fn reload_or_stop(&mut self, cx: &mut Cx) {
        let Some(tab) = self.active().filter(|t| t.spawned && t.original_url.is_some()) else { return };
        if tab.status.is_some() {
            self.retry(cx);
        } else if tab.navigation.loading {
            cx.system_browser(tab.id).stop();
        } else {
            cx.system_browser(tab.id).reload();
        }
    }

    fn history_back(&self, cx: &mut Cx) -> bool {
        if let Some(tab) = self.active().filter(|tab| tab.navigation.can_back && tab.original_url.is_some()) {
            cx.system_browser(tab.id).history_go(-1);
            return true;
        }
        false
    }

}

impl Widget for WebBrowser {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        if std::mem::take(&mut self.restore_after_theme) {
            self.attach_document(cx);
            self.update_header(cx);
        }
        if matches!(event, Event::QuitRequested(_) | Event::Shutdown) {
            self.prepare_shutdown();
        }
        if matches!(event, Event::Shutdown) {
            self.close(cx);
            return;
        }
        if self.tabs.is_empty() {
            return;
        }
        let active = self.active().map(|tab| tab.id);
        let mut generated = cx.capture_actions(|cx| self.view.handle_event(cx, event, scope));
        let close_active = generated.iter().any(|action| {
            matches!(
                action.downcast_ref::<ArticleAction>(),
                Some(ArticleAction::Close)
            )
        });
        generated.retain(|action| {
            !matches!(
                action.downcast_ref::<ArticleAction>(),
                Some(ArticleAction::Close)
            )
        });
        cx.extend_actions(generated);
        if close_active {
            if let Some(id) = active {
                self.close_tab(cx, id);
            }
        }
        let background: Vec<_> = self
            .tabs
            .iter()
            .filter(|tab| Some(tab.id) != active)
            .filter_map(|tab| tab.article.clone().map(|panel| (tab.id, panel)))
            .collect();
        for (id, panel) in background {
            let mut generated = cx.capture_actions(|cx| {
                panel
                    .as_article_panel()
                    .handle_background_event(cx, event, scope)
            });
            let close = generated.iter().any(|action| {
                matches!(
                    action.downcast_ref::<ArticleAction>(),
                    Some(ArticleAction::Close)
                )
            });
            generated.retain(|action| {
                !matches!(
                    action.downcast_ref::<ArticleAction>(),
                    Some(ArticleAction::Close)
                )
            });
            cx.extend_actions(generated);
            if close {
                self.close_tab(cx, id);
            }
        }
        if let Event::Actions(actions) = event {
            for action in actions {
                if let Some(result) = action.downcast_ref::<RestoredMarkdown>() {
                    self.finish_markdown_restore(cx, result);
                }
                if let Some(navigation) = action.downcast_ref::<NativeSystemBrowserNavigation>() {
                    if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id.0 == navigation.browser_id) {
                        if navigation.revision != 0 && navigation.revision <= tab.navigation.revision { continue; }
                        tab.navigation = navigation.clone();
                        if let Some(url) = tab.current_url() {
                            tab.last_valid = Some(url);
                        }
                        tab.status = navigation.error.as_ref().map(|_| {
                            crate::i18n::tr(if tab.preview.is_some() {
                                "File preview unavailable. You can download the original from chat."
                            } else {
                                "Unable to load this page in the app. Use Open in browser."
                            }).to_owned()
                        });
                        self.update_header(cx);
                        self.redraw(cx);
                    }
                }
            }
            if self.active().is_some_and(|tab| tab.article.is_some()) {
                self.update_header(cx);
            }
            let tab_bar = self.tab_bar(cx, ids!(web_tabs));
            for action in actions {
                let Some(action) = action.as_widget_action() else {
                    continue;
                };
                if !self.shows_tabs() || action.widget_uid != tab_bar.widget_uid() {
                    continue;
                }
                match action.cast() {
                    TabBarAction::TabWasPressed(id) => {
                        if let Some(index) = self.tabs.iter().position(|tab| tab.id == id) {
                            self.select_tab(cx, index);
                        }
                    }
                    TabBarAction::TabCloseWasPressed(id) => self.close_tab(cx, id),
                    _ => {}
                }
            }
            if self.host_hidden || self.overlay_occluded { return; }
            if self.button(cx, ids!(retry)).clicked(actions) { self.retry(cx); }
            if self.host == ReaderHost::Call { return; }
            for (path, text) in [
                (ids!(web_close), "Close"),
                (ids!(web_back), "Back"),
                (ids!(web_forward), "Forward"),
                (ids!(web_reopen), "Reload"),
                (ids!(web_stop), "Stop loading"),
                (ids!(web_copy), "Copy link"),
                (ids!(web_external), external_label()),
                (ids!(web_save), "Save a copy"),
            ] {
                let button = self.navigation_bar_button(cx, path);
                if let Some(action) = actions.find_widget_action(button.widget_uid()) {
                    match action.cast() {
                        NavigationBarButtonAction::HoverIn { widget_rect } => {
                            let pos = dvec2(
                                widget_rect.pos.x.max(8.0),
                                (widget_rect.pos.y - 26.0).max(0.0),
                            );
                            self.tooltip(cx, ids!(web_tooltip)).show_with_options(
                                cx,
                                pos,
                                crate::i18n::tr(text),
                            );
                        }
                        NavigationBarButtonAction::HoverOut => {
                            self.tooltip(cx, ids!(web_tooltip)).hide(cx)
                        }
                        _ => {}
                    }
                }
            }
            if self.host == ReaderHost::Modal && self.navigation_bar_button(cx, ids!(web_close)).clicked(actions) {
                self.dismiss(cx);
            }
            if self.navigation_bar_button(cx, ids!(web_back)).clicked(actions) {
                self.history_back(cx);
            }
            if self.navigation_bar_button(cx, ids!(web_forward)).clicked(actions)
                && let Some(tab) = self.active().filter(|t| t.navigation.can_forward && t.original_url.is_some())
            {
                cx.system_browser(tab.id).history_go(1);
            }
            if self.navigation_bar_button(cx, ids!(web_reopen)).clicked(actions)
                || self.navigation_bar_button(cx, ids!(web_stop)).clicked(actions)
            {
                self.reload_or_stop(cx);
            }
            if self.navigation_bar_button(cx, ids!(web_copy)).clicked(actions)
                && let Some(url) = self.active().and_then(WebTab::current_url)
            {
                cx.copy_to_clipboard(url.as_str());
                super::popup_list::enqueue_popup_notification(
                    crate::i18n::tr("Link copied"), super::popup_list::PopupKind::Success, Some(1.5),
                );
            }
            if (self.navigation_bar_button(cx, ids!(web_external)).clicked(actions)
                || self.button(cx, ids!(retry_external)).clicked(actions))
                && let Some(url) = self.active().and_then(WebTab::export_url)
            {
                // Capability URLs must not be printed to the application log.
                #[cfg(not(target_env = "ohos"))]
                if robius_open::Uri::new(url.as_str()).open().is_err() {
                    super::popup_list::enqueue_popup_notification(
                        crate::i18n::tr("Could not open browser"), super::popup_list::PopupKind::Error, Some(3.0),
                    );
                }
                #[cfg(target_env = "ohos")]
                crate::utils::open_url_external(url.as_str());
            }
            if self.navigation_bar_button(cx, ids!(web_save)).clicked(actions) {
                if let Some(copy) = self.active().and_then(|tab| tab.save.clone()) {
                    super::attachment_download::save_loaded_attachment(copy.filename, copy.bytes);
                }
            }
        }
        if self.host == ReaderHost::Modal && !self.overlay_occluded && !self.host_hidden
            && (event.back_pressed()
            || matches!(
                event,
                Event::KeyDown(KeyEvent {
                    key_code: KeyCode::Escape,
                    ..
                })
            )) && !self.history_back(cx)
        {
            self.dismiss(cx);
        }
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        if std::mem::take(&mut self.restore_after_theme) {
            self.attach_document(cx);
            self.update_header(cx);
        }
        self.ensure_active(cx);
        let walk = if self.host == ReaderHost::Modal {
            crate::home::mobile::modal_walk(cx, walk, self.view.layout.padding.bottom)
        } else { walk };
        while let Some(item) = self.view.draw_walk(cx, scope, walk).step() {
            if let Some(mut bar) = item.as_tab_bar().borrow_mut() {
                let walk = bar.walk(cx);
                bar.begin(cx, self.active_tab, true, walk);
                for tab in &self.tabs {
                    let title = tab.title();
                    let label = shorten_title(&title);
                    bar.draw_tab(cx, tab.id, &label, id!(CloseableTab));
                }
                bar.end(cx);
            }
        }
        if let Some(id) = self.browser_id() {
            let area = self.view(cx, ids!(web_surface)).area();
            let visible = !self.host_hidden && !self.overlay_occluded
                && self.active().is_some_and(|tab| tab.status.is_none());
            cx.system_browser(id).update(area, visible);
        }
        DrawStep::done()
    }
}

impl WebBrowserRef {
    pub fn close_local(&self, cx: &mut Cx) {
        if let Some(mut inner) = self.borrow_mut() { inner.close(cx); }
    }

    pub fn set_host(&self, cx: &mut Cx, host: ReaderHost) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.host = host;
            if host != ReaderHost::Modal {
                inner.view.layout.padding = Default::default();
            }
            inner.update_header(cx);
        }
    }

    pub fn blur(&self, cx: &mut Cx) {
        if let Some(id) = self.browser_id() { cx.system_browser(id).blur(); }
    }

    pub fn modal_back(&self, cx: &mut Cx, modal: ModalRef) {
        if let Some(mut inner) = self.borrow_mut()
            && inner.host == ReaderHost::Modal && !inner.history_back(cx)
        {
            inner.close(cx);
            modal.close(cx);
        }
    }

    pub fn display_title(&self) -> String {
        let Some(inner) = self.borrow() else { return String::new() };
        if inner.tabs.len() > 1 {
            return format!("{} ({})", crate::i18n::tr("Web pages"), inner.tabs.len());
        }
        inner.active().map(|tab| shorten_title(&tab.title()))
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| crate::i18n::tr("Web pages").into())
    }

    #[cfg(test)]
    pub(crate) fn overlay_occluded(&self) -> bool {
        self.borrow().is_some_and(|inner| inner.overlay_occluded)
    }

    /// Hide the native surface while a foreground dialog covers this host.
    /// Detaching keeps the page, navigation history, form inputs and scroll alive.
    pub fn set_overlay_occluded(&self, cx: &mut Cx, occluded: bool) {
        if let Some(mut inner) = self.borrow_mut() {
            if inner.overlay_occluded == occluded { return; }
            inner.overlay_occluded = occluded;
            if occluded {
                if let Some(id) = inner.browser_id() { cx.system_browser(id).detach(); }
            }
            inner.redraw(cx);
        }
    }

    /// Background dock tabs keep their browser session without covering the foreground tab.
    pub fn set_host_visible(&self, cx: &mut Cx, visible: bool) {
        if let Some(mut inner) = self.borrow_mut() {
            if inner.host_hidden == !visible { return; }
            inner.host_hidden = !visible;
            inner.redraw(cx);
            if !visible {
                if let Some(id) = inner.browser_id() { cx.system_browser(id).detach(); }
            }
        }
    }

    pub fn action(&self, cx: &mut Cx, modal: ModalRef, action: &WebBrowserAction) {
        if !action.allowed() {
            return;
        }
        let Some(mut inner) = self.borrow_mut() else {
            return;
        };
        if inner.host == ReaderHost::Call {
            match action {
                WebBrowserAction::Open(url) => inner.open(cx, url.clone()),
                WebBrowserAction::Close => inner.close(cx),
                _ => {}
            }
            return;
        }
        if inner.tabs.is_empty()
            && !matches!(
                action,
                WebBrowserAction::Close | WebBrowserAction::Restore { .. }
            )
        {
            inner.session_account = crate::sliding_sync::current_user_id();
            inner.preserve_session = false;
        }
        match action {
            WebBrowserAction::Open(url) => {
                inner.open(cx, url.clone());
                modal.open(cx);
            }
            WebBrowserAction::Close => {
                inner.close(cx);
                modal.close(cx);
            }
            WebBrowserAction::OpenMarkdown {
                title,
                source,
                attachment,
                save,
                ..
            } => {
                let panel = WebBrowser::new_article_panel(cx);
                if let Err(error) = panel.as_article_panel().read_markdown(cx, title, source) {
                    crate::shared::popup_list::enqueue_popup_notification(
                        error,
                        crate::shared::popup_list::PopupKind::Error,
                        None,
                    );
                    if inner.tabs.is_empty() {
                        inner.dismiss(cx);
                    }
                    return;
                }
                inner.open_document(
                    cx,
                    panel,
                    title.clone(),
                    attachment
                        .clone()
                        .map(|attachment| ReaderTab::Markdown { attachment }),
                    save.clone(),
                );
                modal.open(cx);
            }
            WebBrowserAction::OpenAttachment { title, preview, save, .. } => {
                inner.open_attachment(cx, title.clone(), preview.clone(), save.clone());
                modal.open(cx);
            }
            WebBrowserAction::ReadArticle { room, event } => {
                inner.open_article(cx, room.clone(), event.clone());
                modal.open(cx);
            }
            WebBrowserAction::Restore { session, .. } => {
                inner.restore(cx, session);
                if !inner.tabs.is_empty() {
                    modal.open(cx);
                }
            }
        }
    }

    pub fn session(&self) -> ReaderSession {
        self.borrow()
            .map(|inner| inner.session())
            .unwrap_or_default()
    }

    pub fn prepare_shutdown(&self) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.prepare_shutdown();
        }
    }

    pub fn browser_id(&self) -> Option<SystemBrowserId> {
        self.borrow().and_then(|inner| inner.browser_id())
    }

    /// Shows the reader's tab at `index`, as its tab strip does.
    #[cfg(test)]
    pub fn select_tab(&self, cx: &mut Cx, index: usize) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.select_tab(cx, index);
        }
    }

    /// How many tabs the reader has open, saved or not.
    #[cfg(test)]
    pub(crate) fn tab_count(&self) -> usize {
        self.borrow().map_or(0, |inner| inner.tabs.len())
    }
}

fn external_label() -> &'static str {
    match crate::i18n::language() {
        crate::i18n::Language::Chinese => "Open in system browser",
        crate::i18n::Language::English => "Open in browser",
    }
}

fn host_label(url: &Url) -> String {
    url[url::Position::BeforeHost..url::Position::AfterPort].to_owned()
}

fn shorten_title(title: &str) -> String {
    let clean: String = title.chars().filter(|c| !c.is_control()
        && !matches!(*c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .skip_while(|c| c.is_whitespace()).take(33).collect();
    if clean.chars().count() > 32 {
        format!("{}…", clean.chars().take(31).collect::<String>())
    } else {
        clean.trim_end().to_owned()
    }
}

#[cfg(test)]
#[path = "web_browser_message_links.rs"]
mod message_link_tests;

#[cfg(test)]
mod session_tests {
    use super::*;

    fn browser(cx: &mut Cx) -> WebBrowserRef {
        cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let value = script_eval!(vm, { mod.widgets.WebBrowser {} });
            WidgetRef::script_from_value(vm, value).as_web_browser()
        })
    }

    fn native(cx: &mut Cx, reader: &WebBrowserRef, layer: NativeLayerId, kind: NativeLayerEventKind) {
        let actions = cx.capture_actions(|cx| {
            crate::shared::system_browser::handle_event(cx, &Event::NativeLayer(NativeLayerEvent { layer, kind }));
        });
        reader.borrow_mut().unwrap().handle_event(cx, &Event::Actions(actions), &mut Scope::empty());
    }

    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "windows"))]
    #[test]
    fn workspace_chrome_tracks_native_navigation_without_recreating_the_layer() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let reader = browser(&mut cx);
        reader.set_host(&mut cx, ReaderHost::Workspace);
        let open = |cx: &mut Cx, url: &str| {
            reader.action(cx, ModalRef::default(), &WebBrowserAction::Open(url.parse().unwrap()));
        };
        open(&mut cx, "https://example.org/first");
        open(&mut cx, "https://example.org/first");
        assert_eq!(reader.tab_count(), 1);
        assert_eq!(reader.display_title(), "example.org");
        let id = reader.browser_id().unwrap();
        let layer = cx.system_browser(id).layer_id().unwrap();
        {
            let inner = reader.borrow().unwrap();
            assert!(!inner.widget(&cx, ids!(tab_strip)).visible());
            assert!(!inner.widget(&cx, ids!(web_close)).visible());
            assert!(!inner.widget(&cx, ids!(web_back)).visible());
            assert!(inner.widget(&cx, ids!(web_progress)).visible());
            assert!(!inner.widget(&cx, ids!(web_status)).visible());
        }
        let url = "https://origin.example:8443/a?q=2#one";
        native(&mut cx, &reader, layer, NativeLayerEventKind::Url(url.into()));
        native(&mut cx, &reader, layer, NativeLayerEventKind::Title("Shop\u{202e}\n 2".into()));
        native(&mut cx, &reader, layer, NativeLayerEventKind::Nav { can_back: true, can_forward: false });
        native(&mut cx, &reader, layer, NativeLayerEventKind::Loading(false));
        assert_eq!(reader.display_title(), "Shop 2");
        {
            let mut inner = reader.borrow_mut().unwrap();
            assert_eq!(inner.label(&cx, ids!(web_address)).text(), "origin.example:8443");
            assert!(inner.widget(&cx, ids!(web_back)).visible());
            assert!(!inner.widget(&cx, ids!(web_forward)).visible());
            inner.reload_or_stop(&mut cx);
        }
        assert_eq!(cx.system_browser(id).layer_id(), Some(layer));
        open(&mut cx, "https://origin.example:8443/a?q=2#two");
        open(&mut cx, "https://origin.example:8443/a?q=3#one");
        open(&mut cx, "https://origin.example/a?q=2#one");
        open(&mut cx, url);
        assert_eq!(reader.browser_id(), Some(id));
        assert_eq!(reader.tab_count(), 4);
        assert!(reader.borrow().unwrap().widget(&cx, ids!(tab_strip)).visible());
        assert_eq!(reader.display_title(), format!("{} (4)", crate::i18n::tr("Web pages")));
        native(&mut cx, &reader, layer, NativeLayerEventKind::Url("file:///tmp/private".into()));
        assert!(reader.borrow().unwrap().active().unwrap().export_url().is_none());
        native(&mut cx, &reader, layer, NativeLayerEventKind::Closed);
        assert!(reader.borrow().unwrap().widget(&cx, ids!(retry)).visible());
        reader.borrow_mut().unwrap().retry(&mut cx);
        assert_ne!(cx.system_browser(id).layer_id(), Some(layer));
        assert_eq!(cx.system_browser(id).snapshot().unwrap().requested_url, url);
    }

    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "windows"))]
    #[test]
    fn workspace_at_sidebar_width_has_one_toolbar_and_no_hidden_tab_gap() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let reader = browser(&mut cx);
        reader.set_host(&mut cx, ReaderHost::Workspace);
        reader.action(&mut cx, ModalRef::default(), &WebBrowserAction::Open(
            "https://example.org".parse().unwrap(),
        ));
        let layer = cx.system_browser(reader.browser_id().unwrap()).layer_id().unwrap();
        native(&mut cx, &reader, layer, NativeLayerEventKind::Url(
            "https://a-long-domain-name-that-will-be-truncated.example.org:8443/".into(),
        ));
        let mut inner = reader.borrow_mut().unwrap();
        for width in [420., 440.] {
            let size = dvec2(width, 600.);
            let pass = DrawPass::new(&mut cx);
            pass.set_size(&mut cx, size);
            let mut list = DrawList2d::new(&mut cx);
            let overlay = cx.with_vm(|vm| Overlay::script_new(vm));
            cx.redraw_all();
            let event = std::mem::take(&mut cx.new_draw_event);
            {
                let mut draw = CxDraw::new(&mut cx, &event);
                let mut cx2d = Cx2d::new(&mut draw);
                cx2d.begin_pass(&pass, None);
                list.begin_always(&mut cx2d);
                overlay.begin(&mut cx2d);
                cx2d.begin_root_turtle(size, Layout::flow_overlay());
                inner.draw_walk_all(&mut cx2d, &mut Scope::empty(), Walk {
                    width: Size::Fixed(width), height: Size::Fixed(size.y), ..Default::default()
                });
                cx2d.end_pass_sized_turtle();
                overlay.end(&mut cx2d);
                list.end(&mut cx2d);
                cx2d.end_pass(&pass);
            }
            let surface = inner.widget(&cx, ids!(web_surface)).area().rect(&cx);
            assert!((surface.pos.y - 41.).abs() < 0.5, "{surface:?}");
            let address = inner.widget(&cx, ids!(address)).area().rect(&cx);
            let globe = inner.widget(&cx, ids!(web_external)).area().rect(&cx);
            assert!(address.size.x > 200. && address.size.y == 30., "{address:?}");
            assert!(globe.pos.x >= address.pos.x + address.size.x && globe.pos.x + globe.size.x <= width,
                "{address:?} {globe:?}");
        }
    }

    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "windows"))]
    #[test]
    fn call_replaces_one_layer_and_never_records_or_dismisses_a_reader() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let reader = browser(&mut cx);
        reader.set_host(&mut cx, ReaderHost::Workspace);
        reader.action(&mut cx, ModalRef::default(), &WebBrowserAction::Open("https://example.org/".parse().unwrap()));
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("reader_tabs.json");
        reader.session().save_to(&path).unwrap();
        let before = std::fs::read(&path).unwrap();
        let call = cx.with_vm(|vm| {
            let value = script_eval!(vm, { mod.widgets.WebBrowser {} });
            WidgetRef::script_from_value(vm, value).as_web_browser()
        });
        call.set_host(&mut cx, ReaderHost::Call);
        let open = |cx: &mut Cx, address: &str| {
            call.action(cx, ModalRef::default(), &WebBrowserAction::Open(address.parse().unwrap()));
        };
        open(&mut cx, "https://call.example/#voice");
        let old = call.browser_id().unwrap();
        open(&mut cx, "https://call.example/#voice");
        assert_eq!(call.browser_id(), Some(old));
        open(&mut cx, "https://call.example/#video");
        assert!(cx.system_browser(old).snapshot().is_none());
        assert_eq!(call.tab_count(), 1);
        assert!(call.session().tabs.is_empty());
        assert!(call.borrow().unwrap().session_account.is_none());
        for path in [ids!(toolbar), ids!(tab_strip), ids!(web_rule)] {
            assert!(!call.borrow().unwrap().widget(&cx, path).visible());
        }
        call.borrow().unwrap().persist(|session| session.save_to(&path)).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let actions = cx.capture_actions(|cx| call.close_local(cx));
        call.borrow().unwrap().persist(|session| session.save_to(&path)).unwrap();
        assert!(!actions.iter().any(|a| a.is::<WebBrowserAction>() || a.is::<ReaderDismiss>()));
        assert_eq!(call.tab_count(), 0);
        call.action(&mut cx, ModalRef::default(), &WebBrowserAction::Restore {
            account: None, session: reader.session(),
        });
        assert_eq!(call.tab_count(), 0);
        assert_eq!(reader.tab_count(), 1);
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn desktop_escape_and_theme_reapply_preserve_the_host_and_scoped_close() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let reader = browser(&mut cx);
        reader.set_host(&mut cx, ReaderHost::Window);
        reader.action(&mut cx, ModalRef::default(), &WebBrowserAction::Open("https://example.org/".parse().unwrap()));
        let mut inner = reader.borrow_mut().unwrap();
        cx.with_vm(|vm| {
            let value = script_eval!(vm, { mod.widgets.WebBrowser {} });
            inner.script_apply(vm, &Apply::ScriptReapply, &mut Scope::empty(), value);
        });
        let actions = cx.capture_actions(|cx| {
            let key = KeyEvent { key_code: KeyCode::Escape, ..Default::default() };
            inner.handle_event(cx, &Event::KeyDown(key.clone()), &mut Scope::empty());
            inner.handle_event(cx, &Event::KeyUp(key), &mut Scope::empty());
        });
        assert!(!actions.iter().any(|a| a.is::<WebBrowserAction>() || a.is::<ReaderDismiss>()));
        assert_eq!(inner.host, ReaderHost::Window);
        assert_eq!(inner.view.layout.padding.top, 0.);
        assert_eq!(inner.view.layout.padding.bottom, 0.);
        assert!(!inner.widget(&cx, ids!(web_close)).visible());
        let id = inner.tabs[0].id;
        let actions = cx.capture_actions(|cx| inner.close_tab(cx, id));
        assert!(actions.iter().any(|a| a.downcast_ref::<ReaderDismiss>().is_some_and(|d| d.0 == inner.widget_uid())));
        assert!(!actions.iter().any(|a| a.is::<WebBrowserAction>()));
    }

    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "windows"))]
    #[test]
    fn restored_pages_start_only_on_visible_selection() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let reader = browser(&mut cx);
        reader.set_host(&mut cx, ReaderHost::Workspace);
        reader.set_host_visible(&mut cx, false);
        let mut inner = reader.borrow_mut().unwrap();
        inner.restore(&mut cx, &ReaderSession {
            active: 11,
            tabs: (0..20).map(|i| ReaderTab::Web { url: format!("https://example.org/{i}") }).collect(),
        });
        assert_eq!(inner.active_tab, Some(11));
        inner.ensure_active(&mut cx);
        assert!(inner.tabs.iter().all(|t| t.cold && !t.spawned));
        inner.host_hidden = false;
        inner.overlay_occluded = true;
        inner.ensure_active(&mut cx);
        assert!(inner.browser_id().is_none());
        inner.overlay_occluded = false;
        inner.ensure_active(&mut cx);
        assert_eq!(inner.tabs.iter().filter(|t| t.spawned).count(), 1);
        assert!(inner.tabs[11].spawned);
        inner.select_tab(&mut cx, 3);
        inner.ensure_active(&mut cx);
        assert_eq!(inner.tabs.iter().filter(|t| t.spawned).count(), 2);
    }

    #[test]
    fn rejects_untrusted_external_schemes_and_control_characters() {
        for url in ["file:///x", "javascript:alert(1)", "https:///x", "https://", "http://x\n.y"] {
            assert!(http_url(url).is_none(), "{url:?}");
        }
        assert_eq!(host_label(&http_url("https://u@host.test:443/x").unwrap()), "host.test");
    }

    #[test]
    fn restore_keeps_order_and_selection_ignores_duplicates_and_unsafe_schemes() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let browser = browser(&mut cx);
        let action = WebBrowserAction::Restore {
            account: None,
            session: ReaderSession {
                active: 2,
                tabs: vec![
                    ReaderTab::Web {
                        url: "https://example.org/first".into(),
                    },
                    ReaderTab::Web {
                        url: "file:///tmp/private".into(),
                    },
                    ReaderTab::Web {
                        url: "https://example.org/second".into(),
                    },
                ],
            },
        };
        browser.action(&mut cx, ModalRef::default(), &action);
        browser.action(&mut cx, ModalRef::default(), &action);
        let session = browser.session();
        assert_eq!(session.tabs.len(), 2);
        assert_eq!(session.active, 1);
        assert!(matches!(&session.tabs[1], ReaderTab::Web { url } if url.ends_with("/second")));
        let first = browser.borrow().unwrap().tabs[0].id;
        browser.borrow_mut().unwrap().close_tab(&mut cx, first);
        assert_eq!(browser.session().active, 0);
        assert_eq!(browser.session().tabs.len(), 1);
    }

    #[test]
    fn another_accounts_restore_is_rejected() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let browser = browser(&mut cx);
        browser.action(
            &mut cx,
            ModalRef::default(),
            &WebBrowserAction::Restore {
                account: Some("@other:example.org".try_into().unwrap()),
                session: ReaderSession {
                    active: 0,
                    tabs: vec![ReaderTab::Web {
                        url: "https://example.org".into(),
                    }],
                },
            },
        );
        assert!(browser.session().tabs.is_empty());
    }

    #[test]
    fn browser_failure_is_scoped_to_its_tab_and_a_new_navigation_clears_it() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let browser = browser(&mut cx);
        let mut inner = browser.borrow_mut().unwrap();
        inner.open(&mut cx, "https://example.org/first".parse().unwrap());
        inner.open(&mut cx, "https://example.org/second".parse().unwrap());
        let first = inner.tabs[0].id;
        let actions = cx.capture_actions(|cx| cx.action(NativeSystemBrowserNavigation {
            browser_id: first.0,
            error: Some("runtime unavailable".into()),
            ..Default::default()
        }));
        inner.handle_event(&mut cx, &Event::Actions(actions), &mut Scope::empty());
        let load_error = crate::i18n::tr("Unable to load this page in the app. Use Open in browser.");
        assert_eq!(inner.tabs[0].status.as_deref(), Some(load_error));
        assert!(inner.tabs[1].status.is_none());
        inner.select_tab(&mut cx, 0);
        let expected = if cfg!(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "windows")) {
            load_error
        } else {
            crate::i18n::tr("In-app browsing is unavailable on this platform. Use Open in browser.")
        };
        assert_eq!(inner.label(&mut cx, ids!(web_status)).text(), expected);
        let actions = cx.capture_actions(|cx| cx.action(NativeSystemBrowserNavigation {
            browser_id: first.0,
            loading: true,
            ..Default::default()
        }));
        inner.handle_event(&mut cx, &Event::Actions(actions), &mut Scope::empty());
        assert!(inner.tabs[0].status.is_none());
    }

    #[test]
    fn a_tab_saves_the_document_the_app_made_for_it() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let browser = browser(&mut cx);
        let open = |title: &str, save: Option<SavedCopy>| WebBrowserAction::OpenMarkdown {
            title: title.into(),
            source: format!("# {title}\n\nText.").into(),
            account: None,
            attachment: None,
            save,
        };
        let copy = SavedCopy { filename: "answer.md".into(), bytes: Arc::from(&b"# Answer"[..]) };
        browser.action(&mut cx, ModalRef::default(), &open("Answer", Some(copy)));
        {
            let inner = browser.borrow().unwrap();
            assert_eq!(inner.tabs.len(), 1);
            assert_eq!(inner.tabs[0].save.as_ref().map(|copy| copy.filename.as_str()), Some("answer.md"));
            assert!(inner.widget(&mut cx, ids!(web_save)).visible());
            // What the app made is not a place to go back to after a restart.
            assert!(inner.session().tabs.is_empty());
        }
        // A document out of chat is saved from its message, not from its tab.
        browser.action(&mut cx, ModalRef::default(), &open("Notes", None));
        let mut inner = browser.borrow_mut().unwrap();
        assert_eq!(inner.active_tab, Some(1));
        assert!(!inner.widget(&mut cx, ids!(web_save)).visible());
        inner.select_tab(&mut cx, 0);
        assert!(inner.widget(&mut cx, ids!(web_save)).visible());
    }

    #[test]
    fn late_markdown_download_cannot_reopen_a_closed_tab_or_switch_the_active_tab() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let browser = browser(&mut cx);
        let id = LiveId::unique();
        let mut inner = browser.borrow_mut().unwrap();
        inner.tabs.push(WebTab {
            id,
            original_url: None,
            article: None,
            title: "notes.md".into(),
            spawned: false,
            location: None,
            status: Some("Loading".into()),
            preview: None,
            ..Default::default()
        });
        inner.open(&mut cx, "https://example.org".parse().unwrap());
        let result = RestoredMarkdown {
            tab: id,
            account: None,
            result: Ok("# Notes\n\nRestored.".into()),
        };
        inner.finish_markdown_restore(&mut cx, &result);
        assert!(inner.tabs[0].article.is_some());
        assert_eq!(inner.active_tab, Some(1));
        inner.close_tab(&mut cx, id);
        inner.finish_markdown_restore(&mut cx, &result);
        assert_eq!(inner.tabs.len(), 1);
        assert!(inner.active().unwrap().original_url.is_some());
    }
}
