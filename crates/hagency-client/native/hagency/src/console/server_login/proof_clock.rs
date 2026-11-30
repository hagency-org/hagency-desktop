use reqwest::header::{AGE, CACHE_CONTROL, DATE, HeaderMap};
use serde_json::Value;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MAX_WINDOW_MS: u64 = 31_000;
/// The window the server trusts a proof for when it grants no longer one,
/// counted from the moment it handles the request.
pub(super) const DEFAULT_WINDOW_MS: u64 = 30_000;
/// The authorization window this host asks the server for when it renews its
/// proof. A server that grants no more than the default one ignores the ask.
/// It is the longest activity lease a process accepts: a lease follows the
/// window, and one constant says how long both may be.
///
/// Every renewal asks for it, whatever the answers so far said of the
/// server's clock: how long a proof is held here depends only on what its
/// answer lets this host read (see `ProofClock::timed_by`). An answer without
/// the server's time is held to the default window from its request, and the
/// end the server states moves on with the server's clock from one renewal to
/// the next, which is what an undated proof is read against (see `read_proof`
/// in `server_login`). Asking for less after such an answer left the end the
/// server had given to an earlier ask standing, and each undated proof after
/// it was held to the first one's end.
pub(super) const REQUESTED_WINDOW_MS: u64 =
    hagency_runtime::owned::LONGEST_ACTIVITY_LEASE.as_millis() as u64;
/// The longest window of a proof from a server that granted what was asked.
const MAX_REQUESTED_WINDOW_MS: u64 = REQUESTED_WINDOW_MS + 1_000;
/// A proof the server still holds but this computer's clock reads as over:
/// the clock is ahead of the server's by the whole window. By the server's
/// date that is read directly; without it, from a fresh answer whose proof
/// this clock reads as over by more than its request took (see
/// `clock_ahead`). It is decided, unlike a proof with no time left: asked
/// again, every proof the server gives reads the same until the clock is set.
pub(in crate::console) const CLOCK_AHEAD: &str = super::CLOCK_AHEAD_FAILURE.1;
/// An answer read across a sleep of this computer (see `Sent::slept_before`):
/// as one with no time left, it is no answer, and is asked again.
pub(super) const ACROSS_SLEEP: &str = "authorization_time_window_unavailable";

/// When a request went out, on the monotonic clock and on the wall clock. The
/// monotonic clock stands still while the computer sleeps and the wall clock
/// does not, so the two together show a request that a sleep came across.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Sent {
    pub(super) at: Instant,
    pub(super) wall_ms: u64,
}

impl Sent {
    pub(super) fn now() -> Self {
        Self { at: Instant::now(), wall_ms: super::wall_now_ms() }
    }

    /// Whether the wall clock ran on by more than the monotonic clock between
    /// this send and a later reading of both, `later_at` and `later_wall_ms`
    /// (another send, or now): a sleep came between them, or the wall clock
    /// was set forward. Two seconds are left for the two clocks to disagree.
    pub(super) fn slept_before(&self, later_at: Instant, later_wall_ms: u64) -> bool {
        let monotonic = later_at.saturating_duration_since(self.at).as_millis() as u64;
        later_wall_ms.saturating_sub(self.wall_ms) > monotonic.saturating_add(SLEEP_TOLERANCE_MS)
    }
}

/// How far the wall clock may run ahead of the monotonic clock before a sleep
/// is assumed to lie between two readings of both.
const SLEEP_TOLERANCE_MS: u64 = 2_000;

pub(super) struct ProofClock {
    started: Instant,
    /// The wall clock when the request went out (see `Sent`).
    wall_started_ms: u64,
    /// The server's time in the answer, read as the date is, cut to its
    /// second: the time in its body (`timed_by`), or else its date.
    server_second_ms: Option<u64>,
    /// Whether the answer says it was not served from a store
    /// (`fresh_answer`), with or without its date.
    fresh: bool,
    /// Whether the answer carried the server's time at all, as a date or in
    /// its body, whether or not it was taken (see `untimed`).
    offered: bool,
}

/// Whether a response was not served from a cache: it is non-storable, and
/// any age it gives is zero.
fn fresh_answer(headers: &HeaderMap) -> bool {
    headers
        .get_all(CACHE_CONTROL)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(','))
        .any(|s| s.trim().eq_ignore_ascii_case("no-store"))
        && headers.get_all(AGE).iter().all(|v| v == "0")
}

/// The server's time in a fresh answer, cut to its second: the date of a
/// non-storable response that has exactly one date and was not served from
/// a cache. An undated response gives none, and is read with the local clock.
pub(in crate::console) fn server_date_ms(headers: &HeaderMap) -> Option<u64> {
    let mut dates = headers.get_all(DATE).iter();
    dates
        .next()
        .filter(|_| dates.next().is_none() && fresh_answer(headers))
        .and_then(|v| httpdate::parse_http_date(v.to_str().ok()?).ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| u64::try_from(d.as_millis()).ok())
}

impl ProofClock {
    pub(super) fn new(sent: Sent, headers: &HeaderMap) -> Self {
        // Only use the date on this fresh, non-storable authorization response.
        // An undated response retains the original local-clock check.
        Self {
            started: sent.at,
            wall_started_ms: sent.wall_ms,
            server_second_ms: server_date_ms(headers),
            fresh: fresh_answer(headers),
            offered: headers.contains_key(DATE),
        }
    }

    /// Takes the server's time from the body of the answer, `observedAtMs`,
    /// in place of its date, which a proxy may drop. The server reads it on
    /// the clock it counts the session's end on, once it has stored that
    /// end, so no earlier than the time the end was counted from. It is read
    /// as the date is, the second the date rounds away charged too although
    /// it is in milliseconds: one rule for both, and either can only end a
    /// proof early. It is taken from the answer to a request
    /// that no store serves, `posted`, and from another one only when that
    /// says it was not stored, as the date is. A body without it leaves the
    /// date, or none.
    pub(super) fn timed_by(mut self, body: &Value, posted: bool) -> Self {
        if let Some(observed) = body["observedAtMs"]
            .as_u64()
            .filter(|ms| *ms > 0 && *ms <= hagency_core::JSON_SAFE_MAX)
        {
            self.offered = true;
            if posted || self.fresh {
                self.server_second_ms = Some(observed);
            }
        }
        self
    }

    /// Why the answer gave this computer no server's time, when it gave
    /// none: `no_time`, as it carried neither a date nor a time in its body;
    /// `maybe_stored`, as it did not say that it was not stored (no
    /// `Cache-Control: no-store`, or an `Age` other than 0), so that the time
    /// it carried was not taken; or `unreadable_date`, as its date could not
    /// be read (more than one, or not a date). A proof read from such an answer
    /// is held to the default window from its request.
    pub(super) fn untimed(&self) -> Option<&'static str> {
        if self.dated() {
            None
        } else if !self.offered {
            Some("no_time")
        } else if !self.fresh {
            Some("maybe_stored")
        } else {
            Some("unreadable_date")
        }
    }

    /// Whether the answer carried the server's time, in its body or as its
    /// date.
    pub(super) fn dated(&self) -> bool {
        self.server_second_ms.is_some()
    }

    pub(super) fn deadline(&self, body: &Value) -> Result<Instant, &'static str> {
        self.deadline_ms(
            body["validUntilMs"]
                .as_u64()
                .ok_or("invalid_server_response")?,
        )
    }

    /// The deadline of a proof of a sign-in, which asks for no longer window.
    /// It is read as the answer to a renewal is: an undated proof is held to
    /// the default window from the send (see `renewed_remaining_ms`), and a
    /// clock ahead of the server's by the whole window is named (`CLOCK_AHEAD`).
    pub(super) fn deadline_ms(&self, until: u64) -> Result<Instant, &'static str> {
        self.bounds_ms(until).map(|(deadline, _)| deadline)
    }

    /// The proof's deadline, and how much of its window the deadline leaves
    /// out as the local clock alone reads that window: the whole second the
    /// server's date may be behind, and the round trip. A deadline the server
    /// derives from the same window, such as an execution lease, reaches the
    /// host as server time and is read with the local clock, so it is compared
    /// with the deadline plus this allowance, not with the deadline alone.
    ///
    /// It reads the answer to a renewal of the session, which may have asked
    /// for a longer window: an undated proof is held to the default one (see
    /// `renewed_remaining_ms`), and a clock ahead of the server's by the whole
    /// window is named (`CLOCK_AHEAD`).
    pub(super) fn bounds(&self, body: &Value) -> Result<(Instant, Duration), &'static str> {
        self.bounds_ms(
            body["validUntilMs"]
                .as_u64()
                .ok_or("invalid_server_response")?,
        )
    }

    /// Where the proof in `body` ends as the server counted it: from the
    /// moment its request went out, by the server's own date, less the second
    /// the date rounds away. Unlike the deadline, it is not cut by this
    /// computer's clock, so it says how long the server holds the proof, not
    /// how long this host may use it. None without the server's date. It is
    /// never longer than the window the deadline allows.
    pub(super) fn counted_end(&self, body: &Value) -> Option<Instant> {
        let until = body["validUntilMs"].as_u64()?;
        let second = self.server_second_ms?;
        let window = until.checked_sub(second)?.min(window_bound(until, Some(second)));
        self.started
            .checked_add(Duration::from_millis(window.checked_sub(1_000)?))
    }

    fn bounds_ms(&self, until: u64) -> Result<(Instant, Duration), &'static str> {
        let now = Instant::now();
        let local_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "invalid_local_clock")?
            .as_millis() as u64;
        let elapsed = now.duration_since(self.started);
        // The monotonic clock stood still while the computer slept, and the
        // wall clock did not: a proof the server gave before the sleep reads
        // as over, as on a clock ahead of the server's, and its date says the
        // same. Nothing can be read of such an answer, and the request is
        // asked again, as one that got none. The monotonic clock is read once
        // more after the wall clock, so that a thread held up between the two
        // readings does not read as a sleep.
        let wall_read = Instant::now();
        if (Sent { at: self.started, wall_ms: self.wall_started_ms }).slept_before(wall_read, local_ms) {
            tracing::info!(
                stage = "proof_clock",
                request_ms = elapsed.as_millis() as u64,
                wall_ms = local_ms.saturating_sub(self.wall_started_ms),
                "An answer came across a sleep of this computer, or a wall clock set forward; it is read as no answer and asked again"
            );
            return Err(ACROSS_SLEEP);
        }
        if let Some(ahead) = self
            .server_second_ms
            .and_then(|server| clock_lead_ms(local_ms, server, elapsed))
        {
            say_clock_lead(ahead);
        }
        // A sign-in and a renewal read the window by one rule, and both name a
        // clock ahead.
        let remaining = renewed_remaining_ms(until, local_ms, self.server_second_ms, elapsed);
        let remaining = remaining.ok_or_else(|| {
            if clock_ahead(until, local_ms, self.server_second_ms, elapsed, self.fresh) {
                CLOCK_AHEAD
            } else {
                "authorization_time_window_unavailable"
            }
        })?;
        // An undated proof held to the default window leaves out the rest of
        // the window the local clock reads, up to the longest one asked for:
        // a lease the server cut to that window is read the same way.
        let bound = if self.server_second_ms.is_none()
            && until.saturating_sub(local_ms) > MAX_WINDOW_MS
        {
            MAX_REQUESTED_WINDOW_MS
        } else {
            window_bound(until, self.server_second_ms)
        };
        Ok((
            now + Duration::from_millis(remaining),
            Duration::from_millis(allowance_ms(until, local_ms, remaining, bound)),
        ))
    }
}

/// A difference between the two clocks smaller than this is not reported.
const CLOCK_LEAD_WORTH_SAYING_MS: i64 = 2_000;

/// How far this computer's clock is ahead of the server's (negative: behind),
/// when that is more than the two readings can explain. The server's date is
/// cut to its second, and it was written at some moment of the round trip, so
/// the lead lies between the two values below; the one nearer zero is given.
fn clock_lead_ms(local_ms: u64, server_second_ms: u64, elapsed: Duration) -> Option<i64> {
    let local = i64::try_from(local_ms).ok()?;
    let server = i64::try_from(server_second_ms).ok()?;
    let elapsed = i64::try_from(elapsed.as_millis()).ok()?;
    let least = local.checked_sub(elapsed)?.checked_sub(server.checked_add(1_000)?)?;
    let most = local.checked_sub(server)?;
    if least > CLOCK_LEAD_WORTH_SAYING_MS {
        Some(least)
    } else if most < -CLOCK_LEAD_WORTH_SAYING_MS {
        Some(most)
    } else {
        None
    }
}

/// Every limit the server sets is also read with this computer's clock, which
/// may only cut it short: a computer that slept must not find its leases
/// still running. A clock that is wrong therefore costs time on every lease,
/// or all of it, and this line is the one place that says so. It is written
/// when the difference changes by a second, not at every proof.
fn say_clock_lead(ahead_ms: i64) {
    static SAID_SECONDS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
    let seconds = ahead_ms / 1_000;
    if SAID_SECONDS.swap(seconds, std::sync::atomic::Ordering::Relaxed) != seconds {
        tracing::warn!(
            clock_ahead_ms = ahead_ms,
            "This computer's clock differs from the server's; a time limit the server sets is cut short or refused by about that much"
        );
    }
}

/// Where a proof's stated end falls on the local clock, for an answer whose
/// bounds could not be taken: now, when that end has passed. It only ever
/// serves to cut a proof in hand, never to extend one.
pub(super) fn local_end(body: &Value) -> Option<Instant> {
    let until = body["validUntilMs"].as_u64()?;
    let local_ms = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_millis() as u64;
    Some(Instant::now() + Duration::from_millis(until.saturating_sub(local_ms)))
}

/// The longest window the proof that ends at `until` may have. Only the
/// server's own date can show a window longer than the default one: an undated
/// proof is read with the local clock alone and keeps the default bound.
fn window_bound(until: u64, server_second_ms: Option<u64>) -> u64 {
    match server_second_ms.and_then(|second| until.checked_sub(second)) {
        Some(window) if window > MAX_WINDOW_MS => MAX_REQUESTED_WINDOW_MS,
        _ => MAX_WINDOW_MS,
    }
}

/// What `remaining` leaves out of the window that ends at `until`, as the
/// local clock reads it. Never more than `bound`, the longest window the
/// proof may have.
fn allowance_ms(until: u64, local_ms: u64, remaining: u64, bound: u64) -> u64 {
    until
        .saturating_sub(local_ms)
        .min(bound)
        .saturating_sub(remaining)
}

fn remaining_ms(
    until: u64,
    local_ms: u64,
    server_second_ms: Option<u64>,
    elapsed: Duration,
) -> Option<u64> {
    let bound = window_bound(until, server_second_ms);
    let local_remaining = until.checked_sub(local_ms)?;
    let remaining = if let Some(server_second_ms) = server_second_ms {
        let window = until.checked_sub(server_second_ms)?;
        if window > bound {
            return None;
        }
        // HTTP Date is rounded down to seconds. Charge the whole unknown second
        // and the entire round trip, including any later identity check.
        let server_remaining = Duration::from_millis(window.checked_sub(1_000)?).checked_sub(elapsed)?;
        local_remaining.min(server_remaining.as_millis() as u64)
    } else {
        local_remaining
    };
    (1..=bound).contains(&remaining).then_some(remaining)
}

/// `remaining_ms` for a proof of the session, from a renewal or a sign-in.
/// Without the server's date, a longer window that this host asked for cannot
/// be told from this computer's clock being behind, nor can the default window
/// a sign-in gets. So an undated proof is not refused for reading long: it is
/// held to the default window from the moment its request went out, whatever
/// it reads, and to what the local clock leaves of it. The server counts the
/// window it gave from when it handled the request, which is later, so a
/// proof of the default window or longer ends here first, on a clock behind
/// as well. The server does not move the session's end back for a proof that
/// ends sooner, as one does near the token's own expiry, and keeps the end it
/// had: the renewal holds such an answer to where an earlier read places that
/// end (see `read_proof` in `server_login`). The next renewal asks for the
/// longer window all the same (see `REQUESTED_WINDOW_MS`).
fn renewed_remaining_ms(
    until: u64,
    local_ms: u64,
    server_second_ms: Option<u64>,
    elapsed: Duration,
) -> Option<u64> {
    if server_second_ms.is_none() {
        let held = DEFAULT_WINDOW_MS.checked_sub(u64::try_from(elapsed.as_millis()).ok()?)?;
        let remaining = held.min(until.checked_sub(local_ms)?);
        return (remaining > 0).then_some(remaining);
    }
    remaining_ms(until, local_ms, server_second_ms, elapsed)
}

/// Whether the proof that ends at `until` is one the server still holds while
/// this computer's clock reads it as over (`CLOCK_AHEAD`). With the server's
/// date: by that date the proof still had time after the request's round
/// trip. Without it, in a fresh answer: this clock reads the proof as over by
/// more than the request took, plus the least difference between two clocks
/// that is worth saying (`CLOCK_LEAD_WORTH_SAYING_MS`). The server gives no
/// proof that is over when it handles the request, which was after the
/// request went out, so only a clock ahead of the server's reads one so, by
/// at least what the proof had left then: the whole window, unless the
/// token's own expiry cut it shorter. Unlike the date, the round trip cannot
/// tell such a proof from one that ran out on the way back; on a clock ahead
/// by more than two seconds, that one is named too.
fn clock_ahead(
    until: u64,
    local_ms: u64,
    server_second_ms: Option<u64>,
    elapsed: Duration,
    fresh: bool,
) -> bool {
    match server_second_ms {
        Some(second) => {
            until <= local_ms
                && until.checked_sub(second).is_some_and(|window| {
                    window <= window_bound(until, Some(second))
                        && Duration::from_millis(window.saturating_sub(1_000)) > elapsed
                })
        }
        None => {
            let took = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
            fresh
                && local_ms.saturating_sub(until)
                    > took.saturating_add(CLOCK_LEAD_WORTH_SAYING_MS as u64)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A clock for an answer to a request that went out at `started`, with
    /// the wall clock read as the monotonic clock ran since.
    fn test_clock(started: Instant, server_second_ms: Option<u64>, fresh: bool) -> ProofClock {
        ProofClock {
            started,
            wall_started_ms: sent_at(started).wall_ms,
            server_second_ms,
            fresh,
            offered: server_second_ms.is_some(),
        }
    }

    /// A request that went out at `started`, with the wall clock read as the
    /// monotonic clock ran since.
    fn sent_at(started: Instant) -> Sent {
        let wall_ms = super::super::wall_now_ms() - started.elapsed().as_millis() as u64;
        Sent { at: started, wall_ms }
    }

    #[test]
    fn a_stated_end_that_has_passed_falls_on_now() {
        let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
        let before = Instant::now();
        let passed = local_end(&serde_json::json!({"validUntilMs": now_ms - 5_000})).unwrap();
        assert!(passed >= before && passed <= Instant::now());
        let ahead = local_end(&serde_json::json!({"validUntilMs": now_ms + 10_000})).unwrap();
        assert!(ahead > before + Duration::from_secs(9) && ahead <= Instant::now() + Duration::from_secs(10));
        assert!(local_end(&serde_json::json!({})).is_none());
    }

    #[test]
    fn a_clock_difference_is_reported_only_beyond_what_the_readings_explain() {
        let second = Duration::from_secs(1);
        // The server's date is cut to its second and the round trip took one:
        // up to two seconds either way say nothing.
        assert_eq!(clock_lead_ms(100_000, 100_000, second), None);
        assert_eq!(clock_lead_ms(102_900, 100_000, second), None);
        assert_eq!(clock_lead_ms(98_100, 100_000, second), None);
        // Ahead by ten seconds: at least eight of them cannot be explained.
        assert_eq!(clock_lead_ms(110_000, 100_000, second), Some(8_000));
        // Behind by ten seconds.
        assert_eq!(clock_lead_ms(90_000, 100_000, second), Some(-10_000));
        // Two minutes ahead, the case in which no proof can be taken at all.
        assert_eq!(clock_lead_ms(220_000, 100_000, Duration::ZERO), Some(119_000));
    }

    #[test]
    fn fresh_dated_proof_is_bounded_by_both_clocks_and_the_request_start() {
        let date = Some(132_000);
        let half_second = Duration::from_millis(500);
        assert_eq!(
            remaining_ms(162_000, 100_000, date, half_second),
            Some(28_500)
        );
        assert_eq!(remaining_ms(162_000, 161_900, date, half_second), Some(100));
        assert_eq!(remaining_ms(162_000, 162_000, date, half_second), None);
        // A dated proof may have the window this host asks for, and no more.
        assert_eq!(
            remaining_ms(164_000, 100_000, date, half_second),
            Some(30_500)
        );
        assert_eq!(
            remaining_ms(252_000, 132_200, date, half_second),
            Some(118_500)
        );
        assert_eq!(remaining_ms(254_000, 132_200, date, half_second), None);
        // An undated proof cannot show a longer window than the default one.
        assert_eq!(remaining_ms(252_000, 132_200, None, half_second), None);
        assert_eq!(
            remaining_ms(162_000, 100_000, date, Duration::from_secs(29)),
            None
        );
        assert_eq!(remaining_ms(162_000, 100_000, None, half_second), None);
        assert_eq!(
            remaining_ms(131_000, 100_000, None, half_second),
            Some(31_000)
        );
    }

    #[test]
    fn the_allowance_is_what_the_server_date_and_the_round_trip_took() {
        let date = Some(132_000);
        let half_second = Duration::from_millis(500);
        // A local clock in step with the server, 200 ms into the server's
        // second: the proof keeps 28.5 s of a window the local clock reads as
        // 29.8 s.
        let remaining = remaining_ms(162_000, 132_200, date, half_second).unwrap();
        assert_eq!(remaining, 28_500);
        assert_eq!(allowance_ms(162_000, 132_200, remaining, MAX_WINDOW_MS), 1_300);
        // A local clock that is ahead bounds the proof by itself: nothing was
        // taken beyond what it reads.
        let remaining = remaining_ms(162_000, 140_000, date, half_second).unwrap();
        assert_eq!(remaining, 22_000);
        assert_eq!(allowance_ms(162_000, 140_000, remaining, MAX_WINDOW_MS), 0);
        // An undated proof is read with the local clock alone.
        let remaining = remaining_ms(131_000, 100_000, None, half_second).unwrap();
        assert_eq!(allowance_ms(131_000, 100_000, remaining, MAX_WINDOW_MS), 0);
        // A local clock far behind never widens the allowance past one window.
        let remaining = remaining_ms(162_000, 100_000, date, half_second).unwrap();
        assert_eq!(
            allowance_ms(162_000, 100_000, remaining, MAX_WINDOW_MS),
            31_000 - 28_500
        );
        assert_eq!(allowance_ms(162_000, 170_000, 1, MAX_WINDOW_MS), 0);
        // A proof with the longer window this host asked for keeps the same
        // allowance: the server's second and the round trip.
        assert_eq!(window_bound(162_000, date), MAX_WINDOW_MS);
        assert_eq!(window_bound(252_000, date), MAX_REQUESTED_WINDOW_MS);
        assert_eq!(window_bound(252_000, None), MAX_WINDOW_MS);
        let remaining = remaining_ms(252_000, 132_200, date, half_second).unwrap();
        assert_eq!(
            allowance_ms(252_000, 132_200, remaining, MAX_REQUESTED_WINDOW_MS),
            1_300
        );
    }

    #[test]
    fn only_an_unambiguous_non_storable_response_supplies_server_time() {
        let mut headers = HeaderMap::new();
        let started = Instant::now();
        headers.insert(DATE, "Thu, 01 Jan 1970 00:02:12 GMT".parse().unwrap());
        assert_eq!(ProofClock::new(sent_at(started), &headers).server_second_ms, None);
        headers.insert(CACHE_CONTROL, "private, no-store".parse().unwrap());
        assert_eq!(
            ProofClock::new(sent_at(started), &headers).server_second_ms,
            Some(132_000)
        );
        assert!(ProofClock::new(sent_at(started), &headers).fresh);
        headers.insert(AGE, "2".parse().unwrap());
        assert_eq!(ProofClock::new(sent_at(started), &headers).server_second_ms, None);
        assert!(!ProofClock::new(sent_at(started), &headers).fresh);
        headers.remove(AGE);
        headers.append(DATE, "Thu, 01 Jan 1970 00:02:13 GMT".parse().unwrap());
        assert_eq!(ProofClock::new(sent_at(started), &headers).server_second_ms, None);
        // Without its date, an answer still says whether it is fresh.
        headers.remove(DATE);
        let undated = ProofClock::new(sent_at(started), &headers);
        assert!(undated.fresh && undated.server_second_ms.is_none());
        headers.remove(CACHE_CONTROL);
        assert!(!ProofClock::new(sent_at(started), &headers).fresh);
    }

    #[test]
    fn the_servers_time_in_the_body_is_read_in_place_of_its_date() {
        let started = Instant::now();
        let read = |headers: &HeaderMap, body: &Value, posted: bool| {
            ProofClock::new(sent_at(started), headers).timed_by(body, posted).server_second_ms
        };
        let body = serde_json::json!({"validUntilMs": 252_500, "observedAtMs": 132_500});
        let mut fresh = HeaderMap::new();
        fresh.insert(CACHE_CONTROL, "no-store".parse().unwrap());
        fresh.insert(DATE, "Thu, 01 Jan 1970 00:02:12 GMT".parse().unwrap());
        // In place of the date, to the millisecond it gives.
        assert_eq!(read(&fresh, &body, true), Some(132_500));
        // Behind a proxy that drops the date, the answer is dated all the same.
        fresh.remove(DATE);
        assert!(ProofClock::new(sent_at(started), &fresh).timed_by(&body, false).dated());
        assert_eq!(read(&fresh, &body, false), Some(132_500));
        // An answer that does not say it was not stored gives it only to a
        // request that no store serves.
        let stored = HeaderMap::new();
        assert_eq!(read(&stored, &body, false), None);
        assert_eq!(read(&stored, &body, true), Some(132_500));
        // A body without it, or with one that is no time, leaves the date, or
        // none.
        for other in [
            serde_json::json!({"validUntilMs": 252_500}),
            serde_json::json!({"observedAtMs": 0}),
            serde_json::json!({"observedAtMs": -1}),
            serde_json::json!({"observedAtMs": "132500"}),
            serde_json::json!({"observedAtMs": hagency_core::JSON_SAFE_MAX + 1}),
        ] {
            assert_eq!(read(&stored, &other, true), None, "{other}");
        }
        fresh.insert(DATE, "Thu, 01 Jan 1970 00:02:12 GMT".parse().unwrap());
        assert_eq!(read(&fresh, &serde_json::json!({}), true), Some(132_000));
    }

    #[test]
    fn an_answer_without_the_servers_time_says_why() {
        let started = Instant::now();
        let untimed = |headers: &HeaderMap, body: &Value, posted: bool| {
            ProofClock::new(sent_at(started), headers).timed_by(body, posted).untimed()
        };
        let timed = serde_json::json!({"observedAtMs": 132_500});
        let plain = serde_json::json!({});
        let mut fresh = HeaderMap::new();
        fresh.insert(CACHE_CONTROL, "no-store".parse().unwrap());
        // Neither a date nor a time in its body.
        assert_eq!(untimed(&fresh, &plain, true), Some("no_time"));
        assert_eq!(untimed(&HeaderMap::new(), &plain, false), Some("no_time"));
        // A time it carried, but not said to be unstored: an identity check
        // behind a proxy that drops `Cache-Control` or adds an `Age`.
        let stored = HeaderMap::new();
        assert_eq!(untimed(&stored, &timed, false), Some("maybe_stored"));
        let mut aged = fresh.clone();
        aged.insert(AGE, "3".parse().unwrap());
        aged.insert(DATE, "Thu, 01 Jan 1970 00:02:12 GMT".parse().unwrap());
        assert_eq!(untimed(&aged, &plain, true), Some("maybe_stored"));
        // A date that cannot be read.
        let mut unreadable = fresh.clone();
        unreadable.insert(DATE, "yesterday".parse().unwrap());
        assert_eq!(untimed(&unreadable, &plain, true), Some("unreadable_date"));
        // Read with the server's time, there is nothing to say.
        assert_eq!(untimed(&stored, &timed, true), None);
        assert_eq!(untimed(&fresh, &timed, false), None);
    }

    #[test]
    fn a_proof_is_expiring_by_the_end_the_server_counted_not_by_a_clock_that_is_ahead() {
        let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
        let started = Instant::now();
        // This computer's clock is ten seconds ahead of the server's, which
        // grants a thirty-second window.
        let ahead = test_clock(started, Some(now_ms - 10_000), true);
        let fresh = serde_json::json!({"validUntilMs": now_ms + 20_000});
        let (deadline, _) = ahead.bounds(&fresh).unwrap();
        // The deadline is cut by the clock that is ahead: by it alone, every
        // fresh proof would be expiring and the token refreshed each time.
        assert!(deadline <= Instant::now() + Duration::from_secs(20));
        assert!(deadline <= Instant::now() + super::super::EXPIRING_PROOF);
        // The server holds it for the window it gave, less the second its date
        // rounds away. That end is not expiring.
        assert_eq!(ahead.counted_end(&fresh), Some(started + Duration::from_secs(29)));
        assert!(started + Duration::from_secs(29) > Instant::now() + super::super::EXPIRING_PROOF);
        // A proof the token's own end cut short is expiring by either end.
        let short = serde_json::json!({"validUntilMs": now_ms + 5_000});
        assert_eq!(ahead.counted_end(&short), Some(started + Duration::from_secs(14)));
        // A clock that is behind: both ends are the window.
        let behind = test_clock(started, Some(now_ms + 10_000), true);
        let fresh = serde_json::json!({"validUntilMs": now_ms + 40_000});
        let (deadline, _) = behind.bounds(&fresh).unwrap();
        assert!(deadline <= started + Duration::from_secs(29));
        assert!(deadline > started + Duration::from_secs(28));
        assert_eq!(behind.counted_end(&fresh), Some(started + Duration::from_secs(29)));
        // No longer than the window the deadline allows; nothing without the
        // server's date, or for an end before it.
        let long = serde_json::json!({"validUntilMs": now_ms - 10_000 + 600_000});
        assert_eq!(
            ahead.counted_end(&long),
            Some(started + Duration::from_millis(MAX_REQUESTED_WINDOW_MS - 1_000))
        );
        let undated = test_clock(started, None, true);
        assert_eq!(undated.counted_end(&fresh), None);
        assert_eq!(ahead.counted_end(&serde_json::json!({"validUntilMs": now_ms - 20_000})), None);
        assert_eq!(ahead.counted_end(&serde_json::json!({})), None);
    }

    #[test]
    fn a_clock_ahead_of_the_server_by_the_whole_window_is_named() {
        let date = Some(132_000);
        let half_second = Duration::from_millis(500);
        // By its date the server holds the thirty-second proof 28.5 s more;
        // this computer's clock reads it as over.
        assert!(clock_ahead(162_000, 162_000, date, half_second, true));
        assert!(clock_ahead(162_000, 200_000, date, half_second, true));
        // Not while the local clock leaves the proof time, when the server's
        // date leaves it none either, or for a window longer than any asked
        // for.
        assert!(!clock_ahead(162_000, 161_900, date, half_second, true));
        assert!(!clock_ahead(162_000, 162_000, date, Duration::from_secs(29), true));
        assert!(!clock_ahead(300_000, 300_000, date, half_second, true));
        // As the bounds of an answer read it.
        let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
        let proof = serde_json::json!({"validUntilMs": now_ms - 10_000});
        let ahead = test_clock(Instant::now(), Some(now_ms - 40_000), true);
        assert_eq!(ahead.bounds(&proof).unwrap_err(), CLOCK_AHEAD);
    }

    #[test]
    fn a_sign_in_names_a_clock_ahead_as_a_renewal_does() {
        // At a sign-in this computer's clock reads the server's proof as over:
        // by the server's date, and without it in a fresh answer. It read
        // only as "authorization_time_window_unavailable", and nothing said
        // that the clock has to be set.
        let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
        let proof = serde_json::json!({"validUntilMs": now_ms - 10_000});
        let dated = test_clock(Instant::now(), Some(now_ms - 40_000), true);
        assert_eq!(dated.deadline(&proof).unwrap_err(), CLOCK_AHEAD);
        let undated = test_clock(Instant::now(), None, true);
        assert_eq!(undated.deadline(&proof).unwrap_err(), CLOCK_AHEAD);
        // An answer that may come from a store, or one just over, still says
        // nothing of the clock.
        let stored = test_clock(Instant::now(), None, false);
        assert_eq!(stored.deadline(&proof).unwrap_err(), "authorization_time_window_unavailable");
        let just_over = serde_json::json!({"validUntilMs": now_ms - 100});
        assert_eq!(undated.deadline(&just_over).unwrap_err(), "authorization_time_window_unavailable");
    }

    #[test]
    fn an_answer_read_across_a_sleep_is_no_answer_and_names_no_clock() {
        // The request went out a minute ago by the wall clock, but the
        // monotonic clock, which stood still while the computer slept, says
        // it took half a second. The server gave its thirty-second proof
        // before the sleep. By its date, and without it, this read as a
        // clock ahead of the server's by the whole window: the session
        // paused for 30 s and the owner was told to set a clock that is right.
        let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
        let started = Instant::now() - Duration::from_millis(500);
        let proof = serde_json::json!({"validUntilMs": now_ms - 30_000});
        for second in [Some(now_ms - 60_000), None] {
            let slept = ProofClock {
                started,
                wall_started_ms: now_ms - 60_000,
                server_second_ms: second,
                fresh: true,
                offered: second.is_some(),
            };
            assert_eq!(slept.bounds(&proof).unwrap_err(), ACROSS_SLEEP, "{second:?}");
            assert_eq!(slept.deadline(&proof).unwrap_err(), ACROSS_SLEEP, "{second:?}");
            // So too a proof that would still have time left by the wall clock.
            let fresh = serde_json::json!({"validUntilMs": now_ms + 20_000});
            assert_eq!(slept.bounds(&fresh).unwrap_err(), ACROSS_SLEEP, "{second:?}");
        }
        assert_ne!(ACROSS_SLEEP, CLOCK_AHEAD);
        // The two clocks may disagree by two seconds without that.
        let sent = Sent { at: started, wall_ms: now_ms - 2_400 };
        assert!(!sent.slept_before(Instant::now(), now_ms));
        let sent = Sent { at: started, wall_ms: now_ms - 3_000 };
        assert!(sent.slept_before(Instant::now(), now_ms));
        // A wall clock set back says nothing of a sleep.
        let sent = Sent { at: started, wall_ms: now_ms + 60_000 };
        assert!(!sent.slept_before(Instant::now(), now_ms));
    }

    #[test]
    fn an_undated_proof_read_as_over_by_more_than_its_request_took_names_a_clock_ahead() {
        let half_second = Duration::from_millis(500);
        // Behind a proxy that drops the date, the server's proof reads as over
        // by 3 s, after a request of half a second: the server gives no proof
        // that is over when it handles the request, so this clock is ahead.
        // It read as "unavailable", every step waited, and the Agents stopped
        // without the clock being named.
        assert!(clock_ahead(162_000, 165_000, None, half_second, true));
        assert!(clock_ahead(162_000, 200_000, None, half_second, true));
        // Not within the round trip and the two seconds that are not worth
        // saying, which a proof that ran out on the way back can read too;
        // nor from an answer that may have come from a store.
        assert!(!clock_ahead(162_000, 162_000, None, half_second, true));
        assert!(!clock_ahead(162_000, 164_500, None, half_second, true));
        assert!(!clock_ahead(162_000, 170_000, None, Duration::from_secs(7), true));
        assert!(!clock_ahead(162_000, 200_000, None, half_second, false));
        // As the bounds of an answer read it.
        let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
        let proof = serde_json::json!({"validUntilMs": now_ms - 10_000});
        let undated = test_clock(Instant::now(), None, true);
        assert_eq!(undated.bounds(&proof).unwrap_err(), CLOCK_AHEAD);
        let stored = test_clock(Instant::now(), None, false);
        assert_eq!(stored.bounds(&proof).unwrap_err(), "authorization_time_window_unavailable");
        let just_over = serde_json::json!({"validUntilMs": now_ms - 100});
        assert_eq!(undated.bounds(&just_over).unwrap_err(), "authorization_time_window_unavailable");
    }

    #[test]
    fn an_undated_proof_longer_than_the_default_window_is_held_to_it_from_the_send() {
        let started = Instant::now();
        let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
        let undated = test_clock(started, None, true);
        let (deadline, allowance) =
            undated.bounds(&serde_json::json!({"validUntilMs": now_ms + 120_000})).unwrap();
        assert!(deadline >= started + Duration::from_secs(30), "{:?}", deadline - started);
        assert!(deadline <= started + Duration::from_millis(30_001), "{:?}", deadline - started);
        // The rest of the window the local clock reads is left out, so that a
        // lease the server cut to that window is read within it.
        assert!(allowance > Duration::from_secs(89) && allowance < Duration::from_secs(91), "{allowance:?}");
        let half_second = Duration::from_millis(500);
        assert_eq!(renewed_remaining_ms(252_000, 132_200, None, half_second), Some(29_500));
        assert_eq!(renewed_remaining_ms(162_000, 100_000, None, half_second), Some(29_500));
        assert_eq!(renewed_remaining_ms(162_000, 100_000, None, Duration::from_secs(30)), None);
        // Within the default window it is held to it from the send as well:
        // a clock half a second behind read 31 s, which outlasted the
        // server's window by as much. A clock ahead cuts it by itself. Dated,
        // it is read as before.
        assert_eq!(renewed_remaining_ms(131_000, 100_000, None, half_second), Some(29_500));
        assert_eq!(renewed_remaining_ms(120_000, 100_000, None, half_second), Some(20_000));
        assert_eq!(renewed_remaining_ms(100_000, 100_000, None, half_second), None);
        assert_eq!(
            renewed_remaining_ms(252_000, 132_200, Some(132_000), half_second),
            Some(118_500)
        );
        // A sign-in reads it by the same rule. Its server gives the default
        // window, which a clock 5 s behind reads as 35 s: held to 30 s from
        // the send, where it was refused and a computer more than a second
        // behind could not sign in.
        for until in [now_ms + 35_000, now_ms + 120_000] {
            let deadline = undated.deadline_ms(until).unwrap();
            assert!(deadline >= started + Duration::from_secs(30), "{:?}", deadline - started);
            let held = deadline - started;
            assert!(deadline <= started + Duration::from_millis(30_001), "{held:?}");
        }
        // One sent too long ago has no time left, as a renewal's has none.
        let late =
            test_clock(Instant::now() - Duration::from_secs(30), None, true);
        assert_eq!(
            late.deadline_ms(now_ms + 35_000).unwrap_err(),
            "authorization_time_window_unavailable"
        );
        // Within the default window, it is read with the local clock as before.
        let within = undated.deadline_ms(now_ms + 20_000).unwrap();
        assert!(within > Instant::now() + Duration::from_secs(19));
        assert!(within < Instant::now() + Duration::from_secs(21));
    }
}
