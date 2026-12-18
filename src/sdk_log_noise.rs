//! Keeps expected "not found" answers out of the log.
//!
//! The Matrix SDK logs every failed request at ERROR, including a GET whose
//! 404 only means "this optional value was never set": account data such as
//! the secret storage key or this app's preferences, a key backup that does
//! not exist, the encryption state of an unencrypted room. Each start logged
//! dozens of those. This layer remembers each SDK request's method, path and
//! status and hides the SDK's error for exactly those reads. They are still
//! logged when `matrix_sdk::http_client` is enabled at DEBUG through
//! `RUST_LOG`.
use tracing::{
    Event, Level, Subscriber,
    field::{Field, Visit},
    span::{Attributes, Id, Record},
};
use tracing_subscriber::{layer::Context, registry::LookupSpan, Layer};

const SDK_HTTP_TARGET: &str = "matrix_sdk::http_client";

/// The fields of one SDK `send` span that tell whether its failure is expected.
#[derive(Default)]
struct SdkRequest {
    get: bool,
    path: String,
    status: Option<u64>,
}

impl SdkRequest {
    fn is_optional_read_not_found(&self) -> bool {
        self.get && self.status == Some(404) && is_optional_read(&self.path)
    }
}

impl Visit for SdkRequest {
    fn record_u64(&mut self, field: &Field, value: u64) {
        if field.name() == "status" {
            self.status = Some(value);
        }
    }
    fn record_i64(&mut self, field: &Field, value: i64) {
        if field.name() == "status" {
            self.status = u64::try_from(value).ok();
        }
    }
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "uri" {
            self.path = value.to_owned();
        }
    }
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        match field.name() {
            "method" => self.get = format!("{value:?}").trim_matches('"') == "GET",
            "uri" => self.path = format!("{value:?}").trim_matches('"').to_owned(),
            _ => {}
        }
    }
}

/// Reads whose 404 means "not set" rather than a fault.
fn is_optional_read(uri: &str) -> bool {
    let path = uri.split(['?', '#']).next().unwrap_or(uri);
    path.contains("/_matrix/client/")
        && (path.contains("/account_data/")
            || path.ends_with("/room_keys/version")
            || path.contains("/state/m.room.encryption"))
}

pub(crate) struct OptionalReadNotFound;

impl<S> Layer<S> for OptionalReadNotFound
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_new_span(&self, attrs: &Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
        if attrs.metadata().name() != "send" || !attrs.metadata().target().starts_with("matrix_sdk") {
            return;
        }
        let Some(span) = ctx.span(id) else { return };
        let mut request = SdkRequest::default();
        attrs.record(&mut request);
        span.extensions_mut().insert(request);
    }

    fn on_record(&self, id: &Id, values: &Record<'_>, ctx: Context<'_, S>) {
        let Some(span) = ctx.span(id) else { return };
        if let Some(request) = span.extensions_mut().get_mut::<SdkRequest>() {
            values.record(request);
        }
    }

    fn event_enabled(&self, event: &Event<'_>, ctx: Context<'_, S>) -> bool {
        let metadata = event.metadata();
        if *metadata.level() != Level::ERROR || metadata.target() != SDK_HTTP_TARGET {
            return true;
        }
        let Some(span) = ctx.event_span(event) else { return true };
        let expected = span.scope().any(|span| {
            span.extensions()
                .get::<SdkRequest>()
                .is_some_and(SdkRequest::is_optional_read_not_found)
        });
        !expected || tracing::enabled!(target: SDK_HTTP_TARGET, Level::DEBUG)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(get: bool, path: &str, status: u64) -> SdkRequest {
        SdkRequest { get, path: path.to_owned(), status: Some(status) }
    }

    #[test]
    fn only_a_404_for_an_optional_get_is_expected() {
        let base = "http://127.0.0.1:18088/_matrix/client/v3";
        for path in [
            "/user/@a:example.org/account_data/m.secret_storage.default_key",
            "/user/@a:example.org/account_data/rs.robius.robrix.moments.preferences",
            "/user/@a:example.org/account_data/m.org.matrix.custom.backup_disabled",
            "/room_keys/version",
            "/rooms/!r:example.org/state/m.room.encryption/",
        ] {
            assert!(request(true, &format!("{base}{path}"), 404).is_optional_read_not_found(), "{path}");
        }
        let account_data = format!("{base}/user/@a:example.org/account_data/m.direct");
        assert!(!request(true, &account_data, 500).is_optional_read_not_found());
        assert!(!request(false, &account_data, 404).is_optional_read_not_found());
        for path in ["/rooms/!r:example.org/messages", "/profile/@a:example.org", "/rooms/!r:example.org/state/m.room.name/"] {
            assert!(!request(true, &format!("{base}{path}"), 404).is_optional_read_not_found(), "{path}");
        }
    }

    #[test]
    fn the_sdk_error_of_an_optional_read_is_hidden_and_others_are_kept() {
        use std::sync::{Arc, Mutex};
        use tracing_subscriber::layer::SubscriberExt;

        #[derive(Clone, Default)]
        struct Seen(Arc<Mutex<Vec<String>>>);
        impl<S: Subscriber> Layer<S> for Seen {
            fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
                struct Message(String);
                impl Visit for Message {
                    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
                        if field.name() == "message" { self.0 = format!("{value:?}"); }
                    }
                }
                let mut message = Message(String::new());
                event.record(&mut message);
                self.0.lock().unwrap().push(message.0);
            }
        }
        let seen = Seen::default();
        let subscriber = tracing_subscriber::registry()
            .with(OptionalReadNotFound)
            .with(seen.clone())
            .with(tracing_subscriber::filter::LevelFilter::INFO);
        tracing::subscriber::with_default(subscriber, || {
            let send = |method: &str, uri: &str, status: u64, message: &str| {
                let span = tracing::info_span!(target: "matrix_sdk::http_client", "send",
                    uri = tracing::field::Empty, method = tracing::field::Empty, status = tracing::field::Empty);
                let _entered = span.enter();
                span.record("method", tracing::field::debug(method)).record("uri", uri);
                span.record("status", status);
                tracing::error!(target: "matrix_sdk::http_client", "{message}");
            };
            let base = "http://h/_matrix/client/v3";
            send("GET", &format!("{base}/user/@a:h/account_data/m.secret_storage.default_key"), 404, "hidden");
            send("GET", &format!("{base}/rooms/!r:h/messages"), 404, "kept: other read");
            send("PUT", &format!("{base}/user/@a:h/account_data/m.direct"), 404, "kept: write");
            send("GET", &format!("{base}/room_keys/version"), 502, "kept: server fault");
            tracing::error!(target: "rinx", "kept: not the SDK");
        });
        let seen = seen.0.lock().unwrap();
        assert!(seen.iter().all(|message| message.starts_with("kept")), "{seen:?}");
        assert_eq!(seen.len(), 4, "{seen:?}");
    }
}
