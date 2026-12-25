//! The pinned Makepad Activity calls MakepadNative.onAppOpen on both initial
//! launch and onNewIntent. Its Android HAL doesn't register that native yet.
//! Export the standard JNI symbol from the standalone APK until the HAL does.

#[cfg(all(target_os = "android", feature = "standalone"))]
#[unsafe(export_name = "Java_dev_makepad_android_MakepadNative_onAppOpen")]
pub extern "system" fn on_app_open(
    mut env: jni::JNIEnv<'_>,
    _class: jni::objects::JClass<'_>,
    item: jni::objects::JString<'_>,
    is_path: jni::sys::jboolean,
    _at_launch: jni::sys::jboolean,
) {
    if item.is_null() {
        return;
    }
    if let Ok(value) = env.get_string(&item) {
        let raw: String = value.into();
        deliver(&raw, is_path != jni::sys::JNI_FALSE);
    }
}

pub(super) fn deliver(raw: &str, is_path: bool) {
    if !is_path {
        // The existing one-shot waiter handles validation and PKCE on the
        // login task. Never log or queue a redirect for a future session.
        super::homeserver::try_consume_mobile_oauth_callback(raw);
    }
}
