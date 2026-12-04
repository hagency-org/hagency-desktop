//! The owner's own Google Gemini Antigravity (`agy`) configuration as the
//! account a shared pool is made from. Credentials stay with `agy` (macOS
//! Keychain / Vertex ADC / Gemini API key); Hagency never copies secrets.
use super::{
    AccountInventory, AccountModelQuery, AccountSummary, NamespaceEnrollment, NativeError,
    NativeManagement, failure, management::store_error,
};
use crate::console::owner_provider::{self, ProviderPaths};
use hagency_runtime::antigravity::DiscoveredModel;
use hagency_store::{
    management::{HostContext, Permission, Session},
    owner_resources::{OwnerResourceReceipt, VerifiedProviderAccount},
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// One Google Gemini Antigravity configuration per computer user in this version.
pub(super) const ACCOUNT: &str = "account_antigravity";
const KIND: &str = "local_configuration";
const SHARED_EFFORTS: [&str; 5] = ["medium", "low", "high", "xhigh", "max"];

fn revision(paths: &ProviderPaths) -> Result<String, NativeError> {
    hagency_core::canonical::digest(
        &json!({"version":1,"account":ACCOUNT,"selection":paths.credential_ref}),
    )
    .map_err(|_| failure(503, "management_unavailable"))
}

fn catalog(offered: &[DiscoveredModel]) -> Value {
    let mut rows: Vec<(String, String, Vec<String>, Option<String>, bool)> = Vec::new();
    for choice in offered {
        let candidates: Vec<Option<String>> = if choice.efforts.is_empty() {
            vec![None]
        } else {
            choice.efforts.iter().cloned().map(Some).collect()
        };
        let qualifies = candidates.iter().any(|effort| {
            let profile = hagency_core::qualification::ModelProfile {
                framework: "antigravity".into(),
                model: choice.id.clone(),
                provider: None,
                reasoning: effort.clone(),
            };
            hagency_core::qualification::model(&profile).0.is_some()
        });
        if qualifies && !rows.iter().any(|(id, _, _, _, _)| id == &choice.id) {
            rows.push((
                choice.id.clone(),
                choice.label.clone(),
                choice.efforts.clone(),
                choice.default_effort.clone(),
                choice.is_default,
            ));
        }
    }
    if rows.is_empty() {
        let profile = hagency_core::qualification::ModelProfile {
            framework: "antigravity".into(),
            ..Default::default()
        };
        for choice in
            hagency_core::qualification::configuration_choices(&profile).unwrap_or_default()
        {
            if let Some((_, _, efforts, _, _)) =
                rows.iter_mut().find(|(id, _, _, _, _)| id == &choice.model)
            {
                if let Some(reasoning) = choice.reasoning {
                    if !efforts.contains(&reasoning) {
                        efforts.push(reasoning);
                    }
                }
            } else {
                let efforts = choice.reasoning.into_iter().collect();
                let label = choice.model.clone();
                rows.push((choice.model, label, efforts, None, false));
            }
        }
    }
    let any_default = rows.iter().any(|(_, _, _, _, is_default)| *is_default);
    let models: Vec<Value> = rows
        .iter()
        .take(32)
        .enumerate()
        .map(|(index, (id, label, known, default_hint, is_default))| {
            let taken: Vec<&str> = SHARED_EFFORTS
                .iter()
                .copied()
                .filter(|effort| known.iter().any(|level| level == effort))
                .collect();
            let supported: Vec<Value> = taken
                .iter()
                .map(|effort| json!({"reasoningEffort": effort, "description": ""}))
                .collect();
            let default_effort = default_hint
                .as_deref()
                .filter(|hint| taken.contains(hint))
                .or_else(|| taken.first().copied())
                .map(Value::from)
                .unwrap_or(Value::Null);
            json!({
                "id": id,
                "model": id,
                "displayName": label,
                "isDefault": if any_default { *is_default } else { index == 0 },
                "defaultReasoningEffort": default_effort,
                "supportedReasoningEfforts": supported,
            })
        })
        .collect();
    json!({
        "state": "connected",
        "authenticated": true,
        "accountVerified": true,
        "models": models,
    })
}

fn projected(offered: &[DiscoveredModel]) -> Value {
    let catalog = catalog(offered);
    let mut result = super::resource_onboarding::projection_for("antigravity", None, &catalog);
    result["ownEndpoint"] = json!(false);
    result
}

fn validate_model(
    input: &NamespaceEnrollment,
    offered: &[DiscoveredModel],
) -> Result<(), NativeError> {
    let projected = projected(offered);
    let row = projected["models"]
        .as_array()
        .and_then(|rows| {
            rows.iter()
                .find(|row| row["model"].as_str() == Some(input.model.as_str()))
        })
        .ok_or_else(|| failure(409, "provider_model_changed"))?;
    if !row["sharedReasoning"]
        .as_array()
        .is_some_and(|efforts| efforts.contains(&json!(input.reasoning)))
    {
        return Err(failure(409, "management_model_unqualified"));
    }
    Ok(())
}

impl NativeManagement {
    async fn antigravity_paths(&self, context: &HostContext) -> Result<ProviderPaths, NativeError> {
        #[cfg(not(feature = "resource-adoption"))]
        {
            let _ = context;
            Err(failure(409, "device_setup_required"))
        }
        #[cfg(feature = "resource-adoption")]
        {
            let console = &self.owner.0.host.console;
            let device = console
                .authorized_device()
                .await
                .map_err(crate::console::proof_refused(
                    failure,
                    401,
                    "owner_authorization_required",
                ))?;
            device
                .bearer()
                .map_err(|_| failure(401, "owner_authorization_required"))?;
            self.check_observation_device(context, &device)?;
            let root = console
                .0
                .server_login
                .state_directory()
                .ok_or_else(|| failure(503, "provider_directory_unavailable"))?;
            owner_provider::external::connected_paths(
                &root,
                device.origin(),
                device.issuer(),
                device.subject(),
                device.owner_mxid(),
                hagency_agent_local::runtime::Kind::Antigravity,
            )
            .map_err(|error| failure(error.status, error.code))
        }
    }

    async fn antigravity_observed(
        &self,
        context: &HostContext,
        expected_revision: Option<&str>,
        deadline: Instant,
    ) -> Result<(VerifiedProviderAccount, Vec<DiscoveredModel>), NativeError> {
        let paths = self.antigravity_paths(context).await?;
        if expected_revision
            .is_some_and(|expected| revision(&paths).ok().as_deref() != Some(expected))
        {
            return Err(failure(409, "provider_account_changed"));
        }
        let (proof, _, models) =
            owner_provider::antigravity_identity::observe(&paths, deadline)
                .await
                .map_err(|error| failure(error.status, error.code))?;
        let current = self.antigravity_paths(context).await?;
        if current.home != paths.home
            || current.codex_home != paths.codex_home
            || current.credential_ref != paths.credential_ref
        {
            return Err(failure(409, "provider_account_changed"));
        }
        Ok((proof, models))
    }

    /// Proof for an Antigravity pool resource: publication, re-check, and resume.
    pub(super) async fn antigravity_resource_proof(
        &self,
        context: &HostContext,
        session: &Session,
    ) -> Result<VerifiedProviderAccount, NativeError> {
        let deadline = session
            .valid_until()
            .min(Instant::now() + Duration::from_secs(30));
        let (proof, _) = self.antigravity_observed(context, None, deadline).await?;
        Ok(proof)
    }

    async fn antigravity_account(
        &self,
        context: &HostContext,
        session: &Session,
    ) -> Option<AccountSummary> {
        if !self.account_enrollment_ready() {
            return None;
        }
        let paths = self.antigravity_paths(context).await.ok()?;
        let revision = revision(&paths).ok()?;
        let cache_key = super::probe_cache::antigravity_readiness_key(&paths, &revision);
        let cached = self
            .owner
            .0
            .provider_probe_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get_antigravity_readiness(&cache_key, Instant::now());
        let readiness = if let Some(readiness) = cached {
            readiness
        } else {
            let probed = tokio::time::timeout(
                Duration::from_secs(12),
                owner_provider::antigravity_identity::probe_status(&paths),
            )
            .await;
            let readiness = match probed {
                Ok(Ok((true, readiness, _))) => readiness,
                Ok(Ok((false, _, _))) => "unknown",
                Ok(Err(error)) => {
                    tracing::warn!(code = %error.code, "Antigravity status probe failed");
                    "unknown"
                }
                Err(_) => {
                    tracing::warn!(code = "antigravity_probe_timeout", "Antigravity status probe timed out");
                    "unknown"
                }
            };
            if readiness != "unknown" {
                self.owner
                    .0
                    .provider_probe_cache
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .put_antigravity_readiness(cache_key, readiness, Instant::now());
            }
            readiness
        };
        let count = self
            .framework_resource_count(context, session, "antigravity")
            .await;
        Some(AccountSummary {
            id: ACCOUNT.into(),
            kind: KIND,
            runtime: "antigravity".into(),
            state: "active".into(),
            ordinal: None,
            revision: Some(revision),
            profile: None,
            readiness,
            identity_key: None,
            resource_count: count,
        })
    }

    pub(super) async fn add_antigravity_account(
        &self,
        context: &HostContext,
        session: &Session,
        page: &mut AccountInventory,
        first: bool,
    ) {
        let listed = if first {
            let account = self.antigravity_account(context, session).await;
            let listed = account.is_some();
            if let Some(account) = account {
                page.accounts.insert(0, account);
            }
            listed
        } else {
            self.account_enrollment_ready() && self.antigravity_paths(context).await.is_ok()
        };
        if listed {
            page.accounts
                .retain(|row| !(row.kind == "resource_binding" && row.runtime == "antigravity"));
        }
    }

    pub(super) async fn antigravity_account_detail(
        &self,
        context: &HostContext,
        session: &Session,
        after: Option<String>,
    ) -> Result<AccountInventory, NativeError> {
        session
            .authorize(context, Permission::ReadAccounts)
            .map_err(store_error)?;
        let account = self
            .antigravity_account(context, session)
            .await
            .ok_or_else(|| failure(404, "management_not_found"))?;
        self.framework_account_detail(context, session, account, "antigravity", after)
            .await
    }

    pub(super) async fn antigravity_account_models(
        &self,
        input: AccountModelQuery,
    ) -> Result<Value, NativeError> {
        let _guard = self.owner.0.calls.lock().await;
        let (context, session) = self.authorized().await?;
        session
            .authorize(&context, Permission::ReadAccountModels)
            .map_err(store_error)?;
        let paths = self.antigravity_paths(&context).await?;
        if revision(&paths)? != input.expected_revision {
            return Err(failure(409, "provider_account_changed"));
        }
        let executable = owner_provider::external::executable(
            hagency_agent_local::runtime::Kind::Antigravity,
        )
        .ok();
        let cache_key = super::probe_cache::antigravity_models_key(
            &paths,
            &input.expected_revision,
            executable.as_deref(),
        );
        let cached = self
            .owner
            .0
            .provider_probe_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get_antigravity_models(&cache_key, Instant::now());
        if let Some(provider) = cached {
            return Ok(json!({
                "protocol": hagency_store::management::PROTOCOL,
                "accountId": input.account_id,
                "revision": input.expected_revision,
                "enrollmentReady": self.account_enrollment_ready(),
                "provider": provider,
            }));
        }
        let deadline = session
            .valid_until()
            .min(Instant::now() + Duration::from_secs(30));
        let (_, offered) = self
            .antigravity_observed(&context, Some(&input.expected_revision), deadline)
            .await?;
        let (fresh, live) = self.authorized().await?;
        if fresh != context {
            return Err(failure(401, "management_scope_changed"));
        }
        live.authorize(&context, Permission::ReadAccountModels)
            .map_err(store_error)?;
        let provider = projected(&offered);
        self.owner
            .0
            .provider_probe_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .put_antigravity_models(cache_key, provider.clone(), Instant::now());
        Ok(json!({
            "protocol": hagency_store::management::PROTOCOL,
            "accountId": input.account_id,
            "revision": input.expected_revision,
            "enrollmentReady": self.account_enrollment_ready(),
            "provider": provider,
        }))
    }

    pub(super) async fn enroll_antigravity_resource(
        &self,
        input: NamespaceEnrollment,
        confirmed_until: Instant,
    ) -> Result<OwnerResourceReceipt, NativeError> {
        #[cfg(not(feature = "resource-adoption"))]
        {
            let _ = (input, confirmed_until);
            Err(failure(409, "device_setup_required"))
        }
        #[cfg(feature = "resource-adoption")]
        {
            let _guard = self.owner.0.calls.lock().await;
            let (context, session) = self.authorized().await?;
            let (registry, profile) = session
                .namespace_enrollment_registry(&context)
                .map_err(store_error)?;
            if Instant::now() >= confirmed_until {
                return Err(failure(403, "provider_confirmation_expired"));
            }
            let deadline = session
                .valid_until()
                .min(confirmed_until)
                .min(Instant::now() + Duration::from_secs(30));
            let (proof, offered) = self
                .antigravity_observed(&context, Some(&input.account.expected_revision), deadline)
                .await?;
            let (fresh, live) = self.authorized().await?;
            if fresh != context {
                return Err(failure(401, "management_scope_changed"));
            }
            live.authorize(&context, Permission::EnrollResources)
                .map_err(store_error)?;
            validate_model(&input, &offered)?;
            if Instant::now() >= confirmed_until {
                return Err(failure(403, "provider_confirmation_expired"));
            }
            let consent = registry
                .prepare_enrollment(
                    profile,
                    input.command_id,
                    proof,
                    input.model,
                    input.reasoning,
                    input.monthly_tokens,
                    deadline,
                )
                .map_err(store_error)?;
            let result = consent.approve().await;
            self.finish(&context, result, true).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projected_catalog_retains_live_gemini_and_claude_models_with_efforts() {
        let offered = vec![
            DiscoveredModel {
                id: "gemini-4-neon".into(),
                label: "Gemini 4 Neon".into(),
                efforts: vec!["low".into(), "medium".into(), "high".into(), "xhigh".into()],
                default_effort: Some("high".into()),
                is_default: true,
            },
            DiscoveredModel {
                id: "gemini-4-carbon".into(),
                label: "Gemini 4 Carbon".into(),
                efforts: vec!["low".into(), "medium".into(), "high".into()],
                default_effort: Some("medium".into()),
                is_default: false,
            },
            DiscoveredModel {
                id: "gemini-pro-orchestrator".into(),
                label: "Orchestrator (Carbon)".into(),
                efforts: Vec::new(),
                default_effort: None,
                is_default: false,
            },
            DiscoveredModel {
                id: "claude-opus-5-5".into(),
                label: "Claude Opus 5.5".into(),
                efforts: vec!["low".into(), "medium".into(), "high".into()],
                default_effort: Some("high".into()),
                is_default: false,
            },
            DiscoveredModel {
                id: "claude-sonnet-5-5".into(),
                label: "Claude Sonnet 5.5".into(),
                efforts: vec!["low".into(), "medium".into(), "high".into()],
                default_effort: Some("medium".into()),
                is_default: false,
            },
        ];
        let result = projected(&offered);
        let models = result["models"].as_array().unwrap();
        assert_eq!(models.len(), 5);
        assert_eq!(models[0]["model"], "gemini-4-neon");
        assert_eq!(models[0]["default"], true);
        assert_eq!(models[0]["sharedDefaultReasoning"], "high");
        assert_eq!(
            models[0]["sharedReasoning"],
            json!(["medium", "low", "high", "xhigh"])
        );
        assert_eq!(models[2]["model"], "gemini-pro-orchestrator");
        assert_eq!(models[2]["sharedReasoning"], json!([null]));
        assert_eq!(models[3]["model"], "claude-opus-5-5");
        assert_eq!(models[3]["sharedDefaultReasoning"], "high");
        assert_eq!(models[4]["model"], "claude-sonnet-5-5");
        assert_eq!(models[4]["sharedDefaultReasoning"], "medium");
    }
}
