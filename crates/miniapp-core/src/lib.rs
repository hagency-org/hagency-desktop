//! Portable contracts shared by standalone and embedded mini-app hosts.
pub mod matrix;

use serde_json::Value;
use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Instant,
};

pub const MAX_REQUEST_BYTES: usize = 256 * 1024;
pub const MAX_REPLY_BYTES: usize = 2 * 1024 * 1024;

/// Identity is assigned by the embedding host, never deserialized from script arguments.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct InstanceId {
    pub app: String,
    pub account: String,
    pub room: Option<String>,
    pub generation: u64,
}

/// Revocation is shared with asynchronous work, so closing an instance also
/// invalidates already queued requests and replies.
#[derive(Clone, Debug)]
pub struct Lease {
    identity: InstanceId,
    services: BTreeSet<String>,
    rooms: BTreeSet<String>,
    expires: Instant,
    alive: Arc<AtomicBool>,
    authority: Arc<AtomicU64>,
    epoch: u64,
}

#[derive(Clone, Debug, Default)]
pub struct SessionAuthority(Arc<AtomicU64>);
impl SessionAuthority {
    /// Only the issuing authority may extend a naturally expired grant.
    /// Work already dispatched keeps its original deadline. Both copies
    /// share revocation, and the new one cannot widen the reviewed scope.
    pub fn renew_expired(
        &self, lease: &Lease, account: &str, services: &BTreeSet<String>,
        rooms: &BTreeSet<String>, expires: Instant,
    ) -> Option<Lease> {
        let now = Instant::now();
        if !Arc::ptr_eq(&self.0, &lease.authority) || now < lease.expires || expires <= now
            || services != &lease.services || rooms != &lease.rooms
        {
            return None;
        }
        let renewed = Lease { expires, ..lease.clone() };
        renewed.check(account).ok()?;
        Some(renewed)
    }

    pub fn invalidate(&self) {
        self.0.fetch_add(1, Ordering::AcqRel);
    }
    pub fn issue(
        &self,
        identity: InstanceId,
        services: BTreeSet<String>,
        rooms: BTreeSet<String>,
        expires: Instant,
    ) -> Lease {
        Lease {
            identity,
            services,
            rooms,
            expires,
            alive: Arc::new(AtomicBool::new(true)),
            authority: self.0.clone(),
            epoch: self.0.load(Ordering::Acquire),
        }
    }
}

impl Lease {
    /// Called only after the host has intersected requested and approved grants.
    pub fn new(
        identity: InstanceId,
        services: BTreeSet<String>,
        rooms: BTreeSet<String>,
        expires: Instant,
    ) -> Self {
        SessionAuthority::default().issue(identity, services, rooms, expires)
    }
    pub fn identity(&self) -> &InstanceId {
        &self.identity
    }
    pub fn services(&self) -> &BTreeSet<String> {
        &self.services
    }
    /// Fixed host-issued expiry. Reading it never renews package authority.
    pub fn expires(&self) -> Instant { self.expires }
    /// Compare the issuing session without reviving a revoked instance.
    pub fn same_session(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.authority, &other.authority) && self.epoch == other.epoch
            && self.authority.load(Ordering::Acquire) == self.epoch
            && self.identity.account == other.identity.account
            && self.identity.app == other.identity.app && self.identity.room == other.identity.room
            && self.services == other.services && self.rooms == other.rooms
    }
    pub fn revoke(&self) {
        self.alive.store(false, Ordering::Release);
    }
    pub fn check(&self, account: &str) -> Result<(), String> {
        if !self.alive.load(Ordering::Acquire)
            || Instant::now() >= self.expires
            || self.authority.load(Ordering::Acquire) != self.epoch
        {
            return Err("Mini-app authorization expired".into());
        }
        if account != self.identity.account {
            return Err("Mini-app account changed".into());
        }
        Ok(())
    }
    pub fn authorize(
        &self,
        account: &str,
        service: &str,
        room: Option<&str>,
    ) -> Result<(), String> {
        self.check(account)?;
        if !self.services.contains(service) {
            return Err(format!("Mini app was not granted {service}"));
        }
        if let Some(room) = room {
            if !self.rooms.contains(room) {
                return Err("Mini app was not granted access to this room".into());
            }
        }
        Ok(())
    }
    pub fn permits_room(&self, room: &str) -> bool {
        self.rooms.contains(room)
    }
    /// Return a lease with an updated room allowlist sharing this lease's
    /// revocation flag, authority epoch, identity, services and expiry.
    pub fn with_rooms(&self, rooms: BTreeSet<String>) -> Self {
        Self {
            identity: self.identity.clone(),
            services: self.services.clone(),
            rooms,
            expires: self.expires,
            alive: self.alive.clone(),
            authority: self.authority.clone(),
            epoch: self.epoch,
        }
    }
}

pub fn parse_arguments(json: &str) -> Result<Value, String> {
    if json.len() > MAX_REQUEST_BYTES {
        return Err("Mini-app request is too large".into());
    }
    let value: Value =
        serde_json::from_str(json).map_err(|e| format!("Invalid service arguments: {e}"))?;
    if !value.is_object() {
        return Err("Service arguments must be an object".into());
    }
    Ok(value)
}

struct LimitCounter {
    len: usize,
    limit: usize,
    exceeded: bool,
}

impl LimitCounter {
    fn new(limit: usize) -> Self {
        Self {
            len: 0,
            limit,
            exceeded: false,
        }
    }
}

impl std::io::Write for LimitCounter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.len = self.len.saturating_add(buf.len());
        if self.len > self.limit {
            self.exceeded = true;
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Serialized payload exceeds size limit",
            ));
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Validates an already-parsed argument `Value` (must be a JSON object whose
/// serialized size fits within `MAX_REQUEST_BYTES`) without allocating a `String`
/// or re-parsing JSON.
pub fn validate_arguments(value: &Value) -> Result<(), String> {
    if !value.is_object() {
        return Err("Service arguments must be an object".into());
    }
    let mut counter = LimitCounter::new(MAX_REQUEST_BYTES);
    serde_json::to_writer(&mut counter, value)
        .map_err(|_| "Mini-app request is too large".to_owned())
}

pub fn bounded_reply(value: Value) -> Result<Value, String> {
    let mut counter = LimitCounter::new(MAX_REPLY_BYTES);
    match serde_json::to_writer(&mut counter, &value) {
        Ok(()) => Ok(value),
        Err(_) if counter.exceeded => Err("Mini-app response is too large".into()),
        Err(e) => Err(e.to_string()),
    }
}

/// One asynchronous response or stream item. A provider must finish a request
/// exactly once; dropping its receiver cancels delivery to a departed app.
#[derive(Debug)]
pub enum ServiceEvent {
    Data(Value),
    Complete(Result<Value, String>),
}

/// The Octos connection is supplied by the host. It carries no Matrix tokens
/// and does not own or spawn a kernel merely because a mini app is opened.
pub trait OctosProvider: Send + Sync {
    fn request(
        &self,
        lease: Lease,
        service: &str,
        args: Value,
        reply: std::sync::mpsc::SyncSender<ServiceEvent>,
    ) -> Result<(), String>;
    /// Called by native host approval UI, never by script service arguments.
    fn decide(
        &self,
        lease: Lease,
        approval: &str,
        approve: bool,
        reply: std::sync::mpsc::SyncSender<ServiceEvent>,
    ) -> Result<(), String>;
    fn close(&self, identity: &InstanceId);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    fn lease() -> Lease {
        Lease::new(
            InstanceId {
                app: "test".into(),
                account: "@alice:example.org".into(),
                room: Some("!allowed:example.org".into()),
                generation: 7,
            },
            ["matrix.read_messages".into()].into(),
            ["!allowed:example.org".into()].into(),
            Instant::now() + Duration::from_secs(60),
        )
    }
    #[test]
    fn queued_work_observes_revocation_and_account_changes() {
        let original = lease();
        let queued = original.clone();
        assert!(queued.check("@bob:example.org").is_err());
        assert!(queued.check("@alice:example.org").is_ok());
        original.revoke();
        assert!(queued.check("@alice:example.org").is_err());
    }
    #[test]
    fn read_scope_cannot_be_used_to_publish_or_read_another_room() {
        let lease = lease();
        let account = "@alice:example.org";
        assert!(
            lease
                .authorize(
                    account,
                    "matrix.read_messages",
                    Some("!allowed:example.org")
                )
                .is_ok()
        );
        assert!(
            lease
                .authorize(account, "matrix.send_message", Some("!allowed:example.org"))
                .is_err()
        );
        assert!(
            lease
                .authorize(account, "matrix.read_messages", Some("!other:example.org"))
                .is_err()
        );
        assert!(lease.authorize(account, "octos.turn.start", None).is_err());
    }
    #[test]
    fn script_arguments_cannot_supply_host_identity() {
        assert!(parse_arguments("[]").is_err());
        let lease = lease();
        let _forged = parse_arguments(
            r#"{"account":"@alice:example.org","room":"!allowed:example.org","generation":7}"#,
        )
        .unwrap();
        assert!(lease.check("@bob:example.org").is_err());
    }
    #[test]
    fn bounded_reply_enforces_limit_without_allocating_json_buffer() {
        let small = serde_json::json!({"ok": true});
        assert_eq!(bounded_reply(small.clone()).unwrap(), small);

        // JSON string encoding adds two surrounding quotes (`"..."`).
        let exact = Value::String("a".repeat(MAX_REPLY_BYTES - 2));
        assert!(bounded_reply(exact).is_ok());

        let oversized = Value::String("a".repeat(MAX_REPLY_BYTES - 1));
        assert_eq!(
            bounded_reply(oversized).unwrap_err(),
            "Mini-app response is too large"
        );
    }
}
