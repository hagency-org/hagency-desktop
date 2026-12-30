//! Authenticated room directory search across the signed-in homeserver or any
//! federated Matrix server, with cached joined-room matches for local searches.
use matrix_sdk::{
    Client,
    ruma::{OwnedRoomId, OwnedServerName, api::client::directory::get_public_rooms_filtered},
};

#[derive(Clone, Debug)]
pub(super) struct DirectoryRoom {
    pub id: OwnedRoomId,
    pub name: String,
    pub description: String,
}

#[derive(Debug)]
pub(super) struct DirectoryPage {
    pub rooms: Vec<DirectoryRoom>,
    pub next_batch: Option<String>,
    pub warning: Option<String>,
}

pub(super) fn build_request(
    query: &str,
    server: Option<OwnedServerName>,
    since: Option<String>,
) -> get_public_rooms_filtered::v3::Request {
    let mut request = get_public_rooms_filtered::v3::Request::new();
    let trimmed = query.trim();
    if !trimmed.is_empty() {
        request.filter.generic_search_term = Some(trimmed.to_owned());
    }
    request.limit = Some(50u32.into());
    request.since = since;
    // Leaving `server` unset searches the signed-in account's homeserver;
    // passing a federated `OwnedServerName` queries that remote server's public directory.
    request.server = server;
    request
}

pub(super) async fn search(
    client: &Client,
    query: &str,
    server: Option<OwnedServerName>,
    since: Option<String>,
) -> DirectoryPage {
    let mut rooms = Vec::new();
    let include_local_joined = server.is_none()
        || client
            .user_id()
            .is_some_and(|u| server.as_deref() == Some(u.server_name()));
    if since.is_none() && include_local_joined {
        let needle = query.trim().to_lowercase();
        for room in client.joined_rooms() {
            if crate::moments::is_moments(&room) {
                continue;
            }
            let name = room.name().unwrap_or_else(|| room.room_id().to_string());
            let alias = room.canonical_alias();
            if needle.is_empty()
                || name.to_lowercase().contains(&needle)
                || alias
                    .as_ref()
                    .is_some_and(|alias| alias.as_str().to_lowercase().contains(&needle))
            {
                rooms.push(DirectoryRoom {
                    id: room.room_id().to_owned(),
                    name,
                    description: crate::i18n::tr("Joined").into(),
                });
            }
        }
        rooms.sort_by_key(|room| (room.name.to_lowercase(), room.id.clone()));
    }
    let request = build_request(query, server, since);
    match client.public_rooms_filtered(request).await {
        Ok(response) => {
            for room in response.chunk {
                if rooms.iter().any(|known| known.id == room.room_id) {
                    continue;
                }
                let name = room
                    .name
                    .or_else(|| room.canonical_alias.as_ref().map(ToString::to_string))
                    .unwrap_or_else(|| room.room_id.to_string());
                rooms.push(DirectoryRoom {
                    id: room.room_id,
                    name,
                    description: format!(
                        "{} {}{}",
                        room.num_joined_members,
                        if u64::from(room.num_joined_members) == 1 {
                            crate::i18n::tr("member")
                        } else {
                            crate::i18n::tr("members")
                        },
                        room.canonical_alias
                            .map(|alias| format!(" · {alias}"))
                            .unwrap_or_default()
                    ),
                });
            }
            DirectoryPage {
                rooms,
                next_batch: response.next_batch,
                warning: None,
            }
        }
        Err(error) => DirectoryPage {
            rooms,
            next_batch: None,
            warning: Some(crate::i18n::format(
                "Could not search the public directory: {error}. You can still open joined results or enter a room address.",
                &[("error", (error).to_string())],
            )),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        },
        time::Duration,
    };

    #[test]
    fn build_request_forwards_federated_server_search_term_and_pagination_token() {
        let local = build_request("  rust  ", None, None);
        assert_eq!(local.server, None);
        assert_eq!(local.filter.generic_search_term.as_deref(), Some("rust"));
        assert_eq!(local.since, None);

        let remote_server = OwnedServerName::try_from("matrix.org").unwrap();
        let federated = build_request("", Some(remote_server.clone()), Some("batch-2".into()));
        assert_eq!(federated.server, Some(remote_server));
        assert_eq!(federated.filter.generic_search_term, None);
        assert_eq!(federated.since.as_deref(), Some("batch-2"));
    }

    #[tokio::test]
    async fn federated_search_sends_server_query_param_and_paginates() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let captured = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
        let done = Arc::new(AtomicBool::new(false));
        let cap = captured.clone();
        let stop = done.clone();
        let thread = std::thread::spawn(move || {
            while !stop.load(Ordering::Acquire) {
                let Ok((mut socket, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                };
                socket.set_nonblocking(false).unwrap();
                let _ = socket.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                while let Ok(n) = socket.read(&mut tmp) {
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&buf[..pos]);
                        let content_len = headers
                            .lines()
                            .find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                k.eq_ignore_ascii_case("content-length")
                                    .then(|| v.trim().parse::<usize>().ok())
                                    .flatten()
                            })
                            .unwrap_or(0);
                        if buf.len() >= pos + 4 + content_len {
                            break;
                        }
                    }
                }
                let raw = String::from_utf8_lossy(&buf).into_owned();
                let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
                let path = head.split_whitespace().nth(1).unwrap_or("").to_owned();
                cap.lock().unwrap().push((path, body.to_owned()));
                let resp_body = if body.contains("\"since\":\"page-2\"") {
                    serde_json::json!({
                        "chunk": [{
                            "room_id": "!rust2:matrix.org",
                            "name": "Rust Async",
                            "canonical_alias": "#rust-async:matrix.org",
                            "num_joined_members": 42,
                            "world_readable": true,
                            "guest_can_join": false
                        }]
                    })
                } else {
                    serde_json::json!({
                        "chunk": [{
                            "room_id": "!rust1:matrix.org",
                            "name": "Rust",
                            "canonical_alias": "#rust:matrix.org",
                            "num_joined_members": 1200,
                            "world_readable": true,
                            "guest_can_join": false
                        }],
                        "next_batch": "page-2"
                    })
                }
                .to_string();
                let _ = write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    resp_body.len(),
                    resp_body
                );
            }
        });

        let client = Client::builder()
            .http_client(matrix_sdk::reqwest::Client::builder().no_proxy().build().unwrap())
            .homeserver_url(&url)
            .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11])
            .build()
            .await
            .unwrap();
        client
            .matrix_auth()
            .restore_session(
                serde_json::from_value(serde_json::json!({
                    "access_token": "dir-token",
                    "user_id": "@alice:example.org",
                    "device_id": "DIRTEST"
                }))
                .unwrap(),
                Default::default(),
            )
            .await
            .unwrap();

        let server = OwnedServerName::try_from("matrix.org").unwrap();
        let page1 = search(&client, "rust", Some(server.clone()), None).await;
        assert_eq!(page1.warning, None);
        assert_eq!(page1.rooms.len(), 1);
        assert_eq!(page1.rooms[0].name, "Rust");
        assert_eq!(page1.next_batch.as_deref(), Some("page-2"));

        let page2 = search(&client, "rust", Some(server), page1.next_batch).await;
        assert_eq!(page2.warning, None);
        assert_eq!(page2.rooms.len(), 1);
        assert_eq!(page2.rooms[0].name, "Rust Async");
        assert_eq!(page2.next_batch, None);

        done.store(true, Ordering::Release);
        let _ = thread.join();

        let reqs = captured.lock().unwrap();
        let dir_reqs: Vec<_> = reqs
            .iter()
            .filter(|(path, _)| path.contains("/publicRooms"))
            .collect();
        assert_eq!(dir_reqs.len(), 2, "all captured requests: {reqs:?}");
        assert!(dir_reqs[0].0.contains("server=matrix.org"), "first request path: {}", dir_reqs[0].0);
        assert!(dir_reqs[1].0.contains("server=matrix.org"), "second request path: {}", dir_reqs[1].0);
        assert!(dir_reqs[1].1.contains("\"since\":\"page-2\""), "second request body: {}", dir_reqs[1].1);
    }
}
