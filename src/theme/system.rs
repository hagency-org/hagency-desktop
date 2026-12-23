//! System appearance is separate from OctoSense's full stylesheet authority.
use super::*;
use std::sync::{
    Once,
    atomic::{AtomicBool, Ordering},
};
static DARK: AtomicBool = AtomicBool::new(false);
static START: Once = Once::new();
#[derive(Clone, Debug)]
pub struct SystemAppearanceChanged(pub Appearance);
pub fn supported() -> bool {
    cfg!(any(
        target_os = "macos",
        target_os = "windows",
        target_os = "android",
        all(target_os = "linux", not(target_env = "ohos"))
    ))
}
pub fn appearance() -> Appearance {
    if DARK.load(Ordering::Relaxed) {
        Appearance::Dark
    } else {
        Appearance::Light
    }
}
pub fn start() {
    START.call_once(|| {
        #[cfg(any(
            target_os = "macos",
            target_os = "windows",
            all(target_os = "linux", not(target_env = "ohos"))
        ))]
        {
            DARK.store(
                matches!(dark_light::detect(), Ok(dark_light::Mode::Dark)),
                Ordering::Relaxed,
            );
        }
    });
}
// The observer belongs to the UI context. Backgrounding, shutdown and
// dropping the context all release the subscription.
#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use std::ffi::c_void;
    type Ptr = *const c_void;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFNotificationCenterGetDistributedCenter() -> Ptr;
        fn CFNotificationCenterAddObserver(center: Ptr, observer: Ptr,
            callback: extern "C" fn(Ptr, Ptr, Ptr, Ptr, Ptr), name: Ptr, object: Ptr, behavior: isize);
        fn CFNotificationCenterRemoveEveryObserver(center: Ptr, observer: Ptr);
    }

    #[derive(Clone, Debug)]
    pub(super) struct Wake;
    extern "C" fn changed(_: Ptr, _: Ptr, _: Ptr, _: Ptr, _: Ptr) {
        // The notification is just a hint. Read the actual preference on the UI thread.
        Cx::post_action(Wake);
    }
    pub(super) struct Observer {
        center: Ptr,
        token: Box<u8>,
    }
    impl Observer {
        pub(super) fn install() -> Option<Self> {
            // SAFETY: the distributed center is shared. The observer address is
            // stable until removal and never dereferenced by the callback.
            let center = unsafe { CFNotificationCenterGetDistributedCenter() };
            if center.is_null() { return None; }
            let token = Box::new(0u8);
            let name = objc2_foundation::NSString::from_str("AppleInterfaceThemeChangedNotification");
            unsafe {
                CFNotificationCenterAddObserver(center, std::ptr::from_ref(&*token).cast(), changed,
                    std::ptr::from_ref(&*name).cast(), std::ptr::null(), 4);
            }
            Some(Self { center, token })
        }
    }
    impl Drop for Observer {
        fn drop(&mut self) {
            // SAFETY: this is the same live token registered in install.
            unsafe { CFNotificationCenterRemoveEveryObserver(self.center, std::ptr::from_ref(&*self.token).cast()); }
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", all(target_os = "linux", not(target_env = "ohos"))))]
mod desktop {
    use super::*;
    use std::time::{Duration, Instant};

    #[derive(Default)]
    struct Watch {
        active: bool,
        fallback: Timer,
        last: Option<Instant>,
        #[cfg(target_os = "macos")]
        observer: Option<mac::Observer>,
        #[cfg(not(target_os = "macos"))]
        busy: std::sync::Arc<AtomicBool>,
    }

    impl Watch {
        fn due(&mut self, now: Instant, force: bool) -> bool {
            if !self.active || (!force && self.last.is_some_and(|at|
                now.saturating_duration_since(at) < Duration::from_secs(5))) {
                return false;
            }
            self.last = Some(now);
            true
        }
    }

    fn detected() -> Option<Appearance> {
        match dark_light::detect().ok()? {
            dark_light::Mode::Dark => Some(Appearance::Dark),
            dark_light::Mode::Light => Some(Appearance::Light),
            _ => None,
        }
    }

    pub(super) fn handle(cx: &mut Cx, event: &Event) -> Option<Appearance> {
        let force = match event {
            Event::Background | Event::Shutdown => {
                let previous = std::mem::take(cx.global::<Watch>());
                cx.stop_timer(previous.fallback);
                return None;
            }
            Event::Startup | Event::Foreground => {
                if !cx.global::<Watch>().active {
                    let watch = cx.global::<Watch>();
                    watch.active = true;
                    #[cfg(target_os = "macos")]
                    let native = {
                        watch.observer = mac::Observer::install();
                        watch.observer.is_some()
                    };
                    #[cfg(not(target_os = "macos"))]
                    let native = false;
                    if !native {
                        let timer = cx.start_interval(60.0);
                        cx.global::<Watch>().fallback = timer;
                    }
                }
                true
            }
            Event::WindowGotFocus(_) => false,
            Event::Timer(_) if cx.global::<Watch>().fallback.is_event(event).is_some() => true,
            #[cfg(target_os = "macos")]
            Event::Actions(actions) if actions.iter().any(|a| a.downcast_ref::<mac::Wake>().is_some()) => true,
            _ => return None,
        };
        let watch = cx.global::<Watch>();
        if !watch.due(Instant::now(), force) { return None; }
        #[cfg(target_os = "macos")]
        return detected().filter(|mode| *mode != appearance());
        #[cfg(not(target_os = "macos"))]
        {
            // A portal read may block. One bounded, non-overlapping check,
            // never an idle polling thread. Retired contexts drop the result.
            if !watch.busy.swap(true, Ordering::AcqRel) {
                let busy = std::sync::Arc::downgrade(&watch.busy);
                std::thread::spawn(move || {
                    let mode = detected();
                    if let Some(busy) = busy.upgrade() {
                        busy.store(false, Ordering::Release);
                        if let Some(mode) = mode.filter(|mode| *mode != appearance()) {
                            Cx::post_action(SystemAppearanceChanged(mode));
                        }
                    }
                });
            }
            None
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn focus_checks_coalesce_but_notifications_are_immediate() {
            let mut watch = Watch::default();
            let now = Instant::now();
            assert!(!watch.due(now, true));
            watch.active = true;
            assert!(watch.due(now, false));
            assert!(!watch.due(now, false));
            assert!(watch.due(now, true));
            assert!(watch.due(now + Duration::from_secs(5), false));
        }
        #[test]
        fn subscription_stops_and_restarts_with_the_context() {
            let mut cx = Cx::new(Box::new(|_, _| {}));
            for end in [Event::Background, Event::Shutdown] {
                handle(&mut cx, &Event::Foreground);
                assert!(cx.global::<Watch>().active);
                #[cfg(target_os = "macos")]
                assert!(cx.global::<Watch>().observer.is_some() && cx.global::<Watch>().fallback.0 == 0);
                handle(&mut cx, &end);
                let watch = cx.global::<Watch>();
                assert!(!watch.active && watch.fallback.0 == 0);
                #[cfg(target_os = "macos")]
                assert!(watch.observer.is_none());
            }
        }
    }
}

/// Native adapters and hosts can deliver appearance changes without a renderer fork.
pub fn handle_event(cx: &mut Cx, event: &Event) {
    #[cfg(any(target_os = "macos", target_os = "windows", all(target_os = "linux", not(target_env = "ohos"))))]
    let mut changed = desktop::handle(cx, event);
    #[cfg(not(any(target_os = "macos", target_os = "windows", all(target_os = "linux", not(target_env = "ohos")))))]
    let mut changed = None;
    #[cfg(target_os = "android")]
    if matches!(
        event,
        Event::Startup | Event::Foreground | Event::Resume | Event::LiveEdit | Event::WindowGeomChange(_)
    ) {
        if let OsType::Android(params) = cx.os_type() {
            let next = if params.night_mode {
                Appearance::Dark
            } else {
                Appearance::Light
            };
            if matches!(event, Event::Startup)
                || (next == Appearance::Dark) != DARK.load(Ordering::Relaxed)
            {
                changed = Some(next);
            }
        }
    }
    if let Event::Actions(actions) = event {
        for action in actions {
            if let Some(value) = action.downcast_ref::<SystemAppearanceChanged>() {
                changed = Some(value.0);
            }
        }
    }
    if let Some(appearance) = changed {
        DARK.store(appearance == Appearance::Dark, Ordering::Relaxed);
        if let Ok(pref) = packages::current(cx) {
            if pref.follow_system {
                let family = packages::family(cx);
                if let Ok(sheet) = packages::stylesheet(cx, &pref, family) {
                    let preview = packages::is_preview(cx);
                    packages::install(cx, sheet, pref, preview);
                }
            }
        }
    }
}
