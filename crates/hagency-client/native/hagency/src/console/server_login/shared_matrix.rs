//! Rust-only SDK authorization. OAuth snapshots never enter local persistence.
use super::super::native::MatrixTokenSource;
use super::*;
use std::sync::Arc;
impl ServerLogin {
    pub(in crate::console) async fn authorize_matrix(
        &self,
        console: &super::super::Console,
        expected_origin: &str,
        expected_owner: &str,
        source: Arc<dyn MatrixTokenSource>,
    ) -> Result<String, &'static str> {
        let _transition = self.transition.lock().await;
        if self.stopped.load(Ordering::Acquire) {
            return Err("matrix_account_changed");
        }
        let started = Instant::now();
        tracing::debug!(
            stage = "owner_adoption_discovery",
            "Adopting SDK authorization"
        );
        crate::server_admission::discover(expected_origin)
            .await
            .map_err(|e| e.code())?;
        let snapshot = source
            .access_token()
            .await
            .map_err(super::super::native::sdk_source_failure)?;
        if snapshot.access_token.is_empty()
            || snapshot.access_token.len() > 4096
            || snapshot.client_id.is_empty()
            || snapshot.client_id.len() > 255
        {
            return Err("invalid_sdk_token");
        }
        let server = origin(expected_origin)?;
        let client = http()?;
        let (replaces, explicit) = match self
            .try_sdk_resume(
                console,
                expected_origin,
                expected_owner,
                source.clone(),
                &snapshot.client_id,
            )
            .await?
        {
            sdk_resume::Resume::Restored(cookie) => return Ok(cookie),
            sdk_resume::Resume::Register { replaces, explicit } => (replaces, explicit),
        };
        tracing::debug!(
            stage = "owner_adoption_grant",
            elapsed_ms = started.elapsed().as_millis() as u64,
            "Requesting owner session"
        );
        let grant_sent = Sent::now();
        let (grant, grant_clock) = proof_response(
            grant_sent,
            client
                .post(server.join("/hagency/api/v1/sessions/pasion").unwrap())
                .json(&json!({"accessToken":snapshot.access_token}))
                .send()
                .await
                .map_err(|error| {
                    tracing::warn!(
                        stage = "owner_adoption_grant",
                        elapsed_ms = started.elapsed().as_millis() as u64,
                        timeout = error.is_timeout(),
                        connect = error.is_connect(),
                        body = error.is_body(),
                        "Owner session request transport failed"
                    );
                    "server_unavailable"
                })?,
            true,
        )
        .await?;
        let grant_took = grant_sent.at.elapsed();
        let token = grant["token"]
            .as_str()
            .filter(|s| s.len() == 64)
            .ok_or("invalid_server_response")?
            .to_owned();
        let result = async {
            tracing::debug!(stage="owner_adoption_identity",elapsed_ms=started.elapsed().as_millis() as u64,"Checking owner identity");
            let (identity, identity_clock) = get_identity(&client, &server, &token).await?;
            let subject = identity["subject"].as_str().filter(|s| !s.is_empty() && s.len() <= 255).ok_or("invalid_server_response")?;
            let user = identity["userId"].as_str().filter(|s| !s.is_empty() && s.len() <= 128).ok_or("invalid_server_response")?;
            if identity["mxid"] != expected_owner || identity["issuer"] != server.join("/auth/").unwrap().as_str() || identity["clientId"] != snapshot.client_id || grant["mxid"] != identity["mxid"] || grant["userId"] != identity["userId"] { return Err("matrix_account_mismatch"); }
            let previous = self.binding.lock().await.clone();
            if let Some(previous) = &previous && previous.origin == expected_origin && previous.owner.as_deref() == Some(expected_owner) && previous.subject.as_deref().is_some_and(|s| s != subject) { return Err("matrix_account_mismatch"); }
            let binding = Binding { origin: expected_origin.into(), client_id: snapshot.client_id.clone(), installation_id: previous.as_ref().filter(|p| p.origin == expected_origin && p.client_id == snapshot.client_id && p.owner.as_deref() == Some(expected_owner) && p.subject.as_deref() == Some(subject)).map(|p| p.installation_id.clone()).unwrap_or(random()?), name: "Hagency Desktop".into(), owner: Some(expected_owner.into()), subject: Some(subject.into()) };
            let until = grant_clock.deadline(&grant)?.min(identity_clock.deadline(&identity)?);
            let lacking = grant_clock.untimed().map(|why| ("grant", why)).or(identity_clock.untimed().map(|why| ("identity", why)));
            tracing::debug!(stage="owner_adoption_device",elapsed_ms=started.elapsed().as_millis() as u64,"Registering execution device");
            if explicit && (!source.permits_explicit_reenrollment() || !source.consume_explicit_reenrollment()) { return Err("matrix_account_changed"); }
            self.sdk_resume.registering(&binding, user, &token, &self.stopped, replaces.as_deref())?;
            let (_, device) = register_device(&client, &server, &token, &binding, user).await
                .map_err(|_| "native_device_registration_unknown")?;
            self.sdk_resume.registered(&token, &device, &self.stopped)?;
            // A fresh owner needs no replacement permission, but any OAuth
            // provenance supplied for this successful registration is spent.
            // It cannot authorize a later replacement in the same Service.
            if !explicit { source.consume_explicit_reenrollment(); }
            let after = source.access_token().await.map_err(super::super::native::sdk_source_failure)?;
            if after.client_id != binding.client_id || self.stopped.load(Ordering::Acquire) { return Err("matrix_account_changed"); }
            self.save_matrix_binding(binding.clone(), &source).await?;
            let cookie = console.0.authority.server_session(Duration::from_secs(900)).map_err(|_| "local_state_unavailable")?;
            let mut sessions = self.sessions.lock().await;
            if self.stopped.load(Ordering::Acquire) { return Err("matrix_account_changed"); }
            for previous in sessions.values_mut() { self.queue_revocation(previous).await; }
            sessions.clear();
            sessions.insert(session_key(&cookie), RemoteSession { matrix_source: Some(source), token: token.clone(), oauth_token: String::new(), user_id: user.into(), device: Some(device), refresh_token: None, oauth_expires: until, authorized_until: until, authorized_until_ms: wall_end(stated_end(&[&grant, &identity]), grant_sent, until), last_read: Some(ProofRead { end: until, stated: stated_end(&[&grant]), sent: grant_sent, slack: grant_took }), clock_allowance: Duration::ZERO, full_window: Duration::ZERO, sdk_refreshed: None, server_clock: ServerClock::of(lacking.is_none()), time_read: server_time_read(None, lacking), invalidated: false, binding, checked: Instant::now(), expires: Instant::now() + Duration::from_secs(900) });
            *self.status.lock().await = json!({"state":"device_authorized","deviceAuthorized":true,"transportOnline":false});
            Self::start_worker(console);
            tracing::info!(stage="owner_adoption",elapsed_ms=started.elapsed().as_millis() as u64,"SDK owner authorization ready");
            Ok(cookie)
        }.await;
        if result
            .as_ref()
            .is_err_and(|code| !Self::preserves_sdk_resume(code) || !self.sdk_resume.owns(&token))
        {
            let _ = self.sdk_resume.revoke(Some(&token), revocation_log::Reason::AdoptionFailed);
            // The SDK owns OAuth even when adoption fails. Only our issued grant
            // is revoked; neither the snapshot nor an SDK refresh token persists.
            let mut pending = self.revocations.lock().await;
            pending.push(Revocation {
                origin: expected_origin.into(),
                client_id: snapshot.client_id,
                session_token: token,
                oauth_token: String::new(),
                hint: "access_token".into(),
                session_done: false,
                oauth_done: true,
            });
            let _ = self.save_revocations(&pending);
            drop(pending);
            self.flush_revocations().await;
        }
        result
    }
    pub(in crate::console) async fn check_matrix_source(
        &self,
        cookie: &str,
    ) -> Result<(), &'static str> {
        if self.stopped.load(Ordering::Acquire) {
            return Err("matrix_account_changed");
        }
        let session = self
            .sessions
            .lock()
            .await
            .get(&session_key(cookie))
            .cloned()
            .filter(|s| !s.invalidated)
            .ok_or("matrix_account_changed")?;
        let source = session
            .matrix_source
            .as_ref()
            .ok_or("matrix_account_changed")?;
        let snapshot = source
            .access_token()
            .await
            .map_err(super::super::native::sdk_source_failure)?;
        let sessions = self.sessions.lock().await;
        if sessions
            .values()
            .find(|s| s.token == session.token)
            .is_none_or(|s| s.invalidated)
            || snapshot.client_id != session.binding.client_id
            || self.stopped.load(Ordering::Acquire)
        {
            return Err("matrix_account_changed");
        }
        Ok(())
    }
    pub(in crate::console) async fn renew_matrix(
        &self,
        console: &super::super::Console,
        cookie: &str,
    ) -> Result<Option<String>, Error> {
        if self.stopped.load(Ordering::Acquire) {
            return Err(Error::Unauthorized);
        }
        let _renewal = self.renewal.lock().await;
        let key = session_key(cookie);
        // The proof in hand serves a management call as it serves a run: a
        // renewal without an answer does not end it before its own window.
        self.renew_or_keep(&key).await?;
        let mut sessions = self.sessions.lock().await;
        let session = sessions.get_mut(&key).ok_or(Error::Unauthorized)?;
        if session.invalidated
            || session.matrix_source.is_none()
            || self.stopped.load(Ordering::Acquire)
        {
            return Err(Error::Unauthorized);
        }
        if session.expires <= Instant::now() + Duration::from_secs(60) {
            let next = console
                .0
                .authority
                .server_session(Duration::from_secs(900))?;
            let mut session = sessions.remove(&key).ok_or(Error::Unauthorized)?;
            session.expires = Instant::now() + Duration::from_secs(900);
            sessions.insert(session_key(&next), session);
            Ok(Some(next))
        } else {
            Ok(None)
        }
    }
    /// Test hook: the next renewal asks the server again instead of reusing a
    /// proof it checked within the last five seconds.
    #[cfg(test)]
    pub(in crate::console) async fn forget_recent_check(&self) {
        for session in self.sessions.lock().await.values_mut() {
            session.checked = Instant::now()
                .checked_sub(Duration::from_secs(6))
                .expect("monotonic clock older than six seconds");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::native::{Command, MatrixAccessToken, NativeError, NativeOwner};
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    include!("sdk_resume_tests.rs");
    const SERVER_CLOCK_32_SECONDS_AHEAD: u16 = 13;
    /// The server grants the two-minute window this host asks for, and dates
    /// its proofs, as a server has to for a window longer than the default.
    const TWO_MINUTE_WINDOW: u16 = 14;
    /// The server grants a renewal the window it asks for, up to two minutes,
    /// and a sign-in the default one, as a server configured for two minutes
    /// does. It keeps a session's end when a renewal would give an earlier
    /// one, and every proof states the session's end. Its answers come
    /// without the date, as behind a proxy that drops it.
    const GRANTED_AS_ASKED_UNDATED: u16 = 15;
    /// The server's clock is forty seconds behind this computer's: its
    /// thirty-second proofs read here as over by ten seconds. Dated.
    const SERVER_CLOCK_40_SECONDS_BEHIND: u16 = 16;
    /// As `GRANTED_AS_ASKED_UNDATED`, and the server's answers to a sign-in,
    /// a renewal and an identity check carry its time in their body
    /// (`observedAtMs`), which a proxy that drops the date leaves.
    const GRANTED_AS_ASKED_TIMED: u16 = 17;
    /// As `SERVER_CLOCK_32_SECONDS_AHEAD`, but the server grants a sign-in, a
    /// renewal and an identity check the two-minute window, while a device's
    /// proof keeps the default thirty seconds: the proof a restore holds ends
    /// with the device's.
    const SERVER_CLOCK_32_SECONDS_AHEAD_DEVICE_ENDS_FIRST: u16 = 18;
    struct Source {
        token: std::sync::Mutex<String>,
        current: Arc<AtomicBool>,
        error_code: &'static str,
        calls: std::sync::atomic::AtomicUsize,
        refreshes: std::sync::atomic::AtomicUsize,
    }
    impl MatrixTokenSource for Source {
        fn access_token(
            &self,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<MatrixAccessToken, NativeError>>
                    + Send
                    + '_,
            >,
        > {
            Box::pin(async move {
                self.calls.fetch_add(1, Ordering::Relaxed);
                if !self.current.load(Ordering::Acquire) {
                    return Err(NativeError {
                        status: 401,
                        code: self.error_code.into(),
                    });
                }
                Ok(MatrixAccessToken {
                    access_token: self.token.lock().unwrap().clone(),
                    client_id: "sdk-client".into(),
                })
            })
        }
        fn refresh_access_token(
            &self,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<MatrixAccessToken, NativeError>>
                    + Send
                    + '_,
            >,
        > {
            self.refreshes.fetch_add(1, Ordering::Relaxed);
            {
                let mut token = self.token.lock().unwrap();
                // The identity service gives no answer for these tokens.
                if token.ends_with("-offline") {
                    return Box::pin(async {
                        Err(NativeError {
                            status: 503,
                            code: "matrix_authorization_unavailable".into(),
                        })
                    });
                }
                if matches!(token.as_str(), "sdk-short" | "sdk-aging") {
                    *token = "sdk-refreshed".into();
                }
            }
            self.access_token()
        }
    }
    async fn fixture(
        mxid: &str,
        late_epoch: Option<Arc<AtomicBool>>,
    ) -> (
        String,
        Arc<std::sync::Mutex<Vec<(String, Value)>>>,
        tokio::task::JoinHandle<()>,
    ) {
        fixture_controlled(
            mxid,
            late_epoch,
            Arc::new(std::sync::atomic::AtomicU16::new(0)),
        )
        .await
    }
    #[derive(Default)]
    struct ProjectResponseGate {
        entered: tokio::sync::Notify,
        release: tokio::sync::Notify,
    }

    // 1 = slow response, 2 = renewal 503, 3 = renewal 401, 4 = lost central visibility.
    async fn fixture_controlled(
        mxid: &str,
        late_epoch: Option<Arc<AtomicBool>>,
        behavior: Arc<std::sync::atomic::AtomicU16>,
    ) -> (
        String,
        Arc<std::sync::Mutex<Vec<(String, Value)>>>,
        tokio::task::JoinHandle<()>,
    ) {
        fixture_with_project_gate(mxid, late_epoch, behavior, None).await
    }

    /// How far a proof held to 30 s from its request can end before that.
    /// The server states the session's end in whole milliseconds, its clock
    /// cut down as the server's is: when it handles the request within the
    /// millisecond the request went out, the end it states lies up to a
    /// millisecond before 30 s from the request, and the proof here is held
    /// to that end.
    const STATED_IN_WHOLE_MILLISECONDS: Duration = Duration::from_millis(1);
    /// How late a sign-in's grant and a renewal reach the fixture server: it
    /// waits that long before it reads its clock, or, for late answers, after.
    #[derive(Default)]
    struct FixtureDelays {
        grant_ms: std::sync::atomic::AtomicU64,
        renewal_ms: std::sync::atomic::AtomicU64,
        late_answers: AtomicBool,
    }

    async fn fixture_delayed(
        mxid: &str,
        behavior: Arc<std::sync::atomic::AtomicU16>,
        delays: Arc<FixtureDelays>,
    ) -> (
        String,
        Arc<std::sync::Mutex<Vec<(String, Value)>>>,
        tokio::task::JoinHandle<()>,
    ) {
        fixture_server(mxid, None, behavior, None, Some(delays)).await
    }

    async fn fixture_with_project_gate(
        mxid: &str,
        late_epoch: Option<Arc<AtomicBool>>,
        behavior: Arc<std::sync::atomic::AtomicU16>,
        project_gate: Option<Arc<ProjectResponseGate>>,
    ) -> (
        String,
        Arc<std::sync::Mutex<Vec<(String, Value)>>>,
        tokio::task::JoinHandle<()>,
    ) {
        fixture_server(mxid, late_epoch, behavior, project_gate, None).await
    }

    async fn fixture_server(
        mxid: &str,
        late_epoch: Option<Arc<AtomicBool>>,
        behavior: Arc<std::sync::atomic::AtomicU16>,
        project_gate: Option<Arc<ProjectResponseGate>>,
        delays: Option<Arc<FixtureDelays>>,
    ) -> (
        String,
        Arc<std::sync::Mutex<Vec<(String, Value)>>>,
        tokio::task::JoinHandle<()>,
    ) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}/", listener.local_addr().unwrap());
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
        let records = requests.clone();
        let issuer = format!("{origin}auth/");
        let mxid = mxid.to_owned();
        // The end of the window the last renewal was given: a lease is cut to it.
        let session_until = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let records = records.clone();
                let session_until = session_until.clone();
                let issuer = issuer.clone();
                let mxid = mxid.clone();
                let late_epoch = late_epoch.clone();
                let behavior = behavior.clone();
                let project_gate = project_gate.clone();
                let delays = delays.clone();
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut chunk = [0; 4096];
                    let split = loop {
                        let n = stream.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        raw.extend_from_slice(&chunk[..n]);
                        if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            break i + 4;
                        }
                    };
                    let headers = String::from_utf8_lossy(&raw[..split]).to_string();
                    let length = headers
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length: ")
                                .and_then(|n| n.parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    while raw.len() < split + length {
                        let n = stream.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        raw.extend_from_slice(&chunk[..n]);
                    }
                    let path = headers
                        .lines()
                        .next()
                        .unwrap()
                        .split_whitespace()
                        .nth(1)
                        .unwrap()
                        .to_owned();
                    let mut body: Value =
                        serde_json::from_slice(&raw[split..split + length]).unwrap_or(Value::Null);
                    if path.starts_with("/_matrix/") {
                        let bearer = headers
                            .lines()
                            .find_map(|line| {
                                line.split_once(':')
                                    .filter(|(key, _)| key.eq_ignore_ascii_case("authorization"))
                                    .map(|(_, value)| value.trim().to_owned())
                            })
                            .unwrap_or_default();
                        body = json!({"testBearer":bearer});
                    }
                    if path.starts_with("/hagency/api/v1/management/") {
                        let device_grant = headers.lines().any(|line| {
                            line.split_once(':').is_some_and(|(key, value)| {
                                key.eq_ignore_ascii_case("authorization")
                                    && value.trim() == format!("Bearer {}", "b".repeat(64))
                            })
                        });
                        body["fixtureDeviceGrant"] = json!(device_grant);
                    }
                    if path == "/hagency/api/v1/sessions/current/renew" {
                        // What the renewal asked for in its headers.
                        let asked = |name: &str| {
                            headers.lines().find_map(|line| {
                                line.split_once(':')
                                    .filter(|(key, _)| key.eq_ignore_ascii_case(name))
                                    .map(|(_, value)| value.trim().to_owned())
                            })
                        };
                        body["fixtureAuthorizationWindow"] =
                            json!(asked("x-hagency-authorization-window-ms"));
                        body["fixtureActivityWindow"] = json!(asked("x-hagency-activity-window"));
                    }
                    // A token five seconds from its expiry, and one eighty
                    // seconds from it: the server never trusts a proof longer.
                    let token = body["accessToken"].as_str().unwrap_or_default().to_owned();
                    let short_proof = token.starts_with("sdk-short");
                    let aging_proof = token.starts_with("sdk-aging");
                    records.lock().unwrap().push((path.clone(), body));
                    let (delay, late_answer) = delays.as_ref().map_or((Duration::ZERO, false), |delays| {
                        let ms = match path.as_str() {
                            "/hagency/api/v1/sessions/pasion" => delays.grant_ms.load(Ordering::Acquire),
                            "/hagency/api/v1/sessions/current/renew" => {
                                delays.renewal_ms.load(Ordering::Acquire)
                            }
                            _ => 0,
                        };
                        (Duration::from_millis(ms), delays.late_answers.load(Ordering::Acquire))
                    });
                    if !late_answer && !delay.is_zero() {
                        tokio::time::sleep(delay).await;
                    }
                    if path == "/hagency/api/v1/devices" && behavior.load(Ordering::Acquire) == 8 {
                        return; // The device registration committed, but its reply was lost.
                    }
                    if path == "/hagency/api/v1/identity"
                        && let Some(flag) = &late_epoch
                    {
                        flag.store(false, Ordering::Release);
                    }
                    let device_ends_first =
                        behavior.load(Ordering::Acquire) == SERVER_CLOCK_32_SECONDS_AHEAD_DEVICE_ENDS_FIRST;
                    let server_now = if behavior.load(Ordering::Acquire) == SERVER_CLOCK_32_SECONDS_AHEAD
                        || device_ends_first
                    {
                        SystemTime::now() + Duration::from_secs(32)
                    } else if behavior.load(Ordering::Acquire) == SERVER_CLOCK_40_SECONDS_BEHIND {
                        SystemTime::now() - Duration::from_secs(40)
                    } else {
                        SystemTime::now()
                    };
                    let timed = behavior.load(Ordering::Acquire) == GRANTED_AS_ASKED_TIMED;
                    let as_asked = timed || behavior.load(Ordering::Acquire) == GRANTED_AS_ASKED_UNDATED;
                    let window_ms: u64 = if device_ends_first && path.starts_with("/hagency/api/v1/devices") {
                        30_000
                    } else if behavior.load(Ordering::Acquire) == TWO_MINUTE_WINDOW || device_ends_first {
                        120_000
                    } else if as_asked && path == "/hagency/api/v1/sessions/current/renew" {
                        headers
                            .lines()
                            .find_map(|line| {
                                line.split_once(':')
                                    .filter(|(key, _)| {
                                        key.eq_ignore_ascii_case("x-hagency-authorization-window-v2-ms")
                                    })
                                    .and_then(|(_, value)| value.trim().parse::<u64>().ok())
                            })
                            .unwrap_or(30_000)
                            .clamp(30_000, 120_000)
                    } else {
                        30_000
                    };
                    let until = server_now
                        .duration_since(UNIX_EPOCH)
                        .unwrap()
                        .as_millis() as u64
                        + window_ms;
                    // The session's end, which a renewal only moves on.
                    let session_end = |end: u64| {
                        if as_asked {
                            session_until.fetch_max(end, Ordering::AcqRel).max(end)
                        } else {
                            end
                        }
                    };
                    let value = match path.as_str() {
                        "/hagency/api/v1/discovery" => {
                            json!({"product":"hagency-server","version":"0.1.0","protocolVersion":3,"capabilities":["pasion-oauth","owner-agent-appservice-v1","global-agent-identity-v2","execution-device-v1","owner-direct-v1"],"homeserver":issuer.strip_suffix("auth/").unwrap(),"issuer":issuer})
                        }
                        // A sign-in through the browser, as the SDK's client.
                        "/auth/oauth2/registration" => json!({"client_id":"sdk-client"}),
                        "/auth/oauth2/token" => {
                            json!({"access_token":"oauth-access","token_type":"Bearer","expires_in":900})
                        }
                        "/hagency/api/v1/sessions/pasion" => {
                            json!({"token":"a".repeat(64),"userId":"uid","mxid":mxid,"validUntilMs":session_end(until)})
                        }
                        "/hagency/api/v1/identity" => {
                            let until = if as_asked { session_end(0) } else { until };
                            json!({"userId":"uid","mxid":mxid,"issuer":issuer,"subject":"sub","clientId":"sdk-client","validUntilMs":until})
                        }
                        "/hagency/api/v1/devices" => {
                            json!({"deviceId":"device","token":"b".repeat(64),"generation":1,"validUntilMs":until})
                        }
                        "/hagency/api/v1/devices/current" => {
                            json!({"userId":"uid","mxid":mxid,"issuer":issuer,"subject":"sub","clientId":"sdk-client","deviceId":"device","generation":if behavior.load(Ordering::Acquire)==5 {2}else{1},"validUntilMs":if behavior.load(Ordering::Acquire)==12 {until+90_000}else{until}})
                        }
                        "/hagency/api/v1/sessions/current/renew" => {
                            let renewed = if short_proof{until-window_ms+5_000}else if aging_proof{until-window_ms+80_000u64.min(window_ms)}else{until};
                            let renewed = if as_asked {
                                session_end(renewed)
                            } else {
                                session_until.store(renewed, Ordering::Release);
                                renewed
                            };
                            json!({"validUntilMs":renewed})
                        }
                        "/hagency/api/v1/sessions/current" => json!({}),
                        "/hagency/api/v1/management/session" => {
                            json!({"protocol":"hagency-management-v1","account":mxid,"device":"device","deviceGeneration":1,"canAdmitResources":false})
                        }
                        "/hagency/api/v1/management/inbox" => {
                            json!({"protocol":"hagency-management-v1","items":[],"nextAfter":null})
                        }
                        "/hagency/api/v1/management/requests/req_1/decide"
                        | "/hagency/api/v1/management/contributions/con_1" => {
                            json!({"admission":{"contribution":{"id":"con_1","state":"admitted"}}})
                        }
                        "/hagency/api/v1/management/projects"
                        | "/hagency/api/v1/management/project-requests/project_req_1/decide" => {
                            json!({"project":{"id":"project_1","state":"approved","allocationStatus":"awaiting_allocation"}})
                        }
                        "/hagency/api/v1/management/projects/project_1" => {
                            json!({"project":{"id":"project_1","state":"revoked","allocationStatus":"none"}})
                        }
                        "/hagency/api/v1/management/project-commands/project-once/recover" => {
                            json!({"recorded":true,"project":{"id":"project_1","state":"revoked","allocationStatus":"none"}})
                        }
                        "/hagency/api/v1/projects" => json!({"projects":[]}),
                        "/hagency/api/v1/projects/adopt" => json!({"id":"project_1"}),
                        "/_matrix/client/v3/joined_rooms" => json!({"joined_rooms":[]}),
                        _ => json!({"code":"unexpected_request"}),
                    };
                    let mode = behavior.load(Ordering::Acquire);
                    if path.ends_with("/projects") && mode == 1
                        || path.ends_with("/devices/current") && mode == 10
                        || path.ends_with("/devices") && mode == 11
                        || path.ends_with("/execution/leases/renew")
                    {
                        if let Some(gate) = project_gate {
                            gate.entered.notify_one();
                            gate.release.notified().await;
                        } else {
                            tokio::time::sleep(Duration::from_secs(1)).await;
                        }
                    }
                    // Read only now: a renewal that landed while this request
                    // waited has moved the window on.
                    let value = if path.ends_with("/execution/leases/renew") {
                        json!({"lease":{"agentId":"agent-a","ownerUserId":"uid","deviceId":"device","deviceGeneration":1,"epoch":3,"expiresAtMs":session_until.load(Ordering::Acquire)}})
                    } else {
                        value
                    };
                    let status = if path.ends_with("/devices/current") && mode == 6 {
                        503
                    } else if path.ends_with("/devices/current") && mode == 7 {
                        404
                    } else if path.ends_with("/devices/current") && mode == 9 {
                        401
                    } else if path.ends_with("/renew") && mode == 2 {
                        503
                    } else if path.ends_with("/renew") && mode == 3 {
                        401
                    } else if (path.ends_with("/contributions/con_1")
                        || path.ends_with("/projects/project_1")
                        || path.ends_with("/project-commands/project-once/recover"))
                        && mode == 4
                    {
                        403
                    } else {
                        200
                    };
                    let value = if status == 200 && timed && matches!(
                        path.as_str(),
                        "/hagency/api/v1/sessions/pasion"
                            | "/hagency/api/v1/sessions/current/renew"
                            | "/hagency/api/v1/identity"
                    ) {
                        let mut value = value;
                        value["observedAtMs"] = json!(server_now
                            .duration_since(UNIX_EPOCH)
                            .unwrap()
                            .as_millis() as u64);
                        value
                    } else if status == 200 {
                        value
                    } else {
                        json!({"code":if status==401 {"sign_in_required"} else {"server_unavailable"}})
                    };
                    let body = value.to_string();
                    let proof_headers = if mode == SERVER_CLOCK_32_SECONDS_AHEAD
                        || mode == TWO_MINUTE_WINDOW
                        || mode == SERVER_CLOCK_40_SECONDS_BEHIND
                        || mode == SERVER_CLOCK_32_SECONDS_AHEAD_DEVICE_ENDS_FIRST
                    {
                        format!("Date: {}\r\nCache-Control: no-store\r\n", httpdate::fmt_http_date(server_now))
                    } else if mode == GRANTED_AS_ASKED_UNDATED || mode == GRANTED_AS_ASKED_TIMED {
                        "Cache-Control: no-store\r\n".to_owned()
                    } else {
                        String::new()
                    };
                    let response = format!(
                        "HTTP/1.1 {status} Fixture\r\n{proof_headers}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    if late_answer && !delay.is_zero() {
                        tokio::time::sleep(delay).await;
                    }
                    let _ = stream.write_all(response.as_bytes()).await;
                });
            }
        });
        (origin, requests, task)
    }
    #[tokio::test]
    async fn shared_runtime_proof_is_bounded_and_expiry_always_forces_fresh_authorization() {
        let (origin, requests, task) = fixture("@owner:test", None).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let source = Arc::new(Source {
            token: std::sync::Mutex::new("sdk-first".into()),
            current: Arc::new(AtomicBool::new(true)),
            error_code: "matrix_account_changed",
            calls: std::sync::atomic::AtomicUsize::new(0),
            refreshes: std::sync::atomic::AtomicUsize::new(0),
        });
        let native = NativeOwner::open_with_matrix(
            &root.path().join("state"),
            &origin,
            "@owner:test",
            source.clone(),
        )
        .await
        .unwrap();
        let login = &native.test_console().0.server_login;
        source.calls.store(0, Ordering::Relaxed);
        for _ in 0..25 {
            login.authorized_device().await.unwrap();
        }
        assert_eq!(
            source.calls.load(Ordering::Relaxed),
            0,
            "finite fresh proof prevents poll amplification"
        );
        for session in login.sessions.lock().await.values_mut() {
            session.checked = Instant::now() - Duration::from_secs(6);
        }
        login.authorized_device().await.unwrap();
        assert_eq!(source.calls.load(Ordering::Relaxed), 2);
        for session in login.sessions.lock().await.values_mut() {
            session.checked = Instant::now();
            session.authorized_until = Instant::now() + Duration::from_secs(1);
            session.oauth_expires = session.authorized_until;
        }
        login.authorized_device().await.unwrap();
        assert_eq!(
            source.refreshes.load(Ordering::Relaxed),
            0,
            "fresh thirty-second server proof must not rotate long-lived OAuth grant"
        );
        assert_eq!(
            source.calls.load(Ordering::Relaxed),
            4,
            "near-expiry proof cannot use cache"
        );
        assert_eq!(
            requests
                .lock()
                .unwrap()
                .iter()
                .filter(|(p, _)| p.ends_with("/renew"))
                .count(),
            2
        );
        source.current.store(false, Ordering::Release);
        for session in login.sessions.lock().await.values_mut() {
            session.checked = Instant::now() - Duration::from_secs(6);
        }
        assert!(
            tokio::time::timeout(Duration::from_secs(1), login.authorized_device())
                .await
                .unwrap()
                .is_err()
        );
        assert!(
            tokio::time::timeout(Duration::from_secs(1), login.authorized_device())
                .await
                .unwrap()
                .is_err(),
            "invalidated proof stays closed and lock drains"
        );
        native.shutdown().await;
        task.abort();
    }
    #[tokio::test]
    async fn temporary_renewal_preserves_session_without_extending_expired_proof() {
        let mode = Arc::new(std::sync::atomic::AtomicU16::new(0));
        let (origin, requests, task) = fixture_controlled("@owner:test", None, mode.clone()).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let source = Arc::new(Source {
            token: std::sync::Mutex::new("sdk-first".into()),
            current: Arc::new(AtomicBool::new(true)),
            error_code: "matrix_account_changed",
            calls: std::sync::atomic::AtomicUsize::new(0),
            refreshes: std::sync::atomic::AtomicUsize::new(0),
        });
        let native = NativeOwner::open_with_matrix(
            &root.path().join("state"),
            &origin,
            "@owner:test",
            source,
        )
        .await
        .unwrap();
        let login = &native.test_console().0.server_login;
        let old = login.authorized_device().await.unwrap();
        mode.store(2, Ordering::Release);
        for s in login.sessions.lock().await.values_mut() {
            s.checked = Instant::now() - Duration::from_secs(6);
        }
        // A renewal without an answer is no refusal: the proof in hand serves
        // until its own end, and not a moment longer.
        let renewals = || {
            requests
                .lock()
                .unwrap()
                .iter()
                .filter(|(p, _)| p.ends_with("/renew"))
                .count()
        };
        let asked = renewals();
        let kept = login.authorized_device().await.unwrap();
        assert_eq!(kept.valid_until(), old.valid_until());
        assert_eq!(renewals(), asked + 1);
        // The next caller does not wait out the same unanswered request.
        let again = login.authorized_device().await.unwrap();
        assert_eq!(again.valid_until(), old.valid_until());
        assert_eq!(renewals(), asked + 1);
        assert!(old.bearer().is_ok());
        assert!(login.revocations.lock().await.is_empty());
        for s in login.sessions.lock().await.values_mut() {
            s.authorized_until = Instant::now() - Duration::from_secs(1);
            s.oauth_expires = s.authorized_until;
        }
        assert!(matches!(
            login.authorized_device().await,
            Err(Error::Unavailable)
        ));
        assert!(
            login
                .sessions
                .lock()
                .await
                .values()
                .all(|s| !s.invalidated && s.authorized_until < Instant::now())
        );
        mode.store(0, Ordering::Release);
        assert!(login.authorized_device().await.unwrap().bearer().is_ok());
        assert_eq!(
            requests
                .lock()
                .unwrap()
                .iter()
                .filter(|(p, _)| p.ends_with("/sessions/pasion"))
                .count(),
            1
        );
        mode.store(3, Ordering::Release);
        for s in login.sessions.lock().await.values_mut() {
            s.checked = Instant::now() - Duration::from_secs(6);
        }
        assert!(matches!(
            login.authorized_device().await,
            Err(Error::Unauthorized)
        ));
        assert!(old.bearer().is_err());
        native.shutdown().await;
        task.abort();
    }
    #[tokio::test]
    async fn slow_management_does_not_block_renewal_and_late_logout_discards_reply() {
        let mode = Arc::new(std::sync::atomic::AtomicU16::new(1));
        let gate = Arc::new(ProjectResponseGate::default());
        let (origin, _, task) =
            fixture_with_project_gate("@owner:test", None, mode, Some(gate.clone())).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let source = Arc::new(Source {
            token: std::sync::Mutex::new("sdk-first".into()),
            current: Arc::new(AtomicBool::new(true)),
            error_code: "matrix_account_changed",
            calls: std::sync::atomic::AtomicUsize::new(0),
            refreshes: std::sync::atomic::AtomicUsize::new(0),
        });
        let native = NativeOwner::open_with_matrix(
            &root.path().join("state"),
            &origin,
            "@owner:test",
            source,
        )
        .await
        .unwrap();
        let console = native.test_console().clone();
        let login = &console.0.server_login;
        let device = login.authorized_device().await.unwrap();
        let pin = super::super::super::device_execution::DeviceIdentity::from(&device);
        let query_console = console.clone();
        let read = tokio::spawn(async move {
            query_console
                .owner_api_pinned(&pin, OwnerOperation::Projects)
                .await
        });
        tokio::time::timeout(Duration::from_secs(10), gate.entered.notified())
            .await
            .expect("project request reaches the held HTTP response");
        assert!(!read.is_finished());
        for s in login.sessions.lock().await.values_mut() {
            s.checked = Instant::now() - Duration::from_secs(6);
        }
        tokio::time::timeout(Duration::from_secs(5), login.authorized_device())
            .await
            .expect("a slow management request cannot hold the authorization lock")
            .unwrap();
        assert!(
            !read.is_finished(),
            "renewal completed before the project reply"
        );
        login.revoke_native_all().await;
        gate.release.notify_one();
        assert!(
            read.await.unwrap().is_err(),
            "late reply cannot revive logged-out authority"
        );
        native.shutdown().await;
        task.abort();
    }
    #[tokio::test]
    async fn cookie_rotation_preserves_inflight_management_reply() {
        let mode = Arc::new(std::sync::atomic::AtomicU16::new(1));
        let gate = Arc::new(ProjectResponseGate::default());
        let (origin, _, task) =
            fixture_with_project_gate("@owner:test", None, mode, Some(gate.clone())).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let source = Arc::new(Source {
            token: std::sync::Mutex::new("sdk-first".into()),
            current: Arc::new(AtomicBool::new(true)),
            error_code: "matrix_account_changed",
            calls: std::sync::atomic::AtomicUsize::new(0),
            refreshes: std::sync::atomic::AtomicUsize::new(0),
        });
        let native = NativeOwner::open_with_matrix(
            &root.path().join("state"),
            &origin,
            "@owner:test",
            source,
        )
        .await
        .unwrap();
        let console = native.test_console().clone();
        let login = &console.0.server_login;
        let device = login.authorized_device().await.unwrap();
        let pin = super::super::super::device_execution::DeviceIdentity::from(&device);
        let query_console = console.clone();
        let read = tokio::spawn(async move {
            query_console
                .owner_api_pinned(&pin, OwnerOperation::Projects)
                .await
        });
        tokio::time::timeout(Duration::from_secs(10), gate.entered.notified())
            .await
            .expect("project request reaches the held HTTP response");
        assert!(!read.is_finished());
        for s in login.sessions.lock().await.values_mut() {
            s.checked = Instant::now() - Duration::from_secs(6);
        }
        tokio::time::timeout(Duration::from_secs(5), login.authorized_device())
            .await
            .expect("a slow management request cannot hold the authorization lock")
            .unwrap();
        assert!(
            !read.is_finished(),
            "renewal completed before the project reply"
        );
        let old_key = {
            let mut sessions = login.sessions.lock().await;
            let (key, session) = sessions.iter_mut().next().unwrap();
            session.expires = Instant::now() + Duration::from_secs(30);
            key.clone()
        };
        native.execute(Command::LoginStatus).await.unwrap();
        assert!(!login.sessions.lock().await.contains_key(&old_key));
        assert!(
            !read.is_finished(),
            "cookie rotation completed before the project reply"
        );
        gate.release.notify_one();
        read.await
            .unwrap()
            .expect("same grant survives cookie rotation while HTTP is in flight");
        native.shutdown().await;
        task.abort();
    }
    #[tokio::test]
    async fn cookie_rotation_cannot_make_concurrent_runtime_authorization_stale() {
        let (origin, _, task) = fixture("@owner:test", None).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let source = Arc::new(Source {
            token: std::sync::Mutex::new("sdk-first".into()),
            current: Arc::new(AtomicBool::new(true)),
            error_code: "matrix_account_changed",
            calls: std::sync::atomic::AtomicUsize::new(0),
            refreshes: std::sync::atomic::AtomicUsize::new(0),
        });
        let native = NativeOwner::open_with_matrix(
            &root.path().join("state"),
            &origin,
            "@owner:test",
            source,
        )
        .await
        .unwrap();
        let console = native.test_console().clone();
        let login = &console.0.server_login;
        let old_key = {
            let mut sessions = login.sessions.lock().await;
            let (key, s) = sessions.iter_mut().next().unwrap();
            s.expires = Instant::now() + Duration::from_secs(30);
            key.clone()
        };
        let gate = login.renewal.lock().await;
        let rotating = native.clone();
        let (started, ready) = tokio::sync::oneshot::channel();
        let rotation = tokio::spawn(async move {
            started.send(()).unwrap();
            rotating.execute(Command::LoginStatus).await
        });
        ready.await.unwrap();
        let runtime_console = console.clone();
        let (started, ready) = tokio::sync::oneshot::channel();
        let runtime = tokio::spawn(async move {
            started.send(()).unwrap();
            runtime_console.authorized_device().await
        });
        ready.await.unwrap();
        drop(gate);
        rotation.await.unwrap().unwrap();
        assert!(runtime.await.unwrap().unwrap().bearer().is_ok());
        assert!(
            !login.sessions.lock().await.contains_key(&old_key),
            "test must exercise a real cookie rotation"
        );
        native.shutdown().await;
        task.abort();
    }
    #[tokio::test]
    async fn actual_short_server_proof_refreshes_sdk_once_before_returning_a_live_device() {
        let (origin, requests, task) = fixture("@owner:test", None).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let source = Arc::new(Source {
            token: std::sync::Mutex::new("sdk-first".into()),
            current: Arc::new(AtomicBool::new(true)),
            error_code: "matrix_account_changed",
            calls: std::sync::atomic::AtomicUsize::new(0),
            refreshes: std::sync::atomic::AtomicUsize::new(0),
        });
        let native = NativeOwner::open_with_matrix(
            &root.path().join("state"),
            &origin,
            "@owner:test",
            source.clone(),
        )
        .await
        .unwrap();
        *source.token.lock().unwrap() = "sdk-short".into();
        for session in native
            .test_console()
            .0
            .server_login
            .sessions
            .lock()
            .await
            .values_mut()
        {
            session.checked = Instant::now() - Duration::from_secs(6);
        }
        let device = native.test_console().authorized_device().await.unwrap();
        assert!(device.bearer().is_ok());
        assert_eq!(source.refreshes.load(Ordering::Relaxed), 1);
        assert!(
            requests
                .lock()
                .unwrap()
                .iter()
                .any(|(p, b)| p.ends_with("/renew") && b["accessToken"] == "sdk-refreshed")
        );
        assert!(device.valid_until > Instant::now() + Duration::from_secs(20));
        native.shutdown().await;
        task.abort();
    }
    /// An owner on a server that grants the two-minute window, its first proof
    /// renewed: the session knows what a fresh token gets.
    async fn two_minute_owner(
        token: &str,
    ) -> (
        NativeOwner,
        Arc<Source>,
        Arc<std::sync::Mutex<Vec<(String, Value)>>>,
        tokio::task::JoinHandle<()>,
        tempfile::TempDir,
    ) {
        let mode = Arc::new(std::sync::atomic::AtomicU16::new(TWO_MINUTE_WINDOW));
        let (origin, requests, task) = fixture_controlled("@owner:test", None, mode).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let source = Arc::new(Source {
            token: std::sync::Mutex::new(token.into()),
            current: Arc::new(AtomicBool::new(true)),
            error_code: "matrix_account_changed",
            calls: std::sync::atomic::AtomicUsize::new(0),
            refreshes: std::sync::atomic::AtomicUsize::new(0),
        });
        let native = NativeOwner::open_with_matrix(
            &root.path().join("state"),
            &origin,
            "@owner:test",
            source.clone(),
        )
        .await
        .unwrap();
        let login = &native.test_console().0.server_login;
        login.forget_recent_check().await;
        let device = login.authorized_device().await.unwrap();
        assert!(device.valid_until > Instant::now() + Duration::from_secs(100));
        assert_eq!(source.refreshes.load(Ordering::Relaxed), 0);
        (native, source, requests, task, root)
    }
    #[tokio::test]
    async fn a_lease_cut_to_a_window_renewed_while_it_was_asked_for_is_accepted() {
        use super::super::super::device_execution::{DeviceOperation, DeviceResponse, LeaseRef};
        let mode = Arc::new(std::sync::atomic::AtomicU16::new(TWO_MINUTE_WINDOW));
        let gate = Arc::new(ProjectResponseGate::default());
        let (origin, _requests, task) =
            fixture_with_project_gate("@owner:test", None, mode, Some(gate.clone())).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let source = Arc::new(Source {
            token: std::sync::Mutex::new("sdk-first".into()),
            current: Arc::new(AtomicBool::new(true)),
            error_code: "matrix_account_changed",
            calls: std::sync::atomic::AtomicUsize::new(0),
            refreshes: std::sync::atomic::AtomicUsize::new(0),
        });
        let native = NativeOwner::open_with_matrix(
            &root.path().join("state"),
            &origin,
            "@owner:test",
            source.clone(),
        )
        .await
        .unwrap();
        let console = native.test_console();
        let login = &console.0.server_login;
        login.forget_recent_check().await;
        login.authorized_device().await.unwrap();
        // The proof the lease request is sent with is five seconds old.
        for session in login.sessions.lock().await.values_mut() {
            session.authorized_until -= Duration::from_secs(5);
        }
        let asked = console.execution_api(DeviceOperation::Renew {
            lease: LeaseRef { agent_id: "agent-a".into(), epoch: 3 },
            ttl_ms: 120_000,
        });
        // While the request is on its way, another caller renews the proof,
        // and the server cuts the lease to that newer window.
        let renewed_meanwhile = async {
            gate.entered.notified().await;
            login.forget_recent_check().await;
            login.authorized_device().await.unwrap();
            gate.release.notify_one();
        };
        let (answer, ()) = tokio::join!(asked, renewed_meanwhile);
        match answer {
            Ok(DeviceResponse::Lease(_)) => {}
            Ok(_) => panic!("not a lease"),
            Err(error) => panic!("refused: {} {}", error.status, error.code),
        }
        native.shutdown().await;
        task.abort();
    }
    #[tokio::test]
    async fn a_proof_an_ageing_token_shortens_refreshes_the_sdk_ahead_of_its_expiry() {
        let (native, source, requests, task, _root) = two_minute_owner("sdk-first").await;
        let login = &native.test_console().0.server_login;
        // Eighty seconds before the token ends, the proof is shorter than the
        // window and still far from expiring.
        *source.token.lock().unwrap() = "sdk-aging".into();
        login.forget_recent_check().await;
        let device = login.authorized_device().await.unwrap();
        assert_eq!(source.refreshes.load(Ordering::Relaxed), 1);
        assert!(
            device.valid_until > Instant::now() + Duration::from_secs(100),
            "the refreshed token holds the whole window again"
        );
        assert!(
            requests
                .lock()
                .unwrap()
                .iter()
                .any(|(p, b)| p.ends_with("/renew") && b["accessToken"] == "sdk-refreshed")
        );
        // The full proof of the new token asks for nothing more.
        login.forget_recent_check().await;
        login.authorized_device().await.unwrap();
        assert_eq!(source.refreshes.load(Ordering::Relaxed), 1);
        native.shutdown().await;
        task.abort();
    }
    #[tokio::test]
    async fn refreshes_for_a_shortened_proof_keep_a_minute_apart() {
        let (native, source, _requests, task, _root) = two_minute_owner("sdk-first").await;
        let login = &native.test_console().0.server_login;
        *source.token.lock().unwrap() = "sdk-aging".into();
        login.forget_recent_check().await;
        login.authorized_device().await.unwrap();
        assert_eq!(source.refreshes.load(Ordering::Relaxed), 1);
        // A token that is short again at once is used as it is.
        *source.token.lock().unwrap() = "sdk-aging".into();
        login.forget_recent_check().await;
        let device = login.authorized_device().await.unwrap();
        assert_eq!(source.refreshes.load(Ordering::Relaxed), 1);
        assert!(device.valid_until > Instant::now() + Duration::from_secs(60));
        assert!(device.valid_until < Instant::now() + Duration::from_secs(100));
        for session in login.sessions.lock().await.values_mut() {
            session.sdk_refreshed = Some(
                Instant::now()
                    .checked_sub(Duration::from_secs(61))
                    .expect("monotonic clock older than a minute"),
            );
        }
        login.forget_recent_check().await;
        let device = login.authorized_device().await.unwrap();
        assert_eq!(source.refreshes.load(Ordering::Relaxed), 2);
        assert!(device.valid_until > Instant::now() + Duration::from_secs(100));
        native.shutdown().await;
        task.abort();
    }
    /// The window each session renewal so far asked for.
    fn renewal_windows(requests: &Arc<std::sync::Mutex<Vec<(String, Value)>>>) -> Vec<Value> {
        requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(path, _)| path == "/hagency/api/v1/sessions/current/renew")
            .map(|(_, body)| body["fixtureAuthorizationWindow"].clone())
            .collect()
    }
    /// Signs in behind a proxy that drops the date, on a server that grants
    /// two minutes when asked, renews twice, and checks that each renewal
    /// asked for the longer window and that the proof is held to 30 s from
    /// the later request. The grant and each renewal reach the server
    /// `grant_ms` and `renewal_ms` late, or their answers come back that late.
    async fn undated_sign_in_keeps_a_proof(grant_ms: u64, renewal_ms: u64, late_answers: bool) {
        let mode = Arc::new(std::sync::atomic::AtomicU16::new(GRANTED_AS_ASKED_UNDATED));
        let delays = Arc::new(FixtureDelays::default());
        delays.grant_ms.store(grant_ms, Ordering::Release);
        delays.renewal_ms.store(renewal_ms, Ordering::Release);
        delays.late_answers.store(late_answers, Ordering::Release);
        let (origin, requests, task) = fixture_delayed("@owner:test", mode, delays).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let source = Arc::new(Source {
            token: std::sync::Mutex::new("sdk-first".into()),
            current: Arc::new(AtomicBool::new(true)),
            error_code: "matrix_account_changed",
            calls: std::sync::atomic::AtomicUsize::new(0),
            refreshes: std::sync::atomic::AtomicUsize::new(0),
        });
        let native = NativeOwner::open_with_matrix(
            &root.path().join("state"),
            &origin,
            "@owner:test",
            source.clone(),
        )
        .await
        .unwrap();
        let login = &native.test_console().0.server_login;
        login.forget_recent_check().await;
        login.authorized_device().await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        let sent = Instant::now();
        login.forget_recent_check().await;
        let device = login.authorized_device().await.unwrap();
        // Held to 30 s from the later request, not to the earlier one's end.
        assert!(
            device.valid_until + STATED_IN_WHOLE_MILLISECONDS >= sent + Duration::from_secs(30),
            "grant {grant_ms} ms, renewals {renewal_ms} ms, late answers {late_answers}"
        );
        let windows = renewal_windows(&requests);
        assert!(windows.len() >= 2, "{windows:?}");
        assert!(windows.iter().all(|window| window == "120000"), "{windows:?}");
        native.shutdown().await;
        task.abort();
    }
    #[tokio::test]
    async fn a_sign_in_without_the_servers_date_asks_for_the_longer_window_and_keeps_a_proof() {
        // Behind a proxy that drops the date, on a server that grants two
        // minutes when asked. A renewal asked for 120 s and was granted it,
        // which this host could not read, and held its proof to 30 s from
        // that request. Renewals that asked for less after it were held to
        // its end while the server kept the end it had given.
        // A grant that reached the server late placed the session's end that
        // much later than its proof here, and each renewal after it read as
        // one whose end moved on by less than the time that passed: its proof
        // was held short by as much, beyond two seconds.
        for grant_ms in [0, 500, 2_000, 5_000] {
            undated_sign_in_keeps_a_proof(grant_ms, 0, false).await;
        }
        undated_sign_in_keeps_a_proof(5_000, 0, true).await;
    }
    #[tokio::test]
    async fn a_sign_in_without_the_servers_date_keeps_a_proof_through_slow_renewals() {
        // A renewal that the caller waits for gets no answer after 8 s: the
        // longest delay leaves that room for a loaded machine.
        for renewal_ms in [500, 2_000, 4_000] {
            undated_sign_in_keeps_a_proof(0, renewal_ms, false).await;
        }
        undated_sign_in_keeps_a_proof(0, 2_000, true).await;
    }
    #[tokio::test]
    async fn a_sign_in_whose_answers_carry_the_servers_time_in_their_body_holds_the_longer_window() {
        // Behind a proxy that drops the date, the server's time in the body
        // of its answers shows the two minutes it grants: the session starts
        // dated, and its proof is held to the window, not to 30 s.
        let mode = Arc::new(std::sync::atomic::AtomicU16::new(GRANTED_AS_ASKED_TIMED));
        let (origin, requests, task) = fixture_controlled("@owner:test", None, mode).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let source = Arc::new(Source {
            token: std::sync::Mutex::new("sdk-first".into()),
            current: Arc::new(AtomicBool::new(true)),
            error_code: "matrix_account_changed",
            calls: std::sync::atomic::AtomicUsize::new(0),
            refreshes: std::sync::atomic::AtomicUsize::new(0),
        });
        let native = NativeOwner::open_with_matrix(
            &root.path().join("state"),
            &origin,
            "@owner:test",
            source,
        )
        .await
        .unwrap();
        let login = &native.test_console().0.server_login;
        let sent = Instant::now();
        login.forget_recent_check().await;
        let device = login.authorized_device().await.unwrap();
        // Two minutes from the request, less the second a date rounds away
        // and the identity check's round trip.
        assert!(device.valid_until >= sent + Duration::from_secs(118), "{:?}", device.valid_until - sent);
        let windows = renewal_windows(&requests);
        assert!(!windows.is_empty() && windows.iter().all(|window| window == "120000"), "{windows:?}");
        native.shutdown().await;
        task.abort();
    }
    #[tokio::test]
    async fn a_sign_in_on_a_clock_ahead_by_the_whole_window_names_it() {
        // By the server's date this computer's clock is forty seconds ahead,
        // and the server gives its default window of thirty seconds. The
        // sign-in read the grant as over and said only that the time window
        // was unavailable, while a renewal says to set the clock.
        let mode = Arc::new(std::sync::atomic::AtomicU16::new(SERVER_CLOCK_40_SECONDS_BEHIND));
        let (origin, _requests, task) = fixture_controlled("@owner:test", None, mode).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let source = Arc::new(Source {
            token: std::sync::Mutex::new("sdk-first".into()),
            current: Arc::new(AtomicBool::new(true)),
            error_code: "matrix_account_changed",
            calls: std::sync::atomic::AtomicUsize::new(0),
            refreshes: std::sync::atomic::AtomicUsize::new(0),
        });
        let error = NativeOwner::open_with_matrix(
            &root.path().join("state"),
            &origin,
            "@owner:test",
            source,
        )
        .await
        .err()
        .expect("a grant read as over cannot sign in");
        assert_eq!((error.status, error.code.as_str()), super::super::CLOCK_AHEAD_FAILURE);
        task.abort();
    }
    /// The end on the wall clock that the owner's one session holds its proof
    /// to, as it stands now.
    async fn held_end_ms(native: &NativeOwner) -> u64 {
        let sessions = native.test_console().0.server_login.sessions.lock().await;
        assert_eq!(sessions.len(), 1);
        sessions.values().next().unwrap().authorized_until_ms
    }
    /// Checks that the end a session was just given on the wall clock is where
    /// the count of its proof ends, at most `window` from its request, and
    /// not the end the server stated, which reads 32 s late here.
    fn held_to_its_count(held_ms: u64, window: Duration, what: &str) {
        let now = wall_now_ms();
        let window = window.as_millis() as u64;
        assert!(
            held_ms <= now + window,
            "{what}: held {} ms from now, past where its count ends",
            held_ms.saturating_sub(now)
        );
        assert!(held_ms >= now + window - 5_000, "{what}: held {} ms from now", held_ms.saturating_sub(now));
    }
    #[tokio::test]
    async fn a_browser_sign_in_on_a_clock_behind_the_servers_holds_its_proof_to_where_its_count_ends() {
        // This computer's clock is 32 s behind the server's, which dates its
        // answers: the end its grant states reads 32 s late here. A proof
        // held to that end, which a sleep soon after the sign-in ran past,
        // would be kept up to 32 s past the server's end.
        let mode = Arc::new(std::sync::atomic::AtomicU16::new(SERVER_CLOCK_32_SECONDS_AHEAD));
        let (origin, requests, task) = fixture_controlled("@owner:test", None, mode).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let native = NativeOwner::open(&root.path().join("state"), &origin, "@owner:test")
            .await
            .unwrap();
        let begun = native.execute(Command::BeginLogin).await.unwrap();
        let url = reqwest::Url::parse(begun["url"].as_str().unwrap()).unwrap();
        let fields = url
            .query_pairs()
            .into_owned()
            .collect::<std::collections::HashMap<_, _>>();
        let mut redirect = reqwest::Url::parse(&fields["redirect_uri"]).unwrap();
        redirect
            .query_pairs_mut()
            .append_pair("state", &fields["state"])
            .append_pair("code", "fixture-code");
        let response = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(redirect)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        // The end the sign-in gave, which no renewal has replaced.
        assert!(renewal_windows(&requests).is_empty());
        held_to_its_count(held_end_ms(&native).await, Duration::from_secs(30), "browser sign-in");
        native.shutdown().await;
        task.abort();
    }
    #[tokio::test]
    async fn a_shared_sign_in_on_a_clock_behind_the_servers_holds_its_proof_to_where_its_count_ends() {
        // As above, through the SDK's sign-in.
        let mode = Arc::new(std::sync::atomic::AtomicU16::new(SERVER_CLOCK_32_SECONDS_AHEAD));
        let (origin, requests, task) = fixture_controlled("@owner:test", None, mode).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let source = Arc::new(Source {
            token: std::sync::Mutex::new("sdk-first".into()),
            current: Arc::new(AtomicBool::new(true)),
            error_code: "matrix_account_changed",
            calls: std::sync::atomic::AtomicUsize::new(0),
            refreshes: std::sync::atomic::AtomicUsize::new(0),
        });
        let native = NativeOwner::open_with_matrix(
            &root.path().join("state"),
            &origin,
            "@owner:test",
            source,
        )
        .await
        .unwrap();
        assert!(renewal_windows(&requests).is_empty());
        held_to_its_count(held_end_ms(&native).await, Duration::from_secs(30), "shared sign-in");
        native.shutdown().await;
        task.abort();
    }
    #[tokio::test]
    async fn every_renewal_asks_for_the_window_and_says_that_the_activity_lease_follows_it() {
        let (native, source, requests, task, _root) = two_minute_owner("sdk-first").await;
        let login = &native.test_console().0.server_login;
        // The renewal made with the token the SDK refreshed says it too.
        *source.token.lock().unwrap() = "sdk-aging".into();
        login.forget_recent_check().await;
        login.authorized_device().await.unwrap();
        assert_eq!(source.refreshes.load(Ordering::Relaxed), 1);
        let renewals: Vec<Value> = requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(path, _)| path == "/hagency/api/v1/sessions/current/renew")
            .map(|(_, body)| body.clone())
            .collect();
        assert!(renewals.len() >= 2, "{renewals:?}");
        assert!(renewals.iter().any(|body| body["accessToken"] == "sdk-refreshed"));
        for body in &renewals {
            assert_eq!(body["fixtureAuthorizationWindow"], "120000", "{body}");
            assert_eq!(body["fixtureActivityWindow"], "session", "{body}");
        }
        native.shutdown().await;
        task.abort();
    }
    #[tokio::test]
    async fn an_early_refresh_without_an_answer_keeps_the_proof_in_hand() {
        let (native, source, _requests, task, _root) = two_minute_owner("sdk-first").await;
        let login = &native.test_console().0.server_login;
        *source.token.lock().unwrap() = "sdk-aging-offline".into();
        login.forget_recent_check().await;
        let device = login.authorized_device().await.unwrap();
        assert_eq!(source.refreshes.load(Ordering::Relaxed), 1);
        assert!(device.bearer().is_ok());
        assert!(device.valid_until > Instant::now() + Duration::from_secs(60));
        // It is not asked again with every renewal.
        login.forget_recent_check().await;
        login.authorized_device().await.unwrap();
        assert_eq!(source.refreshes.load(Ordering::Relaxed), 1);
        // A token that is running out has no earlier proof to fall back on:
        // the server has cut its session to the token's own end, and so is
        // the proof in hand. Every caller that finds it unrenewed asks again,
        // and it serves no longer than that end.
        *source.token.lock().unwrap() = "sdk-short-offline".into();
        login.forget_recent_check().await;
        let last = login.authorized_device().await.unwrap();
        assert!(last.valid_until <= Instant::now() + Duration::from_secs(6));
        let asked = source.refreshes.load(Ordering::Relaxed);
        assert!(asked >= 2, "{asked}");
        let again = login.authorized_device().await.unwrap();
        assert!(again.valid_until <= last.valid_until);
        assert!(source.refreshes.load(Ordering::Relaxed) > asked);
        tokio::time::sleep_until((last.valid_until + Duration::from_millis(50)).into()).await;
        assert!(matches!(
            login.authorized_device().await,
            Err(Error::Unavailable)
        ));
        native.shutdown().await;
        task.abort();
    }
    #[tokio::test]
    async fn native_custody_replays_without_a_second_write_and_rechecks_central_visibility() {
        use crate::native_owner::{
            ManagementCommand, ManagementPackage, ManagementPermission as P,
        };
        let mode = Arc::new(std::sync::atomic::AtomicU16::new(0));
        let (origin, requests, task) = fixture_controlled("@owner:test", None, mode.clone()).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let source = Arc::new(Source {
            token: std::sync::Mutex::new("sdk-first".into()),
            current: Arc::new(AtomicBool::new(true)),
            error_code: "matrix_account_changed",
            calls: std::sync::atomic::AtomicUsize::new(0),
            refreshes: std::sync::atomic::AtomicUsize::new(0),
        });
        let native = NativeOwner::open_with_matrix(
            &root.path().join("state"),
            &origin,
            "@owner:test",
            source,
        )
        .await
        .unwrap();
        let package = |instance, permissions| ManagementPackage {
            digest: "a".repeat(64),
            instance,
            account_epoch: 1,
            permissions,
        };
        let grants = vec![
            P::ReadConnections,
            P::DecideInbox,
            P::ReadIntents,
            P::AcknowledgeIntents,
        ];
        let manager = native.management(package(1, grants.clone())).await.unwrap();
        let command = || ManagementCommand::Decide {
            command_id: "durable-decision".into(),
            request_id: "req_1".into(),
            expected_revision: 1,
            approve: true,
        };
        let first = manager.central(command()).await.unwrap();
        assert_eq!(manager.saved_commands().await.unwrap().len(), 1);
        assert_eq!(manager.central(command()).await.unwrap(), first);
        manager.retire();
        let manager = native.management(package(2, grants)).await.unwrap();
        assert_eq!(
            manager
                .retry_saved_command("durable-decision".into())
                .await
                .unwrap()["data"],
            first
        );
        let reader = native
            .management(package(3, vec![P::ReadIntents]))
            .await
            .unwrap();
        assert!(reader.saved_commands().await.unwrap().is_empty());
        assert!(
            reader
                .retry_saved_command("durable-decision".into())
                .await
                .is_err()
        );
        mode.store(4, Ordering::Release);
        assert!(
            manager
                .retry_saved_command("durable-decision".into())
                .await
                .is_err(),
            "cached administrator data still requires current central visibility"
        );
        assert_eq!(manager.saved_commands().await.unwrap().len(), 1);
        mode.store(0, Ordering::Release);
        manager
            .acknowledge_command("durable-decision".into())
            .await
            .unwrap();
        assert!(manager.saved_commands().await.unwrap().is_empty());
        assert!(
            manager.central(command()).await.is_err(),
            "acknowledged IDs cannot execute again"
        );
        assert_eq!(
            requests
                .lock()
                .unwrap()
                .iter()
                .filter(|(p, _)| p.ends_with("/requests/req_1/decide"))
                .count(),
            1
        );
        native.shutdown().await;
        task.abort();
    }

    #[tokio::test]
    async fn project_saved_receipts_refresh_current_state_and_check_role_on_retry() {
        use crate::native_owner::{ManagementCommand, ManagementPackage, ManagementPermission};
        let mode = Arc::new(std::sync::atomic::AtomicU16::new(0));
        let (origin, requests, task) = fixture_controlled("@owner:test", None, mode.clone()).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let source = Arc::new(Source {
            token: std::sync::Mutex::new("sdk-first".into()),
            current: Arc::new(AtomicBool::new(true)),
            error_code: "matrix_account_changed",
            calls: std::sync::atomic::AtomicUsize::new(0),
            refreshes: std::sync::atomic::AtomicUsize::new(0),
        });
        let native = NativeOwner::open_with_matrix(
            &root.path().join("state"),
            &origin,
            "@owner:test",
            source,
        )
        .await
        .unwrap();
        let manager = native
            .management(ManagementPackage {
                digest: "a".repeat(64),
                instance: 1,
                account_epoch: 1,
                permissions: vec![
                    ManagementPermission::DecideProjects,
                    ManagementPermission::ReadIntents,
                    ManagementPermission::AcknowledgeIntents,
                ],
            })
            .await
            .unwrap();
        let command = || ManagementCommand::ProjectDecide {
            command_id: "project-once".into(),
            request_id: "project_req_1".into(),
            expected_revision: 1,
            approve: true,
        };
        let first = manager.central(command()).await.unwrap();
        assert_eq!(first["project"]["state"], "approved");
        let latest = manager
            .retry_saved_command("project-once".into())
            .await
            .unwrap();
        assert_eq!(latest["operation"], "project_decide");
        assert_eq!(
            latest["data"]["project"]["state"], "revoked",
            "saved success must not resurrect an old approval"
        );
        assert_eq!(latest["data"]["project"]["allocationStatus"], "none");
        mode.store(4, Ordering::Release);
        assert!(
            manager
                .retry_saved_command("project-once".into())
                .await
                .is_err(),
            "cached project replies require current central role visibility"
        );
        {
            let log = requests.lock().unwrap();
            let mutations = log
                .iter()
                .filter(|(path, _)| path.ends_with("/project-requests/project_req_1/decide"))
                .collect::<Vec<_>>();
            assert_eq!(
                mutations.len(),
                1,
                "recovering an old result never decides twice"
            );
            assert!(
                log.iter()
                    .filter(|(path, _)| path.starts_with("/hagency/api/v1/management/"))
                    .all(|(_, body)| body["fixtureDeviceGrant"] == true)
            );
        }
        assert!(!native.has_callback_listener());
        native.shutdown().await;
        task.abort();
    }

    #[tokio::test]
    async fn central_management_uses_device_grant_exact_permissions_and_package_retirement() {
        use crate::native_owner::{ManagementCommand, ManagementPackage, ManagementPermission};
        let (origin, requests, task) = fixture("@owner:test", None).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let source = Arc::new(Source {
            token: std::sync::Mutex::new("sdk-first".into()),
            current: Arc::new(AtomicBool::new(true)),
            error_code: "matrix_account_changed",
            calls: std::sync::atomic::AtomicUsize::new(0),
            refreshes: std::sync::atomic::AtomicUsize::new(0),
        });
        let native = NativeOwner::open_with_matrix(
            &root.path().join("state"),
            &origin,
            "@owner:test",
            source,
        )
        .await
        .unwrap();
        let manager = native
            .management(ManagementPackage {
                digest: "a".repeat(64),
                instance: 1,
                account_epoch: 1,
                permissions: vec![
                    ManagementPermission::ReadConnections,
                    ManagementPermission::ReadInbox,
                ],
            })
            .await
            .unwrap();
        assert_eq!(
            manager
                .central(ManagementCommand::Session {})
                .await
                .unwrap()["account"],
            "@owner:test"
        );
        assert_eq!(
            manager
                .central(ManagementCommand::Inbox {
                    after: None,
                    needs_my_action: true,
                    include_projects: false,
                    include_allocations: false,
                })
                .await
                .unwrap()["items"],
            json!([])
        );
        assert_eq!(
            manager
                .central(ManagementCommand::Decide {
                    command_id: "decide".into(),
                    request_id: "req_1".into(),
                    expected_revision: 1,
                    approve: true
                })
                .await
                .unwrap_err()
                .code,
            "management_permission_required"
        );
        assert_eq!(
            manager
                .central(ManagementCommand::Resume {
                    command_id: "reconnect".into(),
                    contribution_id: "con_1".into(),
                    expected_revision: 1,
                    resource_id: "resource_1".into(),
                    resource_revision: "a".repeat(64)
                })
                .await
                .unwrap_err()
                .code,
            "management_permission_required"
        );
        let count = {
            let requests = requests.lock().unwrap();
            let calls = requests
                .iter()
                .filter(|(path, _)| path.starts_with("/hagency/api/v1/management/"))
                .collect::<Vec<_>>();
            assert_eq!(calls.len(), 2);
            assert!(
                calls
                    .iter()
                    .all(|(_, input)| input["fixtureDeviceGrant"] == true)
            );
            calls.len()
        };
        manager.retire();
        assert_eq!(
            manager
                .central(ManagementCommand::Session {})
                .await
                .unwrap_err()
                .code,
            "management_access_required"
        );
        assert_eq!(
            requests
                .lock()
                .unwrap()
                .iter()
                .filter(|(path, _)| path.starts_with("/hagency/api/v1/management/"))
                .count(),
            count
        );
        assert!(!native.has_callback_listener());
        native.shutdown().await;
        task.abort();
    }
    #[tokio::test]
    async fn management_account_enrollment_denies_read_only_expired_and_closed_prompts() {
        use crate::native_owner::{ManagementPackage, ManagementPermission, NamespaceEnrollment};
        let (origin, _, task) = fixture("@owner:test", None).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let source = Arc::new(Source {
            token: std::sync::Mutex::new("sdk-first".into()),
            current: Arc::new(AtomicBool::new(true)),
            error_code: "matrix_account_changed",
            calls: std::sync::atomic::AtomicUsize::new(0),
            refreshes: std::sync::atomic::AtomicUsize::new(0),
        });
        let native = NativeOwner::open_with_matrix(
            &root.path().join("state"),
            &origin,
            "@owner:test",
            source,
        )
        .await
        .unwrap();
        let package = |instance, permissions| ManagementPackage {
            digest: "a".repeat(64),
            instance,
            account_epoch: 1,
            permissions,
        };
        let input = || serde_json::from_value::<NamespaceEnrollment>(serde_json::json!({
            "commandId":"current-enrollment", "account":{"accountId":"account_original", "expectedRevision":"a".repeat(64)},
            "model":"gpt-5.6-sol", "reasoning":"medium", "monthlyTokens":1000
        })).unwrap();
        let reader = native
            .management(package(1, vec![ManagementPermission::ReadAccounts]))
            .await
            .unwrap();
        assert_eq!(
            reader
                .enroll_account_resource(
                    input(),
                    Instant::now() + Duration::from_secs(60)
                )
                .await
                .err().unwrap()
                .code,
            "management_access_required"
        );
        let manager = native
            .management(package(2, vec![ManagementPermission::EnrollResources]))
            .await
            .unwrap();
        assert_eq!(
            manager
                .enroll_account_resource(input(), Instant::now())
                .await
                .err().unwrap()
                .code,
            "provider_confirmation_expired"
        );
        manager.retire();
        assert_eq!(
            manager
                .enroll_account_resource(
                    input(),
                    Instant::now() + Duration::from_secs(60)
                )
                .await
                .err().unwrap()
                .code,
            "management_access_required"
        );
        assert!(!native.has_callback_listener());
        native.shutdown().await;
        task.abort();
    }
    #[tokio::test]
    async fn embedded_provider_calls_validate_scope_without_console_transport() {
        use crate::native_owner::ProviderAction;
        let (origin, requests, task) = fixture("@owner:test", None).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let source = Arc::new(Source {
            token: std::sync::Mutex::new("sdk-first".into()),
            current: Arc::new(AtomicBool::new(true)),
            error_code: "matrix_account_changed",
            calls: std::sync::atomic::AtomicUsize::new(0),
            refreshes: std::sync::atomic::AtomicUsize::new(0),
        });
        let native = NativeOwner::open_with_matrix(
            &root.path().join("state"),
            &origin,
            "@owner:test",
            source.clone(),
        )
        .await
        .unwrap();
        assert!(!native.has_callback_listener());
        // Disconnect needs no installed CLI and must never start a model. It
        // exercises the real typed service, ledger and SDK/device authorization.
        for runtime in ["claude", "octos"] {
            let result = native
                .execute(Command::RuntimeProvider {
                    runtime: runtime.into(),
                    action: ProviderAction::Disconnect,
                })
                .await
                .unwrap();
            assert_eq!(result["state"], "disconnected");
            assert_eq!(result["authenticated"], false);
            assert_eq!(result["credentialRef"], "");
            for action in [
                ProviderAction::Login,
                ProviderAction::Cancel,
                ProviderAction::Logout,
            ] {
                assert_eq!(
                    native
                        .execute(Command::RuntimeProvider {
                            runtime: runtime.into(),
                            action,
                        })
                        .await
                        .unwrap_err()
                        .code,
                    "local_provider_login_managed_locally"
                );
            }
        }
        assert_eq!(
            native
                .execute(Command::RuntimeProvider {
                    runtime: "../claude".into(),
                    action: ProviderAction::Disconnect,
                })
                .await
                .unwrap_err()
                .code,
            "invalid_arguments"
        );
        assert!(
            native
                .execute(Command::PrepareAgentWorkspace {
                    agent_id: "../foreign".into(),
                })
                .await
                .is_err()
        );
        assert_eq!(
            native
                .execute(Command::PrepareAgentWorkspace {
                    agent_id: "agt_foreign".into(),
                })
                .await
                .unwrap_err()
                .code,
            "owner_scope_required"
        );
        assert!(
            !requests
                .lock()
                .unwrap()
                .iter()
                .any(|(path, _)| path.starts_with("/console/"))
        );
        source.current.store(false, Ordering::Release);
        assert!(
            native
                .execute(Command::RuntimeProvider {
                    runtime: "claude".into(),
                    action: ProviderAction::Disconnect,
                })
                .await
                .is_err()
        );
        native.shutdown().await;
        task.abort();
    }
    #[tokio::test]
    async fn management_retirement_observes_package_and_owner_irreversible_fences() {
        use crate::native_owner::{ManagementPackage, ManagementPermission};
        // Public setup selects process installation authority. Give this case
        // its own process and explicit temporary installation before any open.
        if std::env::var("HAGENCY_MATRIX_MANAGEMENT_RETIREMENT_FIXTURE").as_deref() != Ok("1") {
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["console::server_login::shared_matrix::tests::management_retirement_observes_package_and_owner_irreversible_fences", "--exact", "--nocapture"])
                .env("HAGENCY_MATRIX_MANAGEMENT_RETIREMENT_FIXTURE", "1")
                .output().unwrap();
            assert!(result.status.success(), "{} {}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
            return;
        }
        let (origin, _, task) = fixture("@owner:test", None).await;
        let root = tempfile::tempdir().unwrap();
        // tempfile uses platform-default permissions. Let the fixture provision
        // its own owner-private installation directory, as current setup does.
        crate::native_owner::initialize_resource_activation_fixture(&root.path().join("installation"))
            .unwrap();
        let source = Arc::new(Source {
            token: std::sync::Mutex::new("sdk-first".into()),
            current: Arc::new(AtomicBool::new(true)),
            error_code: "matrix_account_changed",
            calls: std::sync::atomic::AtomicUsize::new(0),
            refreshes: std::sync::atomic::AtomicUsize::new(0),
        });
        let native = NativeOwner::open_with_matrix(
            &root.path().join("state"),
            &origin,
            "@owner:test",
            source.clone(),
        )
        .await
        .unwrap();
        let setup_package = || ManagementPackage {
            digest: "b".repeat(64), instance: 8000, account_epoch: 1,
            permissions: vec![ManagementPermission::ReadResources, ManagementPermission::PrepareSourceQuiescence],
        };
        let review = native.review_device_setup(setup_package(), None).await.unwrap();
        let selection = native.confirm_device_setup(review, setup_package(), || true).await.unwrap();
        native.suspend().await.unwrap();
        drop(native);
        let native = selection.open_with_matrix_guarded(
            &root.path().join("state"), &origin, "@owner:test", source, |_| Ok(()),
        ).await.unwrap();
        let package = |instance| ManagementPackage {
            digest: "a".repeat(64),
            instance,
            account_epoch: 1,
            permissions: vec![ManagementPermission::ReadResources],
        };
        let first = native.management(package(1)).await.unwrap();
        assert!(!first.is_retired());
        first.retire();
        assert!(first.is_retired());
        assert_eq!(
            first.resources(Default::default()).await.unwrap_err().code,
            "management_access_required"
        );

        // Closing a package does not log out the owner or revive the old package.
        let second = native.management(package(2)).await.unwrap();
        assert!(!second.is_retired());
        assert!(second.resources(Default::default()).await.is_ok());
        assert!(first.is_retired());
        native.retire();
        assert!(
            second.is_retired(),
            "owner retirement must invalidate every cached manager"
        );
        assert!(second.resources(Default::default()).await.is_err());
        assert!(native.management(package(3)).await.is_err());
        assert!(first.is_retired());
        native.shutdown().await;
        task.abort();
    }

    #[tokio::test]
    async fn sdk_authorization_uses_rotated_snapshot_and_never_refreshes_or_revokes_oauth() {
        let (origin, requests, task) = fixture("@owner:test", None).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let source = Arc::new(Source {
            token: std::sync::Mutex::new("sdk-first".into()),
            current: Arc::new(AtomicBool::new(true)),
            error_code: "matrix_account_changed",
            calls: std::sync::atomic::AtomicUsize::new(0),
            refreshes: std::sync::atomic::AtomicUsize::new(0),
        });
        let native = NativeOwner::open_with_matrix(
            &root.path().join("state"),
            &origin,
            "@owner:test",
            source.clone(),
        )
        .await
        .unwrap();
        assert!(!native.has_callback_listener());
        // The same SDK-authorized owner can open the direct resource service.
        // This does not mount console routes, start a provider or create a
        // second login. A closed package cannot renew its management authority.
        let management = native
            .management(crate::native_owner::ManagementPackage {
                digest: "a".repeat(64),
                instance: 1,
                account_epoch: 1,
                permissions: vec![hagency_store::management::Permission::ReadResources],
            })
            .await
            .unwrap();
        assert_eq!(
            management.resources(Default::default()).await.unwrap_err().code,
            "device_setup_required",
            "SDK login alone must not create a resource profile",
        );
        management.retire();
        assert_eq!(
            management
                .resources(Default::default())
                .await
                .unwrap_err()
                .code,
            "management_access_required"
        );
        assert_eq!(
            native.execute(Command::BeginLogin).await.unwrap_err().code,
            "sdk_owns_matrix_login"
        );
        *source.token.lock().unwrap() = "sdk-rotated".into();
        for session in native
            .test_console()
            .0
            .server_login
            .sessions
            .lock()
            .await
            .values_mut()
        {
            session.checked = Instant::now() - Duration::from_secs(6);
        }
        assert_eq!(native.identity().await.unwrap().subject, "sub");
        native.execute(Command::LoginStatus).await.unwrap();
        native
            .execute(Command::SpaceCandidates { cursor: None })
            .await
            .unwrap();
        {
            let mut sessions = native.test_console().0.server_login.sessions.lock().await;
            for session in sessions.values_mut() {
                session.expires = Instant::now() - Duration::from_secs(1);
                assert!(session.oauth_token.is_empty());
                assert!(session.refresh_token.is_none());
            }
        }
        native.execute(Command::LoginStatus).await.unwrap();
        native.execute(Command::Logout).await.unwrap();
        assert!(source.access_token().await.is_ok());
        let records = requests.lock().unwrap();
        assert!(
            records
                .iter()
                .any(|(path, body)| path == "/_matrix/client/v3/joined_rooms"
                    && body["testBearer"] == "Bearer sdk-rotated")
        );
        assert!(
            records.iter().any(
                |(path, body)| path.ends_with("/renew") && body["accessToken"] == "sdk-rotated"
            )
        );
        assert!(
            records
                .iter()
                .any(|(path, _)| path == "/hagency/api/v1/sessions/current")
        );
        assert!(!records.iter().any(|(path, _)| path.starts_with("/auth/")));
        let metadata =
            std::fs::read_to_string(root.path().join("state/server-login-revocations.json"))
                .unwrap_or_default();
        assert!(!metadata.contains("sdk-first") && !metadata.contains("sdk-rotated"));
        task.abort();
    }
    #[tokio::test]
    async fn wrong_sdk_account_is_rejected_and_only_our_grant_is_revoked() {
        let (origin, requests, task) = fixture("@other:test", None).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let source = Arc::new(Source {
            token: std::sync::Mutex::new("shared-secret".into()),
            current: Arc::new(AtomicBool::new(true)),
            error_code: "matrix_account_changed",
            calls: std::sync::atomic::AtomicUsize::new(0),
            refreshes: std::sync::atomic::AtomicUsize::new(0),
        });
        let error = NativeOwner::open_with_matrix(
            &root.path().join("state"),
            &origin,
            "@owner:test",
            source,
        )
        .await
        .err()
        .unwrap();
        assert_eq!(error.code, "matrix_account_mismatch");
        let records = requests.lock().unwrap();
        assert!(!records.iter().any(|(path, _)| path.starts_with("/auth/")));
        assert!(!records.iter().any(|(path, _)| path.ends_with("/devices")));
        assert!(
            records
                .iter()
                .any(|(path, _)| path == "/hagency/api/v1/sessions/current")
        );
        task.abort();
    }
    #[tokio::test]
    async fn late_sdk_epoch_change_cannot_install_owner_or_persist_shared_token() {
        let current = Arc::new(AtomicBool::new(true));
        let (origin, requests, task) = fixture("@owner:test", Some(current.clone())).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let source = Arc::new(Source {
            token: std::sync::Mutex::new("shared-epoch-secret".into()),
            current,
            error_code: "matrix_account_changed",
            calls: std::sync::atomic::AtomicUsize::new(0),
            refreshes: std::sync::atomic::AtomicUsize::new(0),
        });
        let error = NativeOwner::open_with_matrix(
            &root.path().join("state"),
            &origin,
            "@owner:test",
            source,
        )
        .await
        .err()
        .unwrap();
        assert_eq!(error.code, "matrix_account_changed");
        assert!(!root.path().join("state/server-login.json").exists());
        let records = requests.lock().unwrap();
        assert!(
            records
                .iter()
                .any(|(path, _)| path == "/hagency/api/v1/sessions/current")
        );
        assert!(!records.iter().any(|(path, _)| path.starts_with("/auth/")));
        let saved =
            std::fs::read_to_string(root.path().join("state/server-login-revocations.json"))
                .unwrap_or_default();
        assert!(!saved.contains("shared-epoch-secret"));
        task.abort();
    }
    #[tokio::test]
    async fn authorized_sdk_owner_can_retry_after_temporary_source_outage() {
        let (origin, requests, task) = fixture("@owner:test", None).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let source = Arc::new(Source {
            token: std::sync::Mutex::new("sdk-temporary".into()),
            current: Arc::new(AtomicBool::new(true)),
            error_code: "matrix_authorization_unavailable",
            calls: std::sync::atomic::AtomicUsize::new(0),
            refreshes: std::sync::atomic::AtomicUsize::new(0),
        });
        let native = NativeOwner::open_with_matrix(
            &root.path().join("state"),
            &origin,
            "@owner:test",
            source.clone(),
        )
        .await
        .unwrap();
        let old = native
            .test_console()
            .0
            .server_login
            .authorized_device()
            .await
            .unwrap();
        source.current.store(false, Ordering::Release);
        let error = native.execute(Command::LoginStatus).await.unwrap_err();
        assert_eq!(error.code, "matrix_authorization_unavailable");
        assert_eq!(error.status, 503);
        assert!(
            old.bearer().is_ok(),
            "temporary failure cannot revoke an unexpired proof"
        );
        source.current.store(true, Ordering::Release);
        native.execute(Command::LoginStatus).await.unwrap();
        assert!(native.identity().await.is_ok());
        assert_eq!(
            requests
                .lock()
                .unwrap()
                .iter()
                .filter(|(p, _)| p.ends_with("/sessions/pasion"))
                .count(),
            1,
            "temporary outage must recover the existing session"
        );
        native.shutdown().await;
        assert!(
            !requests
                .lock()
                .unwrap()
                .iter()
                .any(|(path, _)| path.starts_with("/auth/"))
        );
        task.abort();
    }
    #[tokio::test]
    async fn retire_while_waiting_for_profile_lock_does_not_publish_sdk_binding() {
        let mode = Arc::new(std::sync::atomic::AtomicU16::new(11));
        let gate = Arc::new(ProjectResponseGate::default());
        let (origin, _, task) =
            fixture_with_project_gate("@owner:test", None, mode, Some(gate.clone())).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let native = NativeOwner::open(&root.path().join("state"), &origin, "@owner:test")
            .await
            .unwrap();
        let console = native.test_console().clone();
        let runner = console.clone();
        let origin2 = origin.clone();
        let source = Arc::new(Source {
            token: std::sync::Mutex::new("sdk-late".into()),
            current: Arc::new(AtomicBool::new(true)),
            error_code: "matrix_account_changed",
            calls: std::sync::atomic::AtomicUsize::new(0),
            refreshes: std::sync::atomic::AtomicUsize::new(0),
        });
        let observed_source = source.clone();
        let authorize = tokio::spawn(async move {
            runner
                .0
                .server_login
                .authorize_matrix(&runner, &origin2, "@owner:test", source)
                .await
        });
        tokio::time::timeout(Duration::from_secs(10), gate.entered.notified())
            .await
            .unwrap();
        // The new missing-journal check also reads profiles before the POST.
        // Hold this lock only after that check, at the publication boundary.
        let locked = console.0.server_login.profiles.lock().await;
        gate.release.notify_one();
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if observed_source.calls.load(Ordering::Acquire) >= 2 {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        native.retire();
        drop(locked);
        assert_eq!(
            authorize.await.unwrap().unwrap_err(),
            "matrix_account_changed"
        );
        assert!(!root.path().join("state/server-login.json").exists());
        assert!(
            !root
                .path()
                .join("state/server-login-profiles.json")
                .exists()
        );
        native.shutdown().await;
        task.abort();
    }
    struct FailingSource(&'static str);
    impl MatrixTokenSource for FailingSource {
        fn access_token(
            &self,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<MatrixAccessToken, NativeError>>
                    + Send
                    + '_,
            >,
        > {
            Box::pin(async move {
                Err(NativeError {
                    status: 503,
                    code: self.0.into(),
                })
            })
        }
    }
    #[tokio::test]
    async fn sdk_source_offline_and_unsupported_errors_preserve_retry_semantics_without_grants() {
        let (origin, requests, task) = fixture("@owner:test", None).await;
        for code in [
            "matrix_authorization_unavailable",
            "matrix_oauth_sign_in_required",
            "unsupported_hagency_issuer",
        ] {
            let root =
                hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
            let error = NativeOwner::open_with_matrix(
                &root.path().join("state"),
                &origin,
                "@owner:test",
                Arc::new(FailingSource(code)),
            )
            .await
            .err()
            .unwrap();
            assert_eq!(error.code, code);
            if code == "matrix_authorization_unavailable" {
                assert_eq!(error.status, 503);
            }
        }
        assert!(
            requests
                .lock()
                .unwrap()
                .iter()
                .all(|(path, _)| path == "/hagency/api/v1/discovery")
        );
        task.abort();
    }
    #[test]
    fn sdk_access_snapshot_debug_never_discloses_token() {
        let token = MatrixAccessToken {
            access_token: "private-token".into(),
            client_id: "sdk".into(),
        };
        assert!(!format!("{token:?}").contains("private-token"));
    }
}
