//! Splash isolate settings derived from the reviewed app policy.
//! The host gates script networking, storage and service calls. Makepad
//! 378947cb records network hosts and cumulative instruction usage for
//! disclosure. Neither is a runtime enforcement boundary on this pin.
use makepad_widgets::{Cx, SplashRef};
use octosense_app_contract::AppPolicy;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Wall-clock limit for a single evaluation of external app code.
pub const EXTERNAL_APP_TIME_BUDGET: Duration = Duration::from_secs(2);

/// How long each entry into a system app's script (its body's evaluation, a
/// handler, a render) may run before Makepad stops it with `script time
/// budget exceeded`. Makepad's default, 64 ms, is sized for a small installed
/// card on a fast machine. Hagency's bundle is over a megabyte, and parsing
/// it and building its widgets count against that clock: on a slow machine,
/// or in an unoptimised build (`cargo run`, the `fast` profile, `cargo
/// test`), the app stopped before its first screen. A system app ships
/// inside the build and is tested with it, so this only has to stop a
/// runaway; Splash's per-entry instruction cap still bounds a script loop.
pub const SYSTEM_APP_TIME_BUDGET: Duration = Duration::from_secs(10);

/// Maximum idle duration a suspended mini-app `ParkedPanel` may retain its
/// `ScriptVm` isolate (~64 MB) before automatic reclamation.
pub const PARKED_ISOLATE_IDLE_TTL: Duration = Duration::from_secs(120);

/// Maximum number of suspended mini-app `ScriptVm` isolates retained at once;
/// parking another isolate evicts the least-recently-parked entry.
pub const MAX_PARKED_ISOLATES: usize = 2;

/// What Rinx applies to a mini app's Splash isolate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IsolateSettings {
    /// Reported by `host.capabilities()` inside the isolate and checked by
    /// every host service before it acts.
    pub capabilities: Vec<String>,
    /// Whether the isolate's own network module is handed over.
    pub allow_net: bool,
    /// Only the storage capability entitles an isolate to a writable jail.
    pub allow_storage: bool,
    /// Whole-jail ceiling in bytes.
    pub storage_quota: u64,
    /// May this isolate raise a prompt.
    pub host_prompts: bool,
    /// Cumulative script instructions for the app's session.
    pub instruction_budget: u64,
    /// Heap ceiling for the isolate.
    pub memory_bytes: u64,
    /// The jail's directory.
    pub jail_root: PathBuf,
    /// Declared hosts plus the optional bundle asset origin.
    pub hosts: Vec<String>,
    /// How long each entry into the app's script may run.
    pub time_budget: Option<Duration>,
}

impl IsolateSettings {
    /// Exactly what `policy` grants, in the isolate's knobs, with the jail
    /// at `<app_data_root>/<app id>`.
    pub fn for_app(policy: &AppPolicy, app_data_root: &Path) -> Self {
        let allow_storage = policy.allows("storage");
        IsolateSettings {
            capabilities: policy.capabilities.iter().cloned().collect(),
            allow_net: policy.allows("net") && !policy.hosts.is_empty(),
            allow_storage,
            storage_quota: if allow_storage { policy.storage_bytes } else { 0 },
            host_prompts: policy.may_prompt,
            instruction_budget: policy.instruction_budget,
            memory_bytes: policy.memory_bytes,
            jail_root: app_data_root.join(&policy.app_id),
            hosts: policy.hosts.iter().cloned().collect(),
            time_budget: Some(EXTERNAL_APP_TIME_BUDGET),
        }
    }

    /// A system app, one that ships inside Rinx's build, gets
    /// [`SYSTEM_APP_TIME_BUDGET`] for each entry into its script.
    pub fn system_app(&mut self) {
        self.time_budget = Some(SYSTEM_APP_TIME_BUDGET);
    }

    /// L0 event bindings work even on cards with no bundled images.
    pub fn grant_l0_event(&mut self) {
        if !self.capabilities.iter().any(|cap| cap == "rinx.event") {
            self.capabilities.push("rinx.event".into());
        }
    }

    /// The host resource loader can load images without giving script mod.net.
    pub fn serve_bundle(&mut self, allowlist_entry: String, l0_card: bool) {
        self.hosts.push(allowlist_entry);
        if l0_card {
            self.grant_l0_event();
        }
    }

    /// Expose the host clipboard-copy service when the app's resolved policy
    /// includes the standard `clipboard` capability.
    pub fn grant_clipboard_copy(&mut self) {
        if !self.capabilities.iter().any(|s| s == super::space_pulse::CLIPBOARD_COPY_SERVICE) {
            self.capabilities
                .push(super::space_pulse::CLIPBOARD_COPY_SERVICE.into());
        }
    }

    /// Expose read-only Hagency telemetry and joined-room refresh exclusively
    /// to the compiled built-in Space Pulse mini-app.
    pub fn grant_space_pulse_host(&mut self) {
        for service in [
            super::space_pulse::HAGENCY_SERVICE,
            super::space_pulse::REFRESH_ROOMS_SERVICE,
        ] {
            if !self.capabilities.iter().any(|s| s == service) {
                self.capabilities.push(service.into());
            }
        }
    }
}

/// Separate unsigned imports even when their IDs match verified applications.
pub fn storage_root_for(app_data_dir: &Path, account: &str, verified_or_builtin: bool) -> PathBuf {
    let account_hex: String = account.bytes().map(|b| format!("{b:02x}")).collect();
    let root = app_data_dir.join("miniapps");
    if verified_or_builtin {
        root.join(account_hex)
    } else {
        root.join("developer-storage").join(account_hex)
    }
}

pub fn prepare_jail(settings: &IsolateSettings) -> Result<(), String> {
    if settings.allow_storage {
        std::fs::create_dir_all(&settings.jail_root).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Seat `settings` on `splash` before its body is evaluated.
///
/// Order matters: the jail and the quota are set before anything the app
/// runs can write; the policy (capabilities, hosts, budget), the heap
/// ceiling and the time budget come next; the isolate's own network module
/// is granted last, so a failure earlier leaves an isolate with less reach
/// rather than more.
pub fn apply(splash: &SplashRef, cx: &mut Cx, settings: &IsolateSettings) {
    if settings.allow_storage {
        splash.set_sandbox_dir(cx, Some(settings.jail_root.clone()));
        splash.set_storage_quota(cx, Some(settings.storage_quota));
    } else {
        splash.set_sandbox_dir(cx, None);
        splash.set_storage_quota(cx, Some(0));
    }
    splash.set_host_caps(cx, settings.capabilities.clone());
    splash.set_host_prompts(cx, settings.host_prompts);
    splash.set_policy(cx, Some(settings.hosts.clone()), Some(settings.instruction_budget));
    splash.set_memory_bytes(cx, Some(settings.memory_bytes as usize));
    splash.set_time_budget(cx, settings.time_budget);
    if let Some(mut inner) = splash.borrow_mut() {
        inner.set_allow_net(settings.allow_net);
    }
}

/// Drops a `Splash` widget's `ScriptVm` isolate and strips host tags,
/// capabilities, and prompt permissions so idle/evicted mini-apps reclaim memory.
pub fn release_isolate(splash: &SplashRef, cx: &mut Cx) {
    splash.set_host_tag(cx, None);
    splash.set_host_caps(cx, Vec::new());
    splash.set_host_prompts(cx, false);
    splash.set_text(cx, "");
}

#[cfg(test)]
mod tests {
    use super::*;
    use octosense_app_contract::{HostLimits, parse, policy};

    fn policy(capabilities: &[&str], hosts: &[&str], compute: serde_json::Value) -> AppPolicy {
        let manifest = parse(
            &serde_json::json!({
                "schema": 1, "id": "dev.example.counter", "version": "1", "name": "Counter",
                "integrity": {"bundle_blake3": ""}, "capabilities": capabilities,
                "network": {"hosts": hosts}, "storage": {"max_bytes": 1u64 << 40},
                "compute": compute,
            })
            .to_string(),
        )
        .unwrap();
        policy::resolve(&manifest, &HostLimits::default().with_require_signature(false)).unwrap()
    }

    /// Never wider than the policy, field by field.
    fn assert_within(settings: &IsolateSettings, policy: &AppPolicy) {
        assert!(settings.capabilities.iter().all(|c| policy.allows(c)), "{settings:?}");
        assert!(settings.hosts.iter().all(|h| policy.allows_host(h)), "{settings:?}");
        assert!(!settings.allow_net || (policy.allows("net") && !policy.hosts.is_empty()));
        assert!(!settings.host_prompts || policy.may_prompt);
        assert!(settings.storage_quota <= policy.storage_bytes);
        assert!(settings.instruction_budget <= policy.instruction_budget);
        assert!(settings.memory_bytes <= policy.memory_bytes);
    }

    #[test]
    fn settings_are_exactly_the_policy() {
        let root = Path::new("/rinx/miniapps/acct");
        let cases = [
            policy(&[], &[], serde_json::json!({})),
            policy(&["storage"], &[], serde_json::json!({})),
            policy(&["net"], &[], serde_json::json!({})),
            policy(&["net", "storage", "prompt"], &["api.example.com"], serde_json::json!({})),
            policy(&["matrix.send_message"], &[], serde_json::json!({"instruction_budget": 10, "memory_bytes": 4096})),
        ];
        for policy in &cases {
            let settings = IsolateSettings::for_app(policy, root);
            assert_within(&settings, policy);
            assert_eq!(settings.capabilities, policy.capabilities.iter().cloned().collect::<Vec<_>>());
            assert_eq!(settings.hosts, policy.hosts.iter().cloned().collect::<Vec<_>>());
            assert_eq!(settings.allow_storage, policy.allows("storage"));
            assert_eq!(settings.storage_quota, if settings.allow_storage { policy.storage_bytes } else { 0 });
            assert_eq!(settings.instruction_budget, policy.instruction_budget);
            assert_eq!(settings.memory_bytes, policy.memory_bytes);
            assert_eq!(settings.host_prompts, policy.may_prompt);
            assert_eq!(settings.jail_root, root.join("dev.example.counter"));
        }
    }

    #[test]
    fn storage_requires_a_grant_and_separates_trust_and_accounts() {
        let base = tempfile::tempdir().unwrap();
        let trusted = storage_root_for(base.path(), "@a", true);
        let developer = storage_root_for(base.path(), "@a", false);
        assert_eq!(trusted, base.path().join("miniapps/4061"));
        assert_eq!(developer, base.path().join("miniapps/developer-storage/4061"));
        assert!(!developer.starts_with(&trusted));
        assert_ne!(developer, storage_root_for(base.path(), "@b", false));
        let denied = IsolateSettings::for_app(&policy(&[], &[], serde_json::json!({})), &trusted);
        prepare_jail(&denied).unwrap();
        assert_eq!(denied.storage_quota, 0);
        assert!(!trusted.exists());
        let granted = IsolateSettings::for_app(&policy(&["storage"], &[], serde_json::json!({})), &developer);
        prepare_jail(&granted).unwrap();
        assert!(granted.jail_root.is_dir());
        assert!(!denied.jail_root.exists());
    }

    #[test]
    fn host_ceilings_clamp_what_the_app_asks() {
        let limits = HostLimits::default();
        let policy = policy(&["storage"], &[], serde_json::json!({"instruction_budget": u64::MAX, "memory_bytes": u64::MAX}));
        let settings = IsolateSettings::for_app(&policy, Path::new("/r"));
        assert_eq!(settings.storage_quota, limits.max_storage_bytes);
        assert_eq!(settings.instruction_budget, limits.max_instruction_budget);
        assert_eq!(settings.memory_bytes, limits.max_memory_bytes);
    }

    #[test]
    fn net_without_hosts_and_no_prompt_capability_grant_nothing() {
        let settings = IsolateSettings::for_app(&policy(&["net"], &[], serde_json::json!({})), Path::new("/r"));
        assert!(!settings.allow_net);
        assert!(settings.hosts.is_empty());
        assert!(!settings.host_prompts);
    }

    #[test]
    fn serving_the_bundle_adds_only_its_loopback_origin() {
        let policy = policy(&["storage"], &[], serde_json::json!({}));
        let mut settings = IsolateSettings::for_app(&policy, Path::new("/r"));
        let before = settings.clone();
        settings.serve_bundle("127.0.0.1:4321".into(), false);
        assert_eq!(settings.hosts, ["127.0.0.1:4321"]);
        assert_eq!(settings.capabilities, ["storage"]);
        assert!(!settings.allow_net);
        assert_eq!(
            (settings.storage_quota, settings.instruction_budget, settings.memory_bytes, settings.host_prompts, settings.jail_root.clone()),
            (before.storage_quota, before.instruction_budget, before.memory_bytes, before.host_prompts, before.jail_root.clone()),
        );
        let mut card = before.clone();
        card.serve_bundle("127.0.0.1:4321".into(), true);
        card.grant_l0_event();
        assert_eq!(card.capabilities, ["storage", "rinx.event"]);
        assert!(!card.allow_net);
        let mut plain = before;
        plain.grant_l0_event();
        assert!(plain.hosts.is_empty() && !plain.allow_net);
        assert_eq!(plain.capabilities, ["storage", "rinx.event"]);
    }

    #[test]
    fn only_a_system_app_gets_the_longer_time_budget() {
        let policy = policy(&["storage"], &[], serde_json::json!({}));
        let installed = IsolateSettings::for_app(&policy, Path::new("/r"));
        assert_eq!(installed.time_budget, Some(Duration::from_secs(2)));
        let mut system = installed.clone();
        system.system_app();
        assert_eq!(system.time_budget, Some(SYSTEM_APP_TIME_BUDGET));
        assert_eq!(IsolateSettings { time_budget: installed.time_budget, ..system }, installed);
    }

    #[test]
    fn parked_isolate_reclamation_policy_is_bounded_and_releases_heap() {
        use makepad_widgets::*;
        assert_eq!(PARKED_ISOLATE_IDLE_TTL, Duration::from_secs(120));
        assert_eq!(MAX_PARKED_ISOLATES, 2);
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let card = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::i18n::install(vm);
            let value = vm.eval(script! {
                use mod.prelude.widgets.*
                use mod.widgets.*
                Splash{}
            });
            let widget = WidgetRef::script_from_value(vm, value);
            widget.register_as_ui_root(vm);
            widget.as_splash()
        });
        card.set_host_tag(&mut cx, Some("tag".to_owned()));
        card.set_text(&mut cx, r#"value := Label{text:"hi"}"#);
        assert!(card.isolate_heap_key(&mut cx).is_some());
        release_isolate(&card, &mut cx);
        assert!(card.isolate_heap_key(&mut cx).is_none());
    }
}
