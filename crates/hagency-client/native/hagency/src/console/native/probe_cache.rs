//! Short-lived cache for display-only provider CLI probes (Coding Agents list
//! readiness and model pickers). Never used for enrollment, publication or
//! launch proofs: those always observe fresh provider state.
use crate::console::owner_provider::ProviderPaths;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

pub(super) const DISPLAY_PROBE_TTL: Duration = Duration::from_secs(30);

type FileStamp = Option<(u128, u64)>;

fn file_stamp(path: &Path) -> FileStamp {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some((modified, meta.len()))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ClaudeReadinessKey {
    home: PathBuf,
    codex_home: PathBuf,
    credential_ref: String,
    revision: String,
    settings: FileStamp,
    credentials: FileStamp,
    claude_json: FileStamp,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ClaudeModelsKey {
    readiness: ClaudeReadinessKey,
    executable: Option<PathBuf>,
    executable_stamp: FileStamp,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CodexModelsKey {
    home: PathBuf,
    codex_home: PathBuf,
    credential_ref: String,
    revision: String,
    executable: PathBuf,
    executable_stamp: FileStamp,
    auth: FileStamp,
    config: FileStamp,
}

struct Entry<K, V> {
    key: K,
    value: V,
    stored_at: Instant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AntigravityReadinessKey {
    home: PathBuf,
    codex_home: PathBuf,
    credential_ref: String,
    revision: String,
    settings: FileStamp,
    install_id: FileStamp,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AntigravityModelsKey {
    readiness: AntigravityReadinessKey,
    executable: Option<PathBuf>,
    executable_stamp: FileStamp,
}

#[derive(Default)]
pub(super) struct ProviderProbeCache {
    claude_readiness: Option<Entry<ClaudeReadinessKey, &'static str>>,
    claude_models: Option<Entry<ClaudeModelsKey, Value>>,
    codex_models: Option<Entry<CodexModelsKey, Value>>,
    antigravity_readiness: Option<Entry<AntigravityReadinessKey, &'static str>>,
    antigravity_models: Option<Entry<AntigravityModelsKey, Value>>,
}

pub(super) fn claude_readiness_key(paths: &ProviderPaths, revision: &str) -> ClaudeReadinessKey {
    ClaudeReadinessKey {
        home: paths.home.clone(),
        codex_home: paths.codex_home.clone(),
        credential_ref: paths.credential_ref.clone(),
        revision: revision.to_owned(),
        settings: file_stamp(&paths.codex_home.join("settings.json")),
        credentials: file_stamp(&paths.codex_home.join(".credentials.json")),
        claude_json: file_stamp(&paths.home.join(".claude.json")),
    }
}

pub(super) fn claude_models_key(
    paths: &ProviderPaths,
    expected_revision: &str,
    executable: Option<&Path>,
) -> ClaudeModelsKey {
    ClaudeModelsKey {
        readiness: claude_readiness_key(paths, expected_revision),
        executable: executable.map(Path::to_path_buf),
        executable_stamp: executable.and_then(file_stamp),
    }
}

pub(super) fn codex_models_key(
    paths: &ProviderPaths,
    expected_revision: &str,
    executable: &Path,
) -> CodexModelsKey {
    CodexModelsKey {
        home: paths.home.clone(),
        codex_home: paths.codex_home.clone(),
        credential_ref: paths.credential_ref.clone(),
        revision: expected_revision.to_owned(),
        executable: executable.to_path_buf(),
        executable_stamp: file_stamp(executable),
        auth: file_stamp(&paths.codex_home.join("auth.json")),
        config: file_stamp(&paths.codex_home.join("config.toml")),
    }
}

pub(super) fn antigravity_readiness_key(
    paths: &ProviderPaths,
    revision: &str,
) -> AntigravityReadinessKey {
    AntigravityReadinessKey {
        home: paths.home.clone(),
        codex_home: paths.codex_home.clone(),
        credential_ref: paths.credential_ref.clone(),
        revision: revision.to_owned(),
        settings: file_stamp(&paths.codex_home.join("settings.json")),
        install_id: file_stamp(&paths.codex_home.join("installation_id")),
    }
}

pub(super) fn antigravity_models_key(
    paths: &ProviderPaths,
    expected_revision: &str,
    executable: Option<&Path>,
) -> AntigravityModelsKey {
    AntigravityModelsKey {
        readiness: antigravity_readiness_key(paths, expected_revision),
        executable: executable.map(Path::to_path_buf),
        executable_stamp: executable.and_then(file_stamp),
    }
}

impl ProviderProbeCache {
    pub(super) fn get_claude_readiness(
        &self,
        key: &ClaudeReadinessKey,
        now: Instant,
    ) -> Option<&'static str> {
        let entry = self.claude_readiness.as_ref()?;
        (entry.key == *key && now.saturating_duration_since(entry.stored_at) < DISPLAY_PROBE_TTL)
            .then_some(entry.value)
    }

    pub(super) fn put_claude_readiness(
        &mut self,
        key: ClaudeReadinessKey,
        readiness: &'static str,
        now: Instant,
    ) {
        if readiness == "api_key" || readiness == "subscription" {
            self.claude_readiness = Some(Entry {
                key,
                value: readiness,
                stored_at: now,
            });
        }
    }

    pub(super) fn get_claude_models(&self, key: &ClaudeModelsKey, now: Instant) -> Option<Value> {
        let entry = self.claude_models.as_ref()?;
        (entry.key == *key && now.saturating_duration_since(entry.stored_at) < DISPLAY_PROBE_TTL)
            .then(|| entry.value.clone())
    }

    pub(super) fn put_claude_models(&mut self, key: ClaudeModelsKey, value: Value, now: Instant) {
        self.claude_models = Some(Entry {
            key,
            value,
            stored_at: now,
        });
    }

    pub(super) fn get_codex_models(&self, key: &CodexModelsKey, now: Instant) -> Option<Value> {
        let entry = self.codex_models.as_ref()?;
        (entry.key == *key && now.saturating_duration_since(entry.stored_at) < DISPLAY_PROBE_TTL)
            .then(|| entry.value.clone())
    }

    pub(super) fn put_codex_models(&mut self, key: CodexModelsKey, value: Value, now: Instant) {
        self.codex_models = Some(Entry {
            key,
            value,
            stored_at: now,
        });
    }

    pub(super) fn get_antigravity_readiness(
        &self,
        key: &AntigravityReadinessKey,
        now: Instant,
    ) -> Option<&'static str> {
        let entry = self.antigravity_readiness.as_ref()?;
        (entry.key == *key && now.saturating_duration_since(entry.stored_at) < DISPLAY_PROBE_TTL)
            .then_some(entry.value)
    }

    pub(super) fn put_antigravity_readiness(
        &mut self,
        key: AntigravityReadinessKey,
        readiness: &'static str,
        now: Instant,
    ) {
        if readiness == "api_key" || readiness == "subscription" {
            self.antigravity_readiness = Some(Entry {
                key,
                value: readiness,
                stored_at: now,
            });
        }
    }

    pub(super) fn get_antigravity_models(
        &self,
        key: &AntigravityModelsKey,
        now: Instant,
    ) -> Option<Value> {
        let entry = self.antigravity_models.as_ref()?;
        (entry.key == *key && now.saturating_duration_since(entry.stored_at) < DISPLAY_PROBE_TTL)
            .then(|| entry.value.clone())
    }

    pub(super) fn put_antigravity_models(
        &mut self,
        key: AntigravityModelsKey,
        value: Value,
        now: Instant,
    ) {
        self.antigravity_models = Some(Entry {
            key,
            value,
            stored_at: now,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn paths(dir: &Path) -> ProviderPaths {
        let home = dir.join("home");
        let codex_home = dir.join("config");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&codex_home).unwrap();
        ProviderPaths {
            home,
            codex_home,
            credential_ref: "ref-1".into(),
            shared: true,
        }
    }

    #[test]
    fn probe_cache_honours_ttl_skips_unknown_and_invalidates_on_file_edit() {
        let dir = tempfile::tempdir().unwrap();
        let p = paths(dir.path());
        let mut cache = ProviderProbeCache::default();
        let t0 = Instant::now();

        let key1 = claude_readiness_key(&p, "rev-a");
        cache.put_claude_readiness(key1.clone(), "unknown", t0);
        assert_eq!(cache.get_claude_readiness(&key1, t0), None);

        cache.put_claude_readiness(key1.clone(), "subscription", t0);
        assert_eq!(
            cache.get_claude_readiness(&key1, t0 + Duration::from_secs(10)),
            Some("subscription")
        );
        assert_eq!(
            cache.get_claude_readiness(&key1, t0 + DISPLAY_PROBE_TTL),
            None
        );

        // Editing settings.json changes the key stamp and immediately invalidates the cache.
        std::fs::write(p.codex_home.join("settings.json"), r#"{"env":{}}"#).unwrap();
        let key2 = claude_readiness_key(&p, "rev-a");
        assert_ne!(key1, key2);
        assert_eq!(cache.get_claude_readiness(&key2, t0), None);

        // Model caches behave identically for Claude and Codex.
        let exe = dir.path().join("bin");
        std::fs::write(&exe, "v1").unwrap();
        let ck1 = codex_models_key(&p, "rev-c", &exe);
        cache.put_codex_models(ck1.clone(), json!({"runtime": "codex", "models": []}), t0);
        assert!(cache.get_codex_models(&ck1, t0 + Duration::from_secs(5)).is_some());
        std::fs::write(p.codex_home.join("auth.json"), "changed").unwrap();
        let ck2 = codex_models_key(&p, "rev-c", &exe);
        assert_eq!(cache.get_codex_models(&ck2, t0), None);
    }
}
