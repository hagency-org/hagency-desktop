cfg_if::cfg_if! {
    if #[cfg(target_os = "android")] {
        mod android;
        pub(crate) use android::*;
    } else if #[cfg(target_env = "ohos")] {
        mod unsupported;
        pub(crate) use unsupported::{copy_uri_to_path, read_uri_bytes, save_data, save_to_downloads};
        pub(crate) use crate::ohos::{app_temp_dir, pick_file, pick_media};
    } else if #[cfg(target_os = "ios")] {
        mod ios;
        pub(crate) use ios::*;
    } else if #[cfg(any(all(target_os = "linux", not(target_env = "ohos")), target_os = "macos", target_os = "windows"))] {
        mod desktop;
        pub(crate) use desktop::*;
    } else {
        mod unsupported;
        pub(crate) use unsupported::*;
    }
}
