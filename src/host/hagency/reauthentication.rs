//! Same-account device recovery. No token, path, account selector or
//! logout call: only a consumable native confirmation of the current SDK user.
use super::*;
pub(crate) const SERVICE: &str = "hagency.account.reauthenticate";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Recovery {
    Device,
    Matrix,
}

pub(crate) struct ReauthenticationConsent {
    pub(crate) recovery: Recovery,
    host: Host,
    lease: Lease,
    expires: Instant,
}
impl ReauthenticationConsent {
    pub(crate) fn account(&self) -> &str {
        &self.lease.identity().account
    }
    pub(crate) fn expired(&self) -> bool {
        Instant::now() >= self.expires
    }
    fn authorize(&self, account: &str) -> Result<(), String> {
        if self.expired() {
            return Err("account_confirmation_expired".into());
        }
        if self.host.0.retired.load(Ordering::Acquire)
            || self.host.0.identity != *self.lease.identity()
            || self.host.recovery() != Some(self.recovery)
        {
            return Err("management_scope_changed".into());
        }
        self.lease.authorize(account, SERVICE, None)
    }
    pub(crate) fn confirm(&self) -> Result<Recovery, String> {
        let account = self.host.check(&self.lease)?;
        self.authorize(&account)?;
        Ok(self.recovery)
    }

    pub(crate) async fn restore_device(self, pin: crate::matrix_context::SessionPin) -> Result<Value, String> {
        if self.confirm()? != Recovery::Device || !pin.is_current() || pin.owner().as_str() != self.account() {
            return Err("management_scope_changed".into());
        }
        let service = crate::hagency::backend::Service::for_current()?;
        if !pin.is_current() { return Err("management_scope_changed".into()); }
        let result = service.reauthorize_device(self.expires.min(self.lease.expires())).await;
        self.host.check(&self.lease)?;
        if !pin.is_current() { return Err("management_scope_changed".into()); }
        if let Err(code) = result {
            self.host.note_reauthentication_error(&code);
            return Err(code);
        }
        self.host.clear_recovery();
        self.host.invalidate_read_cache();
        Ok(json!({"state":"authorized"}))
    }
}
impl Host {
    pub(crate) fn reauthentication_consent(
        &self,
        lease: Lease,
        args: Value,
    ) -> Result<ReauthenticationConsent, String> {
        let _: Empty = parse(args)?;
        let account = self.check(&lease)?;
        let consent = ReauthenticationConsent {
            recovery: self.recovery().ok_or("management_scope_changed")?,
            host: self.clone(),
            lease,
            expires: Instant::now() + Duration::from_secs(60),
        };
        consent.authorize(&account)?;
        Ok(consent)
    }
    fn recovery(&self) -> Option<Recovery> {
        *self.0.recovery.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(super) fn clear_recovery(&self) {
        self.0.recovery.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
    pub(super) fn note_reauthentication_error(&self, error: &str) {
        let reason = match error {
            "native_resume_missing" | "native_resume_revoked" => Recovery::Device,
            "matrix_sign_in_required" | "matrix_authorization_required" | "matrix_oauth_sign_in_required" => Recovery::Matrix,
            _ => return,
        };
        *self.0.recovery.lock().unwrap_or_else(|e| e.into_inner()) = Some(reason);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (Host, rinx_miniapp_core::SessionAuthority, Lease) {
        let authority = rinx_miniapp_core::SessionAuthority::default();
        let identity = InstanceId {
            app: octosense_app_contract::hagency::APP_ID.into(),
            account: "@owner:test".into(),
            room: None,
            generation: 7,
        };
        let lease = authority.issue(
            identity.clone(),
            [SERVICE.into()].into(),
            Default::default(),
            Instant::now() + Duration::from_secs(60),
        );
        let host = Host(Arc::new(Inner {
            digest: "a".repeat(64),
            identity,
            epoch: 0,
            retired: AtomicBool::new(false),
            recovery: Default::default(),
            initialising: Default::default(),
            manager: Default::default(),
            grant_access: Default::default(),
            read_cache: Default::default(),
        }));
        (host, authority, lease)
    }
    #[test]
    fn reauthentication_is_closed_scoped_and_requires_original_native_failure() {
        for bad in [
            json!({"account":"@other:test"}),
            json!({"token":"secret"}),
            json!({"origin":"https://other.test"}),
            json!({"approved":true}),
            json!(null),
        ] {
            assert!(parse::<Empty>(bad).is_err());
        }
        assert!(parse::<Empty>(json!({})).is_ok());
        let (host, _authority, lease) = fixture();
        let consent = ReauthenticationConsent {
            recovery: Recovery::Device,
            host: host.clone(),
            lease,
            expires: Instant::now() + Duration::from_secs(60),
        };
        assert!(consent.authorize("@owner:test").is_err());
        host.note_reauthentication_error("server_unavailable");
        assert!(consent.authorize("@owner:test").is_err());
        host.note_reauthentication_error("native_resume_missing");
        assert!(consent.authorize("@owner:test").is_ok());
        assert!(consent.authorize("@other:test").is_err());
        host.note_reauthentication_error("matrix_authorization_unavailable");
        assert_eq!(host.recovery(), Some(Recovery::Device));
        host.note_reauthentication_error("matrix_authorization_required");
        assert_eq!(host.recovery(), Some(Recovery::Matrix));
        assert!(consent.authorize("@owner:test").is_err());
        host.note_reauthentication_error("native_resume_revoked");
        assert!(consent.authorize("@owner:test").is_ok());
        host.retire();
        assert!(consent.authorize("@owner:test").is_err());
    }
    #[test]
    fn reauthentication_old_package_and_expired_confirmation_stay_denied() {
        let (host, authority, lease) = fixture();
        host.note_reauthentication_error("native_resume_revoked");
        let mut consent = ReauthenticationConsent {
            recovery: Recovery::Device,
            host,
            lease,
            expires: Instant::now() + Duration::from_secs(60),
        };
        assert!(consent.authorize("@owner:test").is_ok());
        consent.expires = Instant::now();
        assert!(consent.authorize("@owner:test").is_err());
        consent.expires = Instant::now() + Duration::from_secs(60);
        authority.invalidate();
        assert!(consent.authorize("@owner:test").is_err());
    }
}
