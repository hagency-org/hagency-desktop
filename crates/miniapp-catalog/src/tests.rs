use super::*;
use hub::{Catalog, HubKey};
use serde_json::json;

struct Fixture {
    dir: tempfile::TempDir,
    anchor: HubKey,
    working: HubKey,
    publisher: HubKey,
}
impl Fixture {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            anchor: HubKey::generate(),
            working: HubKey::generate(),
            publisher: HubKey::generate(),
        }
    }
    fn root(&self) -> PathBuf {
        self.dir.path().join("device")
    }
    fn client(&self) -> Client {
        Client::new(
            self.root(),
            Source::Directory(self.dir.path().into()),
            self.anchor.public_hex(),
            "macos",
        )
        .unwrap()
    }
    fn entry(&self, version: &str, capabilities: &[&str]) -> Entry {
        self.named_entry("counter", version, capabilities)
    }
    fn named_entry(&self, id: &str, version: &str, capabilities: &[&str]) -> Entry {
        let artifact = format!("artifacts/{id}/{version}.bundle");
        let root = self.dir.path().join(&artifact);
        fs::create_dir_all(&root).unwrap();
        fs::write(
            root.join("main.splash"),
            "Label {text: \"A real bundled app\"}",
        )
        .unwrap();
        let mut manifest = AppManifest::parse(
            &json!({"schema":1,"id":id,"name":"Counter","version":version,
            "integrity":{"bundle_blake3":""},"capabilities":capabilities})
            .to_string(),
        )
        .unwrap();
        fs::write(
            root.join("manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        manifest.integrity.bundle_blake3 = octosense_app_contract::digest_dir(&root).unwrap();
        hub::sign_manifest(&self.publisher, &mut manifest, "test-publisher").unwrap();
        fs::write(
            root.join("manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        let entry = Entry {
            manifest,
            listing: None,
            tools: Default::default(),
            artifact: artifact.clone(),
            publisher: "test-publisher".into(),
            publisher_key: self.publisher.public_hex(),
            source: hub::Source {
                repository: "https://example.invalid/counter".into(),
                commit: "test-commit".into(),
            },
            status: hub::Status::Offered,
            admitted: hub::today(),
        };
        self.repack(&entry);
        entry
    }
    fn repack(&self, entry: &Entry) {
        let pack = hub::pack_dir(&self.dir.path().join(&entry.artifact)).unwrap();
        fs::write(
            self.dir
                .path()
                .join(format!("{}.pack.json", entry.artifact)),
            serde_json::to_vec(&pack).unwrap(),
        )
        .unwrap();
    }
    fn publish(&self, seq: u64, entries: Vec<Entry>) {
        self.publish_date(seq, entries, &hub::today());
    }
    fn publish_date(&self, seq: u64, entries: Vec<Entry>, date: &str) {
        let mut catalog = Catalog::new(seq, date, entries);
        self.working
            .sign_catalog(
                &mut catalog,
                &self.anchor.certify(&self.working.public_hex()).unwrap(),
            )
            .unwrap();
        fs::write(
            self.dir.path().join("catalog.json"),
            serde_json::to_vec(&catalog).unwrap(),
        )
        .unwrap();
    }
}
fn consent(snapshot: &Snapshot) -> Consent {
    let app = &snapshot.apps[0];
    Consent {
        id: app.id.clone(),
        entry: app.consent.clone(),
    }
}

#[test]
fn signed_app_installs_opens_and_survives_offline_restart() {
    let f = Fixture::new();
    let entry = f.entry("1", &["storage"]);
    f.publish(1, vec![entry]);
    let mut c = f.client();
    let approval = consent(&c.refresh());
    assert_eq!(
        c.install(&approval).unwrap().apps[0].status,
        Status::Installed
    );
    c.open(&approval).unwrap();
    c.record_open("counter").unwrap();
    drop(c);
    fs::remove_file(f.dir.path().join("catalog.json")).unwrap();
    let mut c = f.client();
    let snapshot = c.refresh();
    assert!(snapshot.warning.is_some());
    assert_eq!(snapshot.recent, ["counter"]);
    c.open(&approval).unwrap();
}
#[test]
fn damaged_download_preserves_previous_version() {
    let f = Fixture::new();
    let old = f.entry("1", &[]);
    f.publish(1, vec![old.clone()]);
    let mut c = f.client();
    let a = consent(&c.refresh());
    c.install(&a).unwrap();
    let next = f.entry("2", &[]);
    f.publish(2, vec![old, next.clone()]);
    fs::write(
        f.dir.path().join(&next.artifact).join("main.splash"),
        "tampered",
    )
    .unwrap();
    f.repack(&next);
    let a = consent(&c.refresh());
    assert!(c.install(&a).is_err());
    assert_eq!(c.store.installed_version("counter").as_deref(), Some("1"));
    assert!(
        fs::read_to_string(c.store.install_dir("counter").join("main.splash"))
            .unwrap()
            .contains("real bundled")
    );
}
#[test]
fn changed_permissions_require_new_consent() {
    let f = Fixture::new();
    let entry = f.entry("1", &[]);
    f.publish(1, vec![entry]);
    let mut c = f.client();
    let a = consent(&c.refresh());
    f.publish(2, vec![f.entry("2", &["matrix.send_message"])]);
    assert!(c.install(&a).unwrap_err().contains("Review"));
    assert!(c.store.installed_version("counter").is_none());
}
#[test]
fn withdrawn_app_cannot_run_or_be_restored_by_catalog_replay() {
    let f = Fixture::new();
    let entry = f.entry("1", &[]);
    f.publish(1, vec![entry.clone()]);
    let old_catalog = fs::read(f.dir.path().join("catalog.json")).unwrap();
    let mut c = f.client();
    let a = consent(&c.refresh());
    c.install(&a).unwrap();
    let mut withdrawn = entry;
    withdrawn.status = hub::Status::Withdrawn("Publisher recalled it".into());
    f.publish(2, vec![withdrawn]);
    c.refresh();
    assert!(c.open(&a).is_err());
    drop(c);
    fs::write(f.dir.path().join("catalog.json"), old_catalog).unwrap();
    let mut c = f.client();
    assert!(c.refresh().warning.is_some());
    assert!(c.open(&a).is_err());
}
#[test]
fn installed_bytes_and_complete_manifest_are_reverified() {
    let f = Fixture::new();
    f.publish(1, vec![f.entry("1", &[])]);
    let mut c = f.client();
    let a = consent(&c.refresh());
    c.install(&a).unwrap();
    let root = c.store.install_dir("counter");
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("manifest.json")).unwrap()).unwrap();
    manifest["capabilities"] = json!(["matrix.send_message"]);
    fs::write(
        root.join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    assert!(c.open(&a).err().unwrap().contains("manifest differs"));
}
#[test]
fn unsupported_services_remain_visible_and_cannot_install() {
    let f = Fixture::new();
    f.publish(1, vec![f.entry("1", &["mail"])]);
    let mut c = f.client();
    let s = c.refresh();
    assert!(matches!(&s.apps[0].status, Status::Unavailable(e) if e.contains("mail")));
    assert!(c.install(&consent(&s)).is_err());
}
#[test]
fn unknown_anchor_and_changed_signed_catalog_are_rejected() {
    let f = Fixture::new();
    f.publish(1, vec![f.entry("1", &[])]);
    let mut c = Client::new(
        f.root(),
        Source::Directory(f.dir.path().into()),
        HubKey::generate().public_hex(),
        "macos",
    )
    .unwrap();
    assert!(!c.refresh().verified);
    assert!(c.snapshot().apps.is_empty());
    drop(c);
    let mut c = f.client();
    c.refresh();
    let mut json: serde_json::Value =
        serde_json::from_slice(&fs::read(f.dir.path().join("catalog.json")).unwrap()).unwrap();
    json["entries"][0]["manifest"]["name"] = json!("Forged name");
    fs::write(f.dir.path().join("catalog.json"), json.to_string()).unwrap();
    assert_eq!(c.refresh().apps[0].name, "Counter");
}
#[test]
fn old_catalog_blocks_new_installs_but_allows_verified_installed_apps() {
    let f = Fixture::new();
    let entry = f.entry("1", &[]);
    f.publish(1, vec![entry.clone()]);
    let mut c = f.client();
    let a = consent(&c.refresh());
    c.install(&a).unwrap();
    f.publish_date(2, vec![entry], "2020-01-01");
    c.refresh();
    c.open(&a).unwrap();
    assert!(c.install(&a).is_err());
}
#[test]
fn crash_between_replacement_renames_restores_old_bundle() {
    let f = Fixture::new();
    f.publish(1, vec![f.entry("1", &[])]);
    let mut c = f.client();
    let a = consent(&c.refresh());
    c.install(&a).unwrap();
    drop(c);
    let app = f.root().join("counter");
    fs::rename(app.join("bundle"), app.join("bundle.previous")).unwrap();
    f.client().open(&a).unwrap();
    assert!(!app.join("bundle.previous").exists());
}
#[test]
fn pack_paths_and_size_are_bounded_before_unpacking() {
    let mut pack = hub::Pack {
        schema: 1,
        files: Default::default(),
    };
    for name in [
        "../escape",
        "/absolute",
        "a/../../b",
        "a\\b",
        "a/%2e%2e/b",
        "a//b",
    ] {
        pack.files.clear();
        pack.files.insert(name.into(), "".into());
        assert!(validate_pack(&pack).is_err(), "{name}");
    }
    pack.files.clear();
    pack.files
        .insert("main.splash".into(), "a".repeat(MAX_BYTES * 2));
    assert!(validate_pack(&pack).is_err());
}
#[test]
fn removal_clears_library_history_but_leaves_separate_documents() {
    let f = Fixture::new();
    f.publish(1, vec![f.entry("1", &[])]);
    let mut c = f.client();
    let a = consent(&c.refresh());
    c.install(&a).unwrap();
    c.record_open("counter").unwrap();
    let snapshot = c.remove("counter").unwrap();
    assert!(!snapshot.apps[0].installed);
    assert!(snapshot.recent.is_empty());
    assert!(c.remove("../other-account").is_err());
    assert!(c.remove(ARTICLE_ID).is_err());
}

#[test]
fn app_removed_from_catalog_remains_removable_in_the_library() {
    let f = Fixture::new();
    f.publish(1, vec![f.entry("1", &[])]);
    let mut c = f.client();
    let a = consent(&c.refresh());
    c.install(&a).unwrap();
    f.publish(2, vec![]);
    let s = c.refresh();
    assert!(s.apps[0].installed);
    assert!(!s.apps[0].needs_conversation_grant);
    assert!(matches!(s.apps[0].status, Status::Unavailable(_)));
    assert!(c.open(&a).is_err());
    assert!(c.remove("counter").unwrap().apps.is_empty());
}

#[test]
#[ignore = "contacts the production GitHub catalog-v2; run explicitly"]
fn production_catalog_verifies_with_github_provenance_and_installs_app() {
    let root = tempfile::tempdir().unwrap();
    let mut client = Client::production(root.path().into(), "macos").unwrap();
    let started = Instant::now();
    let snapshot = client.refresh_catalog_only();
    let preferred = client
        .source
        .preferred
        .lock()
        .unwrap()
        .map(|(i, _)| HUB_FALLBACK_URLS[i]);
    println!(
        "Initial catalog including verification: {:?} via {preferred:?}",
        started.elapsed()
    );
    assert!(snapshot.verified, "{:?}", snapshot.warning);
    assert!(snapshot.warning.is_none(), "{:?}", snapshot.warning);
    let seq = client.store.catalog().unwrap().sequence;
    assert!(
        seq > 0,
        "expected a published Hagency catalog, got sequence {seq}"
    );
    assert!(
        root.path().join("catalog-v2.json").is_file(),
        "v2 catalog cache must be persisted to catalog-v2.json"
    );
    assert!(
        !root.path().join("catalog.json").exists(),
        "v2 client must never write legacy catalog.json"
    );

    let mut available_count = 0usize;
    let mut unavailable_count = 0usize;
    for app in &snapshot.apps {
        match &app.status {
            Status::Available => {
                available_count += 1;
                println!("AVAILABLE: {} ({}) v{}", app.id, app.name, app.version);
            }
            Status::Unavailable(reason) => {
                unavailable_count += 1;
                println!(
                    "UNAVAILABLE: {} ({}) v{} -> {reason}",
                    app.id, app.name, app.version
                );
            }
            other => {
                println!(
                    "OTHER({other:?}): {} ({}) v{}",
                    app.id, app.name, app.version
                );
            }
        }
    }
    println!(
        "Verified production App Hub v2 (seq={seq}): total={} available={} unavailable={}",
        snapshot.apps.len(),
        available_count,
        unavailable_count
    );
    assert!(
        available_count >= 1,
        "expected at least one compatible v2 app"
    );

    // Pick a real compatible v2 app, install, verify-open,
    // and verify offline restart from the cached catalog-v2.json.
    let target = snapshot
        .apps
        .iter()
        .find(|a| matches!(a.status, Status::Available))
        .expect("compatible v2 app");
    let approval = Consent {
        id: target.id.clone(),
        entry: target.consent.clone(),
    };
    let started = Instant::now();
    let bundle = client.launch(&approval).unwrap();
    println!(
        "First launch including download and installation: {:?}",
        started.elapsed()
    );
    let installed_snap = client.snapshot();
    let installed_app = installed_snap
        .apps
        .iter()
        .find(|a| a.id == target.id)
        .unwrap();
    assert_eq!(installed_app.status, Status::Installed);
    bundle.verify(&bundle.root).unwrap();
    println!(
        "Installed and verified live v2 app: {} v{}",
        target.id, target.version
    );
    let started = Instant::now();
    client.launch(&approval).unwrap();
    println!("Installed launch: {:?}", started.elapsed());
    let started = Instant::now();
    let refreshed = client.refresh_catalog_only();
    assert!(refreshed.warning.is_none(), "{:?}", refreshed.warning);
    println!("Repeat catalog refresh: {:?}", started.elapsed());
    let started = Instant::now();
    client.warm_icons(started + Duration::from_secs(5));
    println!(
        "Warm icons: {:?}, {} available",
        started.elapsed(),
        client
            .snapshot()
            .apps
            .iter()
            .filter(|app| app.icon.is_some())
            .count()
    );

    drop(client);
    // Restart offline (no refresh) using only the persisted catalog-v2.json cache.
    let mut offline = Client::production(root.path().into(), "macos").unwrap();
    assert!(offline.snapshot().verified);
    let reopened = offline.launch(&approval).unwrap();
    reopened.verify(&reopened.root).unwrap();
}

#[test]
fn v2_client_isolates_cache_from_legacy_catalog_and_never_falls_back() {
    let f = Fixture::new();
    let entry = f.entry("1.0.0", &["storage"]);
    f.publish(1, vec![entry]);
    let legacy_bytes = fs::read(f.dir.path().join("catalog.json")).unwrap();
    // Seed stale legacy catalog.json into the device root as if upgrading from v1.
    fs::create_dir_all(f.root()).unwrap();
    fs::write(f.root().join("catalog.json"), &legacy_bytes).unwrap();

    let mut c = Client::new_github(f.root(), Source::Directory(f.dir.path().into()), "macos").unwrap();
    let initial = c.snapshot();
    assert!(!initial.verified, "v2 client must ignore legacy catalog.json cache");
    assert!(initial.apps.is_empty());

    // Source only has catalog.json, not catalog-v2.json -> refresh must fail closed, never fall back.
    let refreshed = c.refresh();
    assert!(!refreshed.verified);
    assert!(refreshed.warning.is_some());
    assert!(!f.root().join("catalog-v2.json").exists());

    // Placing a valid legacy Ed25519 catalog at catalog-v2.json must still be refused.
    fs::write(f.dir.path().join("catalog-v2.json"), &legacy_bytes).unwrap();
    let rejected = c.refresh();
    assert!(!rejected.verified);
    assert!(rejected.warning.is_some());
    assert!(!f.root().join("catalog-v2.json").exists());
}

#[test]
fn compatible_allows_github_publisher_and_gates_unimplemented_features_and_capabilities() {
    let commit = "a".repeat(40);
    let github_manifest = |extra_requires: &str, caps: &[&str], attested: bool| {
        let mut github = json!({
            "repository": "example/card",
            "repository_id": "12345",
            "owner_id": "67890",
            "workflow": ".github/workflows/publish-app.yml",
            "tag": "v1.0.0",
            "commit": commit,
        });
        if attested {
            github["attestation"] = json!({"mediaType": "application/vnd.dev.sigstore.bundle.v0.3+json"});
        }
        let mut reqs = vec!["publisher-github-v1"];
        if !extra_requires.is_empty() {
            reqs.push(extra_requires);
        }
        AppManifest::parse(
            &json!({
                "schema": 1,
                "id": "io.github.example.demo",
                "name": "Demo",
                "version": "1.0.0",
                "requires": reqs,
                "integrity": {
                    "bundle_blake3": "b".repeat(64),
                    "github": github
                },
                "capabilities": caps,
                "network": {"hosts": if caps.contains(&"net") { vec!["api.example.com"] } else { vec![] }}
            })
            .to_string(),
        )
        .unwrap()
    };

    assert!(compatible(&github_manifest("", &["storage", "net"], true), "macos", None).is_ok());
    assert!(compatible(&github_manifest("", &[], true), "macos", None).is_ok());
    // Missing attestation fails closed even if capabilities are compatible.
    assert!(compatible(&github_manifest("", &["storage"], false), "macos", None).is_err());

    for feature in [
        "wasm-components-v1",
        "wasm-shared-components-v1",
        "host-api-v1",
        "backend-api-v1",
        "script-tools-v1",
    ] {
        let err = compatible(&github_manifest(feature, &["storage"], true), "macos", None)
            .unwrap_err();
        assert!(err.contains(feature), "{feature}: {err}");
    }

    for cap in ["web", "auth", "github", "wasm", "files", "audio", "sheet"] {
        let err = compatible(&github_manifest("", &[cap], true), "macos", None).unwrap_err();
        assert!(err.contains(cap), "{cap}: {err}");
    }
}

#[test]
fn retired_palpo_is_hidden_and_cannot_be_installed_but_matrix_apps_remain() {
    let f = Fixture::new();
    let retired = f.entry("1", &["palpo.projects.list"]);
    assert!(compatible(&retired.manifest, "macos", Some(&retired)).is_err());
    f.publish(1, vec![retired.clone()]);
    let mut c = f.client();
    assert!(c.refresh().apps.is_empty());
    let approval = Consent {
        id: retired.manifest.id.clone(),
        entry: serde_json::to_string(&retired).unwrap(),
    };
    assert!(c.install(&approval).is_err());
    let ordinary = f.entry("2", &["matrix.profile", "net", "storage"]);
    assert!(compatible(&ordinary.manifest, "macos", Some(&ordinary)).is_ok());
    f.publish(2, vec![ordinary]);
    let snapshot = c.refresh();
    assert_eq!(snapshot.apps.len(), 1);
    c.install(&consent(&snapshot)).unwrap();
    let mut manifest = f.entry("3", &["storage"]).manifest;
    manifest.id = "im.palpo.operations".into();
    assert!(admit_application(&manifest).is_err());
}

#[test]
fn management_requires_verified_builtin_digest_and_never_upgrades_legacy_or_hub_apps() {
    let f = Fixture::new();
    let mut manifest = f.entry("1", &["hagency.session", "hagency.inbox.list"]).manifest;
    manifest.id = octosense_app_contract::hagency::APP_ID.into();
    manifest.requires = vec![octosense_app_contract::hagency::FEATURE.into()];
    manifest.integrity.bundle_blake3 = "a".repeat(64);
    assert!(admit_application(&manifest).is_err());
    assert!(compatible(&manifest, "macos", None).is_err());
    assert!(admit_builtin_management(&manifest, &"a".repeat(64)).is_ok());
    assert!(admit_builtin_management(&manifest, &"b".repeat(64)).is_err());
    manifest.capabilities.push("palpo.fleets.export".into());
    assert!(admit_builtin_management(&manifest, &"a".repeat(64)).is_err());
    manifest.capabilities.pop();
    manifest.requires.clear();
    assert!(admit_builtin_management(&manifest, &"a".repeat(64)).is_err());
}

#[test]
fn library_lock_excludes_concurrent_clients_and_recovers_after_release() {
    let f = Fixture::new();
    let first = f.client();
    let second = Client::new(
        f.root(),
        Source::Directory(f.dir.path().into()),
        f.anchor.public_hex(),
        "macos",
    );
    let err = second.err().expect("second client must fail on held .lock");
    assert_eq!(err, "Another Rinx window is using this app library");
    drop(first);
    let recovered = f.client();
    drop(recovered);
}

#[test]
fn builtin_article_editor_survives_recent_history_snapshot_and_restart() {
    let f = Fixture::new();
    let mut c = f.client();
    let snap = c.record_open(ARTICLE_ID).unwrap();
    assert_eq!(snap.recent, [ARTICLE_ID]);
    drop(c);
    let c = f.client();
    assert_eq!(c.snapshot().recent, [ARTICLE_ID]);
}

#[test]
fn production_uses_only_the_official_mirrors_in_order() {
    let root = tempfile::tempdir().unwrap();
    let client = Client::production(root.path().into(), "macos").unwrap();
    let Source::Mirrors(urls) = &client.source.config else {
        panic!("production must use mirrors")
    };
    assert_eq!(HUB_URL, "https://apphub.hagency.org/");
    assert_eq!(
        urls.as_slice(),
        [
            HUB_URL,
            "https://hagency-org.github.io/hagency-app-hub/",
            "https://raw.githubusercontent.com/hagency-org/hagency-app-hub/main/",
        ]
    );
}

// Run loopback requests with proxies disabled, without mutating a parallel
// test runner's process-wide environment.
fn run_isolated_if_needed() -> bool {
    if std::env::var("NO_PROXY").as_deref() == Ok("127.0.0.1") {
        return false;
    }
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", std::thread::current().name().unwrap()])
        .env("NO_PROXY", "127.0.0.1")
        .output()
        .unwrap();
    assert!(
        result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
        "{result:?}"
    );
    true
}

fn mirrors(responses: Vec<(u16, Vec<u8>)>) -> (Source, std::thread::JoinHandle<Vec<String>>) {
    use std::io::{BufRead, BufReader};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let source = Source::Mirrors(
        ["primary", "pages", "raw"]
            .map(|name| format!("{base}/{name}/"))
            .to_vec(),
    );
    let server = std::thread::spawn(move || {
        let mut paths = vec![];
        for (status, body) in responses {
            let (mut socket, _) = listener.accept().unwrap();
            let headers: Vec<_> = BufReader::new(&socket)
                .lines()
                .map(Result::unwrap)
                .take_while(|line| !line.is_empty())
                .collect();
            paths.push(headers[0].split_whitespace().nth(1).unwrap().to_string());
            if status == 304 {
                assert!(body.is_empty());
                assert!(
                    headers
                        .iter()
                        .any(|h| h.eq_ignore_ascii_case("If-None-Match: \"release\"")),
                    "{headers:?}"
                );
            }
            write!(
                socket,
                "HTTP/1.1 {status} Test\r\nETag: \"release\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            socket.write_all(&body).unwrap();
        }
        paths
    });
    (source, server)
}

#[test]
fn v2_pack_and_icon_prefer_the_last_success_and_fall_back_in_order() {
    if run_isolated_if_needed() {
        return;
    }
    let fixture = Fixture::new();
    let entry = fixture.entry("1", &[]);
    let pack = fs::read(
        fixture
            .dir
            .path()
            .join(format!("{}.pack.json", entry.artifact)),
    )
    .unwrap();
    let mut damaged: hub::Pack = serde_json::from_slice(&pack).unwrap();
    damaged.files.insert("main.splash".into(), "YmFk".into());
    let png = b"\x89PNG\r\n\x1a\nimage";
    let (source, server) = mirrors(vec![
        (503, vec![]),
        (200, b"<html>".to_vec()),
        (200, b"candidate".to_vec()),
        (200, serde_json::to_vec(&damaged).unwrap()),
        (200, pack),
        (404, vec![]),
        (200, b"<html>".to_vec()),
        (200, png.to_vec()),
    ]);
    let source = source.connect();
    source
        .catalog(Channel::GithubV2, |text| {
            if text == "candidate" {
                Ok(())
            } else {
                Err("unverified".into())
            }
        })
        .unwrap();
    let root = fixture.root();
    fs::create_dir_all(&root).unwrap();
    let staged = source.stage(&root, &entry).unwrap();
    assert!(staged.0.join("download/manifest.json").is_file());
    drop(staged);
    assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
    fs::create_dir_all(root.join(".icons")).unwrap();
    let (file, path) = source.icon_target(&root, &entry, "icon.png").unwrap();
    assert!(source.cache_icon(&file, &path, Instant::now() + Duration::from_secs(5)));
    assert_eq!(fs::read(&file).unwrap(), png);
    assert!(!source.cache_icon(&file, &path, Instant::now() + Duration::from_secs(5)));
    assert_eq!(
        server.join().unwrap(),
        [
            "/primary/catalog-v2.json",
            "/pages/catalog-v2.json",
            "/raw/catalog-v2.json",
            "/raw/artifacts/counter/1.bundle.pack.json",
            "/primary/artifacts/counter/1.bundle.pack.json",
            "/primary/artifacts/counter/1.bundle/icon.png",
            "/pages/artifacts/counter/1.bundle/icon.png",
            "/raw/artifacts/counter/1.bundle/icon.png",
        ]
    );
}

#[test]
fn all_mirrors_failing_report_only_primary_and_custom_urls_stay_single() {
    if run_isolated_if_needed() {
        return;
    }
    let (source, server) = mirrors(vec![
        (503, vec![]),
        (200, b"<html>not ready</html>".to_vec()),
        (200, br#"{"error":"unavailable"}"#.to_vec()),
        (500, vec![]),
    ]);
    let root = tempfile::tempdir().unwrap();
    let mut client = Client::new_github(root.path().into(), source, "macos").unwrap();
    let snapshot = client.refresh();
    assert!(!snapshot.verified);
    let warning = snapshot.warning.unwrap();
    assert!(
        warning.contains("/primary/catalog-v2.json") && warning.contains("503"),
        "{warning}"
    );
    assert!(!warning.contains("/pages/") && !warning.contains("/raw/"));
    let Source::Mirrors(bases) = &client.source.config else {
        unreachable!()
    };
    let single = Source::Remote(bases[1].clone()).connect();
    let mut attempts = 0;
    let error = single
        .try_remote(|remote| {
            attempts += 1;
            remote.github_catalog().map_err(MirrorError::Unavailable)
        })
        .unwrap_err();
    assert_eq!(attempts, 1);
    assert!(error.contains("/pages/catalog-v2.json"));
    assert_eq!(
        server.join().unwrap(),
        [
            "/primary/catalog-v2.json",
            "/pages/catalog-v2.json",
            "/raw/catalog-v2.json",
            "/pages/catalog-v2.json",
        ]
    );
}

#[test]
fn mirror_security_rejections_take_priority_over_outages_and_html() {
    if run_isolated_if_needed() {
        return;
    }
    let fixture = Fixture::new();
    let entry = fixture.entry("1", &[]);
    let catalog = fixture.dir.path().join("catalog.json");
    fixture.publish(1, vec![entry.clone()]);
    let older = fs::read(&catalog).unwrap();
    let mut tampered: serde_json::Value = serde_json::from_slice(&older).unwrap();
    tampered["sequence"] = 3.into();
    fixture.publish(2, vec![entry.clone()]);
    let root = fixture.root();
    fs::create_dir_all(&root).unwrap();
    fs::copy(&catalog, root.join("catalog.json")).unwrap();
    let mut pack = hub::pack_dir(&fixture.dir.path().join(&entry.artifact)).unwrap();
    pack.files.insert("main.splash".into(), "YmFk".into());
    let html = (200, b"<html>not ready</html>".to_vec());
    let (source, server) = mirrors(vec![
        (503, vec![]),
        (200, serde_json::to_vec(&tampered).unwrap()),
        html.clone(),
        (503, vec![]),
        html.clone(),
        (200, older),
        (503, vec![]),
        (200, serde_json::to_vec(&pack).unwrap()),
        html,
    ]);
    let mut client =
        Client::new(root.clone(), source, fixture.anchor.public_hex(), "macos").unwrap();
    let signature = client.refresh_required().unwrap_err();
    assert!(
        signature.contains("signature does not match"),
        "{signature}"
    );
    let rollback = client.refresh_required().unwrap_err();
    assert!(rollback.contains("older than the one held"), "{rollback}");
    assert_eq!(client.store.catalog().unwrap().sequence, 2);
    let digest = client.source.stage(&root, &entry).err().unwrap();
    assert!(digest.contains("bundle digest"), "{digest}");
    assert_eq!(server.join().unwrap().len(), 9);
}

#[test]
fn failed_cache_write_keeps_verified_state_and_retries_identical_bytes() {
    let fixture = Fixture::new();
    fixture.publish(1, vec![fixture.entry("1", &[])]);
    let mut client = fixture.client();
    let path = client.cache_path();
    fs::create_dir(&path).unwrap();
    assert!(client.refresh_required().is_err());
    assert_eq!(client.store.catalog().unwrap().sequence, 1);
    assert!(!client.durable);
    fs::remove_dir(&path).unwrap();
    client.refresh_required().unwrap();
    assert!(client.durable);
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        client.store.catalog_json().unwrap()
    );
}

#[test]
fn sticky_mirror_reuses_etags_and_launch_keeps_installed_bytes_offline() {
    if run_isolated_if_needed() {
        return;
    }
    let fixture = Fixture::new();
    let mut entry = fixture.entry("1", &["matrix.send_message"]);
    entry.listing =
        Some(json!({"publisher":{"name":"Test"},"platforms":["macos"],"icon":"icon.png"}));
    fixture.publish(1, vec![entry.clone()]);
    let catalog = fs::read(fixture.dir.path().join("catalog.json")).unwrap();
    let pack = fs::read(
        fixture
            .dir
            .path()
            .join(format!("{}.pack.json", entry.artifact)),
    )
    .unwrap();
    let (source, server) = mirrors(vec![
        (503, vec![]),
        (200, catalog),
        (304, vec![]),
        (200, b"\x89PNG\r\n\x1a\nimage".to_vec()),
        (200, pack),
        (304, vec![]),
    ]);
    let mut client =
        Client::new(fixture.root(), source, fixture.anchor.public_hex(), "macos").unwrap();
    let cold = client.refresh_catalog_only();
    assert!(cold.verified && cold.apps[0].icon.is_none());
    assert!(cold.apps[0].needs_conversation_grant);
    let warm = client.refresh();
    assert!(warm.warning.is_none() && warm.apps[0].icon.is_some());
    let approval = consent(&warm);
    let bundle = client.launch(&approval).unwrap();
    assert_eq!(client.snapshot().apps[0].status, Status::Installed);
    assert_eq!(
        server.join().unwrap(),
        [
            "/primary/catalog.json",
            "/pages/catalog.json",
            "/pages/catalog.json",
            "/pages/artifacts/counter/1.bundle/icon.png",
            "/pages/artifacts/counter/1.bundle.pack.json",
            "/pages/catalog.json",
        ]
    );

    // Even an attempted HTTP connection would show up on this listener.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    drop(client);
    let source = Source::Remote(format!("http://{}", listener.local_addr().unwrap()));
    let mut client =
        Client::new(fixture.root(), source, fixture.anchor.public_hex(), "macos").unwrap();
    assert_eq!(client.launch(&approval).unwrap().root, bundle.root);
    fs::write(bundle.root.join("main.splash"), "tampered").unwrap();
    assert!(client.launch(&approval).unwrap_err().contains("digest"));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn launch_rechecks_withdrawals_after_a_recent_refresh_and_staging() {
    if run_isolated_if_needed() {
        return;
    }
    let fixture = Fixture::new();
    let mut entry = fixture.entry("1", &["storage"]);
    fixture.publish(1, vec![entry.clone()]);
    let catalog = fs::read(fixture.dir.path().join("catalog.json")).unwrap();
    let pack = fs::read(
        fixture
            .dir
            .path()
            .join(format!("{}.pack.json", entry.artifact)),
    )
    .unwrap();
    entry.status = hub::Status::Withdrawn("recalled".into());
    fixture.publish(2, vec![entry]);
    let withdrawn = fs::read(fixture.dir.path().join("catalog.json")).unwrap();
    let (source, server) = mirrors(vec![(200, catalog), (200, pack), (200, withdrawn)]);
    let mut client =
        Client::new(fixture.root(), source, fixture.anchor.public_hex(), "macos").unwrap();
    let snapshot = client.refresh_catalog_only();
    assert!(!snapshot.apps[0].needs_conversation_grant);
    let approval = consent(&snapshot);
    assert!(client.launch(&approval).unwrap_err().contains("withdrawn"));
    assert!(client.store.installed_version("counter").is_none());
    assert_eq!(
        server.join().unwrap(),
        [
            "/primary/catalog.json",
            "/primary/artifacts/counter/1.bundle.pack.json",
            "/primary/catalog.json",
        ]
    );
}

#[test]
fn launch_installs_updates_and_rejects_a_damaged_pack() {
    let fixture = Fixture::new();
    let mut client = fixture.client();
    let first = fixture.entry("1", &[]);
    fixture.publish(1, vec![first.clone()]);
    let approval = consent(&client.refresh_catalog_only());
    client.launch(&approval).unwrap();
    let second = fixture.entry("2", &[]);
    fixture.publish(2, vec![first, second.clone()]);
    let update = client.refresh_catalog_only();
    assert_eq!(update.apps[0].status, Status::Update);
    assert!(client.launch(&approval).is_err());
    let new_approval = consent(&update);
    let path = fixture
        .dir
        .path()
        .join(&second.artifact)
        .join("main.splash");
    let good = fs::read(&path).unwrap();
    fs::write(&path, "damaged").unwrap();
    fixture.repack(&second);
    assert!(client.launch(&new_approval).unwrap_err().contains("digest"));
    assert_eq!(
        client.store.installed_version("counter").as_deref(),
        Some("1")
    );
    fs::write(&path, good).unwrap();
    fixture.repack(&second);
    assert_eq!(client.launch(&new_approval).unwrap().manifest.version, "2");
}

#[test]
fn icon_warming_runs_four_requests_in_parallel_and_skips_cached_files() {
    if run_isolated_if_needed() {
        return;
    }
    use std::io::{BufRead, BufReader};
    let fixture = Fixture::new();
    let entries = (0..5)
        .map(|i| {
            let mut entry = fixture.named_entry(&format!("counter-{i}"), "1", &[]);
            entry.listing =
                Some(json!({"publisher":{"name":"Test"},"platforms":["macos"],"icon":"icon.png"}));
            entry
        })
        .collect();
    fixture.publish(1, entries);
    let root = fixture.root();
    fs::create_dir_all(&root).unwrap();
    fs::copy(
        fixture.dir.path().join("catalog.json"),
        root.join("catalog.json"),
    )
    .unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let source = Source::Remote(format!("http://{}", listener.local_addr().unwrap()));
    let client = Client::new(root, source, fixture.anchor.public_hex(), "macos").unwrap();
    assert!(client.snapshot().apps.iter().all(|app| app.icon.is_none()));
    assert!(!client.warm_icons(Instant::now()));
    let server = std::thread::spawn(move || {
        // Hold the first four connections open. A serial implementation
        // cannot finish all downloads before the per-request timeout.
        for batch in [4, 1] {
            let mut sockets = vec![];
            for _ in 0..batch {
                let (socket, _) = listener.accept().unwrap();
                let mut headers = BufReader::new(&socket).lines();
                assert!(headers.next().unwrap().unwrap().contains("/icon.png "));
                for line in headers {
                    if line.unwrap().is_empty() {
                        break;
                    }
                }
                sockets.push(socket);
            }
            listener.set_nonblocking(true).unwrap();
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
            listener.set_nonblocking(false).unwrap();
            for mut socket in sockets {
                socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\n\x89PNG\r\n\x1a\n").unwrap();
            }
        }
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    assert!(client.warm_icons(deadline));
    let snapshot = client.snapshot();
    assert_eq!(snapshot.apps.len(), 5);
    assert!(
        snapshot
            .apps
            .iter()
            .all(|app| app.icon.as_deref().is_some_and(|p| Path::new(p).is_file()))
    );
    server.join().unwrap();
    assert!(!client.warm_icons(deadline));
}

#[test]
fn preferred_mirror_expires_and_security_rejections_still_win() {
    let session = Source::default_remote().connect();
    let index = |remote: &hub::Remote| {
        session
            .remotes
            .iter()
            .position(|r| std::ptr::eq(remote, r))
            .unwrap()
    };
    *session.preferred.lock().unwrap() = Some((1, Instant::now()));
    let mut order = vec![];
    let error = session
        .try_remote::<()>(|remote| {
            let i = index(remote);
            order.push(i);
            match i {
                2 => Err(MirrorError::Rejected("withdrawn".into())),
                _ => Err(MirrorError::Unavailable("unreachable".into())),
            }
        })
        .unwrap_err();
    assert_eq!(order, [1, 0, 2]);
    assert_eq!(error, "withdrawn");
    *session.preferred.lock().unwrap() = Some((1, Instant::now() - Duration::from_secs(301)));
    assert_eq!(session.try_remote(|remote| Ok(index(remote))).unwrap(), 0);
}

#[test]
fn launching_without_mount_and_failed_record_do_not_publish_recents() {
    let fixture = Fixture::new();
    fixture.publish(1, vec![fixture.entry("1", &[])]);
    let mut client = fixture.client();
    let approval = consent(&client.refresh_catalog_only());
    client.launch(&approval).unwrap();
    let path = fixture.root().join("recent.json");
    assert!(!path.exists());
    assert!(client.snapshot().recent.is_empty());
    fs::create_dir(&path).unwrap();
    assert!(client.record_open(&approval.id).is_err());
    assert!(client.snapshot().recent.is_empty());
    fs::remove_dir(&path).unwrap();
    assert_eq!(client.record_open(&approval.id).unwrap().recent, ["counter"]);
    drop(client);
    assert_eq!(fixture.client().snapshot().recent, ["counter"]);
}
