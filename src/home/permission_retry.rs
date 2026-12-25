//! One due-time authority: redraws/rebinding cannot bypass a failed-read backoff.
use crate::hagency::permission_failure::Recovery;
use std::time::{Duration, Instant, SystemTime};

#[derive(Default)]
pub(super) struct PermissionRetry {
    started: bool,
    failures: u8,
    idle_polls: u8,
    service_waits: u8,
    pub next: Option<Instant>,
    pub last_success: Option<SystemTime>,
}

impl PermissionRetry {
    pub fn due(&self, now: Instant) -> bool {
        !self.started || self.next.is_some_and(|at| at <= now)
    }
    pub fn begin(&mut self) {
        self.started = true;
        self.next = None;
    }
    pub fn success(&mut self, now: Instant) {
        self.failures = 0;
        self.idle_polls = 0;
        self.service_waits = 0;
        self.last_success = Some(SystemTime::now());
        self.next = Some(now + Duration::from_secs(2));
    }
    /// Healthy poll in an idle room with no active agent runs, waiting approvals,
    /// or visible notices: back off progressively (2s -> 4s -> 8s -> 15s) until
    /// new room activity or a manual check resets the cadence.
    pub fn success_idle(&mut self, now: Instant) {
        self.failures = 0;
        self.service_waits = 0;
        self.last_success = Some(SystemTime::now());
        let delay = (2u64 << self.idle_polls.min(3)).min(15);
        self.idle_polls = self.idle_polls.saturating_add(1);
        self.next = Some(now + Duration::from_secs(delay));
    }
    /// Service is unavailable while nothing in this room depends on it yet:
    /// back off progressively (2s -> 4s -> 8s -> 15s -> 30s) instead of waking every 2s.
    pub fn wait_for_service(&mut self, now: Instant) {
        self.started = true;
        let delay = (2u64 << self.service_waits.min(4)).min(30);
        self.service_waits = self.service_waits.saturating_add(1);
        self.next = Some(now + Duration::from_secs(delay));
    }
    pub fn failed(&mut self, recovery: Recovery, now: Instant, jitter: f64) {
        self.started = true;
        self.idle_polls = 0;
        self.service_waits = 0;
        self.failures = self.failures.saturating_add(1);
        self.next = (recovery == Recovery::Transient).then(|| {
            let base = (5u64 << self.failures.saturating_sub(1).min(4)).min(60);
            now + Duration::from_secs_f64(
                (base as f64 * (0.8 + jitter.clamp(0.0, 1.0) * 0.4)).min(60.0),
            )
        });
    }
    pub fn interrupted(&mut self, now: Instant) {
        self.idle_polls = 0;
        self.service_waits = 0;
        self.next = Some(now);
    }
    /// Bring the next read forward, as after a decision was sent. A failed
    /// read's back-off and a paused schedule stay as they are.
    pub fn sooner(&mut self, at: Instant) {
        if self.failures == 0 {
            self.idle_polls = 0;
            self.service_waits = 0;
            if self.next.is_some_and(|next| at < next) {
                self.next = Some(at);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn temporary_failures_back_off_with_bounded_jitter_and_reset_after_success() {
        let start = Instant::now();
        let mut retry = PermissionRetry::default();
        assert!(retry.due(start));
        for expected in [5.0, 10.0, 20.0, 40.0, 60.0, 60.0] {
            retry.begin();
            assert!(!retry.due(start));
            retry.failed(Recovery::Transient, start, 0.5);
            let at = retry.next.unwrap();
            assert_eq!(at.duration_since(start).as_secs_f64(), expected);
            assert!(!retry.due(at - Duration::from_millis(1)));
            assert!(retry.due(at));
        }
        retry.success(start);
        assert!(retry.last_success.is_some());
        retry.begin();
        retry.failed(Recovery::Transient, start, 0.0);
        assert_eq!(
            retry.next.unwrap().duration_since(start),
            Duration::from_secs(4)
        );
        retry.begin();
        retry.failed(Recovery::Transient, start, 1.0);
        assert_eq!(
            retry.next.unwrap().duration_since(start),
            Duration::from_secs(12)
        );
    }
    #[test]
    fn a_sent_decision_brings_only_a_healthy_schedule_forward() {
        let start = Instant::now();
        let soon = start + Duration::from_millis(500);
        let mut retry = PermissionRetry::default();
        retry.begin();
        retry.sooner(soon);
        assert!(retry.next.is_none(), "a read in flight is not rescheduled");
        retry.success(start);
        retry.sooner(soon);
        assert_eq!(retry.next, Some(soon));
        retry.sooner(start + Duration::from_secs(1));
        assert_eq!(retry.next, Some(soon), "never later than already due");
        retry.begin();
        retry.failed(Recovery::Transient, start, 0.5);
        let backoff = retry.next;
        retry.sooner(soon);
        assert_eq!(retry.next, backoff, "a failed read keeps its back-off");
        retry.begin();
        retry.failed(Recovery::SignIn, start, 0.5);
        retry.sooner(soon);
        assert!(retry.next.is_none(), "a paused schedule stays paused");
    }
    #[test]
    fn a_failed_hour_cannot_repeat_the_old_two_second_polling_loop() {
        let start = Instant::now();
        for jitter in [0.0, 0.5, 1.0] {
            let mut retry = PermissionRetry::default();
            let mut requests = 0;
            for second in 0..3600 {
                let now = start + Duration::from_secs(second);
                // Frequent render/rebind checks cannot move the original deadline.
                for _ in 0..10 {
                    if retry.due(now) {
                        requests += 1;
                        retry.begin();
                        retry.failed(Recovery::Transient, now, jitter);
                    }
                }
            }
            assert!(
                (60..85).contains(&requests),
                "jitter={jitter}, requests={requests}"
            );
        }
    }

    #[test]
    fn permanent_failures_stay_paused_until_an_explicit_check_or_new_scope() {
        let now = Instant::now();
        for recovery in [
            Recovery::SignIn,
            Recovery::Access,
            Recovery::Service,
            Recovery::Unsupported,
            Recovery::ManagementNotConfigured,
            Recovery::Retired,
            Recovery::Manual,
        ] {
            let mut retry = PermissionRetry::default();
            retry.begin();
            retry.failed(recovery, now, 0.5);
            assert!(retry.next.is_none());
            assert!(!retry.due(now + Duration::from_secs(86400)));
            // Manual refresh calls begin directly; only its successful result resumes polling.
            retry.begin();
            retry.success(now);
            assert!(!retry.due(now + Duration::from_secs(1)));
            assert!(retry.due(now + Duration::from_secs(2)));
        }
    }

    #[test]
    fn idle_polls_back_off_and_reset_on_activity_or_expedite() {
        let start = Instant::now();
        let mut retry = PermissionRetry::default();
        for expected in [2u64, 4, 8, 15, 15] {
            retry.begin();
            retry.success_idle(start);
            assert_eq!(
                retry.next.unwrap().duration_since(start),
                Duration::from_secs(expected)
            );
        }
        // Expediting brings the schedule forward and resets the idle backoff.
        retry.sooner(start + Duration::from_millis(200));
        assert_eq!(
            retry.next.unwrap().duration_since(start),
            Duration::from_millis(200)
        );
        retry.begin();
        retry.success_idle(start);
        assert_eq!(
            retry.next.unwrap().duration_since(start),
            Duration::from_secs(2)
        );
    }
}
