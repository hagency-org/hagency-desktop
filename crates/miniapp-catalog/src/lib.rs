//! Rinx's mini-app library: App Hub's signed catalog read by Rinx's own
//! client ([`hub`]), under the app contract (`octosense-app-contract` 1.x,
//! OctoSense ADR 0005). No new publication format or keys: the catalog,
//! packs and anchor are App Hub's; the code that reads them is Rinx's, so
//! an App Hub change does not force a Rinx release.
pub mod hub;
use hub::{Entry, Store};
use octosense_app_contract::{AppManifest, HostLimits};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs,
    io::Write,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};

pub const HUB_URL: &str = "https://apphub.hagency.org/";
/// Production mirrors, in request order (including the primary).
pub const HUB_FALLBACK_URLS: &[&str] = &[
    HUB_URL,
    "https://hagency-org.github.io/hagency-app-hub/",
    "https://raw.githubusercontent.com/hagency-org/hagency-app-hub/main/",
];
pub const HUB_ANCHOR: &str = "6000284a069ba7cada2925094074e8e0baae07e25d1b7fc31f396c993f363e11";
pub const ARTICLE_ID: &str = "rinx.article-editor";
pub const SPACE_PULSE_ID: &str = "space-pulse-dashboard";
const MAX_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Channel {
    LegacyEd25519,
    GithubV2,
}

impl Channel {
    fn cache_file(self) -> &'static str {
        match self {
            Self::LegacyEd25519 => "catalog.json",
            Self::GithubV2 => "catalog-v2.json",
        }
    }
}

// Preserve the reason at the point of failure instead of matching error text.
enum MirrorError {
    Unavailable(String),
    Rejected(String),
}

impl From<String> for MirrorError {
    fn from(error: String) -> Self {
        Self::Unavailable(error)
    }
}

impl MirrorError {
    fn message(self) -> String {
        match self {
            Self::Unavailable(message) | Self::Rejected(message) => message,
        }
    }
}

#[derive(Clone)]
pub enum Source {
    /// Explicitly single-origin, even when set to the production URL.
    Remote(String),
    Mirrors(Vec<String>),
    Directory(PathBuf),
}
impl Source {
    pub fn default_remote() -> Self {
        Self::Mirrors(HUB_FALLBACK_URLS.iter().map(|url| (*url).into()).collect())
    }

    fn connect(self) -> SourceSession {
        let bases = match &self {
            Self::Remote(base) => std::slice::from_ref(base),
            Self::Mirrors(bases) => bases.as_slice(),
            Self::Directory(_) => &[],
        };
        SourceSession {
            remotes: bases.iter().map(|base| hub::Remote::new(base)).collect(),
            config: self,
            preferred: Mutex::new(None),
        }
    }
}

/// Each client owns its validators and mirror choice. Never share catalog
/// bodies across accounts, or hold the preference lock over network I/O.
struct SourceSession {
    config: Source,
    remotes: Vec<hub::Remote>,
    preferred: Mutex<Option<(usize, Instant)>>,
}

impl SourceSession {
    fn try_remote<T>(
        &self,
        mut fetch: impl FnMut(&hub::Remote) -> Result<T, MirrorError>,
    ) -> Result<T, String> {
        let preferred = self
            .preferred
            .lock()
            .ok()
            .and_then(|entry| *entry)
            .filter(|(_, at)| at.elapsed() < Duration::from_secs(300))
            .map(|(index, _)| index);
        let others = (0..self.remotes.len()).filter(|index| Some(*index) != preferred);
        let mut primary_error = None;
        let mut rejection = None;
        for index in preferred.into_iter().chain(others) {
            match fetch(&self.remotes[index]) {
                Ok(value) => {
                    if let Ok(mut entry) = self.preferred.lock() {
                        *entry = Some((index, Instant::now()));
                    }
                    return Ok(value);
                }
                Err(MirrorError::Unavailable(error)) => {
                    if index == 0 {
                        primary_error = Some(error);
                    }
                }
                Err(MirrorError::Rejected(error)) => {
                    rejection.get_or_insert(error);
                }
            }
        }
        Err(rejection
            .or(primary_error)
            .unwrap_or_else(|| "No App Hub sources configured".into()))
    }

    fn catalog(
        &self,
        channel: Channel,
        mut accept: impl FnMut(&str) -> Result<(), String>,
    ) -> Result<(), String> {
        if let Source::Directory(root) = &self.config {
            return accept(&fs::read_to_string(root.join(channel.cache_file())).map_err(err)?);
        }
        // A mirror may be stale or serve HTML with HTTP 200. Apply the same
        // authentication and history checks before accepting any candidate.
        self.try_remote(|remote| {
            let json = match channel {
                Channel::LegacyEd25519 => remote.catalog()?,
                Channel::GithubV2 => remote.github_catalog()?,
            };
            accept(&json).map_err(|error| {
                // Only inspect failed documents. HTML and generic JSON error
                // responses from a mirror should not outrank a real refusal.
                #[derive(Deserialize)]
                struct CatalogHeader {
                    schema: u32,
                }
                if serde_json::from_str::<CatalogHeader>(&json)
                    .is_ok_and(|header| matches!(header.schema, 1 | 2))
                {
                    MirrorError::Rejected(error)
                } else {
                    MirrorError::Unavailable("App Hub did not return a JSON catalog".into())
                }
            })
        })
    }

    fn stage(&self, root: &Path, entry: &Entry) -> Result<Scratch, String> {
        let artifact = &entry.artifact;
        relative(artifact)?;
        // A mirror can serve syntactically valid JSON with damaged files.
        // Give every candidate a fresh directory and verify against the same
        // approved entry before letting it end the search.
        let stage = |pack: hub::Pack| -> Result<Scratch, MirrorError> {
            validate_pack(&pack)?;
            let work = Scratch::new(root)?;
            let staged = work.0.join("download");
            hub::unpack(&pack, &staged)?;
            let verified = VerifiedBundle {
                root: staged.clone(),
                manifest: entry.manifest.clone(),
                publisher: entry.publisher.clone(),
                publisher_key: entry.publisher_key.clone(),
            };
            verified.verify(&staged).map_err(MirrorError::Rejected)?;
            Ok(work)
        };
        match &self.config {
            Source::Remote(_) | Source::Mirrors(_) => {
                self.try_remote(|remote| stage(remote.pack(artifact)?))
            }
            Source::Directory(root) => {
                let path = root.join(format!("{artifact}.pack.json"));
                if fs::metadata(&path).map_err(err)?.len() > (MAX_BYTES * 2) as u64 {
                    return Err("Bundle download is too large".into());
                }
                let pack = serde_json::from_slice(&fs::read(path).map_err(err)?).map_err(err)?;
                stage(pack).map_err(MirrorError::message)
            }
        }
    }

    fn icon_target(&self, root: &Path, entry: &Entry, asset: &str) -> Option<(PathBuf, String)> {
        relative(&entry.artifact).ok()?;
        relative(asset).ok()?;
        let path = format!("{}/{asset}", entry.artifact);
        let base = match &self.config {
            Source::Directory(dir) => return Some((dir.join(&path), path)),
            Source::Remote(base) => base,
            Source::Mirrors(bases) => bases.first()?,
        };
        let digest = &entry.manifest.integrity.bundle_blake3;
        let key = hex::encode(Sha256::digest(format!("{base}\0{digest}\0{path}")));
        Some((root.join(".icons").join(key), path))
    }

    fn cache_icon(&self, file: &Path, path: &str, deadline: Instant) -> bool {
        if file.is_file() || Instant::now() >= deadline {
            return false;
        }
        let bytes = self.try_remote(|remote| {
            remote
                .icon(path, deadline)
                .map_err(MirrorError::Unavailable)
        });
        bytes.is_ok_and(|bytes| Instant::now() < deadline && atomic_write(file, &bytes).is_ok())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Available,
    Installed,
    Update,
    Unavailable(String),
}
#[derive(Clone, Debug)]
pub struct App {
    pub id: String,
    pub name: String,
    pub version: String,
    pub subtitle: String,
    pub description: String,
    pub publisher: String,
    pub repository: String,
    pub permissions: Vec<String>,
    /// The verified manifest requests at least one Matrix conversation service.
    pub needs_conversation_grant: bool,
    pub icon: Option<String>,
    pub status: Status,
    pub installed: bool,
    pub consent: String,
}
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub apps: Vec<App>,
    pub recent: Vec<String>,
    pub warning: Option<String>,
    pub verified: bool,
}
/// An install/open approval binds all reviewed metadata, including permissions,
/// publisher key and artifact, not only an app id or version number.
#[derive(Clone, Debug)]
pub struct Consent {
    pub id: String,
    pub entry: String,
}
#[derive(Clone, Debug)]
pub struct VerifiedBundle {
    pub root: PathBuf,
    pub manifest: AppManifest,
    pub publisher: String,
    pub publisher_key: String,
}
impl VerifiedBundle {
    /// Also call this on the frozen runtime snapshot: never rely on a path
    /// having been verified before another process could have changed it.
    pub fn verify(&self, root: &Path) -> Result<(), String> {
        let local =
            AppManifest::parse(&fs::read_to_string(root.join("manifest.json")).map_err(err)?)?;
        if serde_json::to_value(&local).map_err(err)?
            != serde_json::to_value(&self.manifest).map_err(err)?
        {
            return Err("Installed manifest differs from the verified catalog".into());
        }
        let keys = if self.publisher_key.is_empty() {
            hub::PublisherKeys::new()
        } else {
            hub::PublisherKeys::new().with(&self.publisher, &self.publisher_key)
        };
        octosense_app_contract::admit_digest(
            &local,
            &octosense_app_contract::digest_dir(root)?,
            &keys,
        )
    }
}

/// Retired Palpo administration is not a MiniApps service. Matrix and
/// generic network capabilities are independent and remain supported.
pub fn is_retired_palpo(manifest: &AppManifest) -> bool {
    manifest.id == "im.palpo.operations"
        || manifest
            .capabilities
            .iter()
            .any(|cap| cap.starts_with("palpo."))
}

pub fn admit_application(manifest: &AppManifest) -> Result<(), String> {
    if is_retired_palpo(manifest) || manifest.capabilities.iter().any(|c| octosense_app_contract::hagency::SERVICES.contains(&c.as_str())) {
        return Err("Palpo administration mini-apps are no longer supported".into());
    }
    Ok(())
}

/// The host calls this only after verifying the frozen built-in bytes against
/// its compiled catalog. Downloaded/imported bundles never enter this path.
pub fn admit_builtin_management(manifest: &AppManifest, expected_digest: &str) -> Result<(), String> {
    use octosense_app_contract::hagency;
    if manifest.id != hagency::APP_ID
        || !manifest.requires.iter().any(|f| f == hagency::FEATURE)
        || manifest.integrity.bundle_blake3 != expected_digest
        || expected_digest.len() != 64
        || !expected_digest.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || manifest.capabilities.iter().any(|cap| cap != "storage" && !hagency::SERVICES.contains(&cap.as_str())) {
        return Err("This bundle is not the verified Hagency management application".into());
    }
    Ok(())
}

/// Only capability families the Rinx runtime actually implements are offered.
/// Unknown/new Hub capabilities leave a visible unavailable listing.
pub fn compatible(
    manifest: &AppManifest,
    platform: &str,
    entry: Option<&Entry>,
) -> Result<(), String> {
    AppManifest::parse(&serde_json::to_string(manifest).map_err(err)?)?;
    admit_application(manifest)?;
    if manifest.id.starts_with("os.") || manifest.id == ARTICLE_ID || manifest.id == SPACE_PULSE_ID {
        return Err("This app ships with its host and cannot be installed from the Hub".into());
    }
    if manifest.agent.is_some() {
        return Err(
            "This app requires a Hub agent profile; Rinx provides explicit Octos services".into(),
        );
    }
    for feature in &manifest.requires {
        if feature != "publisher-github-v1" {
            return Err(format!("Rinx does not yet support the {feature} feature"));
        }
    }
    if !manifest.components.is_empty() {
        return Err("Rinx does not yet support shared WebAssembly components".into());
    }
    manifest.check_host_apis(&std::collections::BTreeMap::new())?;
    if let Some(entry) = entry
        && let Some(about) = entry.about()?
        && !about.platforms.iter().any(|p| p == platform)
    {
        return Err(format!("The publisher has not listed {platform} support"));
    }
    octosense_app_contract::policy::resolve(manifest, &HostLimits::default())?;
    for cap in &manifest.capabilities {
        if !matches!(cap.as_str(), "storage" | "net" | "images" | "clipboard")
            && !cap.starts_with("matrix.")
            && !cap.starts_with("octos.")
        {
            return Err(format!("Rinx does not yet provide the {cap} service"));
        }
    }
    Ok(())
}

#[derive(Default, Serialize, Deserialize)]
struct History {
    recent: Vec<String>,
}
pub struct Client {
    root: PathBuf,
    source: Arc<SourceSession>,
    last_refresh: Option<Instant>,
    channel: Channel,
    platform: String,
    store: Store,
    history: History,
    warning: Option<String>,
    durable: bool,
    _lock: fs::File,
}
impl Client {
    pub fn production(root: PathBuf, platform: &str) -> Result<Self, String> {
        Self::new_github(root, Source::default_remote(), platform)
    }
    /// Legacy Ed25519 catalog channel (`catalog.json`), retained for tests.
    pub fn new(
        root: PathBuf,
        source: Source,
        anchor: String,
        platform: &str,
    ) -> Result<Self, String> {
        Self::open_channel(root, source, anchor, platform, Channel::LegacyEd25519)
    }
    /// GitHub-attested v2 catalog channel (`catalog-v2.json`). Strictly
    /// isolated from legacy `catalog.json` caches and never falls back.
    pub fn new_github(root: PathBuf, source: Source, platform: &str) -> Result<Self, String> {
        Self::open_channel(root, source, String::new(), platform, Channel::GithubV2)
    }
    /// One serial worker owns a library; a file lock excludes other processes.
    fn open_channel(
        root: PathBuf,
        source: Source,
        anchor: String,
        platform: &str,
        channel: Channel,
    ) -> Result<Self, String> {
        fs::create_dir_all(&root).map_err(err)?;
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join(".lock"))
            .map_err(err)?;
        lock.try_lock()
            .map_err(|_| "Another Rinx window is using this app library".to_string())?;
        recover(&root)?;
        let history = fs::read(root.join("recent.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let store = Self::make_store(&anchor, &root, channel);
        let mut client = Self {
            store,
            root,
            source: Arc::new(source.connect()),
            last_refresh: None,
            channel,
            platform: platform.into(),
            history,
            warning: None,
            durable: true,
            _lock: lock,
        };
        match fs::read_to_string(client.cache_path()) {
            Ok(json) => {
                // Loading from the local cache must not rewrite/fsync the identical file on read.
                if let Err(error) = client.accept(&json) {
                    client.warning = Some(error);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => client.warning = Some(e.to_string()),
        }
        Ok(client)
    }
    /// Appends `id` to `recent.json` under `root` without opening, parsing, or
    /// Sigstore-verifying the catalog cache.
    pub fn record_recent_only(root: impl AsRef<Path>, id: &str) -> Result<(), String> {
        valid_id(id)?;
        let root = root.as_ref();
        fs::create_dir_all(root).map_err(err)?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .open(root.join(".lock"))
            .map_err(err)?;
        lock.try_lock()
            .map_err(|_| "Another Rinx window is using this app library".to_string())?;
        let mut history: History = fs::read(root.join("recent.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        history.recent.retain(|known| known != id);
        history.recent.insert(0, id.into());
        history.recent.truncate(24);
        atomic_write(
            &root.join("recent.json"),
            &serde_json::to_vec(&history).map_err(err)?,
        )
    }
    fn make_store(anchor: &str, root: &Path, channel: Channel) -> Store {
        let store = Store::new(anchor, root, HostLimits::default());
        match channel {
            Channel::LegacyEd25519 => store,
            Channel::GithubV2 => store.with_github_catalog(),
        }
    }
    fn cache_path(&self) -> PathBuf {
        self.root.join(self.channel.cache_file())
    }
    /// Returns whether the verified catalog changed.
    fn accept(&mut self, json: &str) -> Result<bool, String> {
        if self.store.catalog_json() == Some(json) {
            return Ok(false);
        }
        let mut next = self.store.clone();
        next.accept_catalog(json)?;
        let catalog = next.catalog().unwrap();
        for entry in &catalog.entries {
            valid_id(entry.app_id())?;
            relative(&entry.artifact)?;
        }
        self.store = next;
        Ok(true)
    }
    fn refresh_catalog(&mut self) {
        self.warning = self.refresh_required().err().map(|e| {
            format!("Could not refresh App Hub. Using verified local information if available. {e}")
        });
    }

    /// Refresh the verified catalog without waiting for any remote artwork.
    pub fn refresh_catalog_only(&mut self) -> Snapshot {
        self.refresh_catalog();
        self.snapshot()
    }

    pub fn refresh(&mut self) -> Snapshot {
        self.refresh_catalog();
        if self.warning.is_none() {
            self.warm_icons(Instant::now() + Duration::from_secs(5));
        }
        self.snapshot()
    }

    /// Cache missing artwork for the latest offered releases. All workers
    /// share the caller's deadline and finish before returning.
    pub fn warm_icons(&self, deadline: Instant) -> bool {
        self.icon_warmer().is_some_and(|warm| warm(deadline))
    }

    /// Prepare a detached concurrent icon-warming job that shares this client's
    /// mirror session and writes only into `<root>/.icons/`. Returns `None` when
    /// the source is local or all offered icons are already cached.
    pub fn icon_warmer(&self) -> Option<impl FnOnce(Instant) -> bool + Send + 'static> {
        if self.source.remotes.is_empty() {
            return None;
        }
        let catalog = self.store.catalog()?;
        let mut seen = HashSet::new();
        let mut jobs = Vec::new();
        for entry in catalog.entries.iter().rev() {
            if !seen.insert(entry.app_id())
                || !entry.status.is_offered()
                || is_retired_palpo(&entry.manifest)
            {
                continue;
            }
            let Some(asset) = entry.about().ok().flatten().and_then(|about| about.icon) else {
                continue;
            };
            let Some((file, path)) = self.source.icon_target(&self.root, entry, &asset) else {
                continue;
            };
            if file.is_file()
                || (self
                    .store
                    .install_dir(entry.app_id())
                    .join(&asset)
                    .is_file()
                    && self.store.installed_version(entry.app_id()).as_deref()
                        == Some(entry.version()))
            {
                continue;
            }
            jobs.push((file, path));
        }
        if jobs.is_empty() {
            return None;
        }
        let icons_dir = self.root.join(".icons");
        let source = Arc::clone(&self.source);
        Some(move |deadline: Instant| {
            if Instant::now() >= deadline || fs::create_dir_all(&icons_dir).is_err() {
                return false;
            }
            let workers = jobs.len().min(4);
            let jobs = Mutex::new(jobs.into_iter());
            let added = AtomicBool::new(false);
            std::thread::scope(|scope| {
                for _ in 0..workers {
                    scope.spawn(|| {
                        while Instant::now() < deadline {
                            let Some((file, path)) = jobs.lock().unwrap().next() else {
                                break;
                            };
                            if source.cache_icon(&file, &path, deadline) {
                                added.store(true, Ordering::Relaxed);
                            }
                        }
                    });
                }
            });
            added.into_inner()
        })
    }

    fn refresh_required(&mut self) -> Result<(), String> {
        self.last_refresh = None;
        self.source.clone().catalog(self.channel, |json| {
            if self.accept(json)? {
                self.durable = false;
            }
            Ok(())
        })?;
        // A local write failure is independent of the mirror. Keep verified
        // withdrawals in memory and retry persistence even on identical bytes.
        if !self.durable {
            let json = self.store.catalog_json().unwrap();
            atomic_write(&self.cache_path(), json.as_bytes())?;
            self.durable = true;
        }
        self.last_refresh = Some(Instant::now());
        Ok(())
    }
    pub fn snapshot(&self) -> Snapshot {
        let freshness = self.store.installs_allowed(&hub::today());
        let mut apps: Vec<App> = self
            .store
            .listings()
            .into_iter()
            .filter(|listing| {
                self.store
                    .entry(&listing.app_id)
                    .is_some_and(|entry| !is_retired_palpo(&entry.manifest))
            })
            .map(|listing| {
                let entry = self.store.entry(&listing.app_id).unwrap();
                let installed_version = self.store.installed_version(&listing.app_id);
                let installed = installed_version.is_some();
                let status = if let hub::Status::Withdrawn(reason) = &entry.status {
                    Status::Unavailable(format!("Withdrawn: {reason}"))
                } else if let Err(e) = compatible(&entry.manifest, &self.platform, Some(entry)) {
                    Status::Unavailable(e)
                } else if installed_version.as_deref() == Some(entry.version()) {
                    Status::Installed
                } else if !self.durable {
                    Status::Unavailable("The verified catalog could not be saved".into())
                } else if let Err(e) = &freshness {
                    Status::Unavailable(e.clone())
                } else if installed {
                    Status::Update
                } else {
                    Status::Available
                };
                let about = listing.about.as_ref();
                let icon = about.and_then(|a| a.icon.as_deref()).and_then(|asset| {
                    relative(asset).ok()?;
                    let local = self.store.install_dir(&listing.app_id).join(asset);
                    if matches!(status, Status::Installed) && local.is_file() {
                        Some(local.to_string_lossy().into_owned())
                    } else {
                        let (file, _) = self.source.icon_target(&self.root, entry, asset)?;
                        file.is_file().then(|| file.to_string_lossy().into_owned())
                    }
                });
                App {
                    id: listing.app_id,
                    name: listing.name,
                    version: listing.version,
                    subtitle: about.map(|a| a.subtitle.clone()).unwrap_or_default(),
                    description: about.map(|a| a.description.clone()).unwrap_or_default(),
                    publisher: about
                        .map(|a| a.publisher.name.clone())
                        .unwrap_or(listing.publisher),
                    repository: entry.source.repository.clone(),
                    permissions: listing.permissions,
                    needs_conversation_grant: entry
                        .manifest
                        .capabilities
                        .iter()
                        .any(|cap| cap.starts_with("matrix.")),
                    icon,
                    status,
                    installed,
                    consent: serde_json::to_string(entry).unwrap(),
                }
            })
            .collect();
        // A withdrawn/removed catalog entry must not strand an installation:
        // retain a disabled, removable library row without granting execution.
        if let Ok(entries) = fs::read_dir(&self.root) {
            for entry in entries.flatten() {
                let id = entry.file_name().to_string_lossy().into_owned();
                if valid_id(&id).is_err() || apps.iter().any(|a| a.id == id) {
                    continue;
                }
                let Some(manifest) = fs::read_to_string(entry.path().join("bundle/manifest.json"))
                    .ok()
                    .and_then(|s| AppManifest::parse(&s).ok())
                else {
                    continue;
                };
                if is_retired_palpo(&manifest) {
                    continue;
                }
                apps.push(App {
                    id,
                    name: manifest.name,
                    version: manifest.version,
                    subtitle: "Installed on this device".into(),
                    description: String::new(),
                    publisher: String::new(),
                    repository: String::new(),
                    permissions: vec![],
                    needs_conversation_grant: false,
                    icon: None,
                    status: Status::Unavailable(
                        "This app is not offered by the verified catalog".into(),
                    ),
                    installed: true,
                    consent: String::new(),
                });
            }
        }
        let recent = self
            .history
            .recent
            .iter()
            .filter(|id| {
                *id == ARTICLE_ID
                    || *id == SPACE_PULSE_ID
                    || apps.iter().any(|app| &app.id == *id)
            })
            .cloned()
            .collect();
        Snapshot {
            apps,
            recent,
            warning: self.warning.clone(),
            verified: self.store.catalog().is_some(),
        }
    }
    fn consent_entry(&self, consent: &Consent) -> Result<&Entry, String> {
        valid_id(&consent.id)?;
        let entry = self
            .store
            .entry(&consent.id)
            .ok_or("This app is no longer in the catalog")?;
        if !entry.status.is_offered() {
            return Err("This app was withdrawn".into());
        }
        if serde_json::to_string(entry).map_err(err)? != consent.entry {
            return Err("App details changed. Review its permissions again".into());
        }
        compatible(&entry.manifest, &self.platform, Some(entry))?;
        Ok(entry)
    }
    /// Launch the exact approved version, keeping the installed path offline.
    /// A failed verification of that installation must never trigger a silent repair.
    pub fn launch(&mut self, consent: &Consent) -> Result<VerifiedBundle, String> {
        if self.store.catalog().is_some() {
            let entry = self.consent_entry(consent)?;
            if self.store.installed_version(&consent.id).as_deref() == Some(entry.version()) {
                return self.open(consent);
            }
        }
        self.install(consent)?;
        self.open(consent)
    }

    pub fn install(&mut self, consent: &Consent) -> Result<Snapshot, String> {
        // Local sources may change synchronously. For a recent remote
        // refresh, omit only the preflight; always recheck after staging.
        let recent = !self.source.remotes.is_empty()
            && self.store.catalog().is_some()
            && self.durable
            && self
                .last_refresh
                .is_some_and(|at| at.elapsed() < Duration::from_secs(15));
        if !recent {
            self.refresh_required()?;
        }
        self.store.installs_allowed(&hub::today())?;
        let work = self
            .source
            .stage(&self.root, self.consent_entry(consent)?)?;
        let staged = work.0.join("download");
        self.refresh_required()?;
        self.consent_entry(consent)?;
        // The shared installer writes into an isolated staging root while
        // preserving the verified catalog and trust mode. A failed validation
        // or copy must never delete the last working installed version.
        let prepared = self.store.for_install_root(&work.0.join("verified"));
        prepared.install_staged(
            &consent.id,
            &staged,
            &self.store.publisher_keys(),
            &hub::today(),
        )?;
        publish(
            &self.root.join(&consent.id),
            &prepared.install_dir(&consent.id),
        )?;
        Ok(self.snapshot())
    }
    pub fn open(&self, consent: &Consent) -> Result<VerifiedBundle, String> {
        let entry = self.consent_entry(consent)?;
        self.store.may_run(&consent.id)?;
        let bundle = VerifiedBundle {
            root: self.store.install_dir(&consent.id),
            manifest: entry.manifest.clone(),
            publisher: entry.publisher.clone(),
            publisher_key: entry.publisher_key.clone(),
        };
        bundle.verify(&bundle.root)?;
        Ok(bundle)
    }
    /// Called by the host only after mounting succeeds. Publish the new
    /// recent list to subscribers only once the atomic write succeeds.
    pub fn record_open(&mut self, id: &str) -> Result<Snapshot, String> {
        valid_id(id)?;
        let mut recent = self.history.recent.clone();
        recent.retain(|known| known != id);
        recent.insert(0, id.into());
        recent.truncate(24);
        let history = History { recent };
        atomic_write(
            &self.root.join("recent.json"),
            &serde_json::to_vec(&history).map_err(err)?,
        )?;
        self.history = history;
        Ok(self.snapshot())
    }
    /// Remove executable bytes and history. Account-scoped app documents are
    /// retained; the UI says so, and a reinstall can recover the user's work.
    pub fn remove(&mut self, id: &str) -> Result<Snapshot, String> {
        valid_id(id)?;
        if id == ARTICLE_ID || id == SPACE_PULSE_ID || id.starts_with("os.") {
            return Err("Built-in apps cannot be removed here".into());
        }
        self.store.remove(id)?;
        self.history.recent.retain(|known| known != id);
        atomic_write(
            &self.root.join("recent.json"),
            &serde_json::to_vec(&self.history).map_err(err)?,
        )?;
        Ok(self.snapshot())
    }
}
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn valid_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > 64
        || id.starts_with('.')
        || id.contains("..")
        || !id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
    {
        return Err("Invalid app identity".into());
    }
    Ok(())
}
fn relative(path: &str) -> Result<(), String> {
    if path.is_empty()
        || path.contains(['\\', ':', '?', '#', '%'])
        || path
            .split('/')
            .any(|s| s.is_empty() || s == "." || s == "..")
        || !Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
    {
        return Err("Invalid bundle-relative path".into());
    }
    Ok(())
}
fn validate_pack(pack: &hub::Pack) -> Result<(), String> {
    if pack.files.len() > 4096 {
        return Err("Too many bundle files".into());
    }
    let mut bytes = 0usize;
    for (path, data) in &pack.files {
        relative(path)?;
        if path.split('/').count() > 32 {
            return Err("Bundle nesting is too deep".into());
        }
        let padding = data.bytes().rev().take_while(|b| *b == b'=').count().min(2);
        bytes = bytes.saturating_add((data.len() / 4 * 3).saturating_sub(padding));
        if bytes > MAX_BYTES {
            return Err("Bundle exceeds the Hub's 8 MB limit".into());
        }
    }
    Ok(())
}
fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension(format!("tmp-{}", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(err)?;
        file.write_all(bytes).map_err(err)?;
        file.sync_all().map_err(err)?;
        fs::rename(&tmp, path).map_err(err)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
struct Scratch(PathBuf);
impl Scratch {
    fn new(root: &Path) -> Result<Self, String> {
        let path = root.join(format!(".staging-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).map_err(err)?;
        Ok(Self(path))
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn publish(app: &Path, prepared: &Path) -> Result<(), String> {
    fs::create_dir_all(app).map_err(err)?;
    let target = app.join("bundle");
    let old = app.join("bundle.previous");
    recover_app(app)?;
    if target.exists() {
        fs::rename(&target, &old).map_err(err)?;
    }
    if let Err(e) = fs::rename(prepared, &target) {
        let _ = recover_app(app);
        return Err(e.to_string());
    }
    if old.exists() {
        fs::remove_dir_all(old).map_err(err)?;
    }
    Ok(())
}
fn recover_app(app: &Path) -> Result<(), String> {
    let target = app.join("bundle");
    let old = app.join("bundle.previous");
    if old.exists() {
        if target.exists() {
            fs::remove_dir_all(old).map_err(err)?;
        } else {
            fs::rename(old, target).map_err(err)?;
        }
    }
    Ok(())
}
fn recover(root: &Path) -> Result<(), String> {
    for entry in fs::read_dir(root).map_err(err)? {
        let entry = entry.map_err(err)?;
        if entry.file_type().map_err(err)?.is_dir()
            && valid_id(&entry.file_name().to_string_lossy()).is_ok()
        {
            recover_app(&entry.path())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
