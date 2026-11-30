//! Renewals of a session whose answers lose the server's date, over real TCP,
//! through minutes that the test moves on in place of waiting for them.
use super::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// A server that grants each renewal the window it asks for, up to two
/// minutes or the window it is configured for, `window_ms`, never moves a
/// session's end back, and ends none past the owner's token, as the Hagency
/// server does. Its clock is this computer's wall clock, `ahead_ms` ahead of
/// it; the test moves time on by moving back every time that the server and
/// the session keep (`pass`). Its answers carry its date when `dated`, and
/// its time in their body when `timed`, to a renewal, and to an identity
/// check as well when `timed_identity`. They say that they were not stored,
/// but for an identity check's when `identity_stored`, as behind a proxy
/// that drops `Cache-Control` there.
struct Server {
    session_until: AtomicU64,
    token_until: AtomicU64,
    window_ms: AtomicU64,
    ahead_ms: AtomicU64,
    dated: AtomicBool,
    timed: AtomicBool,
    timed_identity: AtomicBool,
    identity_stored: AtomicBool,
    asked: std::sync::Mutex<Vec<u64>>,
}

impl Server {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            session_until: AtomicU64::new(0),
            token_until: AtomicU64::new(u64::MAX),
            window_ms: AtomicU64::new(120_000),
            ahead_ms: AtomicU64::new(0),
            dated: AtomicBool::new(false),
            timed: AtomicBool::new(false),
            timed_identity: AtomicBool::new(false),
            identity_stored: AtomicBool::new(false),
            asked: std::sync::Mutex::new(Vec::new()),
        })
    }

    /// The server's clock now.
    fn now_ms(&self) -> u64 {
        wall_now_ms() + self.ahead_ms.load(Ordering::Acquire)
    }

    /// Where its session ends here, by this computer's clocks.
    fn session_end(&self) -> Instant {
        let left = self.session_until.load(Ordering::Acquire).saturating_sub(self.now_ms());
        Instant::now() + Duration::from_millis(left)
    }
}

async fn serve(server: Arc<Server>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}/", listener.local_addr().unwrap());
    let issuer = format!("{origin}auth/");
    tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut raw = Vec::new();
            let head = loop {
                let mut chunk = [0u8; 4096];
                let size = socket.read(&mut chunk).await.unwrap();
                assert!(size > 0, "request ended before its declared body");
                raw.extend_from_slice(&chunk[..size]);
                let request = String::from_utf8_lossy(&raw).into_owned();
                if let Some((head, body)) = request.split_once("\r\n\r\n") {
                    let length = head
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if body.len() >= length {
                        break head.to_owned();
                    }
                }
            };
            let line = head.lines().next().unwrap().to_owned();
            let asked = head.lines().find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case(AUTHORIZATION_WINDOW_V2_HEADER)
                    .then(|| value.trim().parse::<u64>().ok())
                    .flatten()
            });
            let now = server.now_ms();
            let mut stored = false;
            let (status, mut body, timed) = if line.starts_with("POST /hagency/api/v1/sessions/current/renew ") {
                let asked = asked.unwrap_or(30_000).clamp(30_000, 120_000);
                server.asked.lock().unwrap().push(asked);
                let token = server.token_until.load(Ordering::Acquire);
                if token <= now {
                    (401, json!({"code":"authorization_expired"}), false)
                } else {
                    let end = (now + asked.min(server.window_ms.load(Ordering::Acquire))).min(token);
                    let end = server.session_until.fetch_max(end, Ordering::AcqRel).max(end);
                    (200, json!({"validUntilMs": end}), server.timed.load(Ordering::Acquire))
                }
            } else if line.starts_with("GET /hagency/api/v1/identity ") {
                stored = server.identity_stored.load(Ordering::Acquire);
                (
                    200,
                    json!({"mxid":"@owner:test","subject":"subject","clientId":"client","issuer":issuer,"userId":"owner",
                        "validUntilMs": server.session_until.load(Ordering::Acquire)}),
                    server.timed_identity.load(Ordering::Acquire),
                )
            } else {
                (404, json!({"code":"not_found"}), false)
            };
            if timed {
                body["observedAtMs"] = json!(now);
            }
            let date = if server.dated.load(Ordering::Acquire) {
                format!("Date: {}\r\n", httpdate::fmt_http_date(UNIX_EPOCH + Duration::from_millis(now)))
            } else {
                String::new()
            };
            let unstored = if stored { "" } else { "Cache-Control: no-store\r\n" };
            let body = body.to_string();
            socket
                .write_all(
                    format!(
                        "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\n{unstored}{date}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        }
    });
    origin
}

/// A session of this host on the server at `origin`, made by no answer, as a
/// restored one is.
fn session(origin: &str) -> RemoteSession {
    let now = Instant::now();
    RemoteSession {
        matrix_source: None,
        token: "owner-session".into(),
        oauth_token: "access".into(),
        user_id: "owner".into(),
        device: None,
        refresh_token: None,
        oauth_expires: now + Duration::from_secs(3_600),
        authorized_until: now,
        authorized_until_ms: 0,
        last_read: None,
        clock_allowance: Duration::ZERO,
        full_window: Duration::ZERO,
        sdk_refreshed: None,
        server_clock: ServerClock::of(false),
        time_read: None,
        invalidated: false,
        binding: Binding {
            origin: origin.into(),
            client_id: "client".into(),
            installation_id: "installation".into(),
            name: "fixture".into(),
            owner: Some("@owner:test".into()),
            subject: Some("subject".into()),
        },
        checked: now,
        expires: now + Duration::from_secs(3_600),
    }
}

/// Moves time on by `by`, in place of waiting for it: every time that the
/// session and the server keep moves back by as much. Across a sleep of this
/// computer, `slept`, the monotonic clock stood still while the wall clock
/// and the server's ran on, so only the times by those move.
fn pass(session: &mut RemoteSession, server: &Server, by: Duration, slept: bool) {
    let ms = by.as_millis() as u64;
    if !slept {
        let back = |at: Instant| at.checked_sub(by).expect("a monotonic clock older than one step");
        session.authorized_until = back(session.authorized_until);
        session.checked = back(session.checked);
        session.oauth_expires = back(session.oauth_expires);
        session.expires = back(session.expires);
        if let Some(read) = &mut session.last_read {
            read.end = back(read.end);
            read.sent.at = back(read.sent.at);
        }
    }
    session.authorized_until_ms = session.authorized_until_ms.saturating_sub(ms);
    if let Some(read) = &mut session.last_read {
        read.stated -= ms;
        read.sent.wall_ms -= ms;
    }
    server.session_until.fetch_sub(ms, Ordering::AcqRel);
    let _ = server.token_until.fetch_update(Ordering::AcqRel, Ordering::Acquire, |until| {
        (until != u64::MAX).then(|| until - ms)
    });
}

/// Renews the session now, as the worker does once its proof was checked a
/// while ago, and gives back when the request went out at the earliest.
async fn renew_now(session: &mut RemoteSession) -> Result<Instant, Error> {
    session.checked = Instant::now() - Duration::from_secs(30);
    let sent = Instant::now();
    renew(session).await.map(|()| sent)
}

/// The renewals ten seconds apart that the test runs: five minutes of them.
const RENEWALS: u32 = 30;
const SPACING: Duration = Duration::from_secs(10);

/// Runs `RENEWALS` renewals `SPACING` apart, and checks after each that the
/// proof in hand is held to 30 s from its request, so that this host is
/// never without one between two renewals, and to no later than the
/// server's session ends.
async fn renewals_keep_a_proof(session: &mut RemoteSession, server: &Server, what: &str) {
    for renewal in 0..RENEWALS {
        let sent = renew_now(session)
            .await
            .unwrap_or_else(|error| panic!("{what}, renewal {renewal}: {error:?}"));
        assert!(
            session.authorized_until >= sent + Duration::from_secs(30),
            "{what}, renewal {renewal}: held {:?} from its request",
            session.authorized_until.saturating_duration_since(sent)
        );
        assert!(session.authorized_until <= server.session_end(), "{what}, renewal {renewal}");
        pass(session, server, SPACING, false);
    }
}

#[tokio::test]
async fn after_a_dated_longer_window_and_a_sleep_undated_renewals_keep_a_proof_for_minutes() {
    let server = Server::new();
    let origin = serve(server.clone()).await;
    // A session that dated answers made, as a sign-in's.
    let mut session = session(&origin);
    session.server_clock = ServerClock::of(true);
    // A dated answer grants the two minutes asked for.
    server.dated.store(true, Ordering::Release);
    let sent = renew_now(&mut session).await.unwrap();
    assert!(session.authorized_until >= sent + Duration::from_secs(118));
    // The lid closes for 30 s, and opens behind a proxy that drops the date.
    // The first proof after the sleep has nothing before it to be read
    // against, and is held to 30 s from its request, while the server ends
    // the session two minutes after it. When the renewals after it asked for
    // the default window, the server kept that end, each proof was held to
    // the first one's end, and from there on to 90 s before where the server
    // placed it: this host held no proof until the answers carried the date
    // again, the computer slept again, or the process restarted.
    pass(&mut session, &server, Duration::from_secs(30), true);
    server.dated.store(false, Ordering::Release);
    renewals_keep_a_proof(&mut session, &server, "after a sleep").await;
    assert!(server.asked.lock().unwrap().iter().all(|window| *window == 120_000));
}

#[tokio::test]
async fn a_new_process_against_a_kept_longer_end_keeps_a_proof_for_minutes() {
    // A process before this one was granted two minutes 30 s ago; this one
    // starts from no answer, behind a proxy that drops the date.
    let server = Server::new();
    server.session_until.store(wall_now_ms() + 90_000, Ordering::Release);
    let origin = serve(server.clone()).await;
    let mut session = session(&origin);
    renewals_keep_a_proof(&mut session, &server, "after a restart").await;
}

#[tokio::test]
async fn a_lowered_window_under_a_kept_longer_end_holds_undated_proofs_short_by_what_it_had_left() {
    // A process before this one was granted two minutes 30 s ago, and the
    // server's window has since been lowered to the default 30 s; its
    // answers come without the date. The first proof has nothing before it
    // to be read against, and is held to 30 s from its request while the
    // server's session has 90 s left. The server grants each renewal after it
    // 30 s, which keeps that end until its clock passes it, and every proof is
    // held as far before the server's end as the first one was: the 60 s the
    // session had left beyond 30 s. So from 30 s after the first renewal
    // this host holds no proof (ADR 0016, Known bounds). This pins that gap:
    // a change that widens it fails here, and one that closes it changes
    // this test and that text together.
    let server = Server::new();
    server.window_ms.store(30_000, Ordering::Release);
    server.session_until.store(wall_now_ms() + 90_000, Ordering::Release);
    let origin = serve(server.clone()).await;
    let mut session = session(&origin);
    let mut without_proof = 0;
    for renewal in 0..RENEWALS {
        renew_now(&mut session)
            .await
            .unwrap_or_else(|error| panic!("renewal {renewal}: {error:?}"));
        let short = server.session_end().saturating_duration_since(session.authorized_until);
        assert!(
            short >= Duration::from_secs(59) && short <= Duration::from_secs(61),
            "renewal {renewal}: held {short:?} before the server's end"
        );
        if session.authorized_until < Instant::now() + Duration::from_secs(1) {
            without_proof += 1;
        }
        pass(&mut session, &server, SPACING, false);
    }
    assert_eq!(without_proof, RENEWALS - 3);
    assert!(server.asked.lock().unwrap().iter().all(|window| *window == 120_000));
}

#[tokio::test]
async fn a_window_lowered_under_a_running_host_leaves_it_no_proof_until_a_dated_answer() {
    // A host that keeps running renews every 10 s; the server grants two
    // minutes, its answers come without the date, and each proof is held to
    // 30 s from its request. Then the server's window is lowered to 30 s. It
    // keeps the end it gave last, so the next renewal states that end again
    // and is held to the proof before it, and every proof from there on ends
    // here 90 s before the server's end: also once the server's clock has
    // passed that end, since the end it states then moves on by as much as
    // each proof does. So from 30 s after the last renewal before the window
    // was lowered, this host holds no proof, though it neither slept nor
    // restarted (ADR 0016, Known bounds). One answer with the server's date
    // places the end where the server has it, and every proof after it ends
    // with the server's session again. This pins the scope of that gap: a
    // change that ends it at the kept end fails here, and changes this test
    // and that text together.
    let server = Server::new();
    let origin = serve(server.clone()).await;
    let mut session = session(&origin);
    for renewal in 0..3 {
        let sent = renew_now(&mut session)
            .await
            .unwrap_or_else(|error| panic!("before, renewal {renewal}: {error:?}"));
        assert!(
            session.authorized_until >= sent + Duration::from_secs(30),
            "before, renewal {renewal}"
        );
        pass(&mut session, &server, SPACING, false);
    }
    server.window_ms.store(30_000, Ordering::Release);
    // Past the end the server kept, two minutes after the last renewal
    // above, by half a minute.
    for renewal in 0..15 {
        renew_now(&mut session)
            .await
            .unwrap_or_else(|error| panic!("lowered, renewal {renewal}: {error:?}"));
        let short = server.session_end().saturating_duration_since(session.authorized_until);
        assert!(
            short >= Duration::from_secs(89) && short <= Duration::from_secs(91),
            "lowered, renewal {renewal}: held {short:?} before the server's end"
        );
        // Held to the last proof before the window was lowered: 20 s and
        // 10 s left, and none from then on.
        let left = session.authorized_until.saturating_duration_since(Instant::now());
        assert_eq!(
            left < Duration::from_secs(1),
            renewal >= 2,
            "lowered, renewal {renewal}: {left:?} left"
        );
        pass(&mut session, &server, SPACING, false);
    }
    server.dated.store(true, Ordering::Release);
    let sent = renew_now(&mut session).await.unwrap();
    assert!(
        session.authorized_until >= sent + Duration::from_secs(28),
        "dated: held {:?} from its request",
        session.authorized_until.saturating_duration_since(sent)
    );
    assert!(session.authorized_until <= server.session_end(), "dated");
    pass(&mut session, &server, SPACING, false);
    server.dated.store(false, Ordering::Release);
    // The window is still 30 s, so each proof now ends with the server's
    // session: 30 s from its request, but for the millisecond that the
    // stated end and this computer's wall clock round away.
    for renewal in 0..RENEWALS {
        let sent = renew_now(&mut session)
            .await
            .unwrap_or_else(|error| panic!("after a dated answer, renewal {renewal}: {error:?}"));
        let short = server.session_end().saturating_duration_since(session.authorized_until);
        assert!(
            session.authorized_until >= sent + Duration::from_secs(29) && short < Duration::from_secs(1),
            "after a dated answer, renewal {renewal}: held {:?} from its request, {short:?} before the server's end",
            session.authorized_until.saturating_duration_since(sent)
        );
        pass(&mut session, &server, SPACING, false);
    }
    assert!(server.asked.lock().unwrap().iter().all(|window| *window == 120_000));
}

#[tokio::test]
async fn an_undated_proof_that_the_owners_token_cut_is_still_held_to_it() {
    // The owner's token ends 50 s from now, and the server ends the session
    // with it: the end it states stops moving on with its clock.
    let server = Server::new();
    server.token_until.store(wall_now_ms() + 50_000, Ordering::Release);
    let origin = serve(server.clone()).await;
    let mut session = session(&origin);
    let mut held_short = 0;
    for renewal in 0..5 {
        let sent = renew_now(&mut session).await.unwrap();
        // Never held past the server's session.
        assert!(session.authorized_until <= server.session_end(), "renewal {renewal}");
        if session.authorized_until < sent + Duration::from_secs(30) {
            held_short += 1;
        }
        pass(&mut session, &server, SPACING, false);
    }
    // Every renewal after the first was held short of 30 s from its request,
    // to where the first one placed the session's end.
    assert_eq!(held_short, 4);
    // Once the token has ended, the server refuses the renewal.
    assert!(renew_now(&mut session).await.is_err());
}

#[tokio::test]
async fn an_answer_with_the_servers_time_in_its_body_is_dated_without_the_date() {
    // As after a sleep behind a proxy that drops the date, against a server
    // whose renewals carry its time in their body: the proofs are read with
    // that time, as with the date.
    let server = Server::new();
    server.timed.store(true, Ordering::Release);
    let origin = serve(server.clone()).await;
    let mut session = session(&origin);
    let sent = renew_now(&mut session).await.unwrap();
    assert_eq!(session.server_clock, ServerClock::Dated);
    // Its identity check carries no time, and holds the proof to 30 s from
    // its own request: the proof is read without the server's time.
    assert_eq!(session.time_read, Some(false));
    assert!(session.authorized_until >= sent + Duration::from_secs(30));
    assert!(session.authorized_until <= sent + Duration::from_secs(31));
    // With the time in the identity check too, the proof is held to the two
    // minutes the server granted, less the second a date rounds away.
    server.timed_identity.store(true, Ordering::Release);
    pass(&mut session, &server, SPACING, false);
    let sent = renew_now(&mut session).await.unwrap();
    assert!(session.authorized_until >= sent + Duration::from_secs(118));
    assert!(session.authorized_until <= server.session_end());
    assert_eq!(session.time_read, Some(true));
    assert!(server.asked.lock().unwrap().iter().all(|window| *window == 120_000));
}

#[tokio::test]
async fn a_clock_behind_the_servers_ends_a_proof_a_sleep_ran_past() {
    // The server's clock is two minutes ahead of this one: the end it states
    // reads two minutes late here.
    let server = Server::new();
    server.ahead_ms.store(120_000, Ordering::Release);
    server.dated.store(true, Ordering::Release);
    let origin = serve(server.clone()).await;
    let mut session = session(&origin);
    let sent = renew_now(&mut session).await.unwrap();
    // By the server's date, the proof is held to the two minutes granted...
    assert!(session.authorized_until >= sent + Duration::from_secs(118));
    // ...and on the wall clock it ends two minutes from the request too, in
    // this computer's terms, not where the stated end reads on this clock.
    assert!(session.authorized_until_ms <= wall_now_ms() + 120_000, "{}", session.authorized_until_ms);
    // The lid closes at once and opens 130 s later: the count, kept on a
    // clock that stops in sleep, still has two minutes to run, and the stated
    // end, read on this clock, 110 s. The proof is over all the same.
    pass(&mut session, &server, Duration::from_secs(130), true);
    session.follow_wall_clock();
    assert!(session.authorized_until <= Instant::now());
    assert!(session.proof_ended());
}

/// `run`, and what it logged at info level and above on this thread.
async fn logged<T>(run: impl std::future::Future<Output = T>) -> (T, String) {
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
        .with_max_level(tracing::Level::INFO)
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

const WITHOUT_TIME: &str = "The session's proofs are read without the server's time";
const WITH_TIME_AGAIN: &str = "The session's proofs are read with the server's time again";

#[tokio::test]
async fn a_change_in_reading_the_servers_time_is_logged_once_with_the_answer_that_lacked_it() {
    let server = Server::new();
    server.dated.store(true, Ordering::Release);
    let origin = serve(server.clone()).await;
    let mut session = session(&origin);
    let ((), log) = logged(async {
        // A restored session whose first proof is read with the date: nothing
        // changed that an owner needs to know.
        renew_now(&mut session).await.unwrap();
        // The date is dropped on the way: once, however many renewals follow.
        server.dated.store(false, Ordering::Release);
        for _ in 0..3 {
            pass(&mut session, &server, SPACING, false);
            renew_now(&mut session).await.unwrap();
        }
        // It comes back: once.
        server.dated.store(true, Ordering::Release);
        for _ in 0..2 {
            pass(&mut session, &server, SPACING, false);
            renew_now(&mut session).await.unwrap();
        }
        // The renewals carry the server's time in their body, while a proxy
        // drops `Cache-Control` on the identity check: its date is not taken,
        // and the proof is read without the time again, by the identity check.
        server.timed.store(true, Ordering::Release);
        server.timed_identity.store(true, Ordering::Release);
        server.identity_stored.store(true, Ordering::Release);
        for _ in 0..2 {
            pass(&mut session, &server, SPACING, false);
            renew_now(&mut session).await.unwrap();
        }
    })
    .await;
    let lines = |what: &str| log.lines().filter(|line| line.contains(what)).collect::<Vec<_>>();
    let without = lines(WITHOUT_TIME);
    assert_eq!(without.len(), 2, "{log}");
    assert!(without[0].contains("answer=\"renewal\"") && without[0].contains("why=\"no_time\""), "{log}");
    assert!(without[1].contains("answer=\"identity\"") && without[1].contains("why=\"maybe_stored\""), "{log}");
    assert!(without.iter().all(|line| line.contains("held_ms=30000")), "{log}");
    assert_eq!(lines(WITH_TIME_AGAIN).len(), 1, "{log}");
    assert_eq!(session.time_read, Some(false));
}
