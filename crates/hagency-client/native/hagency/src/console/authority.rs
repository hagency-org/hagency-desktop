//! Finite in-memory browser authority for OwnerHost and NativeOwner.
use super::Error;
use sha2::{Digest, Sha256};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

const OWNER_TICKET_LIFETIME: Duration = Duration::from_secs(60);
const OWNER_SESSION_LIFETIME: Duration = Duration::from_secs(900);
pub(super) const COOKIE: &str = "hagency_console";

struct Grant {
    hash: [u8; 32],
    expires: Instant,
}
struct State {
    retired: bool,
    ticket: Option<Grant>,
    sessions: Vec<Grant>,
}
pub(super) struct Authority(Mutex<State>);
pub(super) struct Session([u8; 32]);

fn secret() -> Result<String, Error> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| Error::Unavailable)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
fn hash(value: &str) -> Result<[u8; 32], Error> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    {
        return Err(Error::Unauthorized);
    }
    Ok(Sha256::digest(value.as_bytes()).into())
}
fn matches(grant: &Grant, digest: &[u8; 32], now: Instant) -> bool {
    bool::from(grant.hash.ct_eq(digest)) && now < grant.expires
}

impl Authority {
    pub(super) fn new() -> Self {
        Self(Mutex::new(State {
            retired: false,
            ticket: None,
            sessions: Vec::new(),
        }))
    }
    /// OwnerHost IPC issues a short, single-use entry ticket. It never restores
    /// a persisted login or grants Matrix/provider authorization.
    pub(super) fn issue_owner_ticket(&self) -> Result<String, Error> {
        self.issue_owner_ticket_with(Instant::now)
    }
    fn issue_owner_ticket_with(&self, clock: impl FnOnce() -> Instant) -> Result<String, Error> {
        let mut state = self.0.lock().map_err(|_| Error::Unavailable)?;
        if state.retired {
            return Err(Error::Unavailable);
        }
        let value = secret()?;
        state.ticket = Some(Grant {
            hash: hash(&value)?,
            expires: clock() + OWNER_TICKET_LIFETIME,
        });
        Ok(value)
    }
    pub(super) fn exchange(&self, ticket: &str) -> Result<String, Error> {
        self.exchange_with(ticket, Instant::now)
    }
    #[cfg(test)]
    fn exchange_at(&self, ticket: &str, now: Instant) -> Result<String, Error> {
        self.exchange_with(ticket, || now)
    }
    /// Finite OwnerHost tickets are consumed atomically and create finite
    /// local sessions.
    fn exchange_with(
        &self,
        ticket: &str,
        clock: impl FnOnce() -> Instant,
    ) -> Result<String, Error> {
        let digest = hash(ticket)?;
        let mut state = self.0.lock().map_err(|_| Error::Unavailable)?;
        let now = clock();
        if state.retired {
            return Err(Error::Unavailable);
        }
        if !state
            .ticket
            .as_ref()
            .is_some_and(|t| matches(t, &digest, now))
        {
            return Err(Error::Unauthorized);
        }
        let value = secret()?;
        let until = now + OWNER_SESSION_LIFETIME;
        while state.sessions.len() >= 64 {
            state.sessions.remove(0);
        }
        state.sessions.push(Grant {
            hash: hash(&value)?,
            expires: until,
        });
        state.ticket = None;
        Ok(value)
    }
    /// Server-backed local sessions are finite and never persisted.
    pub(super) fn server_session(&self, lifetime: Duration) -> Result<String, Error> {
        let value = secret()?;
        let until = Instant::now() + lifetime.min(OWNER_SESSION_LIFETIME);
        let mut state = self.0.lock().map_err(|_| Error::Unavailable)?;
        if state.retired {
            return Err(Error::Unauthorized);
        }
        if state.sessions.len() >= 64 {
            state.sessions.remove(0);
        }
        state.sessions.push(Grant {
            hash: hash(&value)?,
            expires: until,
        });
        Ok(value)
    }
    pub(super) fn authenticate(&self, value: &str) -> Result<Session, Error> {
        let session = Session(hash(value)?);
        self.check(&session)?;
        Ok(session)
    }
    pub(super) fn check(&self, session: &Session) -> Result<(), Error> {
        self.check_with(session, Instant::now)
    }
    #[cfg(test)]
    fn check_at(&self, session: &Session, now: Instant) -> Result<(), Error> {
        self.check_with(session, || now)
    }
    fn check_with(&self, session: &Session, clock: impl FnOnce() -> Instant) -> Result<(), Error> {
        let state = self.0.lock().map_err(|_| Error::Unavailable)?;
        let now = clock();
        if state.retired {
            return Err(Error::Unavailable);
        }
        if state.sessions.iter().any(|s| matches(s, &session.0, now)) {
            Ok(())
        } else {
            Err(Error::Unauthorized)
        }
    }
    pub(super) fn revoke(&self, session: &Session) -> Result<(), Error> {
        let mut state = self.0.lock().map_err(|_| Error::Unavailable)?;
        state
            .sessions
            .retain(|s| !bool::from(s.hash.ct_eq(&session.0)));
        Ok(())
    }
    pub(super) fn retire(&self) {
        if let Ok(mut state) = self.0.lock() {
            state.retired = true;
            state.ticket = None;
            state.sessions.clear();
        }
    }
    /// Account switching invalidates every old browser and entry ticket while
    /// leaving the local host able to issue fresh, finite authority.
    pub(super) fn revoke_all(&self) -> Result<(), Error> {
        let mut state = self.0.lock().map_err(|_| Error::Unavailable)?;
        state.ticket = None;
        state.sessions.clear();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_switch_revokes_all_browser_grants_and_pending_ticket_without_retiring_host() {
        let authority = Authority::new();
        let ticket = authority.issue_owner_ticket().unwrap();
        let first = authority.exchange(&ticket).unwrap();
        let ticket = authority.issue_owner_ticket().unwrap();
        let second = authority.exchange(&ticket).unwrap();
        let pending = authority.issue_owner_ticket().unwrap();
        authority.revoke_all().unwrap();
        for cookie in [&first, &second] {
            assert!(matches!(
                authority.authenticate(cookie),
                Err(Error::Unauthorized)
            ));
        }
        assert!(matches!(
            authority.exchange(&pending),
            Err(Error::Unauthorized)
        ));
        let fresh = authority.issue_owner_ticket().unwrap();
        let fresh = authority.exchange(&fresh).unwrap();
        assert!(authority.authenticate(&fresh).is_ok());
    }

    #[test]
    fn owner_ticket_is_single_use_and_both_grants_expire() {
        let authority = Authority::new();
        let now = Instant::now();
        let expired = authority.issue_owner_ticket_with(|| now).unwrap();
        assert!(matches!(
            authority.exchange_at(&expired, now + OWNER_TICKET_LIFETIME),
            Err(Error::Unauthorized)
        ));
        let ticket = authority.issue_owner_ticket_with(|| now).unwrap();
        let cookie = authority.exchange_at(&ticket, now).unwrap();
        assert!(matches!(
            authority.exchange_at(&ticket, now),
            Err(Error::Unauthorized)
        ));
        let session = Session(hash(&cookie).unwrap());
        authority.check_at(&session, now).unwrap();
        assert!(matches!(
            authority.check_at(&session, now + OWNER_SESSION_LIFETIME),
            Err(Error::Unauthorized)
        ));
        authority.retire();
        assert!(authority.issue_owner_ticket().is_err());
    }

    #[test]
    fn native_console_clock_after_lock() {
        use std::sync::{Arc, mpsc};
        // Expiry is read AFTER the authority mutex is taken, so a grant
        // expiring while the lock is held still refuses (the clock is not
        // sampled before the critical section).
        let ordered = Authority::new();
        let clock = std::sync::Mutex::new(Instant::now());
        let ticket = ordered
            .issue_owner_ticket_with(|| *clock.lock().unwrap())
            .unwrap();
        let cookie = ordered
            .exchange_with(&ticket, || *clock.lock().unwrap())
            .unwrap();
        ordered
            .check_with(&Session(hash(&cookie).unwrap()), || *clock.lock().unwrap())
            .unwrap();
        for ticket_check in [false, true] {
            let authority = Arc::new(Authority::new());
            let ticket = authority.issue_owner_ticket().unwrap();
            let credential = if ticket_check {
                ticket
            } else {
                authority.exchange(&ticket).unwrap()
            };
            let mut held = authority.0.lock().unwrap();
            let expires = Instant::now() + Duration::from_millis(80);
            if ticket_check {
                held.ticket.as_mut().unwrap().expires = expires;
            } else {
                held.sessions[0].expires = expires;
            }
            let (began, entered) = mpsc::channel();
            let other = authority.clone();
            let call = std::thread::spawn(move || {
                began.send(()).unwrap();
                if ticket_check {
                    other.exchange(&credential).map(|_| ())
                } else {
                    other.authenticate(&credential).map(|_| ())
                }
            });
            entered.recv().unwrap();
            std::thread::sleep(
                expires.saturating_duration_since(Instant::now()) + Duration::from_millis(20),
            );
            drop(held);
            assert!(matches!(call.join().unwrap(), Err(Error::Unauthorized)));
        }
    }
}
