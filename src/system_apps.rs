//! The build is the authority for Rinx's bundled app identities and native entries.
use std::sync::LazyLock;
pub use rinx_system_apps::{ARTICLE_ID, NativeApp, PackedApp, SPACE_PULSE_ID};
struct EmbeddedApp {
    directory: &'static str,
    native: Option<NativeApp>,
    files: &'static [(&'static str, &'static [u8])],
}
include!(concat!(env!("OUT_DIR"), "/system-apps.rs"));

static CATALOG: LazyLock<Vec<PackedApp>> = LazyLock::new(|| {
    EMBEDDED.iter().map(|app| {
        let (_, bytes) = app.files.iter().find(|(path, _)| *path == "manifest.json")
            .expect("build-validated system app manifest");
        PackedApp {
            directory: app.directory.into(),
            native: app.native,
            manifest: serde_json::from_slice(bytes).expect("build-validated system app metadata"),
            files: app.files.iter().map(|&(path, bytes)| rinx_system_apps::BundleFile {
                path: path.into(), bytes: std::borrow::Cow::Borrowed(bytes),
            }).collect(),
        }
    }).collect()
});
pub fn apps() -> &'static [PackedApp] {
    &CATALOG
}
pub fn get(id: &str) -> Option<&'static PackedApp> {
    apps().iter().find(|a| a.manifest.id == id)
}
pub fn is_reserved(id: &str) -> bool {
    id == ARTICLE_ID || id == SPACE_PULSE_ID || get(id).is_some()
}
pub fn launch_native(cx: &mut makepad_widgets::Cx, app: &PackedApp) {
    match app.native {
        Some(NativeApp::ArticleEditor) => cx.action(crate::article_app::ArticleAction::Open),
        None => {}
    }
}
/// Existing Discover/chat shortcuts use the same catalog entry as Mini apps.
pub fn open_article(cx: &mut makepad_widgets::Cx) {
    if let Some(app) = get(ARTICLE_ID) {
        launch_native(cx, app);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_catalog_matches_validated_manifests_and_every_file_byte() {
        let packed = rinx_system_apps::pack(std::path::Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
        assert_eq!(apps().len(), packed.apps.len());
        for (actual, expected) in apps().iter().zip(&packed.apps) {
            assert_eq!(actual.directory, expected.directory);
            assert_eq!(actual.native, expected.native);
            assert_eq!(serde_json::to_value(&actual.manifest).unwrap(), serde_json::to_value(&expected.manifest).unwrap());
            assert_eq!(actual.files.len(), expected.files.len());
            for file in &actual.files {
                assert!(matches!(&file.bytes, std::borrow::Cow::Borrowed(_)));
                let original = expected.files.iter().find(|other| other.path == file.path).unwrap();
                assert_eq!(file.bytes.as_ref(), original.bytes.as_ref(), "{}", file.path);
            }
        }
    }
}
