//! Frozen canonical OctoSense bundles. Catalog and unsigned developer imports
//! have separate admission paths; both verify the bytes actually executed.
use octosense_app_contract::{AppManifest, AppPolicy};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Call {
    pub service: String,
    #[serde(default = "object")]
    pub args: Value,
    pub target: String,
}
fn object() -> Value {
    serde_json::json!({})
}
#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bindings {
    #[serde(default)]
    pub on_open: Vec<Call>,
    #[serde(default)]
    pub events: BTreeMap<String, Call>,
}
/// A launch reply owns the frozen files until the last recipient lets go.
#[derive(Clone)]
pub struct PreparedPackage(pub Arc<Package>);

impl std::fmt::Debug for PreparedPackage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedPackage")
            .field("id", &self.0.manifest.id)
            .field("version", &self.0.manifest.version)
            .field("verified", &self.0.is_verified())
            .finish()
    }
}

#[derive(Clone)]
pub struct Package {
    pub root: PathBuf,
    pub manifest: AppManifest,
    pub policy: AppPolicy,
    pub source: std::borrow::Cow<'static, str>,
    pub script: bool,
    pub data: Value,
    pub bindings: Bindings,
    original: PathBuf,
    verified: Option<rinx_miniapp_catalog::VerifiedBundle>,
    snapshot: Option<Arc<Snapshot>>,
    #[cfg(unix)]
    stamps: Option<Arc<(Option<TreeStamp>, TreeStamp)>>,
    builtin: Option<&'static crate::system_apps::PackedApp>,
}
// One saved bundle per UI thread. Directory entries are included so additions,
// removals and replacements invalidate both the source and the frozen copy.
// On systems without a change timestamp we keep full verification on open.
#[cfg(unix)]
type TreeStamp = BTreeMap<PathBuf, (bool, u64, std::time::SystemTime, u64, u64, i64, i64)>;
#[cfg(unix)]
thread_local! {
    static LAST_SAVED: std::cell::RefCell<Option<Package>> = const { std::cell::RefCell::new(None) };
}

#[cfg(unix)]
fn stamp(root: &Path) -> Result<TreeStamp, String> {
    use std::os::unix::fs::MetadataExt;
    fn visit(path: &Path, depth: usize, out: &mut TreeStamp) -> std::io::Result<()> {
        if depth > 32 || out.len() >= 4096 { return Err(std::io::Error::other("Bundle exceeds limits")); }
        let m = std::fs::symlink_metadata(path)?;
        if !m.is_file() && !m.is_dir() { return Err(std::io::Error::other("Invalid bundle entry")); }
        out.insert(path.to_owned(), (m.is_dir(), m.len(), m.modified()?, m.dev(), m.ino(), m.ctime(), m.ctime_nsec()));
        if m.is_dir() {
            for entry in std::fs::read_dir(path)? { visit(&entry?.path(), depth + 1, out)?; }
        }
        Ok(())
    }
    let mut out = TreeStamp::new();
    visit(root, 0, &mut out).map_err(|e| e.to_string())?;
    Ok(out)
}

static LIVE_SNAPSHOTS: LazyLock<Mutex<HashSet<PathBuf>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

struct Snapshot(PathBuf);
impl Snapshot {
    fn new(path: PathBuf) -> Self {
        LIVE_SNAPSHOTS.lock().unwrap_or_else(|e| e.into_inner()).insert(path.clone());
        Self(path)
    }
}
impl Drop for Snapshot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
        LIVE_SNAPSHOTS.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
    }
}

/// Reclaim crash leftovers without following links or deleting a live isolate's assets.
pub fn sweep_stale_snapshots(snapshots_dir: &Path, max_age: Duration) {
    if !std::fs::symlink_metadata(snapshots_dir).is_ok_and(|m| m.is_dir()) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(snapshots_dir) else { return };
    for entry in entries.flatten() {
        if !entry.file_name().to_string_lossy().starts_with("rinx-miniapp-") {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
        if meta.is_dir()
            && meta.modified().ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > max_age)
            && !LIVE_SNAPSHOTS.lock().unwrap_or_else(|e| e.into_inner()).contains(&path)
        {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}
// Built-in `PackedApp` records live in static read-only memory for the lifetime
// of the process; once a static bundle's BLAKE3 digest passes admission, skip
// re-hashing megabytes of immutable script bytes on subsequent opens.
static VERIFIED_EMBEDDED_APPS: LazyLock<Mutex<HashSet<usize>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

#[cfg(test)]
static EMBEDDED_HASH_COUNTS_BY_PTR: LazyLock<Mutex<std::collections::HashMap<usize, usize>>> =
    LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));

// Match the contract's digest_dir framing for the fixed, flat set of
// embedded script files. The build owns the manifest and excludes it from
// the digest. No path supplied by an imported package reaches this code.
fn verify_embedded(app: &crate::system_apps::PackedApp) -> Result<(), String> {
    #[cfg(test)]
    if let Ok(mut counts) = EMBEDDED_HASH_COUNTS_BY_PTR.lock() {
        *counts
            .entry((app as *const crate::system_apps::PackedApp) as usize)
            .or_insert(0) += 1;
    }
    let mut files: Vec<_> = app.files.iter().filter(|file| file.path != "manifest.json").collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let mut hash = blake3::Hasher::new();
    for file in files {
        hash.update(file.path.as_bytes());
        hash.update(&[0]);
        hash.update(&(file.bytes.len() as u64).to_le_bytes());
        hash.update(&file.bytes);
    }
    octosense_app_contract::admit_digest(
        &app.manifest, &hash.finalize().to_hex(), &octosense_app_contract::RefuseAllSignatures,
    )
}

fn verify_embedded_static(app: &'static crate::system_apps::PackedApp) -> Result<(), String> {
    let key = (app as *const crate::system_apps::PackedApp) as usize;
    if VERIFIED_EMBEDDED_APPS
        .lock()
        .is_ok_and(|verified| verified.contains(&key))
    {
        return Ok(());
    }
    verify_embedded(app)?;
    if let Ok(mut verified) = VERIFIED_EMBEDDED_APPS.lock() {
        verified.insert(key);
    }
    Ok(())
}

impl Package {
    #[cfg(test)]
    pub fn load(root: &Path) -> Result<Self, String> {
        Self::load_in(root, &std::env::temp_dir())
    }
    pub fn load_in(root: &Path, snapshots: &Path) -> Result<Self, String> {
        Self::load_inner(root, snapshots, None, None)
    }
    pub fn load_verified(bundle: rinx_miniapp_catalog::VerifiedBundle, snapshots: &Path) -> Result<Self, String> {
        Self::load_inner(&bundle.root.clone(), snapshots, None, Some(bundle))
    }
    pub fn load_builtin(id: &str, snapshots: &Path) -> Result<Self, String> {
        let app = crate::system_apps::get(id).ok_or("Unknown built-in app")?;
        if app.native.is_some() { return Err("Native apps use the host registry".into()); }
        let script = app.files.iter().any(|f| f.path == octosense_app_contract::SCRIPT_ENTRY);
        let root = snapshots.join(format!("rinx-miniapp-{}", uuid::Uuid::new_v4()));
        let snapshot = if !app.has_bundle_assets() {
            verify_embedded_static(app)?;
            None
        } else {
            std::fs::create_dir_all(snapshots).map_err(|e| e.to_string())?;
            app.materialize(&root)?;
            Some(Snapshot::new(root.clone()))
        };
        let find_file = |name: &str| {
            app.files
                .iter()
                .find(|f| f.path == name)
                .map(|f| f.bytes.as_ref())
        };
        let manifest_bytes = find_file("manifest.json").ok_or("Missing embedded manifest")?;
        let manifest_str = std::str::from_utf8(manifest_bytes).map_err(|e| e.to_string())?;
        let manifest = AppManifest::parse(manifest_str)?;
        if manifest.id == octosense_app_contract::hagency::APP_ID {
            rinx_miniapp_catalog::admit_builtin_management(&manifest, &app.manifest.integrity.bundle_blake3)?;
        } else {
            rinx_miniapp_catalog::admit_application(&manifest)?;
        }
        if manifest.agent.is_some() {
            return Err("Bundle agent profiles are not supported here; declare explicit octos.* services instead".into());
        }
        let policy = octosense_app_contract::policy::resolve(
            &manifest,
            &octosense_app_contract::HostLimits::default().with_require_signature(false),
        )?;
        let entry = if script {
            octosense_app_contract::SCRIPT_ENTRY
        } else {
            "page.card"
        };
        let source_bytes = find_file(entry).ok_or_else(|| format!("{entry}: missing embedded entry"))?;
        let source = std::str::from_utf8(source_bytes)
            .map_err(|e| format!("{entry}: {e}"))?;
        let data = match find_file("page.data.json") {
            Some(bytes) => serde_json::from_slice(bytes).map_err(|e| format!("page.data.json: {e}"))?,
            None => object(),
        };
        if !data.is_object() {
            return Err("page.data.json must be an object".into());
        }
        let bindings: Bindings = match find_file("bindings.json") {
            Some(bytes) => serde_json::from_slice(bytes).map_err(|e| e.to_string())?,
            None => Default::default(),
        };
        if script && (!bindings.on_open.is_empty() || !bindings.events.is_empty()) {
            return Err(
                "main.splash apps call host.request directly; bindings.json is for L0 cards".into(),
            );
        }
        Ok(Self {
            root: root.to_owned(),
            manifest,
            policy,
            source: source.into(),
            script,
            data,
            bindings,
            original: root.to_owned(),
            verified: None,
            snapshot: snapshot.map(Arc::new),
            #[cfg(unix)]
            stamps: None,
            builtin: Some(app),
        })
    }
    /// Built-in materialization and the need for an HTTP origin are separate decisions.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn has_bundle_assets(&self) -> bool {
        self.builtin.is_none_or(|app| app.has_bundle_assets())
    }

    pub fn needs_asset_origin(&self) -> bool {
        // Match octosense_app_contract::rewrite_assets, including nested values.
        fn local_asset(value: &Value) -> bool {
            match value {
                Value::String(path) => !path.contains("://")
                    && [".svg", ".png", ".webp", ".jpg"].iter().any(|ext| path.ends_with(*ext)),
                Value::Array(items) => items.iter().any(local_asset),
                Value::Object(map) => map.values().any(local_asset),
                _ => false,
            }
        }
        if self.script {
            self.source.contains(octosense_app_contract::ASSETS_PLACEHOLDER)
        } else {
            local_asset(&self.data)
        }
    }

    /// Use only the script whose bytes were admitted during the freeze.
    pub fn resolved_script_source(&self, asset_origin: Option<&str>) -> std::borrow::Cow<'_, str> {
        let placeholder = octosense_app_contract::ASSETS_PLACEHOLDER;
        if let Some(origin) = asset_origin
            && self.script && self.source.contains(placeholder)
        {
            return self.source.replace(placeholder, origin.trim_end_matches('/')).into();
        }
        std::borrow::Cow::Borrowed(self.source.as_ref())
    }

    pub(super) fn forget_saved() {
        #[cfg(unix)]
        LAST_SAVED.with(|slot| slot.replace(None));
    }
    pub(super) fn load_saved(root: &Path, snapshots: &Path) -> Result<Self, String> {
        #[cfg(not(unix))]
        return Self::load_in(root, snapshots);
        #[cfg(unix)]
        {
            if let Some(hit) = LAST_SAVED.with(|slot| slot.borrow().as_ref().filter(|p| {
                p.original == root && p.root.parent() == Some(snapshots) && p.unchanged().is_ok()
            }).cloned()) {
                return Ok(hit);
            }
            Self::forget_saved();
            let package = Self::load_in(root, snapshots)?;
            package.unchanged()?;
            LAST_SAVED.with(|slot| slot.replace(Some(package.clone())));
            Ok(package)
        }
    }
    fn load_inner(root: &Path, snapshots: &Path, builtin: Option<&'static crate::system_apps::PackedApp>, verified: Option<rinx_miniapp_catalog::VerifiedBundle>) -> Result<Self, String> {
        #[cfg(unix)]
        {
            // Built-in extraction directories are disposable. All external
            // sources must still match what the user approved at mount time.
            let before = builtin.is_none().then(|| stamp(root)).transpose()?;
            Self::freeze(root, snapshots, builtin, verified, before)
        }
        #[cfg(not(unix))]
        Self::freeze(root, snapshots, builtin, verified)
    }
    fn freeze(
        root: &Path,
        snapshots: &Path,
        builtin: Option<&'static crate::system_apps::PackedApp>,
        verified: Option<rinx_miniapp_catalog::VerifiedBundle>,
        #[cfg(unix)] before: Option<TreeStamp>,
    ) -> Result<Self, String> {
        std::fs::create_dir_all(snapshots).map_err(|e| e.to_string())?;
        // Freeze the admitted bytes. Source edits cannot change a running app's
        // kit, images or bindings after the user reviews its grants.
        let original = root.to_owned();
        let path = snapshots.join(format!("rinx-miniapp-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).map_err(|e| e.to_string())?;
        // Own cleanup only after creating the directory: a failed admission
        // must never remove another import's snapshot on a name collision.
        let snapshot = Snapshot::new(path);
        copy_bundle(root, &snapshot.0, &mut 0, &mut 0, 0)?;
        let root = &snapshot.0;
        #[cfg(unix)]
        let stamps = Some(Arc::new((before, stamp(root)?)));
        let manifest = AppManifest::parse(
            &std::fs::read_to_string(root.join("manifest.json")).map_err(|e| e.to_string())?,
        )?;
        if let Some(app) = builtin {
            app.verify(root)?;
            if manifest.id == octosense_app_contract::hagency::APP_ID {
                rinx_miniapp_catalog::admit_builtin_management(&manifest, &app.manifest.integrity.bundle_blake3)?;
            } else {
                rinx_miniapp_catalog::admit_application(&manifest)?;
            }
        } else {
            rinx_miniapp_catalog::admit_application(&manifest)?;
            if crate::system_apps::is_reserved(&manifest.id) {
                return Err("This app id belongs to Rinx's built-in catalog".into());
            }
        }
        if manifest.agent.is_some() {
            return Err("Bundle agent profiles are not supported here; declare explicit octos.* services instead".into());
        }
        if let Some(bundle) = &verified {
            bundle.verify(root)?;
        } else {
            octosense_app_contract::admit_digest(
                &manifest,
                &octosense_app_contract::digest_dir(root)?,
                &octosense_app_contract::RefuseAllSignatures,
            )?;
        }
        let policy = octosense_app_contract::policy::resolve(
            &manifest,
            &octosense_app_contract::HostLimits::default().with_require_signature(false),
        )?;
        let script = root.join(octosense_app_contract::SCRIPT_ENTRY).is_file();
        let entry = if script {
            octosense_app_contract::SCRIPT_ENTRY
        } else {
            "page.card"
        };
        let source =
            std::fs::read_to_string(root.join(entry)).map_err(|e| format!("{entry}: {e}"))?;
        let data = read_json(root, "page.data.json")?.unwrap_or_else(object);
        if !data.is_object() {
            return Err("page.data.json must be an object".into());
        }
        let bindings: Bindings =
            serde_json::from_value(read_json(root, "bindings.json")?.unwrap_or_else(object))
                .map_err(|e| e.to_string())?;
        if script && (!bindings.on_open.is_empty() || !bindings.events.is_empty()) {
            return Err(
                "main.splash apps call host.request directly; bindings.json is for L0 cards".into(),
            );
        }
        if bindings.on_open.len() > 8 || bindings.events.len() > 64 {
            return Err("Too many service bindings".into());
        }
        for call in bindings.on_open.iter().chain(bindings.events.values()) {
            if !manifest.capabilities.contains(&call.service) {
                return Err(format!("{} is not declared in capabilities", call.service));
            }
            if call.target.is_empty()
                || !call
                    .target
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                return Err("Binding target must be a top-level data name".into());
            }
            if !call.args.is_object() {
                return Err("Binding arguments must be an object".into());
            }
        }
        Ok(Self {
            root: root.to_owned(),
            manifest,
            policy,
            source: source.into(),
            script,
            data,
            bindings,
            original,
            verified,
            snapshot: Some(Arc::new(snapshot)),
            #[cfg(unix)]
            stamps,
            builtin,
        })
    }
    pub fn unchanged(&self) -> Result<(), String> {
        if let Some(app) = self.builtin {
            // Only immutable build-owned bytes have no disk snapshot.
            return if self.snapshot.is_none() { Ok(()) } else { app.verify(&self.root) };
        }
        #[cfg(unix)]
        {
            let (before, frozen) = self.stamps.as_deref().ok_or("Missing frozen bundle metadata")?;
            if &stamp(&self.root)? != frozen {
                return Err("Frozen bundle changed during review".into());
            }
            if let Some(before) = before
                && &stamp(&self.original)? != before
            {
                return Err("Source bundle changed during review".into());
            }
            Ok(())
        }
        #[cfg(not(unix))]
        {
            let current = Self::load_inner(
                &self.original,
                self.root.parent().ok_or("Missing bundle cache")?,
                None,
                self.verified.clone(),
            )?;
            if current.manifest.signing_bytes()? != self.manifest.signing_bytes()? {
                return Err("Package changed; review it again".into());
            }
            Ok(())
        }
    }
    pub fn builtin_id(&self) -> Option<&'static str> {
        self.builtin.map(|app| app.manifest.id.as_str())
    }
    pub fn is_verified(&self) -> bool {
        self.verified.is_some()
    }
    pub fn original_path(&self) -> &Path {
        &self.original
    }
}
fn read_json(root: &Path, name: &str) -> Result<Option<Value>, String> {
    match std::fs::read_to_string(root.join(name)) {
        Ok(s) => serde_json::from_str(&s)
            .map(Some)
            .map_err(|e| format!("{name}: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}
pub(super) fn copy_bundle_dir(source: &Path, destination: &Path) -> Result<(), String> {
    copy_bundle(source, destination, &mut 0, &mut 0, 0)
}
fn copy_bundle(
    source: &Path,
    destination: &Path,
    total: &mut u64,
    count: &mut usize,
    depth: usize,
) -> Result<(), String> {
    if depth > 32 {
        return Err("Bundle exceeds 32 directory levels".into());
    }
    *count += 1;
    if *count > 4096 {
        return Err("Bundle exceeds 4096 entries".into());
    }
    let metadata = std::fs::symlink_metadata(source).map_err(|e| e.to_string())?;
    if metadata.file_type().is_symlink() {
        return Err("Bundle symlinks are not allowed".into());
    }
    if metadata.is_dir() {
        if depth != 0 {
            std::fs::create_dir(destination).map_err(|e| e.to_string())?;
        }
        for entry in std::fs::read_dir(source).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            copy_bundle(
                &entry.path(),
                &destination.join(entry.file_name()),
                total,
                count,
                depth + 1,
            )?;
        }
    } else if metadata.is_file() {
        use std::io::Read;
        // Bound the read itself, even if the source grows while importing.
        let mut bytes = Vec::new();
        std::fs::File::open(source)
            .map_err(|e| e.to_string())?
            .take(32 * 1024 * 1024 + 1 - *total)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        *total += bytes.len() as u64;
        if *total > 32 * 1024 * 1024 {
            return Err("Bundle exceeds 32 MiB".into());
        }
        std::fs::write(destination, bytes).map_err(|e| e.to_string())?;
    } else {
        return Err("Bundle contains a special file".into());
    }
    Ok(())
}
pub fn arguments(
    template: &Value,
    data: &Value,
    state: &octoscript_ui_l0::InstanceStore,
    key: &str,
    payload: &Value,
) -> Result<Value, String> {
    Ok(match template {
        Value::Object(o) if o.len() == 1 && o.contains_key("$data") => data
            .pointer(o["$data"].as_str().ok_or("Invalid data pointer")?)
            .cloned()
            .ok_or("Missing binding data")?,
        Value::Object(o) if o.len() == 1 && o.contains_key("$state") => state
            .get(key, o["$state"].as_str().ok_or("Invalid state field")?)
            .or_else(|| {
                state.get(
                    octoscript_ui_l0::CARD_STATE_KEY,
                    o["$state"].as_str().unwrap(),
                )
            })
            .cloned()
            .ok_or("Missing binding state")?,
        Value::Object(o) if o.len() == 1 && o.get("$value") == Some(&Value::Bool(true)) => {
            payload.clone()
        }
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| Ok((k.clone(), arguments(v, data, state, key, payload)?)))
                .collect::<Result<_, String>>()?,
        ),
        Value::Array(a) => Value::Array(
            a.iter()
                .map(|v| arguments(v, data, state, key, payload))
                .collect::<Result<_, _>>()?,
        ),
        value => value.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn developer_import_preserves_matrix_octos_and_rejects_retired_palpo() {
        let example = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("examples/miniapps/matrix-octos-script");
        let ordinary = Package::load(&example).unwrap();
        assert!(ordinary.manifest.capabilities.iter().any(|cap| cap.starts_with("matrix.")));
        let root = std::env::temp_dir().join(format!("rinx-palpo-import-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let _cleanup = Snapshot(root.clone());
        std::fs::write(root.join("main.splash"), "Label {text: \"Legacy\"}").unwrap();
        for (id, capabilities) in [
            ("im.palpo.operations", serde_json::json!(["storage"])),
            ("third.party", serde_json::json!(["palpo.projects.list"])),
        ] {
            std::fs::write(root.join("manifest.json"), serde_json::json!({
                "schema": 1, "id": id, "name": "Legacy", "version": "1.0.0",
                "integrity": {"bundle_blake3": ""}, "capabilities": capabilities
            }).to_string()).unwrap();
            let error = Package::load(&root).err().expect("retired Palpo import must fail");
            assert!(error.contains("Palpo"), "{error}");
        }
    }

    #[test]
    fn signed_hub_bundle_launches_from_a_verified_snapshot_only() {
        use rinx_miniapp_catalog::{VerifiedBundle, hub};
        let original =
            std::env::temp_dir().join(format!("rinx-signed-runtime-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&original).unwrap();
        let _cleanup = Snapshot(original.clone());
        std::fs::write(original.join("main.splash"), "Label{text: \"Signed app\"}").unwrap();
        std::fs::create_dir(original.join("assets")).unwrap();
        std::fs::write(original.join("assets/icon.png"), b"listing only").unwrap();
        let mut manifest = AppManifest::parse(r#"{"schema":1,"id":"signed-demo","name":"Signed demo","version":"1","integrity":{"bundle_blake3":""}}"#).unwrap();
        std::fs::write(
            original.join("manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        manifest.integrity.bundle_blake3 = octosense_app_contract::digest_dir(&original).unwrap();
        let publisher = hub::HubKey::generate();
        hub::sign_manifest(&publisher, &mut manifest, "demo-publisher").unwrap();
        std::fs::write(
            original.join("manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        assert!(
            Package::load(&original).is_err(),
            "Developer import must not confer catalog trust"
        );
        let verified = VerifiedBundle {
            root: original.clone(),
            manifest,
            publisher: "demo-publisher".into(),
            publisher_key: publisher.public_hex(),
        };
        let package = Package::load_verified(verified, &std::env::temp_dir()).unwrap();
        assert!(package.script);
        assert!(!package.needs_asset_origin());
        assert_ne!(package.root, original);
        #[cfg(unix)]
        assert!(package.stamps.is_some());
        let reply = PreparedPackage(Arc::new(package.clone()));
        assert_eq!(
            format!("{reply:?}"),
            r#"PreparedPackage { id: "signed-demo", version: "1", verified: true }"#
        );
        package.unchanged().unwrap();
        std::fs::write(original.join("main.splash"), "modified after admission").unwrap();
        assert!(package.unchanged().is_err());
        assert!(
            std::fs::read_to_string(package.root.join("main.splash"))
                .unwrap()
                .contains("Signed app")
        );
    }

    #[cfg(unix)]
    #[test]
    fn sweep_removes_only_old_unowned_snapshot_directories() {
        use std::fs;
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let stale = dir.join("rinx-miniapp-stale");
        let fresh = dir.join("rinx-miniapp-fresh");
        let other = dir.join("other");
        let active = dir.join("rinx-miniapp-active");
        let link = dir.join("rinx-miniapp-link");
        let file = dir.join("rinx-miniapp-file");
        let old = std::time::SystemTime::now() - Duration::from_secs(48 * 3600);
        fs::create_dir(&fresh).unwrap();
        for path in [&stale, &other, &active] {
            fs::create_dir(path).unwrap();
            fs::File::open(path).unwrap().set_modified(old).unwrap();
        }
        let _owner = Snapshot::new(active.clone());
        fs::File::create(&file).unwrap().set_modified(old).unwrap();
        std::os::unix::fs::symlink(&other, &link).unwrap();
        sweep_stale_snapshots(dir, Duration::from_secs(24 * 3600));
        assert!(!stale.exists());
        assert!(fresh.is_dir() && active.is_dir() && other.is_dir());
        assert!(link.is_symlink() && file.is_file());
    }

    #[test]
    fn developer_import_refuses_github_provenance_bundle() {
        let root = std::env::temp_dir().join(format!("rinx-gh-import-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let _cleanup = Snapshot(root.clone());
        std::fs::write(root.join("main.splash"), "Label {text: \"Forged hub app\"}").unwrap();
        let digest = octosense_app_contract::digest_dir(&root).unwrap();
        let commit = "a".repeat(40);
        for attestation in [
            None,
            Some(serde_json::json!({"mediaType": "application/vnd.dev.sigstore.bundle.v0.3+json"})),
        ] {
            let mut github = serde_json::json!({
                "repository": "example/forged",
                "repository_id": "12345",
                "owner_id": "67890",
                "workflow": ".github/workflows/publish-app.yml",
                "tag": "v1.0.0",
                "commit": commit,
            });
            if let Some(proof) = attestation {
                github["attestation"] = proof;
            }
            std::fs::write(
                root.join("manifest.json"),
                serde_json::json!({
                    "schema": 1,
                    "id": "io.github.example.forged",
                    "name": "Forged",
                    "version": "1.0.0",
                    "requires": ["publisher-github-v1"],
                    "integrity": {
                        "bundle_blake3": digest,
                        "github": github
                    }
                })
                .to_string(),
            )
            .unwrap();
            assert!(
                Package::load(&root).is_err(),
                "Developer import must fail closed on publisher-github-v1 bundles"
            );
        }
    }

    #[test]
    fn embedded_scripts_borrow_verified_bytes_without_creating_a_snapshot() {
        let root = std::env::temp_dir().join(format!("rinx-memory-{}", uuid::Uuid::new_v4()));
        for id in [octosense_app_contract::hagency::APP_ID, crate::system_apps::SPACE_PULSE_ID] {
            let app = crate::system_apps::get(id).unwrap();
            let package = Package::load_builtin(id, &root).unwrap();
            assert!(!package.has_bundle_assets());
            assert!(!root.exists());
            let script = app.files.iter().find(|file| file.path == "main.splash").unwrap();
            assert_eq!(package.source.as_ptr(), script.bytes.as_ptr());
            package.unchanged().unwrap();
            let mut changed = app.clone();
            changed.files.retain(|file| file.path != "main.splash");
            assert!(verify_embedded(&changed).is_err());
        }
        assert!(crate::system_apps::get(crate::system_apps::ARTICLE_ID).unwrap().has_bundle_assets());
    }

    #[test]
    fn embedded_builtin_digest_verification_is_cached_across_opens() {
        // Use a dedicated `'static` PackedApp instance so parallel unit tests
        // loading `SPACE_PULSE_ID` cannot race on its cache entry or counter.
        static ISOLATED_APP: LazyLock<crate::system_apps::PackedApp> = LazyLock::new(|| {
            crate::system_apps::get(crate::system_apps::SPACE_PULSE_ID)
                .unwrap()
                .clone()
        });
        let isolated_ref: &'static crate::system_apps::PackedApp = &ISOLATED_APP;
        let isolated_key = (isolated_ref as *const crate::system_apps::PackedApp) as usize;
        VERIFIED_EMBEDDED_APPS.lock().unwrap().remove(&isolated_key);
        EMBEDDED_HASH_COUNTS_BY_PTR.lock().unwrap().remove(&isolated_key);

        verify_embedded_static(isolated_ref).unwrap();
        let after_first = EMBEDDED_HASH_COUNTS_BY_PTR
            .lock()
            .unwrap()
            .get(&isolated_key)
            .copied()
            .unwrap_or(0);
        assert_eq!(after_first, 1, "first open must hash the static embedded bundle once");

        verify_embedded_static(isolated_ref).unwrap();
        let after_second = EMBEDDED_HASH_COUNTS_BY_PTR
            .lock()
            .unwrap()
            .get(&isolated_key)
            .copied()
            .unwrap_or(0);
        assert_eq!(after_second, 1, "subsequent opens must hit the static verification cache");

        let root = std::env::temp_dir().join(format!("rinx-embed-cache-{}", uuid::Uuid::new_v4()));
        let id = crate::system_apps::SPACE_PULSE_ID;
        let first = Package::load_builtin(id, &root).unwrap();
        let second = Package::load_builtin(id, &root).unwrap();
        assert_eq!(first.source.as_ptr(), second.source.as_ptr());

        // Non-static mutated copies still run full verification and fail admission.
        let mut tampered = isolated_ref.clone();
        tampered.files.retain(|file| file.path != "main.splash");
        assert!(verify_embedded(&tampered).is_err());
    }

    #[test]
    fn built_in_script_owns_its_snapshot_and_rechecks_content_and_manifest() {
        let root = std::env::temp_dir().join(format!("rinx-builtin-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let _cleanup = Snapshot(root.clone());
        let bundle = root.join("apps/demo/bundle");
        std::fs::create_dir_all(&bundle).unwrap();
        std::fs::write(root.join("system-apps.json"), serde_json::json!({
            "schema": 1, "source": "apps", "repository": "https://github.com/hagency-org/Rinx",
            "apps": [{"directory": "demo"}]
        }).to_string()).unwrap();
        std::fs::write(bundle.join("manifest.json"), serde_json::json!({
            "schema": 1, "id": "test.embedded", "name": "Embedded", "version": "1.0.0",
            "integrity": {"bundle_blake3": ""}, "capabilities": ["matrix.profile"]
        }).to_string()).unwrap();
        let script = "Label {text: \"Embedded\"}";
        std::fs::write(bundle.join("main.splash"), script).unwrap();
        let app = Box::leak(Box::new(rinx_system_apps::pack(&root).unwrap().apps.remove(0)));
        let extracted = root.join("extracted");
        app.materialize(&extracted).unwrap();
        let package = Package::load_inner(&extracted, &root.join("snapshots"), Some(app), None).unwrap();
        // The extraction is disposable; review/run owns the frozen snapshot.
        std::fs::remove_dir_all(&extracted).unwrap();
        assert_eq!(package.builtin_id(), Some("test.embedded"));
        assert!(package.script);
        package.unchanged().unwrap();
        std::fs::write(package.root.join("main.splash"), "modified").unwrap();
        assert!(package.unchanged().is_err());
        std::fs::write(package.root.join("main.splash"), script).unwrap();
        package.unchanged().unwrap();
        let manifest = std::fs::read(package.root.join("manifest.json")).unwrap();
        let mut changed: Value = serde_json::from_slice(&manifest).unwrap();
        changed["capabilities"] = serde_json::json!(["matrix.send_message"]);
        std::fs::write(package.root.join("manifest.json"), changed.to_string()).unwrap();
        assert!(package.unchanged().is_err());
    }

    #[test]
    fn local_import_cannot_impersonate_the_built_in_native_editor() {
        let root = std::env::temp_dir().join(format!("rinx-reserved-id-{}", uuid::Uuid::new_v4()));
        crate::system_apps::get(crate::system_apps::ARTICLE_ID).unwrap().materialize(&root).unwrap();
        let result = Package::load(&root);
        assert!(matches!(result, Err(e) if e.contains("built-in catalog")));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn script_bundle_uses_the_shared_entry_and_frozen_assets() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/miniapps/matrix-octos-script");
        let package = Package::load(&path).unwrap();
        assert!(package.script);
        assert!(package.source.contains("host.request(\"matrix.profile\""));
        assert!(package.bindings.events.is_empty());
        std::fs::write(
            package.root.join("main.splash"),
            "Image{src: http_resource(\"{{assets}}/icon.png\")}",
        )
        .unwrap();
        let rendered = package.resolved_script_source(Some("http://127.0.0.1:1234/"));
        assert_eq!(rendered, package.source);
        #[cfg(unix)]
        assert!(package.unchanged().is_err());
        assert!(Package::load(&package.root).is_err());
    }

    #[test]
    fn asset_detection_matches_script_placeholders_and_card_rewrites() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/miniapps/matrix-octos-script");
        let mut package = Package::load(&path).unwrap();
        package.source = r#"Image{src: http_resource("{{assets}}/icon.png")}"#.into();
        assert!(package.needs_asset_origin());
        assert!(matches!(package.resolved_script_source(None), std::borrow::Cow::Borrowed(_)));
        assert_eq!(
            package.resolved_script_source(Some("http://127.0.0.1:1234/")),
            "Image{src: http_resource(\"http://127.0.0.1:1234/icon.png\")}"
        );
        package.script = false;
        for image in ["x.svg", "/x.png", "x.webp", "x.jpg", "https://a/x.png", "x.jpeg", "x.SVG", "x"] {
            package.data = serde_json::json!({"items": [null, 1, {"image": image}]});
            let mut rewritten = package.data.clone();
            octosense_app_contract::rewrite_assets(&mut rewritten, "http://127.0.0.1:1234/");
            assert_eq!(package.needs_asset_origin(), package.data != rewritten, "{image}");
        }
    }
    #[test]
    fn service_results_realize_as_declared_record_state() {
        let source = r#"state result {shape: record}
view root Surface { TextBody(text: result.data.display_name) }
"#;
        let report = octoscript_ui_l0::realize(
            source,
            &serde_json::json!({"result":{"data":{"display_name":"Alice"}}}),
            Default::default(),
        );
        let root = report.complete_root().unwrap();
        assert!(format!("{root:?}").contains("Alice"));
    }
    #[test]
    fn sample_bundle_uses_the_shared_renderer_and_updates_state() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/miniapps/matrix-octos");
        let package = Package::load(&path).unwrap();
        let mut state = octoscript_ui_l0::InstanceStore::default();
        let prepared = octoscript_makepad::l0::prepare_with_state(
            &package.source,
            &package.data,
            &state,
            &path.join("kit"),
        )
        .unwrap();
        let ui = octoscript_makepad::to_makepad_l0_ui(&prepared.tree);
        assert!(ui.contains("Matrix + Octos"));
        assert!(ui.contains("on_change"));
        assert!(octoscript_ui_l0::dispatch_with_data(
            &package.source,
            &mut state,
            octoscript_ui_l0::CARD_STATE_KEY,
            "typing",
            Some(&Value::String("hello".into())),
            &package.data
        ));
        let call = &package.bindings.events["ask"];
        assert_eq!(
            arguments(
                &call.args,
                &package.data,
                &state,
                octoscript_ui_l0::CARD_STATE_KEY,
                &Value::Null
            )
            .unwrap()["text"],
            "hello"
        );
    }
    #[test]
    fn imported_bytes_are_frozen_and_admission_rejects_tampering() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/miniapps/matrix-octos");
        let imported = Package::load(&source).unwrap();
        // An independently admitted copy owns its bytes even if its source
        // folder is edited after review.
        let frozen = Package::load(&imported.root).unwrap();
        std::fs::write(imported.root.join("page.card"), "changed after review").unwrap();
        assert!(frozen.source.contains("Matrix + Octos"));
        assert!(frozen.unchanged().is_err());
        assert!(Package::load(&imported.root).is_err());
    }

    #[test]
    fn binding_arguments_are_data_not_identity() {
        let template = serde_json::json!({"body":{"$value":true},"room_id":{"$data":"/room"}});
        let data = serde_json::json!({"room":"!allowed:example.org"});
        let args = arguments(
            &template,
            &data,
            &Default::default(),
            "root",
            &Value::String("hello".into()),
        )
        .unwrap();
        assert_eq!(
            args,
            serde_json::json!({"body":"hello","room_id":"!allowed:example.org"})
        );
        assert!(
            arguments(
                &serde_json::json!({"$data":"/missing"}),
                &data,
                &Default::default(),
                "root",
                &Value::Null
            )
            .is_err()
        );
    }
}
