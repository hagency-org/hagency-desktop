//! Parse the Palpo fleet configuration download for native web connection review.
use hagency_core::authority::Registration;
use serde_json::{Value, json};

#[derive(Debug, thiserror::Error)]
pub(super) enum Error {
    #[error("the configuration is not the owner download from Palpo ({0})")]
    Invalid(&'static str),
}

const APPROVAL_LOCALPART: &str = "approval";

fn text<'a>(value: &'a Value, key: &str, field: &'static str) -> Result<&'a str, Error> {
    value
        .get(key)
        .and_then(Value::as_str)
        .ok_or(Error::Invalid(field))
}

fn token(value: &str, field: &'static str) -> Result<(), Error> {
    if value.trim().is_empty() || value.len() > 4096 {
        return Err(Error::Invalid(field));
    }
    Ok(())
}

pub(super) fn parse(raw: &str) -> Result<(Registration, Value, Value, String, u64), Error> {
    if raw.len() > 65536 {
        return Err(Error::Invalid("size"));
    }
    let envelope: Value = serde_json::from_str(raw).map_err(|_| Error::Invalid("json"))?;
    if !envelope.is_object() {
        return Err(Error::Invalid("json"));
    }
    if envelope.get("credentialVersion").is_some_and(|v| v != 1) {
        return Err(Error::Invalid("credentialVersion"));
    }
    let registration = envelope
        .get("registration")
        .ok_or(Error::Invalid("registration"))?;
    let fleet_id = text(registration, "id", "registration.id")?;
    let suffix = fleet_id
        .strip_prefix("hf_")
        .ok_or(Error::Invalid("registration.id"))?;
    if suffix.len() != 32
        || !suffix
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(Error::Invalid("registration.id"));
    }
    if envelope.get("fleetId").is_some_and(|v| v != fleet_id) {
        return Err(Error::Invalid("fleetId"));
    }
    let server_name = text(&envelope, "serverName", "serverName")?;
    let sender = text(
        registration,
        "sender_localpart",
        "registration.sender_localpart",
    )?;
    if sender != format!("{fleet_id}_representative") {
        return Err(Error::Invalid("registration.sender_localpart"));
    }
    let escaped: String = server_name
        .chars()
        .flat_map(|c| {
            let special = ".*+?^${}()|[]\\".contains(c);
            special
                .then_some('\\')
                .into_iter()
                .chain(std::iter::once(c))
        })
        .collect();
    let namespace = format!("^@{fleet_id}_[a-z0-9_]+:{escaped}$");
    let namespaces = registration
        .get("namespaces")
        .ok_or(Error::Invalid("registration.namespaces"))?;
    let users = namespaces.get("users").and_then(Value::as_array);
    let empty = |key| {
        namespaces
            .get(key)
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
    };
    if !users.is_some_and(|u| {
        u.len() == 1
            && u[0].get("exclusive") == Some(&json!(true))
            && u[0].get("regex") == Some(&json!(namespace))
    }) || !empty("rooms")
        || !empty("aliases")
    {
        return Err(Error::Invalid("registration.namespaces"));
    }
    let as_token = text(registration, "as_token", "registration.as_token")?;
    let hs_token = text(registration, "hs_token", "registration.hs_token")?;
    token(as_token, "registration.as_token")?;
    token(hs_token, "registration.hs_token")?;
    if as_token == hs_token {
        return Err(Error::Invalid("registration tokens"));
    }
    let url = text(registration, "url", "registration.url")?;
    let parsed = reqwest::Url::parse(url).map_err(|_| Error::Invalid("registration.url"))?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(Error::Invalid("registration.url"));
    }
    let transport = envelope.get("transport").ok_or(Error::Invalid(
        "transport: only an outbound fleet can be imported",
    ))?;
    let keys_ok = transport.as_object().is_some_and(|o| {
        o.keys()
            .all(|k| ["mode", "url", "token", "generation"].contains(&k.as_str()))
    });
    let machine = text(transport, "token", "transport.token")?;
    let generation = transport
        .get("generation")
        .and_then(Value::as_u64)
        .ok_or(Error::Invalid("transport.generation"))?;
    if !keys_ok
        || transport.get("mode") != Some(&json!("outbound"))
        || machine.len() < 16
        || machine.len() > 4096
        || machine.chars().any(char::is_whitespace)
        || machine == as_token
        || machine == hs_token
        || !(1..=hagency_core::JSON_SAFE_MAX).contains(&generation)
    {
        return Err(Error::Invalid("transport"));
    }
    let endpoint = reqwest::Url::parse(text(transport, "url", "transport.url")?)
        .map_err(|_| Error::Invalid("transport.url"))?;
    let local = matches!(
        endpoint.host_str(),
        Some("127.0.0.1" | "localhost" | "[::1]")
    );
    if !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.query().is_some()
        || endpoint.fragment().is_some()
        || endpoint.path().trim_end_matches('/') != format!("/api/fleet/v2/{fleet_id}")
        || !(endpoint.scheme() == "https" || endpoint.scheme() == "http" && local)
    {
        return Err(Error::Invalid("transport.url"));
    }
    let endpoint = endpoint.as_str().trim_end_matches('/').to_owned();
    let row = Registration {
        fleet_id: fleet_id.to_owned(),
        generation: 1,
        server_name: server_name.to_owned(),
        reception_room_id: String::new(),
        representative_mxid: format!("@{sender}:{server_name}"),
        approval_bot_mxid: format!("@{fleet_id}_{APPROVAL_LOCALPART}:{server_name}"),
    };
    row.validate().map_err(|_| Error::Invalid("serverName"))?;
    let appservice = json!({
        "as_token": as_token, "hs_token": hs_token, "sender_localpart": sender,
        "namespace": namespace, "url": url,
    });
    Ok((row, appservice, json!(machine), endpoint, generation))
}
