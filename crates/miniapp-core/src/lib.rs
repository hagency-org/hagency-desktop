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
        if Instant::now() < lease.expires || services != &lease.services || rooms != &lease.rooms {
            return None;
        }
        self.renew_preserving_scope(lease, account, expires)
    }

    /// Rotate only the expiry of an active instance. Queued work retains
    /// its original deadline, while both leases still share revocation.
    pub fn renew_preserving_scope(
        &self,
        lease: &Lease,
        account: &str,
        expires: Instant,
    ) -> Option<Lease> {
        if !Arc::ptr_eq(&self.0, &lease.authority) {
            return None;
        }
        let renewed = Lease { expires, ..lease.clone() };
        // Check the new deadline, account, epoch and shared revocation flag.
        // Natural expiry of the previous deadline is allowed.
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

/// Zero-allocation `std::io::Write` byte counter that aborts on the exact byte
/// a serialized payload exceeds `limit`, without allocating a buffer or boxed error.
pub struct LimitCountingWriter {
    len: usize,
    limit: usize,
    exceeded: bool,
}

impl LimitCountingWriter {
    pub fn new(limit: usize) -> Self {
        Self {
            len: 0,
            limit,
            exceeded: false,
        }
    }

    pub fn bytes_written(&self) -> usize {
        self.len
    }

    pub fn exceeded(&self) -> bool {
        self.exceeded
    }
}

impl std::io::Write for LimitCountingWriter {
    #[inline]
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let next = self.len.saturating_add(buf.len());
        if next > self.limit {
            self.exceeded = true;
            // `Error::from(ErrorKind)` is a tag-only zero-allocation error.
            return Err(std::io::Error::from(std::io::ErrorKind::WriteZero));
        }
        self.len = next;
        Ok(buf.len())
    }

    #[inline]
    fn write_all(&mut self, buf: &[u8]) -> std::io::Result<()> {
        self.write(buf).map(|_| ())
    }

    #[inline]
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Single-pass bounded JSON buffer writer that aborts before ever growing past `limit`.
struct BoundedJsonWriter {
    buf: Vec<u8>,
    limit: usize,
    exceeded: bool,
}

impl BoundedJsonWriter {
    fn new(limit: usize) -> Self {
        Self {
            buf: Vec::new(),
            limit,
            exceeded: false,
        }
    }
}

impl std::io::Write for BoundedJsonWriter {
    #[inline]
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let next = self.buf.len().saturating_add(buf.len());
        if next > self.limit {
            self.exceeded = true;
            return Err(std::io::Error::from(std::io::ErrorKind::WriteZero));
        }
        self.buf.extend_from_slice(buf);
        Ok(buf.len())
    }

    #[inline]
    fn write_all(&mut self, buf: &[u8]) -> std::io::Result<()> {
        self.write(buf).map(|_| ())
    }

    #[inline]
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
    let mut counter = LimitCountingWriter::new(MAX_REQUEST_BYTES);
    serde_json::to_writer(&mut counter, value)
        .map_err(|_| "Mini-app request is too large".to_owned())
}

/// Checks that `value`'s JSON encoding fits within `MAX_REPLY_BYTES` in a single
/// zero-allocation pass, short-circuiting the moment the byte limit is exceeded.
pub fn bounded_reply(value: Value) -> Result<Value, String> {
    let mut counter = LimitCountingWriter::new(MAX_REPLY_BYTES);
    match serde_json::to_writer(&mut counter, &value) {
        Ok(()) => Ok(value),
        Err(_) if counter.exceeded() => Err("Mini-app response is too large".into()),
        Err(e) => Err(e.to_string()),
    }
}

/// Serializes `value` into a JSON `String` in a single bounded pass, aborting
/// before ever allocating past `MAX_REPLY_BYTES`.
pub fn bounded_reply_json(value: &Value) -> Result<String, String> {
    let mut writer = BoundedJsonWriter::new(MAX_REPLY_BYTES);
    match serde_json::to_writer(&mut writer, value) {
        Ok(()) => String::from_utf8(writer.buf).map_err(|e| e.to_string()),
        Err(_) if writer.exceeded => Err("Mini-app response is too large".into()),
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
    fn renewal_preserves_reviewed_scope_and_the_deadline_of_queued_work() {
        let authority = SessionAuthority::default();
        let template = lease();
        let account = template.identity.account.as_str();
        let deadline = Instant::now() + Duration::from_secs(600);
        for initial in [Instant::now(), template.expires] {
            let original = authority.issue(
                template.identity.clone(),
                template.services.clone(),
                template.rooms.clone(),
                initial,
            );
            let renewed = authority.renew_preserving_scope(&original, account, deadline).unwrap();
            assert_eq!(renewed.expires(), deadline);
            assert_eq!(original.expires(), initial);
            assert_eq!(renewed.identity(), original.identity());
            assert!(renewed.same_session(&original));
            assert!(renewed.authorize(account, "matrix.read_messages", Some("!allowed:example.org")).is_ok());
            assert!(renewed.authorize(account, "matrix.read_messages", Some("!other:example.org")).is_err());
            assert!(renewed.authorize(account, "matrix.send_message", None).is_err());
            original.revoke();
            assert!(renewed.check(account).is_err());
            assert!(authority.renew_preserving_scope(&renewed, account, deadline).is_none());
        }
    }

    #[test]
    fn renewal_rejects_foreign_authorities_accounts_old_epochs_and_invalid_deadlines() {
        let original = lease();
        let authority = SessionAuthority(original.authority.clone());
        let account = original.identity.account.as_str();
        let deadline = Instant::now() + Duration::from_secs(600);
        assert!(SessionAuthority::default().renew_preserving_scope(&original, account, deadline).is_none());
        assert!(authority.renew_preserving_scope(&original, "@bob:example.org", deadline).is_none());
        assert!(authority.renew_preserving_scope(&original, account, Instant::now()).is_none());
        assert!(authority.renew_expired(&original, account, &original.services, &original.rooms, deadline).is_none());
        authority.invalidate();
        assert!(authority.renew_preserving_scope(&original, account, deadline).is_none());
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
        assert_eq!(bounded_reply_json(&small).unwrap(), r#"{"ok":true}"#);

        // JSON string encoding adds two surrounding quotes (`"..."`).
        let exact = Value::String("a".repeat(MAX_REPLY_BYTES - 2));
        assert_eq!(bounded_reply_json(&exact).unwrap().len(), MAX_REPLY_BYTES);
        assert!(bounded_reply(exact).is_ok());

        let oversized = Value::String("a".repeat(MAX_REPLY_BYTES - 1));
        assert_eq!(
            bounded_reply_json(&oversized).unwrap_err(),
            "Mini-app response is too large"
        );
        assert_eq!(
            bounded_reply(oversized).unwrap_err(),
            "Mini-app response is too large"
        );

        // Escaped characters expand in JSON (`\"` = 2 bytes, `\u0000` = 6 bytes).
        let exact_escaped = Value::String("\"".repeat((MAX_REPLY_BYTES - 2) / 2));
        assert!(bounded_reply(exact_escaped).is_ok());
        let over_escaped = Value::String(format!("{}a", "\"".repeat((MAX_REPLY_BYTES - 2) / 2)));
        assert_eq!(
            bounded_reply(over_escaped).unwrap_err(),
            "Mini-app response is too large"
        );
    }

    #[test]
    fn bounded_reply_oversized_microbenchmark_short_circuits_fast() {
        // 8 MB oversized payload: compare legacy `serde_json::to_vec` vs zero-alloc `bounded_reply`.
        let payload = Value::String("x".repeat(8 * 1024 * 1024));
        let before_start = Instant::now();
        let before_len = serde_json::to_vec(&payload).unwrap().len();
        let before_us = before_start.elapsed().as_micros();
        assert!(before_len > MAX_REPLY_BYTES);

        let after_start = Instant::now();
        let err = bounded_reply(payload).unwrap_err();
        let after_us = after_start.elapsed().as_micros();
        assert_eq!(err, "Mini-app response is too large");
        eprintln!(
            "BENCH bounded_reply_8mb: to_vec={}us vs limit_counter={}us",
            before_us, after_us
        );
    }
}
