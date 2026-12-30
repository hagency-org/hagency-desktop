//! Matrix mini-app cards: native article packages and separate WebKit link apps.

use makepad_widgets::*;
use crate::shared::system_browser::{NativeSystemBrowserNavigation, SystemBrowserCx, SystemBrowserCx2d};
use ruma::{
    OwnedTransactionId, OwnedUserId, TransactionId,
    events::room::message::{MessageType, RoomMessageEventContent},
};
use serde::{Deserialize, Serialize};
use crate::{
    article_app::{backend::ArticleContent, document::Cover},
    home::rooms_list::RoomsListRef,
    media_cache::MediaCacheEntry,
    shared::{
        navigation_bar_button::{NavigationBarButtonWidgetRefExt, NavigationBarButtonWidgetExt},
        popup_list::{PopupKind, enqueue_popup_notification},
    },
    sliding_sync::{current_user_id, get_client, spawn_async_task, TimelineKind},
    utils::RoomNameId,
};

pub const MSGTYPE: &str = "rs.robius.robrix.mini_app";
const BROWSER: LiveId = live_id!(robrix_web_mini_app);
const CAPTION_PADDING: f64 = if cfg!(target_os = "macos") { 28.0 } else { 0.0 };

pub fn is_timeline_event(event: &ruma::events::AnySyncTimelineEvent) -> bool {
    let ruma::events::AnySyncTimelineEvent::MessageLike(event) = event else {
        return false;
    };
    event.original_content().is_some_and(|content| matches!(content,
        ruma::events::AnyMessageLikeEventContent::RoomMessage(message) if matches!(message.msgtype.msgtype(), MSGTYPE | crate::article_app::MSGTYPE)))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WebMiniApp {
    pub version: u8,
    pub title: String,
    pub url: String,
}

impl WebMiniApp {
    pub fn new(title: &str, address: &str) -> Result<Self, String> {
        let address = address.trim();
        if address.len() > 4096 || address.chars().any(char::is_control) {
            return Err(
                crate::i18n::tr("Use a web address shorter than 4096 bytes, without control characters.").into(),
            );
        }
        let url = url::Url::parse(address)
            .map_err(|_| "Enter a complete http:// or https:// address.")?;
        if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
            return Err(crate::i18n::tr("Mini apps need an HTTP or HTTPS web address.").into());
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(crate::i18n::tr("Remove the username or password from the web address.").into());
        }
        let title = title.trim();
        if title.chars().count() > 120 || title.chars().any(char::is_control) {
            return Err(crate::i18n::tr("Use a title of at most 120 characters on one line.").into());
        }
        Ok(Self {
            version: 1,
            title: if title.is_empty() {
                url.host_str().unwrap().to_owned()
            } else {
                title.to_owned()
            },
            url: url.to_string(),
        })
    }

    pub fn from_message(message: &MessageType) -> Result<Self, String> {
        if message.msgtype() != MSGTYPE {
            return Err(crate::i18n::tr("Not a web mini app").into());
        }
        let data = message.data();
        let raw: Self =
            serde_json::from_value(data.get("mini_app").cloned().ok_or(crate::i18n::tr("Missing mini app"))?)
                .map_err(|_| crate::i18n::tr("Invalid mini app fields"))?;
        if raw.version != 1 {
            return Err(crate::i18n::tr("Unsupported mini app version").into());
        }
        Self::new(&raw.title, &raw.url)
    }

    pub fn message(&self) -> RoomMessageEventContent {
        let mut data = serde_json::Map::new();
        data.insert("mini_app".into(), serde_json::to_value(self).unwrap());
        RoomMessageEventContent::new(
            MessageType::new(
                MSGTYPE,
                crate::i18n::format("[Mini app] {0}\n{1}", &[("0", (self.title).to_string()), ("1", (self.url).to_string())]),
                data,
            )
            .unwrap(),
        )
    }

    fn origin(&self) -> String {
        url::Url::parse(&self.url)
            .map(|url| url.origin().ascii_serialization())
            .unwrap_or_default()
    }
}

/// Shared native packages and web cards keep distinct launch paths.
#[derive(Clone, Debug)]
pub enum SharedMiniApp {
    Web(WebMiniApp),
    Article(crate::article_app::ArticlePackage),
    PublishedArticle {
        title: String,
        summary: String,
        cover: Option<(Cover, ruma::events::room::MediaSource)>,
        room: ruma::OwnedRoomId,
        event: ruma::OwnedEventId,
    },
}
impl SharedMiniApp {
    pub(crate) fn published_article(article: ArticleContent, room: ruma::OwnedRoomId, event: ruma::OwnedEventId) -> Self {
        // show_in_article controls the reader, not the cover on the chat card.
        let cover = article.document.cover.as_ref().and_then(|cover| {
            article.assets.get(&cover.asset).map(|asset| (cover.clone(), asset.source.clone()))
        });
        Self::PublishedArticle {
            title: article.document.title,
            summary: article.document.summary,
            cover,
            room,
            event,
        }
    }
    pub fn from_message(message: &MessageType) -> Result<Self, String> {
        if message.msgtype() == crate::article_app::MSGTYPE {
            crate::article_app::ArticlePackage::from_message(message).map(Self::Article)
        } else { WebMiniApp::from_message(message).map(Self::Web) }
    }
    pub fn title(&self) -> &str { match self {Self::PublishedArticle{title,..}=>title, Self::Web(app)=>&app.title, Self::Article(_)=>crate::i18n::tr("Article editor")} }
    fn origin(&self) -> String {match self {Self::PublishedArticle{..}=>crate::i18n::tr("Read full article").into(),Self::Web(app)=>app.origin(),Self::Article(_)=>crate::i18n::tr("Markdown · Native preview").into()}}
}

#[derive(Clone, Debug)]
pub enum MiniAppAction {
    Compose(TimelineKind),
    Open {
        app: WebMiniApp,
        timeline: TimelineKind,
    },
    Close,
}

#[derive(Debug)]
struct MiniAppSent {
    owner: OwnedUserId,
    transaction: OwnedTransactionId,
    result: Result<(), String>,
}

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    mod.widgets.MiniAppCard = #(MiniAppCard::register_widget(vm)) {
        ..mod.widgets.View
        visible: false width: Fill{max: 440} height: Fit
        open_mini_app := NavigationBarButton {
            width: Fill height: Fit flow: Down spacing: 10 padding: 4
            draw_bg +: {color_hover: mod.widgets.RINX_HOVER color_active: mod.widgets.RINX_HOVER border_radius: 4}
            card_title := Label {
                width: Fill flow: Flow.Right{wrap: true} max_lines: 3
                draw_text +: {color: mod.widgets.RINX_INK text_style: RBX_TEXT_BODY_STRONG {}}
            }
            card_cover := Image {
                visible: false width: Fill height: Fit fit: ImageFit.Horizontal
            }
            card_summary := Label {
                visible: false width: Fill height: Fit padding: 0
                flow: Flow.Right{wrap: true} max_lines: 3 text_overflow: Ellipsis
                draw_text +: {color: mod.widgets.RINX_MUTED text_style: RBX_TEXT_BODY {}}
            }
            card_origin := Label {
                width: Fill max_lines: 1 text_overflow: Ellipsis
                draw_text +: {color: mod.widgets.RINX_MUTED text_style: RBX_TEXT_META {}}
            }
            View {width: Fill height: 1 show_bg: true draw_bg.color: mod.widgets.RINX_BORDER}
            card_kind := View {
                width: Fill height: Fit flow: Right spacing: 6 align: Align{y: 0.5}
                mini_app_icon := View {
                    width: 14 height: 14
                    Icon {
                        icon_walk: Walk{width: 14 height: 14}
                        draw_icon +: {svg: ICON_SQUARES color: mod.widgets.RINX_ACCENT}
                    }
                }
                blog_icon := View {
                    visible: false width: 14 height: 14
                    Icon {
                        icon_walk: Walk{width: 14 height: 14}
                        draw_icon +: {svg: ICON_FILE color: mod.widgets.RINX_ACCENT}
                    }
                }
                kind_label := Label {
                    padding: 0
                    draw_text +: {color: mod.widgets.RINX_ACCENT text_style: RBX_TEXT_META {}}
                }
            }
        }
    }

    mod.widgets.MiniAppPanel = #(MiniAppPanel::register_widget(vm)) {
        ..mod.widgets.SolidView
        width: Fill height: Fill flow: Overlay padding: 0
        draw_bg.color: mod.widgets.RINX_PAGE
        mini_chrome := View {
            width: Fill height: Fill flow: Down
            padding: Inset{top: mod.widgets.SAFE_INSET_PAD_TOP + #(CAPTION_PADDING) bottom: mod.widgets.SAFE_INSET_PAD_BOTTOM}
            header := View {
                width: Fill height: 48 flow: Right spacing: 8 padding: Inset{left: 16 right: 16 top: 6 bottom: 6} align: Align{y: 0.5}
                View {
                    width: 87 height: 32 flow: Right align: Align{x: 0.0 y: 0.5}
                    mini_web_back := RinxButton {
                        visible: false
                        width: 34 height: 32 margin: 0 padding: 0 spacing: 0 text: ""
                        align: Align{x: 0.5 y: 0.5}
                        icon_walk: Walk{width: 18 height: 18 margin: 0}
                        draw_bg +: {
                            color: #0000 color_focus: #0000
                            color_hover: mod.widgets.RINX_HOVER color_down: mod.widgets.RINX_PRESSED
                            border_size: 0 border_radius: 16.0
                        }
                        draw_icon +: {svg: ICON_CHEVRON_LEFT color: mod.widgets.RINX_INK}
                    }
                }
                heading := Label {
                    text: #(crate::i18n::tr("Share mini app")) i18n_text: "Share mini app"
                    width: Fill height: Fit padding: 0 align: Align{x: 0.5 y: 0.5} max_lines: 1 text_overflow: Ellipsis
                    draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_bold{font_size: (16 * mod.widgets.RINX_TEXT_SCALE)}}
                }
                capsule := RoundedView {
                    width: 87 height: 32 flow: Right spacing: 0 padding: 0 align: Align{y: 0.5}
                    show_bg: true
                    draw_bg +: {
                        color: mod.widgets.RINX_SURFACE
                        border_color: mod.widgets.RINX_BORDER
                        border_size: 0.8
                        border_radius: 16.0
                    }
                    mini_more := mod.widgets.MiniAppCapsuleButton {
                        icon_walk: Walk{width: 19 height: 19 margin: 0}
                        draw_icon +: {svg: mod.widgets.ICON_MINIAPP_MORE}
                    }
                    SolidView {
                        width: 1 height: 16
                        draw_bg.color: mod.widgets.RINX_BORDER
                    }
                    mini_close := mod.widgets.MiniAppCapsuleButton {
                        icon_walk: Walk{width: 17 height: 17 margin: 0}
                        draw_icon +: {svg: mod.widgets.ICON_MINIAPP_CLOSE}
                    }
                }
            }
            mini_main := View {
                width: Fill height: Fill flow: Down
        form := ScrollYView {
            width: Fill height: Fill flow: Down spacing: 12 padding: 20
            Label {text: #(crate::i18n::tr("Web address")) i18n_text: "Web address" draw_text +: {color: mod.widgets.RINX_INK}}
            mini_url := TextInput {width: Fill height: 46 empty_text: #(crate::i18n::tr("https://example.com")) i18n_empty_text: "https://example.com"}
            Label {text: #(crate::i18n::tr("Card title")) i18n_text: "Card title" draw_text +: {color: mod.widgets.RINX_INK}}
            mini_title := TextInput {width: Fill height: 46 empty_text: #(crate::i18n::tr("Name your mini app")) i18n_empty_text: "Name your mini app"}
            mini_recipient := Label {width: Fill flow: Flow.Right{wrap: true} draw_text.color: mod.widgets.RINX_ACCENT}
            mini_choose_chat := RobrixNeutralIconButton {text: #(crate::i18n::tr("Choose chat")) i18n_text: "Choose chat" height: 44}
            View {
                width: Fill height: Fit flow: Right spacing: 12
                mini_preview := RobrixNeutralIconButton {text: #(crate::i18n::tr("Preview")) i18n_text: "Preview" height: 44}
                mini_send := RobrixNeutralIconButton {text: #(crate::i18n::tr("Send")) i18n_text: "Send" height: 44 draw_text.color: mod.widgets.RINX_ACCENT}
            }
        }
        chat_picker := View {
            visible: false width: Fill height: Fill flow: Down spacing: 12 padding: 20
            mini_chat_search := TextInput {width: Fill height: 44 empty_text: #(crate::i18n::tr("Find a chat")) i18n_empty_text: "Find a chat"}
            chat_list := PortalList {
                width: Fill height: Fill
                Chat := NavigationBarButton {
                    width: Fill height: 54 padding: 10 align: Align{y: 0.5}
                    draw_bg +: {color_hover: mod.widgets.RINX_BORDER color_active: mod.widgets.RINX_BORDER}
                    name := Label {width: Fill max_lines: 1 text_overflow: Ellipsis draw_text.color: mod.widgets.RINX_INK}
                }
            }
            mini_picker_cancel := RobrixNeutralIconButton {text: #(crate::i18n::tr("Cancel")) i18n_text: "Cancel" height: 44}
        }
        viewer := View {
            visible: false width: Fill height: Fill flow: Down
            mini_origin := Label {
                width: Fill height: Fit padding: Inset{left: 16 right: 16 top: 4 bottom: 8} max_lines: 1 text_overflow: Ellipsis
                draw_text +: {color: mod.widgets.RINX_ACCENT text_style: theme.font_regular{font_size: (10 * mod.widgets.RINX_TEXT_SCALE)}}
            }
            web_surface := SolidView {width: Fill height: Fill draw_bg.color: mod.widgets.RINX_SURFACE}
        }
        mini_status := Label {
            width: Fill height: Fit padding: 16 flow: Flow.Right{wrap: true}
            draw_text +: {color: mod.widgets.RINX_MUTED text_style: theme.font_regular{font_size: (11 * mod.widgets.RINX_TEXT_SCALE)}}
        }
            }
        }
        mini_more_sheet := View {
            visible: false width: Fill height: Fill flow: Down spacing: 0 padding: 0 align: Align{x: 0.5}
            show_bg: true
            draw_bg +: {color: #00000066}
            mini_more_backdrop := RinxButton {
                width: Fill height: Fill margin: 0 padding: 0 text: ""
                draw_bg +: {
                    color: #0000 color_focus: #0000
                    color_hover: #0000 color_down: #0000
                    border_size: 0 border_radius: 0
                }
            }
            View {
                width: Fill{max: 520} height: Fit flow: Down spacing: 0 padding: 0
                show_bg: true
                draw_bg +: {
                    sheet_color: instance(mod.widgets.RINX_PAGE)
                    pixel: fn() {
                        let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                        let r = 20.0
                        sdf.box(0.0, 0.0, self.rect_size.x, self.rect_size.y + r, r)
                        sdf.fill(self.sheet_color)
                        return sdf.result
                    }
                }
                mini_more_grid := View {
                    width: Fill height: Fit flow: Right spacing: 8
                    padding: Inset{left: 16 right: 16 top: 20 bottom: 20}
                    mini_reload_tile := View {
                        width: Fill height: Fit flow: Down spacing: 8 align: Align{x: 0.5}
                        mini_reload := mod.widgets.MiniAppSheetTileButton {
                            draw_icon +: {svg: crate_resource("self://resources/icons/refresh.svg")}
                        }
                        Label {
                            width: Fill height: Fit padding: 0 align: Align{x: 0.5} text: #(crate::i18n::tr("Reload")) i18n_text: "Reload"
                            draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_regular{font_size: (11.5 * mod.widgets.RINX_TEXT_SCALE)}}
                        }
                    }
                    mini_share_tile := View {
                        width: Fill height: Fit flow: Down spacing: 8 align: Align{x: 0.5}
                        mini_share := mod.widgets.MiniAppSheetTileButton {
                            draw_icon +: {svg: ICON_SHARE}
                        }
                        Label {
                            width: Fill height: Fit padding: 0 align: Align{x: 0.5} text: #(crate::i18n::tr("Share")) i18n_text: "Share"
                            draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_regular{font_size: (11.5 * mod.widgets.RINX_TEXT_SCALE)}}
                        }
                    }
                    mini_external_tile := View {
                        width: Fill height: Fit flow: Down spacing: 8 align: Align{x: 0.5}
                        mini_external := mod.widgets.MiniAppSheetTileButton {
                            draw_icon +: {svg: ICON_EXTERNAL_LINK}
                        }
                        Label {
                            width: Fill height: Fit padding: 0 align: Align{x: 0.5} text: #(crate::i18n::tr("Open in browser")) i18n_text: "Open in browser"
                            draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_regular{font_size: (11.5 * mod.widgets.RINX_TEXT_SCALE)}}
                        }
                    }
                }
                SolidView {
                    width: Fill height: Fit flow: Down
                    padding: Inset{bottom: mod.widgets.SAFE_INSET_PAD_BOTTOM}
                    draw_bg.color: mod.widgets.RINX_SURFACE
                    mini_more_cancel := RinxButton {
                        width: Fill height: 52 margin: 0 align: Align{x: 0.5 y: 0.5}
                        draw_bg +: {
                            color: mod.widgets.RINX_SURFACE color_focus: mod.widgets.RINX_SURFACE
                            color_hover: mod.widgets.RINX_HOVER color_down: mod.widgets.RINX_PRESSED
                            border_size: 0 border_radius: 0
                        }
                        draw_text +: {text_style: theme.font_regular{font_size: (15 * mod.widgets.RINX_TEXT_SCALE)}}
                        text: #(crate::i18n::tr("Cancel")) i18n_text: "Cancel"
                    }
                }
            }
        }
    }
}

#[derive(Script, Widget)]
pub struct MiniAppCard {
    #[source]
    source: ScriptObjectRef,
    #[deref]
    view: View,
    #[rust]
    app: Option<std::sync::Arc<SharedMiniApp>>,
    #[rust]
    timeline: Option<TimelineKind>,
    #[rust]
    cover_key: Option<String>,
}

impl MiniAppCard {
    fn sync_metadata(&mut self, cx: &mut Cx) {
        self.visible = self.app.is_some();
        let (article, kind) = match self.app.as_deref() {
            Some(SharedMiniApp::PublishedArticle { .. }) => (true, "Blog"),
            Some(SharedMiniApp::Article(_)) => (true, "Article editor"),
            _ => (false, "Mini app"),
        };
        self.widget(cx, ids!(mini_app_icon)).set_visible(cx, !article);
        self.widget(cx, ids!(blog_icon)).set_visible(cx, article);
        self.label(cx, ids!(kind_label)).set_text(cx, crate::i18n::tr(kind));
        let summary = match self.app.as_deref() {
            Some(SharedMiniApp::PublishedArticle { summary, .. }) => summary.trim(),
            _ => "",
        };
        self.label(cx, ids!(card_summary)).set_text(cx, summary);
        self.label(cx, ids!(card_summary)).set_visible(cx, !summary.is_empty());
        let cover_image = self.image(cx, ids!(card_cover));
        if self.cover_key.is_some() && !cover_image.has_texture() {
            self.cover_key = None;
        }
        cover_image.set_visible(cx, self.cover_key.is_some());
        if let Some(app) = &self.app {
            self.label(cx, ids!(card_title)).set_text(cx, app.title());
            self.label(cx, ids!(card_origin)).set_text(cx, &app.origin());
        }
    }
}

impl ScriptHook for MiniAppCard {
    fn on_after_apply(&mut self, vm: &mut ScriptVm, apply: &Apply, _scope: &mut Scope, _value: ScriptValue) {
        if apply.is_script_reapply() {
            vm.with_cx_mut(|cx| self.sync_metadata(cx));
        }
    }

    fn on_after_reload(&mut self, vm: &mut ScriptVm) {
        self.app = None;
        self.timeline = None;
        self.cover_key = None;
        vm.with_cx_mut(|cx| {
            let cover = self.image(cx, ids!(card_cover));
            if cover.has_texture() {
                cover.set_texture(cx, None);
            }
        });
    }
}

impl Widget for MiniAppCard {
    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        self.view.draw_walk(cx, scope, walk)
    }
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        if !self.visible {
            return;
        }
        self.view.handle_event(cx, event, scope);
        if let Event::Actions(actions) = event {
            if self
                .navigation_bar_button(cx, ids!(open_mini_app))
                .clicked(actions)
            {
                if let (Some(app), Some(timeline)) = (self.app.as_deref(), &self.timeline) {
                    match app {
                        SharedMiniApp::Web(app) => cx.action(MiniAppAction::Open { app: app.clone(), timeline: timeline.clone() }),
                        SharedMiniApp::Article(_) => cx.action(crate::article_app::ArticleAction::Open),
                        SharedMiniApp::PublishedArticle{room,event,..} => cx.action(crate::article_app::ArticleAction::Read { room: room.clone(), event: event.clone() }),
                    }
                }
            }
        }
    }
}

impl MiniAppCardRef {
    pub fn set_app(
        &self,
        cx: &mut Cx,
        app: Option<std::sync::Arc<SharedMiniApp>>,
        timeline: &TimelineKind,
        fetch_cover: impl FnOnce(&ruma::events::room::MediaSource) -> MediaCacheEntry,
    ) -> bool {
        let Some(mut inner) = self.borrow_mut() else {
            return true;
        };
        let image = inner.image(cx, ids!(card_cover));
        let cover = match app.as_deref() {
            Some(SharedMiniApp::PublishedArticle { cover, .. }) => cover.as_ref(),
            _ => None,
        };
        let key = cover.map(|(cover, source)| format!(
            "{}:{}:{}",
            crate::shared::attachment_download::media_source_mxc(source),
            cover.focal_x,
            cover.focal_y,
        ));
        if inner.cover_key != key {
            image.set_visible(cx, false);
            image.set_texture(cx, None);
            inner.cover_key = None;
        }
        if let Some((cover, source)) = cover {
            if inner.cover_key == key && image.has_texture() {
                image.set_visible(cx, true);
            } else {
                inner.cover_key = None;
                image.set_visible(cx, false);
                match fetch_cover(source) {
                    MediaCacheEntry::Loaded(bytes) => {
                        let loaded = article_core::assets::crop_cover_rgba(&bytes, cover, false)
                            .is_ok_and(|(width, height, rgba)| {
                                let bgra: Vec<u32> = rgba
                                    .chunks_exact(4)
                                    .map(|px| {
                                        ((px[3] as u32) << 24)
                                            | ((px[0] as u32) << 16)
                                            | ((px[1] as u32) << 8)
                                            | (px[2] as u32)
                                    })
                                    .collect();
                                let texture = Texture::new_with_format(
                                    cx,
                                    TextureFormat::VecBGRAu8_32 {
                                        width: width as usize,
                                        height: height as usize,
                                        data: Some(bgra),
                                        updated: TextureUpdated::Full,
                                    },
                                );
                                image.set_texture(cx, Some(texture));
                                true
                            });
                        image.set_visible(cx, loaded);
                        if loaded { inner.cover_key = key; }
                    }
                    // The timeline watches this cover and invalidates the row when it settles.
                    MediaCacheEntry::Requested => {},
                    MediaCacheEntry::NotCached | MediaCacheEntry::Failed(_) => {}
                }
            }
        }
        inner.app = app;
        inner.timeline = Some(timeline.clone());
        inner.sync_metadata(cx);
        true
    }
}

#[derive(Script, Widget)]
pub struct MiniAppPanel {
    #[source]
    source: ScriptObjectRef,
    #[deref]
    view: View,
    #[rust]
    form_focus: crate::home::mobile::FormFocus,
    #[rust]
    owner: Option<OwnedUserId>,
    #[rust]
    timeline: Option<TimelineKind>,
    #[rust]
    current: Option<WebMiniApp>,
    #[rust]
    rooms: Vec<RoomNameId>,
    #[rust]
    browser_open: bool,
    #[rust]
    browser_error: bool,
    #[rust]
    more_open: bool,
    #[rust]
    pending: bool,
    #[rust]
    transaction: Option<OwnedTransactionId>,
    #[rust]
    last_send: Option<(WebMiniApp, TimelineKind)>,
}

impl ScriptHook for MiniAppPanel {
    fn on_after_apply(
        &mut self,
        vm: &mut ScriptVm,
        apply: &Apply,
        _scope: &mut Scope,
        _value: ScriptValue,
    ) {
        if apply.is_script_reapply() && self.more_open {
            // Reapply resets `mini_more_sheet` to hidden; clear `more_open` so
            // event routing cannot stay trapped in an invisible overlay.
            vm.with_cx_mut(|cx| self.set_more_open(cx, false));
        }
    }
}

impl MiniAppPanel {
    fn status(&self, cx: &mut Cx, text: &str) {
        self.label(cx, ids!(mini_status)).set_text(cx, text);
    }

    fn close_browser(&mut self, cx: &mut Cx) {
        if self.browser_open {
            cx.system_browser(BROWSER).close();
            self.browser_open = false;
        }
    }

    fn set_more_open(&mut self, cx: &mut Cx, open: bool) {
        self.more_open = open;
        self.view(cx, ids!(mini_more_sheet)).set_visible(cx, open);
        if open {
            let viewing = self.current.is_some() && self.view(cx, ids!(viewer)).visible();
            self.view(cx, ids!(mini_more_grid)).set_visible(cx, viewing);
            cx.hide_text_ime();
        }
        self.redraw(cx);
    }

    fn form(&mut self, cx: &mut Cx) {
        self.set_more_open(cx, false);
        self.close_browser(cx);
        self.view(cx, ids!(form)).set_visible(cx, true);
        self.view(cx, ids!(viewer)).set_visible(cx, false);
        self.view(cx, ids!(chat_picker)).set_visible(cx, false);
        self.button(cx, ids!(mini_web_back)).set_visible(cx, false);
        self.button(cx, ids!(mini_share)).set_visible(cx, false);
        self.label(cx, ids!(heading)).set_text(cx, crate::i18n::tr("Share mini app"));
        let name = self.timeline.as_ref().and_then(|timeline| {
            cx.get_global::<RoomsListRef>()
                .get_room_name(timeline.room_id())
        });
        self.label(cx, ids!(mini_recipient)).set_text(
            cx,
            &name
                .map(|name| crate::i18n::format("To: {0}", &[("0", (name.display()).to_string())]))
                .unwrap_or_else(|| crate::i18n::tr("Choose a chat to send to").into()),
        );
        self.status(cx, crate::i18n::tr("Send a web page as a mini-app card."));
        self.redraw(cx);
    }

    fn read_form(&self, cx: &mut Cx) -> Result<WebMiniApp, String> {
        WebMiniApp::new(
            &self.text_input(cx, ids!(mini_title)).text(),
            &self.text_input(cx, ids!(mini_url)).text(),
        )
    }

    fn show_web(&mut self, cx: &mut Cx, app: WebMiniApp) {
        self.set_more_open(cx, false);
        self.close_browser(cx);
        self.label(cx, ids!(heading)).set_text(cx, &app.title);
        // This is the shared entry URL, not a claim about subsequent page navigations.
        self.label(cx, ids!(mini_origin))
            .set_text(cx, &crate::i18n::format("Shared link: {0}", &[("0", (app.origin()).to_string())]));
        self.view(cx, ids!(form)).set_visible(cx, false);
        self.view(cx, ids!(chat_picker)).set_visible(cx, false);
        self.view(cx, ids!(viewer)).set_visible(cx, true);
        self.button(cx, ids!(mini_web_back)).set_visible(cx, true);
        self.button(cx, ids!(mini_share)).set_visible(cx, true);
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "windows"))]
        {
            #[cfg(not(target_os = "windows"))]
            cx.system_browser(BROWSER).spawn(&app.url);
            #[cfg(target_os = "windows")]
            if let Ok(url) = url::Url::parse(&app.url) {
                crate::shared::web_browser::WebBrowser::spawn_webview(cx, BROWSER, &url, self.owner.as_ref());
            }
            self.browser_open = true;
            self.browser_error = false;
            self.status(cx, "");
        }
        #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "windows")))]
        self.status(
            cx,
            crate::i18n::tr("Use Open in browser to view this mini app on this platform."),
        );
        self.current = Some(app);
        cx.hide_text_ime();
        self.redraw(cx);
    }

    fn choose_chat(&mut self, cx: &mut Cx) {
        self.set_more_open(cx, false);
        self.close_browser(cx);
        self.rooms = cx.get_global::<RoomsListRef>().mini_app_share_rooms();
        self.view(cx, ids!(form)).set_visible(cx, false);
        self.view(cx, ids!(viewer)).set_visible(cx, false);
        self.view(cx, ids!(chat_picker)).set_visible(cx, true);
        self.button(cx, ids!(mini_web_back)).set_visible(cx, false);
        self.text_input(cx, ids!(mini_chat_search)).set_text(cx, "");
        self.status(
            cx,
            if self.rooms.is_empty() {
                crate::i18n::tr("No joined chats are available.")
            } else {
                crate::i18n::tr("Choose a chat, then tap Send.")
            },
        );
        self.redraw(cx);
    }

    fn send(&mut self, cx: &mut Cx) {
        if self.pending {
            return;
        }
        let app = match self.read_form(cx) {
            Ok(app) => app,
            Err(error) => {
                self.status(cx, &error);
                return;
            }
        };
        let Some(timeline) = self.timeline.clone() else {
            self.status(cx, crate::i18n::tr("Choose a chat first."));
            return;
        };
        let Some(client) = get_client() else {
            self.status(cx, crate::i18n::tr("Sign in before sharing."));
            return;
        };
        let Some(owner) = self
            .owner
            .clone()
            .filter(|owner| client.user_id() == Some(owner))
        else {
            return;
        };
        let Some(room) = client
            .get_room(timeline.room_id())
            .filter(|room| room.state() == matrix_sdk::RoomState::Joined && !crate::moments::is_moments(room))
        else {
            self.status(cx, crate::i18n::tr("This chat is no longer joined."));
            return;
        };
        let send = (app.clone(), timeline.clone());
        if self.last_send.as_ref() != Some(&send) {
            self.transaction = Some(TransactionId::new());
            self.last_send = Some(send);
        }
        let transaction = self.transaction.clone().unwrap();
        self.pending = true;
        self.button(cx, ids!(mini_send)).set_enabled(cx, false);
        self.status(cx, crate::i18n::tr("Sending…"));
        spawn_async_task(async move {
            let result = async {
                let mut message = app.message();
                if let Some(root) = timeline.thread_root_event_id() {
                    message.relates_to = Some(ruma::events::room::message::Relation::Thread(
                        ruma::events::relation::Thread::plain(root.clone(), root.clone()),
                    ));
                }
                crate::room_encryption::confirmed_state(&room)
                    .await
                    .map_err(|error| error.to_string())?;
                room.send(message)
                    .with_transaction_id(transaction.clone())
                    .await
                    .map_err(|error| error.to_string())?;
                Ok(())
            }
            .await;
            Cx::post_action(MiniAppSent {
                owner,
                transaction,
                result,
            });
        });
    }
}

impl Widget for MiniAppPanel {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        if self.owner.as_ref() != current_user_id().as_ref() || matches!(event, Event::Shutdown) {
            self.close_browser(cx);
            cx.action(MiniAppAction::Close);
            return;
        }
        if self.more_open {
            self.view(cx, ids!(mini_more_sheet)).handle_event(cx, event, scope);
        } else {
            self.view.handle_event(cx, event, scope);
        }
        if let Event::Actions(actions) = event {
            for action in actions {
                if let Some(navigation) = action.downcast_ref::<NativeSystemBrowserNavigation>() {
                    if navigation.browser_id == BROWSER.0 && self.browser_open {
                        if navigation.error.is_some() {
                            self.browser_error = true;
                            self.status(cx, crate::i18n::tr("Unable to load this page in the app. Use Open in browser."));
                        } else if navigation.loading {
                            self.browser_error = false;
                            self.status(cx, "");
                        }
                        self.redraw(cx);
                    }
                }
                if let Some(sent) = action.downcast_ref::<MiniAppSent>() {
                    if self.owner.as_ref() == Some(&sent.owner)
                        && self.transaction.as_ref() == Some(&sent.transaction)
                    {
                        self.pending = false;
                        self.button(cx, ids!(mini_send)).set_enabled(cx, true);
                        match &sent.result {
                            Ok(()) => {
                                enqueue_popup_notification(
                                    crate::i18n::tr("Mini app sent"),
                                    PopupKind::Success,
                                    Some(3.0),
                                );
                                cx.action(MiniAppAction::Close);
                            }
                            Err(error) => self
                                .status(cx, &crate::i18n::format("Could not send. Tap Send to retry. {error}", &[("error", (error).to_string())])),
                        }
                    }
                }
            }
            if self.button(cx, ids!(mini_more)).clicked(actions) {
                let open = !self.more_open;
                self.set_more_open(cx, open);
                return;
            }
            if self.button(cx, ids!(mini_close)).clicked(actions) {
                self.set_more_open(cx, false);
                cx.action(MiniAppAction::Close);
                return;
            }
            if self.more_open
                && (self.button(cx, ids!(mini_more_backdrop)).clicked(actions)
                    || self.button(cx, ids!(mini_more_cancel)).clicked(actions))
            {
                self.set_more_open(cx, false);
                return;
            }
            if self.button(cx, ids!(mini_share)).clicked(actions) {
                self.set_more_open(cx, false);
                self.form(cx);
            }
            if self.button(cx, ids!(mini_preview)).clicked(actions) {
                match self.read_form(cx) {
                    Ok(app) => self.show_web(cx, app),
                    Err(error) => self.status(cx, &error),
                }
            }
            if self.button(cx, ids!(mini_send)).clicked(actions) {
                self.send(cx);
            }
            if self.button(cx, ids!(mini_choose_chat)).clicked(actions) && !self.pending {
                self.choose_chat(cx);
            }
            if self.button(cx, ids!(mini_picker_cancel)).clicked(actions) {
                self.form(cx);
            }
            if self
                .text_input(cx, ids!(mini_chat_search))
                .changed(actions)
                .is_some()
            {
                let query = self
                    .text_input(cx, ids!(mini_chat_search))
                    .text()
                    .to_lowercase();
                self.rooms = cx
                    .get_global::<RoomsListRef>()
                    .mini_app_share_rooms()
                    .into_iter()
                    .filter(|room| room.display().to_lowercase().contains(&query))
                    .collect();
                self.portal_list(cx, ids!(chat_list))
                    .set_first_id_and_scroll(0, 0.0);
                self.redraw(cx);
            }
            for (index, item) in self
                .portal_list(cx, ids!(chat_list))
                .items_with_actions(actions)
            {
                if item.as_navigation_bar_button().clicked(actions) {
                    if let Some(room) = self.rooms.get(index) {
                        self.timeline = Some(TimelineKind::MainRoom {
                            room_id: room.room_id().clone(),
                        });
                        self.form(cx);
                    }
                    break;
                }
            }
            if self.button(cx, ids!(mini_web_back)).clicked(actions) {
                cx.system_browser(BROWSER).history_go(-1);
            }
            if self.button(cx, ids!(mini_reload)).clicked(actions) {
                self.set_more_open(cx, false);
                if let Some(app) = self.current.clone() {
                    self.show_web(cx, app);
                }
            }
            if self.button(cx, ids!(mini_external)).clicked(actions) {
                self.set_more_open(cx, false);
                if let Some(app) = &self.current {
                    if let Err(error) = robius_open::Uri::new(&app.url).open() {
                        self.status(cx, &crate::i18n::format("Could not open browser: {error}", &[("error", format!("{:?}", error))]));
                    }
                }
            }
        }
        if event.back_pressed()
            || matches!(
                event,
                Event::KeyUp(KeyEvent {
                    key_code: KeyCode::Escape,
                    ..
                })
            )
        {
            if self.more_open {
                self.set_more_open(cx, false);
            } else {
                cx.action(MiniAppAction::Close);
            }
        }
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        let walk = crate::home::mobile::modal_walk(cx, walk, cx.display_context.safe_area_insets.bottom);
        while let Some(item) = self.view.draw_walk(cx, scope, walk).step() {
            if let Some(mut list) = item.borrow_mut::<PortalList>() {
                list.set_item_range(cx, 0, self.rooms.len());
                while let Some(index) = list.next_visible_item(cx) {
                    let Some(room) = self.rooms.get(index) else {
                        continue;
                    };
                    let row = list.item(cx, index, id!(Chat));
                    row.label(cx, ids!(name)).set_text(cx, &room.display());
                    row.draw_all(cx, scope);
                }
            }
        }
        let form = self.view(cx, ids!(form));
        self.form_focus.reveal(cx, form, &[id!(mini_url), id!(mini_title)]);
        if self.browser_open {
            let area = self.view(cx, ids!(web_surface)).area();
            cx.system_browser(BROWSER).update(area, !self.browser_error && !self.more_open);
        }
        DrawStep::done()
    }
}

impl MiniAppPanelRef {
    pub fn action(&self, cx: &mut Cx, modal: ModalRef, action: &MiniAppAction) {
        let Some(mut inner) = self.borrow_mut() else {
            return;
        };
        if matches!(action, MiniAppAction::Close) {
            inner.set_more_open(cx, false);
            inner.close_browser(cx);
            inner.owner = None;
            inner.transaction = None;
            modal.close(cx);
            return;
        }
        inner.owner = current_user_id();
        inner.pending = false;
        inner.transaction = None;
        inner.last_send = None;
        inner.button(cx, ids!(mini_send)).set_enabled(cx, true);
        match action {
            MiniAppAction::Compose(timeline) => {
                inner.timeline = Some(timeline.clone());
                inner.current = None;
                inner.text_input(cx, ids!(mini_url)).set_text(cx, "");
                inner.text_input(cx, ids!(mini_title)).set_text(cx, "");
                MiniAppPanel::form(&mut inner, cx);
            }
            MiniAppAction::Open { app, timeline } => {
                inner.timeline = Some(timeline.clone());
                inner.text_input(cx, ids!(mini_url)).set_text(cx, &app.url);
                inner
                    .text_input(cx, ids!(mini_title))
                    .set_text(cx, &app.title);
                inner.show_web(cx, app.clone());
            }
            MiniAppAction::Close => unreachable!(),
        }
        modal.open(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn room_tool_article_round_trips_through_the_editor() {
        let markdown="# Heading\n\nParagraph\n\n### More\n> Quote\n- First\n1. Second\n---\n```rust\nlet n = 1;\n```";
        let wire=hagency::room_article::article_content("tx","原生长文",Some("摘要"),markdown,Some("$root"),true).unwrap();
        let parsed=ArticleContent::parse(&wire).unwrap();
        assert_eq!((parsed.schema,parsed.version),(2,1));
        assert_eq!(parsed.document.title,"原生长文");
        assert_eq!(parsed.document.summary,"摘要");
        assert_eq!(parsed.document.blocks.len(),8);
        assert!(parsed.assets.is_empty());
        assert_eq!(wire["m.relates_to"]["event_id"],"$root");
        assert!(wire["body"].as_str().unwrap().contains("let n = 1;"));
    }

    #[test]
    fn published_article_card_preserves_summary_cover_and_encrypted_source_after_edits() {
        use crate::article_app::backend::{ARTICLE_KEY, wire_content};
        use article_core::document::Document;
        use serde_json::json;

        let mut document = Document::from_markdown("Blog 中文", "A paragraph.").unwrap();
        document.summary = "A brief introduction 简介".into();
        document.cover = Some(Cover {
            asset: "a".repeat(64), focal_x: 250, focal_y: 750, show_in_article: false,
        });
        let room = ruma::room_id!("!blog:example.org");
        let event = ruma::event_id!("$blog:example.org");
        for source in [
            json!({"url": "mxc://example.org/cover"}),
            json!({"file": {
                "url": "mxc://example.org/encrypted-cover", "v": "v2",
                "key": {"kty": "oct", "key_ops": ["decrypt", "encrypt"], "alg": "A256CTR", "k": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", "ext": true},
                "iv": "AAAAAAAAAAAAAAAAAAAAAA",
                "hashes": {"sha256": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}
            }}),
        ] {
            let received = json!({ARTICLE_KEY: {
                "schema": 2, "version": 1, "document": document,
                "assets": { "a".repeat(64): {
                    "asset": {"id": "a".repeat(64), "name": "cover.png", "width": 64, "height": 64, "mime": "image/png", "bytes": 128},
                    "source": source
                }}
            }});
            let article = ArticleContent::parse(&received).unwrap();
            for root in [None, Some(event)] {
                let wire = wire_content(&article.document, 2, &article.assets, root, None, source.get("file").is_some()).unwrap();
                let card = SharedMiniApp::published_article(ArticleContent::parse(&wire).unwrap(), room.to_owned(), event.to_owned());
                let SharedMiniApp::PublishedArticle {title, summary, cover, room: target_room, event: target_event} = card else {panic!("expected article")};
                assert_eq!(title, document.title);
                assert_eq!(summary, document.summary);
                let (crop, media) = cover.unwrap();
                assert_eq!(Some(crop), document.cover);
                assert_eq!(serde_json::to_value(media).unwrap(), source);
                assert_eq!(target_room, room);
                assert_eq!(target_event, event);
            }
        }
    }

    #[test]
    fn roundtrip_preserves_title_url_and_readable_fallback() {
        let app = WebMiniApp::new("中文 Mini app", "https://example.com/app?q=a%20b#tab").unwrap();
        let json = serde_json::to_value(app.message()).unwrap();
        assert_eq!(json["msgtype"], MSGTYPE);
        assert!(json["body"].as_str().unwrap().contains(&app.url));
        let message: RoomMessageEventContent = serde_json::from_value(json).unwrap();
        assert_eq!(WebMiniApp::from_message(&message.msgtype).unwrap(), app);
    }
    #[test]
    fn rejects_unsafe_schemes_credentials_and_oversized_input() {
        for address in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "data:text/html,test",
            "https://user:pass@example.com",
            "http://example.com/\nsecret",
            "example.com",
            "matrix:u/test:example.com",
        ] {
            assert!(
                WebMiniApp::new("test", address).is_err(),
                "accepted {address}"
            );
        }
        assert!(WebMiniApp::new(&"a".repeat(121), "https://example.com").is_err());
        assert!(
            WebMiniApp::new("test", &format!("https://example.com/{}", "a".repeat(4096))).is_err()
        );
        assert!(WebMiniApp::new("test\nline", "https://example.com").is_err());
        assert!(WebMiniApp::new("test", "http://127.0.0.1:8000/app").is_ok());
    }
    #[test]
    fn rejects_unknown_versions_and_malicious_received_metadata() {
        let app = WebMiniApp::new("Example", "https://example.com").unwrap();
        for (key, value) in [
            ("version", serde_json::json!(2)),
            ("url", serde_json::json!("javascript:alert(1)")),
        ] {
            let mut json = serde_json::to_value(app.message()).unwrap();
            json["mini_app"][key] = value;
            let message: RoomMessageEventContent = serde_json::from_value(json).unwrap();
            assert!(WebMiniApp::from_message(&message.msgtype).is_err());
        }
    }

    #[test]
    fn custom_cards_are_admitted_to_the_matrix_timeline() {
        let app = WebMiniApp::new("Example", "https://example.com").unwrap();
        let mut json = serde_json::json!({
            "type": "m.room.message", "event_id": "$card:example.org",
            "sender": "@alice:example.org", "origin_server_ts": 1,
            "content": app.message()
        });
        let event = serde_json::from_value(json.clone()).unwrap();
        assert!(is_timeline_event(&event));
        json["content"]["msgtype"] = serde_json::json!("com.example.unrelated");
        assert!(!is_timeline_event(&serde_json::from_value(json).unwrap()));
    }

    #[test]
    fn mini_app_card_reload_clears_state_and_rechecks_missing_cover_texture() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (template_ref, mut card) = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let value = script_eval!(vm, { mod.widgets.MiniAppCard {} });
            let template_obj = value.as_object().expect("MiniAppCard template object");
            let template_ref = vm.new_object_ref(template_obj);
            let widget = WidgetRef::script_from_value(vm, value);
            widget.register_as_ui_root(vm);
            (template_ref, widget)
        });
        let room = ruma::room_id!("!blog:example.org").to_owned();
        let event = ruma::event_id!("$blog:example.org").to_owned();
        let timeline = TimelineKind::MainRoom {
            room_id: room.clone(),
        };
        let cover = Cover {
            asset: "a".repeat(64),
            focal_x: 500,
            focal_y: 500,
            show_in_article: false,
        };
        let source = ruma::events::room::MediaSource::Plain(ruma::owned_mxc_uri!(
            "mxc://example.org/cover"
        ));
        let app = std::sync::Arc::new(SharedMiniApp::PublishedArticle {
            title: "Cover Article".into(),
            summary: "Summary".into(),
            cover: Some((cover, source)),
            room,
            event,
        });

        let texture = Texture::new_with_format(
            &mut cx,
            TextureFormat::VecBGRAu8_32 {
                width: 1,
                height: 1,
                data: Some(vec![0xff112233]),
                updated: TextureUpdated::Full,
            },
        );
        {
            let mut inner = card.borrow_mut::<MiniAppCard>().unwrap();
            inner.app = Some(app.clone());
            inner.timeline = Some(timeline.clone());
            inner.cover_key = Some("mxc://example.org/cover:500:500".into());
            let cover_img = inner.image(&cx, ids!(card_cover));
            cover_img.set_texture(&mut cx, Some(texture));
        }

        // Reload must clear app, timeline, cover_key, and cover texture.
        cx.with_vm(|vm| {
            let val: ScriptValue = template_ref.as_object().into();
            card.script_apply(vm, &Apply::Reload, &mut Scope::empty(), val);
        });
        {
            let inner = card.borrow::<MiniAppCard>().unwrap();
            assert!(inner.app.is_none());
            assert!(inner.timeline.is_none());
            assert!(inner.cover_key.is_none());
            assert!(!inner.image(&cx, ids!(card_cover)).has_texture());
        }

        // Even if `cover_key` somehow matched without a texture, `set_app` must not take the fast path.
        card.borrow_mut::<MiniAppCard>().unwrap().cover_key =
            Some("mxc://example.org/cover:500:500".into());
        let mut fetched = false;
        card.as_mini_app_card()
            .set_app(&mut cx, Some(app), &timeline, |_| {
                fetched = true;
                MediaCacheEntry::Requested
            });
        assert!(fetched, "missing cover texture must bypass cover_key fast path");
        assert!(card.borrow::<MiniAppCard>().unwrap().cover_key.is_none());
    }
}
