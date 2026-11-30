//! The steps of the Codex drivers between the preparation of a turn and the
//! first ask of its start: the renewal the start needs, then the proof the
//! start is begun under and the record of its attempt (`begin_start`). The
//! drivers make them with the host's connection, the owner store, a process
//! sink and its control; here they take only the driver's lease
//! (`BeforeStart`), so that a test reaches them with a stand-in.
use super::{NativeError, guarded, io};
use std::{future::Future, time::Instant};
use tokio::sync::watch;

/// A Codex driver's lease, as the steps before the start of a turn read it,
/// renew it and take its proof.
pub(super) trait BeforeStart: Send + Sync {
    /// The proof the start is begun under.
    type Proof;
    /// The lease's counted end and its renewal moment.
    fn times(&self) -> (Instant, Instant);
    /// Renews the lease, as the driver's other steps do.
    fn renew(&mut self) -> impl Future<Output = Result<(), NativeError>> + Send;
    /// A proof of the lease in force.
    fn proof(&self) -> impl Future<Output = Result<Self::Proof, NativeError>> + Send;
}

/// The steps before the first ask of a start. First the renewal the start
/// needs: one that is due, or falls due within the start's asks
/// (`io::start_renewal_moment`), is made now. None is made while the start
/// is asked, and its asks stop at that renewal
/// (`StartLease::between_renewals` in `context_io`). Then the proof, under
/// the lease that renewal left, and `record`, which records the start's
/// attempt under it.
///
/// A stop and the lease's end end the renewal and the proof (`guarded`), as
/// they end every step of the driver; the record is not cut short. A failure
/// is named with the step it ended at (`io::ended_before_its_turn`):
/// `renew`, or `begin` for the proof and the record.
pub(super) async fn begin_start<L: BeforeStart, B, R>(
    cancel: &mut watch::Receiver<bool>,
    lease: &mut L,
    record: impl FnOnce(L::Proof) -> R,
) -> Result<B, NativeError>
where
    R: Future<Output = Result<B, NativeError>>,
{
    let (until, _) = lease.times();
    guarded(cancel, until, || renew_if_due(&mut *lease))
        .await
        .inspect_err(|error| io::ended_before_its_turn("renew", error))?;
    let (until, _) = lease.times();
    let proof = guarded(cancel, until, || lease.proof())
        .await
        .inspect_err(|error| io::ended_before_its_turn("begin", error))?;
    record(proof)
        .await
        .inspect_err(|error| io::ended_before_its_turn("begin", error))
}

/// Renews the lease when its renewal is due, or falls due within the
/// start's asks.
async fn renew_if_due(lease: &mut impl BeforeStart) -> Result<(), NativeError> {
    let (until, renew_at) = lease.times();
    if Instant::now() >= io::start_renewal_moment(renew_at, until) {
        lease.renew().await.inspect_err(|error| {
            tracing::warn!(code = %error.code, "Shared activity renewal before a turn's start failed");
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::native::failure;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering::SeqCst},
    };
    use std::time::Duration;

    /// A lease that stands in for a Codex driver's. Each renewal moves its
    /// epoch, as the server does, and grants thirty seconds; a proof
    /// carries the epoch in force.
    struct Lease {
        until: Instant,
        renew_at: Instant,
        epoch: u64,
        renewals: u32,
        refused: bool,
        proofs: AtomicU32,
    }
    impl Lease {
        /// A lease that ends `left` seconds from now, whose renewal moment
        /// is `due_in` seconds from now.
        fn new(left: u64, due_in: u64) -> Self {
            Self {
                until: Instant::now() + Duration::from_secs(left),
                renew_at: Instant::now() + Duration::from_secs(due_in),
                epoch: 0,
                renewals: 0,
                refused: false,
                proofs: AtomicU32::new(0),
            }
        }
    }
    impl BeforeStart for Lease {
        type Proof = u64;
        fn times(&self) -> (Instant, Instant) {
            (self.until, self.renew_at)
        }
        async fn renew(&mut self) -> Result<(), NativeError> {
            self.renewals += 1;
            if self.refused {
                return Err(failure(409, io::EPOCH_REPLACED));
            }
            let granted = Instant::now();
            self.until = granted + Duration::from_secs(30);
            self.renew_at = io::renewal_moment(granted, self.until);
            self.epoch += 1;
            Ok(())
        }
        async fn proof(&self) -> Result<u64, NativeError> {
            self.proofs.fetch_add(1, SeqCst);
            Ok(self.epoch)
        }
    }

    /// A thirty-second lease granted nine seconds ago: its renewal falls due
    /// a second on, within the start's asks. It is made before the start is
    /// begun, and the attempt is recorded under the epoch it moved to.
    /// Granted a second ago, it is not made: the asks have nine seconds.
    /// Nor is that of a two-minute lease, whose renewal moment is a second on
    /// too: the asks have their whole time before it is due at the latest.
    #[tokio::test]
    async fn a_renewal_due_within_the_asks_is_made_before_a_codex_start() {
        for (left, due_in, renewed) in [(21, 1, 1), (29, 9, 0), (111, 1, 0)] {
            let mut lease = Lease::new(left, due_in);
            let (_send, mut cancel) = watch::channel(false);
            let begun = begin_start(&mut cancel, &mut lease, |epoch| async move {
                Ok::<_, NativeError>(epoch)
            })
            .await
            .unwrap();
            let case = format!("{left} s left, renewal due in {due_in} s");
            assert_eq!(lease.renewals, renewed, "{case}");
            assert_eq!(
                begun,
                u64::from(renewed),
                "begun under the renewed epoch: {case}"
            );
        }
    }

    /// The renewal the start needs is refused: no proof is taken and no
    /// attempt recorded, so nothing is asked, and the line for work that
    /// ended before its turn names the renewal.
    #[tokio::test]
    async fn a_renewal_refused_before_a_codex_start_is_named_and_nothing_starts() {
        let mut lease = Lease::new(21, 1);
        lease.refused = true;
        let recorded = &AtomicBool::new(false);
        let (_send, mut cancel) = watch::channel(false);
        let (begun, log) = logged(begin_start(&mut cancel, &mut lease, move |_| async move {
            recorded.store(true, SeqCst);
            Ok::<_, NativeError>(())
        }))
        .await;
        assert_eq!(begun.unwrap_err().code, io::EPOCH_REPLACED);
        assert_eq!(lease.renewals, 1);
        assert_eq!(lease.proofs.load(SeqCst), 0, "a proof was taken");
        assert!(!recorded.load(SeqCst), "an attempt was recorded");
        assert!(ended_at(&log, "renew"), "{log}");
    }

    /// The record of the start's attempt fails: the line names the step that
    /// begins the start.
    #[tokio::test]
    async fn a_codex_start_that_cannot_be_recorded_is_named() {
        let mut lease = Lease::new(29, 9);
        let (_send, mut cancel) = watch::channel(false);
        let (begun, log) = logged(begin_start(&mut cancel, &mut lease, |_| async {
            Err::<(), _>(failure(503, "management_unavailable"))
        }))
        .await;
        assert_eq!(begun.unwrap_err().code, "management_unavailable");
        assert_eq!(lease.renewals, 0, "not due: not renewed");
        assert!(ended_at(&log, "begin"), "{log}");
    }

    /// Whether `log` has the line for work that ended before its turn, at
    /// `stage`.
    fn ended_at(log: &str, stage: &str) -> bool {
        log.lines().any(|line| {
            line.contains("Pooled work ended before its turn began")
                && line.contains(&format!("stage=\"{stage}\""))
        })
    }

    /// `run`, and what it logged on this thread.
    async fn logged<T>(run: impl Future<Output = T>) -> (T, String) {
        #[derive(Clone, Default)]
        struct Lines(Arc<std::sync::Mutex<Vec<u8>>>);
        impl std::io::Write for Lines {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Lines {
            type Writer = Lines;
            fn make_writer(&'a self) -> Lines {
                self.clone()
            }
        }
        let lines = Lines::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(lines.clone())
            .with_ansi(false)
            .without_time()
            .finish();
        let value = {
            let _logging = tracing::subscriber::set_default(subscriber);
            run.await
        };
        let log = String::from_utf8_lossy(&lines.0.lock().unwrap()).into_owned();
        (value, log)
    }
}
