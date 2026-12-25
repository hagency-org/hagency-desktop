//! iOS `UIScene` / `UIWindowSceneDelegate` lifecycle bridge for Makepad HAL.
//!
//! Starting with the iOS 27 SDK (Xcode 27+), UIKit terminates applications at
//! launch (`_UIApplicationEvaluateRuntimeIssueForNoSceneLifecycleAdoption`) if
//! they do not adopt the `UIScene` lifecycle. Makepad's built-in
//! `HalAppDelegate` creates its single `UIWindow` and `HalViewController` in
//! `application:didFinishLaunchingWithOptions:` without a scene manifest.
//!
//! This module registers `HagencySceneDelegate` (referenced by
//! `UIApplicationSceneManifest` in `packaging/ios/Info.additions.plist`) before
//! `UIApplicationMain` runs:
//! - Captures Makepad's `UIWindow` when `HalViewController` is assigned.
//! - Attaches that `UIWindow` to the active `UIWindowScene` in
//!   `scene:willConnectToSession:options:` and updates its screen bounds and
//!   safe-area geometry.
//! - Forwards scene foreground/background/active transitions and custom-scheme
//!   OAuth / deep-link `UIOpenURLContext` callbacks (`org.hagency.hagency://`)
//!   to `HalAppDelegate` so Makepad's Metal render loop and `Event::AppOpen`
//!   pipeline operate seamlessly.

use std::{
    ffi::{CStr, c_char, c_void},
    mem::transmute,
    ptr,
    sync::{
        Once,
        atomic::{AtomicPtr, Ordering},
    },
};

type Id = *mut c_void;
type Class = *mut c_void;
type Sel = *mut c_void;
type Method = *mut c_void;
type Protocol = *mut c_void;
type Imp = *const c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

#[link(name = "objc", kind = "dylib")]
#[link(name = "UIKit", kind = "framework")]
#[link(name = "Foundation", kind = "framework")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Class;
    fn objc_getProtocol(name: *const c_char) -> Protocol;
    fn objc_allocateClassPair(superclass: Class, name: *const c_char, extra_bytes: usize) -> Class;
    fn objc_registerClassPair(cls: Class);
    fn class_addMethod(cls: Class, name: Sel, imp: Imp, types: *const c_char) -> bool;
    fn class_addIvar(
        cls: Class,
        name: *const c_char,
        size: usize,
        alignment: u8,
        types: *const c_char,
    ) -> bool;
    fn class_addProtocol(cls: Class, protocol: Protocol) -> bool;
    fn class_getInstanceMethod(cls: Class, name: Sel) -> Method;
    fn method_setImplementation(method: Method, imp: Imp) -> Imp;
    fn object_getClassName(obj: Id) -> *const c_char;
    fn sel_registerName(name: *const c_char) -> Sel;
    fn objc_msgSend();
    #[cfg(target_arch = "x86_64")]
    fn objc_msgSend_stret();
    static _dispatch_main_q: c_void;
    fn dispatch_async_f(queue: *const c_void, context: *mut c_void, work: unsafe extern "C" fn(*mut c_void));
}

static INSTALL_ONCE: Once = Once::new();
static ORIG_SET_ROOT_VC: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static HAL_WINDOW: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static SCENE_WINDOW: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static DESIRED_UI_STYLE: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

#[inline]
fn cls(name: &CStr) -> Class {
    unsafe { objc_getClass(name.as_ptr()) }
}

#[inline]
fn sel(name: &CStr) -> Sel {
    unsafe { sel_registerName(name.as_ptr()) }
}

#[inline]
unsafe fn msg_send_id0(receiver: Id, selector: Sel) -> Id {
    if receiver.is_null() {
        return ptr::null_mut();
    }
    unsafe {
        let f: unsafe extern "C" fn(Id, Sel) -> Id = transmute(objc_msgSend as *const ());
        f(receiver, selector)
    }
}

#[inline]
unsafe fn msg_send_void0(receiver: Id, selector: Sel) {
    if receiver.is_null() {
        return;
    }
    unsafe {
        let f: unsafe extern "C" fn(Id, Sel) = transmute(objc_msgSend as *const ());
        f(receiver, selector);
    }
}

#[inline]
unsafe fn msg_send_void1(receiver: Id, selector: Sel, arg1: Id) {
    if receiver.is_null() {
        return;
    }
    unsafe {
        let f: unsafe extern "C" fn(Id, Sel, Id) = transmute(objc_msgSend as *const ());
        f(receiver, selector, arg1);
    }
}

#[inline]
unsafe fn msg_send_bool1_sel(receiver: Id, selector: Sel, arg1: Sel) -> bool {
    if receiver.is_null() {
        return false;
    }
    unsafe {
        let f: unsafe extern "C" fn(Id, Sel, Sel) -> bool = transmute(objc_msgSend as *const ());
        f(receiver, selector, arg1)
    }
}

#[inline]
unsafe fn msg_send_bool1_cls(receiver: Id, selector: Sel, arg1: Class) -> bool {
    if receiver.is_null() || arg1.is_null() {
        return false;
    }
    unsafe {
        let f: unsafe extern "C" fn(Id, Sel, Class) -> bool = transmute(objc_msgSend as *const ());
        f(receiver, selector, arg1)
    }
}

#[inline]
unsafe fn msg_send_bool3(receiver: Id, selector: Sel, a1: Id, a2: Id, a3: Id) -> bool {
    if receiver.is_null() {
        return false;
    }
    unsafe {
        let f: unsafe extern "C" fn(Id, Sel, Id, Id, Id) -> bool =
            transmute(objc_msgSend as *const ());
        f(receiver, selector, a1, a2, a3)
    }
}

#[inline]
unsafe fn msg_send_rect0(receiver: Id, selector: Sel) -> CGRect {
    unsafe {
        #[cfg(target_arch = "x86_64")]
        let f: unsafe extern "C" fn(Id, Sel) -> CGRect = transmute(objc_msgSend_stret as *const ());
        #[cfg(not(target_arch = "x86_64"))]
        let f: unsafe extern "C" fn(Id, Sel) -> CGRect = transmute(objc_msgSend as *const ());
        f(receiver, selector)
    }
}

#[inline]
unsafe fn msg_send_set_rect(receiver: Id, selector: Sel, rect: CGRect) {
    if receiver.is_null() {
        return;
    }
    unsafe {
        let f: unsafe extern "C" fn(Id, Sel, CGRect) = transmute(objc_msgSend as *const ());
        f(receiver, selector, rect);
    }
}

unsafe fn responds_to(obj: Id, selector: Sel) -> bool {
    unsafe { msg_send_bool1_sel(obj, sel(c"respondsToSelector:"), selector) }
}

unsafe fn store_retained(slot: &AtomicPtr<c_void>, new_obj: Id) {
    unsafe {
        if !new_obj.is_null() {
            let _ = msg_send_id0(new_obj, sel(c"retain"));
        }
        let prev = slot.swap(new_obj, Ordering::AcqRel);
        if !prev.is_null() {
            msg_send_void0(prev, sel(c"release"));
        }
    }
}

extern "C" fn hooked_set_root_vc(this: Id, cmd: Sel, vc: Id) {
    unsafe {
        let orig = ORIG_SET_ROOT_VC.load(Ordering::Acquire);
        if !orig.is_null() {
            let f: unsafe extern "C" fn(Id, Sel, Id) = transmute(orig);
            f(this, cmd, vc);
        }
        if !this.is_null() && !vc.is_null() {
            let name_ptr = object_getClassName(vc);
            if !name_ptr.is_null() && CStr::from_ptr(name_ptr).to_bytes() == b"HalViewController" {
                store_retained(&HAL_WINDOW, this);
            }
        }
    }
}

unsafe fn resolve_hal_window() -> Id {
    let captured = HAL_WINDOW.load(Ordering::Acquire);
    if !captured.is_null() {
        return captured;
    }
    unsafe {
        let app = msg_send_id0(cls(c"UIApplication"), sel(c"sharedApplication"));
        let windows = msg_send_id0(app, sel(c"windows"));
        let enumerator = msg_send_id0(windows, sel(c"objectEnumerator"));
        loop {
            let win = msg_send_id0(enumerator, sel(c"nextObject"));
            if win.is_null() {
                break;
            }
            let vc = msg_send_id0(win, sel(c"rootViewController"));
            if !vc.is_null() {
                let name_ptr = object_getClassName(vc);
                if !name_ptr.is_null()
                    && CStr::from_ptr(name_ptr).to_bytes() == b"HalViewController"
                {
                    store_retained(&HAL_WINDOW, win);
                    return win;
                }
            }
        }
    }
    ptr::null_mut()
}

unsafe fn sync_window_geometry(win: Id, window_scene: Id) {
    if win.is_null() {
        return;
    }
    unsafe {
        if !window_scene.is_null() {
            let screen = msg_send_id0(window_scene, sel(c"screen"));
            if !screen.is_null() {
                let bounds = msg_send_rect0(screen, sel(c"bounds"));
                if bounds.size.width > 0.0 && bounds.size.height > 0.0 {
                    msg_send_set_rect(win, sel(c"setFrame:"), bounds);
                    let vc = msg_send_id0(win, sel(c"rootViewController"));
                    let view = msg_send_id0(vc, sel(c"view"));
                    msg_send_set_rect(view, sel(c"setFrame:"), bounds);
                }
            }
        }
        let vc = msg_send_id0(win, sel(c"rootViewController"));
        let inset_sel = sel(c"viewSafeAreaInsetsDidChange");
        if responds_to(vc, inset_sel) {
            msg_send_void0(vc, inset_sel);
        }
        let style = DESIRED_UI_STYLE.load(Ordering::Acquire);
        if style != 0 {
            apply_window_ui_style(win, style);
        }
    }
}

unsafe fn apply_window_ui_style(win: Id, style: isize) {
    if win.is_null() {
        return;
    }
    unsafe {
        let style_sel = sel(c"setOverrideUserInterfaceStyle:");
        if responds_to(win, style_sel) {
            let f: unsafe extern "C" fn(Id, Sel, isize) = transmute(objc_msgSend as *const ());
            f(win, style_sel, style);
        }
    }
}

unsafe extern "C" fn apply_desired_ui_style_on_main(_ctx: *mut c_void) {
    let style = DESIRED_UI_STYLE.load(Ordering::Acquire);
    if style == 0 {
        return;
    }
    unsafe {
        let hal_win = HAL_WINDOW.load(Ordering::Acquire);
        if !hal_win.is_null() {
            apply_window_ui_style(hal_win, style);
        }
        let scene_win = SCENE_WINDOW.load(Ordering::Acquire);
        if !scene_win.is_null() && scene_win != hal_win {
            apply_window_ui_style(scene_win, style);
        }
    }
}

/// Syncs UIKit's `UIWindow.overrideUserInterfaceStyle` (`1` = Light, `2` = Dark)
/// on the main UIKit thread so the iOS status bar (clock, Wi-Fi, battery) and
/// on-screen keyboard match Hagency's active appearance immediately.
pub fn sync_user_interface_style(dark: bool) {
    let style: isize = if dark { 2 } else { 1 };
    DESIRED_UI_STYLE.store(style, Ordering::Release);
    unsafe {
        dispatch_async_f(
            ptr::addr_of!(_dispatch_main_q),
            ptr::null_mut(),
            apply_desired_ui_style_on_main,
        );
    }
}

unsafe fn forward_app_delegate_lifecycle(selector: Sel) {
    unsafe {
        let app = msg_send_id0(cls(c"UIApplication"), sel(c"sharedApplication"));
        let delegate = msg_send_id0(app, sel(c"delegate"));
        if responds_to(delegate, selector) {
            msg_send_void1(delegate, selector, app);
        }
    }
}

unsafe fn forward_url_contexts(url_contexts: Id) {
    if url_contexts.is_null() {
        return;
    }
    unsafe {
        let app = msg_send_id0(cls(c"UIApplication"), sel(c"sharedApplication"));
        let delegate = msg_send_id0(app, sel(c"delegate"));
        let open_sel = sel(c"application:openURL:options:");
        if !responds_to(delegate, open_sel) {
            return;
        }
        let empty_opts = msg_send_id0(cls(c"NSDictionary"), sel(c"dictionary"));
        let enumerator = msg_send_id0(url_contexts, sel(c"objectEnumerator"));
        loop {
            let ctx = msg_send_id0(enumerator, sel(c"nextObject"));
            if ctx.is_null() {
                break;
            }
            let url = msg_send_id0(ctx, sel(c"URL"));
            if !url.is_null() {
                let _ = msg_send_bool3(delegate, open_sel, app, url, empty_opts);
            }
        }
    }
}

extern "C" fn scene_get_window(_this: Id, _cmd: Sel) -> Id {
    let win = SCENE_WINDOW.load(Ordering::Acquire);
    if !win.is_null() {
        win
    } else {
        HAL_WINDOW.load(Ordering::Acquire)
    }
}

extern "C" fn scene_set_window(_this: Id, _cmd: Sel, window: Id) {
    unsafe {
        store_retained(&SCENE_WINDOW, window);
    }
}

extern "C" fn scene_will_connect(_this: Id, _cmd: Sel, scene: Id, _session: Id, options: Id) {
    unsafe {
        if msg_send_bool1_cls(scene, sel(c"isKindOfClass:"), cls(c"UIWindowScene")) {
            let win = resolve_hal_window();
            if !win.is_null() {
                store_retained(&SCENE_WINDOW, win);
                msg_send_void1(win, sel(c"setWindowScene:"), scene);
                sync_window_geometry(win, scene);
                msg_send_void0(win, sel(c"makeKeyAndVisible"));
            }
        }
        if !options.is_null() && responds_to(options, sel(c"URLContexts")) {
            let contexts = msg_send_id0(options, sel(c"URLContexts"));
            forward_url_contexts(contexts);
        }
    }
}

extern "C" fn scene_did_become_active(_this: Id, _cmd: Sel, scene: Id) {
    unsafe {
        let win = resolve_hal_window();
        if !win.is_null() {
            if msg_send_bool1_cls(scene, sel(c"isKindOfClass:"), cls(c"UIWindowScene")) {
                let cur_scene = msg_send_id0(win, sel(c"windowScene"));
                if cur_scene.is_null() {
                    store_retained(&SCENE_WINDOW, win);
                    msg_send_void1(win, sel(c"setWindowScene:"), scene);
                    msg_send_void0(win, sel(c"makeKeyAndVisible"));
                }
            }
            sync_window_geometry(win, scene);
        }
        forward_app_delegate_lifecycle(sel(c"applicationDidBecomeActive:"));
    }
}

extern "C" fn scene_will_resign_active(_this: Id, _cmd: Sel, _scene: Id) {
    unsafe {
        forward_app_delegate_lifecycle(sel(c"applicationWillResignActive:"));
    }
}

extern "C" fn scene_will_enter_foreground(_this: Id, _cmd: Sel, _scene: Id) {
    unsafe {
        forward_app_delegate_lifecycle(sel(c"applicationWillEnterForeground:"));
    }
}

extern "C" fn scene_did_enter_background(_this: Id, _cmd: Sel, _scene: Id) {
    unsafe {
        forward_app_delegate_lifecycle(sel(c"applicationDidEnterBackground:"));
    }
}

extern "C" fn scene_open_url_contexts(_this: Id, _cmd: Sel, _scene: Id, url_contexts: Id) {
    unsafe {
        forward_url_contexts(url_contexts);
    }
}

/// Registers the `HagencySceneDelegate` Objective-C class and hooks `UIWindow`
/// root-controller assignment before Makepad invokes `UIApplicationMain`.
pub fn install() {
    INSTALL_ONCE.call_once(|| unsafe {
        let ui_window_cls = cls(c"UIWindow");
        if !ui_window_cls.is_null() {
            let method = class_getInstanceMethod(ui_window_cls, sel(c"setRootViewController:"));
            if !method.is_null() {
                let prev = method_setImplementation(method, hooked_set_root_vc as Imp);
                ORIG_SET_ROOT_VC.store(prev as *mut c_void, Ordering::Release);
            }
        }

        let superclass = cls(c"UIResponder");
        if superclass.is_null() {
            return;
        }
        let scene_cls = objc_allocateClassPair(superclass, c"HagencySceneDelegate".as_ptr(), 0);
        if scene_cls.is_null() {
            return;
        }
        let _ = class_addIvar(
            scene_cls,
            c"_window".as_ptr(),
            size_of::<Id>(),
            3,
            c"@".as_ptr(),
        );
        for proto_name in [c"UISceneDelegate", c"UIWindowSceneDelegate"] {
            let proto = objc_getProtocol(proto_name.as_ptr());
            if !proto.is_null() {
                let _ = class_addProtocol(scene_cls, proto);
            }
        }
        let _ = class_addMethod(
            scene_cls,
            sel(c"window"),
            scene_get_window as Imp,
            c"@@:".as_ptr(),
        );
        let _ = class_addMethod(
            scene_cls,
            sel(c"setWindow:"),
            scene_set_window as Imp,
            c"v@:@".as_ptr(),
        );
        let _ = class_addMethod(
            scene_cls,
            sel(c"scene:willConnectToSession:options:"),
            scene_will_connect as Imp,
            c"v@:@@@".as_ptr(),
        );
        let _ = class_addMethod(
            scene_cls,
            sel(c"sceneDidBecomeActive:"),
            scene_did_become_active as Imp,
            c"v@:@".as_ptr(),
        );
        let _ = class_addMethod(
            scene_cls,
            sel(c"sceneWillResignActive:"),
            scene_will_resign_active as Imp,
            c"v@:@".as_ptr(),
        );
        let _ = class_addMethod(
            scene_cls,
            sel(c"sceneWillEnterForeground:"),
            scene_will_enter_foreground as Imp,
            c"v@:@".as_ptr(),
        );
        let _ = class_addMethod(
            scene_cls,
            sel(c"sceneDidEnterBackground:"),
            scene_did_enter_background as Imp,
            c"v@:@".as_ptr(),
        );
        let _ = class_addMethod(
            scene_cls,
            sel(c"scene:openURLContexts:"),
            scene_open_url_contexts as Imp,
            c"v@:@@".as_ptr(),
        );
        objc_registerClassPair(scene_cls);
    });
}
