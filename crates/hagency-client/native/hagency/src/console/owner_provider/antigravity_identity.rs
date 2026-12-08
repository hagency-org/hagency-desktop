//! Bind an explicitly connected local Google Gemini Antigravity (`agy`)
//! installation to a verified provider account proof without persisting or
//! copying credentials.
use super::{ProviderError, ProviderPaths, failure};
use hagency_agent_local::runtime::{Kind, antigravity_probe, antigravity_uses_default_config};
use hagency_runtime::antigravity::DiscoveredModel;
use hagency_store::owner_resources::VerifiedProviderAccount;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{path::Path, time::Instant};

fn unavailable() -> ProviderError {
    failure(409, "provider_identity_unavailable")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::console) enum AntigravitySignIn {
    Subscription,
    ApiKey,
    VertexAdc,
}

impl AntigravitySignIn {
    pub(in crate::console) fn readiness(self) -> &'static str {
        match self {
            Self::ApiKey => "api_key",
            Self::Subscription | Self::VertexAdc => "subscription",
        }
    }
}

fn read_settings(config: &Path) -> Option<Value> {
    let bytes = std::fs::read(config.join("settings.json")).ok()?;
    if bytes.len() > 1024 * 1024 {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

fn read_installation_id(home: &Path, config: &Path) -> Option<String> {
    for candidate in [
        config.join("installation_id"),
        home.join(".gemini")
            .join("antigravity-cli")
            .join("installation_id"),
    ] {
        if let Ok(raw) = std::fs::read_to_string(&candidate) {
            let trimmed = raw.trim();
            if !trimmed.is_empty()
                && trimmed.len() <= 128
                && trimmed
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            {
                return Some(trimmed.to_ascii_lowercase());
            }
        }
    }
    None
}

fn classify_sign_in(paths: &ProviderPaths) -> (AntigravitySignIn, &'static str, String) {
    let settings = read_settings(&paths.codex_home);
    let provider_setting = settings
        .as_ref()
        .and_then(|s| s.get("modelProvider"))
        .and_then(Value::as_str);

    if let Ok(key) = std::env::var("GEMINI_API_KEY") {
        if !key.trim().is_empty() && (provider_setting.is_none() || provider_setting == Some("gemini")) {
            let digest = format!(
                "{:x}",
                Sha256::digest(format!("google.gemini_api:{}", key.trim()).as_bytes())
            );
            return (AntigravitySignIn::ApiKey, "google.gemini_api", digest);
        }
    }

    let adc_env = std::env::var("AGY_ADC_AUTH")
        .ok()
        .is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1");
    let gcp_project = settings
        .as_ref()
        .and_then(|s| s.pointer("/gcp/project"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| {
            std::env::var("GOOGLE_CLOUD_PROJECT")
                .ok()
                .filter(|s| !s.trim().is_empty())
        });
    if adc_env || (provider_setting == Some("vertex") && gcp_project.is_some()) {
        let subject = gcp_project.unwrap_or_else(|| "adc-default".to_owned());
        return (AntigravitySignIn::VertexAdc, "google.vertex_adc", subject);
    }

    let install_id = read_installation_id(&paths.home, &paths.codex_home).unwrap_or_else(|| {
        format!(
            "{:x}",
            Sha256::digest(paths.codex_home.to_string_lossy().as_bytes())
        )
    });
    let subject = hagency_core::canonical::encode(&json!({
        "installation": install_id,
        "home": paths.codex_home.to_string_lossy(),
    }))
    .unwrap_or(install_id);
    (
        AntigravitySignIn::Subscription,
        "google.antigravity",
        subject,
    )
}

/// Observe a live, authenticated `agy acp` installation and mint a bounded
/// `VerifiedProviderAccount` proof plus its live discovered model catalog.
pub(in crate::console) async fn observe(
    paths: &ProviderPaths,
    deadline: Instant,
) -> Result<(VerifiedProviderAccount, AntigravitySignIn, Vec<DiscoveredModel>), ProviderError> {
    let executable = super::external::executable(Kind::Antigravity)?;
    let config_opt = if antigravity_uses_default_config(&paths.home, &paths.codex_home) {
        None
    } else {
        Some(paths.codex_home.as_path())
    };
    let probe = antigravity_probe(&executable, &paths.home, config_opt)
        .await
        .map_err(|err| match err {
            hagency_agent_local::codex::Error::Protocol(
                hagency_agent_local::runtime::ANTIGRAVITY_VERSION_REQUIRED,
            ) => failure(409, "antigravity_version_unsupported"),
            _ => unavailable(),
        })?;
    if !probe.authenticated || Instant::now() >= deadline {
        return Err(unavailable());
    }
    let (sign_in, provider, subject) = classify_sign_in(paths);
    let proof = VerifiedProviderAccount::new("antigravity", provider, &subject, deadline)
        .map_err(|_| unavailable())?;
    Ok((proof, sign_in, probe.models))
}

/// Display-only readiness & live model probe for Coding Agents inventory.
pub(in crate::console) async fn probe_status(
    paths: &ProviderPaths,
) -> Result<(bool, &'static str, Vec<DiscoveredModel>), ProviderError> {
    let executable = super::external::executable(Kind::Antigravity)?;
    let config_opt = if antigravity_uses_default_config(&paths.home, &paths.codex_home) {
        None
    } else {
        Some(paths.codex_home.as_path())
    };
    let probe = antigravity_probe(&executable, &paths.home, config_opt)
        .await
        .map_err(|err| match err {
            hagency_agent_local::codex::Error::Protocol(
                hagency_agent_local::runtime::ANTIGRAVITY_VERSION_REQUIRED,
            ) => failure(409, "antigravity_version_unsupported"),
            _ => unavailable(),
        })?;
    if !probe.authenticated {
        return Ok((false, "unknown", Vec::new()));
    }
    let (sign_in, _, _) = classify_sign_in(paths);
    Ok((true, sign_in.readiness(), probe.models))
}
