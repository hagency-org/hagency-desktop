//! Where something the server granted ends on this computer's wall clock.
//!
//! The server states the end of a lease or a proof on its own clock. This
//! computer reads that end against its wall clock as well as its monotonic
//! one, because only the wall clock runs on while the computer sleeps. A wall
//! clock that is behind the server's reads the stated end late, by as much as
//! it is behind, and after a sleep past the end it would hold the grant that
//! much longer than the server does. So the end is also placed in this
//! computer's own terms: where the time the server's count left from the
//! request runs out, read from the wall clock as it stood when the request
//! went out. The earlier of the two is the end on the wall clock.
use std::time::Duration;

/// How much earlier the end in this computer's terms has to lie before it
/// replaces the stated one. On a clock that is right it lies this second
/// plus the request's transit earlier: the count runs from the send and
/// charges a whole second for the server's time, which a `Date` gives to its
/// second. What the `Date` rounds away comes off that second, so the stated
/// end is kept when the request took less; an answer timed in its body, to
/// the millisecond, always gets the end in this computer's terms, which is
/// where the monotonic count ends it. A clock behind by less than this keeps
/// an end at most this late, the second the wall clock is read with anyway.
/// Do not tighten or widen it (ADR 0016, rule 4).
pub const WALL_END_TOLERANCE_MS: u64 = 1_000;

/// The end of a grant on this computer's wall clock, in milliseconds since
/// 1970: `stated_ms`, the end the server stated on its clock, or, when it lies
/// earlier by more than `WALL_END_TOLERANCE_MS`, `wall_at_send_ms`, the wall
/// clock when the request went out, plus `left`, what the count of the grant
/// left of it from that moment (the end the grant is held to on the monotonic
/// clock, less the moment the request went out). With the server's time in
/// the answer, `left` is at most the stated end less that time; without it,
/// it is what the grant is held to. Either way it is counted from before the
/// server handled the request, so the end it gives lies no later than the
/// server's own, read on this computer's clock.
///
/// It only ever moves an end earlier: a clock that is ahead of the server's
/// reads the stated end early already, and keeps it.
pub fn held_wall_end_ms(stated_ms: u64, wall_at_send_ms: u64, left: Duration) -> u64 {
    let left_ms = u64::try_from(left.as_millis()).unwrap_or(u64::MAX);
    let local = wall_at_send_ms.saturating_add(left_ms);
    if local.saturating_add(WALL_END_TOLERANCE_MS) < stated_ms {
        local
    } else {
        stated_ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clock_behind_holds_the_end_in_its_own_terms_and_a_clock_ahead_keeps_the_stated_one() {
        let left = Duration::from_secs(120);
        // The server's clock is two minutes ahead of this one: its end reads
        // two minutes late here, and is placed where its count runs out.
        assert_eq!(held_wall_end_ms(1_240_000, 1_000_000, left), 1_120_000);
        // This clock is ahead: the stated end is read early already.
        assert_eq!(held_wall_end_ms(1_000_000, 1_120_000, left), 1_000_000);
        // The two agree but for the rounding of the readings.
        assert_eq!(held_wall_end_ms(1_120_000, 1_000_000, left), 1_120_000);
        assert_eq!(held_wall_end_ms(1_120_999, 1_000_000, left), 1_120_999);
        assert_eq!(held_wall_end_ms(1_121_001, 1_000_000, left), 1_120_000);
        // Nothing overflows.
        assert_eq!(held_wall_end_ms(u64::MAX, u64::MAX, Duration::MAX), u64::MAX);
        assert_eq!(held_wall_end_ms(u64::MAX, 1_000_000, left), 1_120_000);
    }
}
