use crate::moderation::{self, MemberModeration, ReportTarget};
use anyhow::{anyhow, bail, Result};
use bitflags::bitflags;
use mime::Mime;
use clap::Parser;
use eyeball::Subscriber;
use eyeball_im::VectorDiff;
use futures_util::{future::{Abortable, join_all}, pin_mut, stream, StreamExt};
use imbl::Vector;
use makepad_widgets::{error, image_cache::image_size_by_data, log, warning, Cx, SignalToUI, WidgetUid};
use matrix_sdk_base::crypto::{DecryptionSettings, TrustRequirement};
use matrix_sdk::{
    authentication::oauth::error::OAuthDiscoveryError, config::RequestConfig, encryption::{identities::Device, EncryptionSettings}, event_handler::EventHandlerDropGuard, media::MediaRequestParameters, room::{edit::EditedContent, reply::Reply, IncludeRelations, Receipts, RelationsOptions}, ruma::{
        api::{Direction, client::{authenticated_media::get_media_preview, discovery::get_authorization_server_metadata::v1::{AccountManagementAction, AccountManagementActionData}, profile::{AvatarUrl, DisplayName}, receipt::create_receipt::v3::ReceiptType}, error::{ErrorKind, RetryAfter}}, events::{
            receipt::{ReceiptThread, ReceiptType as ReceiptEventType},
            relation::RelationType,
            room::{
                encrypted::Relation as EncryptedRelation, message::{MessageType, Relation, RoomMessageEventContent, TextMessageEventContent}, power_levels::RoomPowerLevels, redaction::SyncRoomRedactionEvent, MediaSource
            }, AnyMessageLikeEventContent, AnySyncMessageLikeEvent, AnySyncTimelineEvent, MessageLikeEventType, StateEventType
        }, EventId, MatrixToUri, MatrixUri, MilliSecondsSinceUnixEpoch, OwnedEventId, OwnedMxcUri, OwnedRoomId, OwnedTransactionId, OwnedUserId, RoomOrAliasId, TransactionId, UserId, uint
    }, send_queue::{LocalEcho, LocalEchoContent, RoomSendQueueUpdate, SendQueueUpdate}, sliding_sync::VersionBuilder, Client, OwnedServerName, Room, RoomDisplayName, RoomMemberships, RoomState, SessionChange, SuccessorRoom
};
#[cfg(not(target_os = "ios"))]
use matrix_sdk::Error;
use matrix_sdk::event_cache::RedecryptorReport;
use matrix_sdk_ui::{
    RoomListService, Timeline, encryption_sync_service, room_list_service::{RoomListItem, RoomListLoadingState, SyncIndicator, filters}, sync_service::{self, SyncService}, timeline::{AttachmentSource, EventSendState, LatestEventValue, RedactError, RoomExt, TimelineDetails, TimelineEventItemId, TimelineFocus, TimelineItem, TimelineItemContent, TimelineReadReceiptTracking, default_event_filter}
};
#[cfg(not(any(target_os = "ios", target_env = "ohos")))]
use robius_open::Uri;
use ruma::{OwnedRoomAliasId, OwnedRoomOrAliasId, RoomId, events::tag::Tags};
use tokio::{
    runtime::Handle,
    sync::{broadcast, mpsc::{Sender, UnboundedReceiver, UnboundedSender}, watch, Notify, Semaphore}, task::JoinHandle, time::{Instant, error::Elapsed},
};
#[cfg(target_os = "ios")]
use url::Url;
use std::{borrow::Cow, cmp::{max, min}, future::Future, hash::BuildHasherDefault, iter::Peekable, ops::{Deref, DerefMut}, path::{Path, PathBuf}, sync::{Arc, LazyLock, Mutex, atomic::{AtomicBool, Ordering}}, time::{Duration, SystemTime}};
use std::io;
use hashbrown::{HashMap, HashSet};
use rustc_hash::FxHasher;
use crate::{
    app::AppStateAction, app_data_dir, cache_dir, avatar_cache::AvatarUpdate, event_preview::{BeforeText, TextPreview, text_preview_of_raw_timeline_event}, home::{
        add_room::KnockResultAction, invite_screen::{JoinRoomResultAction, LeaveRoomResultAction}, link_preview::LinkPreviewData, room_screen::{InviteResultAction, TimelineUpdate, index_of_event}, rooms_list::{self, InvitedRoomInfo, InviterInfo, JoinedRoomInfo, LatestEventPreview, RoomsListUpdate, enqueue_rooms_list_update}, rooms_list_header::RoomsListHeaderAction, send_status_indicator::{stringify_send_error, upload_percent}, tombstone_footer::SuccessorRoomDetails
    }, login::login_screen::LoginAction, logout::{logout_confirm_modal::LogoutAction, logout_state_machine::{LogoutConfig, is_logout_in_progress}}, media_cache::MediaCacheEntryRef, persistence::{self, ClientSessionPersisted, load_app_state}, profile::{
        user_profile::UserProfile,
        user_profile_cache::{UserProfileUpdate, enqueue_user_profile_update},
    }, room::{FetchedRoomAvatar, FetchedRoomPreview, RoomAvatarMember, RoomPreviewAction, room_avatar_members}, room_preview_cache::{RoomPreviewUpdate, enqueue_room_preview_update}, settings::account_settings::AccountManagementUrl, shared::{
        attachment_download::{MediaDownloadResult, media_source_mxc}, avatar::AvatarState, file_upload_modal::{AttachmentUpload, FileUploadAttemptId, FileUploadMetadata}, jump_to_bottom_button::UnreadMessageCount, mention_popup::{MentionItem, RoomMentionCandidate}, mentionable_text_input::MentionMatches, popup_list::{PopupKind, enqueue_popup_notification}
    }, space_service_sync::space_service_loop, utils::{self, AVATAR_THUMBNAIL_FORMAT, MatchQuality, RoomNameId, VecDiff, alias_localpart, avatar_from_room_name}, verification::{add_verification_event_handlers_and_sync_client, handle_user_identities_subscriber}
};

#[derive(Parser, Default)]
struct Cli {
    /// The user ID to login with.
    #[clap(value_parser)]
    user_id: String,

    /// The password that should be used for the login.
    #[clap(value_parser)]
    password: String,

    /// The homeserver to connect to.
    #[clap(value_parser)]
    homeserver: Option<String>,

    /// Set the proxy that should be used for the connection.
    #[clap(short, long)]
    proxy: Option<String>,

    /// Force login screen.
    #[clap(short, long, action)]
    login_screen: bool,

    /// Enable verbose logging output.
    #[clap(short, long, action)]
    verbose: bool,
}

impl std::fmt::Debug for Cli {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cli")
            .field("user_id", &self.user_id)
            .field("password", &"<REDACTED>")
            .field("homeserver", &self.homeserver)
            .field("proxy", &self.proxy)
            .field("login_screen", &self.login_screen)
            .field("verbose", &self.verbose)
            .finish()
    }
}

impl From<LoginByPassword> for Cli {
    fn from(login: LoginByPassword) -> Self {
        Self {
            user_id: login.user_id,
            password: login.password,
            homeserver: login.homeserver,
            proxy: None,
            login_screen: false,
            verbose: false,
        }
    }
}


/// Deterministically derives a 32-byte SQLite store key from the high-entropy
/// generated passphrase stored in the OS keychain. Using HKDF-SHA256 via
/// `SqliteStoreConfig::key` avoids 800,000 serial PBKDF2-HMAC-SHA256 iterations
/// across the 4 SDK databases on every launch and account switch.
pub(crate) fn derive_store_key(passphrase: &str) -> zeroize::Zeroizing<[u8; 32]> {
    zeroize::Zeroizing::new(blake3::derive_key(
        "hagency-desktop matrix sqlite store key v1",
        passphrase.as_bytes(),
    ))
}

/// One-time atomic migration of existing PBKDF2-wrapped `kv.cipher` rows across
/// the 4 Matrix SDK SQLite databases to HKDF-SHA256 keyed by [`derive_store_key`].
/// Returns `true` when the store is ready to open with `SqliteStoreConfig::key`,
/// or `false` if an existing PBKDF2 database could not be migrated (caller falls
/// back losslessly to `SqliteStoreConfig::passphrase`).
pub(crate) fn migrate_store_ciphers_to_hkdf(
    db_path: &Path,
    cache_path: Option<&Path>,
    passphrase: &str,
) -> bool {
    use matrix_sdk_store_encryption::StoreCipher;
    use rusqlite::{Connection, OpenFlags, OptionalExtension};

    #[derive(serde::Deserialize)]
    struct CipherHeader {
        kdf_info: KdfInfo,
        #[allow(dead_code)]
        ciphertext_info: serde::de::IgnoredAny,
    }
    #[derive(serde::Deserialize)]
    enum KdfInfo {
        HkdfSha256,
        Pbkdf2ToChaCha20Poly1305 {
            rounds: u32,
            #[allow(dead_code)]
            kdf_salt: [u8; 32],
        },
    }

    // Canonicalize the parent directories before opening with `SQLITE_OPEN_NOFOLLOW`:
    // SQLite's `sqlite3OsFullPathname` flags any symlinked ancestor component
    // (such as `/tmp` -> `/private/tmp` on macOS or a symlinked `$HOME`) as
    // `SQLITE_CANTOPEN_SYMLINK` when `SQLITE_OPEN_NOFOLLOW` is set. Resolving the
    // parent directory keeps `SQLITE_OPEN_NOFOLLOW` guarding the database file itself.
    let db_dir = std::fs::canonicalize(db_path).unwrap_or_else(|_| db_path.to_path_buf());
    let cache_dir = cache_path
        .map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()))
        .unwrap_or_else(|| db_dir.clone());
    let targets = [
        db_dir.join("matrix-sdk-crypto.sqlite3"),
        db_dir.join("matrix-sdk-state.sqlite3"),
        cache_dir.join("matrix-sdk-event-cache.sqlite3"),
        cache_dir.join("matrix-sdk-media.sqlite3"),
    ];
    let raw_key = derive_store_key(passphrase);
    let mut pending = Vec::new();
    let mut saw_hkdf = false;

    for db_file in targets {
        let Ok(meta) = std::fs::symlink_metadata(&db_file) else { continue };
        if !meta.is_file() || meta.file_type().is_symlink() {
            continue;
        }
        let conn = match Connection::open_with_flags(
            &db_file,
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        ) {
            Ok(conn) => conn,
            Err(err) => {
                warning!(
                    "Could not inspect SQLite store cipher at {}: {err}",
                    db_file.display()
                );
                return saw_hkdf;
            }
        };
        let _ = conn.busy_timeout(Duration::from_secs(5));
        let Ok(Some(encoded)) = conn
            .query_row("SELECT value FROM kv WHERE key = 'cipher'", [], |row| {
                row.get::<_, Vec<u8>>(0)
            })
            .optional()
        else {
            continue;
        };
        let Ok(header) = rmp_serde::from_slice::<CipherHeader>(&encoded)
            .or_else(|_| serde_json::from_slice::<CipherHeader>(&encoded))
        else {
            return saw_hkdf;
        };
        match header.kdf_info {
            KdfInfo::HkdfSha256 => {
                saw_hkdf = true;
            }
            KdfInfo::Pbkdf2ToChaCha20Poly1305 { rounds, .. }
                if (1..=1_000_000).contains(&rounds) =>
            {
                let Ok(cipher) = StoreCipher::import(passphrase, &encoded) else {
                    return saw_hkdf;
                };
                let Ok(rewrapped) = cipher.export_with_key(raw_key.as_slice()) else {
                    return saw_hkdf;
                };
                if StoreCipher::import_with_key(raw_key.as_slice(), &rewrapped).is_err() {
                    return saw_hkdf;
                }
                pending.push((db_file, rewrapped));
            }
            _ => return saw_hkdf,
        }
    }

    for (db_file, rewrapped) in pending {
        let Ok(mut conn) = Connection::open_with_flags(
            &db_file,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        ) else {
            return saw_hkdf;
        };
        let _ = conn.busy_timeout(Duration::from_secs(5));
        let Ok(tx) = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate) else {
            return saw_hkdf;
        };
        if tx
            .execute(
                "UPDATE kv SET value = ? WHERE key = 'cipher'",
                [rewrapped.as_slice()],
            )
            .is_err()
            || tx.commit().is_err()
        {
            return saw_hkdf;
        }
        saw_hkdf = true;
    }

    true
}

/// Shared SQLite store config for both `build_client` and `restore_session`,
/// so both code paths can't drift.
pub fn build_sqlite_store_config(
    db_path: &Path,
    passphrase: &str,
) -> matrix_sdk::SqliteStoreConfig {
    build_sqlite_store_config_with_cache(db_path, None, passphrase)
}

fn build_sqlite_store_config_from_migration(
    db_path: &Path,
    passphrase: &str,
    migrated_to_hkdf: bool,
) -> matrix_sdk::SqliteStoreConfig {
    #[cfg(any(target_os = "ios", target_os = "android", target_env = "ohos"))]
    let config = matrix_sdk::SqliteStoreConfig::with_low_memory_config(db_path);
    #[cfg(not(any(target_os = "ios", target_os = "android", target_env = "ohos")))]
    let config = matrix_sdk::SqliteStoreConfig::new(db_path)
        .cache_size(8 * 1024 * 1024)
        .journal_size_limit(16 * 1024 * 1024);

    if migrated_to_hkdf {
        let key = derive_store_key(passphrase);
        config.key(Some(&*key))
    } else {
        config.passphrase(Some(passphrase))
    }
}

fn build_sqlite_store_config_with_cache(
    db_path: &Path,
    cache_path: Option<&Path>,
    passphrase: &str,
) -> matrix_sdk::SqliteStoreConfig {
    let migrated = migrate_store_ciphers_to_hkdf(db_path, cache_path, passphrase);
    build_sqlite_store_config_from_migration(db_path, passphrase, migrated)
}

fn assemble_client_builder(
    store_config: matrix_sdk::SqliteStoreConfig,
    cache_path: Option<PathBuf>,
) -> matrix_sdk::ClientBuilder {
    let builder = Client::builder()
        .sqlite_store_with_config_and_cache_path(store_config, cache_path)
        .with_event_cache(true)
        .with_threading_support(matrix_sdk::ThreadingSupport::Enabled {
            with_subscriptions: true,
        })
        .with_decryption_settings(DecryptionSettings {
            sender_device_trust_requirement: TrustRequirement::Untrusted,
        })
        .with_encryption_settings(default_encryption_settings())
        .with_enable_share_history_on_invite(true)
        .handle_refresh_tokens()
        // Use a 60 second timeout for all requests to the homeserver.
        // Yes, this is a long timeout, but the standard matrix homeserver is often very slow.
        .request_config(RequestConfig::new().timeout(std::time::Duration::from_secs(60)));

    use_android_tls_roots(builder)
}

/// Desktop timelines and embedded Matrix tools require the event cache, which
/// `base_client_builder` explicitly enables for login and session restoration.
pub(crate) fn event_cache(client: &Client) -> &matrix_sdk::event_cache::EventCache {
    client.event_cache().expect("Desktop enables the event cache")
}

/// Fix the SDK to use standard webpki TLS root certificates on Android and OpenHarmony.
///
/// This is necessary because of: <https://github.com/matrix-org/matrix-rust-sdk/pull/6645>.
pub(crate) fn use_android_tls_roots(builder: matrix_sdk::ClientBuilder) -> matrix_sdk::ClientBuilder {
    #[cfg(any(target_os = "android", target_env = "ohos"))]
    let builder = {
        builder
            .disable_built_in_root_certificates()
            .add_root_certificates(crate::http::android_root_certificates())
    };
    builder
}

/// Default `EncryptionSettings` for Desktop clients.
///
/// Cross-signing must not auto-bootstrap inside the SDK's pre-sync login task: before this
/// device's own `/keys/upload` has landed on the server (`account.shared() == false`),
/// `matrix-sdk` signs `device_keys` with the newly generated `self_signing_key` and sends
/// `/keys/upload` ahead of `/keys/device_signing/upload`. Homeservers that validate extra
/// signatures on `/keys/upload` against already-uploaded signing keys (such as Palpo) reject
/// `/keys/upload` with HTTP 400 ("Unknown signing key in uploaded device keys."), permanently
/// blocking device and one-time key upload. Cross-signing is bootstrapped after the device's own
/// keys are confirmed on the server (see [`bootstrap_cross_signing_if_device_uploaded`]).
pub(crate) fn default_encryption_settings() -> EncryptionSettings {
    EncryptionSettings {
        auto_enable_cross_signing: false,
        backup_download_strategy: matrix_sdk::encryption::BackupDownloadStrategy::AfterDecryptionFailure,
        auto_enable_backups: true,
    }
}

/// Creates and returns a `ClientBuilder` configured with every setting Rinx needs.
pub(crate) fn base_client_builder(db_path: &Path, passphrase: &str) -> matrix_sdk::ClientBuilder {
    // Store event and media cache content in the platform's intended cache dir.
    let cache_path = db_path.file_name().map(|name| cache_dir().join(name));
    let store_config =
        build_sqlite_store_config_with_cache(db_path, cache_path.as_deref(), passphrase);
    assemble_client_builder(store_config, cache_path)
}

/// Async variant of [`base_client_builder`] that offloads synchronous SQLite
/// PBKDF2→HKDF cipher migration onto Tokio's blocking pool so the 4-thread
/// async runtime is never blocked during login or store reopening.
pub(crate) async fn base_client_builder_async(
    db_path: &Path,
    passphrase: &str,
) -> matrix_sdk::ClientBuilder {
    let cache_path = db_path.file_name().map(|name| cache_dir().join(name));
    let db_owned = db_path.to_path_buf();
    let cache_owned = cache_path.clone();
    let pass_owned = zeroize::Zeroizing::new(passphrase.to_owned());
    let migrated = tokio::task::spawn_blocking(move || {
        migrate_store_ciphers_to_hkdf(&db_owned, cache_owned.as_deref(), &pass_owned)
    })
    .await
    .unwrap_or(false);
    let store_config = build_sqlite_store_config_from_migration(db_path, passphrase, migrated);
    assemble_client_builder(store_config, cache_path)
}

/// Build a new client.
#[allow(clippy::result_large_err)]
async fn build_client(
    cli: &Cli,
    data_dir: &Path,
) -> Result<(Client, ClientSessionPersisted)> {
    // Generate a unique subfolder name for the client database,
    // which allows multiple clients to run simultaneously.
    let now = chrono::Local::now();
    let db_subfolder_name: String = format!("db_{}", now.format("%F_%H_%M_%S_%f"));
    let db_path = data_dir.join(&db_subfolder_name);
    log!("Building new client with db at: {}", db_path.display());

    let fresh = persistence::credential_state::create_fresh_database(db_path.clone()).await?;

    // Generate a random passphrase.
    let passphrase: String = {
        use rand::{Rng, thread_rng};
        thread_rng()
            .sample_iter(rand::distributions::Alphanumeric)
            .take(32)
            .map(char::from)
            .collect()
    };

    let homeserver_url = crate::login::homeserver::login_server(&cli.user_id, cli.homeserver.as_deref())?;

    let mut builder = base_client_builder_async(&db_path, &passphrase)
        .await
        .server_name_or_homeserver_url(homeserver_url)
        // The sliding sync proxy has now been deprecated in favor of native sliding sync.
        .sliding_sync_version_builder(VersionBuilder::DiscoverNative);

    if let Some(proxy) = cli.proxy.as_ref() {
        builder = builder.proxy(proxy.clone());
    }

    let client = builder.build().await?;
    let homeserver_url =  client.homeserver().to_string();
    let metadata = ClientSessionPersisted {
        homeserver: homeserver_url,
        db_path: PathBuf::from(db_subfolder_name),
        passphrase,
    };
    persistence::credential_state::register_fresh_client(&client, metadata.clone(), fresh).await?;
    Ok((client, metadata))
}

async fn prepare_oauth_candidate(homeserver: &str) -> Result<(Client, ClientSessionPersisted)> {
    use rand::Rng;
    let metadata = ClientSessionPersisted {
        homeserver: homeserver.to_owned(),
        db_path: PathBuf::from(format!("db_{}_{:016x}", chrono::Local::now().format("%F_%H_%M_%S_%f"), rand::random::<u64>())),
        passphrase: rand::thread_rng().sample_iter(rand::distributions::Alphanumeric).take(32).map(char::from).collect(),
    };
    let builder = Client::builder()
        .homeserver_url(homeserver)
        .http_client(crate::http::login_client()?)
        .request_config(RequestConfig::new().timeout(Duration::from_secs(60)));
    let client = crate::login::homeserver::apply_cached_server_versions(builder, homeserver)
        .build()
        .await?;
    Ok((client, metadata))
}

/// Logs in to the given Matrix homeserver using the given username and password.
///
/// This function is used by the login screen to log in to the Matrix server.
///
/// Upon success, this function returns the logged-in client and an optional sync token.
async fn login(
    cli: &Cli,
    login_request: LoginRequest,
) -> Result<(Client, Option<String>)> {
    match login_request {
        LoginRequest::LoginByCli | LoginRequest::LoginByPassword(_) => {
            let cli = if let LoginRequest::LoginByPassword(login_by_password) = login_request {
                &Cli::from(login_by_password)
            } else {
                cli
            };
            // Reauthentication uses the same account's store and device so
            // password login does not throw away its E2EE keys.
            let destination = crate::login::homeserver::login_server(&cli.user_id, cli.homeserver.as_deref())?;
            // Ask how the server signs in before a device store or a credential
            // store entry exists: an attempt it refuses then leaves nothing behind.
            let mut discovery = Client::builder().server_name_or_homeserver_url(&destination)
                .request_config(RequestConfig::new().timeout(Duration::from_secs(60)));
            if let Some(proxy) = cli.proxy.as_ref() {
                discovery = discovery.proxy(proxy.clone());
            }
            let methods = crate::login::homeserver::login_methods(&discovery.build().await?).await?;
            if !methods.password {
                bail!("Hagency signs in through your browser; it does not accept a password, \
                    whether typed in or given on the command line. Start Hagency without a user name \
                    and password and choose Continue in browser.");
            }
            let existing_user = if !cli.user_id.starts_with('@') {
                crate::accounts::saved().into_iter().find(|account|
                    account.user_id.localpart() == cli.user_id
                    && account.homeserver.trim_end_matches('/') == destination.trim_end_matches('/')
                ).map(|account| account.user_id)
                .or_else(|| username_to_full_user_id(&cli.user_id, cli.homeserver.as_deref()))
            } else { username_to_full_user_id(&cli.user_id, cli.homeserver.as_deref()) };
            let existing = if let Some(user) = existing_user.as_ref() {
                let path = persistence::session_file_path(user);
                match persistence::credential_state::load(path.clone()).await {
                    Ok(stored) => {
                        if &stored.user_session.meta().user_id != user { bail!("Saved session belongs to another account"); }
                        if destination.trim_end_matches('/') != stored.client_session.homeserver.trim_end_matches('/') {
                            bail!("This identity is already saved on another server address. Choose it from Saved Accounts.");
                        }
                        Some(stored)
                    }
                    Err(error) if !path.exists() && error.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind()==std::io::ErrorKind::NotFound) => None,
                    Err(error) => return Err(error.into()),
                }
            } else { None };
            let (client, client_session) = if let Some(stored) = existing.as_ref() {
                let session = stored.client_session.clone();
                let db_path = persistence::existing_device_store(session.db_path.clone()).await?;
                let client = base_client_builder_async(&db_path, &session.passphrase)
                    .await
                    .homeserver_url(&session.homeserver)
                    .sliding_sync_version_builder(VersionBuilder::DiscoverNative)
                    .build().await?;
                persistence::credential_state::register_client(&client, session.clone()).await?;
                (client, session)
            } else { build_client(cli, app_data_dir()).await? };
            Cx::post_action(LoginAction::Status {
                title: "Authenticating".into(),
                status: format!("Logging in as {}...", cli.user_id),
            });
            let identifier = crate::login::homeserver::password_identifier(&cli.user_id)?;
            let auth = client.matrix_auth();
            let mut builder = auth.login_identifier(identifier, &cli.password);
            if let Some(stored) = existing.as_ref() { builder = builder.device_id(stored.user_session.meta().device_id.as_str()); }
            builder.initial_device_display_name("Rinx")
                .request_refresh_token()
                .send()
                .await?;
            if client.matrix_auth().logged_in() {
                if let Some(stored) = existing.as_ref() {
                    if client.user_id() != Some(&stored.user_session.meta().user_id) { bail!("Server returned a different account identity"); }
                }
                log!("Logged in successfully.");
                let status = format!("Logged in as {}.\n → Loading rooms...", cli.user_id);
                // enqueue_popup_notification(status.clone());
                enqueue_rooms_list_update(RoomsListUpdate::Status { status });
                persistence::save_session(&client, client_session).await?;
                Ok((client, None))
            } else {
                let err_msg = format!("Failed to login as {}", cli.user_id);
                enqueue_popup_notification(err_msg.clone(), PopupKind::Error, None);
                enqueue_rooms_list_update(RoomsListUpdate::Status { status: err_msg.clone() });
                bail!(err_msg);
            }
        }

        LoginRequest::LoginByOAuthSuccess(client, client_session, epoch) => {
            finish_oauth_login(client, client_session, epoch)
                .await
                .map_err(|error| {
                    if let Some(message) = crate::login::browser_credential_error_message(&error, true) {
                        error.context(message)
                    } else {
                        error
                    }
                })
        }

        LoginRequest::LoginBySSOSuccess(client, client_session) => {
            let user = client.user_id().ok_or_else(|| anyhow!("SSO did not return a Matrix identity"))?.to_owned();
            if persistence::session_file_path(&user).exists() {
                let saved = persistence::restore_session(Some(user.clone())).await?;
                // Valid existing SSO login: retain its device and encrypted history.
                match saved.0.whoami().await {
                    Ok(_) => {
                        let _ = tokio::time::timeout(Duration::from_secs(5), client.matrix_auth().logout()).await;
                        return Ok(saved);
                    }
                    Err(error) if matches!(error.client_api_error_kind(), Some(matrix_sdk::ruma::api::error::ErrorKind::UnknownToken { .. } | matrix_sdk::ruma::api::error::ErrorKind::MissingToken)) => {},
                    Err(error) => return Err(error.into()),
                }
                // Preserve the old encryption database for recovery when SSO
                // necessarily issued a new device after token expiry.
                let old = persistence::credential_state::load(persistence::session_file_path(&user)).await?;
                crate::accounts::retain_database(app_data_dir(), &user, old.client_session).await?;
            }
            persistence::save_session(&client, client_session).await?;
            Ok((client, None))
        }
    }
}


fn missing_local_credential(error: &anyhow::Error) -> bool {
    use hagency_store::credential_vault::Error;
    error.downcast_ref::<Error>() == Some(&Error::Missing)
}

/// Complete only a newly authorized OAuth candidate, never a restored grant.
pub(crate) async fn finish_oauth_login(
    client: Client,
    mut client_session: ClientSessionPersisted,
    epoch: u64,
) -> Result<(Client, Option<String>)> {
    let mut history_unavailable = false;
    #[cfg(windows)]
    let mut permissions_archived = false;
    let save_error = crate::i18n::tr(
        "Your identity was verified, but this device could not save your sign-in. Check local storage and try signing in again.",
    );
    let saved = async {
        if epoch != crate::account_session::epoch() {
            bail!("Matrix account changed during sign-in");
        }
        if client.oauth().full_session().is_none() {
            bail!("OAuth did not install an SDK session");
        }
        let user = client
            .user_id()
            .ok_or_else(|| anyhow!("OAuth has no Matrix identity"))?;
        #[cfg(windows)]
        {
            permissions_archived = persistence::credential_state::recover_verified_account(&client, epoch).await?;
            history_unavailable |= permissions_archived;
        }
        let path = persistence::session_file_path(user);
        if path.try_exists()? {
            match persistence::credential_state::existing_database(path).await {
                Ok(old) => {
                    if epoch != crate::account_session::epoch() {
                        bail!("Matrix account changed during sign-in");
                    }
                    if old.client_session.homeserver.trim_end_matches('/')
                        != client.homeserver().as_str().trim_end_matches('/')
                    {
                        bail!("This Matrix identity is saved with another homeserver origin");
                    }
                    if old.identity.device
                        != client
                            .device_id()
                            .ok_or_else(|| anyhow!("OAuth has no device"))?
                            .as_str()
                    {
                        crate::accounts::retain_database(app_data_dir(), user, old.client_session)
                            .await?;
                    }
                }
                Err(error) if missing_local_credential(&error) => {
                    persistence::credential_state::archive_missing_session(
                        user.to_owned(),
                        client.homeserver().to_string(),
                        client_session.db_path.clone(),
                        epoch,
                    )
                    .await?;
                    history_unavailable = true;
                }
                Err(error) => return Err(error),
            }
        }
        if epoch != crate::account_session::epoch() {
            bail!("Matrix account changed during sign-in");
        }
        {
            let (retained, unavailable) =
                persistence::credential_state::retained_session(&client).await?;
            if let Some(retained) = retained {
                client_session = retained;
            }
            history_unavailable |= unavailable;
        }
        persistence::save_oauth_session(&client, client_session, epoch)
            .await
            .map_err(|error| error.context(save_error))
    }
    .await;
    if let Err(error) = saved {
        if persistence::credential_state::has_owner(&client) {
            let _ = persistence::credential_state::retire_candidate(&client).await;
        } else {
            let _ = tokio::time::timeout(
                Duration::from_secs(8),
                crate::login::homeserver::logout_sdk(&client),
            )
            .await;
        }
        return Err(error);
    }
    let client = if persistence::credential_state::needs_handoff(&client)? {
        persistence::credential_state::handoff_client(&client)
            .await
            .map_err(|error| error.context(save_error))?
    } else {
        client
    };
    crate::hagency::backend::Service::record_explicit_oauth_signin(&client, epoch);
    OAUTH_REAUTH.lock().unwrap().take();
    if history_unavailable {
        let message = crate::i18n::tr("Signed in. Older chats on this device have been preserved, but their local key is missing. You can continue using Hagency.");
        #[cfg(windows)]
        let message = if permissions_archived {
            crate::i18n::tr("Signed in. Some older chats could not be restored. Their local data has been preserved.")
        } else { message };
        crate::shared::popup_list::enqueue_scoped_popup_notification(
            epoch, message.into(),
            PopupKind::Info, Some(10.0),
        );
    }
    Ok((client, None))
}

/// Which direction to paginate in.
///
/// * `Forwards` will retrieve later events (towards the end of the timeline),
///   which only works if the timeline is *focused* on a specific event.
/// * `Backwards`: the more typical choice, in which earlier events are retrieved
///   (towards the start of the timeline), which works in  both live mode and focused mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaginationDirection {
    Forwards,
    Backwards,
}
impl std::fmt::Display for PaginationDirection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Forwards => write!(f, "forwards"),
            Self::Backwards => write!(f, "backwards"),
        }
    }
}

/// The function signature for the callback that gets invoked when media is fetched.
pub type OnMediaFetchedFn = fn(
    &MediaCacheEntryRef,
    MediaRequestParameters,
    matrix_sdk::Result<Vec<u8>>,
    Option<crate::timeline_updates::Sender>,
    crate::media_cache::MediaFetchScope,
);

/// Error types for URL preview operations.
#[derive(Debug)]
pub enum UrlPreviewError {
    /// The Matrix client was not available.
    ClientNotAvailable,
    /// The request to the homeserver failed.
    Request(matrix_sdk::HttpError),
    /// Parsing the preview JSON failed.
    Json(serde_json::Error),
}

impl std::fmt::Display for UrlPreviewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UrlPreviewError::ClientNotAvailable => write!(f, "Matrix client not available"),
            UrlPreviewError::Request(e) => write!(f, "HTTP request failed: {e}"),
            UrlPreviewError::Json(e) => write!(f, "JSON parsing failed: {e}"),
        }
    }
}

impl std::error::Error for UrlPreviewError {}

/// The function signature for the callback that gets invoked when link preview data is fetched.
pub type OnLinkPreviewFetchedFn = fn(
    Arc<Mutex<crate::home::link_preview::TimestampedCacheEntry>>,
    Result<LinkPreviewData, UrlPreviewError>,
    Option<crate::timeline_updates::Sender>,
);


/// Actions emitted in response to a [`MatrixRequest::GenerateMatrixLink`].
#[derive(Clone, Debug)]
pub enum MatrixLinkAction {
    MatrixToUri(MatrixToUri),
    MatrixUri(MatrixUri),
    Error(String),
}

/// Actions emitted when account data (e.g., avatar, display name) changes.
#[derive(Clone, Debug)]
pub enum AccountDataAction {
    /// The user's avatar was successfully updated or removed.
    AvatarChanged(Option<OwnedMxcUri>),
    /// Failed to update or remove the user's avatar.
    AvatarChangeFailed(String),
    /// The user's display name was successfully updated or removed.
    DisplayNameChanged(Option<String>),
    /// Failed to update the user's display name.
    DisplayNameChangeFailed(String),
    /// The user's profile as the server has it now, read again after one of the
    /// user's member events changed their avatar or name: a change made on another
    /// device (or this one; screens compare it with their own copy).
    /// See [`crate::profile::own_profile_watch`].
    ProfileChangedElsewhere {
        avatar_url: Option<OwnedMxcUri>,
        display_name: Option<String>,
    },
    /// Result of [`MatrixRequest::GetOwnDevice`], in a `Box` because `Device` is large.
    /// * `None` if not logged in or the crypto store isn't ready yet.
    OwnDeviceFetched(Option<Box<Device>>),
    /// Result of [`MatrixRequest::GetAccountManagementUrl`].
    AccountManagementUrlFetched(AccountManagementUrl),
}

/// An action broadcast when the account's list of blocked users changes.
///
/// Contains the new list, sorted by user ID.
#[derive(Clone, Debug)]
pub struct BlockedUsersUpdated(pub Vec<OwnedUserId>);

/// Actions emitted in response to a [`MatrixRequest::OpenOrCreateDirectMessage`].
#[derive(Debug)]
pub enum DirectMessageRoomAction {
    /// A direct message room already existed with the given user.
    FoundExisting {
        user_id: OwnedUserId,
        room_name_id: RoomNameId,
    },
    /// A direct message room didn't exist, and we didn't attempt to create a new one.
    DidNotExist {
        user_profile: UserProfile,
    },
    /// A direct message room didn't exist, but we successfully created a new one.
    NewlyCreated {
        user_profile: UserProfile,
        room_name_id: RoomNameId,
    },
    /// A direct message room didn't exist, and we failed to create a new one.
    FailedToCreate {
        user_profile: UserProfile,
        error: matrix_sdk::Error,
    },
}

/// Either a main room timeline or a thread-focused timeline.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TimelineKind {
    MainRoom {
        room_id: OwnedRoomId,
    },
    Thread {
        room_id: OwnedRoomId,
        thread_root_event_id: OwnedEventId,
    },
}
impl TimelineKind {
    pub fn room_id(&self) -> &OwnedRoomId {
        match self {
            TimelineKind::MainRoom { room_id } => room_id,
            TimelineKind::Thread { room_id, .. } => room_id,
        }
    }

    pub fn thread_root_event_id(&self) -> Option<&OwnedEventId> {
        match self {
            TimelineKind::MainRoom { .. } => None,
            TimelineKind::Thread { thread_root_event_id, .. } => Some(thread_root_event_id),
        }
    }

    /// What to call this timeline in messages shown to the user.
    pub fn desc(&self) -> &'static str {
        match self {
            TimelineKind::MainRoom { .. } => "room",
            TimelineKind::Thread { .. } => "thread",
        }
    }
}
impl std::fmt::Display for TimelineKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TimelineKind::MainRoom { room_id } => write!(f, "MainRoom({})", room_id),
            TimelineKind::Thread { room_id, thread_root_event_id } => {
                write!(f, "Thread({}, {})", room_id, thread_root_event_id)
            }
        }
    }
}

/// The desired response for a [`MatrixRequest::GetRoomPreview`].
#[derive(Clone, Debug)]
pub enum RoomPreviewResponseMode {
    /// Posts a [`RoomPreviewAction::Fetched`] action with the result.
    Action,
    /// Enqueues the result to be inserted into the [`crate::room_preview_cache`],
    /// if successful.
    RoomPreviewCache,
}

/// The timeline event filter: the SDK's default, web mini-app cards, plus (with the `agent_chat`
/// feature) the `com.agentchat.approval.*` msgtypes, which the default filter
/// would drop as unknown custom message types.
fn robrix_timeline_event_filter(
    event: &AnySyncTimelineEvent,
    rules: &matrix_sdk::ruma::room_version_rules::RoomVersionRules,
) -> bool {
    #[cfg(feature = "agent_chat")]
    if crate::agent_chat::is_approval_timeline_event(event) {
        return true;
    }
    crate::mini_app::is_timeline_event(event) || crate::forwarding::is_timeline_event(event) || default_event_filter(event, rules)
}

pub enum ComposerSendOutcome {
    Queued,
    Failed,
    /// Batch send failed after `usize` staged attachments had already been sent/queued;
    /// the composer should drop those already-sent attachments before offering draft restore.
    FailedAfterUploads(usize),
}

/// Wakes the UI even if the request is discarded before its worker runs.
pub struct ComposerSendCompletion {
    outcome: Option<tokio::sync::oneshot::Sender<ComposerSendOutcome>>,
    pub(crate) typing_id: Option<uuid::Uuid>,
}

impl ComposerSendCompletion {
    pub(crate) fn channel() -> (Self, tokio::sync::oneshot::Receiver<ComposerSendOutcome>) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        (Self {outcome: Some(tx), typing_id: None}, rx)
    }

    pub(crate) fn finish(mut self, outcome: ComposerSendOutcome) {
        if let Some(tx) = self.outcome.take() { let _ = tx.send(outcome); }
    }
}

impl Drop for ComposerSendCompletion {
    fn drop(&mut self) {
        if let Some(id) = self.typing_id.take() {
            Cx::post_action(crate::home::agent_typing::Queued {id, transaction: None});
        }
        drop(self.outcome.take());
        SignalToUI::set_ui_signal();
    }
}

/// Trailing text message queued sequentially after staged attachments in [`MatrixRequest::SendComposerBatch`].
pub struct TrailingTextMessage {
    pub routing: Option<serde_json::Map<String, serde_json::Value>>,
    pub message: RoomMessageEventContent,
    pub replied_to: Option<Reply>,
    #[cfg(feature = "tsp")]
    pub sign_with_tsp: bool,
}

/// The set of requests for async work that can be made to the worker thread.
#[allow(clippy::large_enum_variant)]
pub enum MatrixRequest {
    /// Request from the login screen to log in with the given credentials.
    Login(LoginRequest),
    ChangeAccount(Option<OwnedUserId>),
    Reauthenticate,
    ClearWorkerSession(tokio::sync::oneshot::Sender<()>),
    /// Request to paginate the older (or newer) events of a room or thread timeline.
    PaginateTimeline {
        timeline_kind: TimelineKind,
        /// The maximum number of timeline events to fetch in each pagination batch.
        num_events: u16,
        direction: PaginationDirection,
    },
    /// Request to edit the content of an event in the given room's timeline.
    EditMessage {
        timeline_kind: TimelineKind,
        timeline_event_item_id: TimelineEventItemId,
        edited_content: EditedContent,
    },
    /// Request to fetch the full details of the given event in the given room's timeline.
    FetchDetailsForEvent {
        timeline_kind: TimelineKind,
        event_id: OwnedEventId,
    },
    /// Request to fetch the latest thread-reply preview and latest reply count
    /// for the given thread root.
    FetchThreadSummaryDetails {
        timeline_kind: TimelineKind,
        thread_root_event_id: OwnedEventId,
        timeline_item_index: usize,
    },
    /// Request to fetch profile information for all members of a room.
    ///
    /// This can be *very* slow depending on the number of members in the room.
    ///
    /// Even though it operates on a room itself, this accepts a `TimelineKind`
    /// in order to be able to send the fetched room member list to a specific timeline UI.
    SyncRoomMemberList {
        timeline_kind: TimelineKind,
    },
    /// Request to create a thread timeline focused on the given thread root event in the given room.
    EnsureMainTimeline { room_id: OwnedRoomId },
    CreateThreadTimeline {
        room_id: OwnedRoomId,
        thread_root_event_id: OwnedEventId,
    },
    /// Request to stop a thread timeline's backend sync loop (e.g. for when its tab was closed).
    CloseThreadTimeline {
        room_id: OwnedRoomId,
        thread_root_event_id: OwnedEventId,
    },
    /// Request to knock on (request an invite to) the given room.
    Knock {
        room_or_alias_id: OwnedRoomOrAliasId,
        reason: Option<String>,
        #[doc(alias("via"))]
        server_names: Vec<OwnedServerName>,
    },
    /// Request to invite the given user to the given room.
    InviteUser {
        room_id: OwnedRoomId,
        user_id: OwnedUserId,
    },
    /// Request to join the given room.
    JoinRoom {
        room_id: OwnedRoomId,
    },
    /// Request to leave the given room.
    LeaveRoom {
        room_id: OwnedRoomId,
    },
    /// Request to turn on end-to-end encryption in the given room. Irreversible.
    EnableEncryption {
        room_id: OwnedRoomId,
    },
    /// Request to get the actual list of members in a room.
    ///
    /// This returns the list of members that can be displayed in the UI.
    ///
    /// Even though it operates on a room itself, this accepts a `TimelineKind`
    /// in order to be able to send the fetched room member list to a specific timeline UI.
    GetRoomMembers {
        timeline_kind: TimelineKind,
        memberships: RoomMemberships,
        /// * If `true` (not recommended), only the local cache will be accessed.
        /// * If `false` (recommended), details will be fetched from the server.
        local_only: bool,
    },
    /// Request to fetch the preview (basic info) for the given room,
    /// either one that is joined locally or one that is unknown.
    ///
    /// On completion, the result is dispatched according to `response_mode`:
    /// either as a [`RoomPreviewAction::Fetched`] action, or by enqueueing
    /// a cache update into the [`crate::room_preview_cache`].
    GetRoomPreview {
        room_or_alias_id: OwnedRoomOrAliasId,
        via: Vec<OwnedServerName>,
        response_mode: RoomPreviewResponseMode,
    },
    /// Request to fetch the full details (the room preview) of a tombstoned room.
    GetSuccessorRoomDetails {
        tombstoned_room_id: OwnedRoomId,
    },
    /// Request to create or open a direct message room with the given user.
    ///
    /// If there is no existing DM room with the given user, this will create a new DM room
    /// if `allow_create` is `true`; otherwise it will emit an action indicating that
    /// no DM room existed, upon which the UI will prompt the user to confirm that they want
    /// to proceed with creating a new DM room.
    #[doc(alias("dm"))]
    OpenOrCreateDirectMessage {
        user_profile: UserProfile,
        allow_create: bool,
    },
    /// Request to fetch profile information for the given user ID.
    GetUserProfile {
        user_id: OwnedUserId,
        /// * If `Some`, the user is known to be a member of a room, so this will
        ///   fetch the user's profile from that room's membership info.
        /// * If `None`, the user's profile info will be fetched from the server
        ///   in a room-agnostic manner, and no room membership info will be returned.
        room_id: Option<OwnedRoomId>,
        /// * If `true` (not recommended), only the local cache will be accessed.
        /// * If `false` (recommended), details will be fetched from the server.
        local_only: bool,
    },
    /// Request to fetch the number of unread messages in the given room.
    GetNumberUnreadMessages {
        timeline_kind: TimelineKind,
    },
    /// Request to set the unread flag for the given room.
    SetUnreadFlag {
        room_id: OwnedRoomId,
        /// If `true`, marks the room as unread.
        /// If `false`, marks the room as read.
        mark_as_unread: bool,
    },
    /// Request to mark the given room as fully read.
    ///
    /// This sends a read receipt for the latest-seen event,
    /// moves the fully-read marker to right after that event,
    /// and clears the unread flag for the given room.
    MarkRoomAsRead {
        room_id: OwnedRoomId,
        receipt_type: ReceiptType,
    },
    /// Request to set the favorite flag for the given room.
    SetIsFavorite {
        room_id: OwnedRoomId,
        is_favorite: bool,
    },
    /// Request to set the low priority flag for the given room.
    SetIsLowPriority {
        room_id: OwnedRoomId,
        is_low_priority: bool,
    },
    /// Apply explicit room push rules, or remove the override to use account defaults.
    SetRoomNotificationMode {
        room_id: OwnedRoomId,
        mode: Option<matrix_sdk::notification_settings::RoomNotificationMode>,
    },
    /// Request to gather diagnostic info about the given room's sync/cache state.
    GetRoomDiagnostics {
        room_id: OwnedRoomId,
    },
    /// Request to clear the event cache of all rooms, forcing a re-fetch from the homeserver.
    ClearEventCache,
    /// Request to generate a Matrix link (permalink) for a room or event.
    GenerateMatrixLink {
        /// The ID of the room to generate a link for.
        room_id: OwnedRoomId,
        /// * If `Some`, the link will point to this specific event within the room.
        /// * If `None`, the link will point to the room itself.
        event_id: Option<OwnedEventId>,
        /// * If `true`, the `matrix:` URI scheme will be used to create a [`MatrixUri`].
        /// * If `false` (default), the `https://matrix.to` scheme will be used to create a [`MatrixToUri`].
        use_matrix_scheme: bool,
        /// * If `true` (default is false), the link will include an action hint to join the room.
        join_on_click: bool,
    },
    /// Request to block or unblock a user.
    #[doc(alias("ignore", "unignore"))]
    BlockUser {
        user_id: OwnedUserId,
        /// Whether to block (`true`) or unblock (`false`) the user.
        block: bool,
    },
    /// Request to set or remove the avatar of the current user's account.
    SetAvatar {
        /// * If `Some`, the avatar will be set to the given MXC URI.
        /// * If `None`, the avatar will be removed.
        avatar_url: Option<OwnedMxcUri>,
    },
    /// Request to upload the given image file and set it as the current user's avatar.
    ///
    /// The result is delivered as either an [`AccountDataAction::AvatarChanged`] or
    /// [`AccountDataAction::AvatarChangeFailed`] action.
    UploadAvatar {
        file_data: FileUploadMetadata,
    },
    /// Request to set or remove the display name of the current user's account.
    SetDisplayName {
        /// * If `Some`, the display name will be set to the given value.
        /// * If `None`, the display name will be removed.
        new_display_name: Option<String>,
    },
    /// Request to fetch our own [`Device`].
    /// The response is delivered via [`AccountDataAction::OwnDeviceFetched`].
    GetOwnDevice,
    /// Request to fetch the URL of the homeserver's account management page.
    /// The response is delivered via [`AccountDataAction::AccountManagementUrlFetched`].
    GetAccountManagementUrl,
    /// Request to verify this device by sending an outgoing verification request
    /// to the user's other logged-in devices, which'll open the verification modal.
    RequestSelfVerification,
    AcknowledgeIdentityReset { user_id: OwnedUserId },
    SubscribeToIdentityResets { room_id: OwnedRoomId, subscribe: bool },
    /// Request to verify another user by sending them a verification request
    /// in our DM room with them, which'll open the verification modal.
    RequestUserVerification {
        user_id: OwnedUserId,
    },
    /// Request to find out whether we've verified the given user.
    /// The response is delivered via [`crate::profile::user_verification_cache::UserVerificationStatesUpdated`].
    GetUserVerificationState {
        user_id: OwnedUserId,
    },
    /// Request to fetch an Avatar image from the server.
    /// Upon completion of the async media request, the `on_fetched` function
    /// will be invoked with the content of an `AvatarUpdate`.
    FetchAvatar {
        mxc_uri: OwnedMxcUri,
        on_fetched: fn(AvatarUpdate),
    },
    /// Request to fetch or compute a room's avatar.
    /// Returns the result via [`RoomsListUpdate::UpdateRoomAvatar`].
    FetchRoomAvatar {
        room_name_id: RoomNameId,
    },
    /// Request to fetch media from the server.
    /// Upon completion of the async media request, the `on_fetched` function
    /// receives the destination, request, result, update sender and original
    /// account/SDK delivery scope.
    FetchMedia {
        media_request: MediaRequestParameters,
        on_fetched: OnMediaFetchedFn,
        destination: MediaCacheEntryRef,
        update_sender: Option<crate::timeline_updates::Sender>,
    },
    /// Send the user's own message `event_id` again as a new message that
    /// addresses the given Agents only. For a message that ended without a
    /// turn for them: a new message is taken in like any other, and the first
    /// one stays as it ended.
    SendAgainToAgents {
        room_id: OwnedRoomId,
        event_id: OwnedEventId,
        /// The thread the message was sent in, when it was.
        thread_root: Option<OwnedEventId>,
        agents: Vec<OwnedUserId>,
    },
    /// Request to send a message to the given room.
    SendMessage {
        /// Composer handoff ends when the SDK accepts the message or reports a failure.
        completion: Option<ComposerSendCompletion>,
        routing: Option<serde_json::Map<String, serde_json::Value>>,
        timeline_kind: TimelineKind,
        message: RoomMessageEventContent,
        replied_to: Option<Reply>,
        #[cfg(feature = "tsp")]
        sign_with_tsp: bool,
    },
    /// Request to send a file attachment to the given room.
    SendAttachment {
        upload_id: FileUploadAttemptId,
        upload: AttachmentUpload,
    },
    /// Sequentially sends staged composer attachments (awaiting `SentEvent` per upload)
    /// and then an optional trailing text message (preserving `@Agent` turn ordering).
    SendComposerBatch {
        completion: ComposerSendCompletion,
        timeline_kind: TimelineKind,
        uploads: Vec<(FileUploadAttemptId, AttachmentUpload)>,
        trailing_message: Option<TrailingTextMessage>,
    },
    /// Sends a notice to the given room that the current user is or is not typing.
    ///
    /// This request does not return a response or notify the UI thread, and
    /// furthermore, there is no need to send a follow-up request to stop typing
    /// (though you certainly can do so).
    SendTypingNotice {
        room_id: OwnedRoomId,
        typing: bool,
    },
    /// Spawn an async task to login to the given Matrix homeserver using the given SSO identity provider ID.
    ///
    /// While an SSO request is in flight, the login screen will temporarily prevent the user
    /// from submitting another redundant request, until this request has succeeded or failed.
    SpawnSSOServer { homeserver_url: String, provider_id: Option<String>, register: bool },
    RegisterAccount { homeserver_url: String, username: String, password: String, token: String },
    CancelSsoLogin,
    /// Subscribe to typing notices for the given room.
    ///
    /// This is only valid for the main room timeline, not for thread-focused timelines.
    ///
    /// This request does not immediately return a response or notify the UI thread,
    /// but it will send updates to the UI via the timeline's update sender.
    SubscribeToTypingNotices {
        room_id: OwnedRoomId,
        /// Whether to subscribe or unsubscribe.
        subscribe: bool,
    },
    /// Subscribe to changes in the read receipts of our own user.
    ///
    /// This is only valid for the main room timeline, not for thread-focused timelines.
    /// Updates are sent to the UI via the timeline's update sender.
    SubscribeToOwnUserReadReceiptsChanged {
        room_id: OwnedRoomId,
        /// Whether to subscribe or unsubscribe.
        subscribe: bool,
    },
    /// Subscribe to changes in the set of pinned events for the given room.
    ///
    /// This is only valid for the main room timeline, not for thread-focused timelines.
    SubscribeToPinnedEvents {
        room_id: OwnedRoomId,
        /// Whether to subscribe or unsubscribe.
        subscribe: bool,
    },
    /// Sends a read receipt for the given event to the given room or thread timeline.
    ReadReceipt {
        timeline_kind: TimelineKind,
        event_id: OwnedEventId,
        receipt_type: ReceiptType,
    },
    /// Requests the event ID of the given user's latest read receipt in this timeline.
    ///
    /// The response is delivered back to the main UI thread via [`TimelineUpdate::UserReadReceiptFetched`].
    GetUserReadReceipt {
        timeline_kind: TimelineKind,
        user_id: OwnedUserId,
    },
    /// Sends a request to obtain the power levels for this room.
    ///
    /// The response is delivered back to the main UI thread via [`TimelineUpdate::UserPowerLevels`].
    ///
    /// Also supports spaces, which have no timeline. All open room UIs are notified.
    GetRoomPowerLevels {
        room_id: OwnedRoomId,
    },
    /// Sends an agent-chat approval verdict (`com.agentchat.approval.verdict.v1`)
    /// in reply to a request shown in the owner's approval room.
    ///
    /// Before sending, this refreshes the bridge bot's device keys and rotates
    /// the room's outbound Megolm session, so a bridge device that registered
    /// after the session began can still decrypt the verdict.
    #[cfg(feature = "agent_chat")]
    SendAgentChatApprovalVerdict {
        claim: crate::agent_chat::approval_runtime::Claim,
        timeline_kind: TimelineKind,
        content: serde_json::Value,
        /// The bridge bot that sent the request (the verdict's intended reader).
        bridge_user_id: OwnedUserId,
        /// The request event this verdict answers.
        source_event_id: OwnedEventId,
    },
    SendPollResponse { room_id: OwnedRoomId, poll_event_id: OwnedEventId, selections: Vec<String> },
    EndPoll { room_id: OwnedRoomId, poll_event_id: OwnedEventId, text: String },
    /// Toggles the given reaction to the given event in the given room.
    ToggleReaction {
        timeline_kind: TimelineKind,
        timeline_event_id: TimelineEventItemId,
        reaction: String,
    },
    /// Redacts (deletes) the given event in the given room.
    #[doc(alias("delete"))]
    RedactMessage {
        timeline_kind: TimelineKind,
        timeline_event_id: TimelineEventItemId,
        reason: Option<String>,
    },
    /// Retries sending the given local echo of a message,
    /// typically one that previously failed to send.
    Report { target: ReportTarget, reason: Option<String> },
    ModerateMember { moderation: MemberModeration, reason: Option<String> },
    GetMemberAbilities {room_id: OwnedRoomId, user_id: OwnedUserId},
    RetrySend {
        timeline_kind: TimelineKind,
        timeline_event_id: TimelineEventItemId,
    },
    /// Pin or unpin the given event in the given room.
    #[doc(alias("unpin"))]
    PinEvent {
        timeline_kind: TimelineKind,
        event_id: OwnedEventId,
        pin: bool,
    },
    /// Request to fetch URL preview from the Matrix homeserver.
    GetUrlPreview {
        url: String,
        on_fetched: OnLinkPreviewFetchedFn,
        destination: Arc<Mutex<crate::home::link_preview::TimestampedCacheEntry>>,
        update_sender: Option<crate::timeline_updates::Sender>,
    },
    /// Request to download a media attachment/file.
    ///
    /// The given callback `on_download_result` is called from the backend
    /// matrix worker tokio task.
    /// If the given McxUri was already downloading, the request is rejected
    /// and `on_download_result` is called with `Cancelled`.
    DownloadMedia {
        media_source: MediaSource,
        filename: String,
        max_bytes: u64,
        on_download_result: Box<dyn FnOnce(MediaDownloadResult) + Send + 'static>,
    },
    /// Request to cancel an in-progress download.
    CancelDownload(OwnedMxcUri),
    /// Request to find all known rooms and spaces that match the `query` string.
    /// 
    /// Returns a list of matching rooms/spaces via [`MentionMatches`]
    GetMatchingRooms {
        query: String,
        request_id: u64,
        owner: WidgetUid,
    },
    /// MSC3030: Resolve the event closest to `ts` in `room_id` in direction `dir`
    /// via `GET /_matrix/client/v1/rooms/{roomId}/timestamp_to_event`, falling back
    /// to binary search over locally cached room events if the server does not
    /// implement MSC3030 (HTTP 404 / `M_UNRECOGNIZED`).
    ///
    /// Delivers [`JumpToTimestampResult`] via `Cx::post_action`.
    JumpToTimestamp {
        room_id: OwnedRoomId,
        ts: MilliSecondsSinceUnixEpoch,
        dir: matrix_sdk::ruma::api::Direction,
    },
    /// Matrix Presence: update the signed-in user's presence state and optional
    /// status message via `PUT /_matrix/client/v3/presence/{userId}/status`.
    ///
    /// Delivers [`PresenceAction`] via `Cx::post_action`.
    SetPresence {
        presence: matrix_sdk::ruma::presence::PresenceState,
        status_msg: Option<String>,
    },
    /// Matrix Presence: query a user's presence state via
    /// `GET /_matrix/client/v3/presence/{userId}/status`.
    ///
    /// Delivers [`PresenceAction`] via `Cx::post_action`.
    GetPresence {
        user_id: OwnedUserId,
    },
}

/// Action posted to the UI in response to [`MatrixRequest::JumpToTimestamp`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JumpToTimestampResult {
    pub room_id: OwnedRoomId,
    pub requested_ts: MilliSecondsSinceUnixEpoch,
    pub dir: matrix_sdk::ruma::api::Direction,
    pub result: Result<(OwnedEventId, MilliSecondsSinceUnixEpoch), String>,
}

/// Action posted to the UI in response to [`MatrixRequest::SetPresence`] or [`MatrixRequest::GetPresence`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PresenceAction {
    Updated {
        presence: matrix_sdk::ruma::presence::PresenceState,
        status_msg: Option<String>,
    },
    UpdateFailed(String),
    Fetched {
        user_id: OwnedUserId,
        presence: matrix_sdk::ruma::presence::PresenceState,
        status_msg: Option<String>,
        currently_active: Option<bool>,
        last_active_ago: Option<Duration>,
    },
    FetchFailed {
        user_id: OwnedUserId,
        error: String,
    },
}

fn is_msc3030_unsupported(err: &matrix_sdk::HttpError) -> bool {
    use matrix_sdk::ruma::api::error::ErrorKind;
    if matches!(
        err.client_api_error_kind(),
        Some(ErrorKind::Unrecognized | ErrorKind::NotFound)
    ) {
        return true;
    }
    err.as_client_api_error()
        .is_some_and(|api| api.status_code.as_u16() == 404)
}

/// Binary-searches sorted `(event_id, origin_server_ts_ms)` pairs to find the
/// event closest to `ts` in `dir` direction.
fn closest_event_for_timestamp(
    mut events: Vec<(OwnedEventId, u64)>,
    ts: u64,
    dir: matrix_sdk::ruma::api::Direction,
) -> Option<(OwnedEventId, MilliSecondsSinceUnixEpoch)> {
    if events.is_empty() {
        return None;
    }
    events.sort_unstable_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    let idx = match dir {
        matrix_sdk::ruma::api::Direction::Backward => {
            let count_le = events.partition_point(|(_, t)| *t <= ts);
            if count_le > 0 { count_le - 1 } else { 0 }
        }
        matrix_sdk::ruma::api::Direction::Forward => {
            let first_ge = events.partition_point(|(_, t)| *t < ts);
            if first_ge < events.len() { first_ge } else { events.len() - 1 }
        }
    };
    let (event_id, event_ts) = events.swap_remove(idx);
    Some((
        event_id,
        MilliSecondsSinceUnixEpoch(matrix_sdk::ruma::UInt::new_saturating(event_ts)),
    ))
}

async fn local_cached_room_timestamps(
    client: &Client,
    room_id: &RoomId,
) -> Vec<(OwnedEventId, u64)> {
    let mut by_id: HashMap<OwnedEventId, u64> = HashMap::new();
    let main_timeline = ALL_JOINED_ROOMS
        .lock()
        .unwrap()
        .get(room_id)
        .and_then(|jrd| jrd.main_timeline.as_ref().map(|tl| tl.timeline.clone()));
    if let Some(timeline) = main_timeline {
        let items = timeline.items().await;
        for item in items.iter() {
            if let Some(ev) = item.as_event()
                && let Some(event_id) = ev.event_id()
            {
                by_id.insert(event_id.to_owned(), u64::from(ev.timestamp().get()));
            }
        }
    }
    if let Some(ec) = client.event_cache()
        && let Ok((cache, _drop_handles)) = ec.room(room_id).await
        && let Ok(cached_events) = cache.events().await
    {
        #[derive(serde::Deserialize)]
        struct RawTsEnvelope<'a> {
            event_id: Option<std::borrow::Cow<'a, str>>,
            origin_server_ts: Option<u64>,
        }
        for ev in cached_events {
            if let Ok(parsed) = serde_json::from_str::<RawTsEnvelope<'_>>(ev.raw().json().get())
                && let (Some(id_str), Some(ts_ms)) = (parsed.event_id, parsed.origin_server_ts)
                && let Ok(event_id) = OwnedEventId::try_from(id_str.as_ref())
            {
                by_id.entry(event_id).or_insert(ts_ms);
            }
        }
    }
    by_id.into_iter().collect()
}

async fn resolve_event_by_timestamp(
    client: &Client,
    room_id: &OwnedRoomId,
    ts: MilliSecondsSinceUnixEpoch,
    dir: matrix_sdk::ruma::api::Direction,
) -> Result<(OwnedEventId, MilliSecondsSinceUnixEpoch), String> {
    let req = matrix_sdk::ruma::api::client::room::get_event_by_timestamp::v1::Request::new(
        room_id.clone(),
        ts,
        dir,
    );
    match client.send(req).await {
        Ok(resp) => Ok((resp.event_id, resp.origin_server_ts)),
        Err(err) if is_msc3030_unsupported(&err) => {
            let local_events = local_cached_room_timestamps(client, room_id).await;
            closest_event_for_timestamp(local_events, u64::from(ts.get()), dir).ok_or_else(|| {
                format!(
                    "Homeserver does not support MSC3030 timestamp lookup and no local events are cached for {room_id}: {err}"
                )
            })
        }
        Err(err) => Err(err.to_string()),
    }
}

async fn send_set_presence(
    client: &Client,
    presence: matrix_sdk::ruma::presence::PresenceState,
    status_msg: Option<String>,
) -> PresenceAction {
    let Some(user_id) = client.user_id().map(ToOwned::to_owned) else {
        return PresenceAction::UpdateFailed("No active Matrix user session".to_owned());
    };
    let mut req = matrix_sdk::ruma::api::client::presence::set_presence::v3::Request::new(
        user_id,
        presence.clone(),
    );
    req.status_msg = status_msg.clone();
    match client.send(req).await {
        Ok(_) => PresenceAction::Updated { presence, status_msg },
        Err(err) => PresenceAction::UpdateFailed(err.to_string()),
    }
}

async fn send_get_presence(client: &Client, user_id: OwnedUserId) -> PresenceAction {
    let req = matrix_sdk::ruma::api::client::presence::get_presence::v3::Request::new(
        user_id.clone(),
    );
    match client.send(req).await {
        Ok(resp) => PresenceAction::Fetched {
            user_id,
            presence: resp.presence,
            status_msg: resp.status_msg,
            currently_active: resp.currently_active,
            last_active_ago: resp.last_active_ago,
        },
        Err(err) => PresenceAction::FetchFailed {
            user_id,
            error: err.to_string(),
        },
    }
}

async fn next_typing<T: Clone>(receiver: &mut broadcast::Receiver<T>) -> Option<T> {
    loop {
        match receiver.recv().await {
            Ok(ids) => return Some(ids),
            Err(broadcast::error::RecvError::Lagged(_)) => continue,
            Err(broadcast::error::RecvError::Closed) => return None,
        }
    }
}

// Keep only the current typists. Renew the UI lease even on a cache hit and
// periodically recheck names during a continuous typing session.
#[derive(Default)]
struct TypingNames {
    ids: Vec<OwnedUserId>,
    names: Vec<String>,
    refreshed: Option<Instant>,
}
impl TypingNames {
    async fn resolve<F: std::future::Future<Output = String>>(&mut self, ids: Vec<OwnedUserId>, lookup: impl Fn(OwnedUserId) -> F) -> Vec<String> {
        // A server may reorder the same set. Preserve the first display
        // order until membership changes instead of restarting the label.
        let unchanged = self.ids == ids || (self.ids.len() == ids.len()
            && self.ids.iter().collect::<HashSet<_>>() == ids.iter().collect::<HashSet<_>>());
        if !unchanged || self.refreshed.is_none_or(|t| t.elapsed() >= Duration::from_secs(30)) {
            self.names = join_all(ids.iter().cloned().map(lookup)).await;
            self.ids = ids;
            self.refreshed = Some(Instant::now());
        }
        self.names.clone()
    }
}

#[test]
fn typing_lag_keeps_the_listener_and_repeated_sets_reuse_names() {
    backend_runtime().block_on(async {
        let (sender, mut receiver) = broadcast::channel(1);
        sender.send(1).unwrap();
        sender.send(2).unwrap();
        assert_eq!(next_typing(&mut receiver).await, Some(2));
        drop(sender);
        assert_eq!(next_typing(&mut receiver).await, None);
        let mut names = TypingNames::default();
        let calls = std::cell::Cell::new(0);
        let lookup = |id: OwnedUserId| { calls.set(calls.get()+1); std::future::ready(id.to_string()) };
        let mut ids = vec![ruma::owned_user_id!("@a:example.org"), ruma::owned_user_id!("@b:example.org")];
        for _ in 0..2 {
            assert_eq!(names.resolve(ids.clone(), lookup).await, ["@a:example.org", "@b:example.org"]);
            ids.reverse();
        }
        assert_eq!(calls.get(), 2);
        assert!(names.resolve(Vec::new(), lookup).await.is_empty());
        names.resolve(ids, lookup).await;
        assert_eq!(calls.get(), 4);
    });
}

/// Submits a request to the worker thread to be executed asynchronously.
pub fn submit_async_request(req: MatrixRequest) {
    if account_changing() && !matches!(req, MatrixRequest::ChangeAccount(_) | MatrixRequest::Reauthenticate | MatrixRequest::ClearWorkerSession(_) | MatrixRequest::CancelSsoLogin) { return; }
    if let Some(sender) = REQUEST_SENDER.lock().unwrap().as_ref() {
        // A picker, avatar crop or upload retry may outlive the session that
        // created it. Let the worker check the original epoch at dequeue time.
        let epoch = match &req {
            MatrixRequest::SendAttachment { upload, .. } => upload.file_data.epoch,
            MatrixRequest::UploadAvatar { file_data } => file_data.epoch,
            _ => crate::account_session::epoch(),
        };
        if sender.send((epoch, req)).is_err() {
            error!("Matrix worker is unavailable.");
            SignalToUI::set_ui_signal();
        }
    }
}

/// A media download in flight, tracked by MXC so duplicates are rejected and
/// the fetch can be cancelled.
struct ActiveDownload {
    /// Aborts the underlying fetch when [`MatrixRequest::CancelDownload`] arrives.
    abort_handle: futures_util::future::AbortHandle,
    /// Delivers the result to the requester. Whichever of the completion or
    /// cancellation path runs removes it from the map and calls it.
    on_download_result: Box<dyn FnOnce(MediaDownloadResult) + Send + 'static>,
}

/// Spawns a one-off async task on the backend Tokio runtime.
pub fn spawn_async_task<F>(future: F)
where
    F: Future<Output = ()> + Send + 'static,
{
    crate::account_session::spawn(future);
}

/// Details of a login request that get submitted within [`MatrixRequest::Login`].
pub enum LoginRequest{
    LoginByPassword(LoginByPassword),
    LoginBySSOSuccess(Client, ClientSessionPersisted),
    LoginByOAuthSuccess(Client, ClientSessionPersisted, u64),
    LoginByCli,

}
/// Information needed to log in to a Matrix homeserver.
pub struct LoginByPassword {
    pub user_id: String,
    pub password: String,
    pub homeserver: Option<String>,
}


/// The entry point for the worker task that runs Matrix-related operations.
///
/// All this task does is wait for [`MatrixRequests`] from the main UI thread
/// and then executes them within an async runtime context.
async fn matrix_worker_task(
    mut request_receiver: UnboundedReceiver<(u64, MatrixRequest)>,
    login_sender: Sender<LoginRequest>,
    account_sender: UnboundedSender<Option<OwnedUserId>>,
) -> Result<()> {
    log!("Started matrix_worker_task.");

    // The async tasks that are spawned to subscribe to changes in our own user's read receipts for each room.
    let mut subscribers_own_user_read_receipts: HashMap<OwnedRoomId, JoinHandle<()>> = HashMap::new();
    // The async tasks that are spawned to subscribe to changes in the pinned events for each room.
    let mut subscribers_pinned_events: HashMap<OwnedRoomId, JoinHandle<()>> = HashMap::new();
    // The async tasks spawned to handle media downloads, keyed by MxcUri.
    // Here we intentionally use a `std` Mutex, not async, since it's cheaper under no contention.
    let download_tasks: Arc<Mutex<HashMap<OwnedMxcUri, ActiveDownload>>> = Arc::new(Mutex::new(HashMap::new()));

    let mut sso_task: Option<JoinHandle<()>> = None;
    while let Some((epoch, request)) = request_receiver.recv().await {
        if epoch != crate::account_session::epoch() { continue; }
        match request {
            MatrixRequest::Reauthenticate => { let _ = account_sender.send(None); }
            MatrixRequest::ChangeAccount(target) => { OAUTH_REAUTH.lock().unwrap().take(); let _ = account_sender.send(target); }
            MatrixRequest::ClearWorkerSession(done) => {
                subscribers_own_user_read_receipts.clear();
                subscribers_pinned_events.clear();
                for (_, download) in download_tasks.lock().unwrap().drain() { download.abort_handle.abort(); }
                sso_task.take();
                let _ = done.send(());
            }
            MatrixRequest::Login(login_request) => {
                if get_client().is_some() || ACCOUNT_CHANGING.load(Ordering::Acquire) { continue; }
                if let Err(e) = login_sender.try_send(login_request) {
                    error!("Error sending login request to login_sender: {e:?}");
                    Cx::post_action(LoginAction::LoginFailure(String::from(
                        "BUG: failed to send login request to login worker task."
                    )));
                }
            }

            MatrixRequest::PaginateTimeline {timeline_kind, num_events, direction} => {
                // Spawn before resolving the timeline so slow cold-room hydration never
                // head-of-line blocks other Matrix requests.
                let _paginate_task = crate::account_session::spawn(async move {
                    let Some((timeline, sender)) = get_timeline_and_sender(&timeline_kind).await else {
                        log!("Skipping pagination request for unknown {timeline_kind}");
                        return;
                    };
                    log!("Starting {direction} pagination request for {timeline_kind}...");
                    if sender.send(TimelineUpdate::PaginationRunning(direction)).is_err() {
                        error!("Failed to send pagination status to UI for {timeline_kind}");
                    }
                    SignalToUI::set_ui_signal();

                    let res = if direction == PaginationDirection::Forwards {
                        timeline.paginate_forwards(num_events).await
                    } else {
                        timeline.paginate_backwards(num_events).await
                    };

                    match res {
                        Ok(fully_paginated) => {
                            log!("Completed {direction} pagination request for {timeline_kind}, hit {} of timeline? {}",
                                if direction == PaginationDirection::Forwards { "end" } else { "start" },
                                if fully_paginated { "yes" } else { "no" },
                            );
                            if sender.send(TimelineUpdate::PaginationIdle {
                                fully_paginated,
                                direction,
                            }).is_err() {
                                error!("Failed to send pagination result to UI for {timeline_kind}");
                            }
                            SignalToUI::set_ui_signal();
                        }
                        Err(error) => {
                            error!("Error sending {direction} pagination request for {timeline_kind}: {error:?}");
                            if sender.send(TimelineUpdate::PaginationError {
                                error,
                                direction,
                            }).is_err() {
                                error!("Failed to send pagination error to UI for {timeline_kind}");
                            }
                            SignalToUI::set_ui_signal();
                        }
                    }
                });
            }

            MatrixRequest::EditMessage { timeline_kind, timeline_event_item_id, edited_content } => {
                // Spawn before resolving the timeline so slow cold-room hydration never
                // head-of-line blocks other Matrix requests.
                let _edit_task = crate::account_session::spawn(async move {
                    let Some((timeline, sender)) = get_timeline_and_sender(&timeline_kind).await else {
                        log!("BUG: {timeline_kind} not found for edit request");
                        return;
                    };
                    log!("Sending request to edit message {timeline_event_item_id:?} in {timeline_kind}...");
                    let result = match crate::room_encryption::confirmed_state(timeline.room()).await {
                        Ok(_) => timeline.edit(&timeline_event_item_id, edited_content).await,
                        Err(error) => Err(error.into()),
                    };
                    match result {
                        Ok(_) => {
                            log!("Successfully edited message {timeline_event_item_id:?} in {timeline_kind}.");
                            // Re-enable the send queue after editing a message, since a prior failure
                            // may have disabled the room's send queue.
                            if matches!(timeline_event_item_id, TimelineEventItemId::TransactionId(_)) {
                                timeline.room().send_queue().set_enabled(true);
                            }
                        }
                        Err(ref e) => error!("Error editing message {timeline_event_item_id:?} in {timeline_kind}: {e:?}"),
                    }
                    if sender.send(TimelineUpdate::MessageEdited {
                        timeline_event_item_id,
                        result,
                    }).is_err() {
                        error!("Failed to send edit result to UI for {timeline_kind}");
                    }
                    SignalToUI::set_ui_signal();
                });
            }

            MatrixRequest::FetchDetailsForEvent { timeline_kind, event_id } => {
                let _fetch_task = crate::account_session::spawn(async move {
                    let Some((timeline, sender)) = get_timeline_and_sender(&timeline_kind).await else {
                        log!("BUG: {timeline_kind} not found for fetch details for event request");
                        return;
                    };
                    // log!("Sending request to fetch details for event {event_id} in {timeline_kind}...");
                    let result = timeline.fetch_details_for_event(&event_id).await;
                    match &result {
                        Ok(_) => {
                            // log!("Successfully fetched details for event {event_id} in {timeline_kind}.");
                        }
                        Err(_e) => {
                            // error!("Error fetching details for event {event_id} in {timeline_kind}: {_e:?}");
                        }
                    }
                    if sender.send(TimelineUpdate::EventDetailsFetched { event_id, result }).is_err() {
                        error!("Failed to send fetched event details to UI for {timeline_kind}");
                    }
                    SignalToUI::set_ui_signal();
                });
            }

            MatrixRequest::FetchThreadSummaryDetails {
                timeline_kind,
                thread_root_event_id,
                timeline_item_index,
            } => {
                let _fetch_task = crate::account_session::spawn(async move {
                    let Some((timeline, sender)) = get_timeline_and_sender(&timeline_kind).await else {
                        log!("BUG: {timeline_kind} not found for fetch thread summary details request");
                        return;
                    };
                    let (num_replies, latest_reply_event) = fetch_thread_summary_details(
                        timeline.room(),
                        &thread_root_event_id,
                    ).await;
                    let latest_reply_preview_text = match latest_reply_event.as_ref() {
                        Some(event) => text_preview_of_latest_thread_reply(timeline.room(), event).await,
                        None => None,
                    };

                    if sender.send(TimelineUpdate::ThreadSummaryDetailsFetched {
                        thread_root_event_id,
                        timeline_item_index,
                        num_replies,
                        latest_reply_preview_text,
                    }).is_err() {
                        error!("Failed to send fetched thread summary details to UI for {timeline_kind}");
                    }
                    SignalToUI::set_ui_signal();
                });
            }

            MatrixRequest::SyncRoomMemberList { timeline_kind } => {
                let _fetch_task = crate::account_session::spawn(async move {
                    let Some((timeline, sender)) = get_timeline_and_sender(&timeline_kind).await else {
                        log!("BUG: {timeline_kind} not found for sync members list request");
                        return;
                    };
                    log!("Sending sync room members request for {timeline_kind}...");
                    timeline.fetch_members().await;
                    let room = timeline.room();
                    spawn_fetch_room_avatar_inner(room.clone(), RoomNameId::from_room(room).await);
                    log!("Completed sync room members request for {timeline_kind}.");
                    if sender.send(TimelineUpdate::RoomMembersSynced).is_err() {
                        error!("Failed to send synced room members to UI for {timeline_kind}");
                    }
                    SignalToUI::set_ui_signal();
                });
            }

            MatrixRequest::EnsureMainTimeline { room_id } => {
                crate::account_session::spawn(async move { ensure_requested_main_timeline(&room_id).await; });
            }
            MatrixRequest::CreateThreadTimeline { room_id, thread_root_event_id } => {
                let requested_kind = TimelineKind::Thread { room_id: room_id.clone(), thread_root_event_id: thread_root_event_id.clone() };
                if !has_timeline_interest(&requested_kind) { continue; }
                let main_room_timeline = {
                    let mut all_joined_rooms = ALL_JOINED_ROOMS.lock().unwrap();
                    let Some(room_info) = all_joined_rooms.get_mut(&room_id) else {
                        error!("BUG: room info not found for create thread timeline request, room {room_id}");
                        continue;
                    };
                    if room_info.thread_timelines.contains_key(&thread_root_event_id) {
                        continue;
                    }
                    let newly_pending = room_info.pending_thread_timelines.insert(thread_root_event_id.clone());
                    if !newly_pending {
                        continue;
                    }
                    room_info.room.clone()
                };

                let _create_thread_timeline_task = crate::account_session::spawn(async move {
                    log!("Creating thread-focused timeline for room {room_id}, thread {thread_root_event_id}...");
                    let _creation = TIMELINE_CREATION.lock().await;
                    if !reserve_timeline_slot() {
                        if let Some(room) = ALL_JOINED_ROOMS.lock().unwrap().get_mut(&room_id) { room.pending_thread_timelines.remove(&thread_root_event_id); }
                        return;
                    }
                    let build_result = main_room_timeline
                        .timeline_builder()
                        .event_filter(robrix_timeline_event_filter)
                        .with_focus(TimelineFocus::Thread {
                            thread_id: thread_root_event_id.clone(),
                        })
                        .track_read_marker_and_receipts(TimelineReadReceiptTracking::AllEvents)
                        .build()
                        .await;

                    match build_result {
                        Ok(thread_timeline) => {
                            if !has_timeline_interest(&requested_kind) {
                                if let Some(room) = ALL_JOINED_ROOMS.lock().unwrap().get_mut(&room_id) { room.pending_thread_timelines.remove(&thread_root_event_id); }
                                return;
                            }
                            let mut all_joined_rooms = ALL_JOINED_ROOMS.lock().unwrap();
                            let Some(room_info) = all_joined_rooms.get_mut(&room_id) else {
                                return;
                            };
                            if !room_info.pending_thread_timelines.remove(&thread_root_event_id) {
                                log!("Thread-focused timeline for room {room_id}, thread {thread_root_event_id} was closed during creation; discarding it.");
                                return;
                            }
                            log!("Successfully created thread-focused timeline for room {room_id}, thread {thread_root_event_id}.");
                            let thread_timeline = Arc::new(thread_timeline);
                            let (timeline_update_sender, timeline_update_receiver) = crate::timeline_updates::channel();
                            let (request_sender, request_receiver) = watch::channel(TimelineRequest {
                                backwards_paginate: Vec::new(),
                                is_timeline_open: false,
                            });
                            let timeline_subscriber_handler_task = crate::account_session::spawn(
                                timeline_subscriber_handler(
                                    thread_timeline.clone(),
                                    timeline_update_sender.clone(),
                                    request_receiver,
                                    Some(thread_root_event_id.clone()),
                                )
                            );
                            let kind = TimelineKind::Thread { room_id: room_id.clone(), thread_root_event_id: thread_root_event_id.clone() };
                            if let Some(previous) = room_info.evicted_senders.remove(&kind) { previous.sender.forward_operations_to(&timeline_update_sender); }
                            room_info.thread_timelines.insert(
                                thread_root_event_id.clone(),
                                PerTimelineDetails {
                                    timeline: thread_timeline,
                                    request_sender: request_sender.clone(),
                                    last_used: timeline_clock(),
                                    created_at: std::time::Instant::now(),
                                    timeline_update_sender,
                                    timeline_singleton_endpoints: Some((
                                        timeline_update_receiver,
                                        request_sender,
                                    )),
                                    timeline_subscriber: TimelineSubscriber::Running(
                                        timeline_subscriber_handler_task,
                                    ),
                                },
                            );
                            Cx::post_action(TimelineEndpointsRecreated { room_id: room_id.clone() });
                            SignalToUI::set_ui_signal();
                        }
                        Err(error) => {
                            error!("Failed to create thread-focused timeline for room {room_id}, thread {thread_root_event_id}: {error}");
                            let mut all_joined_rooms = ALL_JOINED_ROOMS.lock().unwrap();
                            if let Some(room_info) = all_joined_rooms.get_mut(&room_id) {
                                room_info
                                    .pending_thread_timelines
                                    .remove(&thread_root_event_id);
                            }
                            enqueue_popup_notification(
                                format!("Failed to create thread-focused timeline. Please retry opening the thread again later.\n\nError: {error}"),
                                PopupKind::Error,
                                None,
                            );
                        }
                    }
                });
            }

            MatrixRequest::CloseThreadTimeline { room_id, thread_root_event_id } => {
                let mut all_joined_rooms = ALL_JOINED_ROOMS.lock().unwrap();
                let Some(room_info) = all_joined_rooms.get_mut(&room_id) else {
                    continue;
                };
                // Remove it from the pending set to handle the rare case where we showed the
                // thread timeline but then quickly hid it before its backend task could finish being set up.
                room_info.pending_thread_timelines.remove(&thread_root_event_id);
                // Remove and drop the entry (see [`PerTimelineDetails::drop()`] to abort its async task.
                if room_info.thread_timelines.remove(&thread_root_event_id).is_some() {
                    log!("Closed thread timeline for room {room_id}, thread {thread_root_event_id}.");
                }
            }

            MatrixRequest::Knock { room_or_alias_id, reason, server_names } => {
                let Some(client) = get_client() else { continue };
                let _knock_room_task = crate::account_session::spawn(async move {
                    log!("Sending request to knock on room {room_or_alias_id}...");
                    match client.knock(room_or_alias_id.clone(), reason, server_names).await {
                        Ok(room) => {
                            let _ = room.display_name().await; // populate this room's display name cache
                            Cx::post_action(KnockResultAction::Knocked {
                                room_or_alias_id,
                                room,
                            });
                        }
                        Err(error) => Cx::post_action(KnockResultAction::Failed {
                            room_or_alias_id,
                            error,
                        }),
                    }
                });
            }

            MatrixRequest::InviteUser { room_id, user_id } => {
                let Some(client) = get_client() else { continue };
                // Every invitation entry point (dialog, /invite and member
                // actions) must bind owned Hagency Agents instead of leaving a
                // puppet indefinitely invited with no authorized Room service.
                if crate::hagency::backend::is_agent_invitation(&user_id) {
                    let epoch = crate::account_session::epoch();
                    let service = crate::hagency::backend::Service::for_current();
                    let _invite_task = crate::account_session::spawn(async move {
                        let operation = async {
                            service?.invite_agent_to_room(room_id.as_str(),user_id.as_str()).await
                        };
                        tokio::pin!(operation);
                        let result = tokio::select! {
                            result = &mut operation => result,
                            _ = tokio::time::sleep(std::time::Duration::from_secs(15)) => {
                                Cx::post_action(InviteResultAction::Waiting {room_id:room_id.clone(),user_id:user_id.clone(),epoch});
                                operation.await
                            }
                        };
                        if crate::account_session::epoch() == epoch {
                            Cx::post_action(InviteResultAction::Agent {room_id:room_id.clone(),user_id:user_id.clone(),epoch,result});
                        }
                    });
                    continue;
                }
                let _invite_task = crate::account_session::spawn(async move {
                    // We use `client.get_room()` here because the room might also be a space,
                    // not just a joined room.
                    if let Some(room) = client.get_room(&room_id) {
                        log!("Sending request to invite user {user_id} to room {room_id}...");
                        let invite_result = crate::utils::invite_room_member(&room, &user_id).await;
                        // Inviting an agent-chat agent also invites its bridge bot(s), which is
                        // what actually relays the room to the agent. Best-effort: a missing
                        // bot account just fails its own invite.
                        #[cfg(feature = "agent_chat")]
                        if invite_result.is_ok() {
                            for bot_user_id in crate::agent_chat::agents::companion_bridge_bots(&user_id) {
                                if let Err(error) = crate::utils::invite_room_member(&room, &bot_user_id).await {
                                    warning!("Failed to invite companion agent-chat bridge bot {bot_user_id} to room {room_id}: {error}");
                                }
                            }
                        }
                        match invite_result {
                            Ok(history) => Cx::post_action(InviteResultAction::Sent {
                                room_id,
                                user_id,
                                history_not_shared: match history {
                                    crate::utils::InviteHistory::NotShared(reason) => Some(reason),
                                    _ => None,
                                },
                            }),
                            Err(error) => Cx::post_action(InviteResultAction::Failed {
                                room_id,
                                user_id,
                                error,
                            }),
                        }
                    }
                    else {
                        error!("Room/Space not found for invite user request {room_id}, {user_id}");
                        Cx::post_action(InviteResultAction::Failed {
                            room_id,
                            user_id,
                            error: matrix_sdk::Error::UnknownError("Room/Space not found in client's known list.".into()),
                        })
                    }
                });
            }

            MatrixRequest::JoinRoom { room_id } => {
                let Some(client) = get_client() else { continue };
                let _join_room_task = crate::account_session::spawn(async move {
                    log!("Sending request to join room {room_id}...");
                    let known_room = client.get_room(&room_id);
                    let was_invite = known_room.as_ref().is_some_and(|r| r.state() == RoomState::Invited);
                    // Already joined, but the rooms list may never have been given the room
                    // (search then offers "Join", which the SDK refuses). Add it and open it.
                    if let Some(room) = known_room.as_ref().filter(|r| r.state() == RoomState::Joined) {
                        if !ALL_JOINED_ROOMS.lock().unwrap().contains_key(&room_id) {
                            warning!("Joined room {room_id} was missing from the rooms list; adding it.");
                            let service = SYNC_SERVICE.lock().unwrap().as_ref().map(|s| s.room_list_service());
                            if let Some(service) = service {
                                let info = RoomListServiceRoomInfo::from_room(room.clone(), &current_user_id(), true).await;
                                if let Err(e) = add_new_room(&info, &service).await {
                                    error!("Failed to add joined room {room_id} to the rooms list: {e:?}");
                                }
                            }
                        }
                        Cx::post_action(JoinRoomResultAction::Joined { room_id });
                        return;
                    }
                    let result = match known_room.as_ref() {
                        Some(room) => room.join().await.map(|_| room.clone()),
                        None => client.join_room_by_id(&room_id).await,
                    };
                    // Show the success/failure popup here in case the UI screen that requested the join action
                    // has been hidden or navigated away from since then.
                    let result_action = match result {
                        Ok(room) => {
                            log!("Successfully joined room {room_id}.");
                            let room_name_id = RoomNameId::from_room(&room).await;
                            enqueue_popup_notification(
                                format!(
                                    "Successfully joined {} \"{room_name_id}\".",
                                    if room.is_space() { "space" } else { "room" },
                                ),
                                PopupKind::Success,
                                Some(4.0),
                            );
                            JoinRoomResultAction::Joined { room_id }
                        }
                        Err(e) => {
                            error!("Error joining room {room_id}: {e:?}");
                            let room_name_id = match known_room.as_ref() {
                                Some(room) => RoomNameId::from_room(room).await,
                                None => RoomNameId::empty(room_id.clone()),
                            };
                            enqueue_popup_notification(
                                utils::stringify_join_leave_error(&e, &room_name_id, true, was_invite),
                                PopupKind::Error,
                                None,
                            );
                            JoinRoomResultAction::Failed { room_id, error: e }
                        }
                    };
                    Cx::post_action(result_action);
                });
            }

            MatrixRequest::EnableEncryption { room_id } => {
                let Some(client) = get_client() else { continue };
                let _enable_encryption_task = crate::account_session::spawn(async move {
                    let result = match client.get_room(&room_id) {
                        Some(room) => room.enable_encryption().await.map_err(|e| e.to_string()),
                        None => Err("room not found".into()),
                    };
                    Cx::post_action(crate::hagency::ui::OwnerDirectEncryption {
                        room_id: room_id.to_string(),
                        enabled: result.is_ok(),
                    });
                    match result {
                        Ok(()) => enqueue_popup_notification(
                            crate::i18n::tr("End-to-end encryption is on for this private chat. New messages are encrypted."),
                            PopupKind::Success,
                            Some(5.0),
                        ),
                        Err(e) => {
                            error!("Failed to enable encryption in room {room_id}: {e}");
                            enqueue_popup_notification(
                                crate::i18n::tr("Could not enable end-to-end encryption. Try again."),
                                PopupKind::Error,
                                None,
                            );
                        }
                    }
                });
            }

            MatrixRequest::LeaveRoom { room_id } => {
                let Some(client) = get_client() else { continue };
                let _leave_room_task = crate::account_session::spawn(async move {
                    log!("Sending request to leave room {room_id}...");
                    let Some(room) = client.get_room(&room_id) else {
                        error!("BUG: client could not get room with ID {room_id}");
                        enqueue_popup_notification(
                            "Failed to leave room: Rinx couldn't locate it.",
                            PopupKind::Error,
                            None,
                        );
                        Cx::post_action(LeaveRoomResultAction::Failed {
                            room_id,
                            error: matrix_sdk::Error::UnknownError("Client couldn't locate room to leave it.".into()),
                        });
                        return;
                    };
                    // Rejecting an invite is the same as leaving a room, but is phrased differently.
                    let was_invite = room.state() == RoomState::Invited;
                    let room_name_id = RoomNameId::from_room(&room).await;
                    let result_action = match room.leave().await {
                        Ok(()) => {
                            log!("Successfully left room {room_id}.");
                            enqueue_popup_notification(
                                if was_invite {
                                    format!("Successfully rejected the invite to \"{room_name_id}\".")
                                } else {
                                    format!("Successfully left \"{room_name_id}\".")
                                },
                                PopupKind::Success,
                                Some(5.0),
                            );
                            LeaveRoomResultAction::Left { room_id }
                        }
                        Err(e) => {
                            error!("Error leaving room {room_id}: {e:?}");
                            enqueue_popup_notification(
                                utils::stringify_join_leave_error(&e, &room_name_id, false, was_invite),
                                PopupKind::Error,
                                None,
                            );
                            LeaveRoomResultAction::Failed { room_id, error: e }
                        }
                    };
                    Cx::post_action(result_action);
                });
            }

            MatrixRequest::GetRoomMembers { timeline_kind, memberships, local_only } => {
                let _get_members_task = crate::account_session::spawn(async move {
                    let Some((timeline, sender)) = get_timeline_and_sender(&timeline_kind).await else {
                        log!("BUG: {timeline_kind} not found for get room members request");
                        return;
                    };
                    let send_update = |members: Vec<matrix_sdk::room::RoomMember>, source: &str| {
                        log!("{} {} members for {timeline_kind}", source, members.len());
                        if sender.send(TimelineUpdate::RoomMembersListFetched { members }).is_err() {
                            error!("Failed to send fetched room members to UI for {timeline_kind}");
                        }
                        SignalToUI::set_ui_signal();
                    };

                    let room = timeline.room();
                    if local_only {
                        if let Ok(members) = room.members_no_sync(memberships).await {
                            send_update(members, "Got");
                        }
                    } else {
                        if let Ok(members) = room.members(memberships).await {
                            send_update(members, "Successfully fetched");
                        }
                    }
                });
            }

            MatrixRequest::GetRoomPreview { room_or_alias_id, via, response_mode } => {
                let Some(client) = get_client() else { continue };
                let _fetch_task = crate::account_session::spawn(async move {
                    let res = fetch_room_preview_with_avatar(&client, &room_or_alias_id, via).await;
                    match response_mode {
                        RoomPreviewResponseMode::Action => {
                            Cx::post_action(RoomPreviewAction::Fetched(res));
                        }
                        RoomPreviewResponseMode::RoomPreviewCache => match res {
                            Ok(fetched) => enqueue_room_preview_update(RoomPreviewUpdate {
                                room_or_alias_id,
                                fetched,
                            }),
                            Err(e) => log!("Failed to get room preview for {room_or_alias_id:?}: {e:?}"),
                        },
                    }
                });
            }

            MatrixRequest::GetSuccessorRoomDetails { tombstoned_room_id } => {
                let Some(client) = get_client() else { continue };
                let (senders, successor_room) = {
                    let all_joined_rooms = ALL_JOINED_ROOMS.lock().unwrap();
                    let Some(room_info) = all_joined_rooms.get(&tombstoned_room_id) else {
                        error!("BUG: tombstoned room {tombstoned_room_id} info not found for get successor room details request");
                        continue;
                    };
                    (
                        room_info.all_timeline_update_senders(),
                        room_info.room.successor_room(),
                    )
                };
                spawn_fetch_successor_room_preview(
                    client,
                    successor_room,
                    tombstoned_room_id,
                    senders,
                );
            }

            MatrixRequest::OpenOrCreateDirectMessage { user_profile, allow_create } => {
                let Some(client) = get_client() else { continue };
                if client.user_id() == Some(&user_profile.user_id) {
                    Cx::post_action(crate::moments::ui::MomentsAction::FileTransfer);
                    continue;
                }
                let _create_dm_task = crate::account_session::spawn(async move {
                    if !crate::matrix_context::is_current(&client) {return;}
                    if let Some(room) = crate::agent_access::find_dm(&client, &user_profile.user_id).await {
                        log!("Found existing DM room: {}", room.room_id());
                        Cx::post_action(DirectMessageRoomAction::FoundExisting {
                            user_id: user_profile.user_id,
                            room_name_id: RoomNameId::from_room(&room).await,
                        });
                        return;
                    }
                    if !crate::matrix_context::is_current(&client) { return; }
                    if crate::hagency::backend::is_agent_invitation(&user_profile.user_id) {
                        enqueue_popup_notification(
                            crate::i18n::tr(crate::agent_access::AGENT_CHAT_GUIDANCE),
                            PopupKind::Info,
                            None,
                        );
                        return;
                    }
                    if !allow_create {
                        Cx::post_action(DirectMessageRoomAction::DidNotExist { user_profile });
                        return;
                    }
                    log!("Creating new DM room with {user_profile:?}...");
                    match crate::agent_access::create_dm(&client, &user_profile.user_id).await {
                        Ok(room) => {
                            if !crate::matrix_context::is_current(&client) {return;}
                            log!("Successfully created DM room: {}", room.room_id());
                            Cx::post_action(DirectMessageRoomAction::NewlyCreated {
                                user_profile,
                                room_name_id: RoomNameId::from_room(&room).await,
                            });
                        },
                        Err(error) => {
                            error!("Failed to create DM with {user_profile:?}: {error}");
                            Cx::post_action(DirectMessageRoomAction::FailedToCreate {
                                user_profile,
                                error,
                            });
                        }
                    }
                });
            }

            MatrixRequest::GetUserProfile { user_id, room_id, local_only } => {
                let Some(client) = get_client() else { continue };
                let _fetch_task = crate::account_session::spawn(async move {
                    // log!("Sending get user profile request: user: {user_id}, \
                    //     room: {room_id:?}, local_only: {local_only}...",
                    // );

                    let mut update = None;

                    if let Some(room_id) = room_id.as_ref() {
                        if let Some(room) = client.get_room(room_id) {
                            let member = if local_only {
                                room.get_member_no_sync(&user_id).await
                            } else {
                                room.get_member(&user_id).await
                            };
                            if let Ok(Some(room_member)) = member {
                                update = Some(UserProfileUpdate::Full {
                                    new_profile: UserProfile {
                                        username: room_member.display_name().map(|u| u.to_owned()),
                                        user_id: user_id.clone(),
                                        avatar_state: AvatarState::Known(room_member.avatar_url().map(|u| u.to_owned())),
                                    },
                                    room_id: room_id.to_owned(),
                                    room_member,
                                });
                            } else {
                                // log!("User profile request: user {user_id} was not a member of room {room_id}");
                            }
                        } else {
                            log!("User profile request: client could not get room with ID {room_id}");
                        }
                    }

                    if !local_only {
                        if update.is_none() {
                            update = Some(match client.account().fetch_user_profile_of(&user_id).await {
                                Ok(response) => UserProfileUpdate::UserProfileOnly(UserProfile {
                                    username: response.get_static::<DisplayName>().ok().flatten(),
                                    user_id: user_id.clone(),
                                    avatar_state: response.get_static::<AvatarUrl>()
                                        .ok()
                                        .map_or(AvatarState::Unknown, AvatarState::Known),
                                }),
                                Err(error) => {
                                    log!("User profile request failed for {user_id}: {error}");
                                    UserProfileUpdate::from_fetch_error(user_id.clone(), &error)
                                }
                            });
                        }

                        match update.as_mut() {
                            Some(UserProfileUpdate::Full { new_profile: UserProfile { username, .. }, .. }) if username.is_none() => {
                                if let Ok(response) = client.account().fetch_user_profile_of(&user_id).await {
                                    *username = response.get_static::<DisplayName>().ok().flatten();
                                }
                            }
                            _ => { }
                        }
                    }

                    // Even if we didn't get room-specific member info, we still need to send an error update
                    // to ensure that the cache entry transitions from Requested to Failed.
                    let missing_member_room_id = room_id.clone()
                        .filter(|_| !local_only)
                        .filter(|_| !matches!(update, Some(UserProfileUpdate::Full { .. })));

                    if let Some(upd) = update {
                        // log!("Successfully completed get user profile request: user: {user_id}, room: {room_id:?}, local_only: {local_only}.");
                        enqueue_user_profile_update(upd);
                    } else {
                        log!("Failed to get user profile: user: {user_id}, room: {room_id:?}, local_only: {local_only}.");
                    }

                    if let Some(room_id) = missing_member_room_id {
                        enqueue_user_profile_update(UserProfileUpdate::RoomMemberFailed {
                            user_id,
                            room_id,
                        });
                    }
                });
            }

            MatrixRequest::GetMatchingRooms { query, request_id, owner } => {
                let Some(client) = get_client() else { continue };
                let _match_task = crate::account_session::spawn(async move {
                    let items = rank_matching_rooms(&client, &query).await;
                    Cx::post_action(MentionMatches::new(request_id, owner, items));
                });
            }

            MatrixRequest::JumpToTimestamp { room_id, ts, dir } => {
                let Some(client) = get_client() else { continue };
                let _jump_ts_task = crate::account_session::spawn(async move {
                    let result = resolve_event_by_timestamp(&client, &room_id, ts, dir).await;
                    Cx::post_action(JumpToTimestampResult {
                        room_id,
                        requested_ts: ts,
                        dir,
                        result,
                    });
                    SignalToUI::set_ui_signal();
                });
            }

            MatrixRequest::SetPresence { presence, status_msg } => {
                let Some(client) = get_client() else { continue };
                let _set_presence_task = crate::account_session::spawn(async move {
                    let action = send_set_presence(&client, presence, status_msg).await;
                    Cx::post_action(action);
                    SignalToUI::set_ui_signal();
                });
            }

            MatrixRequest::GetPresence { user_id } => {
                let Some(client) = get_client() else { continue };
                let _get_presence_task = crate::account_session::spawn(async move {
                    let action = send_get_presence(&client, user_id).await;
                    Cx::post_action(action);
                    SignalToUI::set_ui_signal();
                });
            }

            MatrixRequest::GetNumberUnreadMessages { timeline_kind } => {
                // The SDK only tracks unread counts per room, not per thread.
                let TimelineKind::MainRoom { .. } = &timeline_kind else { continue };
                let _get_unreads_task = crate::account_session::spawn(async move {
                    let Some((timeline, sender)) = get_timeline_and_sender(&timeline_kind).await else {
                        log!("Skipping get number of unread messages request for {timeline_kind}");
                        return;
                    };
                    match sender.send(TimelineUpdate::NewUnreadMessagesCount(
                        UnreadMessageCount::Known(timeline.room().num_unread_messages())
                    )) {
                        Ok(_) => SignalToUI::set_ui_signal(),
                        Err(e) => log!("Failed to send timeline update: {e:?} for GetNumberUnreadMessages request for {timeline_kind}"),
                    }
                    if let TimelineKind::MainRoom { room_id } = timeline_kind {
                        enqueue_rooms_list_update(RoomsListUpdate::UpdateNumUnreadMessages {
                            room_id,
                            is_marked_unread: None,
                            unread_messages: UnreadMessageCount::Known(timeline.room().num_unread_messages()),
                            unread_mentions: timeline.room().num_unread_mentions(),
                        });
                    }
                });
            }

            MatrixRequest::SetUnreadFlag { room_id, mark_as_unread } => {
                let Some(room) = get_client().and_then(|client| client.get_room(&room_id)) else {
                    log!("BUG: skipping set unread flag request for not-yet-known room {room_id}");
                    continue;
                };
                let _set_unread_task = crate::account_session::spawn(async move {
                    let result = room.set_unread_flag(mark_as_unread).await;
                    match result {
                        Ok(_) => {
                            log!("Set unread flag to {} for room {}", mark_as_unread, room_id);
                            enqueue_rooms_list_update(RoomsListUpdate::UpdateMarkedUnread {
                                room_id,
                                is_marked_unread: mark_as_unread,
                            });
                        }
                        Err(e) => error!("Failed to set unread flag to {} for room {}: {:?}", mark_as_unread, room_id, e),
                    }
                });
            }

            MatrixRequest::MarkRoomAsRead { room_id, receipt_type } => {
                let Some(room) = get_client().and_then(|client| client.get_room(&room_id)) else {
                    log!("BUG: skipping mark-as-read request for not-yet-known room {room_id}");
                    continue;
                };
                let _mark_read_task = crate::account_session::spawn(async move {
                    // Preserve Timeline's filtering/local-echo semantics without
                    // retaining a hidden controller merely to send a read marker.
                    static READ_MARKERS: Semaphore = Semaphore::const_new(4);
                    let Ok(_permit) = READ_MARKERS.acquire().await else { return; };
                    let timeline = match tokio::time::timeout(Duration::from_secs(30), room.timeline_builder()
                        .event_filter(robrix_timeline_event_filter)
                        .with_focus(TimelineFocus::Live {hide_threaded_events:true})
                        .track_read_marker_and_receipts(TimelineReadReceiptTracking::AllEvents).build()).await {
                        Ok(Ok(timeline)) => timeline,
                        _ => { error!("Could not build the read-marker context for {room_id}"); return; }
                    };
                    let latest_event_id = timeline.latest_event_id().await;
                    drop(timeline);
                    let Some(latest_event_id) = latest_event_id else {
                        if room.num_unread_messages() > 0 {
                            warning!("Room {room_id} has unread messages but no timeline events, so we can only clear its unread flag.");
                        }
                        // If we can't get the latest event, just mark it as read.
                        match room.set_unread_flag(false).await {
                            Ok(_) => enqueue_rooms_list_update(RoomsListUpdate::UpdateMarkedUnread {
                                room_id,
                                is_marked_unread: false,
                            }),
                            Err(e) => error!("Failed to clear unread flag for empty room {room_id}: {e:?}"),
                        }
                        return;
                    };

                    let receipts = Receipts::new().fully_read_marker(latest_event_id.clone());
                    let receipts = if matches!(receipt_type, ReceiptType::ReadPrivate) {
                        receipts.private_read_receipt(latest_event_id)
                    } else {
                        receipts.public_read_receipt(latest_event_id)
                    };
                    match room.send_multiple_receipts(receipts).await {
                        Ok(()) => {
                            log!("Marked room {room_id} as fully read");
                            enqueue_rooms_list_update(RoomsListUpdate::UpdateNumUnreadMessages {
                                room_id,
                                is_marked_unread: Some(false),
                                unread_messages: UnreadMessageCount::Known(0),
                                unread_mentions: 0,
                            });
                        }
                        Err(e) => error!("Failed to mark room {room_id} as fully read: {e:?}"),
                    }
                });
            }

            MatrixRequest::SetIsFavorite { room_id, is_favorite } => {
                let Some(room) = get_client().and_then(|client| client.get_room(&room_id)) else {
                    log!("BUG: skipping set favorite flag request for not-yet-known room {room_id}");
                    continue;
                };
                let _set_favorite_task = crate::account_session::spawn(async move {
                    let result = room.set_is_favourite(is_favorite, None).await;
                    match result {
                        Ok(_) => log!("Set favorite to {} for room {}", is_favorite, room_id),
                        Err(e) => error!("Failed to set favorite to {} for room {}: {:?}", is_favorite, room_id, e),
                    }
                });
            }

            MatrixRequest::SetIsLowPriority { room_id, is_low_priority } => {
                let Some(room) = get_client().and_then(|client| client.get_room(&room_id)) else {
                    log!("BUG: skipping set low priority flag request for not-yet-known room {room_id}");
                    continue;
                };
                let _set_lp_task = crate::account_session::spawn(async move {
                    let result = room.set_is_low_priority(is_low_priority, None).await;
                    match result {
                        Ok(_) => log!("Set low priority to {} for room {}", is_low_priority, room_id),
                        Err(e) => error!("Failed to set low priority to {} for room {}: {:?}", is_low_priority, room_id, e),
                    }
                });
            }

            MatrixRequest::SetRoomNotificationMode { room_id, mode } => {
                let Some(client) = get_client() else { continue };
                crate::account_session::spawn(async move {
                    let settings = client.notification_settings().await;
                    let result = match mode {
                        Some(mode) => settings.set_room_notification_mode(&room_id, mode).await,
                        None => settings.delete_user_defined_room_rules(&room_id).await,
                    };
                    // A late result from a previous account must not show up in
                    // the newly selected account's UI.
                    if current_user_id().as_deref() != client.user_id() { return; }
                    match result {
                        Ok(()) => {
                            enqueue_rooms_list_update(RoomsListUpdate::UpdateNotificationMode {room_id, mode});
                            enqueue_popup_notification("Room notifications updated.", PopupKind::Success, Some(3.0));
                        }
                        Err(error) => enqueue_popup_notification(format!("Could not update room notifications: {error}"), PopupKind::Error, None),
                    }
                });
            }

            MatrixRequest::SetAvatar { avatar_url } => {
                let Some(client) = get_client() else { continue };
                let _set_avatar_task = crate::account_session::spawn(async move {
                    let is_removing = avatar_url.is_none();
                    log!("Sending request to {} avatar...", if is_removing { "remove" } else { "set" });
                    let result = client.account().set_avatar_url(avatar_url.as_deref()).await;
                    match result {
                        Ok(_) => {
                            log!("Successfully {} avatar.", if is_removing { "removed" } else { "set" });
                            Cx::post_action(AccountDataAction::AvatarChanged(avatar_url));
                        }
                        Err(e) => {
                            let err_msg = format!("Failed to {} avatar: {e}", if is_removing { "remove" } else { "set" });
                            Cx::post_action(AccountDataAction::AvatarChangeFailed(err_msg));
                        }
                    }
                });
            }

            MatrixRequest::UploadAvatar { file_data } => {
                let Some(client) = get_client() else { continue };
                let _upload_avatar_task = crate::account_session::spawn(async move {
                    let name = file_data.file_name();
                    let size = utils::format_decimal_file_size(file_data.size);
                    log!("Uploading new avatar image {name} ({} bytes)...", file_data.size);
                    let content_type: Mime = file_data.mime_type.parse()
                        .unwrap_or(mime::APPLICATION_OCTET_STREAM);

                    let result = match exceeds_upload_limit(&client, file_data.size, "the new avatar").await {
                        Some(max_size) => Err(format!(
                            "\"{name}\" is {size}, over your homeserver's {} upload limit. \
                             Please choose a smaller image.",
                            utils::format_decimal_file_size(max_size),
                        )),
                        None => match tokio::fs::read(file_data.path()).await {
                            Err(e) => Err(format!("Couldn't read \"{name}\": {e}")),
                            Ok(data) => client.account().upload_avatar(&content_type, data).await
                                .map_err(|e| avatar_rejection_message(&e, &size, &file_data.mime_type)),
                        },
                    };
                    match result {
                        Ok(avatar_url) => {
                            log!("Successfully uploaded and set new avatar {avatar_url}.");
                            Cx::post_action(AccountDataAction::AvatarChanged(Some(avatar_url)));
                        }
                        Err(err_msg) => {
                            Cx::post_action(AccountDataAction::AvatarChangeFailed(err_msg));
                        }
                    }
                });
            }

            MatrixRequest::SetDisplayName { new_display_name } => {
                let Some(client) = get_client() else { continue };
                let _set_display_name_task = crate::account_session::spawn(async move {
                    let is_removing = new_display_name.is_none();
                    log!("Sending request to {} display name{}...",
                        if is_removing { "remove" } else { "set" },
                        new_display_name.as_ref().map(|n| format!(" to '{n}'")).unwrap_or_default()
                    );
                    let result = client.account().set_display_name(new_display_name.as_deref()).await;
                    match result {
                        Ok(_) => {
                            log!("Successfully {} display name.", if is_removing { "removed" } else { "set" });
                            enqueue_popup_notification(
                                format!("Successfully {} display name.", if is_removing { "removed" } else { "updated" }),
                                PopupKind::Success,
                                Some(4.0),
                            );
                            Cx::post_action(AccountDataAction::DisplayNameChanged(new_display_name));
                        }
                        Err(e) => {
                            let err_msg = format!("Failed to {} display name: {e}", if is_removing { "remove" } else { "set" });
                            enqueue_popup_notification(err_msg.clone(), PopupKind::Error, None);
                            Cx::post_action(AccountDataAction::DisplayNameChangeFailed(err_msg));
                        }
                    }
                });
            }

            MatrixRequest::GetOwnDevice => {
                let Some(client) = get_client() else { continue };
                let _get_own_device_task = crate::account_session::spawn(async move {
                    let device = match client.encryption().get_own_device().await {
                        Ok(device) => device,
                        Err(e) => {
                            error!("Failed to get own device: {e:?}");
                            None
                        }
                    };
                    Cx::post_action(AccountDataAction::OwnDeviceFetched(device.map(Box::new)));
                });
            }

            MatrixRequest::GetAccountManagementUrl => {
                let Some(client) = get_client() else { continue };
                let _account_management_url_task = crate::account_session::spawn(async move {
                    // Only homeservers that use oauth have an account management page.
                    let url = match client.oauth().cached_server_metadata().await {
                        Ok(md) => {
                            let url = if md.is_account_management_action_supported(&AccountManagementAction::Profile) {
                                md.account_management_url_with_action(AccountManagementActionData::Profile)
                            } else {
                                md.account_management_uri
                            };
                            url.map_or(AccountManagementUrl::Unavailable, AccountManagementUrl::Known)
                        }
                        Err(e @ OAuthDiscoveryError::NotSupported) => {
                            log!("The current homeserver has no account management page: {e}");
                            AccountManagementUrl::Unavailable
                        }
                        Err(e) => {
                            warning!("Couldn't discover the account management page: {e}");
                            AccountManagementUrl::Unknown
                        }
                    };
                    Cx::post_action(AccountDataAction::AccountManagementUrlFetched(url));
                });
            }

            MatrixRequest::RequestSelfVerification => {
                let Some(client) = get_client() else { continue };
                let _verify_task = crate::account_session::spawn(
                    crate::verification::request_self_verification_handler(client)
                );
            }

            MatrixRequest::RequestUserVerification { user_id } => {
                let Some(client) = get_client() else { continue };
                crate::account_session::spawn(crate::verification::request_user_verification_handler(client, user_id));
            }
            MatrixRequest::GetUserVerificationState { user_id } => {
                let Some(client) = get_client() else { continue };
                let Some(session) = crate::matrix_context::SessionPin::capture(&client) else { continue };
                crate::account_session::spawn(async move {
                    use crate::profile::user_verification_cache::{enqueue_user_verification_update, UserVerificationState, UserVerificationUpdate};
                    let state = match client.encryption().get_user_identity(&user_id).await {
                        Ok(Some(identity)) => UserVerificationState::from(&identity),
                        Ok(None) => UserVerificationState::Unverified,
                        Err(e) => {
                            error!("Failed to get the identity of {user_id}: {e:?}");
                            UserVerificationState::Unverified
                        }
                    };
                    enqueue_user_verification_update(session, UserVerificationUpdate::States(vec![(user_id, state)]));
                });
            }

            MatrixRequest::AcknowledgeIdentityReset { user_id } => {
                let Some(client) = get_client() else { continue };
                let _acknowledge_task = crate::account_session::spawn(async move {
                    let result = match client.encryption().get_user_identity(&user_id).await {
                        Ok(Some(identity)) if identity.has_verification_violation() => identity.withdraw_verification().await,
                        Ok(Some(identity)) => identity.pin().await,
                        Ok(None) => return,
                        Err(e) => Err(e),
                    };
                    if let Err(e) = result {
                        error!("Failed to acknowledge the identity reset of {user_id}: {e:?}");
                        enqueue_popup_notification(
                            format!("Couldn't accept {user_id}'s new identity. Error: {e}"),
                            PopupKind::Error,
                            None,
                        );
                    }
                });
            }

            MatrixRequest::SubscribeToIdentityResets { room_id, subscribe } => {
                let mut all_joined_rooms = ALL_JOINED_ROOMS.lock().unwrap();
                let Some(jrd) = all_joined_rooms.get_mut(&room_id) else {
                    log!("BUG: skipping subscribe to identity resets request for unknown room {room_id}");
                    continue;
                };
                if let Some(old) = jrd.identity_resets_subscriber.take() {
                    old.abort();
                }
                if subscribe {
                    let Some(main) = jrd.main_timeline.as_ref() else { continue; };
                    jrd.identity_resets_subscriber = Some(crate::account_session::spawn(
                        crate::verification::identity_resets_subscriber_handler(
                            jrd.room.clone(),
                            main.timeline_update_sender.clone(),
                        )
                    ));
                }
            }

            MatrixRequest::GetRoomDiagnostics { room_id } => {
                let Some(client) = get_client() else { continue };
                let _diagnostics_task = crate::account_session::spawn(async move {
                    use std::fmt::Write as _;
                    let mut text = format!("Rinx diagnostics for room {room_id}\n");
                    let _ = writeln!(text, "Rinx version: {}", env!("CARGO_PKG_VERSION"));
                    if let Some(sync_service) = get_sync_service() {
                        let _ = writeln!(text, "Sync service state: {:?}", sync_service.state().get());
                    }

                    match client.get_room(&room_id) {
                        Some(room) => {
                            let _ = writeln!(text, "\n## Room info");
                            let _ = writeln!(text, "name: {:?}", room.cached_display_name());
                            let _ = writeln!(text, "topic: {:?}", room.topic());
                            let _ = writeln!(text, "canonical alias: {:?}, alt aliases: {:?}",
                                room.canonical_alias(), room.alt_aliases(),
                            );
                            let _ = writeln!(text, "state: {:?}, room version: {:?}, type: {:?}",
                                room.state(), room.version(), room.room_type(),
                            );
                            let _ = writeln!(text, "encryption: {:?}, public: {:?}, space: {:?}, direct: {:?}",
                                room.encryption_state(), room.is_public(), room.is_space(), room.is_direct().await,
                            );
                            let _ = writeln!(text, "join rule: {:?}, guest access: {:?}, history visibility: {:?}",
                                room.join_rule(), room.guest_access(), room.history_visibility(),
                            );
                            let _ = writeln!(text, "state fully synced: {}, partially synced: {}",
                                room.is_state_fully_synced(), room.is_state_partially_or_fully_synced(),
                            );
                            let _ = writeln!(text, "members: {:?} active service, {:?} direct targets, heroes: {:?}",
                                room.active_service_members_count(), room.direct_targets_length(),
                                room.heroes().await.iter().map(|h| h.user_id.as_str()).collect::<Vec<_>>(),
                            );
                            let _ = writeln!(text, "creators: {:?}, own user: {}", room.creators(), room.own_user_id());
                            let _ = writeln!(text, "successor (tombstone): {:?}", room.successor_room());
                            let _ = writeln!(text, "tags: {:?}", room.tags().await);
                            let _ = writeln!(text, "unread: {} messages, {} mentions, {} notifications, marked unread: {}",
                                room.num_unread_messages(), room.num_unread_mentions(),
                                room.num_unread_notifications(), room.is_marked_unread(),
                            );
                            let _ = writeln!(text, "latest event timestamp: {:?}, recency stamp: {:?}",
                                room.latest_event_timestamp(), room.recency_stamp(),
                            );
                            let _ = writeln!(text, "fully read event: {:?}", room.fully_read_event_id());
                            let _ = writeln!(text, "pinned events: {:?}", room.pinned_event_ids());
                            let _ = writeln!(text, "last prev_batch token: {:?}", room.last_prev_batch());
                            let _ = writeln!(text, "avatar url: {:?}", room.avatar_url());
                            let _ = writeln!(text, "latest event: {:?}", room.latest_event().await);
                        }
                        None => { let _ = writeln!(text, "\n## Room was NOT found in the client!"); }
                    }

                    let _ = writeln!(text, "\n## Rinx timeline state");
                    {
                        let all_joined_rooms = ALL_JOINED_ROOMS.lock().unwrap();
                        match all_joined_rooms.get(&room_id) {
                            Some(details) => {
                                let _ = writeln!(text, "subscriber running: {}, endpoints taken by UI: {}",
                                    details.main_timeline.as_ref().is_some_and(|main| matches!(main.timeline_subscriber, TimelineSubscriber::Running(_))),
                                    details.main_timeline.as_ref().is_some_and(|main| main.timeline_singleton_endpoints.is_none()),
                                );
                                let _ = writeln!(text, "typing notices subscribed: {}, pinned events subscribed: {}",
                                    details.typing_notice_subscriber.is_some(),
                                    details.pinned_events_subscriber.is_some(),
                                );
                                let _ = writeln!(text, "thread timelines: {:?}, pending: {:?}",
                                    details.thread_timelines.keys().collect::<Vec<_>>(),
                                    details.pending_thread_timelines,
                                );
                            }
                            None => { let _ = writeln!(text, "Room is NOT in the list of all joined rooms!"); }
                        }
                    }

                    let _ = writeln!(text, "\n## Event cache");
                    match crate::sliding_sync::event_cache(&client).room(&room_id).await {
                        Ok((room_cache, _drop_handles)) => {
                            match room_cache.events().await {
                                Ok(events) => { let _ = writeln!(text, "loaded events: {}", events.len()); }
                                Err(e) => { let _ = writeln!(text, "couldn't load events: {e}"); }
                            }
                            for line in room_cache.debug_string().await {
                                let _ = writeln!(text, "{line}");
                            }
                        }
                        Err(e) => { let _ = writeln!(text, "unavailable: {e}"); }
                    }
                    Cx::post_action(RoomDiagnosticsReady { text });
                });
            }

            MatrixRequest::ClearEventCache => {
                let Some(client) = get_client() else { continue };
                let _clear_cache_task = crate::account_session::spawn(async move {
                    match crate::sliding_sync::event_cache(&client).clear_all_rooms().await {
                        Ok(()) => enqueue_popup_notification(
                            "Cleared all rooms' cached events.\n\n\
                            Timelines will now be re-fetched from your homeserver.",
                            PopupKind::Success,
                            Some(6.0),
                        ),
                        Err(e) => enqueue_popup_notification(
                            format!("Failed to clear the event cache: {e}"),
                            PopupKind::Error,
                            None,
                        ),
                    }
                });
            }

            MatrixRequest::GenerateMatrixLink { room_id, event_id, use_matrix_scheme, join_on_click } => {
                let Some(client) = get_client() else { continue };
                let _gen_link_task = crate::account_session::spawn(async move {
                    if let Some(room) = client.get_room(&room_id) {
                        let result = if use_matrix_scheme {
                            if let Some(event_id) = event_id {
                                room.matrix_event_permalink(event_id).await
                                    .map(MatrixLinkAction::MatrixUri)
                            } else {
                                room.matrix_permalink(join_on_click).await
                                    .map(MatrixLinkAction::MatrixUri)
                            }
                        } else {
                            if let Some(event_id) = event_id {
                                room.matrix_to_event_permalink(event_id).await
                                    .map(MatrixLinkAction::MatrixToUri)
                            } else {
                                room.matrix_to_permalink().await
                                    .map(MatrixLinkAction::MatrixToUri)
                            }
                        };
    
                        match result {
                            Ok(action) => Cx::post_action(action),
                            Err(e) => Cx::post_action(MatrixLinkAction::Error(e.to_string())),
                        }
                    } else {
                         Cx::post_action(MatrixLinkAction::Error(format!("Room {room_id} not found")));
                    }
                });
            }

            MatrixRequest::BlockUser { block, user_id } => {
                let Some(client) = get_client() else { continue };
                let _block_task = crate::account_session::spawn(async move {
                    log!("Sending request to {}block user: {user_id}...", if block { "" } else { "un" });
                    let block_result = if block {
                        client.account().ignore_user(&user_id).await
                    } else {
                        client.account().unignore_user(&user_id).await
                    };

                    if let Err(e) = block_result {
                        error!("Failed to {}block user {user_id}: {e:?}", if block { "" } else { "un" });
                        enqueue_popup_notification(
                            format!("Couldn't {}block {user_id}. Error: {e}", if block { "" } else { "un" }),
                            PopupKind::Error,
                            None,
                        );
                        return;
                    }
                    log!("Successfully {}blocked user {user_id}.", if block { "" } else { "un" });
                    enqueue_popup_notification(
                        format!("{} blocking {user_id}.", if block { "Now" } else { "No longer" }),
                        PopupKind::Success,
                        Some(4.0),
                    );
                    // Upon the next sync, the blocked user list will be updated, which will cause
                    // the matrix SDK to clear each timeline, at which point the visible timelines
                    // will re-paginate themselves.
                });
            }

            MatrixRequest::SendTypingNotice { room_id, typing } => {
                let Some(room) = get_client().and_then(|client| client.get_room(&room_id)) else {
                    log!("BUG: skipping send typing notice request for not-yet-known room {room_id}");
                    continue;
                };
                let _typing_task = crate::account_session::spawn(async move {
                    if let Err(e) = room.typing_notice(typing).await {
                        error!("Failed to send typing notice to room {room_id}: {e:?}");
                    }
                });
            }

            MatrixRequest::SubscribeToTypingNotices { room_id, subscribe } => {
                let (main_timeline, timeline_update_sender, mut typing_notice_receiver) = {
                    let mut all_joined_rooms = ALL_JOINED_ROOMS.lock().unwrap();
                    let Some(jrd) = all_joined_rooms.get_mut(&room_id) else {
                        log!("BUG: room info not found for subscribe to typing notices request, room {room_id}");
                        continue;
                    };
                    let Some(main) = jrd.main_timeline.as_ref() else { continue; };
                    let (main_timeline, receiver) = if subscribe {
                        if jrd.typing_notice_subscriber.is_some() {
                            warning!("Note: room {room_id} is already subscribed to typing notices.");
                            continue;
                        } else {
                            let main_timeline = main.timeline.clone();
                            let (drop_guard, receiver) = main_timeline.room().subscribe_to_typing_notifications();
                            jrd.typing_notice_subscriber = Some(drop_guard);
                            (main_timeline, receiver)
                        }
                    } else {
                        jrd.typing_notice_subscriber.take();
                        continue;
                    };
                    // Here: we don't have an existing subscriber running, so we fall through and start one.
                    (main_timeline, main.timeline_update_sender.clone(), receiver)
                };

                let origin = main_timeline.clone();
                let _typing_notices_task = crate::account_session::spawn(async move {
                    let mut names = TypingNames::default();
                    while let Some(user_ids) = next_typing(&mut typing_notice_receiver).await {
                        let users = names.resolve(user_ids, |user_id| {
                            let tl = main_timeline.clone();
                            async move {
                                tl.room().get_member_no_sync(&user_id).await.ok().flatten()
                                    .and_then(|m| m.display_name().map(str::to_owned))
                                    .unwrap_or_else(|| user_id.to_string())
                            }
                        }).await;
                        let users = names.ids.iter().map(ToString::to_string).zip(users).collect();
                        if let Err(e) = timeline_update_sender.send(TimelineUpdate::TypingUsers { users }) {
                            error!("Error: timeline update sender couldn't send the list of typing users: {e:?}");
                        }
                        SignalToUI::set_ui_signal();
                    }
                    // log!("Note: typing notifications recv loop has ended for room {}", room_id);
                });
                remember_subscription(&room_id, &origin, &_typing_notices_task);
            }

            MatrixRequest::SubscribeToOwnUserReadReceiptsChanged { room_id, subscribe } => {
                if !subscribe {
                    if let Some(task_handler) = subscribers_own_user_read_receipts.remove(&room_id) {
                        task_handler.abort();
                    }
                    continue;
                }
                let timeline_kind = TimelineKind::MainRoom { room_id: room_id.clone() };
                let Some((timeline, sender)) = get_timeline_and_sender(&timeline_kind).await else {
                    log!("BUG: skipping subscribe to own user read receipts changed request for room {room_id}");
                    continue;
                };

                let task_room_id = room_id.clone();
                let origin = timeline.clone();
                let subscribe_own_read_receipt_task = crate::account_session::spawn(async move {
                    let update_receiver = timeline.subscribe_own_user_read_receipts_changed().await;
                    pin_mut!(update_receiver);

                    while update_receiver.next().await.is_some() {
                        let unread_count = timeline.room().num_unread_messages();
                        let unread_mentions = timeline.room().num_unread_mentions();
                        match sender.send(TimelineUpdate::NewUnreadMessagesCount(
                            UnreadMessageCount::Known(unread_count)
                        )) {
                            Ok(_) => SignalToUI::set_ui_signal(),
                            Err(_) => error!("Failed to send unread message count update to timeline UI."),
                        }
                        enqueue_rooms_list_update(RoomsListUpdate::UpdateNumUnreadMessages {
                            room_id: task_room_id.clone(),
                            is_marked_unread: None,
                            unread_messages: UnreadMessageCount::Known(unread_count),
                            unread_mentions,
                        });
                    }
                });
                remember_subscription(&room_id, &origin, &subscribe_own_read_receipt_task);
                if let Some(old) = subscribers_own_user_read_receipts.insert(room_id, subscribe_own_read_receipt_task) {
                    old.abort();
                }
            }

            MatrixRequest::SubscribeToPinnedEvents { room_id, subscribe } => {
                if !subscribe {
                    if let Some(task_handler) = subscribers_pinned_events.remove(&room_id) {
                        task_handler.abort();
                    }
                    continue;
                }
                let kind = TimelineKind::MainRoom { room_id: room_id.clone() };
                let Some((main_timeline, sender)) = get_timeline_and_sender(&kind).await else {
                    log!("BUG: skipping subscribe to pinned events request for unknown room {room_id}");
                    continue;
                };
                let origin = main_timeline.clone();
                let subscribe_pinned_events_task = crate::account_session::spawn(async move {
                    // Send an initial update, as the stream may not update immediately.
                    let pinned_events = main_timeline.room().pinned_event_ids().unwrap_or_default();
                    match sender.send(TimelineUpdate::PinnedEvents(pinned_events)) {
                        Ok(()) => SignalToUI::set_ui_signal(),
                        Err(_) => log!("Failed to send initial pinned events update to UI."),
                    }
                    let update_receiver = main_timeline.room().pinned_event_ids_stream();
                    pin_mut!(update_receiver);
                    while let Some(pinned_events) = update_receiver.next().await {
                        match sender.send(TimelineUpdate::PinnedEvents(pinned_events)) {
                            Ok(()) => SignalToUI::set_ui_signal(),
                            Err(e) => log!("Failed to send pinned events update: {e:?}"),
                        }
                    }
                });
                remember_subscription(&room_id, &origin, &subscribe_pinned_events_task);
                if let Some(old) = subscribers_pinned_events.insert(room_id, subscribe_pinned_events_task) {
                    old.abort();
                }
            }

            MatrixRequest::SpawnSSOServer { homeserver_url, provider_id, register } => {
                if sso_task.as_ref().is_some_and(|task| !task.is_finished()) { continue; }
                let sender = login_sender.clone();
                let epoch = crate::account_session::epoch();
                sso_task = Some(crate::account_session::spawn(async move {
                    match run_sso_login(homeserver_url, provider_id, register, |url| async move {
                        tokio::task::spawn_blocking(move || {
                            crate::login::homeserver::open_login_url(&url)
                        })
                        .await
                        .map_err(|e| anyhow!("Browser launch task failed: {e}"))?
                    }).await {
                        Ok((client, session)) => {
                            Cx::post_action(LoginAction::SsoPending(false));
                            Cx::post_action(LoginAction::Status {
                                title: "Finishing sign-in".into(), status: "Loading your account…".into(),
                            });
                            let request = if client.oauth().full_session().is_some() { LoginRequest::LoginByOAuthSuccess(client, session, epoch) } else { LoginRequest::LoginBySSOSuccess(client, session) };
                            if let Err(failure)=sender.send(request).await {
                                if let LoginRequest::LoginByOAuthSuccess(client,..)=failure.0 {
                                    if persistence::credential_state::has_owner(&client) {
                                        let _ = persistence::credential_state::retire_candidate(&client).await;
                                    } else {
                                        let _=tokio::time::timeout(Duration::from_secs(8),crate::login::homeserver::logout_sdk(&client)).await;
                                    }
                                }
                                Cx::post_action(LoginAction::LoginFailure("Could not finish sign-in. Restart Rinx and try again.".into()));
                            }
                        }
                        Err(error) => {
                            Cx::post_action(LoginAction::SsoPending(false));
                            if crate::login::homeserver::is_oauth_cancelled(&error) {
                                Cx::post_action(LoginAction::Cancelled);
                            } else {
                                let message = if let Some(message) = crate::login::browser_credential_error_message(&error, false) {
                                    warning!("Local credential check failed before browser sign-in: {error}");
                                    message.to_owned()
                                } else {
                                    format!("Browser sign-in failed: {error}")
                                };
                                Cx::post_action(LoginAction::LoginFailure(message));
                            }
                        }
                    }
                }));
            }
            MatrixRequest::RegisterAccount { homeserver_url, username, password, token } => {
                if sso_task.as_ref().is_some_and(|task| !task.is_finished()) { continue; }
                let sender = login_sender.clone();
                sso_task = Some(crate::account_session::spawn(async move {
                    match run_registration(homeserver_url, username, password, token).await {
                        Ok((client, session)) => {
                            Cx::post_action(LoginAction::Status {
                                title: "Finishing registration".into(), status: "Loading your account…".into(),
                            });
                            if sender.send(LoginRequest::LoginBySSOSuccess(client, session)).await.is_err() {
                                Cx::post_action(LoginAction::LoginFailure("Could not finish registration. Restart Rinx and try signing in.".into()));
                            }
                        }
                        Err(error) => Cx::post_action(LoginAction::LoginFailure(format!("Registration failed: {error}"))),
                    }
                }));
            }
            MatrixRequest::CancelSsoLogin => {
                let had_mobile_oauth = crate::login::homeserver::cancel_pending_mobile_oauth();
                #[cfg(target_os = "ios")]
                cancel_active_sso_auth_session();
                if let Some(task) = sso_task.take() {
                    if had_mobile_oauth {
                        let handle = task.abort_handle();
                        if tokio::time::timeout(Duration::from_millis(250), task).await.is_err() {
                            handle.abort();
                        }
                    } else {
                        task.abort();
                        let _ = task.await;
                    }
                }
                Cx::post_action(LoginAction::SsoPending(false));
                Cx::post_action(LoginAction::Cancelled);
            }

            MatrixRequest::FetchAvatar { mxc_uri, on_fetched } => {
                let generation = crate::avatar_cache::generation();
                let Some(client) = get_client() else { continue };
                crate::account_session::spawn(async move {
                    // log!("Sending fetch avatar request for {mxc_uri:?}...");
                    let media_request = MediaRequestParameters {
                        source: MediaSource::Plain(mxc_uri.clone()),
                        format: AVATAR_THUMBNAIL_FORMAT.into(),
                    };
                    let res = crate::media_transport::fetch(&client, &media_request).await;
                    // log!("Fetched avatar for {mxc_uri:?}, succeeded? {}", res.is_ok());
                    on_fetched(AvatarUpdate { mxc_uri, generation, avatar_data: res.map(|v| v.into()) });
                });
            }

            MatrixRequest::FetchRoomAvatar { room_name_id } => {
                let Some(client) = get_client() else { continue };
                let Some(room) = client.get_room(room_name_id.room_id()) else {
                    log!("Skipping avatar fetch for unknown room {}", room_name_id.room_id());
                    continue;
                };
                spawn_fetch_room_avatar_inner(room, room_name_id);
            }

            MatrixRequest::FetchMedia { media_request, on_fetched, destination, update_sender } => {
                let scope = crate::media_cache::MediaFetchScope::capture();
                let Some(client) = get_client() else { continue };
                
                let _fetch_task = crate::account_session::spawn(async move {
                    // log!("Sending fetch media request for {media_request:?}...");
                    let res = crate::media_transport::fetch(&client, &media_request).await;
                    on_fetched(&destination, media_request, res, update_sender, scope);
                });
            }

            #[cfg(feature = "agent_chat")]
            MatrixRequest::SendAgentChatApprovalVerdict {
                claim,
                timeline_kind,
                content,
                bridge_user_id,
                source_event_id,
            } => {
                use crate::agent_chat::ApprovalVerdictResult;
                let room_id = timeline_kind.room_id().to_owned();
                let _send_verdict_task = crate::account_session::spawn(async move {
                    let Some((timeline, _sender)) = get_timeline_and_sender(&timeline_kind).await else {
                        claim.complete(crate::agent_chat::approval_state::SendResult::ConfirmedPreSendFailure);
                        log!("BUG: {timeline_kind} not found for send agent-chat approval verdict request");
                        return;
                    };
                    let room = timeline.room();
                    use crate::agent_chat::approval_state::SendResult;
                    let fail = |error: String, result: SendResult| {
                        claim.complete(result);
                        error!("Failed to send agent-chat approval verdict to {timeline_kind}: {error}");
                        Cx::post_action(ApprovalVerdictResult::Failed {
                            room_id: room_id.clone(),
                            source_event_id: source_event_id.clone(),
                            error,
                        });
                    };
                    if !claim.is_current(&room.client()) {claim.complete(SendResult::ConfirmedPreSendFailure); return;}
                    if let Err(error) = crate::room_encryption::confirmed_state(room).await {
                        fail(format!("could not check whether the room is encrypted: {error}"), SendResult::ConfirmedPreSendFailure);
                        return;
                    }
                    // The bridge may have registered a new device since our outbound session
                    // began; refresh its keys and rotate the session so it can decrypt this.
                    if let Err(error) = room.client().encryption().request_user_identity(&bridge_user_id).await {
                        fail(format!("could not refresh the bridge bot's device keys: {error}"), SendResult::ConfirmedPreSendFailure);
                        return;
                    }
                    if let Err(error) = room.discard_room_key().await {
                        fail(format!("could not rotate the room key: {error}"), SendResult::ConfirmedPreSendFailure);
                        return;
                    }
                    // Sent directly (not via the send queue) so no local-echo machinery
                    // or routing metadata can alter the verdict on its way out.
                    if !claim.is_current(&room.client()) {claim.complete(SendResult::ConfirmedPreSendFailure); return;}
                    let transaction_id: ruma::OwnedTransactionId = claim.transaction_id.clone().into();
                    let client = room.client();
                    let sending = room.send_raw("m.room.message", content).with_transaction_id(&transaction_id);
                    match claim.while_current(&client, sending).await {
                        Ok(Ok(_)) => {
                            claim.complete(SendResult::Sent);
                            log!("Sent agent-chat approval verdict to {timeline_kind}.");
                            Cx::post_action(ApprovalVerdictResult::Sent { room_id, source_event_id });
                        }
                        Ok(Err(error)) => fail(error.to_string(), SendResult::OutcomeUnknown),
                        Err(_) => {
                            // A request may have reached HTTP before cancellation.
                            // Keep the original claim until its outcome is known.
                            if crate::matrix_context::is_current(&client) {
                                fail("Approval expired or changed while preparing its encrypted reply.".into(), SendResult::OutcomeUnknown);
                            } else {
                                claim.complete(SendResult::OutcomeUnknown);
                            }
                        }
                    }
                });
            }

            MatrixRequest::SendAgainToAgents { room_id, event_id, thread_root, agents } => {
                let _send_again_task = crate::account_session::spawn(async move {
                    let pressed = agents.clone();
                    if let Err(again) = send_again_to_agents(&room_id, &event_id, thread_root, agents).await {
                        error!("Could not send a message again in {room_id}: {again:?}.");
                        let text = send_again_failed(&room_id, &event_id, &pressed, &again);
                        enqueue_popup_notification(crate::i18n::tr(text).to_string(), PopupKind::Error, Some(5.0));
                        Cx::post_action(SendAgainFailed { room_id, event_id });
                    }
                    SignalToUI::set_ui_signal();
                });
            }

            MatrixRequest::SendMessage {
                completion,
                routing,
                timeline_kind,
                message,
                replied_to,
                #[cfg(feature = "tsp")]
                sign_with_tsp,
            } => {
                // Spawn before resolving the timeline so slow cold-room hydration never
                // head-of-line blocks other Matrix requests.
                let _send_message_task = crate::account_session::spawn(async move {
                    let Some((timeline, sender)) = get_timeline_and_sender(&timeline_kind).await else {
                        log!("BUG: {timeline_kind} not found for send message request");
                        if let Some(completion) = completion {
                            completion.finish(ComposerSendOutcome::Failed);
                        }
                        return;
                    };
                    let report_failure = |message, replied_to, completion: Option<ComposerSendCompletion>| {
                        if let Some(completion) = completion {
                            completion.finish(ComposerSendOutcome::Failed);
                        } else {
                            let _ = sender.send(TimelineUpdate::SendFailedBeforeBeingQueued { message, replied_to });
                        }
                    };
                    log!("Sending message to {timeline_kind}...");
                    #[cfg(feature = "tsp")]
                    let mut routing = routing;
                    let message = {
                        #[cfg(not(feature = "tsp"))] {
                            message
                        }

                        #[cfg(feature = "tsp")] {
                            if sign_with_tsp {
                                log!("Signing message with TSP...");
                                match serde_json::to_vec(&message) {
                                    Ok(message_bytes) => {
                                        log!("Serialized message to bytes, length {}", message_bytes.len());
                                        match crate::tsp::sign_anycast_with_default_vid(&message_bytes) {
                                            Ok(signed_msg) => {
                                                log!("Successfully signed message with TSP, length {}", signed_msg.len());
                                                use matrix_sdk::ruma::serde::Base64;
                                                // Keep the extension in the SDK extra-content map so upstream
                                                // Ruma types can be used without a custom fork.
                                                routing.get_or_insert_default().insert(
                                                    "org.robius.tsp_signature".into(),
                                                    serde_json::Value::String(Base64::<ruma::serde::base64::Standard>::new(signed_msg).encode()),
                                                );
                                            }
                                            Err(e) => {
                                                error!("Failed to sign message with TSP: {e:?}");
                                                enqueue_popup_notification(
                                                    format!("Failed to sign message with TSP: {e}"),
                                                    PopupKind::Error,
                                                    None,
                                                );
                                                report_failure(message, replied_to, completion);
                                                SignalToUI::set_ui_signal();
                                                return;
                                            }
                                        }
                                    }
                                    Err(e) => {
                                        error!("Failed to serialize message to bytes for TSP signing: {e:?}");
                                        enqueue_popup_notification(
                                            format!("Failed to serialize message for TSP signing: {e}"),
                                            PopupKind::Error,
                                            None,
                                        );
                                        report_failure(message, replied_to, completion);
                                        SignalToUI::set_ui_signal();
                                        return;
                                    }
                                }
                            }
                            message
                        }
                    };

                    if let Err(error) = crate::room_encryption::confirmed_state(timeline.room()).await {
                        error!("Could not check the encryption of {timeline_kind} before sending: {error:?}");
                        enqueue_popup_notification(crate::i18n::tr(crate::room_encryption::UNCONFIRMED).to_string(), PopupKind::Error, None);
                        report_failure(message, replied_to, completion);
                        SignalToUI::set_ui_signal();
                        return;
                    }

                    #[cfg(feature = "agent_chat")]
                    if let Err(error) = crate::agent_chat::encrypted_send::ensure_ready(timeline.room(), &message).await {
                        warning!("Pre-send Agent E2EE check rejected message in {timeline_kind}: {error}");
                        enqueue_popup_notification(crate::i18n::tr(error).to_string(), PopupKind::Error, None);
                        report_failure(message, replied_to, completion);
                        SignalToUI::set_ui_signal();
                        return;
                    }

                    let r_or_m = if replied_to.is_some() { "reply" } else { "message" };
                    let content: AnyMessageLikeEventContent = if let Some(reply) = &replied_to {
                        let reply = Reply {
                            event_id: reply.event_id.clone(),
                            enforce_thread: reply.enforce_thread,
                            add_mentions: reply.add_mentions,
                        };
                        match timeline.room().make_reply_event(message.clone().into(), reply).await {
                            Ok(content) => content.into(),
                            Err(_e) => {
                                error!("Failed to build reply content to send to {timeline_kind}: {_e:?}");
                                enqueue_popup_notification(format!("Failed to send reply: {_e}"), PopupKind::Error, None);
                                report_failure(message, replied_to, completion);
                                SignalToUI::set_ui_signal();
                                return;
                            }
                        }
                    } else {
                        message.clone().into()
                    };
                    match timeline.send_with_extra_content(content, routing).await {
                        Ok(handle) => {
                            if let Some(mut completion) = completion {
                                if let Some(id) = completion.typing_id.take() {
                                    Cx::post_action(crate::home::agent_typing::Queued {
                                        id, transaction: Some(handle.transaction_id().to_string()),
                                    });
                                }
                                completion.finish(ComposerSendOutcome::Queued);
                            }
                            log!("Queued {r_or_m} for {timeline_kind}.");
                        }
                        Err(_e) => {
                            error!("Failed to send {r_or_m} to {timeline_kind}: {_e:?}");
                            enqueue_popup_notification(format!("Failed to send {r_or_m}: {_e}"), PopupKind::Error, None);
                            report_failure(message, replied_to, completion);
                        }
                    }
                    SignalToUI::set_ui_signal();
                });
            }

            MatrixRequest::SendAttachment {
                upload_id,
                upload,
            } => {
                let timeline_kind = upload.timeline_kind.clone();
                let _send_attachment_task = crate::account_session::spawn(async move {
                    let Some((timeline, sender)) = get_timeline_and_sender(&timeline_kind).await else {
                        log!("BUG: {timeline_kind} not found for send attachment request");
                        enqueue_popup_notification(
                            "Cannot upload file: timeline not available.",
                            PopupKind::Error,
                            None,
                        );
                        SignalToUI::set_ui_signal();
                        return;
                    };
                    let _ = send_single_attachment(&timeline, &sender, upload_id, upload, false).await;
                });
            }

            MatrixRequest::SendComposerBatch {
                completion,
                timeline_kind,
                uploads,
                trailing_message,
            } => {
                let _send_batch_task = crate::account_session::spawn(async move {
                    let Some((timeline, sender)) = get_timeline_and_sender(&timeline_kind).await else {
                        log!("BUG: {timeline_kind} not found for send composer batch request");
                        enqueue_popup_notification(
                            "Cannot upload file: timeline not available.",
                            PopupKind::Error,
                            None,
                        );
                        completion.finish(ComposerSendOutcome::FailedAfterUploads(0));
                        SignalToUI::set_ui_signal();
                        return;
                    };
                    let mut trailing_message = trailing_message;

                    // Verify room encryption state up front before starting any upload.
                    if let Err(error) = crate::room_encryption::confirmed_state(timeline.room()).await {
                        error!("Could not check the encryption of {timeline_kind} before sending batch: {error:?}");
                        enqueue_popup_notification(
                            crate::i18n::tr(crate::room_encryption::UNCONFIRMED).to_string(),
                            PopupKind::Error,
                            None,
                        );
                        completion.finish(ComposerSendOutcome::FailedAfterUploads(0));
                        SignalToUI::set_ui_signal();
                        return;
                    }

                    // Validate TSP signing and agent E2EE readiness BEFORE uploading any image
                    // so we never leave orphaned image uploads behind a rejected message.
                    if let Some(ref mut tm) = trailing_message {
                        #[cfg(feature = "tsp")]
                        if tm.sign_with_tsp {
                            match serde_json::to_vec(&tm.message) {
                                Ok(message_bytes) => match crate::tsp::sign_anycast_with_default_vid(&message_bytes) {
                                    Ok(signed_msg) => {
                                        use matrix_sdk::ruma::serde::Base64;
                                        tm.routing.get_or_insert_default().insert(
                                            "org.robius.tsp_signature".into(),
                                            serde_json::Value::String(
                                                Base64::<ruma::serde::base64::Standard>::new(signed_msg).encode(),
                                            ),
                                        );
                                    }
                                    Err(e) => {
                                        error!("Failed to sign message with TSP: {e:?}");
                                        enqueue_popup_notification(
                                            format!("Failed to sign message with TSP: {e}"),
                                            PopupKind::Error,
                                            None,
                                        );
                                        completion.finish(ComposerSendOutcome::FailedAfterUploads(0));
                                        SignalToUI::set_ui_signal();
                                        return;
                                    }
                                },
                                Err(e) => {
                                    error!("Failed to serialize message to bytes for TSP signing: {e:?}");
                                    enqueue_popup_notification(
                                        format!("Failed to serialize message for TSP signing: {e}"),
                                        PopupKind::Error,
                                        None,
                                    );
                                    completion.finish(ComposerSendOutcome::FailedAfterUploads(0));
                                    SignalToUI::set_ui_signal();
                                    return;
                                }
                            }
                        }

                        #[cfg(feature = "agent_chat")]
                        if let Err(error) = crate::agent_chat::encrypted_send::ensure_ready(timeline.room(), &tm.message).await {
                            warning!("Pre-send Agent E2EE check rejected attachment message in {timeline_kind}: {error}");
                            enqueue_popup_notification(
                                crate::i18n::tr(error).to_string(),
                                PopupKind::Error,
                                None,
                            );
                            completion.finish(ComposerSendOutcome::FailedAfterUploads(0));
                            SignalToUI::set_ui_signal();
                            return;
                        }
                    }

                    // Send each staged attachment sequentially, awaiting `SentEvent` before
                    // moving on to the next attachment or the trailing text turn.
                    let mut sent_uploads = 0usize;
                    for (upload_id, upload) in uploads {
                        if !send_single_attachment(&timeline, &sender, upload_id, upload, true).await {
                            completion.finish(ComposerSendOutcome::FailedAfterUploads(sent_uploads));
                            SignalToUI::set_ui_signal();
                            return;
                        }
                        sent_uploads += 1;
                    }

                    // Only after every attachment is committed (or queued offline) do we send the trailing text.
                    if let Some(tm) = trailing_message {
                        let r_or_m = if tm.replied_to.is_some() { "reply" } else { "message" };
                        let content: AnyMessageLikeEventContent = if let Some(reply) = &tm.replied_to {
                            let reply = Reply {
                                event_id: reply.event_id.clone(),
                                enforce_thread: reply.enforce_thread,
                                add_mentions: reply.add_mentions,
                            };
                            match timeline.room().make_reply_event(tm.message.clone().into(), reply).await {
                                Ok(content) => content.into(),
                                Err(e) => {
                                    error!("Failed to build reply content to send to {timeline_kind}: {e:?}");
                                    enqueue_popup_notification(
                                        format!("Failed to send reply: {e}"),
                                        PopupKind::Error,
                                        None,
                                    );
                                    completion.finish(ComposerSendOutcome::FailedAfterUploads(sent_uploads));
                                    SignalToUI::set_ui_signal();
                                    return;
                                }
                            }
                        } else {
                            tm.message.clone().into()
                        };
                        match timeline.send_with_extra_content(content, tm.routing).await {
                            Ok(_send_handle) => {
                                completion.finish(ComposerSendOutcome::Queued);
                                log!("Queued trailing {r_or_m} for {timeline_kind}.");
                            }
                            Err(e) => {
                                error!("Failed to send trailing {r_or_m} to {timeline_kind}: {e:?}");
                                enqueue_popup_notification(
                                    format!("Failed to send {r_or_m}: {e}"),
                                    PopupKind::Error,
                                    None,
                                );
                                completion.finish(ComposerSendOutcome::FailedAfterUploads(sent_uploads));
                            }
                        }
                        SignalToUI::set_ui_signal();
                    } else {
                        completion.finish(ComposerSendOutcome::Queued);
                        SignalToUI::set_ui_signal();
                    }
                });
            }
            MatrixRequest::ReadReceipt { timeline_kind, event_id, receipt_type } => {
                // The own_user_read_receipts subscriber refreshes unread counts, but only while
                // the room stays open, so a receipt sent just before switching away refreshes
                // the rooms list here too.
                let _send_rr_task = crate::account_session::spawn(async move {
                    let Some((timeline, sender)) = get_timeline_and_sender(&timeline_kind).await else {
                        log!("BUG: {timeline_kind} not found when sending read receipt, {event_id}");
                        return;
                    };
                    match timeline.send_single_receipt(receipt_type.clone(), event_id.clone()).await {
                        Ok(sent) => {
                            log!("{} {receipt_type} read receipt to {timeline_kind} for event {event_id}", if sent { "Sent" } else { "Already sent" });
                            if let TimelineKind::MainRoom { room_id } = &timeline_kind
                                && matches!(receipt_type, ReceiptType::Read | ReceiptType::ReadPrivate)
                            {
                                let latest_event_id = timeline.latest_event_id().await;
                                let unread = unread_counts_after_read_receipt(
                                    &event_id,
                                    latest_event_id.as_deref(),
                                    timeline.room().num_unread_messages(),
                                    timeline.room().num_unread_mentions(),
                                );
                                if sender.send(TimelineUpdate::NewUnreadMessagesCount(UnreadMessageCount::Known(unread.0))).is_ok() {
                                    SignalToUI::set_ui_signal();
                                }
                                // The marked-unread flag is the SetUnreadFlag request's to clear:
                                // a main-thread receipt leaves the server's flag as it is.
                                enqueue_rooms_list_update(RoomsListUpdate::UpdateNumUnreadMessages {
                                    room_id: room_id.clone(),
                                    is_marked_unread: None,
                                    unread_messages: UnreadMessageCount::Known(unread.0),
                                    unread_mentions: unread.1,
                                });
                            }
                        }
                        Err(_e) => {
                            error!("Failed to send {receipt_type} read receipt to {timeline_kind} for event {event_id}; error: {_e:?}");
                            // Tell the RoomScreen to forget that it sent this read receipt so it can retry later.
                            if sender.send(TimelineUpdate::ReadReceiptSendFailed { receipt_type, event_id }).is_ok() {
                                SignalToUI::set_ui_signal();
                            }
                        }
                    }
                });
            },

            MatrixRequest::GetUserReadReceipt { timeline_kind, user_id } => {
                let _get_rr_task = crate::account_session::spawn(async move {
                    let Some((timeline, sender)) = get_timeline_and_sender(&timeline_kind).await else {
                        error!("BUG: {timeline_kind} not found when getting read receipt of user {user_id}");
                        enqueue_popup_notification(
                            format!("Couldn't look up read receipts in this {}.", timeline_kind.desc()),
                            PopupKind::Error,
                            Some(5.0),
                        );
                        return;
                    };
                    let mut event_id = timeline.latest_user_read_receipt_timeline_event_id(&user_id).await;
                    if event_id.is_none() {
                        // Some timeline events aren't separately visible, like edits or reactions,
                        // so we try to find the event that this receipt is shown *on*, e.g., the reacted-to event.
                        let mut candidates = vec![timeline.latest_user_read_receipt(&user_id).await];
                        if timeline_kind.thread_root_event_id().is_none() {
                            let room = timeline.room();
                            for receipt_type in [ReceiptEventType::Read, ReceiptEventType::ReadPrivate] {
                                candidates.push(
                                    room.load_user_receipt(receipt_type, &ReceiptThread::Unthreaded, &user_id).await.ok().flatten()
                                );
                            }
                        }
                        // find the latest (newest) event from the list of candidates
                        event_id = candidates.into_iter().flatten()
                            .max_by_key(|(_, receipt)| receipt.ts)
                            .map(|(ev_id, _)| ev_id);

                        if let Some(ev_id) = event_id {
                            event_id = Some(resolve_receipt_target(
                                timeline.room(),
                                ev_id,
                                timeline_kind.thread_root_event_id().is_some(),
                            ).await);
                        }
                    }
                    if sender.send(TimelineUpdate::UserReadReceiptFetched { user_id, event_id }).is_err() {
                        error!("Failed to send fetched user read receipt to UI for {timeline_kind}");
                    }
                    SignalToUI::set_ui_signal();
                });
            },

            MatrixRequest::GetRoomPowerLevels { room_id } => {
                let Some(client) = get_client() else { continue };
                let Some(room) = client.get_room(&room_id) else { continue };
                let Some(user_id) = client.user_id().map(ToOwned::to_owned) else { continue };
                let epoch = crate::account_session::epoch();
                crate::account_session::spawn(async move {
                    match room.power_levels().await {
                        Ok(levels) => publish_user_power_levels(
                            room_id, UserPowerLevels::from(&levels, &user_id), epoch,
                        ),
                        Err(error) => error!("Failed to fetch room power levels for {room_id}: {error:?}"),
                    }
                });
            },

            MatrixRequest::EndPoll { room_id, poll_event_id, text } => {
                use matrix_sdk::ruma::events::poll::unstable_end::UnstablePollEndEventContent;
                let Some(room) = get_client().and_then(|c| c.get_room(&room_id)) else {
                    enqueue_popup_notification(crate::i18n::tr("Could not send poll update."), PopupKind::Error, Some(5.0));
                    continue;
                };
                crate::account_session::spawn(async move {
                    if let Err(error) = room.send(UnstablePollEndEventContent::new(text, poll_event_id)).await {
                        error!("Poll end failed: {error}");
                        enqueue_popup_notification(crate::i18n::tr("Could not send poll update."), PopupKind::Error, Some(5.0));
                    }
                });
            }

            MatrixRequest::SendPollResponse { room_id, poll_event_id, selections } => {
                use matrix_sdk::ruma::events::poll::unstable_response::UnstablePollResponseEventContent;
                let Some(room) = get_client().and_then(|c| c.get_room(&room_id)) else {
                    enqueue_popup_notification(crate::i18n::tr("Could not send poll update."), PopupKind::Error, Some(5.0));
                    continue;
                };
                crate::account_session::spawn(async move {
                    if let Err(error) = room.send(UnstablePollResponseEventContent::new(selections, poll_event_id)).await {
                        error!("Poll response failed: {error}");
                        enqueue_popup_notification(crate::i18n::tr("Could not send poll update."), PopupKind::Error, Some(5.0));
                    }
                });
            }

            MatrixRequest::ToggleReaction { timeline_kind, timeline_event_id, reaction } => {
                let _toggle_reaction_task = crate::account_session::spawn(async move {
                    let Some(timeline) = get_timeline(&timeline_kind).await else {
                        log!("BUG: {timeline_kind} not found for toggle reaction request");
                        return;
                    };
                    log!("Sending toggle reaction {reaction:?} to {timeline_kind}: ...");
                    match timeline.toggle_reaction(&timeline_event_id, &reaction).await {
                        Ok(_send_handle) => {
                            log!("Sent toggle reaction {reaction:?} to {timeline_kind}.");
                            SignalToUI::set_ui_signal();
                        },
                        Err(_e) => error!("Failed to send toggle reaction to {timeline_kind}; error: {_e:?}"),
                    }
                });
            },

            MatrixRequest::RedactMessage { timeline_kind, timeline_event_id, reason } => {
                let _redact_task = crate::account_session::spawn(async move {
                    let Some(timeline) = get_timeline(&timeline_kind).await else {
                        log!("BUG: {timeline_kind} not found for redact message request");
                        return;
                    };
                    match timeline.redact(&timeline_event_id, reason.as_deref()).await {
                        Ok(()) => log!("Requested redaction of {timeline_event_id:?} in {timeline_kind}."),
                        Err(e) => {
                            error!("Failed to redact message in {timeline_kind}; error: {e:?}");
                            let msg = match (&timeline_event_id, &e) {
                                (TimelineEventItemId::TransactionId(_), matrix_sdk_ui::timeline::Error::RedactError(RedactError::InvalidLocalEchoState)) =>
                                    "This message was already sent, so it can't be cancelled. You can delete it instead.".to_string(),
                                (TimelineEventItemId::TransactionId(_), e) => format!("Couldn't cancel sending this message: {e}"),
                                (_, e) => format!("Failed to redact message. Error: {e}"),
                            };
                            enqueue_popup_notification(msg, PopupKind::Error, Some(8.0));
                        }
                    }
                });
            },

            MatrixRequest::Report {target, reason} => {
                let Some(client) = get_client() else {continue};
                let _task = crate::account_session::spawn(moderation::report(client, target, reason));
            }
            MatrixRequest::ModerateMember {moderation, reason} => {
                let Some(client) = get_client() else {continue};
                let _task = crate::account_session::spawn(moderation::moderate_member(client, moderation, reason));
            }
            MatrixRequest::GetMemberAbilities {room_id, user_id} => {
                let Some(client) = get_client() else {continue};
                let _task = crate::account_session::spawn(moderation::fetch_member_abilities(client, room_id, user_id));
            }
            MatrixRequest::RetrySend { timeline_kind, timeline_event_id } => {
                let _retry_task = crate::account_session::spawn(async move {
                    let Some(timeline) = get_timeline(&timeline_kind).await else {
                        log!("BUG: {timeline_kind} not found for retry send request");
                        return;
                    };
                    let items = timeline.items().await;
                    let event_tl_item = items.iter().rev()
                        .find_map(|item| item.as_event().filter(|ev| ev.identifier() == timeline_event_id));
                    let send_handle = match event_tl_item.map(|ev| (ev, ev.send_state())) {
                        Some((ev, Some(EventSendState::SendingFailed { .. }))) => ev.local_echo_send_handle(),
                        Some((_, Some(EventSendState::NotSentYet { .. }))) => {
                            enqueue_popup_notification("This message is already being sent.", PopupKind::Info, Some(5.0));
                            return;
                        }
                        _ => None,
                    };
                    let Some(send_handle) = send_handle else {
                        enqueue_popup_notification("This message was already sent.", PopupKind::Info, Some(5.0));
                        return;
                    };
                    if let Err(e) = send_handle.unwedge().await {
                        error!("Failed to retry sending{timeline_event_id:?} in {timeline_kind}: {e:?}");
                        enqueue_popup_notification(format!("Couldn't retry sending: {e}"), PopupKind::Error, Some(8.0));
                        return;
                    }
                    // We still need to re-enable the send queue, since `unwedge()` doesn't do that itself
                    timeline.room().send_queue().set_enabled(true);
                    if is_offline() {
                        enqueue_popup_notification(
                            "You're offline. This message will be re-sent automatically when you're back online.",
                            PopupKind::Warning,
                            Some(7.0),
                        );
                    }
                    SignalToUI::set_ui_signal();
                });
            },

            MatrixRequest::PinEvent { timeline_kind, event_id, pin } => {
                let _pin_task = crate::account_session::spawn(async move {
                    let Some((timeline, sender)) = get_timeline_and_sender(&timeline_kind).await else {
                        log!("BUG: {timeline_kind} not found for pin event request");
                        return;
                    };
                    let room = timeline.room();
                    let result = if pin {
                        room.pin_event(&event_id).await
                    } else {
                        room.unpin_event(&event_id).await
                    };
                    match sender.send(TimelineUpdate::PinResult { event_id, pin, result }) {
                        Ok(_) => SignalToUI::set_ui_signal(),
                        Err(_) => log!("Failed to send UI update for pin event."),
                    }
                });
            }

            MatrixRequest::GetUrlPreview { url, on_fetched, destination, update_sender } => {
                let _fetch_url_preview_task = crate::account_session::spawn(async move {
                    let result: Result<LinkPreviewData, UrlPreviewError> = async {
                        let client = get_client().ok_or(UrlPreviewError::ClientNotAvailable)?;
                        let request = get_media_preview::v1::Request::new(url);
                        let response = client.send(request).await.map_err(UrlPreviewError::Request)?;
                        match response.data {
                            Some(raw) => serde_json::from_str::<LinkPreviewData>(raw.get())
                                .map_err(UrlPreviewError::Json),
                            None => Ok(LinkPreviewData::default()),
                        }
                    }.await;

                    on_fetched(destination, result, update_sender);
                    SignalToUI::set_ui_signal();
                });
            }

            MatrixRequest::DownloadMedia { media_source, filename: _, max_bytes, on_download_result } => {
                use crate::shared::attachment_download::{enqueue_already_downloading_notification, MediaDownloadResult};
            
                // Note: in this code block, we always want to call `on_download_result` with any error.

                let Some(client) = get_client() else {
                    on_download_result(MediaDownloadResult::Failed("Matrix client is not available".to_string()));
                    continue;
                };
                let mxc_uri = media_source_mxc(&media_source).clone();
                // Only allow a given MxcUri to be downloaded once at a time.
                if download_tasks.lock().unwrap().contains_key(&mxc_uri) {
                    enqueue_already_downloading_notification();
                    on_download_result(MediaDownloadResult::Cancelled);
                    continue;
                }
                let (abort_handle, abort_registration) = futures_util::future::AbortHandle::new_pair();
                let download_tasks2 = download_tasks.clone();
                let mxc_uri2 = mxc_uri.clone();
                let download_future = async move {
                    let result = crate::attachment_transport::download(
                        client, media_source, max_bytes, crate::account_session::epoch()
                    ).await;
                    let active = download_tasks2.lock().unwrap().remove(&mxc_uri2);
                    if let Some(active) = active {
                        (active.on_download_result)(match result {
                            Ok(file) => MediaDownloadResult::Downloaded(file),
                            Err(error) => MediaDownloadResult::Failed(error),
                        });
                    }
                };
                
                let download_tasks3 = download_tasks.clone();
                let mxc_uri3 = mxc_uri.clone();
                download_tasks.lock().unwrap().insert(
                    mxc_uri,
                    ActiveDownload { abort_handle, on_download_result },
                );
                crate::account_session::spawn(async move {
                    if Abortable::new(download_future, abort_registration).await.is_err() {
                        let active = download_tasks3.lock().unwrap().remove(&mxc_uri3);
                        if let Some(active) = active {
                            (active.on_download_result)(MediaDownloadResult::Cancelled);
                        }
                    }
                });
            }

            MatrixRequest::CancelDownload(mxc) => {
                if let Some(active) = download_tasks.lock().unwrap().get(&mxc) {
                    active.abort_handle.abort();
                }
            }

        }
    }

    error!("matrix_worker_task task ended unexpectedly");
    bail!("matrix_worker_task task ended unexpectedly")
}


/// Returns the global Tokio runtime, creating it on first use.
pub(crate) fn backend_runtime() -> &'static tokio::runtime::Runtime {
    /// The single global Tokio runtime that is used by all async tasks.
    static TOKIO_RUNTIME: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
        // Native management dispatch reserves over 2 MiB of stack temporaries
        // in debug builds, before polling its nested SDK futures. Tokio's 2 MiB
        // default aborts when opening Hagency; allow headroom for that call tree.
        #[cfg(any(target_os = "ios", target_os = "android", target_env = "ohos"))]
        const MAX_BLOCKING_THREADS: usize = 8;
        #[cfg(not(any(target_os = "ios", target_os = "android", target_env = "ohos")))]
        const MAX_BLOCKING_THREADS: usize = 24;
        tokio::runtime::Builder::new_multi_thread()
            .thread_stack_size(8 * 1024 * 1024)
            .worker_threads(std::thread::available_parallelism().map_or(2, usize::from).min(4))
            .max_blocking_threads(MAX_BLOCKING_THREADS)
            .enable_all()
            .build()
            .expect("Failed to create Tokio runtime")
    });

    &TOKIO_RUNTIME
}

/// The sender used by [`submit_async_request`] to send requests to the async worker thread.
/// Currently there is only one, but it can be cloned if we need more concurrent senders.
static REQUEST_SENDER: Mutex<Option<UnboundedSender<(u64, MatrixRequest)>>> = Mutex::new(None);

/// Handle to the in-flight `ASWebAuthenticationSession` paired with an optional
/// mobile OAuth session ID. Set when the auth sheet is presented, cleared by
/// the completion callback or by [`cancel_active_sso_auth_session`].
#[cfg(target_os = "ios")]
static ACTIVE_SSO_AUTH_SESSION: Mutex<
    Option<(Option<u64>, robius_web_auth_session::AuthSessionHandle)>,
> = Mutex::new(None);

/// Dismiss the iOS auth sheet. The completion callback fires with
/// `UserCancelled`, which surfaces as cancellation and resets all
/// auth state so the next attempt works. No-op if nothing's running.
#[cfg(target_os = "ios")]
pub fn cancel_active_sso_auth_session() {
    let handle = ACTIVE_SSO_AUTH_SESSION
        .lock()
        .ok()
        .and_then(|mut slot| slot.take().map(|(_, handle)| handle));
    if let Some(handle) = handle {
        handle.cancel();
    }
}

#[cfg(target_os = "ios")]
fn clear_active_sso_auth_session_for(session_id: Option<u64>) {
    if let Ok(mut slot) = ACTIVE_SSO_AUTH_SESSION.lock() {
        if slot.as_ref().is_some_and(|(active_id, _)| *active_id == session_id) {
            *slot = None;
        }
    }
}

#[cfg(target_os = "ios")]
fn cancel_active_sso_auth_session_for(session_id: u64) {
    let handle = ACTIVE_SSO_AUTH_SESSION.lock().ok().and_then(|mut slot| {
        if slot
            .as_ref()
            .is_some_and(|(active_id, _)| *active_id == Some(session_id))
        {
            slot.take().map(|(_, handle)| handle)
        } else {
            None
        }
    });
    if let Some(handle) = handle {
        handle.cancel();
    }
}

#[cfg(target_os = "ios")]
fn start_ios_oauth_auth_session(auth_url: &str, session_id: u64) -> Result<()> {
    cancel_active_sso_auth_session();
    let handle = robius_web_auth_session::AuthSession::new(
        auth_url,
        crate::login::homeserver::MOBILE_OAUTH_CALLBACK_SCHEME,
    )
    .start(move |result| {
        clear_active_sso_auth_session_for(Some(session_id));
        match result {
            Ok(callback_url_str) => {
                crate::login::homeserver::complete_mobile_oauth_session(
                    session_id,
                    Ok(callback_url_str),
                );
            }
            Err(robius_web_auth_session::Error::UserCancelled) => {
                crate::login::homeserver::complete_mobile_oauth_session(
                    session_id,
                    Err(crate::login::homeserver::MobileOAuthError::cancelled()),
                );
            }
            Err(error) => {
                crate::login::homeserver::complete_mobile_oauth_session(
                    session_id,
                    Err(crate::login::homeserver::MobileOAuthError::failed(format!(
                        "ASWebAuthenticationSession failed: {error}"
                    ))),
                );
            }
        }
    })
    .map_err(|error| anyhow!("Failed to start ASWebAuthenticationSession: {error}"))?;
    if crate::login::homeserver::is_mobile_oauth_session_pending(session_id) {
        if let Ok(mut slot) = ACTIVE_SSO_AUTH_SESSION.lock() {
            *slot = Some((Some(session_id), handle));
        }
    } else {
        handle.cancel();
    }
    Ok(())
}

/// Blocks the current thread until the given future completes.
///
/// ## Warning
/// This should be used with caution, especially on the main UI thread,
/// as blocking a thread prevents it from handling other events or running other tasks.
pub fn block_on_async_with_timeout<T>(
    timeout: Option<Duration>,
    async_future: impl Future<Output = T>,
) -> Result<T, Elapsed> {
    let rt = backend_runtime().handle().clone();

    if let Some(timeout) = timeout {
        rt.block_on(async {
            tokio::time::timeout(timeout, async_future).await
        })
    } else {
        Ok(rt.block_on(async_future))
    }
}


/// The primary initialization routine for starting the Matrix client sync
/// and the async tokio runtime.
///
/// Returns a handle to the Tokio runtime that is used to run async background tasks.
pub fn start_matrix_tokio() -> Result<tokio::runtime::Handle> {
    let rt_handle = backend_runtime().handle().clone();

    let rt = rt_handle.clone();
    // Spawn the main async task that drives the Matrix client SDK and
    // monitors the related background tasks.
    rt_handle.spawn(start_matrix_client_login_and_sync(rt));

    Ok(rt_handle)
}


/// A tokio::watch channel sender for sending requests from the RoomScreen UI widget
/// to the corresponding background async task for that room (its `timeline_subscriber_handler`).
pub type TimelineRequestSender = watch::Sender<TimelineRequest>;

/// Details of current requests that the RoomScreen UI has made of the background timeline subscriber task.
pub struct TimelineRequest {
    /// Pending backwards-pagination-until-event requests (jump to a specific event).
    pub backwards_paginate: Vec<BackwardsPaginateUntilEventRequest>,
    /// Whether this timeline is currently open in the UI.
    ///
    /// The timeline subscriber stops sending updates while it's closed,
    /// and when it gets re-opened, it sends one catch-up update.
    pub is_timeline_open: bool,
}

/// The return type for [`take_timeline_endpoints()`].
///
/// This primarily contains endpoints for channels of communication
/// between the timeline UI (`RoomScreen`] and the background worker tasks.
/// If the relevant room was tombstoned, this also includes info about its successor room.
pub struct TimelineEndpoints {
    pub update_sender: crate::timeline_updates::Sender,
    pub update_receiver: crate::timeline_updates::Receiver,
    pub request_sender: TimelineRequestSender,
    pub successor_room: Option<SuccessorRoom>,
    pub is_encrypted: bool,
}

/// The state of a timeline's background subscriber task.
///
/// For efficiency's sake, tasks aren't spawned until the timeline is opened.
enum TimelineSubscriber {
    /// The timeline (room or thread) hasn't been opened yet, so its background subscriber task isn't running.
    NotStarted {
        request_receiver: watch::Receiver<TimelineRequest>,
    },
    /// The timeline's background subscriber task is running, meaning the room has been opened at least once.
    Running(JoinHandle<()>),
}

/// Info about a timeline for a joined room or a thread in a joined room.
struct PerTimelineDetails {
    /// A shared reference to a room's main timeline or thread's timeline of events.
    timeline: Arc<Timeline>,
    /// A clone-able sender for updates to this timeline.
    timeline_update_sender: crate::timeline_updates::Sender,
    /// A tuple of two separate channel endpoints that can only be taken *once* by the main UI thread:
    /// 1. The single receiver that can receive updates from this timeline.
    ///    * When a new room is joined (or a thread is opened), an unbounded crossbeam channel will be created
    ///      and its sender given to a background task (the `timeline_subscriber_handler()`)
    ///      that enqueues timeline updates as it receives timeline vector diffs from the server.
    ///    * The UI thread can take ownership of this update receiver in order to receive updates
    ///      to this room or thread timeline, but only one receiver can exist at a time.
    /// 2. The sender that can send requests to the background timeline subscriber handler,
    ///    e.g., to watch for a specific event to be prepended to the timeline (via back pagination).
    timeline_singleton_endpoints: Option<(
        crate::timeline_updates::Receiver,
        TimelineRequestSender,
    )>,
    /// The backend subscriber task that handles updates to this timeline and sends them to the UI.
    timeline_subscriber: TimelineSubscriber,
    request_sender: TimelineRequestSender,
    last_used: u64,
    created_at: std::time::Instant,
}
impl PerTimelineDetails {
    /// Starts the background subscriber task for this timeline, if one wasn't already running.
    fn ensure_subscriber_started(&mut self) {
        let request_receiver = match &self.timeline_subscriber {
            TimelineSubscriber::NotStarted { request_receiver } => request_receiver.clone(),
            TimelineSubscriber::Running(_) => return,
        };
        // this fn might be called from a regular OS thread with no async context, so don't use `Handle::spawn()`
        let task = crate::account_session::spawn(timeline_subscriber_handler(
            self.timeline.clone(),
            self.timeline_update_sender.clone(),
            request_receiver,
            // a thread timeline will already have spawned its subscriber task at creation,
            // so we can only reach this point for a main room timeline.
            None,
        ));
        self.timeline_subscriber = TimelineSubscriber::Running(task);
    }
}
impl Drop for PerTimelineDetails {
    fn drop(&mut self) {
        if let TimelineSubscriber::Running(task) = &self.timeline_subscriber {
            task.abort();
        }
    }
}

struct JoinedRoomDetails {
    /// The room ID of this joined room.
    room_id: OwnedRoomId,
    /// Details about the main timeline for this room.
    room: Room,
    main_timeline: Option<PerTimelineDetails>,
    evicted_senders: HashMap<TimelineKind, EvictedTimeline>,
    /// Thread-focused timelines for this room, keyed by thread root event ID.
    thread_timelines: HashMap<OwnedEventId, PerTimelineDetails>,
    /// The set of thread timelines currently being created, to avoid duplicate in-flight work.
    pending_thread_timelines: HashSet<OwnedEventId>,
    /// A drop guard for the event handler that represents a subscription to typing notices for this room.
    typing_notice_subscriber: Option<EventHandlerDropGuard>,
    /// A drop guard for the event handler that represents a subscription to pinned events for this room.
    pinned_events_subscriber: Option<EventHandlerDropGuard>,
    identity_resets_subscriber: Option<JoinHandle<()>>,
    auxiliary_tasks: Vec<tokio::task::AbortHandle>,
}
impl Drop for JoinedRoomDetails {
    fn drop(&mut self) {
        log!("Dropping JoinedRoomDetails for room {}", self.room_id);
        // main_timeline and each thread_timelines entry abort their own task via
        // PerTimelineDetails::Drop, so just tear down the room-level subscriptions here.
        drop(self.typing_notice_subscriber.take());
        drop(self.pinned_events_subscriber.take());
        if let Some(task) = self.identity_resets_subscriber.take() { task.abort(); }
        for task in self.auxiliary_tasks.drain(..) { task.abort(); }
    }
}
impl JoinedRoomDetails {
    /// Returns the update senders for this room's main timeline and all of its thread timelines.
    fn all_timeline_update_senders(&self) -> Vec<crate::timeline_updates::Sender> {
        self.main_timeline.iter()
            .chain(self.thread_timelines.values())
            .map(|d| d.timeline_update_sender.clone())
            .collect()
    }
}

/// Tells the open timelines of a room that its stored member list was loaded again,
/// so that each one reads the list anew.
pub(crate) fn room_members_reloaded(room_id: &RoomId) {
    let senders = ALL_JOINED_ROOMS.lock().unwrap().get(room_id)
        .map(JoinedRoomDetails::all_timeline_update_senders)
        .unwrap_or_default();
    if senders.is_empty() { return; }
    for sender in &senders {
        let _ = sender.send(TimelineUpdate::RoomMembersSynced);
    }
    SignalToUI::set_ui_signal();
}


/// A const-compatible hasher, used for `static` items containing `HashMap`s or `HashSet`s.
type ConstHasher = BuildHasherDefault<FxHasher>;

/// Information about all joined rooms that our client currently know about.
/// We use a `HashMap` for O(1) lookups, as this is accessed frequently (e.g. every timeline update).
static ALL_JOINED_ROOMS: Mutex<HashMap<OwnedRoomId, JoinedRoomDetails, ConstHasher>> = Mutex::new(HashMap::with_hasher(BuildHasherDefault::new()));

/// The diagnostic info gathered upon a [`MatrixRequest::GetRoomDiagnostics`] request.
///
/// This is *NOT* a widget action.
#[derive(Debug)]
pub struct RoomDiagnosticsReady {
    pub text: String,
}

/// Tells any RoomScreen showing this room that its backend timeline was recreated,
/// so it needs to take and use the new channel endpoints.
///
/// This is *NOT* a widget action.
#[derive(Debug)]
pub struct TimelineEndpointsRecreated {
    pub room_id: OwnedRoomId,
}

/// Returns the timeline and timeline update sender for the given joined room/thread timeline.
fn get_per_timeline_details<'a>(
    all_joined_rooms: &'a mut HashMap<OwnedRoomId, JoinedRoomDetails, ConstHasher>,
    kind: &TimelineKind,
) -> Option<&'a mut PerTimelineDetails> {
    let room_info = all_joined_rooms.get_mut(kind.room_id())?;
    match kind {
        TimelineKind::MainRoom { .. } => room_info.main_timeline.as_mut(),
        TimelineKind::Thread { thread_root_event_id, .. } => room_info.thread_timelines.get_mut(thread_root_event_id),
    }
}

/// Obtains the lock on `ALL_JOINED_ROOMS` and returns the timeline for the given timeline kind.
async fn get_timeline(kind: &TimelineKind) -> Option<Arc<Timeline>> {
    if matches!(kind, TimelineKind::MainRoom {..}) { ensure_main_timeline(kind.room_id()).await?; }
    let result = get_per_timeline_details(ALL_JOINED_ROOMS.lock().unwrap().deref_mut(), kind)
        .map(|details| details.timeline.clone());
    if !has_timeline_interest(kind) { retire_hidden_timeline(kind); }
    result
}

/// A message could not be sent again: nothing went out for `event_id`.
///
/// This is *NOT* a widget action.
#[derive(Debug)]
pub struct SendAgainFailed {
    pub room_id: OwnedRoomId,
    pub event_id: OwnedEventId,
}

/// Why a message was not sent again.
#[derive(Debug, PartialEq)]
enum SendAgain {
    /// Nothing went out now; another try may work.
    Later,
    /// Its timeline has not loaded the message: a try works once it has,
    /// which waiting alone does not bring about.
    Unloaded,
    /// The message itself cannot be sent again: it is gone, or not the user's.
    Never,
}

/// How long a press of "Send again" may take to make its new message ready:
/// the timeline, the message as shown, the room's encryption and the
/// Agents' devices. Past it nothing goes out and the press is taken back
/// (`SendAgain::Later`), so a request that hangs never leaves the message
/// with neither an offer nor an error.
const SEND_AGAIN_DEADLINE: Duration = Duration::from_secs(30);

/// What `prepared` makes, if it is done within `deadline`.
async fn within<T>(deadline: Duration, prepared: impl std::future::Future<Output = Result<T, SendAgain>>) -> Result<T, SendAgain> {
    tokio::time::timeout(deadline, prepared).await.unwrap_or(Err(SendAgain::Later))
}

/// A message that this client knows to have been sent again to an Agent.
/// Three things keep it from being offered for that Agent: a press of "Send
/// again" here, which a failure that another try can fix takes back; a new
/// message sent for it (a copy) that waits in the room's send queue, until
/// it is cancelled there; and a copy that this client has read as sent, in a
/// timeline or from the send queue, which nothing takes back.
struct SentAgainEntry {
    room: OwnedRoomId,
    event: OwnedEventId,
    /// The Agent it was sent again to. None for every Agent: a copy that
    /// names none was sent before copies named their Agents.
    agent: Option<OwnedUserId>,
    pressed: bool,
    /// The copies for this Agent that wait in the room's send queue, by
    /// their transaction. One that failed for good waits there as any
    /// message of the user's that failed, until the user retries or cancels
    /// it.
    queued: Vec<OwnedTransactionId>,
    copy_read: bool,
}

/// A timeline of this client that reads the copies it holds, by its room and
/// its thread's root. It is `ready` once it has read those it started with,
/// and `synced` once the room list has taken in a sync response since the
/// client started.
struct CopyReading {
    id: u64,
    room: OwnedRoomId,
    thread: Option<OwnedEventId>,
    ready: bool,
    synced: bool,
}

/// What this client knows of messages sent again, oldest first, and which of
/// its timelines read copies. A message stays here so that leaving its room
/// and coming back does not offer it a second time while its copy has no
/// status yet.
struct SentAgainRecord {
    entries: Vec<SentAgainEntry>,
    readings: Vec<CopyReading>,
    /// The room list of the client that runs has taken in a sync response
    /// since it started. Until then a copy this device sent just before it
    /// stopped may be in neither the send queue nor the room's stored
    /// events: the send queue forgets a message once the server has it, and
    /// only then stores it with the room's events. That response brings it
    /// while it is among the room's newest events.
    synced: bool,
}

/// How many entries (a message and an Agent) the record keeps. Past that,
/// the oldest entries of rooms that no timeline reads are dropped. Such a
/// room offers nothing until one of its timelines has read its copies again,
/// so an entry is never dropped while its message could be offered (ADR
/// 0016, "Known bounds").
const SENT_AGAIN_KEPT: usize = 1024;

impl SentAgainRecord {
    const fn new() -> Self {
        Self { entries: Vec::new(), readings: Vec::new(), synced: false }
    }

    /// Whether the record keeps `event_id` from being offered for `agent`,
    /// or, for no Agent, for every Agent.
    fn covers(&self, room_id: &RoomId, event_id: &EventId, agent: Option<&UserId>) -> bool {
        self.entries.iter().any(|entry| *entry.room == *room_id && *entry.event == *event_id
            && (entry.agent.is_none() || entry.agent.as_deref() == agent))
    }

    /// Notes that `event_id` was pressed here for `agent`, or that a copy of
    /// it sent to `agent` (none: to every Agent) was read. True when it was
    /// offered for that Agent until now.
    fn note(&mut self, room_id: &RoomId, event_id: &EventId, agent: Option<&UserId>, pressed: bool) -> bool {
        let new = !self.covers(room_id, event_id, agent);
        if let Some(entry) = self.entries.iter_mut()
            .find(|entry| *entry.room == *room_id && *entry.event == *event_id && entry.agent.as_deref() == agent)
        {
            if pressed { entry.pressed = true } else { entry.copy_read = true }
            return new;
        }
        self.push(SentAgainEntry {
            room: room_id.to_owned(), event: event_id.to_owned(), agent: agent.map(ToOwned::to_owned), pressed, queued: Vec::new(), copy_read: !pressed,
        });
        new
    }

    /// Notes that a copy of `event_id` for `agent` (none: for every Agent)
    /// waits in the room's send queue as `transaction`. It takes the place
    /// of a press here. True when the message was offered for that Agent
    /// until now.
    fn queue(&mut self, room_id: &RoomId, event_id: &EventId, agent: Option<&UserId>, transaction: &TransactionId) -> bool {
        let new = !self.covers(room_id, event_id, agent);
        if let Some(entry) = self.entries.iter_mut()
            .find(|entry| *entry.room == *room_id && *entry.event == *event_id && entry.agent.as_deref() == agent)
        {
            entry.pressed = false;
            if !entry.queued.iter().any(|queued| **queued == *transaction) { entry.queued.push(transaction.to_owned()); }
            return new;
        }
        self.push(SentAgainEntry {
            room: room_id.to_owned(), event: event_id.to_owned(), agent: agent.map(ToOwned::to_owned), pressed: false,
            queued: vec![transaction.to_owned()], copy_read: false,
        });
        new
    }

    /// The message that the copy waiting in the send queue of `room_id` as
    /// `transaction` was sent again for, and the Agents it names.
    fn copy_of(&self, room_id: &RoomId, transaction: &TransactionId) -> Option<(OwnedEventId, Vec<OwnedUserId>)> {
        let mut entries = self.entries.iter()
            .filter(|entry| *entry.room == *room_id && entry.queued.iter().any(|queued| **queued == *transaction));
        let first = entries.next()?;
        let agents = std::iter::once(first).chain(entries).filter_map(|entry| entry.agent.clone()).collect();
        Some((first.event.clone(), agents))
    }

    /// The copy that waited in the send queue of `room_id` as `transaction`
    /// left it: `sent`, it is a copy read; cancelled, it keeps its message no
    /// longer. True when that message is offered again for one of its Agents.
    fn dequeue(&mut self, room_id: &RoomId, transaction: &TransactionId, sent: bool) -> bool {
        let mut offered = false;
        self.entries.retain_mut(|entry| {
            if *entry.room != *room_id { return true; }
            let waited = entry.queued.len();
            entry.queued.retain(|queued| **queued != *transaction);
            if entry.queued.len() == waited { return true; }
            entry.copy_read |= sent;
            let kept = entry.pressed || entry.copy_read || !entry.queued.is_empty();
            offered |= !kept;
            kept
        });
        offered
    }

    /// Adds `entry`, dropping the oldest entries of rooms that no timeline
    /// reads past `SENT_AGAIN_KEPT`.
    fn push(&mut self, entry: SentAgainEntry) {
        self.entries.push(entry);
        let mut excess = self.entries.len().saturating_sub(SENT_AGAIN_KEPT);
        let readings = &self.readings;
        self.entries.retain(|entry| {
            let dropped = excess > 0 && !readings.iter().any(|reading| reading.room == entry.room);
            if dropped { excess -= 1; }
            !dropped
        });
    }

    /// A press for `agents` whose copy did not go out. A copy read here, or
    /// one that waits in the send queue, stays.
    fn unpress(&mut self, room_id: &RoomId, event_id: &EventId, agents: &[OwnedUserId]) {
        self.entries.retain_mut(|entry| {
            let pressed_for = entry.agent.as_ref().is_some_and(|agent| agents.contains(agent));
            if *entry.room != *room_id || *entry.event != *event_id || !pressed_for { return true; }
            entry.pressed = false;
            entry.copy_read || !entry.queued.is_empty()
        });
    }

    fn copies_read(&self, room_id: &RoomId, thread: Option<&EventId>) -> bool {
        self.readings.iter().any(|reading| reading.ready && reading.synced && *reading.room == *room_id && reading.thread.as_deref() == thread)
    }

    /// A timeline starts reading copies. It has synced if the room list has.
    fn start_reading(&mut self, id: u64, room_id: &RoomId, thread: Option<OwnedEventId>) {
        let synced = self.synced;
        self.readings.push(CopyReading { id, room: room_id.to_owned(), thread, ready: false, synced });
    }

    /// The room list of the client that runs has taken in a sync response
    /// since it started, or a new client starts (`false`). A timeline that
    /// already reads copies keeps what it has.
    fn set_synced(&mut self, synced: bool) {
        self.synced = synced;
        if synced {
            for reading in &mut self.readings { reading.synced = true; }
        }
    }
}

static SENT_AGAIN: Mutex<SentAgainRecord> = Mutex::new(SentAgainRecord::new());

/// Whether this client has sent `event_id` again to `agent`, or read a copy
/// of it sent to `agent` or to every Agent.
pub fn sent_again(room_id: &RoomId, event_id: &EventId, agent: &UserId) -> bool {
    SENT_AGAIN.lock().unwrap().covers(room_id, event_id, Some(agent))
}

/// Records that `event_id` is being sent again to `agents`. Called where the
/// user asks for it, before the request is handled, so the offer is gone at
/// once.
pub fn note_sent_again(room_id: &RoomId, event_id: &EventId, agents: &[OwnedUserId]) {
    let mut record = SENT_AGAIN.lock().unwrap();
    for agent in agents {
        record.note(room_id, event_id, Some(&**agent), true);
    }
}

/// Clears account-scoped sent-again tracking on account switch or logout.
pub(crate) fn clear_sent_again() {
    *SENT_AGAIN.lock().unwrap_or_else(|e| e.into_inner()) = SentAgainRecord::new();
}

/// Whether the room list's sync has taken in a response in `state`: every
/// state but the first is stored after a successful response, except an
/// error, or an end, of the very first request (`from: SettingUp`).
fn room_list_synced(state: &matrix_sdk_ui::room_list_service::State) -> bool {
    use matrix_sdk_ui::room_list_service::State;
    match state {
        State::Init => false,
        State::Error { from } | State::Terminated { from } => !matches!(**from, State::SettingUp),
        State::SettingUp | State::Recovering | State::Running => true,
    }
}

/// Until the room list of a new client has taken in its first sync
/// response, no message is offered (`SentAgainRecord::synced`); then the
/// cards and the notice offer what they read.
fn watch_first_sync(mut states: Subscriber<matrix_sdk_ui::room_list_service::State>) -> JoinHandle<()> {
    SENT_AGAIN.lock().unwrap().set_synced(false);
    crate::account_session::spawn(async move {
        loop {
            if room_list_synced(&states.get()) {
                SENT_AGAIN.lock().unwrap().set_synced(true);
                Cx::post_action(crate::hagency::resend_offers::ResendOffersChanged(Default::default()));
                break;
            }
            if states.next().await.is_none() { break; }
        }
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CrossSigningBootstrapOutcome {
    WaitingForDeviceKeys,
    Bootstrapped,
    DeviceSignatureRepaired,
    ServerIdentityPresent,
}

/// A successful signatures upload can still contain a per-key failure.
/// Only the homeserver's copy tells us what other devices will see.
async fn repair_device_signature(client: &Client) -> Result<()> {
    let device = client
        .encryption()
        .get_own_device()
        .await?
        .ok_or_else(|| anyhow!("Own device is not available for signing"))?;
    device.verify().await?;
    if !crate::settings::crypto_settings::device_signed_on_server(client).await? {
        bail!("The homeserver has not confirmed this device's signature");
    }
    Ok(())
}

/// Bootstraps cross-signing for a new account (or finishes an interrupted local bootstrap) only
/// after this device's own `device_keys` have been uploaded to the homeserver.
///
/// Once `/keys/query` confirms that this device's own `device_keys` are on the server
/// (`account.shared() == true`), `Encryption::bootstrap_cross_signing(None)` omits `device_keys`
/// from `/keys/upload`, publishes `master_key` / `self_signing_key` / `user_signing_key` via
/// `/keys/device_signing/upload`, and then cross-signs the already-uploaded device via
/// `/keys/signatures/upload`.
pub(crate) async fn bootstrap_cross_signing_if_device_uploaded(
    client: &Client,
) -> Result<CrossSigningBootstrapOutcome> {
    client
        .encryption()
        .wait_for_e2ee_initialization_tasks()
        .await;
    let user = client
        .user_id()
        .ok_or_else(|| anyhow!("No Matrix user ID"))?
        .to_owned();
    let device = client
        .device_id()
        .ok_or_else(|| anyhow!("No Matrix device ID"))?
        .to_owned();
    let mut query = matrix_sdk::ruma::api::client::keys::get_keys::v3::Request::new();
    query.device_keys.insert(user.clone(), Vec::new());
    let response = client.send(query).await?;
    if !response
        .device_keys
        .get(&user)
        .is_some_and(|devices| devices.contains_key(&device))
    {
        return Ok(CrossSigningBootstrapOutcome::WaitingForDeviceKeys);
    }

    let server_has_master = response.master_keys.contains_key(&user);
    let server_has_self_signing = response.self_signing_keys.contains_key(&user);
    if !server_has_master && !server_has_self_signing {
        client.encryption().request_user_identity(&user).await?;
        client.encryption().bootstrap_cross_signing(None).await?;
        if !crate::settings::crypto_settings::device_signed_on_server(client).await? {
            repair_device_signature(client).await?;
        }
        client.encryption().request_user_identity(&user).await?;
        return Ok(CrossSigningBootstrapOutcome::Bootstrapped);
    }

    if server_has_master
        && server_has_self_signing
        && client
            .encryption()
            .cross_signing_status()
            .await
            .is_some_and(|status| status.is_complete())
    {
        let signed_on_server =
            crate::settings::crypto_settings::device_signed_in_query(&response, &user, &device)?;
        if !signed_on_server {
            let server_master = response
                .master_keys
                .get(&user)
                .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw.json().get()).ok())
                .and_then(|val| {
                    val["keys"]
                        .as_object()
                        .and_then(|keys| keys.values().next())
                        .and_then(|v| v.as_str())
                        .map(ToOwned::to_owned)
                });
            let local_master = client
                .encryption()
                .get_user_identity(&user)
                .await?
                .and_then(|id| id.master_key().get_first_key().map(|k| k.to_base64()));
            if server_master.is_some() && server_master == local_master {
                repair_device_signature(client).await?;
                client.encryption().request_user_identity(&user).await?;
                return Ok(CrossSigningBootstrapOutcome::DeviceSignatureRepaired);
            }
        }
    }

    Ok(CrossSigningBootstrapOutcome::ServerIdentityPresent)
}

fn spawn_cross_signing_bootstrap(
    client: Client,
    mut states: Subscriber<matrix_sdk_ui::room_list_service::State>,
) -> JoinHandle<()> {
    let pin = crate::matrix_context::SessionPin::capture(&client);
    crate::account_session::spawn(async move {
        let Some(pin) = pin else { return };
        loop {
            if !pin.is_current() {
                return;
            }
            if room_list_synced(&states.get()) {
                break;
            }
            if states.next().await.is_none() {
                return;
            }
        }
        for delay_ms in [200_u64, 500, 1_000, 2_000, 4_000, 8_000] {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            if !pin.is_current() {
                return;
            }
            match bootstrap_cross_signing_if_device_uploaded(&client).await {
                Ok(CrossSigningBootstrapOutcome::WaitingForDeviceKeys) => continue,
                Ok(_) => return,
                Err(error) => {
                    if error
                        .downcast_ref::<matrix_sdk::Error>()
                        .and_then(|sdk_err| sdk_err.as_uiaa_response())
                        .is_some()
                    {
                        warning!(
                            "Deferred cross-signing bootstrap requires interactive auth; skipping automatic setup: {error}"
                        );
                        return;
                    }
                    warning!("Deferred cross-signing bootstrap attempt failed: {error}");
                }
            }
        }
    })
}

/// Whether the timeline that a copy of a message of `room_id` stands in, the
/// room's own or that of the thread `thread`, runs on this client and has
/// read the copies it started with. Until then no message it could hold a
/// copy of is offered: the copy would withdraw the offer a moment later.
pub fn copies_read(room_id: &RoomId, thread: Option<&EventId>) -> bool {
    SENT_AGAIN.lock().unwrap().copies_read(room_id, thread)
}

/// A timeline that reads copies, for as long as its subscriber runs. While
/// it does, the record keeps every entry of its room.
struct CopyReader(u64, OwnedRoomId);

impl CopyReader {
    fn start(room_id: &RoomId, thread: Option<OwnedEventId>) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        SENT_AGAIN.lock().unwrap().start_reading(id, room_id, thread);
        Self(id, room_id.to_owned())
    }

    /// It has read the copies it started with: its messages can be offered.
    fn ready(&self) {
        if let Some(reading) = SENT_AGAIN.lock().unwrap().readings.iter_mut().find(|reading| reading.id == self.0) {
            reading.ready = true;
        }
    }
}

impl Drop for CopyReader {
    fn drop(&mut self) {
        SENT_AGAIN.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).readings.retain(|reading| reading.id != self.0);
        crate::hagency::addressing::forget(self.0);
        // A notice that offered a message of this timeline drops the offer.
        Cx::post_action(crate::hagency::resend_offers::ResendOffersChanged(crate::hagency::CardChange::room(self.1.as_str())));
    }
}

/// As if a timeline of `room_id` (of its thread `thread`) ran and had read
/// its copies after the room list's first sync, for the rest of the process.
/// The record is one for the process: each test keeps to rooms of its own.
#[cfg(test)]
pub(crate) fn test_read_copies(room_id: &str, thread: Option<&str>) {
    let reader = CopyReader::start(<&RoomId>::try_from(room_id).unwrap(), thread.map(|root| OwnedEventId::try_from(root).unwrap()));
    reader.ready();
    if let Some(reading) = SENT_AGAIN.lock().unwrap().readings.iter_mut().find(|reading| reading.id == reader.0) {
        reading.synced = true;
    }
    std::mem::forget(reader);
}

/// One event of a timeline as the check for copies reads it: whether the
/// user sent it, and its JSON as the server returned it, which a local echo
/// does not have.
type SeenEvent<'a> = (bool, Option<&'a ruma::serde::Raw<AnySyncTimelineEvent>>);

/// Iterates only `range` of `items` via O(log_64 N) RRB-tree indexing,
/// avoiding O(N) prefix walks on large `imbl::Vector` timelines.
fn timeline_range_iter(
    items: &Vector<Arc<TimelineItem>>,
    range: std::ops::Range<usize>,
) -> impl Iterator<Item = &Arc<TimelineItem>> {
    let start = range.start.min(items.len());
    let end = range.end.min(items.len()).max(start);
    (start..end).filter_map(move |idx| items.get(idx))
}

/// The events of `items` within `range`.
fn seen_events_range(
    items: &Vector<Arc<TimelineItem>>,
    range: std::ops::Range<usize>,
) -> impl Iterator<Item = SeenEvent<'_>> {
    timeline_range_iter(items, range)
        .filter_map(|item| item.as_event())
        .map(|event| (event.is_own(), event.original_json()))
}

/// The events of `items` from index `first` on.
fn seen_events(items: &Vector<Arc<TimelineItem>>, first: usize) -> impl Iterator<Item = SeenEvent<'_>> {
    seen_events_range(items, first..items.len())
}

/// Incremental ref-counted tracker of event IDs currently present in a
/// `timeline_items` vector. Maintained in O(Δ) per `VectorDiff` batch so
/// back-pagination and single-item edits never rebuild a full `HashSet<String>`
/// across all N timeline items.
#[derive(Default)]
struct TimelineEventIdTracker {
    counts: HashMap<String, usize>,
}

impl TimelineEventIdTracker {
    fn from_items(items: &Vector<Arc<TimelineItem>>) -> Self {
        let mut tracker = Self::default();
        tracker.rebuild(items);
        tracker
    }

    fn clear(&mut self) {
        self.counts.clear();
    }

    fn rebuild(&mut self, items: &Vector<Arc<TimelineItem>>) {
        self.counts.clear();
        for item in items.iter() {
            self.add_item(item);
        }
    }

    fn add_id(&mut self, id: &str) {
        if let Some(count) = self.counts.get_mut(id) {
            *count += 1;
        } else {
            self.counts.insert(id.to_owned(), 1);
        }
    }

    fn remove_id(&mut self, id: &str, removed_out: &mut Vec<String>) {
        if let Some(count) = self.counts.get_mut(id) {
            if *count > 1 {
                *count -= 1;
            } else {
                self.counts.remove(id);
                removed_out.push(id.to_owned());
            }
        }
    }

    fn add_item(&mut self, item: &Arc<TimelineItem>) {
        if let Some(id) = item.as_event().and_then(|e| e.event_id()) {
            self.add_id(id.as_str());
        }
    }

    fn remove_item(&mut self, item: &Arc<TimelineItem>, removed_out: &mut Vec<String>) {
        if let Some(id) = item.as_event().and_then(|e| e.event_id()) {
            self.remove_id(id.as_str(), removed_out);
        }
    }

    fn count(&self, id: &str) -> usize {
        self.counts.get(id).copied().unwrap_or(0)
    }

    fn contains(&self, id: &str) -> bool {
        self.counts.contains_key(id)
    }
}

/// Tracks the exact `[start, end)` range of newly added or modified items across
/// a `VectorDiff` batch so backend subscribers scan strictly O(Δ) items instead
/// of rescanning the entire timeline on `PushFront` or low-index `Set` diffs.
#[derive(Debug, Clone)]
struct DeltaRangeTracker {
    start: usize,
    end: usize,
    full_rescan: bool,
}

impl Default for DeltaRangeTracker {
    fn default() -> Self {
        Self {
            start: usize::MAX,
            end: 0,
            full_rescan: false,
        }
    }
}

impl DeltaRangeTracker {
    fn note_append(&mut self, old_len: usize, new_len: usize) {
        if self.full_rescan || new_len <= old_len {
            return;
        }
        self.start = min(self.start, old_len);
        self.end = max(self.end, new_len);
    }

    fn note_push_front(&mut self) {
        if self.full_rescan {
            return;
        }
        if self.start != usize::MAX {
            self.start = self.start.saturating_add(1);
            self.end = self.end.saturating_add(1);
        }
        self.start = 0;
        self.end = max(self.end, 1);
    }

    fn note_insert(&mut self, index: usize) {
        if self.full_rescan {
            return;
        }
        if self.start != usize::MAX {
            if index <= self.start {
                self.start = self.start.saturating_add(1);
            }
            if index < self.end {
                self.end = self.end.saturating_add(1);
            }
        }
        self.start = min(self.start, index);
        self.end = max(self.end, index.saturating_add(1));
    }

    fn note_set(&mut self, index: usize) {
        if self.full_rescan {
            return;
        }
        self.start = min(self.start, index);
        self.end = max(self.end, index.saturating_add(1));
    }

    fn note_pop_front(&mut self) {
        if self.full_rescan || self.start == usize::MAX {
            return;
        }
        self.start = self.start.saturating_sub(1);
        self.end = self.end.saturating_sub(1);
        if self.start >= self.end {
            self.start = usize::MAX;
            self.end = 0;
        }
    }

    fn note_remove(&mut self, index: usize) {
        if self.full_rescan || self.start == usize::MAX {
            return;
        }
        if index < self.start {
            self.start -= 1;
        }
        if index < self.end {
            self.end -= 1;
        }
        if self.start >= self.end {
            self.start = usize::MAX;
            self.end = 0;
        }
    }

    fn note_truncate(&mut self, new_len: usize) {
        if self.full_rescan || self.start == usize::MAX {
            return;
        }
        self.end = min(self.end, new_len);
        if self.start >= self.end {
            self.start = usize::MAX;
            self.end = 0;
        }
    }

    fn note_full_rescan(&mut self) {
        self.full_rescan = true;
    }

    fn scan_range(&self, len: usize) -> std::ops::Range<usize> {
        if len == 0 {
            return 0..0;
        }
        if self.full_rescan {
            return 0..len;
        }
        if self.start == usize::MAX {
            return 0..0;
        }
        let start = self.start.min(len);
        let end = self.end.min(len);
        if start >= end { start..start } else { start..end }
    }
}

/// O(Δ) incremental addressing update using `DeltaRangeTracker` and
/// `TimelineEventIdTracker`, avoiding O(N²) `HashSet<String>` rebuilds across
/// back-pagination pages while preserving exact `addressing::note` semantics.
fn note_addressing_delta(
    reader: &CopyReader,
    room_id: &RoomId,
    items: &Vector<Arc<TimelineItem>>,
    delta: &DeltaRangeTracker,
    tracker: &TimelineEventIdTracker,
    removed_ids: &[String],
) -> bool {
    use crate::hagency::{addressing, resend_offers};
    let read_slice = |range: std::ops::Range<usize>| -> Vec<(String, Option<addressing::Message>)> {
        timeline_range_iter(items, range)
            .filter_map(|item| item.as_event())
            .filter_map(|event| Some((event.event_id()?.to_string(), addressing::read(event))))
            .collect()
    };

    if delta.full_rescan {
        let changed = addressing::note(reader.0, room_id.as_str(), read_slice(0..items.len()), true);
        return changed
            .iter()
            .any(|event| resend_offers::awaits_addressing(room_id.as_str(), event));
    }

    let range = delta.scan_range(items.len());
    let mut updates = read_slice(range);
    // If any changed event shares its event_id with another item in the timeline,
    // fall back to a full whole-timeline pass so duplicate resolution stays exact.
    if updates.iter().any(|(id, _)| tracker.count(id) > 1) {
        let changed = addressing::note(reader.0, room_id.as_str(), read_slice(0..items.len()), true);
        return changed
            .iter()
            .any(|event| resend_offers::awaits_addressing(room_id.as_str(), event));
    }
    for id in removed_ids {
        if !tracker.contains(id) {
            updates.push((id.clone(), None));
        }
    }
    if updates.is_empty() {
        return false;
    }
    let changed = addressing::note(reader.0, room_id.as_str(), updates, false);
    changed
        .iter()
        .any(|event| resend_offers::awaits_addressing(room_id.as_str(), event))
}

/// Whom the messages of `items` from index `first` on are for, as this
/// timeline reads them (`addressing::read`), kept while `reader` runs; from
/// index 0, every message it holds. `front`: the first that many items are
/// the only change (back pagination), so only those are read. True when the
/// card or the notice of one of those that changed may now show or offer
/// something else.
fn note_addressing(reader: &CopyReader, room_id: &RoomId, items: &Vector<Arc<TimelineItem>>, first: usize, front: usize) -> bool {
    use crate::hagency::{addressing, resend_offers};
    let read_from = |items: &mut dyn Iterator<Item = &Arc<TimelineItem>>| -> Vec<_> {
        items.filter_map(|item| item.as_event())
            .filter_map(|event| Some((event.event_id()?.to_string(), addressing::read(event))))
            .collect()
    };
    let front_only = (first == 0 && front > 0).then(|| {
        let held = items.iter().skip(front).filter_map(|item| Some(item.as_event()?.event_id()?.to_string())).collect();
        addressing::note_front(reader.0, room_id.as_str(), read_from(&mut items.iter().take(front)), held)
    }).flatten();
    let changed = front_only.unwrap_or_else(|| addressing::note(reader.0, room_id.as_str(), read_from(&mut items.iter().skip(first)), first == 0));
    changed.iter().any(|event| resend_offers::awaits_addressing(room_id.as_str(), event))
}

/// Messages of the user's own that were sent again for an earlier one: the
/// earlier one is not offered again. Each names it in its content as the
/// server returned it, so this reads the same on every device of the sender
/// and after a restart. Only the user's own messages are looked at, and only
/// those that carry the name are parsed. A local echo has no JSON: a copy
/// that has not gone out yet is read from the send queue instead
/// (`note_queued_copies`). True when an earlier message was offered until
/// now.
fn note_sent_again_by<'a>(room_id: &RoomId, events: impl IntoIterator<Item = SeenEvent<'a>>) -> bool {
    let mut noted = false;
    for (own, json) in events {
        let Some(json) = json.filter(|json| own && crate::hagency::resend_offers::may_name_original(json.json().get())) else { continue };
        let Some(content) = json.get_field::<serde_json::Value>("content").ok().flatten() else { continue };
        noted |= note_original_of(room_id, &content, None);
        // The server learns of it too, also after a restart: its send may
        // have returned before the server was told (`sent_again_links`).
        if let Some(copy) = json.get_field::<OwnedEventId>("event_id").ok().flatten() {
            link_copy(room_id, &content, &copy);
        }
    }
    noted
}

/// Tells the server that `copy`, the user's own message of `room_id` with
/// `content`, was sent again for the message it names to the Agents it
/// names. One that names no Agents, as one from before they were named, is
/// not told of.
fn link_copy(room_id: &RoomId, content: &serde_json::Value, copy: &EventId) {
    use crate::hagency::resend_offers::{agents_of, original_of};
    let (Some(original), Some(agents)) = (original_of(content), agents_of(content)) else { return };
    crate::hagency::sent_again_links::copy_sent(room_id.as_str(), original, copy.as_str(), agents.iter().map(|agent| agent.as_str()));
}

/// Copies waiting in the room's send queue, which keeps them across a
/// restart and sends them when it drains, each by its transaction. The
/// timeline shows each as a local echo without the extra fields of its
/// content, so the content is read as it will go out. True when an earlier
/// message was offered until now.
fn note_queued_copies<'a>(room_id: &RoomId, contents: impl IntoIterator<Item = (&'a TransactionId, &'a ruma::serde::Raw<AnyMessageLikeEventContent>)>) -> bool {
    let mut noted = false;
    for (transaction, content) in contents {
        if !crate::hagency::resend_offers::may_name_original(content.json().get()) { continue; }
        let Ok(content) = serde_json::from_str::<serde_json::Value>(content.json().get()) else { continue };
        noted |= note_original_of(room_id, &content, Some(transaction));
    }
    noted
}

/// The contents of the messages waiting in a send queue, by their
/// transaction.
fn queued_contents(echoes: &[LocalEcho]) -> impl Iterator<Item = (&TransactionId, &ruma::serde::Raw<AnyMessageLikeEventContent>)> {
    echoes.iter().filter_map(|echo| match &echo.content {
        LocalEchoContent::Event { serialized_event, .. } => Some((&*echo.transaction_id, serialized_event.raw().0)),
        _ => None,
    })
}

/// What an update of the send queue of `room_id` says of the copies of
/// messages sent again. A copy that starts to wait keeps its message from
/// being offered. One that leaves the queue sent is a copy read. One that
/// leaves it cancelled keeps its message no longer, and the message is
/// offered again where its status offers it: so it is when the user cancels
/// a copy that failed for good, which waits as any message of theirs that
/// failed, to be retried or cancelled. A copy edited while it waits is read
/// anew: an edit that no longer names the message leaves it as a message of
/// its own. Once a copy's send has returned its event ID, the server is
/// told which message it was sent again for (`sent_again_links`). True when
/// an offer changed.
fn note_copies_in(room_id: &RoomId, update: &RoomSendQueueUpdate) -> bool {
    match update {
        RoomSendQueueUpdate::NewLocalEvent(echo) => note_queued_copies(room_id, queued_contents(std::slice::from_ref(echo))),
        RoomSendQueueUpdate::SentEvent { transaction_id, event_id } => {
            let (copy_of, offered) = {
                let mut record = SENT_AGAIN.lock().unwrap();
                (record.copy_of(room_id, transaction_id), record.dequeue(room_id, transaction_id, true))
            };
            if let Some((original, agents)) = copy_of {
                crate::hagency::sent_again_links::copy_sent(room_id.as_str(), original.as_str(), event_id.as_str(), agents.iter().map(|agent| agent.as_str()));
            }
            offered
        }
        RoomSendQueueUpdate::CancelledLocalEvent { transaction_id } => SENT_AGAIN.lock().unwrap().dequeue(room_id, transaction_id, false),
        RoomSendQueueUpdate::ReplacedLocalEvent { transaction_id, new_content } => {
            let left = SENT_AGAIN.lock().unwrap().dequeue(room_id, transaction_id, false);
            note_queued_copies(room_id, [(&**transaction_id, new_content.raw().0)]) | left
        }
        _ => false,
    }
}

/// Notes the message that `content` names as the one it was sent again for,
/// for the Agents it names, or for every Agent when it names none: as read
/// sent, or as waiting in the send queue as `queued`. True when that one was
/// offered for one of them until now.
/// It is noted also when it was pressed here: a failure of this client's own
/// copy does not take it back, while it is sent or waits.
fn note_original_of(room_id: &RoomId, content: &serde_json::Value, queued: Option<&TransactionId>) -> bool {
    use crate::hagency::resend_offers::{agents_of, original_of};
    let Some(original) = original_of(content).and_then(|id| <&EventId>::try_from(id).ok()) else { return false };
    let mut record = SENT_AGAIN.lock().unwrap();
    let agents: Vec<Option<&UserId>> = match agents_of(content) {
        Some(agents) => agents.into_iter().map(Some).collect(),
        None => vec![None],
    };
    let mut noted = false;
    for agent in agents {
        noted |= match queued {
            Some(transaction) => record.queue(room_id, original, agent, transaction),
            None => record.note(room_id, original, agent, false),
        };
    }
    noted
}

/// Reads the copies a timeline starts with, from its first items and from
/// the room's send queue, which keeps those that have not gone out across a
/// restart. The timeline offers nothing before this is done, so no card or
/// notice offers a message whose copy is read a moment later. The reader it
/// returns keeps the room's record while the timeline runs.
async fn note_first_copies(timeline: &Timeline, thread: Option<OwnedEventId>, items: &Vector<Arc<TimelineItem>>) -> CopyReader {
    let room_id = timeline.room().room_id();
    let reader = CopyReader::start(room_id, thread);
    let queued = match timeline.room().send_queue().subscribe().await {
        Ok((echoes, _updates)) => echoes,
        Err(error) => { warning!("Could not read the send queue of room {room_id}: {error}"); Vec::new() }
    };
    note_sent_again_by(room_id, seen_events(items, 0));
    note_queued_copies(room_id, queued_contents(&queued));
    note_addressing(&reader, room_id, items, 0, 0);
    reader.ready();
    // The cards and the notice offer what this timeline's messages offer now.
    Cx::post_action(crate::hagency::resend_offers::ResendOffersChanged(crate::hagency::CardChange::room(room_id.as_str())));
    reader
}

fn forget_sent_again(room_id: &RoomId, event_id: &EventId, agents: &[OwnedUserId]) {
    SENT_AGAIN.lock().unwrap().unpress(room_id, event_id, agents);
}

/// Nothing went out for `event_id` to `agents`. A failure that another try
/// can fix offers the message again for them; one that no try can fix does
/// not, while this client runs. Returns what its sender reads.
fn send_again_failed(room_id: &RoomId, event_id: &EventId, agents: &[OwnedUserId], again: &SendAgain) -> &'static str {
    match again {
        SendAgain::Later => {
            forget_sent_again(room_id, event_id, agents);
            "Could not send the message again. Try again in a moment."
        }
        SendAgain::Unloaded => {
            forget_sent_again(room_id, event_id, agents);
            "Scroll to the message to send it again."
        }
        SendAgain::Never => "This message can no longer be sent again.",
    }
}

/// Sends the user's own message `event_id` again as a new message that
/// mentions `agents` only, in its thread when it has one. It makes the checks
/// of an ordinary send (the room's encryption is confirmed, the Agents'
/// devices are ready) and reports a failure to its caller instead of putting
/// the text back into the composer: typed again from there, the message would
/// mention every Agent it first did, also one that already answered.
async fn send_again_to_agents(
    room_id: &OwnedRoomId,
    event_id: &OwnedEventId,
    thread_root: Option<OwnedEventId>,
    agents: Vec<OwnedUserId>,
) -> Result<(), SendAgain> {
    // A reply in a thread is read and sent through its thread's timeline,
    // which exists while the thread is open: the room's timeline does not
    // show the reply. It is offered only where its thread is open.
    let timeline_kind = match &thread_root {
        Some(root) => TimelineKind::Thread { room_id: room_id.clone(), thread_root_event_id: root.clone() },
        None => TimelineKind::MainRoom { room_id: room_id.clone() },
    };
    // The new message names the one it is sent for and the Agents it is sent
    // to, so that no device of the sender offers that one to them again once
    // it has the new one.
    let marker = crate::hagency::resend_offers::marker(event_id.as_str(), agents.iter().map(|agent| agent.as_str()));
    // Every step before the send has one deadline together.
    let (timeline, content, extra) = within(SEND_AGAIN_DEADLINE, async {
        let (timeline, _sender) = get_timeline_and_sender(&timeline_kind).await.ok_or(SendAgain::Later)?;
        let message = addressed_again(message_to_send_again(&timeline, event_id).await?, agents);
        crate::room_encryption::confirmed_state(timeline.room()).await.map_err(|_| SendAgain::Later)?;
        #[cfg(feature = "agent_chat")]
        crate::agent_chat::encrypted_send::ensure_ready(timeline.room(), &message).await.map_err(|_| SendAgain::Later)?;
        let mut extra = crate::agent_access::routing::room_only(&crate::agent_access::current(), current_user_id().as_deref(), room_id, &message).unwrap_or_default();
        extra.extend(marker);
        let content: AnyMessageLikeEventContent = match thread_root {
            Some(root) => {
                let reply = Reply {
                    event_id: root,
                    enforce_thread: matrix_sdk::room::reply::EnforceThread::Threaded(ruma::events::room::message::ReplyWithinThread::No),
                    add_mentions: ruma::events::room::message::AddMentions::No,
                };
                timeline.room().make_reply_event(message.into(), reply).await.map_err(|_| SendAgain::Later)?.into()
            }
            None => message.into(),
        };
        Ok::<_, SendAgain>((timeline, content, extra))
    }).await?;
    // Put into the room's send queue, outside the deadline: a new message
    // cut off halfway into the queue could go out while the first one is
    // offered again.
    timeline.send_with_extra_content(content, Some(extra)).await.map_err(|_| SendAgain::Later)?;
    log!("Queued a message sent again for {timeline_kind}.");
    Ok(())
}

/// What the user's own message `event_id` says now: as the timeline shows it,
/// with the sender's last edit. A message the timeline has not loaded is not
/// sent from the room's stored event, which would be the text before any
/// edit; the offer stays, and works once the message is on screen.
async fn message_to_send_again(timeline: &Timeline, event_id: &EventId) -> Result<MessageType, SendAgain> {
    let item = timeline.item_by_event_id(event_id).await.ok_or(SendAgain::Unloaded)?;
    if !item.is_own() { return Err(SendAgain::Never); }
    // Not decrypted yet: its key may still arrive.
    if item.content().is_unable_to_decrypt() { return Err(SendAgain::Later); }
    // A message that was removed, or is not a message, has no content to send.
    item.content().as_message().map(|message| message.msgtype().clone()).ok_or(SendAgain::Never)
}

/// The same message body as a new message that mentions `agents` only. The
/// first message's relation (a reply, an edit, its thread) is not carried
/// over, and neither are the people and Agents it mentioned: an Agent that
/// already answered must not be asked twice.
fn addressed_again(msgtype: MessageType, agents: Vec<OwnedUserId>) -> RoomMessageEventContent {
    let mut message = RoomMessageEventContent::new(msgtype);
    message.mentions = Some(ruma::events::Mentions::with_user_ids(agents));
    message
}

/// The unread message and mention counts to show once a main-room read receipt
/// for `event_id` was sent, given the room's latest event and the SDK's counts.
///
/// A receipt for the latest event reads the whole room, even before the server
/// confirms it; a receipt for an earlier event keeps the SDK's counts.
/// The main timeline hides thread replies, so a room with unread thread replies also
/// shows zero until the next sync refreshes its counts: a deliberate trade-off.
fn unread_counts_after_read_receipt(
    event_id: &EventId,
    latest_event_id: Option<&EventId>,
    unread_messages: u64,
    unread_mentions: u64,
) -> (u64, u64) {
    if latest_event_id == Some(event_id) {
        (0, 0)
    } else {
        (unread_messages, unread_mentions)
    }
}

#[cfg(test)]
mod read_receipt_unread_tests {
    use super::*;

    #[test]
    fn a_receipt_for_the_latest_event_clears_the_unread_counts() {
        let latest = matrix_sdk::ruma::event_id!("$latest");
        let earlier = matrix_sdk::ruma::event_id!("$earlier");
        assert_eq!(unread_counts_after_read_receipt(latest, Some(latest), 7, 2), (0, 0));
        // A receipt within earlier messages keeps the SDK's counts rather than clearing them.
        assert_eq!(unread_counts_after_read_receipt(earlier, Some(latest), 7, 2), (7, 2));
        assert_eq!(unread_counts_after_read_receipt(latest, None, 7, 2), (7, 2));
    }
}

/// Obtains the lock on `ALL_JOINED_ROOMS` and returns the timeline and timeline update sender for the given timeline kind.
async fn get_timeline_and_sender(kind: &TimelineKind) -> Option<(Arc<Timeline>, crate::timeline_updates::Sender)> {
    if matches!(kind, TimelineKind::MainRoom {..}) { ensure_main_timeline(kind.room_id()).await?; }
    let result = get_per_timeline_details(ALL_JOINED_ROOMS.lock().unwrap().deref_mut(), kind)
        .map(|details| (details.timeline.clone(), details.timeline_update_sender.clone()));
    if !has_timeline_interest(kind) { retire_hidden_timeline(kind); }
    result
}

pub(crate) mod client_slot;

/// The logged-in Matrix client, which can be freely and cheaply cloned.
static CLIENT: client_slot::ClientSlot<Client> = client_slot::ClientSlot::new();

pub(crate) fn client_revision() -> u64 {
    CLIENT.revision()
}

/// Revoke the old session before replacing it, then bind the assistant to
/// the newly installed account. Used for both fresh login and session restore.
pub(crate) fn replace_client(client: Option<Client>) -> Option<Client> {
    crate::article_app::invalidate_sessions();
    crate::octoscript_apps::invalidate_sessions();
    // CLIENT → CURRENT is the only nested lock order. Service publication
    // rechecks the atomic revision under CURRENT without taking CLIENT again.
    let candidate = client.clone();
    let previous = CLIENT.replace(client, || {
        crate::hagency::backend::Service::retire_current();
        crate::hagency::backend::Service::publish_explicit_oauth_signin(
            candidate.as_ref(), CLIENT.revision(),
        );
    });
    crate::octos_service::sync_account();
    crate::agent_access::publish(None, &Default::default());
    #[cfg(feature = "agent_chat")]
    crate::agent_chat::approval_runtime::reset(current_user_id());
    #[cfg(feature = "agent_chat")]
    crate::agent_chat::octos::reset();
    previous
}

#[cfg(test)]
pub(crate) fn test_set_current_client(client: Option<Client>) -> Option<Client> {
    CLIENT.replace(client, || {})
}

pub fn get_client() -> Option<Client> {
    CLIENT.get()
}

/// Returns the user ID of the currently logged-in user, if any.
pub fn current_user_id() -> Option<OwnedUserId> {
    CLIENT.get().and_then(|c| c.session_meta().map(|m| m.user_id.clone()))
}

/// The display name of the currently-logged-in user, if any.
static OWN_DISPLAY_NAME: Mutex<Option<String>> = Mutex::new(None);

/// Returns the display name of the currently logged-in user, if any.
/// Fetches and caches it if not yet known.
async fn own_display_name(client: &Client) -> Option<String> {
    if let Some(name) = OWN_DISPLAY_NAME.lock().unwrap().clone() {
        return Some(name);
    }
    let fetched = client.account().get_display_name().await.ok().flatten();
    if fetched.is_some() {
        *OWN_DISPLAY_NAME.lock().unwrap() = fetched.clone();
    }
    fetched
}

/// The singleton sync service.
static SYNC_SERVICE: Mutex<Option<Arc<SyncService>>> = Mutex::new(None);
static SYNC_SERVICE_DESIRED_RUNNING: AtomicBool = AtomicBool::new(true);
static SYNC_SERVICE_ASSUMED_RUNNING: AtomicBool = AtomicBool::new(false);
static SYNC_SERVICE_LIFECYCLE_LOCK: LazyLock<tokio::sync::Mutex<()>> =
    LazyLock::new(|| tokio::sync::Mutex::new(()));

/// Set to `true` when the access token has been rejected by the homeserver,
/// signaling the main task to tear down the current session and wait for re-login.
static OAUTH_REAUTH: std::sync::Mutex<Option<(String, OwnedUserId)>> = std::sync::Mutex::new(None);

static TOKEN_EXPIRED: AtomicBool = AtomicBool::new(false);

/// Native management must stop as soon as SDK authorization is rejected.
pub(crate) fn token_expired() -> bool {
    TOKEN_EXPIRED.load(Ordering::Acquire)
}

fn mark_token_expired(session: &crate::matrix_context::SessionPin) -> bool {
    let _transition = ACCOUNT_TRANSITION.lock().unwrap_or_else(|e| e.into_inner());
    if !session.is_current() { return false; }
    // Publish the transition before retiring the current service so a concurrent
    // initializer cannot replace it while asynchronous SDK teardown is pending.
    TOKEN_EXPIRED.store(true, Ordering::Release);
    crate::hagency::backend::Service::retire_current();
    TOKEN_EXPIRED_NOTIFY.notify_one();
    true
}

/// Whether the sync service currently reports the homeserver as unreachable.
static IS_OFFLINE: AtomicBool = AtomicBool::new(false);

pub fn is_offline() -> bool {
    IS_OFFLINE.load(Ordering::Acquire)
}

/// Notifies the main monitoring loop to wake up and check `TOKEN_EXPIRED`.
static TOKEN_EXPIRED_NOTIFY: LazyLock<Notify> = LazyLock::new(Notify::new);

/// Wakes the monitoring loop on logout, see `is_logout_in_progress()`.
static LOGOUT_NOTIFY: LazyLock<Notify> = LazyLock::new(Notify::new);


/// Get a reference to the current sync service, if available.
pub fn get_sync_service() -> Option<Arc<SyncService>> {
    SYNC_SERVICE.lock().ok()?.as_ref().cloned()
}

pub fn sync_service_desired_running() -> bool {
    SYNC_SERVICE_DESIRED_RUNNING.load(Ordering::Acquire)
}

pub fn set_sync_service_desired_running(running: bool, reason: &'static str) {
    let previous = SYNC_SERVICE_DESIRED_RUNNING.swap(running, Ordering::AcqRel);
    if previous == running && SYNC_SERVICE_ASSUMED_RUNNING.load(Ordering::Acquire) == running {
        log!(
            "Matrix sync service already desired {}; skipping lifecycle request ({reason}).",
            if running { "running" } else { "stopped" }
        );
        return;
    }

    crate::account_session::spawn(apply_sync_service_desired_state(reason));
}

async fn apply_sync_service_desired_state(reason: &'static str) {
    let _guard = SYNC_SERVICE_LIFECYCLE_LOCK.lock().await;
    loop {
        let desired = SYNC_SERVICE_DESIRED_RUNNING.load(Ordering::Acquire);
        if SYNC_SERVICE_ASSUMED_RUNNING.load(Ordering::Acquire) == desired {
            break;
        }

        let Some(sync_service) = get_sync_service() else {
            log!("Matrix sync service is not available while applying lifecycle request ({reason}).");
            break;
        };

        if desired {
            log!("Starting Matrix sync service after lifecycle request ({reason}).");
            sync_service.start().await;
        } else {
            log!("Stopping Matrix sync service after lifecycle request ({reason}).");
            sync_service.stop().await;
        }
        SYNC_SERVICE_ASSUMED_RUNNING.store(desired, Ordering::Release);
    }
}

pub fn stop_sync_service_for_shutdown(timeout: Duration) -> Result<(), Elapsed> {
    SYNC_SERVICE_DESIRED_RUNNING.store(false, Ordering::Release);
    let Some(sync_service) = get_sync_service() else {
        SYNC_SERVICE_ASSUMED_RUNNING.store(false, Ordering::Release);
        return Ok(());
    };

    let result = block_on_async_with_timeout(Some(timeout), async move {
        let _guard = SYNC_SERVICE_LIFECYCLE_LOCK.lock().await;
        sync_service.stop().await;
    });
    if result.is_ok() {
        SYNC_SERVICE_ASSUMED_RUNNING.store(false, Ordering::Release);
    }
    result
}

/// The list of users that the current user has chosen to block.
/// Ideally we shouldn't have to maintain this list ourselves,
/// but the Matrix SDK doesn't currently properly maintain the list of blocked users.
static BLOCKED_USERS: Mutex<HashSet<OwnedUserId, ConstHasher>> = Mutex::new(HashSet::with_hasher(BuildHasherDefault::new()));

/// Returns a sorted list of the currently blocked users.
#[doc(alias("ignored"))]
pub fn get_blocked_users() -> Vec<OwnedUserId> {
    let mut users: Vec<_> = BLOCKED_USERS.lock().unwrap().iter().cloned().collect();
    users.sort_unstable();
    users
}

/// Returns whether the given user ID is currently blocked.
#[doc(alias("ignored"))]
pub fn is_user_blocked(user_id: &UserId) -> bool {
    BLOCKED_USERS.lock().unwrap().contains(user_id)
}


/// Returns three channel endpoints related to the timeline for the given joined room or thread.
///
/// 1. A timeline update sender.
/// 2. The timeline update receiver, which is a singleton, and can only be taken once.
/// 3. A `tokio::watch` sender that can be used to send requests to the timeline subscriber handler.
///
/// Spawns the background timeline subscriber async task if it didn't already exist.
///
/// This will only succeed once per room (or once per room thread),
/// as only a single channel receiver can exist.
pub fn take_timeline_endpoints(kind: &TimelineKind) -> Option<TimelineEndpoints> {
    let mut all_joined_rooms = ALL_JOINED_ROOMS.lock().unwrap();
    let jrd = all_joined_rooms.get_mut(kind.room_id())?;
    if matches!(kind, TimelineKind::MainRoom { .. }) && jrd.main_timeline.is_none() {
        submit_async_request(MatrixRequest::EnsureMainTimeline { room_id: kind.room_id().clone() });
        return None;
    }
    let details = match kind {
        TimelineKind::MainRoom { .. } => jrd.main_timeline.as_mut()?,
        TimelineKind::Thread { thread_root_event_id, .. } => jrd.thread_timelines.get_mut(thread_root_event_id)?,
    };
    let (update_receiver, request_sender) = details.timeline_singleton_endpoints.take()?;
    details.request_sender.send_modify(|request| request.is_timeline_open = true);
    details.last_used = timeline_clock();
    details.ensure_subscriber_started();
    Some(TimelineEndpoints {
        update_sender: details.timeline_update_sender.clone(),
        update_receiver,
        request_sender,
        successor_room: details.timeline.room().successor_room(),
        is_encrypted: details.timeline.room().encryption_state().is_encrypted(),
    })
}

fn username_to_full_user_id(
    username: &str,
    homeserver: Option<&str>,
) -> Option<OwnedUserId> {
    username
        .try_into()
        .ok()
        .or_else(|| {
            let homeserver_url = homeserver?;
            let user_id_str = if username.starts_with("@") {
                format!("{}:{}", username, homeserver_url)
            } else {
                format!("@{}:{}", username, homeserver_url)
            };
            user_id_str.as_str().try_into().ok()
        })
}


const ROOM_METADATA_TTL: Duration = Duration::from_secs(180);

fn room_metadata_is_fresh(metadata_at: Option<Instant>, now: Instant) -> bool {
    metadata_at.is_some_and(|at| now.duration_since(at) < ROOM_METADATA_TTL)
}

#[derive(Default, Clone, Copy, PartialEq, Debug)]
struct RoomMetadataChanges {
    tags: bool,
    power: bool,
    members: bool,
}
impl RoomMetadataChanges {
    fn observe(&mut self, kind: &str) {
        match kind {
            "m.tag" => self.tags = true,
            "m.room.power_levels" => self.power = true,
            "m.room.member" | "m.room.avatar" | "m.room.name" | "m.room.canonical_alias" => self.members = true,
            "m.room.redaction" => *self = Self::all(),
            _ => {}
        }
    }
    fn all() -> Self { Self { tags: true, power: true, members: true } }

    fn from_update(update: &matrix_sdk::sync::JoinedRoomUpdate) -> Self {
        use matrix_sdk::sync::State;
        let mut changed = Self::default();
        changed.members = update.avatar_changes.as_ref().is_some_and(|changes| !changes.is_empty())
            || !update.ambiguity_changes.is_empty();
        let (State::Before(events) | State::After(events)) = &update.state;
        for event in events {
            if let Ok(Some(kind)) = event.get_field::<String>("type") { changed.observe(&kind); }
        }
        for event in &update.timeline.events {
            if let Ok(Some(kind)) = event.raw().get_field::<String>("type") { changed.observe(&kind); }
        }
        for event in &update.account_data {
            if let Ok(Some(kind)) = event.get_field::<String>("type") { changed.observe(&kind); }
        }
        changed
    }
}

#[cfg(test)]
#[test]
fn room_metadata_reads_follow_state_not_message_traffic() {
    let mut changes = RoomMetadataChanges::default();
    for kind in ["m.room.message", "m.room.encrypted", "m.receipt", "m.typing"] {
        changes.observe(kind);
    }
    assert_eq!(changes, RoomMetadataChanges::default());
    changes.observe("m.tag");
    assert!(changes.tags && !changes.power && !changes.members);
    changes.observe("m.room.power_levels");
    assert!(changes.power && !changes.members);
    changes.observe("m.room.member");
    assert_eq!(changes, RoomMetadataChanges::all());
    for kind in ["m.room.avatar", "m.room.name", "m.room.canonical_alias"] {
        let mut change = RoomMetadataChanges::default();
        change.observe(kind);
        assert!(change.members);
    }
}

#[cfg(test)]
#[test]
fn lagged_room_metadata_invalidation_marks_cache_stale_without_underflow() {
    let now = Instant::now();
    assert!(!room_metadata_is_fresh(None, now));
    assert!(room_metadata_is_fresh(Some(now), now));
    assert!(room_metadata_is_fresh(Some(now), now + (ROOM_METADATA_TTL - Duration::from_secs(1))));
    assert!(!room_metadata_is_fresh(Some(now), now + ROOM_METADATA_TTL));
}

/// Info we store about a room received by the room list service.
///
/// This struct is necessary in order for us to track the previous state
/// of a room received from the room list service, so that we can
/// determine what room data has changed since the last update.
/// We can't just store the `matrix_sdk::Room` object itself,
/// because that is a shallow reference to an inner room object within
/// the room list service.
#[derive(Clone)]
struct RoomListServiceRoomInfo {
    metadata_at: Option<Instant>,
    heroes: Vec<matrix_sdk::RoomHero>,
    notable_tags: (bool, bool),
    room_id: OwnedRoomId,
    state: RoomState,
    is_direct: bool,
    is_space: bool,
    is_moments: bool,
    is_marked_unread: bool,
    is_tombstoned: bool,
    is_encrypted: bool,
    tags: Option<Tags>,
    user_power_levels: Option<UserPowerLevels>,
    latest_event_timestamp: Option<MilliSecondsSinceUnixEpoch>,
    num_unread_messages: u64,
    num_unread_mentions: u64,
    display_name: Option<RoomDisplayName>,
    room_avatar: Option<OwnedMxcUri>,
    avatar_members: Vec<RoomAvatarMember>,
    member_count: u64,
    canonical_alias: Option<OwnedRoomAliasId>,
    alt_aliases: Vec<OwnedRoomAliasId>,
    /// Only ever set for invited rooms.
    inviter_info: Option<InviterInfo>,
    room: matrix_sdk::Room,
}
impl RoomListServiceRoomInfo {
    async fn from_room(
        room: matrix_sdk::Room,
        current_user_id: &Option<OwnedUserId>,
        fetch_power_levels: bool,
    ) -> Self {
        Self::refresh(room, current_user_id, fetch_power_levels, None, RoomMetadataChanges::all()).await
    }

    async fn refresh(
        room: matrix_sdk::Room,
        current_user_id: &Option<OwnedUserId>,
        fetch_power_levels: bool,
        previous: Option<&Self>,
        mut changes: RoomMetadataChanges,
    ) -> Self {
        let now = Instant::now();
        let previous = previous.filter(|old| old.room_id == room.room_id()
            && old.state == RoomState::Joined && room.state() == RoomState::Joined
            && room_metadata_is_fresh(old.metadata_at, now));
        let heroes = room.clone_info().heroes().to_vec();
        let notable_tags = (room.is_favourite(), room.is_low_priority());
        let member_count = room.active_members_count();
        let room_avatar = room.avatar_url();
        if let Some(old) = previous {
            changes.tags |= old.notable_tags != notable_tags;
            changes.members |= old.heroes != heroes || old.member_count != member_count
                || old.room_avatar != room_avatar || old.is_direct != (room.direct_targets_length() > 0);
        }
        // Joined-room DM state and cached display names already live in the SDK.
        // Parallelize fetching of independent room data.
        // Only joined rooms actually use tags and power levels.
        let (is_direct, tags, display_name, user_power_levels, inviter_info) = tokio::join!(
            room.is_direct(),
            async {
                if !changes.tags && let Some(old) = previous { return Ok(old.tags.clone()); }
                if room.state() == RoomState::Joined { room.tags().await } else { Ok(None) }
            },
            room.display_name(),
            async {
                if !changes.power && let Some(levels) = previous.and_then(|old| old.user_power_levels) {
                    return Some(levels);
                }
                if !fetch_power_levels || room.state() != RoomState::Joined { return None; }
                let Some(user_id) = current_user_id else { return None; };
                UserPowerLevels::from_room(&room, user_id.deref()).await
            },
            async {
                if room.state() != RoomState::Invited { return None; }
                let invite = room.invite_details().await
                    .inspect_err(|e| warning!("Couldn't obtain who invited us to room {}: {e}", room.room_id()))
                    .ok()?;
                let inviter = invite.inviter;
                Some(InviterInfo {
                    display_name: inviter.as_ref().and_then(|m| m.display_name().map(str::to_owned)),
                    avatar_url: inviter.and_then(|m| m.avatar_url().map(ToOwned::to_owned)),
                    user_id: invite.inviter_id,
                })
            }
        );

        Self {
            metadata_at: previous.map_or(Some(now), |old| old.metadata_at),
            heroes,
            notable_tags,
            room_id: room.room_id().to_owned(),
            state: room.state(),
            is_direct: is_direct.unwrap_or(false),
            is_space: room.is_space(),
            is_moments: crate::moments::is_moments(&room),
            is_marked_unread: room.is_marked_unread(),
            is_tombstoned: room.is_tombstoned(),
            is_encrypted: room.encryption_state().is_encrypted(),
            tags: tags.ok().flatten(),
            user_power_levels,
            latest_event_timestamp: room.latest_event_timestamp(),
            num_unread_messages: room.num_unread_messages(),
            num_unread_mentions: room.num_unread_mentions(),
            display_name: display_name.ok(),
            avatar_members: if room_avatar.is_some() || room.is_space() {
                Vec::new()
            } else if !changes.members && let Some(old) = previous {
                old.avatar_members.clone()
            } else {
                room_avatar_member_profiles(&room).await
            },
            room_avatar,
            member_count,
            canonical_alias: room.canonical_alias(),
            alt_aliases: room.alt_aliases(),
            inviter_info,
            room,
        }
    }


}

/// Aborts all handles in parallel, then awaits each so their Drop chain
/// (Arcs, channels, etc.) finishes before we move on.
async fn abort_and_await_handles(handles: &mut Vec<JoinHandle<()>>) {
    for h in handles.iter() {
        h.abort();
    }
    for h in handles.drain(..) {
        // Skip handles we've already consumed, as those would block forever.
        if !h.is_finished() {
            let _ = h.await;
        }
    }
}

/// Performs the Matrix client login or session restore, and starts the main sync service.
///
/// After starting the sync service, this also starts the main room list service loop
/// and the main space service loop.
async fn start_matrix_client_login_and_sync(rt: Handle) {
    let refresh_result = tokio::task::spawn_blocking(crate::accounts::refresh)
        .await
        .map_err(|error| anyhow!("accounts refresh worker failed: {error}"))
        .and_then(|res| res);
    if let Err(error) = &refresh_result {
        Cx::post_action(LoginAction::LoginFailure(format!("Could not load saved accounts: {error}")));
        // Never prune databases when discovery or migration failed.
    } else {
        persistence::cleanup_orphan_db_dirs().await;
    }
    // Run clean up before anything else, like creating new db dirs.

    // Create a channel for sending requests from the main UI thread to a background worker task.
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel::<(u64, MatrixRequest)>();
    REQUEST_SENDER.lock().unwrap().replace(sender);

    let (account_sender, mut account_receiver) = tokio::sync::mpsc::unbounded_channel();
    let (login_sender, mut login_receiver) = tokio::sync::mpsc::channel(1);

    // Spawn the async worker task that handles matrix requests.
    // We must do this now such that the matrix worker task can listen for incoming login requests
    // from the UI, and forward them to this task (via the login_sender --> login_receiver).
    let mut matrix_worker_task_handle = rt.spawn(matrix_worker_task(receiver, login_sender, account_sender));

    let most_recent_user_id = persistence::most_recent_user_id().await;
    log!("Most recent user ID: {most_recent_user_id:?}");
    #[cfg(any(target_os = "ios", target_os = "android", target_env = "ohos"))]
    let cli_parse_result: Option<Cli> = None;
    #[cfg(not(any(target_os = "ios", target_os = "android", target_env = "ohos")))]
    let cli_parse_result: Option<Cli> = Cli::try_parse().ok();
    let cli_has_valid_username_password = cli_parse_result
        .as_ref()
        .is_some_and(|cli| !cli.user_id.is_empty() && !cli.password.is_empty());
    log!("CLI parsing succeeded? {}. CLI has valid UN+PW? {}",
        cli_parse_result.is_some(),
        cli_has_valid_username_password,
    );
    #[cfg(any(target_os = "ios", target_os = "android", target_env = "ohos"))]
    let force_login_from_cli = false;
    #[cfg(not(any(target_os = "ios", target_os = "android", target_env = "ohos")))]
    let force_login_from_cli = std::env::args()
        .any(|arg| arg == "--login-screen" || arg == "--force-login");
    let wait_for_login = !cli_has_valid_username_password
        && (most_recent_user_id.is_none() || force_login_from_cli);
    log!("Waiting for login? {}", wait_for_login);

    if wait_for_login && refresh_result.is_ok() && get_client().is_none() {
        Cx::post_action(LoginAction::AccountPickerReady);
    }
    let new_login_opt = if !wait_for_login {
        let specified_username = cli_parse_result.as_ref().and_then(|cli|
            username_to_full_user_id(
                &cli.user_id,
                cli.homeserver.as_deref(),
            )
        );
        let restore_user = specified_username.or(most_recent_user_id);
        // A first start, or an account named on the command line that was
        // never saved here, has nothing to restore: that is not a failure.
        let restored = match restore_user.as_ref()
            .filter(|user| persistence::session_file_path(user).exists())
        {
            Some(user) => {
                log!("Trying to restore session for user: {user}");
                restore_previous_login(restore_user.clone()).await.map_err(Some)
            }
            None => {
                log!("No saved session to restore for {restore_user:?}");
                Err(None)
            }
        };
        match restored {
            Ok(session) => Some(session),
            Err(e) => {
                if let Some(e) = e {
                    let status_err = if crate::login::homeserver::discovery_unavailable(&e) {
                        crate::i18n::tr("The sign-in server is temporarily unavailable. Select your saved account to retry.")
                    } else {
                        "Could not restore previous user session.\n\nPlease login again."
                    };
                    // `{:#}` gives the cause chain without the backtrace.
                    log!("{status_err} Error: {e:#}");
                    Cx::post_action(LoginAction::LoginFailure(status_err.to_string()));
                }

                if cli_has_valid_username_password && let Some(cli) = &cli_parse_result {
                    log!("Attempting auto-login from CLI arguments as user '{}'...", cli.user_id);
                    Cx::post_action(LoginAction::CliAutoLogin {
                        user_id: cli.user_id.clone(),
                        homeserver: cli.homeserver.clone(),
                    });
                    match login(cli, LoginRequest::LoginByCli).await {
                        Ok(new_login) => Some(new_login),
                        Err(e) => {
                            error!("CLI-based login failed: {e:?}");
                            Cx::post_action(LoginAction::LoginFailure(
                                format!("Could not login with CLI-provided arguments.\n\nPlease login manually.\n\nError: {e}")
                            ));
                            enqueue_rooms_list_update(RoomsListUpdate::Status {
                                status: format!("Login failed: {e:?}"),
                            });
                            None
                        }
                    }
                } else {
                    None
                }
            }
        }
    } else {
        None
    };
    let cli: Cli = cli_parse_result.unwrap_or_default();
    // `initial_client_opt` holds the client obtained from the session restore or CLI auto-login.
    // On subsequent iterations of the login loop (after a post-auth setup failure), it is `None`,
    // which causes the loop to wait for the user to submit a new manual login request.
    let mut initial_client_opt = new_login_opt;

    'login_loop: loop {
        let (client, _sync_token) = match initial_client_opt.take() {
            Some(login) => login,
            None => {
                loop {
                    log!("Waiting for login request...");
                    let request = tokio::select! {
                        request = login_receiver.recv() => request,
                        target = account_receiver.recv() => {
                            if let Some(target) = target {
                                if crate::hagency::backend::Service::suspend_current().await.is_err() {
                                    Cx::post_action(LoginAction::LoginFailure("Agent shutdown needs recovery before switching accounts.".into()));
                                    return;
                                }
                                crate::account_session::close().await;
                                if let Err(error) = change_account_ui().await {
                                    Cx::post_action(LoginAction::LoginFailure(error.to_string()));
                                    // Fail closed: a different account must not start
                                    // until the old UI has acknowledged cleanup.
                                    return;
                                }
                                crate::account_session::open();
                                if target.is_none() { Cx::post_action(LoginAction::AccountPickerReady); }
                                ACCOUNT_CHANGING.store(false, Ordering::Release);
                                if let Some(user) = target {
                                    match restore_previous_login(Some(user)).await {
                                        Ok(session) => break session,
                                        Err(error) => Cx::post_action(LoginAction::LoginFailure(format!("Could not restore this account. Sign in again or choose another saved account.\n\n{error}"))),
                                    }
                                }
                            }
                            continue;
                        }
                    };
                    match request {
                        Some(login_request) => {
                            match login(&cli, login_request).await {
                                Ok((client, sync_token)) => break (client, sync_token),
                                Err(e) => {
                                    error!("Login failed: {e:?}");
                                    Cx::post_action(LoginAction::LoginFailure(format!("{e}")));
                                    enqueue_rooms_list_update(RoomsListUpdate::Status {
                                        status: format!("Login failed: {e}"),
                                    });
                                }
                            }
                        },
                        None => {
                            error!("BUG: login_receiver hung up unexpectedly");
                            let err = String::from("Please restart Rinx.\n\nUnable to listen for login requests.");
                            Cx::post_action(LoginAction::LoginFailure(err.clone()));
                            enqueue_rooms_list_update(RoomsListUpdate::Status {
                                status: err,
                            });
                            return;
                        }
                    }
                }
            }
        };

        let logged_in_user_id: OwnedUserId = client.user_id()
            .expect("BUG: Client::user_id() returned None after successful login!")
            .to_owned();
        let status = format!("Logged in as {}.\n → Loading rooms...", logged_in_user_id);
        enqueue_rooms_list_update(RoomsListUpdate::Status { status });

        // Store this active client in our global Client state so that other tasks can access it.
        if let Some(_existing) = replace_client(Some(client.clone())) {
            error!("BUG: unexpectedly replaced an existing client when initializing the matrix client.");
        }

        // Track all async tasks so we can nicely clean them up with abort+await.
        // Generally anything that holds a reference to `Client` should be here.
        let mut subscriber_task_handles: Vec<JoinHandle<()>> = Vec::new();

        // Warm the homeserver's supported-versions cache off the pre-SessionReady critical path.
        {
            let versions_client = client.clone();
            subscriber_task_handles.push(crate::account_session::spawn(async move {
                if let Err(e) = versions_client.supported_versions().await {
                    warning!("Couldn't cache the homeserver's supported versions: {e:?}");
                }
            }));
        }

        // Listen for changes to our verification status and incoming verification requests.
        subscriber_task_handles.push(add_verification_event_handlers_and_sync_client(client.clone()));
        subscriber_task_handles.push(handle_user_identities_subscriber(client.clone()));
        // Questions Agents ask in rooms arrive as room messages of their own type.
        #[cfg(feature = "agent_chat")]
        crate::hagency::pending_questions::attach(&client);
        // An avatar or name changed on another device arrives as member events.
        crate::profile::own_profile_watch::attach(&client);

        // Listen for updates to the blocked user list.
        subscriber_task_handles.push(handle_blocked_user_list_subscriber(client.clone()));
        subscriber_task_handles.push(crate::account_session::spawn(crate::moments::dm_sharing::dm_sharing_loop()));
        subscriber_task_handles.push(handle_room_notification_subscriber(client.clone()));
        subscriber_task_handles.push(watch_room_membership(&client));
        subscriber_task_handles.push(crate::system_notifications::attach(client.clone()));

        Cx::post_action(LoginAction::Status {
            title: "Connecting".into(),
            status: "Setting up sync service...".into(),
        });
        let (sync_service_res, app_state_res) = tokio::join!(
            SyncService::builder(client.clone())
                .with_offline_mode()
                .build(),
            load_app_state(&logged_in_user_id),
        );
        let sync_service = match sync_service_res {
            Ok(ss) => ss,
            Err(e) => {
                error!("Failed to create SyncService: {e:?}");
                let err_msg = if is_invalid_token_error(&e) {
                    "Your login token is no longer valid.\n\nPlease log in again.".to_string()
                } else {
                    format!("Please restart Rinx.\n\nFailed to create Matrix sync service: {e}.")
                };
                Cx::post_action(LoginAction::LoginFailure(err_msg.clone()));
                enqueue_popup_notification(err_msg.clone(), PopupKind::Error, None);
                enqueue_rooms_list_update(RoomsListUpdate::Status { status: err_msg });
                // Clear the stored client so the next login attempt doesn't trigger the
                // "unexpectedly replaced an existing client" warning.
                let _ = replace_client(None);
                abort_and_await_handles(&mut subscriber_task_handles).await;
                continue 'login_loop;
            }
        };

        // Signal login success now that SyncService::build() has already succeeded,
        // which is the only step that can fail with an invalid/expired token.
        // Doing this before sync_service.start() lets the UI transition to the home screen
        // without waiting for the sync loop to begin.
        TOKEN_EXPIRED.store(false, Ordering::Release);
        // Start the new session watcher after clearing the old session's fence.
        // Its immediate check must neither exit on the old flag nor have a new
        // rejection cleared after it has synchronously retired native authority.
        let session = crate::matrix_context::SessionPin::capture(&client)
            .expect("logged-in SDK client has session metadata");
        subscriber_task_handles.push(handle_session_changes(client.clone(), session.clone()));
        let mut app_state = match app_state_res {
            Ok(state) => state.unwrap_or_default(),
            Err(error) => {
                error!("Failed to restore app state: {error}");
                enqueue_popup_notification("Could not restore the previous session's app state.", PopupKind::Warning, None);
                Default::default()
            }
        };
        app_state.retain_accessible_rooms(|id| client.get_room(id).map(|room| room.state()));
        Cx::post_action(crate::app::SessionReady { session: session.clone(), app_state });
        subscriber_task_handles.push(handle_sync_indicator_subscriber(&sync_service));
        subscriber_task_handles.push(handle_sync_service_state_subscriber(sync_service.state(), session));

        let room_list_service = sync_service.room_list_service();
        subscriber_task_handles.push(handle_profile_sync_recovery(
            room_list_service.state(), logged_in_user_id.to_owned(),
        ));
        subscriber_task_handles.push(watch_first_sync(room_list_service.state()));
        subscriber_task_handles.push(spawn_cross_signing_bootstrap(
            client.clone(),
            room_list_service.state(),
        ));
        let sync_service = Arc::new(sync_service);

        if let Some(_existing) = SYNC_SERVICE.lock().unwrap().replace(sync_service) {
            error!("BUG: unexpectedly replaced an existing sync service when initializing the matrix client.");
        }
        apply_sync_service_desired_state("initial Matrix sync startup").await;

        // Bounds each cached media row, so a cache read needs no bound on the whole database.
        if let Err(e) = client.media().set_media_retention_policy(crate::media_cache_reader::retention_policy()).await {
            warning!("Could not set the media cache's retention policy: {e}");
        }
        // Subscribe before enabling the send queue so we get ALL the updates possible,
        // especially for pending messages that were not yet sent.
        subscriber_task_handles.push(handle_send_queue_subscriber(client.clone()));
        client.send_queue().enable_upload_progress(true);
        client.send_queue().set_enabled(true).await;

        // Account closure aborts these tasks before the logout notification can
        // win the select below. Keep their original epoch so that a normal
        // transition is distinguishable even after another scope has opened.
        let service_epoch = crate::account_session::epoch();
        let mut room_list_service_task = crate::account_session::spawn(room_list_service_loop(room_list_service));
        let mut space_service_task = crate::account_session::spawn(space_service_loop(client.clone()));
        // If the space service fails, we shouldn't kill everything, room sync can still happen.
        let mut is_space_service_alive = true;

        // Now, this task becomes an infinite loop that monitors the state of the
        // three core matrix-related background tasks that we just spawned above.
        let mut account_change = None;
        #[allow(clippy::never_loop)] // unsure if needed, just following tokio's examples.
        loop {
            tokio::select! {
                target = account_receiver.recv() => {
                    account_change = target;
                    break;
                }
                // If we were notified but it got cancelled, check the TOKEN_EXPIRED bool.
                _ = TOKEN_EXPIRED_NOTIFY.notified() => {
                    if !TOKEN_EXPIRED.load(Ordering::Acquire) {
                        continue;
                    }
                    break;
                }
                _ = LOGOUT_NOTIFY.notified() => {
                    if !is_logout_in_progress() {
                        continue;
                    }
                    log!("Login loop received logout signal");
                    break;
                }
                result = &mut matrix_worker_task_handle => {
                    match result {
                        Ok(Ok(())) => {
                            // Check if this is due to logout
                            if is_logout_in_progress() {
                                log!("matrix worker task ended due to logout");
                            } else {
                                error!("BUG: matrix worker task ended unexpectedly!");
                            }
                        }
                        Ok(Err(e)) => {
                            // Check if this is due to logout
                            if is_logout_in_progress() {
                                log!("matrix worker task ended with error due to logout: {e:?}");
                            } else {
                                error!("Error: matrix worker task ended:\n\t{e:?}");
                            }
                        },
                        Err(e) => {
                            error!("BUG: failed to join matrix worker task: {e:?}");
                        }
                    }
                    break;
                }
                result = &mut room_list_service_task => {
                    match result {
                        Err(e) if e.is_cancelled() && (
                            crate::account_session::is_closing()
                            || crate::account_session::epoch() != service_epoch
                        ) => {
                            log!("Room list service stopped for the account transition");
                        }
                        Ok(Ok(())) => {
                            error!("BUG: room list service loop task ended unexpectedly!");
                        }
                        Ok(Err(e)) => {
                            error!("Error: room list service loop task ended:\n\t{e:?}");
                            rooms_list::enqueue_rooms_list_update(RoomsListUpdate::Status {
                                status: e.to_string(),
                            });
                            enqueue_popup_notification(
                                format!("Room list service  error: {e}"),
                                PopupKind::Error,
                                None,
                            );
                        },
                        Err(e) => {
                            error!("BUG: failed to join room list service loop task: {e:?}");
                        }
                    }
                    break;
                }
                result = &mut space_service_task, if is_space_service_alive => {
                    is_space_service_alive = false;
                    match result {
                        Err(e) if e.is_cancelled() && (
                            crate::account_session::is_closing()
                            || crate::account_session::epoch() != service_epoch
                        ) => {
                            log!("Space service stopped for the account transition");
                        }
                        Ok(Ok(())) => {
                            error!("BUG: space service loop task ended unexpectedly!");
                        }
                        Ok(Err(e)) => {
                            error!("Error: space service loop task ended:\n\t{e:?}");
                            enqueue_popup_notification(
                                format!("Spaces sync service has died. Rooms will still be synced, but spaces won't until you restart Rinx.\n\nError: {e}"),
                                PopupKind::Error,
                                None,
                            );
                        },
                        Err(e) => {
                            error!("BUG: failed to join space service loop task: {e:?}");
                        }
                    }
                    continue;
                }
            }
        }

        if let Some(target) = account_change {
            // Freeze launches, stop the SDK and drain old callbacks before clearing
            // globals/UI. Switching never sends Matrix logout or removes keys.
            client.send_queue().set_enabled(false).await;
            if let Some(service) = get_sync_service() { service.stop().await; }
            if crate::hagency::backend::Service::suspend_current().await.is_err() {
                Cx::post_action(LoginAction::LoginFailure("Agent shutdown needs recovery before switching accounts.".into()));
                return;
            }
            crate::account_session::close().await;
            let (done, ready) = tokio::sync::oneshot::channel();
            submit_async_request(MatrixRequest::ClearWorkerSession(done));
            let _ = ready.await;
            while login_receiver.try_recv().is_ok() {}
            if let Err(error) = change_account_ui().await {
                Cx::post_action(LoginAction::LoginFailure(error.to_string()));
                return;
            }
            crate::account_session::open();
            if target.is_none() { Cx::post_action(LoginAction::AccountPickerReady); }
            ACCOUNT_CHANGING.store(false, Ordering::Release);
            if let Some(user) = target {
                match restore_previous_login(Some(user)).await {
                    Ok(session) => initial_client_opt = Some(session),
                    Err(error) => Cx::post_action(LoginAction::LoginFailure(format!("Could not restore this account. Sign in again or choose another saved account.\n\n{error}"))),
                }
            }
            continue 'login_loop;
        }
        let was_token_expired = TOKEN_EXPIRED.load(Ordering::Acquire);
        let was_logout = is_logout_in_progress();
        if was_token_expired || was_logout {
            if was_token_expired && !was_logout {
                client.send_queue().set_enabled(false).await;
                if let Some(service) = get_sync_service() { service.stop().await; }
                // Loss of SDK proof stops access. It does not withdraw device consent.
                if crate::hagency::backend::Service::suspend_current().await.is_err() {
                    Cx::post_action(LoginAction::LoginFailure("Agent authorization cleanup needs recovery before signing in again.".into()));
                    return;
                }
                crate::account_session::close().await;
                let (done, ready) = tokio::sync::oneshot::channel();
                submit_async_request(MatrixRequest::ClearWorkerSession(done));
                let _ = ready.await;
                if let Err(error) = change_account_ui().await {
                    ACCOUNT_CHANGING.store(true, Ordering::Release);
                    Cx::post_action(LoginAction::LoginFailure(error.to_string()));
                    return;
                }
                crate::account_session::open();
            }
            if was_token_expired && client.oauth().full_session().is_some() {
                if let Some(user) = client.user_id() {
                    *OAUTH_REAUTH.lock().unwrap() = Some((client.homeserver().to_string(), user.to_owned()));
                }
            }
            if was_token_expired && !was_logout {
                Cx::post_action(LoginAction::AccountPickerReady);
                Cx::post_action(LoginAction::LoginFailure("This account's session expired. Sign in again or choose another saved account.".into()));
            }
            if was_token_expired {
                log!("Token expired; cleaning up session state and waiting for re-login.");
            } else {
                log!("Logout in progress; cleaning up session state and waiting for re-login.");
            }
            // `is_finished()` skips handles already consumed by the select!
            // above; awaiting them again would block forever.
            room_list_service_task.abort();
            space_service_task.abort();
            for h in &subscriber_task_handles {
                h.abort();
            }
            if !room_list_service_task.is_finished() {
                let _ = room_list_service_task.await;
            }
            if !space_service_task.is_finished() {
                let _ = space_service_task.await;
            }
            for h in subscriber_task_handles.drain(..) {
                if !h.is_finished() {
                    let _ = h.await;
                }
            }
            // No-ops if `clear_app_state` already cleared these.
            let _ = replace_client(None);
            let _ = SYNC_SERVICE.lock().unwrap().take();
            SYNC_SERVICE_ASSUMED_RUNNING.store(false, Ordering::Release);
            continue 'login_loop;
        }
        // Unexpected break (e.g. matrix_worker_task panicked).
        room_list_service_task.abort();
        space_service_task.abort();
        for h in &subscriber_task_handles {
            h.abort();
        }
        if !room_list_service_task.is_finished() {
            let _ = room_list_service_task.await;
        }
        if !space_service_task.is_finished() {
            let _ = space_service_task.await;
        }
        for h in subscriber_task_handles.drain(..) {
            if !h.is_finished() {
                let _ = h.await;
            }
        }
        return;
    }
}


/// A max limit on concurrent tasks so that we don't tie up all the CPUs
/// (potentially starving the main thread).
static MAX_CONCURRENCY: LazyLock<usize> = LazyLock::new(||
    std::thread::available_parallelism() // SMT/hyperthreads
        .map_or(4, |n| n.get())
        .min(num_cpus::get_physical()) // real CPU count
        .saturating_sub(2) // leave a core or two for the main UI thread, etc
        .clamp(2, 16)
);

/// The main async task that listens for changes to all rooms.
async fn room_list_service_loop(room_list_service: Arc<RoomListService>) -> Result<()> {
    let all_rooms_list = room_list_service.all_rooms().await?;
    handle_room_list_service_loading_state(all_rooms_list.loading_state());

    let (room_diff_stream, room_list_dynamic_entries_controller) =
        // TODO: paginate room list to avoid loading all rooms at once
        all_rooms_list.entries_with_dynamic_adapters(usize::MAX);

    // By default, our rooms list should only show rooms that are:
    // 1. not spaces, except invited ones (joined spaces are handled by the SpaceService,
    //    which can only ever see spaces we've already joined),
    // 2. not left (clients don't typically show rooms that the user has already left),
    // 3. not outdated (don't show tombstoned rooms whose successor is already joined).
    room_list_dynamic_entries_controller.set_filter(Box::new(
        filters::new_filter_all(vec![
            Box::new(filters::new_filter_any(vec![
                Box::new(filters::new_filter_not(Box::new(filters::new_filter_space()))),
                Box::new(filters::new_filter_invite()),
            ])),
            Box::new(filters::new_filter_non_left()),
            Box::new(filters::new_filter_deduplicate_versions()),
        ])
    ));

    let mut all_known_rooms: Vector<RoomListServiceRoomInfo> = Vector::new();
    let mut subscribed_rooms: HashSet<OwnedRoomId, ConstHasher> = HashSet::default();
    let current_user_id = current_user_id();

    // The previous session's rooms are still loaded if it ended without a full logout, e.g., an expired token.
    ALL_JOINED_ROOMS.lock().unwrap().clear();
    enqueue_rooms_list_update(RoomsListUpdate::ClearRooms);
    enqueue_rooms_list_update(RoomsListUpdate::RoomOrderUpdate(VecDiff::Clear));

    pin_mut!(room_diff_stream);
    let mut updates = room_list_service.client().subscribe_to_all_room_updates();
    let mut fallback = tokio::time::interval(Duration::from_secs(2));
    fallback.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut cursor = 0usize;
    loop {
        // State and account data may arrive before or after a list diff, or
        // without one. Apply them independently to the current indexed row.
        let batch = tokio::select! {
            batch = room_diff_stream.next() => match batch { Some(batch) => batch, None => break },
            result = updates.recv() => {
                match result {
                    Ok(batch) => for (id, update) in &batch.joined {
                        let changes = RoomMetadataChanges::from_update(update);
                        if changes == RoomMetadataChanges::default() { continue; }
                        let Some(index) = all_known_rooms.iter().position(|old| &old.room_id == id) else { continue };
                        let old = &all_known_rooms[index];
                        if old.state != RoomState::Joined || old.room.state() != old.state { continue; }
                        let new = RoomListServiceRoomInfo::refresh(old.room.clone(), &current_user_id, true, Some(old), changes).await;
                        update_room(old, &new, &room_list_service).await?;
                        all_known_rooms.set(index, new);
                    },
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        for old in all_known_rooms.iter_mut() { old.metadata_at = None; }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
                continue;
            }
            _ = fallback.tick() => {
                // Bound fallback work even when many quiet rooms expire together.
                if !all_known_rooms.is_empty() {
                    cursor = (cursor + 1) % all_known_rooms.len();
                    let old = &all_known_rooms[cursor];
                    if old.state == RoomState::Joined && old.room.state() == old.state && !room_metadata_is_fresh(old.metadata_at, Instant::now()) {
                        let new = RoomListServiceRoomInfo::from_room(old.room.clone(), &current_user_id, true).await;
                        update_room(old, &new, &room_list_service).await?;
                        all_known_rooms.set(cursor, new);
                    }
                }
                continue;
            }
        };
        // A batch that moves a room removes it and inserts it again: the UI applies such a
        // batch at once, so the room never vanishes. Others (the first load) still stream in.
        let moves_rooms = batch.iter().any(|diff| matches!(diff,
            VectorDiff::Remove { .. } | VectorDiff::PopFront | VectorDiff::PopBack
        ));
        let rooms_list_batch = if moves_rooms {
            Some(crate::home::rooms_list::hold_rooms_list_updates().await)
        } else {
            None
        };
        let mut peekable_diffs = batch.into_iter().peekable();
        while let Some(diff) = peekable_diffs.next() {
            let is_reset = matches!(diff, VectorDiff::Reset { .. });
            match diff {
                VectorDiff::Append { values: new_rooms }
                | VectorDiff::Reset { values: new_rooms } => {
                    // Append and Reset are identical, except that Reset replaces the list instead of adding to it.
                    let _num_new_rooms = new_rooms.len();
                    let mut old_rooms: HashMap<OwnedRoomId, RoomListServiceRoomInfo, ConstHasher> = HashMap::default();
                    if is_reset {
                        if LOG_ROOM_LIST_DIFFS { log!("room_list: diff Reset, old length {}, new length {}", all_known_rooms.len(), new_rooms.len()); }
                        // The SDK sends the whole list again whenever we fall behind on its updates,
                        // so most of these rooms are ones we already have, and those stay loaded.
                        old_rooms.extend(
                            std::mem::take(&mut all_known_rooms)
                                .into_iter()
                                .map(|room| (room.room_id.clone(), room)),
                        );
                    } else {
                        if LOG_ROOM_LIST_DIFFS { log!("room_list: diff Append, old length {}, adding {} new items", all_known_rooms.len(), _num_new_rooms); }
                    }

                    // Parallelize creating each room's RoomListServiceRoomInfo and adding/updating that room.
                    // We limit concurrency to ensure that the CPUs don't get flooded by a huge initial sync.
                    let new_room_infos: Vec<RoomListServiceRoomInfo> = stream::iter(
                        new_rooms.into_iter().map(|room| {
                            let old_room = old_rooms.remove(room.room_id());
                            async {
                                let room_info = RoomListServiceRoomInfo::from_room(room.into_inner(), &current_user_id, old_room.is_some()).await;
                                let result = match old_room {
                                    // We may have missed updates to a room we already have, so we check it for changes.
                                    Some(old_room) => update_room(&old_room, &room_info, &room_list_service).await,
                                    None => add_new_room(&room_info, &room_list_service).await,
                                };
                                if let Err(e) = result {
                                    error!("Failed to add/update room: {:?} ({}); error: {:?}", room_info.display_name, room_info.room_id, e);
                                }
                                room_info
                            }
                        })
                    ).buffered(*MAX_CONCURRENCY).collect().await;

                    // Send room order update with the new room IDs
                    let room_ids = new_room_infos.iter()
                        .map(|r| r.room_id.clone())
                        .collect::<Vec<_>>();
                    if is_reset {
                        // Any old rooms left over aren't in the new list.
                        for room in old_rooms.values() {
                            remove_room(room);
                        }
                        // Replacing the order in one update means the rooms list never sees an empty one.
                        enqueue_rooms_list_update(RoomsListUpdate::RoomOrderUpdate(
                            VecDiff::Reset { values: room_ids }
                        ));
                    } else if !room_ids.is_empty() {
                        enqueue_rooms_list_update(RoomsListUpdate::RoomOrderUpdate(
                            VecDiff::Append { values: room_ids }
                        ));
                    }
                    all_known_rooms.extend(new_room_infos);
                }
                VectorDiff::Clear => {
                    if LOG_ROOM_LIST_DIFFS { log!("room_list: diff Clear"); }
                    all_known_rooms.clear();
                    ALL_JOINED_ROOMS.lock().unwrap().clear();
                    enqueue_rooms_list_update(RoomsListUpdate::RoomOrderUpdate(VecDiff::Clear));
                    enqueue_rooms_list_update(RoomsListUpdate::ClearRooms);
                }
                VectorDiff::PushFront { value: new_room } => {
                    if LOG_ROOM_LIST_DIFFS { log!("room_list: diff PushFront"); }
                    let new_room = RoomListServiceRoomInfo::from_room(new_room.into_inner(), &current_user_id, true).await;
                    let room_id = new_room.room_id.clone();
                    add_new_room(&new_room, &room_list_service).await?;
                    enqueue_rooms_list_update(RoomsListUpdate::RoomOrderUpdate(
                        VecDiff::PushFront { value: room_id }
                    ));
                    all_known_rooms.push_front(new_room);
                }
                VectorDiff::PushBack { value: new_room } => {
                    if LOG_ROOM_LIST_DIFFS { log!("room_list: diff PushBack"); }
                    let new_room = RoomListServiceRoomInfo::from_room(new_room.into_inner(), &current_user_id, true).await;
                    let room_id = new_room.room_id.clone();
                    add_new_room(&new_room, &room_list_service).await?;
                    enqueue_rooms_list_update(RoomsListUpdate::RoomOrderUpdate(
                        VecDiff::PushBack { value: room_id }
                    ));
                    all_known_rooms.push_back(new_room);
                }
                remove_diff @ VectorDiff::PopFront => {
                    if LOG_ROOM_LIST_DIFFS { log!("room_list: diff PopFront"); }
                    if let Some(room) = all_known_rooms.pop_front() {
                        enqueue_rooms_list_update(RoomsListUpdate::RoomOrderUpdate(VecDiff::PopFront));
                        optimize_remove_then_add_into_update(
                            remove_diff,
                            &room,
                            &mut peekable_diffs,
                            &mut all_known_rooms,
                            &room_list_service,
                            &current_user_id,
                        ).await?;
                    }
                }
                remove_diff @ VectorDiff::PopBack => {
                    if LOG_ROOM_LIST_DIFFS { log!("room_list: diff PopBack"); }
                    if let Some(room) = all_known_rooms.pop_back() {
                        enqueue_rooms_list_update(RoomsListUpdate::RoomOrderUpdate(VecDiff::PopBack));
                        optimize_remove_then_add_into_update(
                            remove_diff,
                            &room,
                            &mut peekable_diffs,
                            &mut all_known_rooms,
                            &room_list_service,
                            &current_user_id,
                        ).await?;
                    }
                }
                VectorDiff::Insert { index, value: new_room } => {
                    if LOG_ROOM_LIST_DIFFS { log!("room_list: diff Insert at {index}"); }
                    let new_room = RoomListServiceRoomInfo::from_room(new_room.into_inner(), &current_user_id, true).await;
                    let room_id = new_room.room_id.clone();
                    add_new_room(&new_room, &room_list_service).await?;
                    enqueue_rooms_list_update(RoomsListUpdate::RoomOrderUpdate(
                        VecDiff::Insert { index, value: room_id }
                    ));
                    all_known_rooms.insert(index, new_room);
                }
                VectorDiff::Set { index, value: changed_room } => {
                    if LOG_ROOM_LIST_DIFFS { log!("room_list: diff Set at {index}"); }
                    let changed_room = RoomListServiceRoomInfo::refresh(changed_room.into_inner(), &current_user_id, true, all_known_rooms.get(index), RoomMetadataChanges::default()).await;
                    if let Some(old_room) = all_known_rooms.get(index) {
                        update_room(old_room, &changed_room, &room_list_service).await?;
                    } else {
                        error!("BUG: room list diff: Set index {index} was out of bounds.");
                    }
                    // Send order update (room ID at this index may have changed)
                    enqueue_rooms_list_update(RoomsListUpdate::RoomOrderUpdate(
                        VecDiff::Set { index, value: changed_room.room_id.clone() }
                    ));
                    all_known_rooms.set(index, changed_room);
                }
                remove_diff @ VectorDiff::Remove { index } => {
                    if LOG_ROOM_LIST_DIFFS { log!("room_list: diff Remove at {index}"); }
                    if index < all_known_rooms.len() {
                        let room = all_known_rooms.remove(index);
                        enqueue_rooms_list_update(RoomsListUpdate::RoomOrderUpdate(VecDiff::Remove { index }));
                        optimize_remove_then_add_into_update(
                            remove_diff,
                            &room,
                            &mut peekable_diffs,
                            &mut all_known_rooms,
                            &room_list_service,
                            &current_user_id,
                        ).await?;
                    } else {
                        error!("BUG: room_list: diff Remove index {index} out of bounds, len {}", all_known_rooms.len());
                    }
                }
                VectorDiff::Truncate { length } => {
                    if LOG_ROOM_LIST_DIFFS { log!("room_list: diff Truncate to {length}"); }
                    // Iterate manually so we can know which rooms are being removed.
                    while all_known_rooms.len() > length {
                        if let Some(room) = all_known_rooms.pop_back() {
                            remove_room(&room);
                        }
                    }
                    all_known_rooms.truncate(length); // sanity check
                    enqueue_rooms_list_update(RoomsListUpdate::RoomOrderUpdate(
                        VecDiff::Truncate { length }
                    ));
                }
            }
        }

        drop(rooms_list_batch);
        // `set_room_subscriptions()` replaces the whole subscription set rather than adding to it,
        // so hand it every room we still want, but ONLY when that set changes.
        // We use a set type for comparison, not a list, because rooms continuously get reordered.
        let is_wanted = |r: &RoomListServiceRoomInfo| matches!(r.state, RoomState::Invited | RoomState::Joined);
        let mut num_wanted = 0;
        let mut has_new_room = false;
        for room in all_known_rooms.iter().filter(|r| is_wanted(r)) {
            num_wanted += 1;
            has_new_room |= !subscribed_rooms.contains(&room.room_id);
        }
        if has_new_room || num_wanted != subscribed_rooms.len() {
            subscribed_rooms = all_known_rooms.iter()
                .filter(|r| is_wanted(r))
                .map(|r| r.room_id.clone())
                .collect();
            let room_id_refs = subscribed_rooms.iter().map(|r| r.as_ref()).collect::<Vec<_>>();
            room_list_service.set_room_subscriptions(&room_id_refs).await;
        }
    }

    bail!("room list service sync loop ended unexpectedly")
}


/// Attempts to optimize a common RoomListService operation of remove + add.
///
/// If a `Remove` diff (or `PopBack` or `PopFront`) is immediately followed by
/// an `Insert` diff (or `PushFront` or `PushBack`) for the same room,
/// we can treat it as a simple `Set` operation, in which we call `update_room()`.
/// This is much more efficient than removing the room and then adding it back.
///
/// This tends to happen frequently in order to change the room's state
/// or to "sort" the room list by changing its positional order.
async fn optimize_remove_then_add_into_update(
    remove_diff: VectorDiff<RoomListItem>,
    room: &RoomListServiceRoomInfo,
    peekable_diffs: &mut Peekable<impl Iterator<Item = VectorDiff<RoomListItem>>>,
    all_known_rooms: &mut Vector<RoomListServiceRoomInfo>,
    room_list_service: &RoomListService,
    current_user_id: &Option<OwnedUserId>,
) -> Result<()> {
    let next_diff_was_handled: bool;
    match peekable_diffs.peek() {
        Some(VectorDiff::Insert { index: insert_index, value: new_room })
            if room.room_id == new_room.room_id() =>
        {
            if LOG_ROOM_LIST_DIFFS {
                log!("Optimizing {remove_diff:?} + Insert({insert_index}) into Update for room {}", room.room_id);
            }
            let new_room = RoomListServiceRoomInfo::refresh(new_room.deref().clone(), current_user_id, true, Some(room), RoomMetadataChanges::default()).await;
            update_room(room, &new_room, room_list_service).await?;
            // Send order update for the insert
            enqueue_rooms_list_update(RoomsListUpdate::RoomOrderUpdate(
                VecDiff::Insert { index: *insert_index, value: new_room.room_id.clone() }
            ));
            all_known_rooms.insert(*insert_index, new_room);
            next_diff_was_handled = true;
        }
        Some(VectorDiff::PushFront { value: new_room })
            if room.room_id == new_room.room_id() =>
        {
            if LOG_ROOM_LIST_DIFFS {
                log!("Optimizing {remove_diff:?} + PushFront into Update for room {}", room.room_id);
            }
            let new_room = RoomListServiceRoomInfo::refresh(new_room.deref().clone(), current_user_id, true, Some(room), RoomMetadataChanges::default()).await;
            update_room(room, &new_room, room_list_service).await?;
            // Send order update for the push front
            enqueue_rooms_list_update(RoomsListUpdate::RoomOrderUpdate(
                VecDiff::PushFront { value: new_room.room_id.clone() }
            ));
            all_known_rooms.push_front(new_room);
            next_diff_was_handled = true;
        }
        Some(VectorDiff::PushBack { value: new_room })
            if room.room_id == new_room.room_id() =>
        {
            if LOG_ROOM_LIST_DIFFS {
                log!("Optimizing {remove_diff:?} + PushBack into Update for room {}", room.room_id);
            }
            let new_room = RoomListServiceRoomInfo::refresh(new_room.deref().clone(), current_user_id, true, Some(room), RoomMetadataChanges::default()).await;
            update_room(room, &new_room, room_list_service).await?;
            // Send order update for the push back
            enqueue_rooms_list_update(RoomsListUpdate::RoomOrderUpdate(
                VecDiff::PushBack { value: new_room.room_id.clone() }
            ));
            all_known_rooms.push_back(new_room);
            next_diff_was_handled = true;
        }
        _ => next_diff_was_handled = false,
    }
    if next_diff_was_handled {
        peekable_diffs.next(); // consume the next diff
    } else {
        remove_room(room);
    }
    Ok(())
}


/// Invoked when the room list service has received an update that changes an existing room.
async fn update_room(
    old_room: &RoomListServiceRoomInfo,
    new_room: &RoomListServiceRoomInfo,
    room_list_service: &RoomListService,
) -> Result<()> {
    if crate::moments::is_moments(&new_room.room) {
        if !old_room.is_moments {remove_room(old_room);}
        return Ok(());
    }
    let new_room_id = new_room.room_id.clone();
    if old_room.room_id == new_room_id {
        // Handle state transitions for a room.
        if LOG_ROOM_LIST_DIFFS {
            log!("Room {:?} ({new_room_id}) state went from {:?} --> {:?}", new_room.display_name, old_room.state, new_room.state);
        }
        if old_room.state != new_room.state {
            match new_room.state {
                RoomState::Banned => {
                    // TODO: handle rooms that this user has been banned from.
                    log!("Removing Banned room: {:?} ({new_room_id})", new_room.display_name);
                    remove_room(new_room);
                    return Ok(());
                }
                RoomState::Left => {
                    log!("Removing Left room: {:?} ({new_room_id})", new_room.display_name);
                    // TODO: instead of removing this, we could optionally add it to
                    //       a separate list of left rooms, which would be collapsed by default.
                    //       Upon clicking a left room, we could show a splash page
                    //       that prompts the user to rejoin the room or forget it permanently.
                    //       Currently, we just remove it and do not show left rooms at all.
                    remove_room(new_room);
                    return Ok(());
                }
                RoomState::Joined => {
                    log!("update_room(): adding new Joined room: {:?} ({new_room_id})", new_room.display_name);
                    return add_new_room(new_room, room_list_service).await;
                }
                RoomState::Invited => {
                    log!("update_room(): adding new Invited room: {:?} ({new_room_id})", new_room.display_name);
                    // We can get re-invited without ever seeing that we left, so the joined room has to go first.
                    if old_room.state == RoomState::Joined {
                        remove_room(old_room);
                    }
                    return add_new_room(new_room, room_list_service).await;
                }
                RoomState::Knocked => {
                    // TODO: handle Knocked rooms (e.g., can you re-knock? or cancel a prior knock?)
                    //       for now, drop the room instead of leaving it as a stale entry in the rooms list.
                    log!("Removing Knocked room: {:?} ({new_room_id})", new_room.display_name);
                    remove_room(new_room);
                    return Ok(());
                }
            }
        }

        // First, we check for changes to room data that is relevant to any room,
        // including joined, invited, and other rooms.
        // This includes the room name and room avatar.
        let was_name_changed = old_room.display_name != new_room.display_name;
        // A room with no avatar image uses a text avatar based on the room name, so we update that too.
        if old_room.room_avatar != new_room.room_avatar
            || (was_name_changed && new_room.room_avatar.is_none())
            || (new_room.room_avatar.is_none() && (
                old_room.avatar_members != new_room.avatar_members
                || old_room.member_count != new_room.member_count
                || old_room.is_direct != new_room.is_direct
            ))
        {
            log!("Updating room avatar for room {}", new_room_id);
            spawn_fetch_room_avatar(new_room);
        }
        if was_name_changed {
            log!("Updating room {} name: {:?} --> {:?}", new_room_id, old_room.display_name, new_room.display_name);

            enqueue_rooms_list_update(RoomsListUpdate::UpdateRoomName {
                new_room_name: (new_room.display_name.clone(), new_room_id.clone()).into(),
            });
        }

        // An invited room will often arrive before we get its room creation event,
        // so we can't always know whether it's a space up front; we have to check on every update.
        if old_room.is_space != new_room.is_space {
            enqueue_rooms_list_update(RoomsListUpdate::UpdateIsSpace {
                room_id: new_room_id.clone(),
                is_space: new_room.is_space,
            });
        }

        // If we know anything new about the inviter, send it to the rooms list.
        if old_room.inviter_info != new_room.inviter_info
            && let Some(inviter_info) = new_room.inviter_info.clone()
        {
            enqueue_rooms_list_update(RoomsListUpdate::UpdateInviterInfo {
                room_id: new_room_id.clone(),
                inviter_info,
            });
        }

        // Check to see if any room aliases have changed.
        if old_room.canonical_alias != new_room.canonical_alias
            || old_room.alt_aliases != new_room.alt_aliases
        {
            log!("Updating room {} aliases: {:?} --> {:?}",
                new_room_id, old_room.canonical_alias, new_room.canonical_alias,
            );
            enqueue_rooms_list_update(RoomsListUpdate::UpdateAliases {
                room_id: new_room_id.clone(),
                canonical_alias: new_room.canonical_alias.clone(),
                alt_aliases: new_room.alt_aliases.clone(),
            });
        }

        // From here on out, we check for changes to room data that is only relevant to joined rooms:
        // including the latest event, tags, unread counts, is_direct, tombstoned state, power levels, etc.
        // Invited or left rooms don't care about these details.
        if matches!(new_room.state, RoomState::Joined) { 
            // we can't just assume the latest event timestamp is larger. If a redaction happens,
            // then the latest event timestamp might go backwards, so we just need to test if they're different.
            if old_room.latest_event_timestamp != new_room.room.latest_event_timestamp() {
                update_latest_event(&new_room.room).await;
            }

            if old_room.tags != new_room.tags {
                log!("Updating room {} tags from {:?} to {:?}", new_room_id, old_room.tags, new_room.tags);
                enqueue_rooms_list_update(RoomsListUpdate::Tags {
                    room_id: new_room_id.clone(),
                    new_tags: new_room.tags.clone().unwrap_or_default(),
                });
            }

            if old_room.is_marked_unread != new_room.is_marked_unread
                || old_room.num_unread_messages != new_room.num_unread_messages
                || old_room.num_unread_mentions != new_room.num_unread_mentions
            {
                log!("Updating room {}, marked unread {} --> {}, unread messages {} --> {}, unread mentions {} --> {}",
                    new_room_id,
                    old_room.is_marked_unread, new_room.is_marked_unread,
                    old_room.num_unread_messages, new_room.num_unread_messages,
                    old_room.num_unread_mentions, new_room.num_unread_mentions,
                );
                enqueue_rooms_list_update(RoomsListUpdate::UpdateNumUnreadMessages {
                    room_id: new_room_id.clone(),
                    is_marked_unread: Some(new_room.is_marked_unread),
                    unread_messages: UnreadMessageCount::Known(new_room.num_unread_messages),
                    unread_mentions: new_room.num_unread_mentions,
                });
            }

            if old_room.is_direct != new_room.is_direct {
                log!("Updating room {} is_direct from {} to {}",
                    new_room_id,
                    old_room.is_direct,
                    new_room.is_direct,
                );
                enqueue_rooms_list_update(RoomsListUpdate::UpdateIsDirect {
                    room_id: new_room_id.clone(),
                    is_direct: new_room.is_direct,
                });
            }

            let mut __timeline_update_senders_opt = None;
            let mut get_timeline_update_senders = |room_id: &RoomId| -> Vec<crate::timeline_updates::Sender> {
                __timeline_update_senders_opt.get_or_insert_with(||
                    ALL_JOINED_ROOMS.lock().unwrap().get(room_id)
                        .map(JoinedRoomDetails::all_timeline_update_senders)
                        .unwrap_or_default()
                ).clone()
            };

            if !old_room.is_tombstoned && new_room.is_tombstoned {
                let successor_room = new_room.room.successor_room();
                log!("Updating room {new_room_id} to be tombstoned, {successor_room:?}");
                enqueue_rooms_list_update(RoomsListUpdate::TombstonedRoom { room_id: new_room_id.clone() });
                let timeline_update_senders = get_timeline_update_senders(&new_room_id);
                if !timeline_update_senders.is_empty() {
                    spawn_fetch_successor_room_preview(
                        room_list_service.client().clone(),
                        successor_room,
                        new_room_id.clone(),
                        timeline_update_senders,
                    );
                } else {
                    error!("BUG: could not find JoinedRoomDetails for newly-tombstoned room {new_room_id}");
                }
            }

            if let Some(nupl) = new_room.user_power_levels
                && old_room.user_power_levels.is_none_or(|oupl| oupl != nupl)
            {
                Cx::post_action(UserPowerLevelsUpdated {room_id: new_room_id.clone(), power_levels: nupl, epoch: crate::account_session::epoch()});
                enqueue_rooms_list_update(RoomsListUpdate::UpdatePowerLevels {room_id: new_room_id.clone(), power_levels: nupl});
                Cx::post_action(moderation::MemberAbilitiesInvalidated {room_id: new_room_id.clone(), epoch: crate::account_session::epoch()});
                let timeline_update_senders = get_timeline_update_senders(&new_room_id);
                if !timeline_update_senders.is_empty() {
                    log!("Updating room {new_room_id} user power levels.");
                    for sender in &timeline_update_senders {
                        let _ = sender.send(TimelineUpdate::UserPowerLevels(nupl));
                    }
                    SignalToUI::set_ui_signal();
                } else {
                    error!("BUG: could not find JoinedRoomDetails for room {new_room_id} where power levels changed.");
                }
            }

            if !old_room.is_encrypted && new_room.is_encrypted {
                let timeline_update_senders = get_timeline_update_senders(&new_room_id);
                if !timeline_update_senders.is_empty() {
                    log!("Room {new_room_id} is now encrypted.");
                    for sender in &timeline_update_senders {
                        let _ = sender.send(TimelineUpdate::RoomEncrypted);
                    }
                    SignalToUI::set_ui_signal();
                } else {
                    error!("BUG: could not find JoinedRoomDetails for room {new_room_id} that became encrypted.");
                }
            }
        }
        Ok(())
    }
    else {
        warning!("UNTESTED SCENARIO: update_room(): removing old room {}, replacing with new room {}",
            old_room.room_id, new_room_id,
        );
        remove_room(old_room);
        add_new_room(new_room, room_list_service).await
    }
}


/// Invoked when the room list service has received an update to remove an existing room.
fn remove_room(room: &RoomListServiceRoomInfo) {
    ALL_JOINED_ROOMS.lock().unwrap().remove(&room.room_id);
    enqueue_rooms_list_update(
        RoomsListUpdate::RemoveRoom {
            room_id: room.room_id.clone(),
            new_state: room.state,
            // Re-obtain whether this room is a space,
            // since it may have changed since the last sync.
            is_space: room.room.is_space(),
        }
    );
}


/// Invoked when the room list service has received an update with a brand new room.
async fn add_new_room(
    new_room: &RoomListServiceRoomInfo,
    room_list_service: &RoomListService,
) -> Result<()> {
    if crate::moments::is_moments(&new_room.room) {return Ok(());}
    match new_room.state {
        RoomState::Knocked => {
            log!("Got new Knocked room: {:?} ({})", new_room.display_name, new_room.room_id);
            // Note: here we could optionally display Knocked rooms as a separate type of room
            //       in the rooms list, but it's not really necessary at this point.
            return Ok(());
        }
        RoomState::Banned => {
            log!("Got new Banned room: {:?} ({})", new_room.display_name, new_room.room_id);
            // Note: here we could optionally display Banned rooms as a separate type of room
            //       in the rooms list, but it's not really necessary at this point.
            return Ok(());
        }
        RoomState::Left => {
            log!("Got new Left room: {:?} ({:?})", new_room.display_name, new_room.room_id);
            // Note: here we could optionally display Left rooms as a separate type of room
            //       in the rooms list, but it's not really necessary at this point.
            return Ok(());
        }
        RoomState::Invited => {
            let room_name_id = RoomNameId::from((new_room.display_name.clone(), new_room.room_id.clone()));
            // Start with a basic text avatar; the avatar image will be fetched asynchronously below.
            let room_avatar = avatar_from_room_name(room_name_id.name_for_avatar());
            rooms_list::enqueue_rooms_list_update(RoomsListUpdate::AddInvitedRoom(InvitedRoomInfo {
                room_name_id: room_name_id.clone(),
                inviter_info: new_room.inviter_info.clone(),
                room_avatar,
                canonical_alias: new_room.canonical_alias.clone(),
                alt_aliases: new_room.alt_aliases.clone(),
                invite_state: Default::default(),
                is_selected: false,
                is_direct: new_room.is_direct,
                is_space: new_room.is_space,
                parent_space_names: Vec::new(),
            }));
            Cx::post_action(AppStateAction::RoomLoadedSuccessfully {
                room_name_id,
                is_invite: true,
            });
            // Spawn this after the update above, so the rooms list knows about the room first.
            spawn_fetch_room_avatar(new_room);
            return Ok(());
        }
        // Joined spaces are handled by the SpaceService, so don't handle them here.
        RoomState::Joined if new_room.is_space => return Ok(()),
        RoomState::Joined => { } // Fall through to adding the joined room below.
    }

    // We need to add the room to the `ALL_JOINED_ROOMS` list before we can send
    // an `AddJoinedRoom` update to the RoomsList widget, because that widget might
    // immediately issue a `MatrixRequest` that relies on that room being in `ALL_JOINED_ROOMS`.
    log!("Adding new joined room {}, name: {:?}", new_room.room_id, new_room.display_name);
    crate::room_encryption::check_in_background(new_room.room.clone());
    ALL_JOINED_ROOMS.lock().unwrap().insert(
        new_room.room_id.clone(),
        JoinedRoomDetails {
            room_id: new_room.room_id.clone(),
            room: new_room.room.clone(),
            main_timeline: None,
            evicted_senders: HashMap::new(),
            thread_timelines: HashMap::new(),
            pending_thread_timelines: HashSet::new(),
            typing_notice_subscriber: None,
            pinned_events_subscriber: None,
            identity_resets_subscriber: None,
            auxiliary_tasks: Vec::new(),
        },
    );
    // A visible RoomScreen might still have this room's previous channel endpoints,
    // which are now dead, so we inform it that there are new endpoints it needs to take & use.
    Cx::post_action(TimelineEndpointsRecreated { room_id: new_room.room_id.clone() });

    let latest = get_latest_event_details(
        &new_room.room.latest_event().await,
        room_list_service.client(),
    ).await;
    let room_name_id = RoomNameId::from((new_room.display_name.clone(), new_room.room_id.clone()));
    // Start with a basic text avatar; the avatar image will be fetched asynchronously below.
    let room_avatar = avatar_from_room_name(room_name_id.name_for_avatar());
    rooms_list::enqueue_rooms_list_update(RoomsListUpdate::AddJoinedRoom(JoinedRoomInfo {
        user_power_levels: new_room.user_power_levels,
        notification_mode: new_room.room.user_defined_notification_mode().await,
        latest,
        times: Default::default(),
        tags: new_room.tags.clone().unwrap_or_default(),
        num_unread_messages: new_room.num_unread_messages,
        num_unread_mentions: new_room.num_unread_mentions,
        is_marked_unread: new_room.is_marked_unread,
        room_avatar,
        room_name_id: room_name_id.clone(),
        canonical_alias: new_room.canonical_alias.clone(),
        alt_aliases: new_room.alt_aliases.clone(),
        has_been_shown: false,
        is_selected: false,
        is_direct: new_room.is_direct,
        is_tombstoned: new_room.is_tombstoned,
        parent_space_names: Vec::new(),
    }));

    Cx::post_action(AppStateAction::RoomLoadedSuccessfully {
        room_name_id,
        is_invite: false,
    });
    Ok(())
}

/// Reads the account-wide list of blocked users from the account data in the local store.
async fn current_blocked_user_list(client: &Client) -> Option<HashSet<OwnedUserId, ConstHasher>> {
    use matrix_sdk::ruma::events::ignored_user_list::IgnoredUserListEventContent;
    let blocked_users = client.account()
        .account_data::<IgnoredUserListEventContent>()
        .await
        .ok()??
        .deserialize()
        .ok()?
        .ignored_users
        .into_keys()
        .collect();

    Some(blocked_users)
}

/// Replaces the list of blocked users, emitting a [`BlockedUsersUpdated`] action if it changed.
fn set_blocked_users(new_list: HashSet<OwnedUserId, ConstHasher>) {
    let mut blocked_users = BLOCKED_USERS.lock().unwrap();
    if *blocked_users == new_list {
        return;
    }
    *blocked_users = new_list;
    drop(blocked_users);
    Cx::post_action(BlockedUsersUpdated(get_blocked_users()));
}

/// Listens for changes to the list of blocked users.
///
/// This function spawns a task that captures a strong `Client` ref,
/// so the caller should abort+await it upon logout to ensure the Client gets dropped.
fn handle_blocked_user_list_subscriber(client: Client) -> JoinHandle<()> {
    let mut subscriber = client.subscribe_to_ignore_user_list_changes();
    crate::account_session::spawn(async move {
        if let Some(initial_list) = current_blocked_user_list(&client).await {
            log!("Initial blocked-user list is: {initial_list:?}");
            set_blocked_users(initial_list);
        }


        while let Some(blocked_list) = subscriber.next().await {
            log!("Received an updated blocked-user list: {blocked_list:?}");
            let blocked_users_new = blocked_list
                .into_iter()
                .filter_map(|u| OwnedUserId::try_from(u).ok())
                .collect::<HashSet<_, ConstHasher>>();
            set_blocked_users(blocked_users_new);
        }
    })
}

/// The sidebar filters left and banned rooms before producing list diffs.
/// Open tabs must also hear about rooms first discovered in either state.
fn watch_room_membership(client: &Client) -> JoinHandle<()> {
    let mut updates = client.subscribe_to_all_room_updates();
    let epoch = crate::account_session::epoch();
    crate::account_session::spawn(async move {
        loop {
            match updates.recv().await {
                Ok(batch) if batch.left.is_empty() => continue,
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {
                    // The UI reads the current SDK state, including a rejoin
                    // that may have arrived before it consumes this action.
                    Cx::post_action(crate::home::room_screen::RoomMembershipChanged(epoch));
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    })
}

/// Keep row indicators in sync with push-rule edits from this or another
/// session. The session owner aborts and awaits this task during logout.
fn handle_room_notification_subscriber(client: Client) -> JoinHandle<()> {
    crate::account_session::spawn(async move {
        let settings = client.notification_settings().await;
        let mut changes = settings.subscribe_to_changes();
        loop {
            if current_user_id().as_deref() != client.user_id() { return; }
            for room in client.joined_rooms() {
                if crate::moments::is_moments(&room) {continue;}
                let mode = settings.get_user_defined_room_notification_mode(room.room_id()).await;
                enqueue_rooms_list_update(RoomsListUpdate::UpdateNotificationMode {room_id: room.room_id().to_owned(), mode});
            }
            match changes.recv().await {
                Ok(()) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    })
}

/// Returns `true` if the given sync service error is due to an invalid/expired access token.
fn is_invalid_token_error(e: &sync_service::Error) -> bool {
    let sdk_error = match e {
        sync_service::Error::RoomList(
            matrix_sdk_ui::room_list_service::Error::SlidingSync(err)
        ) => err,
        sync_service::Error::EncryptionSync(
            encryption_sync_service::Error::SlidingSync(err)
        ) => err,
        _ => return false,
    };
    crate::session_auth::requires_login(sdk_error)

}

/// Subscribes to session change notifications from the Matrix client.
///
/// When the homeserver rejects the access token with a 401 `M_UNKNOWN_TOKEN` error
/// (e.g., the token was revoked or expired), this emits a [`LoginAction::LoginFailure`]
/// so the user is prompted to log in again.
static APP_FOREGROUND: AtomicBool = AtomicBool::new(true);
static SESSION_CHECK_WAKE: LazyLock<Notify> = LazyLock::new(Notify::new);

/// Tracks whether the desktop app is currently in the foreground so background
/// health loops (such as `handle_session_changes`) avoid unnecessary wakeups.
pub(crate) fn set_app_foreground(foreground: bool) {
    let was = APP_FOREGROUND.swap(foreground, Ordering::AcqRel);
    if foreground && !was {
        SESSION_CHECK_WAKE.notify_waiters();
    }
}

fn handle_session_changes(client: Client, session: crate::matrix_context::SessionPin) -> JoinHandle<()> {
    let epoch = session.epoch();
    let mut receiver = client.subscribe_to_session_changes();
    crate::account_session::spawn(async move {
        const HEALTHY_CHECK_INTERVAL: Duration = Duration::from_secs(120);
        const UNAVAILABLE_CHECK_INTERVAL: Duration = Duration::from_secs(15);
        let mut unavailable = false;
        let mut next_check = tokio::time::Instant::now() + HEALTHY_CHECK_INTERVAL;
        loop {
            let sleep_fut = async {
                if !unavailable && !APP_FOREGROUND.load(Ordering::Acquire) {
                    // Healthy and backgrounded: stay asleep until foregrounded (or push event).
                    SESSION_CHECK_WAKE.notified().await;
                    return;
                }
                tokio::select! {
                    _ = tokio::time::sleep_until(next_check) => {}
                    _ = SESSION_CHECK_WAKE.notified() => {}
                }
            };
            let change = tokio::select! {
                change = receiver.recv() => change,
                _ = sleep_fut => {
                    if TOKEN_EXPIRED.load(Ordering::Acquire) { break }
                    if !unavailable && !APP_FOREGROUND.load(Ordering::Acquire) {
                        continue;
                    }
                    let _ = persistence::credential_state::retry_latest(&client, epoch).await;
                    let started = std::time::Instant::now();
                    match tokio::time::timeout(Duration::from_secs(8), client.whoami()).await {
                        Ok(Ok(_)) => {
                            if unavailable {
                                log!("Matrix authorization recovered after temporary failure; elapsed_ms={}",started.elapsed().as_millis());
                                unavailable = false;
                                if sync_service_desired_running() {
                                    apply_sync_service_desired_state("Matrix authorization recovery").await;
                                }
                            }
                            next_check = tokio::time::Instant::now() + HEALTHY_CHECK_INTERVAL;
                        }
                        Ok(Err(error)) if crate::session_auth::http_requires_login(&error) => {
                            error!("Matrix authorization requires a new login (SDK refresh rejected).");
                            if !mark_token_expired(&session) { break; }
                            Cx::post_action(LoginAction::LoginFailure("Your login session has expired. Please log in again.".into()));
                            break;
                        }
                        _ => {
                            if !unavailable {
                                warning!("Matrix authorization temporarily unavailable; will retry in 15s (elapsed_ms={})",started.elapsed().as_millis());
                            }
                            unavailable = true;
                            next_check = tokio::time::Instant::now() + UNAVAILABLE_CHECK_INTERVAL;
                        }
                    }
                    continue;
                }
            };
            match change {
                Ok(SessionChange::UnknownToken(data)) => {
                    let soft_logout = data.soft_logout;
                    let msg = if soft_logout {
                        "Your login session has expired.\n\nPlease log in again."
                    } else {
                        "Your login token is no longer valid.\n\nPlease log in again."
                    };
                    error!("Session token is no longer valid (soft_logout: {soft_logout}). Prompting re-login.");
                    if !mark_token_expired(&session) { break; }
                    Cx::post_action(LoginAction::LoginFailure(msg.to_string()));
                    // Only prompt once — the SDK will keep emitting UnknownToken
                    // for every rejected request, but one re-login prompt suffices.
                    break;
                }
                Ok(SessionChange::TokensRefreshed) => {
                    if epoch != crate::account_session::epoch() || !crate::matrix_context::is_current(&client) { continue; }
                    if persistence::credential_state::refresh_failed(&client, epoch) {
                        warning!("Matrix SDK credentials refreshed; local encrypted persistence failed");
                        crate::shared::popup_list::enqueue_scoped_popup_notification(epoch, crate::i18n::tr("Session refreshed, but credentials could not be saved. Keep this session open and check local storage.").into(), PopupKind::Error, None);
                    } else {
                        log!("Matrix SDK credentials refreshed and local encrypted commit confirmed");
                    }
                }
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    warning!("Session change receiver lagged, missed {n} messages.");
                }
                Err(broadcast::error::RecvError::Closed) => {
                    break;
                }
            }
        }
    })
}

const SEND_QUEUE_RETRY_DELAY: Duration = Duration::from_secs(5);

/// What a queued send request was for.
/// Whether a send-queue echo uploads media first (an attachment, also in a thread).
fn uploads_media(content: &LocalEchoContent) -> bool {
    let LocalEchoContent::Event { serialized_event, .. } = content else { return false };
    matches!(
        serialized_event.deserialize(),
        Ok(AnyMessageLikeEventContent::RoomMessage(msg)) if matches!(
            msg.msgtype,
            MessageType::Image(_) | MessageType::Video(_) | MessageType::File(_) | MessageType::Audio(_)
        )
    )
}

enum LocalSendKind {
    Message,
    ThreadMessage,
    Attachment,
    Edit,
    Reaction { key: String },
    Redaction,
}

/// Watches the send queue for any failures and handles them appropriately.
///
/// Recoverable errors will re-enable the send queue after a delay so messages
/// can be auto-retried. Unrecoverable errors show a popup and re-enable the
/// room's queue, though the failed request still blocks anything queued after it.
fn handle_send_queue_subscriber(client: Client) -> JoinHandle<()> {
    let mut updates = client.send_queue().subscribe();
    crate::account_session::spawn(async move {
        // Media uploads this session's queue holds: the cache reader trusts the
        // retention policy's per-file cap only while none is in flight.
        let mut uploads: HashSet<OwnedTransactionId> = HashSet::new();
        // Failed edits, reactions, and deletions from a previous run would block their room's queue.
        match client.send_queue().local_echoes().await {
            Ok(echoes) => for (_, echoes) in echoes {
                uploads.extend(echoes.iter().filter(|echo| uploads_media(&echo.content)).map(|echo| echo.transaction_id.clone()));
                cancel_hidden_failed_sends(echoes).await
            },
            Err(e) => warning!("Couldn't check for previously failed send requests: {e}"),
        }
        crate::media_cache_reader::note_own_uploads(uploads.len(), false);
        let mut kinds: HashMap<OwnedTransactionId, LocalSendKind> = HashMap::new();
        // The time when a room's queue should be woken up after a recoverable failure.
        let mut reenable_at: HashMap<OwnedRoomId, Instant> = HashMap::new();
        // If we missed updates and don't know which rooms they're for, we set this
        // to ensure that all rooms' queues get re-enabled.
        let mut reenable_all_at: Option<Instant> = None;

        loop {
            let next_wakeup = reenable_at.values().copied().min().into_iter().chain(reenable_all_at).min();
            tokio::select! {
                // The cards and the notice follow the copies of messages
                // sent again as they wait in a queue and leave it.
                res = updates.recv() => match res.inspect(|SendQueueUpdate { room_id, update }| if note_copies_in(room_id, update) {
                    Cx::post_action(crate::hagency::resend_offers::ResendOffersChanged(crate::hagency::CardChange::room(room_id.as_str())));
                }) {
                    Ok(SendQueueUpdate { room_id, update }) => match update {
                        RoomSendQueueUpdate::NewLocalEvent(echo) => {
                            if uploads_media(&echo.content) {
                                uploads.insert(echo.transaction_id.clone());
                                crate::media_cache_reader::note_own_uploads(uploads.len(), false);
                            }
                            let kind = match echo.content {
                                LocalEchoContent::Event { serialized_event, .. } => match serialized_event.deserialize() {
                                    Ok(AnyMessageLikeEventContent::RoomMessage(msg)) => match msg.msgtype {
                                        _ if matches!(msg.relates_to, Some(Relation::Replacement(_))) => LocalSendKind::Edit,
                                        _ if matches!(msg.relates_to, Some(Relation::Thread(_))) => LocalSendKind::ThreadMessage,
                                        MessageType::Image(_) | MessageType::Video(_)
                                        | MessageType::File(_) | MessageType::Audio(_) => LocalSendKind::Attachment,
                                        _ => LocalSendKind::Message,
                                    },
                                    _ => LocalSendKind::Message,
                                },
                                LocalEchoContent::React { key, .. } => LocalSendKind::Reaction { key },
                                LocalEchoContent::Redaction { .. } => LocalSendKind::Redaction,
                            };
                            kinds.insert(echo.transaction_id, kind);
                        }
                        RoomSendQueueUpdate::SentEvent { transaction_id, .. }
                        | RoomSendQueueUpdate::CancelledLocalEvent { transaction_id } => {
                            kinds.remove(&transaction_id);
                            if uploads.remove(&transaction_id) {
                                crate::media_cache_reader::note_own_uploads(uploads.len(), true);
                            }
                        }
                        RoomSendQueueUpdate::SendError { transaction_id, error, is_recoverable } => {
                            if is_recoverable {
                                // If we're offline, the sync state subscriber will re-enable the send queue upon reconnect.
                                if !is_offline() && sync_service_desired_running() {
                                    let delay = match error.client_api_error_kind() {
                                        Some(ErrorKind::LimitExceeded(data)) => match data.retry_after {
                                            Some(RetryAfter::Delay(delay)) => delay,
                                            Some(RetryAfter::DateTime(time)) => time.duration_since(SystemTime::now()).unwrap_or(SEND_QUEUE_RETRY_DELAY),
                                            None => SEND_QUEUE_RETRY_DELAY,
                                        },
                                        _ => SEND_QUEUE_RETRY_DELAY,
                                    };
                                    warning!("Recoverable send error in room {room_id}, retrying in {delay:?}: {error}");
                                    reenable_at.insert(room_id, Instant::now() + delay);
                                }
                                continue;
                            }

                            error!("Unrecoverable send error in room {room_id}: {error:?}");
                            let room = client.get_room(&room_id);
                            if let Some(room) = &room {
                                match room.send_queue().subscribe().await {
                                    Ok((echoes, _)) => cancel_hidden_failed_sends(echoes).await,
                                    Err(e) => warning!("Couldn't check for failed send requests in room {room_id}: {e}"),
                                }
                                // The SDK disabled the whole room's queue, so we have to re-enable it.
                                room.send_queue().set_enabled(true);
                            }
                            let room_name = match &room {
                                Some(room) => RoomNameId::from_room(room).await,
                                None => RoomNameId::empty(room_id.clone()),
                            };
                            let desc = stringify_send_error(&error);
                            let msg = match kinds.get(&transaction_id) {
                                Some(LocalSendKind::Message) => format!("Couldn't send a message in {room_name}: {desc}\n\nOpen the message's menu to edit, retry, or cancel it. Future messages won't send until you do."),
                                Some(LocalSendKind::ThreadMessage) => format!("Couldn't send a thread reply in {room_name}: {desc}\n\nOpen that thread to retry or cancel it. Future messages won't send until you do."),
                                Some(LocalSendKind::Attachment) => format!("Couldn't send an attachment in {room_name}: {desc}\n\nOpen the message's menu to retry or cancel it. Future messages won't send until you do."),
                                Some(LocalSendKind::Edit) => format!("Couldn't send your edit in {room_name}: {desc}\n\nYour edit was discarded."),
                                Some(LocalSendKind::Reaction { key }) => format!("Couldn't send your {key} reaction in {room_name}: {desc}"),
                                Some(LocalSendKind::Redaction) => format!("Couldn't delete a message in {room_name}: {desc}"),
                                None => format!("Couldn't send to {room_name}: {desc}"),
                            };
                            enqueue_popup_notification(msg, PopupKind::Error, Some(8.0));
                        }
                        _ => {}
                    },
                    Err(broadcast::error::RecvError::Lagged(n)) => {
                        warning!("Send queue update receiver lagged and we missed {n} messages.");
                        // Uploads may have started or ended unseen: count them again.
                        match client.send_queue().local_echoes().await {
                            Ok(echoes) => uploads = echoes.values().flatten()
                                .filter(|echo| uploads_media(&echo.content))
                                .map(|echo| echo.transaction_id.clone())
                                .collect(),
                            Err(e) => warning!("Couldn't count the send queue's uploads: {e}"),
                        }
                        crate::media_cache_reader::note_own_uploads(uploads.len(), true);
                        if !is_offline() && sync_service_desired_running() {
                            reenable_all_at = Some(Instant::now() + SEND_QUEUE_RETRY_DELAY);
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                },
                _ = async { tokio::time::sleep_until(next_wakeup.unwrap()).await},
                    if next_wakeup.is_some() =>
                {
                    let now = Instant::now();
                    if reenable_all_at.is_some_and(|at| at <= now) {
                        reenable_all_at = None;
                        reenable_at.clear();
                        client.send_queue().set_enabled(true).await;
                        continue;
                    }
                    let due: Vec<OwnedRoomId> = reenable_at.iter()
                        .filter(|(_, at)| **at <= now)
                        .map(|(room_id, _)| room_id.clone())
                        .collect();
                    for room_id in due {
                        reenable_at.remove(&room_id);
                        if let Some(room) = client.get_room(&room_id) {
                            room.send_queue().set_enabled(true);
                        }
                    }
                }
            }
        }
    })
}

/// Cancels failed requests that user can't retry or cancel (edits, reactions, deletions),
/// since you can't see them as timeline events, and they'll block everything queued after it.
async fn cancel_hidden_failed_sends(echoes: Vec<LocalEcho>) {
    for echo in echoes {
        let aborted = match echo.content {
            LocalEchoContent::Redaction { send_handle, send_error: Some(_), .. } => send_handle.abort().await,
            LocalEchoContent::Event { serialized_event, send_handle, send_error: Some(_) } => {
                let has_own_item = match serialized_event.deserialize() {
                    Ok(AnyMessageLikeEventContent::RoomMessage(msg)) => !matches!(msg.relates_to, Some(Relation::Replacement(_))),
                    Ok(AnyMessageLikeEventContent::Reaction(_)) => false,
                    _ => true,
                };
                if has_own_item { continue }
                send_handle.abort().await
            }
            _ => continue,
        };
        match aborted {
            Ok(true) => log!("Cancelled failed send request {}, which couldn't be retried.", echo.transaction_id),
            Ok(false) => { }
            Err(e) => error!("Failed to cancel failed send request {}: {e}", echo.transaction_id),
        }
    }
}

fn handle_sync_service_state_subscriber(
    mut subscriber: Subscriber<sync_service::State>,
    session: crate::matrix_context::SessionPin,
) -> JoinHandle<()> {
    log!("Initial sync service state is {:?}", subscriber.get());
    crate::account_session::spawn(async move {
        while let Some(state) = subscriber.next().await {
            if !session.matches_session() { break; }
            log!("Received a sync service state update: {state:?}");
            match state {
                sync_service::State::Error(e) => {
                    SYNC_SERVICE_ASSUMED_RUNNING.store(false, Ordering::Release);
                    if is_invalid_token_error(&e) {
                        // The access token is invalid; `handle_session_changes` will have
                        // already posted a LoginAction::LoginFailure, so just log here.
                        // Stop the sync service and exit this loop to prevent further
                        // state transitions (e.g., Offline) from triggering misleading
                        // "cannot reach homeserver" notifications.
                        // Setting TOKEN_EXPIRED signals the main monitoring loop to
                        // tear down the current session and wait for re-login.
                        error!("Sync service stopped due to invalid/expired access token: {e}.");
                        if !mark_token_expired(&session) { break; }
                        if let Some(ss) = get_sync_service() {
                            ss.stop().await;
                            SYNC_SERVICE_ASSUMED_RUNNING.store(false, Ordering::Release);
                        }
                        break;
                    } else {
                        if !sync_service_desired_running() {
                            log!("Not restarting sync service after error because lifecycle currently wants it stopped: {e}.");
                            continue;
                        }
                        log!("Restarting sync service due to error: {e}.");
                        if get_sync_service().is_some() {
                            apply_sync_service_desired_state("sync service error restart").await;
                        } else {
                            enqueue_popup_notification(
                                "Unable to restart the Matrix sync service.\n\nPlease quit and restart Rinx.",
                                PopupKind::Error,
                                None,
                            );
                        }
                    }
                }
                _other if TOKEN_EXPIRED.load(Ordering::Acquire) => {
                    log!("Ignoring sync service state update after token expiration.");
                    break;
                }
                other => {
                    IS_OFFLINE.store(matches!(other, sync_service::State::Offline), Ordering::Release);
                    let is_now_running = matches!(other, sync_service::State::Running);
                    Cx::post_action(RoomsListHeaderAction::StateUpdate(other));
                    if is_now_running && let Some(client) = get_client() {
                        client.send_queue().set_enabled(true).await;
                    }
                }
            }
        }
    })
}

fn handle_sync_indicator_subscriber(sync_service: &SyncService) -> JoinHandle<()> {
    /// Duration for sync indicator delay before showing
    const SYNC_INDICATOR_DELAY: Duration = Duration::from_millis(100);
    /// Duration for sync indicator delay before hiding
    const SYNC_INDICATOR_HIDE_DELAY: Duration = Duration::from_millis(200);
    let sync_indicator_stream = sync_service
        .room_list_service()
        .sync_indicator(
            SYNC_INDICATOR_DELAY,
            SYNC_INDICATOR_HIDE_DELAY
        );
    let mut state_stream = sync_service.state();

    crate::account_session::spawn(async move {
        let mut sync_indicator_stream = std::pin::pin!(sync_indicator_stream);
        let mut last_is_syncing: Option<bool> = None;

        loop {
            tokio::select! {
                indicator = sync_indicator_stream.next() => {
                    let Some(indicator) = indicator else { break };
                    let is_syncing = match indicator {
                        SyncIndicator::Show => true,
                        SyncIndicator::Hide => false,
                    };
                    if last_is_syncing == Some(is_syncing) {
                        continue;
                    }
                    last_is_syncing = Some(is_syncing);
                    Cx::post_action(RoomsListHeaderAction::SetSyncStatus(is_syncing));
                }
                state = state_stream.next() => {
                    let Some(state) = state else { break };
                    if matches!(state, matrix_sdk_ui::sync_service::State::Offline) {
                        last_is_syncing = None;
                    }
                }
            }
        }
    })
}

/// Retry our initial profile lookup once the room list is running, and after recovery.
/// The pinned SDK calls this state `Running` (upstream Robrix uses `FullySynced`).
fn handle_profile_sync_recovery(
    mut states: Subscriber<matrix_sdk_ui::room_list_service::State>,
    user_id: OwnedUserId,
) -> JoinHandle<()> {
    crate::account_session::spawn(async move {
        let mut was_running = false;
        loop {
            let is_running = matches!(states.get(), matrix_sdk_ui::room_list_service::State::Running);
            if is_running && !was_running {
                submit_async_request(MatrixRequest::GetUserProfile {
                    user_id: user_id.clone(), room_id: None, local_only: false,
                });
            }
            was_running = is_running;
            if states.next().await.is_none() { break; }
        }
    })
}

fn handle_room_list_service_loading_state(mut loading_state: Subscriber<RoomListLoadingState>) {
    log!("Initial room list loading state is {:?}", loading_state.get());
    crate::account_session::spawn(async move {
        while let Some(state) = loading_state.next().await {
            log!("Received a room list loading state update: {state:?}");
            match state {
                RoomListLoadingState::NotLoaded => {
                    enqueue_rooms_list_update(RoomsListUpdate::NotLoaded);
                }
                RoomListLoadingState::Loaded { maximum_number_of_rooms } => {
                    enqueue_rooms_list_update(RoomsListUpdate::LoadedRooms { max_rooms: maximum_number_of_rooms });
                    // The SDK docs state that we cannot move from the `Loaded` state
                    // back to the `NotLoaded` state, so we can safely exit this task here.
                    return;
                }
            }
        }
    });
}

/// Spawns an async task to fetch the RoomPreview for the given successor room.
///
/// After the fetch completes, this emites a [`RoomPreviewAction`]
/// containing the fetched room preview or an error if it failed.
fn spawn_fetch_successor_room_preview(
    client: Client,
    successor_room: Option<SuccessorRoom>,
    tombstoned_room_id: OwnedRoomId,
    timeline_update_senders: Vec<crate::timeline_updates::Sender>,
) {
    crate::account_session::spawn(async move {
        log!("Updating room {tombstoned_room_id} to be tombstoned, {successor_room:?}");
        let srd = if let Some(SuccessorRoom { room_id, reason }) = successor_room {
            match fetch_room_preview_with_avatar(
                &client,
                room_id.deref().into(),
                Vec::new(),
            ).await {
                Ok(room_preview) => SuccessorRoomDetails::Full { room_preview, reason },
                Err(e) => {
                    log!("Failed to fetch preview of successor room {room_id}, error: {e:?}");
                    SuccessorRoomDetails::Basic(SuccessorRoom { room_id, reason })
                }
            }
        } else {
            log!("BUG: room {tombstoned_room_id} was tombstoned but had no successor room!");
            SuccessorRoomDetails::None
        };

        for sender in &timeline_update_senders {
            let _ = sender.send(TimelineUpdate::Tombstoned(srd.clone()));
        }
        SignalToUI::set_ui_signal();
    });
}

/// Fetches the full preview information for the given `room`.
/// Also fetches that room preview's avatar, if it had an avatar URL.
pub(crate) async fn fetch_room_preview_with_avatar(
    client: &Client,
    room: &RoomOrAliasId,
    via: Vec<OwnedServerName>,
) -> Result<FetchedRoomPreview, matrix_sdk::Error> {
    let room_preview = client.get_room_preview(room, via).await?;
    // If this room has an avatar URL, fetch it.
    let room_avatar = if let Some(avatar_url) = room_preview.avatar_url.clone() {
        let media_request = MediaRequestParameters {
            source: MediaSource::Plain(avatar_url.clone()),
            format: AVATAR_THUMBNAIL_FORMAT.into(),
        };
        match crate::media_transport::fetch(&client, &media_request).await {
            Ok(avatar_content) => {
                log!("Fetched avatar for room preview {:?} ({})", room_preview.name, room_preview.room_id);
                FetchedRoomAvatar::Image((avatar_url, avatar_content).into())
            }
            Err(e) => {
                log!("Failed to fetch avatar for room preview {:?} ({}), error: {e:?}",
                    room_preview.name, room_preview.room_id
                );
                avatar_from_room_name(room_preview.name.as_deref())
            }
        }
    } else {
        // The successor room did not have an avatar URL
        avatar_from_room_name(room_preview.name.as_deref())
    };
    Ok(FetchedRoomPreview::from(room_preview, room_avatar))
}

/// Resolves a receipt's target to the nearest event the timeline can display,
/// since receipts can refer to non-visible events like reactions, edits, or redactions.
async fn resolve_receipt_target(
    room: &Room,
    mut event_id: OwnedEventId,
    is_thread_timeline: bool,
) -> OwnedEventId {
    let original = event_id.clone();
    // we only need to iterate over a few links in the chain of reactions/edits, or threaded replies.
    // i picked 5 randomly, but typically just 2 or 3 is sufficient.
    for _ in 0..5 {
        let Ok(event) = room.load_or_fetch_event(&event_id, None).await else { break };
        let Ok(AnySyncTimelineEvent::MessageLike(message_like)) = event.raw().deserialize() else { break };
        let next_target = if let AnySyncMessageLikeEvent::RoomRedaction(SyncRoomRedactionEvent::Original(ev)) = &message_like {
            ev.content.redacts.clone().or_else(|| ev.redacts.clone())
        } else {
            message_like.original_content().and_then(|content| match content.relation() {
                Some(EncryptedRelation::Annotation(annotation)) => Some(annotation.event_id),
                Some(EncryptedRelation::Replacement(replacement)) => Some(replacement.event_id),
                // Things like poll responses and verification steps are hidden as "references".
                // Call notifications are the same, but we can actually jump to them since we display them as an event.
                Some(EncryptedRelation::Reference(reference))
                if !matches!(message_like, AnySyncMessageLikeEvent::RtcNotification(_))
                    => Some(reference.event_id),
                // Thread replies are only hidden in the main room timeline.
                Some(EncryptedRelation::Thread(thread)) if !is_thread_timeline => Some(thread.event_id),
                _ => None,
            })
        };
        let Some(next) = next_target else { break };
        event_id = next;
    }
    if event_id != original {
        log!("Resolved read receipt target {original} to displayable event {event_id}");
    }
    event_id
}

/// Fetches key details about the given thread root event.
///
/// Returns a tuple of:
/// 1. the number of replies in the thread (excluding the root event itself),
/// 2. the latest reply event, if it could be fetched.
async fn fetch_thread_summary_details(
    room: &Room,
    thread_root_event_id: &EventId,
) -> (Option<u32>, Option<matrix_sdk::deserialized_responses::TimelineEvent>) {
    let mut latest_reply_event = None;

    if let Ok(thread_root_event) = room.load_or_fetch_event(thread_root_event_id, None).await
        && let Some(thread_summary) = thread_root_event.thread_summary()
    {
        if let Some(latest_reply_event_id) = thread_summary.latest_reply.as_ref()
            && let Ok(latest_reply) = room.load_or_fetch_event(latest_reply_event_id, None).await
        {
            latest_reply_event = Some(latest_reply);
        }
    }

    // Always compute the reply count directly from the fetched thread relations,
    // for some reason we can't rely on the SDK-provided thread_summary to be accurate
    // (it's almost always totally wrong or out-of-date...).
    let count_replies_future = count_thread_replies(room, thread_root_event_id);

    // Fetch the latest reply event and count the thread replies in parallel.
    let (fetched_latest_reply_opt, reply_count_opt) = if latest_reply_event.is_none() {
        tokio::join!(
            fetch_latest_thread_reply_event(room, thread_root_event_id),
            count_replies_future,
        )
    } else {
        (None, count_replies_future.await)
    };

    if let Some(event) = fetched_latest_reply_opt {
        latest_reply_event = Some(event);
    }
    (reply_count_opt, latest_reply_event)
}

/// Fetches the latest reply event in the thread rooted at `thread_root_event_id`.
async fn fetch_latest_thread_reply_event(
    room: &Room,
    thread_root_event_id: &EventId,
) -> Option<matrix_sdk::deserialized_responses::TimelineEvent> {
    let options = RelationsOptions {
        dir: Direction::Backward,
        limit: Some(uint!(1)),
        include_relations: IncludeRelations::RelationsOfType(RelationType::Thread),
        ..Default::default()
    };

    room.relations(thread_root_event_id.to_owned(), options)
        .await
        .ok()
        .and_then(|relations| relations.chunk.into_iter().next())
}

/// Counts all replies in the given thread by paginating `/relations` in batches.
async fn count_thread_replies(
    room: &Room,
    thread_root_event_id: &EventId,
) -> Option<u32> {
    let mut total_replies: u32 = 0;
    let mut next_batch_token = None;

    loop {
        let options = RelationsOptions {
            from: next_batch_token.clone(),
            dir: Direction::Backward,
            limit: Some(uint!(100)),
            include_relations: IncludeRelations::RelationsOfType(RelationType::Thread),
            ..Default::default()
        };

        let relations = room.relations(thread_root_event_id.to_owned(), options).await.ok()?;
        if relations.chunk.is_empty() {
            break;
        }
        total_replies = total_replies.saturating_add(relations.chunk.len() as u32);

        next_batch_token = relations.next_batch_token;
        if next_batch_token.is_none() {
            break;
        }
    }

    Some(total_replies)
}

/// Returns an HTML-formatted text preview of the given latest thread reply event.
async fn text_preview_of_latest_thread_reply(
    room: &Room,
    latest_reply_event: &matrix_sdk::deserialized_responses::TimelineEvent,
) -> Option<String> {
    let raw = latest_reply_event.raw();
    let sender_id = raw.get_field::<OwnedUserId>("sender").ok().flatten()?;
    let sender_room_member = match room.get_member_no_sync(&sender_id).await {
        Ok(Some(rm)) => Some(rm),
        _ => room.get_member(&sender_id).await.ok().flatten(),
    };
    let sender_name = sender_room_member.as_ref()
        .and_then(|rm| rm.display_name())
        .unwrap_or(sender_id.as_str());
    if let Some(preview) = crate::thread_reply_preview::preview_of_raw_event(raw, sender_name) { return Some(preview); }
    let text_preview = text_preview_of_raw_timeline_event(raw, sender_name).unwrap_or_else(|| {
        let event_type = raw.get_field::<String>("type").ok().flatten();
        TextPreview::from((
            event_type.unwrap_or_else(|| "unknown event type".to_string()),
            BeforeText::UsernameWithColon,
        ))
    });
    let preview_str = text_preview.format_with(sender_name, true);
    match utils::replace_linebreaks_separators(&preview_str, true) {
        Cow::Borrowed(_) => Some(preview_str),
        Cow::Owned(replaced) => Some(replaced),
    }
}


/// Returns the timestamp and an HTML-formatted text preview of the given `latest_event`.
///
/// If the sender profile of the event is not yet available, this function will
/// generate a preview using the sender's user ID instead of their display name.
async fn get_latest_event_details(
    latest_event_value: &LatestEventValue,
    client: &Client,
) -> Option<LatestEventPreview> {
    macro_rules! get_sender_username {
        ($profile:expr, $sender:expr, $is_own:expr) => {{
            match $profile {
                TimelineDetails::Ready(profile) => match profile.display_name.as_deref() {
                    Some(name) => Cow::Borrowed(name),
                    None => Cow::Borrowed($sender.as_str()),
                },
                _ => match if $is_own { own_display_name(client).await } else { None } {
                    Some(name) => Cow::Owned(name),
                    None => Cow::Borrowed($sender.as_str()),
                },
            }
        }};
    }

    match latest_event_value {
        LatestEventValue::None => None,
        LatestEventValue::Remote { timestamp, sender, is_own, profile, content } => {
            // Don't show previews for a message sent by a blocked user.
            // The SDK usually won't give us these, but a cached latest event instance
            // could still be in use by the UI, so this is just an extra precaution.
            if is_user_blocked(sender) {
                return None;
            }
            let sender_username = get_sender_username!(profile, sender, *is_own);
            let (text, direct_text) = crate::thread_reply_preview::latest_event_preview(content, sender, &sender_username);
            Some(LatestEventPreview { timestamp: *timestamp, text, direct_text, sender: Some(sender.clone()) })
        }
        LatestEventValue::Local { timestamp, sender, profile, content, state: _ } => {
            // TODO: use the `state` enum to augment the preview text with more details.
            //       Example: "<span color="blue">Sending... {msg}</span>" or
            //                "<span color="red">Failed to send {msg}</span>"
            let is_own = current_user_id().is_some_and(|id| &id == sender);
            let sender_username = get_sender_username!(profile, sender, is_own);
            let (text, direct_text) = crate::thread_reply_preview::latest_event_preview(content, sender, &sender_username);
            Some(LatestEventPreview { timestamp: *timestamp, text, direct_text, sender: Some(sender.clone()) })
        }
        LatestEventValue::RemoteInvite { timestamp, .. } => {
            Some(LatestEventPreview {
                timestamp: *timestamp,
                text: String::from("You were invited to this room."),
                direct_text: None,
                sender: None,
            })
        }
    }    
}

/// Handles the given updated latest event for the given room.
///
/// This function sends a `RoomsListUpdate::UpdateLatestEvent`
/// to update the latest event in the RoomsListEntry for the given room.
async fn update_latest_event(room: &Room) {
    if let Some(latest) = get_latest_event_details(
        &room.latest_event().await,
        &room.client(),
    ).await {
        enqueue_rooms_list_update(RoomsListUpdate::UpdateLatestEvent {
            room_id: room.room_id().to_owned(),
            latest,
        });
    }
}


const UPLOAD_THUMBNAIL_MAX_SIDE: u32 = 512;
const UPLOAD_THUMBNAIL_MAX_SOURCE_PIXELS: u64 = 64 * 1024 * 1024;

fn should_generate_upload_thumbnail(
    mime_str: &str,
    bytes: &[u8],
    image_dimensions: Option<(u32, u32)>,
) -> bool {
    if !utils::is_supported_raster_image_mimetype(mime_str) {
        return false;
    }
    if mime_str.eq_ignore_ascii_case("image/apng")
        || makepad_widgets::makepad_draw::image_cache::is_animated_image(bytes)
    {
        return false;
    }
    let Some((w, h)) = image_dimensions else {
        return false;
    };
    (w > UPLOAD_THUMBNAIL_MAX_SIDE || h > UPLOAD_THUMBNAIL_MAX_SIDE)
        && u64::from(w).saturating_mul(u64::from(h)) <= UPLOAD_THUMBNAIL_MAX_SOURCE_PIXELS
}

fn generate_upload_thumbnail(
    bytes: &[u8],
    file_name: &str,
) -> Option<matrix_sdk::attachment::Thumbnail> {
    use ::image::ImageDecoder;

    let reader = match ::image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()
    {
        Ok(reader) => reader,
        Err(e) => {
            warning!("Failed to sniff image format for {file_name} upload thumbnail: {e:?}");
            return None;
        }
    };
    let mut decoder = match reader.into_decoder() {
        Ok(decoder) => decoder,
        Err(e) => {
            warning!("Failed to open decoder for {file_name} upload thumbnail: {e:?}");
            return None;
        }
    };
    let orientation = decoder
        .orientation()
        .unwrap_or(::image::metadata::Orientation::NoTransforms);
    let img = match ::image::DynamicImage::from_decoder(decoder) {
        Ok(img) => img,
        Err(e) => {
            warning!("Failed to decode {file_name} for upload thumbnail: {e:?}");
            return None;
        }
    };
    if img.width() <= UPLOAD_THUMBNAIL_MAX_SIDE && img.height() <= UPLOAD_THUMBNAIL_MAX_SIDE {
        return None;
    }
    let mut thumb = img.thumbnail(UPLOAD_THUMBNAIL_MAX_SIDE, UPLOAD_THUMBNAIL_MAX_SIDE);
    thumb.apply_orientation(orientation);
    let (width, height) = (thumb.width(), thumb.height());
    if width == 0 || height == 0 {
        return None;
    }
    let mut data = Vec::new();
    if let Err(e) = thumb.write_to(&mut std::io::Cursor::new(&mut data), ::image::ImageFormat::Png)
    {
        warning!("Failed to encode PNG upload thumbnail for {file_name}: {e:?}");
        return None;
    }
    let size = match matrix_sdk::ruma::UInt::try_from(data.len()) {
        Ok(size) => size,
        Err(e) => {
            warning!("Upload thumbnail size overflow for {file_name}: {e:?}");
            return None;
        }
    };
    Some(matrix_sdk::attachment::Thumbnail {
        data,
        content_type: mime::IMAGE_PNG,
        width: width.into(),
        height: height.into(),
        size,
    })
}

/// Uploads a single attachment through the room's send queue and waits for `SentEvent`
/// (or returns `true` immediately after queueing when offline).
///
/// Returns `true` if the attachment reached `SentEvent` (or was queued offline), or `false`
/// if it failed, was aborted, or was cancelled.
async fn send_single_attachment(
    timeline: &Arc<Timeline>,
    sender: &crate::timeline_updates::Sender,
    upload_id: FileUploadAttemptId,
    upload: AttachmentUpload,
    in_batch: bool,
) -> bool {
    use matrix_sdk::attachment::{
        AttachmentInfo, BaseAudioInfo, BaseFileInfo, BaseImageInfo, BaseVideoInfo,
    };
    use matrix_sdk_ui::timeline::AttachmentConfig as TimelineAttachmentConfig;

    let report_upload_error = |error: String, retryable_upload: Option<AttachmentUpload>| {
        if in_batch {
            enqueue_popup_notification(
                format!("Failed to upload {}: {error}", upload.file_data.file_name()),
                PopupKind::Error,
                Some(6.0),
            );
            let _ = sender.send(TimelineUpdate::FileUploadComplete { upload_id });
        } else {
            let _ = sender.send(TimelineUpdate::FileUploadError {
                upload_id,
                error,
                retryable_upload,
            });
        }
        SignalToUI::set_ui_signal();
    };

    let timeline_kind = upload.timeline_kind.clone();
    #[cfg(feature = "tsp")]
    if upload.sign_with_tsp {
        report_upload_error(
            "TSP-signed attachment uploads are not supported yet.".to_string(),
            None,
        );
        return false;
    }

    let (abort_handle, abort_registration) = futures_util::future::AbortHandle::new_pair();
    let txn_id = TransactionId::new();
    let queue_updates = timeline
        .room()
        .send_queue()
        .subscribe()
        .await
        .map(|(_local_echoes, receiver)| receiver);

    let queue_future = async {
        let _ = sender.send(TimelineUpdate::FileUploadStarted {
            upload_id,
            file_name: upload.file_data.file_name(),
            in_reply_to: upload.in_reply_to.clone(),
            abort_handle,
        });
        SignalToUI::set_ui_signal();

        if let Some(max_size) = exceeds_upload_limit(&timeline.room().client(), upload.file_data.size, &timeline_kind).await {
            let error = format!(
                "file size of ({}) exceeds the homeserver's {} limit.",
                utils::format_decimal_file_size(upload.file_data.size),
                utils::format_decimal_file_size(max_size),
            );
            report_upload_error(error, None);
            return false;
        }

        if let Err(e) = crate::room_encryption::confirmed_state(timeline.room()).await {
            error!("Could not check the encryption of {timeline_kind} before an upload: {e:?}");
            report_upload_error(
                format!("couldn't check whether this room is encrypted: {e}"),
                Some(upload.clone()),
            );
            return false;
        }

        let bytes = match tokio::fs::read(upload.file_data.path()).await {
            Ok(bytes) => bytes,
            Err(e) => {
                error!(
                    "Failed to read attachment {:?} for {timeline_kind}: {e:?}",
                    upload.file_data.path()
                );
                report_upload_error(format!("couldn't read the file: {e}"), Some(upload.clone()));
                return false;
            }
        };

        let file_data = &upload.file_data;
        log!(
            "Sending attachment to {timeline_kind}: {} ({} bytes)...",
            file_data.file_name(),
            file_data.size,
        );

        let content_type: Mime = file_data
            .mime_type
            .parse()
            .unwrap_or(mime::APPLICATION_OCTET_STREAM);

        let image_dimensions: Option<(u32, u32)> = if content_type.type_() == mime::IMAGE {
            image_size_by_data(&bytes, file_data.path())
                .ok()
                .map(|(w, h)| (w as u32, h as u32))
        } else {
            None
        };
        let matrix_file_size = || matrix_sdk::ruma::UInt::try_from(file_data.size).ok();

        let info = match content_type.type_() {
            mime::IMAGE => AttachmentInfo::Image(BaseImageInfo {
                width: image_dimensions.map(|(width, _height)| width.into()),
                height: image_dimensions.map(|(_width, height)| height.into()),
                size: matrix_file_size(),
                blurhash: None,
                is_animated: None,
            }),
            mime::VIDEO => AttachmentInfo::Video(BaseVideoInfo {
                width: None,
                height: None,
                duration: None,
                size: matrix_file_size(),
                blurhash: None,
            }),
            mime::AUDIO => AttachmentInfo::Audio(BaseAudioInfo {
                duration: None,
                size: matrix_file_size(),
                waveform: None,
            }),
            _ => AttachmentInfo::File(BaseFileInfo {
                size: matrix_file_size(),
            }),
        };

        let (bytes, thumbnail) =
            if should_generate_upload_thumbnail(content_type.essence_str(), &bytes, image_dimensions)
            {
                let shared_bytes = Arc::new(bytes);
                let bytes_for_thumb = Arc::clone(&shared_bytes);
                let file_name_for_log = file_data.file_name();
                let thumb = match tokio::task::spawn_blocking(move || {
                    generate_upload_thumbnail(&bytes_for_thumb, &file_name_for_log)
                })
                .await
                {
                    Ok(thumb) => thumb,
                    Err(e) => {
                        warning!(
                            "Upload thumbnail task failed for {}: {e:?}",
                            file_data.file_name()
                        );
                        None
                    }
                };
                let bytes = Arc::try_unwrap(shared_bytes).unwrap_or_else(|arc| (*arc).clone());
                (bytes, thumb)
            } else {
                (bytes, None)
            };

        if let Err(e) = timeline
            .send_attachment(
                AttachmentSource::Data {
                    bytes,
                    filename: file_data.file_name(),
                },
                content_type,
                TimelineAttachmentConfig {
                    txn_id: Some(txn_id.clone()),
                    info: Some(info),
                    thumbnail,
                    caption: file_data
                        .caption
                        .as_ref()
                        .map(TextMessageEventContent::plain),
                    in_reply_to: upload.in_reply_to.clone(),
                    ..Default::default()
                },
            )
            .use_send_queue()
            .await
        {
            error!("Failed to send attachment to {timeline_kind}: {e:?}");
            report_upload_error(format!("{e}"), Some(upload.clone()));
            return false;
        }
        true
    };

    match Abortable::new(queue_future, abort_registration).await {
        Ok(true) => {}
        Ok(false) => return false,
        Err(_) => {
            log!("Attachment upload task {upload_id:?} for {timeline_kind} was aborted.");
            if in_batch {
                let _ = sender.send(TimelineUpdate::FileUploadComplete { upload_id });
                SignalToUI::set_ui_signal();
            }
            return false;
        }
    }

    log!("Successfully queued attachment to send to {timeline_kind}.");
    let _ = sender.send(TimelineUpdate::FileUploadQueuing {
        upload_id,
        transaction_id: txn_id.clone(),
    });
    SignalToUI::set_ui_signal();

    if is_offline() {
        let _ = sender.send(TimelineUpdate::FileUploadComplete { upload_id });
        SignalToUI::set_ui_signal();
        return true;
    }

    let mut queue_updates = match queue_updates {
        Ok(receiver) => receiver,
        Err(e) => {
            error!("Couldn't watch the send queue for {timeline_kind}: {e:?}");
            let _ = sender.send(TimelineUpdate::FileUploadComplete { upload_id });
            SignalToUI::set_ui_signal();
            return false;
        }
    };

    let mut last_percent = None;
    loop {
        let update = match queue_updates.recv().await {
            Ok(update) => update,
            Err(broadcast::error::RecvError::Lagged(_)) => continue,
            Err(broadcast::error::RecvError::Closed) => {
                let _ = sender.send(TimelineUpdate::FileUploadComplete { upload_id });
                SignalToUI::set_ui_signal();
                return false;
            }
        };
        match update {
            RoomSendQueueUpdate::MediaUpload {
                related_to,
                progress,
                ..
            } if related_to == txn_id => {
                let percent = (progress.total > 0)
                    .then(|| upload_percent(progress.current, progress.total));
                if last_percent == percent {
                    continue;
                }
                last_percent = percent;
                let _ = sender.send(TimelineUpdate::FileUploadProgress {
                    upload_id,
                    current_bytes: progress.current,
                    total_bytes: progress.total,
                });
            }
            RoomSendQueueUpdate::SentEvent { transaction_id, .. } if transaction_id == txn_id => {
                let _ = sender.send(TimelineUpdate::FileUploadComplete { upload_id });
                SignalToUI::set_ui_signal();
                return true;
            }
            RoomSendQueueUpdate::CancelledLocalEvent { transaction_id }
            | RoomSendQueueUpdate::SendError { transaction_id, .. }
                if transaction_id == txn_id =>
            {
                let _ = sender.send(TimelineUpdate::FileUploadComplete { upload_id });
                SignalToUI::set_ui_signal();
                return false;
            }
            _ => continue,
        }
        SignalToUI::set_ui_signal();
    }
}

/// Exercise the real SDK queue without sending media to a server. Inspect
/// each serialized local echo, then cancel it before the queue is enabled.
#[cfg(test)]
#[tokio::test]
async fn picked_upload_queues_matrix_media_types_and_cancels_cleanly() {
    use crate::shared::file_upload_modal::{load_file_metadata, next_file_upload_attempt_id};
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::{method, path_regex}};

    let server = MockServer::start().await;
    let (client, room) =
        crate::room_encryption::tests::recorded_unencrypted(&server, "!picker:example.org").await;
    Mock::given(method("GET")).and(path_regex(".*/state/m.room.encryption/?$"))
        .respond_with(ResponseTemplate::new(404).set_body_json(serde_json::json!({
            "errcode": "M_NOT_FOUND", "error": "No encryption state"
        }))).mount(&server).await;
    Mock::given(method("GET")).and(path_regex(".*/config$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "m.upload.size": 1000000
        }))).mount(&server).await;
    client.send_queue().set_enabled(false).await;
    let timeline = Arc::new(room.timeline_builder().build().await.unwrap());
    let mut png = std::io::Cursor::new(Vec::new());
    ::image::RgbaImage::new(3, 2).write_to(&mut png, ::image::ImageFormat::Png).unwrap();
    for (name, bytes, mime, msgtype) in [
        ("photo", png.get_ref().as_slice(), "image/png", "m.image"),
        ("clip", &b"\0\0\0\x18ftypmp42\0\0\0\0mp42isom"[..], "video/mp4", "m.video"),
        ("资料.pdf", &b"%PDF-1.4"[..], "application/pdf", "m.file"),
    ] {
        let source = robius_file_picker::LocalFile::from_bytes(name, Some("application/octet-stream"), bytes).unwrap();
        let path = source.path().to_owned();
        let (mut file_data, _) = load_file_metadata(crate::account_session::epoch(), source).unwrap();
        file_data.caption = Some("caption".into());
        let upload = AttachmentUpload {
            timeline_kind: TimelineKind::MainRoom { room_id: room.room_id().to_owned() },
            file_data,
            in_reply_to: None,
            #[cfg(feature = "tsp")]
            sign_with_tsp: false,
        };
        let (sender, receiver) = crate::timeline_updates::channel();
        // Simulate a temporary read failure. The retry in the UI owns the
        // last LocalFile reference and must keep its private directory alive.
        let upload = if msgtype == "m.file" {
            std::fs::remove_file(&path).unwrap();
            let failed_id = next_file_upload_attempt_id();
            assert!(!send_single_attachment(&timeline, &sender, failed_id, upload, false).await);
            assert!(matches!(receiver.try_recv(), Ok(TimelineUpdate::FileUploadStarted {
                upload_id, ..
            }) if upload_id == failed_id));
            let Ok(TimelineUpdate::FileUploadError {
                upload_id, retryable_upload: Some(retry), ..
            }) = receiver.try_recv() else {
                panic!("read failure must retain the original upload for retry");
            };
            assert_eq!(upload_id, failed_id);
            assert_eq!(retry.file_data.path(), path);
            std::fs::write(&path, bytes).unwrap();
            retry
        } else {
            upload
        };
        let upload_id = next_file_upload_attempt_id();
        let (_, mut updates) = room.send_queue().subscribe().await.unwrap();
        let cancel = async {
            let RoomSendQueueUpdate::NewLocalEvent(echo) = updates.recv().await.unwrap() else {
                panic!("expected a local media echo");
            };
            let LocalEchoContent::Event { serialized_event, send_handle, .. } = echo.content else {
                panic!("expected a queued event");
            };
            let content: serde_json::Value = serde_json::from_str(serialized_event.raw().0.json().get()).unwrap();
            assert_eq!(content["msgtype"], msgtype);
            assert_eq!(content["filename"], name);
            assert_eq!(content["body"], "caption");
            assert_eq!(content["info"]["mimetype"], mime);
            assert_eq!(content["info"]["size"], bytes.len());
            assert!(send_handle.abort().await.unwrap());
            echo.transaction_id
        };
        let send = send_single_attachment(&timeline, &sender, upload_id, upload, false);
        let (sent, txn) = tokio::time::timeout(Duration::from_secs(30), futures_util::future::join(send, cancel))
            .await.expect("queue cancellation must wake the upload watcher");
        assert!(!sent);
        assert!(matches!(receiver.try_recv(), Ok(TimelineUpdate::FileUploadStarted {
            upload_id: id, file_name, ..
        }) if id == upload_id && file_name == name));
        assert!(matches!(receiver.try_recv(), Ok(TimelineUpdate::FileUploadQueuing {
            upload_id: id, transaction_id
        }) if id == upload_id && transaction_id == txn));
        assert!(matches!(receiver.try_recv(), Ok(TimelineUpdate::FileUploadComplete {
            upload_id: id
        }) if id == upload_id));
        assert!(!path.exists());
    }
}

/// Returns the homeserver's max upload size if `size` exceeds it.
///
/// Returns `None` if the file fits, or if we couldn't determine the limit,
/// in which case we let the homeserver be the judge.
async fn exceeds_upload_limit(client: &Client, size: u64, context: impl std::fmt::Display) -> Option<u64> {
    let max_upload_size = match client.load_or_fetch_max_upload_size().await {
        Ok(max_upload_size) => max_upload_size,
        Err(e) => {
            warning!("Could not fetch homeserver max upload size for {context}: {e:?}; continuing without a local size-limit check.");
            return None;
        }
    };
    matrix_sdk::ruma::UInt::try_from(size)
        .map(|size| size > max_upload_size)
        .unwrap_or(true)
        .then(|| max_upload_size.into())
}

/// Returns human-readable errors explaining why the homeserver refused an avatar upload.
fn avatar_rejection_message(error: &matrix_sdk::Error, size: &str, mime_type: &str) -> String {
    let status_code = error.as_client_api_error().map(|e| e.status_code.as_u16());
    match status_code {
        Some(403) => format!(
            "Your homeserver refused this avatar ({size}, {mime_type}). It may be too large, \
             or your server may not allow that image type. \
             Try a smaller image file, or a common format like PNG/JPEG."
        ),
        Some(413) => format!(
            "This image ({size}) is too large for your homeserver. Please choose a smaller one."
        ),
        _ => format!("Failed to upload avatar: {error}"),
    }
}

/// Returns an ordered list of rooms/spaces that the client knows about that match the given `query`.
///
/// The order is as follows:
/// 1. membership state of the room/space: joined rooms first, then invited, then knocked, then left, then banned.
/// 2. The field that actually matched: room name first, then canonical alias, then alternate aliases.
///    * For each of these fields, an exact match will be ranked above a partial match
///
/// Direct rooms / DMs are excluded from matching.
async fn rank_matching_rooms(client: &Client, query: &str) -> Vec<MentionItem> {
    let query = query.to_lowercase();
    let mut all_matches: Vec<((u8, u8, MatchQuality), String, RoomMentionCandidate)> = Vec::new();

    for room in client.rooms() {
        if crate::moments::is_moments(&room) {continue;}
        if room.is_direct().await.unwrap_or(false) {
            continue;
        }
        let room_state: u8 = match room.state() {
            RoomState::Joined  => 0,
            RoomState::Invited => 1,
            RoomState::Knocked => 2,
            RoomState::Left    => 3,
            RoomState::Banned  => 4,
        };

        let room_name_id = RoomNameId::new(
            room.cached_display_name()
                .or_else(|| room.name().map(RoomDisplayName::Named))
                .unwrap_or(RoomDisplayName::Empty),
            room.room_id().to_owned(),
        );
        let canonical = room.canonical_alias();
        let alt_aliases = room.alt_aliases();

        // we give room name the highest order (0), then canonical alias (1), then other aliases (2)
        let Some((matched_field, quality)) = room_name_id.name_for_avatar()
            .map(|name| (0u8, MatchQuality::of(&name.to_lowercase(), &query)))
            .filter(|(_, q)| q.is_match())
            .or_else(|| canonical.as_ref()
                .map(|c| (1, MatchQuality::of(&alias_localpart(c).to_lowercase(), &query)))
                .filter(|(_, q)| q.is_match()))
            .or_else(|| alt_aliases.iter()
                .map(|a| MatchQuality::of(&alias_localpart(a).to_lowercase(), &query))
                .filter(|q| q.is_match())
                .min()
                .map(|q| (2, q)))
        else {
            continue;
        };

        all_matches.push((
            (room_state, matched_field, quality),
            room_name_id.to_string().to_lowercase(),
            RoomMentionCandidate {
                room_name_id,
                alias: canonical,
                avatar_url: room.avatar_url(),
                is_space: room.is_space(),
            },
        ));
    }

    all_matches.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    // now that it's sorted, remove the other info that was only used for sorting.
    all_matches.into_iter().map(|(_, _, c)| MentionItem::Room(c)).collect()
}


/// A request to search backwards for a specific event in a room's timeline.
pub struct BackwardsPaginateUntilEventRequest {
    pub room_id: OwnedRoomId,
    pub target_event_id: OwnedEventId,
    /// The index in the timeline where a backwards search should begin.
    pub starting_index: usize,
    /// The number of items in the timeline at the time of the request,
    /// which is used to detect if the timeline has changed since the request was made,
    /// meaning that the `starting_index` can no longer be relied upon.
    pub current_tl_len: usize,
}

/// Display-frame coalescing window (60 Hz = 16 ms) for rapid streaming edits
/// and bursty sync diffs in a single active timeline subscriber.
const TIMELINE_FRAME_COALESCE_WINDOW: Duration = Duration::from_millis(16);

#[derive(Clone, Debug, PartialEq, Eq)]
struct CoalescedRange {
    changed_indices: std::ops::Range<usize>,
    clear_cache: bool,
    is_append: bool,
}

impl CoalescedRange {
    fn merge(&mut self, other: Self) {
        self.changed_indices = if self.changed_indices.is_empty() {
            other.changed_indices
        } else if other.changed_indices.is_empty() {
            self.changed_indices.clone()
        } else {
            min(self.changed_indices.start, other.changed_indices.start)
                ..max(self.changed_indices.end, other.changed_indices.end)
        };
        self.clear_cache |= other.clear_cache;
        self.is_append |= other.is_append;
    }
}

/// Leading + trailing 16 ms frame-aligned coalescer for timeline snapshots.
/// - Leading edge (`0 ms` delay): emits immediately when idle (`>= 16 ms` since
///   the previous emit) or on urgent/structural transitions (user send local
///   echo, pagination, resets, index shifts, target-event jumps).
/// - Trailing edge (`16 ms` window): merges rapid streaming `VectorDiff::Set`
///   edits or sync bursts without cloning `timeline_items` or waking the UI
///   between frames, then flushes the single latest snapshot at `next_flush_at`.
#[derive(Default)]
struct TimelineFrameCoalescer {
    next_flush_at: Option<Instant>,
    pending: Option<CoalescedRange>,
}

impl TimelineFrameCoalescer {
    fn on_update(
        &mut self,
        now: Instant,
        range: CoalescedRange,
        immediate: bool,
    ) -> Option<CoalescedRange> {
        match &mut self.pending {
            Some(existing) => existing.merge(range),
            None => self.pending = Some(range),
        }
        let window_elapsed = self.next_flush_at.is_none_or(|deadline| now >= deadline);
        if immediate || window_elapsed {
            self.next_flush_at = Some(now + TIMELINE_FRAME_COALESCE_WINDOW);
            return self.pending.take();
        }
        None
    }

    fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    fn flush_deadline(&self) -> Option<Instant> {
        self.pending.as_ref().and(self.next_flush_at)
    }

    fn flush_due(&mut self, now: Instant) -> Option<CoalescedRange> {
        if self.pending.is_some() && self.next_flush_at.is_none_or(|deadline| now >= deadline) {
            self.next_flush_at = Some(now + TIMELINE_FRAME_COALESCE_WINDOW);
            return self.pending.take();
        }
        None
    }

    fn flush_now(&mut self, now: Instant) -> Option<CoalescedRange> {
        if self.pending.is_some() {
            self.next_flush_at = Some(now + TIMELINE_FRAME_COALESCE_WINDOW);
            return self.pending.take();
        }
        None
    }

    fn take_pending(&mut self) -> Option<CoalescedRange> {
        self.pending.take()
    }

    fn note_emitted(&mut self, now: Instant) {
        self.pending = None;
        self.next_flush_at = Some(now + TIMELINE_FRAME_COALESCE_WINDOW);
    }
}

#[cfg(test)]
#[test]
fn timeline_frame_coalescer_preserves_leading_edge_and_16ms_trailing_flush() {
    let mut coalescer = TimelineFrameCoalescer::default();
    let start = Instant::now();
    // Leading edge: immediate 0ms emit when idle.
    let first = coalescer.on_update(
        start,
        CoalescedRange {
            changed_indices: 5..6,
            clear_cache: false,
            is_append: false,
        },
        false,
    );
    assert_eq!(
        first,
        Some(CoalescedRange {
            changed_indices: 5..6,
            clear_cache: false,
            is_append: false,
        })
    );
    assert!(!coalescer.has_pending());

    // 50 rapid streaming edits inside a 10ms window coalesce with zero intermediate emits.
    for i in 1..=50u64 {
        let t = start + Duration::from_micros(i * 200);
        let emitted = coalescer.on_update(
            t,
            CoalescedRange {
                changed_indices: 5..6,
                clear_cache: false,
                is_append: i == 25,
            },
            false,
        );
        assert!(emitted.is_none(), "edit {i} must coalesce within 16ms frame");
        assert!(coalescer.has_pending());
        assert_eq!(
            coalescer.flush_deadline(),
            Some(start + TIMELINE_FRAME_COALESCE_WINDOW)
        );
    }
    // Trailing edge flushes once at 16ms carrying merged metadata.
    assert!(coalescer.flush_due(start + Duration::from_millis(15)).is_none());
    let trailing = coalescer
        .flush_due(start + TIMELINE_FRAME_COALESCE_WINDOW)
        .expect("trailing flush must fire at 16ms");
    assert_eq!(trailing.changed_indices, 5..6);
    assert!(trailing.is_append);
    assert!(!coalescer.has_pending());

    // Urgent structural/user update flushes immediately even inside the 16ms window.
    assert!(
        coalescer
            .on_update(
                start + Duration::from_millis(18),
                CoalescedRange {
                    changed_indices: 5..6,
                    clear_cache: false,
                    is_append: false,
                },
                false,
            )
            .is_none()
    );
    let urgent = coalescer
        .on_update(
            start + Duration::from_millis(20),
            CoalescedRange {
                changed_indices: 6..7,
                clear_cache: true,
                is_append: true,
            },
            true,
        )
        .expect("urgent update must flush immediately");
    assert_eq!(urgent.changed_indices, 5..7);
    assert!(urgent.clear_cache && urgent.is_append);
    assert!(!coalescer.has_pending());
}

#[cfg(test)]
#[tokio::test]
async fn timeline_frame_coalescer_burst_benchmark_collapses_50_edits_with_sub_ms_lead() {
    use tokio::sync::mpsc;

    async fn run_coalesced_burst(
        edits: usize,
        tail_hold: Duration,
    ) -> (Duration, Duration, usize, Vec<usize>) {
        let (tx, mut rx) = mpsc::unbounded_channel::<usize>();
        let mut coalescer = TimelineFrameCoalescer::default();
        let mut emitted_versions: Vec<usize> = Vec::new();

        let lead_start = Instant::now();
        tx.send(1).unwrap();
        let mut latest_version = rx.recv().await.unwrap();
        if coalescer
            .on_update(
                Instant::now(),
                CoalescedRange {
                    changed_indices: 0..1,
                    clear_cache: false,
                    is_append: false,
                },
                false,
            )
            .is_some()
        {
            emitted_versions.push(latest_version);
        }
        let lead_elapsed = lead_start.elapsed();

        let producer = tokio::spawn(async move {
            for v in 2..=edits {
                let _ = tx.send(v);
                if v % 10 == 0 {
                    tokio::task::yield_now().await;
                }
            }
            tokio::time::sleep(tail_hold).await;
        });

        let burst_start = Instant::now();
        let mut trailing_flushes = 0usize;
        loop {
            tokio::select! {
                biased;
                _ = tokio::time::sleep_until(coalescer.flush_deadline().unwrap_or_else(Instant::now)),
                    if coalescer.has_pending() =>
                {
                    if coalescer.flush_due(Instant::now()).is_some() {
                        trailing_flushes += 1;
                        emitted_versions.push(latest_version);
                    }
                }
                maybe_v = rx.recv() => {
                    match maybe_v {
                        Some(v) => {
                            latest_version = v;
                            if coalescer
                                .on_update(
                                    Instant::now(),
                                    CoalescedRange {
                                        changed_indices: 0..1,
                                        clear_cache: false,
                                        is_append: false,
                                    },
                                    false,
                                )
                                .is_some()
                            {
                                emitted_versions.push(latest_version);
                            }
                        }
                        None => {
                            if coalescer.flush_now(Instant::now()).is_some() {
                                emitted_versions.push(latest_version);
                            }
                            break;
                        }
                    }
                }
            }
        }
        producer.await.unwrap();
        (lead_elapsed, burst_start.elapsed(), trailing_flushes, emitted_versions)
    }

    // Warm up lazy JIT codegen for every branch (`yield_now`, `select!`, `sleep_until`, `sleep`).
    let _ = run_coalesced_burst(12, Duration::from_millis(20)).await;

    // Measured run: 50 edits arriving within < 10ms, stream kept open across the 16ms frame boundary.
    let (lead_elapsed, burst_elapsed, trailing_flushes, emitted_versions) =
        run_coalesced_burst(50, Duration::from_millis(25)).await;

    eprintln!(
        "BENCH timeline_16ms_coalescer: 50 edits -> {} UI updates ({}x reduction, trailing_flushes={}, lead={}us, total={}ms, versions={:?})",
        emitted_versions.len(),
        50 / emitted_versions.len().max(1),
        trailing_flushes,
        lead_elapsed.as_micros(),
        burst_elapsed.as_millis(),
        emitted_versions
    );
    assert_eq!(emitted_versions.first().copied(), Some(1));
    assert!(
        lead_elapsed < Duration::from_millis(1),
        "leading edge should emit in < 1 ms without waiting for frame timer: {lead_elapsed:?}"
    );
    assert!(
        emitted_versions.len() <= 2,
        "50-edit 10ms burst must collapse into <= 2 UI updates, got {:?}",
        emitted_versions
    );
    assert!(
        trailing_flushes >= 1,
        "trailing sleep_until timer must deliver the final coalesced state while stream stays open"
    );
    assert_eq!(
        emitted_versions.last().copied(),
        Some(50),
        "final trailing edit must never be dropped"
    );
}

/// Whether to enable verbose logging of all timeline diff updates.
const LOG_TIMELINE_DIFFS: bool = cfg!(feature = "log_timeline_diffs");
/// Whether to enable verbose logging of all room list service diff updates.
const LOG_ROOM_LIST_DIFFS: bool = cfg!(feature = "log_room_list_diffs");
fn decrypted_range<'a>(
    rows: impl Iterator<Item = [Option<&'a EventId>; 3]>,
    resolved: &std::collections::BTreeSet<OwnedEventId>,
) -> Option<std::ops::Range<usize>> {
    let mut hits = rows
        .enumerate()
        .filter_map(|(i, ids)| ids.into_iter().flatten().any(|id| resolved.contains(id)).then_some(i));
    let first = hits.next()?;
    Some(first..hits.last().unwrap_or(first) + 1)
}

#[cfg(test)]
#[test]
fn late_decryption_targets_only_current_rows_after_shifts() {
    let a = ruma::event_id!("$a");
    let b = ruma::event_id!("$b");
    let other = ruma::event_id!("$other");
    let mut resolved = std::collections::BTreeSet::from([a.to_owned()]);
    let rows = [
        [None, None, None],
        [Some(other), None, None],
        [Some(a), None, None],
        [None, None, None],
        [Some(b), None, None],
        [Some(other), None, None],
    ];
    assert_eq!(decrypted_range(rows.into_iter(), &resolved), Some(2..3));
    resolved.insert(b.to_owned());
    assert_eq!(decrypted_range(rows.into_iter(), &resolved), Some(2..5));
    assert_eq!(decrypted_range(rows[3..].iter().copied(), &resolved), Some(1..2));
    assert_eq!(decrypted_range(rows[..2].iter().copied(), &resolved), None);
}

#[cfg(test)]
#[test]
fn late_decryption_includes_edits_and_reply_previews() {
    let orig = ruma::event_id!("$orig");
    let edit = ruma::event_id!("$edit");
    let reply = ruma::event_id!("$reply");
    let other = ruma::event_id!("$other");
    let out_of_window = ruma::event_id!("$older");

    let rows = [
        [Some(other), None, None],
        [Some(orig), None, None],
        [Some(other), Some(edit), None],
        [Some(reply), None, Some(orig)],
        [Some(other), None, Some(out_of_window)],
    ];

    let resolved_orig = std::collections::BTreeSet::from([orig.to_owned()]);
    assert_eq!(decrypted_range(rows.into_iter(), &resolved_orig), Some(1..4));

    let resolved_edit = std::collections::BTreeSet::from([edit.to_owned()]);
    assert_eq!(decrypted_range(rows.into_iter(), &resolved_edit), Some(2..3));

    let resolved_older = std::collections::BTreeSet::from([out_of_window.to_owned()]);
    assert_eq!(decrypted_range(rows.into_iter(), &resolved_older), Some(4..5));
}

/// How long to wait after the event cache reports late-decrypted events in a room
/// before refreshing the affected range in each timeline.
///
/// The redecryptor sends its report right after it updates the event cache,
/// but the timeline applies that update in its own task, so we give it a moment
/// to deliver the resulting diffs before taking the snapshot.
const LATE_DECRYPTION_REFRESH_DELAY: Duration = Duration::from_millis(250);

/// A per-timeline async task that listens for timeline updates and sends them to the UI thread.
///
/// One instance of this async task is spawned for each room or thread that is opened by the user.
async fn timeline_subscriber_handler(
    timeline: Arc<Timeline>,
    timeline_update_sender: crate::timeline_updates::Sender,
    mut request_receiver: watch::Receiver<TimelineRequest>,
    thread_root_event_id: Option<OwnedEventId>,
) {
    /// An inner function that searches the given new timeline items for a target event.
    ///
    /// If the target event is found, it is removed from the `target_event_id_opt` and returned,
    /// along with the index/position of that event in the given iterator of new items.
    fn find_target_event<'a>(
        target_event_id_opt: &mut Option<OwnedEventId>,
        mut new_items_iter: impl Iterator<Item = &'a Arc<TimelineItem>>,
    ) -> Option<(usize, OwnedEventId)> {
        let found_index = target_event_id_opt
            .as_ref()
            .and_then(|target_event_id| new_items_iter
                .position(|new_item| new_item
                    .as_event()
                    .is_some_and(|new_ev| new_ev.event_id() == Some(target_event_id))
                )
            );

        if let Some(index) = found_index {
            target_event_id_opt.take().map(|ev| (index, ev))
        } else {
            None
        }
    }


    let room_id = timeline.room().room_id().to_owned();
    log!("Starting timeline subscriber for room {room_id}, thread {thread_root_event_id:?}...");
    let (mut timeline_items, mut subscriber) = timeline.subscribe().await;
    log!("Received initial timeline update of {} items for room {room_id}, thread {thread_root_event_id:?}.", timeline_items.len());

    #[cfg(feature = "agent_chat")]
    crate::agent_chat::approval_runtime::ingest_batch(&timeline.room().client(), &room_id, timeline_items.iter().filter_map(|item| item.as_event()));
    // Copies of messages sent again that the timeline already holds (sent
    // from another device, or before a restart) and that still wait in the
    // room's send queue: their first messages are not offered again. Read
    // before the first update; until then this timeline offers nothing.
    let copies = note_first_copies(&timeline, thread_root_event_id.clone(), &timeline_items).await;
    if timeline_update_sender.send(TimelineUpdate::FirstUpdate {
        initial_items: timeline_items.clone(),
    }).is_err() {
        log!("Timeline for room {room_id}, thread {thread_root_event_id:?} was closed or recreated \
            before its first update; ending this subscriber task.");
        return;
    }
    SignalToUI::set_ui_signal();

    // the event ID to search for while loading previous items into the timeline.
    let mut target_event_id = None;
    // the timeline index and event ID of the target event, if it has been found.
    let mut found_target_event_id: Option<(usize, OwnedEventId)> = None;

    // Whether this timeline is currently open in the UI.
    // This starts as true because we only spawn this subscriber task lazily upon open.
    let mut is_timeline_open = true;
    // Whether any update changes have arrived since this timeline was last closed,
    // meaning that we need to send an cumulative update when the timeline gets re-opened.
    let mut has_unsent_changes = false;
    let mut deferred_decryption: Option<std::ops::Range<usize>> = None;
    // The latest upload progress that was sent to the UI: `(item index, percent)`.
    let mut latest_progress_update: Option<(usize, usize)> = None;
    // Safety net for events whose room key arrived after the event itself:
    // when the event cache reports that it decrypted events in this room,
    // we invalidate the matching rows in this timeline after a short delay,
    // so that the UI cannot keep showing a stale UTD placeholder or a pre-edit body.
    let client = timeline.room().client();
    let event_cache = crate::sliding_sync::event_cache(&client);
    let decryption_reports = event_cache.subscribe_to_decryption_reports();
    pin_mut!(decryption_reports);
    // When to send the pending late-decryption refresh, if one is pending.
    let mut late_decryption_refresh_at: Option<Instant> = None;
    let mut late_decrypted = std::collections::BTreeSet::<OwnedEventId>::new();
    let mut coalescer = TimelineFrameCoalescer::default();
    let mut event_id_tracker = TimelineEventIdTracker::from_items(&timeline_items);

    loop { tokio::select! {
        // we should check for new requests before handling new timeline updates,
        // because the request might influence how we handle a timeline update.
        biased;

        // Handle updates to the current backwards pagination requests.
        Ok(()) = request_receiver.changed() => {
            let prev_target_event_id = target_event_id.clone();
            let (now_open, new_request_details) = {
                let req = request_receiver.borrow_and_update();
                let details = req.backwards_paginate.iter()
                    .find_map(|r| r.room_id
                        .eq(&room_id)
                        .then(|| (r.target_event_id.clone(), r.starting_index, r.current_tl_len))
                    );
                (req.is_timeline_open, details)
            };

            // On close, fold any coalesced trailing update into `has_unsent_changes`
            // so the frame timer stops until the timeline is reopened.
            if !now_open && is_timeline_open && coalescer.take_pending().is_some() {
                has_unsent_changes = true;
            }
            // On reopen, send one catch-up snapshot, but only if something actually
            // changed while closed (otherwise the UI already has the current items).
            if now_open && !is_timeline_open && (has_unsent_changes || deferred_decryption.is_some()) {
                let changed_indices = match deferred_decryption.take() {
                    Some(range) if !has_unsent_changes => range,
                    _ => 0..timeline_items.len(),
                };
                if timeline_update_sender.send(TimelineUpdate::NewItems {
                    new_items: timeline_items.clone(),
                    changed_indices,
                    clear_cache: has_unsent_changes,
                    is_append: false,
                }).is_ok() {
                    coalescer.note_emitted(Instant::now());
                    SignalToUI::set_ui_signal();
                }
                has_unsent_changes = false;
            }
            is_timeline_open = now_open;

            target_event_id = new_request_details.as_ref().map(|(ev, ..)| ev.clone());

            // If we received a new request, start searching backwards for the target event.
            if let Some((new_target_event_id, starting_index, current_tl_len)) = new_request_details {
                if prev_target_event_id.as_ref() != Some(&new_target_event_id) {
                    let starting_index = if current_tl_len == timeline_items.len() {
                        starting_index
                    } else {
                        // The timeline has changed since the request was made, so we can't rely on the `starting_index`.
                        // Instead, we have no choice but to start from the end of the timeline.
                        timeline_items.len()
                    };
                    // log!("Received new request to search for event {new_target_event_id} in room {room_id}, thread {thread_root_event_id:?} starting from index {starting_index} (tl len {}).", timeline_items.len());
                    // Search backwards for the target event in the timeline, starting from the given index.
                    if let Some(target_event_tl_index) = index_of_event(&timeline_items, &new_target_event_id, starting_index, usize::MAX) {
                        // log!("Found existing target event {new_target_event_id} in room {room_id}, thread {thread_root_event_id:?} at index {target_event_tl_index}.");

                        // Nice! We found the target event in the current timeline items,
                        // so there's no need to actually proceed with backwards pagination;
                        // thus, we can clear the locally-tracked target event ID.
                        target_event_id = None;
                        found_target_event_id = None;
                        if timeline_update_sender.send(
                            TimelineUpdate::TargetEventFound {
                                target_event_id: new_target_event_id.clone(),
                                index: target_event_tl_index,
                            }
                        ).is_err() {
                            log!("Timeline for room {room_id}, thread {thread_root_event_id:?} was closed \
                                or recreated; ending this subscriber task.");
                            return;
                        }
                        // Send a Makepad-level signal to update this room's timeline UI view.
                        SignalToUI::set_ui_signal();
                    }
                    else {
                        log!("Target event not in timeline. Starting backwards pagination \
                            in room {room_id}, thread {thread_root_event_id:?} to find target event \
                            {new_target_event_id} starting from index {starting_index}.",
                        );
                        // If we didn't find the target event in the current timeline items,
                        // we need to start loading previous items into the timeline.
                        submit_async_request(MatrixRequest::PaginateTimeline {
                            timeline_kind: if let Some(thread_root_event_id) = thread_root_event_id.clone() {
                                TimelineKind::Thread {
                                    room_id: room_id.clone(),
                                    thread_root_event_id,
                                }
                            } else {
                                TimelineKind::MainRoom {
                                    room_id: room_id.clone(),
                                }
                            },
                            num_events: 50,
                            direction: PaginationDirection::Backwards,
                        });
                    }
                }
            }
        }

        // Flush any trailing coalesced streaming/burst update at the end of the 16ms frame.
        // Higher priority than a perpetually ready SDK stream so bursts never starve the UI.
        _ = tokio::time::sleep_until(coalescer.flush_deadline().unwrap_or_else(Instant::now)),
            if coalescer.has_pending() =>
        {
            if let Some(coalesced) = coalescer.flush_due(Instant::now()) {
                if is_timeline_open {
                    if timeline_update_sender.send(TimelineUpdate::NewItems {
                        new_items: timeline_items.clone(),
                        changed_indices: coalesced.changed_indices,
                        clear_cache: coalesced.clear_cache,
                        is_append: coalesced.is_append,
                    }).is_err() {
                        log!("Timeline for room {room_id}, thread {thread_root_event_id:?} was closed \
                            or recreated; ending this subscriber task.");
                        return;
                    }
                    SignalToUI::set_ui_signal();
                } else {
                    has_unsent_changes = true;
                }
            }
        }

        // Resolve indices at delivery time, after any intervening pagination.
        _ = tokio::time::sleep_until(late_decryption_refresh_at.unwrap_or_else(Instant::now)),
            if late_decryption_refresh_at.is_some() =>
        {
            late_decryption_refresh_at = None;
            let resolved = std::mem::take(&mut late_decrypted);
            let Some(changed_indices) = decrypted_range(
                timeline_items.iter().map(|item| {
                    let Some(event) = item.as_event() else { return [None; 3]; };
                    // An edit is folded into the original row by the SDK.
                    let edit: Option<&EventId> = event.latest_edit_json()
                        .and_then(|raw| raw.get_field::<OwnedEventId>("event_id").ok().flatten())
                        .and_then(|id| resolved.get(&id))
                        .map(|hit| hit.deref());
                    // A reply preview caches the quoted event's body or UTD placeholder.
                    let reply: Option<&EventId> = match event.content() {
                        TimelineItemContent::MsgLike(msg) => {
                            msg.in_reply_to.as_ref().map(|reply| reply.event_id.deref())
                        }
                        _ => None,
                    };
                    [event.event_id(), edit, reply]
                }),
                &resolved,
            ) else { continue };
            if is_timeline_open {
                let merged = coalescer.on_update(
                    Instant::now(),
                    CoalescedRange {
                        changed_indices,
                        clear_cache: false,
                        is_append: false,
                    },
                    true,
                );
                if let Some(coalesced) = merged {
                    if timeline_update_sender.send(TimelineUpdate::NewItems {
                        new_items: timeline_items.clone(),
                        changed_indices: coalesced.changed_indices,
                        clear_cache: coalesced.clear_cache,
                        is_append: coalesced.is_append,
                    }).is_err() {
                        log!("Timeline for room {room_id}, thread {thread_root_event_id:?} was closed \
                            or recreated; ending this subscriber task.");
                        return;
                    }
                    SignalToUI::set_ui_signal();
                }
            } else if !has_unsent_changes {
                // Any actual SDK diff while closed supersedes this stable-index range.
                deferred_decryption = Some(match deferred_decryption.take() {
                    Some(old) => min(old.start, changed_indices.start)..max(old.end, changed_indices.end),
                    None => changed_indices,
                });
            }
        }

        // The event cache decrypted events whose room key arrived late.
        // Only reports for this timeline's room schedule a refresh; a refresh that is
        // already pending is not pushed back, so a burst of reports yields one refresh.
        Some(report) = decryption_reports.next() => {
            if let Ok(RedecryptorReport::ResolvedUtds { room_id: report_room_id, events }) = report
                && report_room_id == room_id
                && !events.is_empty()
            {
                if LOG_TIMELINE_DIFFS { log!("timeline_subscriber: room {room_id}, thread {thread_root_event_id:?} late-decrypted {} events; scheduling a range refresh.", events.len()); }
                late_decrypted.extend(events);
                late_decryption_refresh_at.get_or_insert_with(|| Instant::now() + LATE_DECRYPTION_REFRESH_DELAY);
            }
        }

        // Handle updates to the actual timeline content.
        batch_opt = subscriber.next() => {
            let Some(batch) = batch_opt else { break };
            let mut num_updates = 0;
            let mut index_of_first_change = usize::MAX;
            let mut index_of_last_change = usize::MIN;
            // whether to clear the entire cache of drawn items
            let mut clear_cache = false;
            // whether the changes include items being appended to the end of the timeline
            let mut is_append = false;
            // the (index, percent) of the last upload progress tick in this batch
            let mut latest_progress_updates = None;
            let mut num_progress_updates = 0;
            let mut delta_range = DeltaRangeTracker::default();
            let mut removed_event_ids: Vec<String> = Vec::new();

            let mut urgent = target_event_id.is_some();
            let local = |item: &Arc<TimelineItem>| item.as_event().is_some_and(|event| event.is_local_echo());
            for diff in batch {
                urgent |= match &diff {
                    VectorDiff::Set { index, value } => local(value) || timeline_items.get(*index).is_some_and(local),
                    VectorDiff::PushBack { value } => local(value),
                    VectorDiff::Append { values } => values.iter().any(local),
                    // Includes pagination, resets and index shifts.
                    _ => true,
                };
                num_updates += 1;
                match diff {
                    VectorDiff::Append { values } => {
                        let _values_len = values.len();
                        let old_len = timeline_items.len();
                        for value in values.iter() {
                            event_id_tracker.add_item(value);
                        }
                        index_of_first_change = min(index_of_first_change, old_len);
                        timeline_items.extend(values);
                        index_of_last_change = max(index_of_last_change, timeline_items.len());
                        delta_range.note_append(old_len, timeline_items.len());
                        if LOG_TIMELINE_DIFFS { log!("timeline_subscriber: room {room_id}, thread {thread_root_event_id:?} diff Append {_values_len}. Changes: {index_of_first_change}..{index_of_last_change}"); }
                        is_append = true;
                    }
                    VectorDiff::Clear => {
                        if LOG_TIMELINE_DIFFS { log!("timeline_subscriber: room {room_id}, thread {thread_root_event_id:?} diff Clear"); }
                        clear_cache = true;
                        timeline_items.clear();
                        event_id_tracker.clear();
                        delta_range.note_full_rescan();
                    }
                    VectorDiff::PushFront { value } => {
                        if LOG_TIMELINE_DIFFS { log!("timeline_subscriber: room {room_id}, thread {thread_root_event_id:?} diff PushFront"); }
                        if let Some((index, _ev)) = found_target_event_id.as_mut() {
                            *index += 1; // account for this new `value` being prepended.
                        } else {
                            found_target_event_id = find_target_event(&mut target_event_id, std::iter::once(&value));
                        }

                        clear_cache = true;
                        event_id_tracker.add_item(&value);
                        timeline_items.push_front(value);
                        delta_range.note_push_front();
                    }
                    VectorDiff::PushBack { value } => {
                        let old_len = timeline_items.len();
                        index_of_first_change = min(index_of_first_change, old_len);
                        event_id_tracker.add_item(&value);
                        timeline_items.push_back(value);
                        index_of_last_change = max(index_of_last_change, timeline_items.len());
                        delta_range.note_append(old_len, timeline_items.len());
                        if LOG_TIMELINE_DIFFS { log!("timeline_subscriber: room {room_id}, thread {thread_root_event_id:?} diff PushBack. Changes: {index_of_first_change}..{index_of_last_change}"); }
                        is_append = true;
                    }
                    VectorDiff::PopFront => {
                        if LOG_TIMELINE_DIFFS { log!("timeline_subscriber: room {room_id}, thread {thread_root_event_id:?} diff PopFront"); }
                        clear_cache = true;
                        if let Some(old) = timeline_items.pop_front() {
                            event_id_tracker.remove_item(&old, &mut removed_event_ids);
                        }
                        delta_range.note_pop_front();
                        if let Some((i, _ev)) = found_target_event_id.as_mut() {
                            *i = i.saturating_sub(1); // account for the first item being removed.
                        }
                        // This doesn't affect whether we should reobtain the latest event.
                    }
                    VectorDiff::PopBack => {
                        if let Some(old) = timeline_items.pop_back() {
                            event_id_tracker.remove_item(&old, &mut removed_event_ids);
                        }
                        delta_range.note_truncate(timeline_items.len());
                        index_of_first_change = min(index_of_first_change, timeline_items.len());
                        index_of_last_change = usize::MAX;
                        if LOG_TIMELINE_DIFFS { log!("timeline_subscriber: room {room_id}, thread {thread_root_event_id:?} diff PopBack. Changes: {index_of_first_change}..{index_of_last_change}"); }
                    }
                    VectorDiff::Insert { index, value } => {
                        if index == 0 {
                            clear_cache = true;
                        } else {
                            index_of_first_change = min(index_of_first_change, index);
                            index_of_last_change = usize::MAX;
                        }
                        if index >= timeline_items.len() {
                            is_append = true;
                        }

                        if let Some((i, _ev)) = found_target_event_id.as_mut() {
                            // account for this new `value` being inserted before the previously-found target event's index.
                            if index <= *i {
                                *i += 1;
                            }
                        } else {
                            found_target_event_id = find_target_event(&mut target_event_id, std::iter::once(&value))
                                .map(|(i, ev)| (i + index, ev));
                        }

                        event_id_tracker.add_item(&value);
                        timeline_items.insert(index, value);
                        delta_range.note_insert(index);
                        if LOG_TIMELINE_DIFFS { log!("timeline_subscriber: room {room_id}, thread {thread_root_event_id:?} diff Insert at {index}. Changes: {index_of_first_change}..{index_of_last_change}"); }
                    }
                    VectorDiff::Set { index, value } => {
                        // The way that the sdk provides progress updates for an upload/message being sent
                        // is by delivering a `Set` diff here, which replaces the local echo with an updated
                        // version of itself. When that happens, we only need to update the progress value in the UI.
                        if let Some(old_txn_id) = timeline_items.get(index).and_then(|old| old.as_event()?.transaction_id())
                            && let Some(new_event) = value.as_event()
                            && new_event.transaction_id() == Some(old_txn_id)
                            && let Some(EventSendState::NotSentYet { progress: Some(p) }) = new_event.send_state()
                        {
                            let percent = upload_percent(p.progress.current, p.progress.total) as usize;
                            latest_progress_updates = Some((index, percent));
                            num_progress_updates += 1;
                        }

                        if let Some(old) = timeline_items.get(index) {
                            event_id_tracker.remove_item(old, &mut removed_event_ids);
                        }
                        event_id_tracker.add_item(&value);
                        index_of_first_change = min(index_of_first_change, index);
                        index_of_last_change  = max(index_of_last_change, index.saturating_add(1));
                        timeline_items.set(index, value);
                        delta_range.note_set(index);
                        if LOG_TIMELINE_DIFFS { log!("timeline_subscriber: room {room_id}, thread {thread_root_event_id:?} diff Set at {index}. Changes: {index_of_first_change}..{index_of_last_change}"); }
                    }
                    VectorDiff::Remove { index } => {
                        if index == 0 {
                            clear_cache = true;
                        } else {
                            index_of_first_change = min(index_of_first_change, index.saturating_sub(1));
                            index_of_last_change = usize::MAX;
                        }
                        if let Some((i, _ev)) = found_target_event_id.as_mut() {
                            // account for an item being removed before the previously-found target event's index.
                            if index <= *i {
                                *i = i.saturating_sub(1);
                            }
                        }
                        let old = timeline_items.remove(index);
                        event_id_tracker.remove_item(&old, &mut removed_event_ids);
                        delta_range.note_remove(index);
                        if LOG_TIMELINE_DIFFS { log!("timeline_subscriber: room {room_id}, thread {thread_root_event_id:?} diff Remove at {index}. Changes: {index_of_first_change}..{index_of_last_change}"); }
                    }
                    VectorDiff::Truncate { length } => {
                        if length == 0 {
                            clear_cache = true;
                        } else {
                            index_of_first_change = min(index_of_first_change, length.saturating_sub(1));
                            index_of_last_change = usize::MAX;
                        }
                        for idx in length..timeline_items.len() {
                            if let Some(old) = timeline_items.get(idx) {
                                event_id_tracker.remove_item(old, &mut removed_event_ids);
                            }
                        }
                        timeline_items.truncate(length);
                        delta_range.note_truncate(length);
                        if LOG_TIMELINE_DIFFS { log!("timeline_subscriber: room {room_id}, thread {thread_root_event_id:?} diff Truncate to length {length}. Changes: {index_of_first_change}..{index_of_last_change}"); }
                    }
                    VectorDiff::Reset { values } => {
                        if LOG_TIMELINE_DIFFS { log!("timeline_subscriber: room {room_id}, thread {thread_root_event_id:?} diff Reset, new length {}", values.len()); }
                        // Every item is replaced, so any index we already found is stale.
                        if let Some((_i, ev)) = found_target_event_id.take() {
                            target_event_id = Some(ev);
                        }
                        found_target_event_id = find_target_event(&mut target_event_id, values.iter());
                        clear_cache = true; // we must assume all items have changed.
                        timeline_items = values;
                        event_id_tracker.rebuild(&timeline_items);
                        delta_range.note_full_rescan();
                    }
                }
            }
            let is_progress_only = num_progress_updates == num_updates;

            if num_updates > 0 {
                // Scan strictly the O(Δ) range of added/modified items instead
                // of rescanning the entire timeline on PushFront or low-index Set.
                if !is_progress_only {
                    let scan_range = delta_range.scan_range(timeline_items.len());
                    #[cfg(feature = "agent_chat")]
                    crate::agent_chat::approval_runtime::ingest_batch(
                        &timeline.room().client(),
                        &room_id,
                        timeline_range_iter(&timeline_items, scan_range.clone())
                            .filter_map(|item| item.as_event()),
                    );
                    // The card on that message and the notice drop the offer,
                    // and show what they say of a message that this timeline
                    // has now read whom it is for.
                    let sent_again = note_sent_again_by(&room_id, seen_events_range(&timeline_items, scan_range));
                    if note_addressing_delta(
                        &copies,
                        &room_id,
                        &timeline_items,
                        &delta_range,
                        &event_id_tracker,
                        &removed_event_ids,
                    ) || sent_again {
                        Cx::post_action(crate::hagency::resend_offers::ResendOffersChanged(crate::hagency::CardChange::room(room_id.as_str())));
                    }
                }
                // Handle the case where back pagination inserts items at the beginning of the timeline
                // (meaning the entire timeline needs to be re-drawn),
                // but there is a virtual event at index 0 (e.g., a day divider).
                // When that happens, we want the RoomScreen to treat this as if *all* events changed.
                if index_of_last_change == usize::MAX && index_of_first_change == 1 && timeline_items.front().and_then(|item| item.as_virtual()).is_some() {
                    index_of_first_change = 0;
                    clear_cache = true;
                }

                let changed_indices = index_of_first_change..index_of_last_change;

                if LOG_TIMELINE_DIFFS {
                    log!("timeline_subscriber: applied {num_updates} updates for room {room_id}, thread {thread_root_event_id:?}, timeline now has {} items. is_append? {is_append}, clear_cache? {clear_cache}. Changes: {changed_indices:?}.", timeline_items.len());
                }
                // Only send updates to the UI while this timeline is open.
                // While it's closed, we process the updates locally until it is re-opened again.
                if is_timeline_open {
                    // Only send a progress-change update if it's actually different than before.
                    let ui_needs_update = !is_progress_only
                        || latest_progress_updates != latest_progress_update;
                    if ui_needs_update {
                        let now = Instant::now();
                        if is_progress_only {
                            if let Some(coalesced) = coalescer.flush_now(now) {
                                if timeline_update_sender.send(TimelineUpdate::NewItems {
                                    new_items: timeline_items.clone(),
                                    changed_indices: coalesced.changed_indices,
                                    clear_cache: coalesced.clear_cache,
                                    is_append: coalesced.is_append,
                                }).is_err() {
                                    log!("Timeline for room {room_id}, thread {thread_root_event_id:?} was closed \
                                        or recreated; ending this subscriber task.");
                                    return;
                                }
                            }
                            latest_progress_update = latest_progress_updates;
                            if timeline_update_sender.send(TimelineUpdate::LocalEchoProgress {
                                new_items: timeline_items.clone(),
                            }).is_err() {
                                log!("Timeline for room {room_id}, thread {thread_root_event_id:?} was closed \
                                    or recreated; ending this subscriber task.");
                                return;
                            }
                            SignalToUI::set_ui_signal();
                        } else {
                            let immediate = urgent || found_target_event_id.is_some();
                            if let Some(coalesced) = coalescer.on_update(
                                now,
                                CoalescedRange {
                                    changed_indices,
                                    clear_cache,
                                    is_append,
                                },
                                immediate,
                            ) {
                                if timeline_update_sender.send(TimelineUpdate::NewItems {
                                    new_items: timeline_items.clone(),
                                    changed_indices: coalesced.changed_indices,
                                    clear_cache: coalesced.clear_cache,
                                    is_append: coalesced.is_append,
                                }).is_err() {
                                    log!("Timeline for room {room_id}, thread {thread_root_event_id:?} was closed \
                                        or recreated; ending this subscriber task.");
                                    return;
                                }

                                // We must send this update *after* the actual NewItems update,
                                // otherwise the RoomScreen UI won't be able to correctly locate the target event.
                                if let Some((index, found_event_id)) = found_target_event_id.take() {
                                    target_event_id = None;
                                    if timeline_update_sender.send(
                                        TimelineUpdate::TargetEventFound {
                                            target_event_id: found_event_id.clone(),
                                            index,
                                        }
                                    ).is_err() {
                                        log!("Timeline for room {room_id}, thread {thread_root_event_id:?} was closed \
                                            or recreated; ending this subscriber task.");
                                        return;
                                    }
                                }
                                SignalToUI::set_ui_signal();
                            }
                        }
                    }
                } else {
                    // Closed: our local items are updated above; remember to catch the UI up on reopen.
                    has_unsent_changes = true;
                }
            }
        }

        else => {
            break;
        }
    } }
    if is_timeline_open
        && let Some(coalesced) = coalescer.flush_now(Instant::now())
        && timeline_update_sender.send(TimelineUpdate::NewItems {
            new_items: timeline_items.clone(),
            changed_indices: coalesced.changed_indices,
            clear_cache: coalesced.clear_cache,
            is_append: coalesced.is_append,
        }).is_ok()
    {
        SignalToUI::set_ui_signal();
    }

    error!("Error: unexpectedly ended timeline subscriber for room {room_id}, thread {thread_root_event_id:?}.");
}


/// Spawn a new async task to fetch the room's new avatar.
fn spawn_fetch_room_avatar(room: &RoomListServiceRoomInfo) {
    let room_name_id = RoomNameId::from((room.display_name.clone(), room.room_id.clone()));
    spawn_fetch_room_avatar_inner(room.room.clone(), room_name_id);
}

/// Spawns an async task to fetch or compute the room's avatar and send it to the rooms list.
fn spawn_fetch_room_avatar_inner(room: Room, room_name_id: RoomNameId) {
    // Limit the number of concurrent room avatar fetches,
    // as they can be expensive and max out the CPUs.
    static ROOM_AVATAR_FETCH_LIMIT: Semaphore = Semaphore::const_new(8);

    crate::account_session::spawn(async move {
        let Ok(_permit) = ROOM_AVATAR_FETCH_LIMIT.acquire().await else { return };
        let room_id = room_name_id.room_id().clone();
        let room_avatar = room_avatar(&room, &room_name_id).await;
        rooms_list::enqueue_rooms_list_update(RoomsListUpdate::UpdateRoomAvatar {
            room_id,
            room_avatar,
        });
    });
}

/// Read at most nine profiles from the local store; heroes fill gaps in lazy-loaded rooms.
async fn room_avatar_member_profiles(room: &Room) -> Vec<RoomAvatarMember> {
    let mut ids = room.joined_user_ids().await.unwrap_or_default();
    ids.sort();
    ids.truncate(9);
    let mut members = Vec::new();
    for id in ids {
        if let Ok(Some(member)) = room.get_member_no_sync(&id).await {
            members.push(RoomAvatarMember {
                user_id: id,
                display_name: member.display_name().map(str::to_owned),
                avatar_url: member.avatar_url().map(ToOwned::to_owned),
            });
        }
    }
    for hero in room.heroes().await {
        if !members.iter().any(|member| member.user_id == hero.user_id) {
            members.push(RoomAvatarMember {
                user_id: hero.user_id, display_name: hero.display_name, avatar_url: hero.avatar_url,
            });
        }
    }
    room_avatar_members(members)
}

/// Prefer a custom room image; otherwise use member tiles for group chats.
async fn room_avatar(room: &Room, room_name_id: &RoomNameId) -> FetchedRoomAvatar {
    if let Some(avatar_url) = room.avatar_url() {
        if let Ok(Some(avatar)) = room.avatar(AVATAR_THUMBNAIL_FORMAT.into()).await {
            return FetchedRoomAvatar::Image((avatar_url, avatar).into());
        }
    }
    if !room.is_space() {
        let mut members = room_avatar_member_profiles(room).await;
        let group = room.active_members_count() > 2 || members.len() > 2
            || !room.is_direct().await.unwrap_or(false);
        if group {
            // Complete the lazy-loaded member list in the background, without
            // blocking drawing or fetching every member's photo.
            if room.state() == RoomState::Joined && members.len() < (room.active_members_count() as usize).min(9) {
                if room.members(RoomMemberships::JOIN).await.is_ok() {
                    members = room_avatar_member_profiles(room).await;
                }
            }
            if members.len() >= 2 { return FetchedRoomAvatar::Members(members); }
        }
    }
    // For rooms without an avatar that have only one hero (i.e., a 2-member DM), use their avatar.
    if let Ok([one_hero]) = <[_; 1]>::try_from(room.heroes().await) {
        if let Some(avatar_url) = one_hero.avatar_url {
            let request = MediaRequestParameters {
                source: MediaSource::Plain(avatar_url.clone()),
                format: AVATAR_THUMBNAIL_FORMAT.into(),
            };
            if let Ok(avatar) = crate::media_transport::fetch(&room.client(), &request).await {
                return FetchedRoomAvatar::Image((avatar_url, avatar).into());
            }
        }
    }
    utils::avatar_from_room_name(room_name_id.name_for_avatar())
}

async fn run_registration(
    homeserver_url: String,
    username: String,
    password: String,
    token: String,
) -> Result<(Client, ClientSessionPersisted)> {
    let (client, session) = build_client(&Cli {
        homeserver: Some(homeserver_url), ..Default::default()
    }, app_data_dir()).await?;
    crate::login::homeserver::require_hagency(&client).await?;
    let _ = (username, password, token);
    let _ = session;
    bail!("Create your account through Pasion on your Hagency server.")
}

pub(crate) async fn restore_previous_login(
    user: Option<OwnedUserId>,
) -> Result<(Client, Option<String>)> {
    #[cfg(windows)]
    let epoch = crate::account_session::epoch();
    let restored = persistence::restore_session(user.clone()).await;
    #[cfg(windows)]
    if let (Some(user), Err(error)) = (user.as_ref(), &restored)
        && error.downcast_ref::<hagency_store::credential_vault::Error>()
            == Some(&hagency_store::credential_vault::Error::Storage)
        && let Ok(Some(saved)) =
            persistence::credential_state::authenticated_reauth_database(user).await
        && saved.identity.oauth_client_id.is_some()
        && epoch == crate::account_session::epoch()
    {
        *OAUTH_REAUTH.lock().unwrap() = Some((saved.identity.homeserver, user.clone()));
    }
    restored
}

async fn run_platform_oauth_login<Fut>(
    client: &Client,
    register: bool,
    expected: Option<(OwnedUserId, matrix_sdk::ruma::OwnedDeviceId)>,
    oauth_metadata: matrix_sdk::ruma::api::client::discovery::get_authorization_server_metadata::v1::AuthorizationServerMetadata,
    with_status: bool,
    open_browser: impl FnOnce(String) -> Fut,
) -> Result<()>
where
    Fut: std::future::Future<Output = Result<()>>,
{
    #[cfg(not(any(target_os = "ios", target_os = "android", target_env = "ohos")))]
    {
        crate::login::homeserver::oauth_browser_login_with_metadata(
            client,
            register,
            expected,
            Some(oauth_metadata),
            |url| async move {
                if with_status {
                    Cx::post_action(LoginAction::Status {
                        title: crate::i18n::tr("Continue in your browser").into(),
                        status: crate::i18n::tr("Finish signing in with Pasion in your browser, then return to Hagency.").into(),
                    });
                }
                open_browser(url).await
            },
        )
        .await
    }
    #[cfg(any(target_os = "android", target_env = "ohos"))]
    {
        crate::login::homeserver::oauth_mobile_login_with_metadata(
            client,
            register,
            expected,
            Some(oauth_metadata),
            |launch| async move {
                let _ = launch.session_id;
                if with_status {
                    Cx::post_action(LoginAction::Status {
                        title: crate::i18n::tr("Continue in your browser").into(),
                        status: crate::i18n::tr("Finish signing in with Pasion in your browser, then return to Hagency.").into(),
                    });
                }
                open_browser(launch.url).await
            },
        )
        .await
    }
    #[cfg(target_os = "ios")]
    {
        let _ = open_browser;
        let session_id_cell = Arc::new( std::sync::atomic::AtomicU64::new(0) );
        let captured_id = session_id_cell.clone();
        let result = crate::login::homeserver::oauth_mobile_login_with_metadata(
            client,
            register,
            expected,
            Some(oauth_metadata),
            move |launch| async move {
                if with_status {
                    Cx::post_action(LoginAction::Status {
                        title: crate::i18n::tr("Continue in your browser").into(),
                        status: crate::i18n::tr("Finish signing in with Pasion in your browser, then return to Hagency.").into(),
                    });
                }
                captured_id.store(launch.session_id, Ordering::Release);
                start_ios_oauth_auth_session(&launch.url, launch.session_id)
            },
        )
        .await;
        let sid = session_id_cell.load(Ordering::Acquire);
        if sid != 0 {
            cancel_active_sso_auth_session_for(sid);
        }
        result
    }
}

/// Use only provider IDs advertised by the selected homeserver.
pub(crate) async fn run_sso_login<Fut>(
    homeserver_url: String,
    provider_id: Option<String>,
    register: bool,
    open_browser: impl FnOnce(String) -> Fut,
) -> Result<(Client, ClientSessionPersisted)>
where
    Fut: std::future::Future<Output = Result<()>>,
{
    let reauth = OAUTH_REAUTH.lock().unwrap().clone().filter(|(origin,_)| !register && origin.trim_end_matches('/')==homeserver_url.trim_end_matches('/'));
    if let Some((_, owner)) = reauth.as_ref() {
        let saved = match persistence::credential_state::existing_database(persistence::session_file_path(owner)).await {
            Ok(saved) => Some(saved),
            Err(error) if missing_local_credential(&error) => None,
            #[cfg(windows)]
            Err(error) if error.downcast_ref::<hagency_store::credential_vault::Error>()
                == Some(&hagency_store::credential_vault::Error::Storage) => {
                    persistence::credential_state::authenticated_reauth_database(owner).await?
                },
            Err(error) => return Err(error),
        };
        if let Some(saved) = saved && let Some(id) = saved.identity.oauth_client_id.as_ref() {
            anyhow::ensure!(&saved.identity.owner == owner &&
                saved.identity.homeserver.trim_end_matches('/') == homeserver_url.trim_end_matches('/'),
                "Saved OAuth identity or homeserver changed");
            // Public registration and expected device are sufficient for PKCE.
            // Old access/refresh credentials never enter this memory-only SDK.
            let builder = Client::builder()
                .homeserver_url(&homeserver_url)
                .http_client(crate::http::login_client()?)
                .request_config(RequestConfig::new().timeout(Duration::from_secs(60)));
            let client = crate::login::homeserver::apply_cached_server_versions(
                builder,
                &homeserver_url,
            )
            .build()
            .await?;
            let (preauth, methods_res) = tokio::join!(
                persistence::credential_state::register_preauth(&client, saved.client_session.clone()),
                crate::login::homeserver::login_methods_with_metadata(&client),
            );
            preauth?;
            let (_, oauth_metadata) = methods_res?;
            client.oauth().restore_registered_client(matrix_sdk::authentication::oauth::ClientId::new(id.clone()));
            run_platform_oauth_login(
                &client,
                false,
                Some((owner.clone(), saved.identity.device.into())),
                oauth_metadata,
                false,
                open_browser,
            )
            .await?;
            return Ok((client, saved.client_session));
        }
    }

    Cx::post_action(LoginAction::Status {
        title: "Connecting to your server".into(),
        status: "Checking browser sign-in support…".into(),
    });
    let (client, session, methods, oauth_metadata) = {
        let (client, session) = prepare_oauth_candidate(&homeserver_url).await?;
        let (preauth, methods_res) = tokio::join!(
            persistence::credential_state::register_preauth(&client, session.clone()),
            crate::login::homeserver::login_methods_with_metadata(&client),
        );
        preauth?;
        let (methods, oauth_metadata) = methods_res?;
        (client, session, methods, oauth_metadata)
    };
    if methods.oauth {
        run_platform_oauth_login(
            &client,
            register,
            None,
            oauth_metadata,
            true,
            open_browser,
        )
        .await?;
        if let Some((_, owner)) = reauth.as_ref() && client.user_id() != Some(owner.as_ref()) {
            let _ = persistence::credential_state::retire_candidate(&client).await;
            bail!("Pasion returned another Matrix account");
        }
        return Ok((client, session));
    }
    if !methods.sso {
        bail!("This server does not offer browser sign-in. Use password sign-in if offered.");
    }
    if register && !methods.browser_registration {
        bail!("This server does not advertise browser account creation. Try password registration if available.");
    }
    if let Some(id) = provider_id.as_deref() {
        if !methods.providers.iter().any(|provider| provider.id == id) {
            bail!("This sign-in provider is no longer offered by the server. Choose a method again.");
        }
    }
    warmup_homeserver_connection(&client).await?;
    Cx::post_action(LoginAction::Status {
        title: "Continue in your browser".into(),
        status: "Choose your server's sign-in provider, complete authentication, then return to Rinx.".into(),
    });
    #[cfg(not(target_os = "ios"))]
    crate::login::homeserver::browser_login(&client, provider_id.as_deref(), register, |sso_url| async move {
        #[cfg(target_env = "ohos")]
        {
            crate::login::ohos_bridge::request_open_oauth_url(&sso_url)
                .map_err(|_| Error::Io(io::Error::other("Unable to open your browser.")))
        }
        #[cfg(not(target_env = "ohos"))]
        {
            Uri::new(&sso_url).open().map_err(|_| Error::Io(io::Error::other("Unable to open your browser.")))
        }
    }).await?;
    #[cfg(target_os = "ios")]
    run_ios_sso_flow(&client, provider_id.as_deref(), register).await?;
    Ok((client, session))
}

/// Pings the homeserver before SSO opens a browser or sheet, retrying once.
/// Recovers from stale pooled connections so the first SSO click doesn't
/// fail visibly.
async fn warmup_homeserver_connection(client: &Client) -> matrix_sdk::HttpResult<()> {
    // `supported_versions()` doesn't cache for unauthenticated clients, so
    // it always hits the network, which is what we want for warmup.
    match client.supported_versions().await {
        Ok(_) => Ok(()),
        Err(e) => {
            warning!("Homeserver warmup failed (likely stale connection): {e:?}. Retrying once.");
            client.supported_versions().await.map(|_| ())
        }
    }
}

/// Drives iOS SSO via `ASWebAuthenticationSession`. Gets the SSO URL with an
/// `org.hagency.hagency://` redirect, opens it in the auth sheet, and feeds
/// the callback URL through `login_with_sso_callback` to finish.
#[cfg(target_os = "ios")]
async fn run_ios_sso_flow(
    client: &Client,
    provider_id: Option<&str>,
    register: bool,
) -> std::result::Result<
    matrix_sdk::ruma::api::client::session::login::v3::Response,
    matrix_sdk::Error,
> {
    use tokio::sync::oneshot;

    const REDIRECT_URL: &str = "org.hagency.hagency://login";
    const CALLBACK_SCHEME: &str = crate::login::homeserver::MOBILE_OAUTH_CALLBACK_SCHEME;

    cancel_active_sso_auth_session();

    let auth = client.matrix_auth();
    let sso_url = auth
        .get_sso_login_url(REDIRECT_URL, provider_id)
        .await?;
    let sso_url = if register {
        let mut url = Url::parse(&sso_url).map_err(|e| matrix_sdk::Error::Io(io::Error::other(e)))?;
        url.query_pairs_mut().append_pair("action", "register");
        url.into()
    } else { sso_url };

    // Bridge the OS completion callback into a Rust oneshot. Mutex<Option>
    // guards against the OS double-firing, and the same callback clears
    // ACTIVE_SSO_AUTH_SESSION so cancel becomes a no-op once auth is done.
    let (tx, rx) = oneshot::channel::<robius_web_auth_session::Result<String>>();
    let tx = std::sync::Mutex::new(Some(tx));

    let handle = robius_web_auth_session::AuthSession::new(&sso_url, CALLBACK_SCHEME)
        .start(move |result| {
            clear_active_sso_auth_session_for(None);
            if let Some(tx) = tx.lock().unwrap().take() {
                let _ = tx.send(result);
            }
        })
        .map_err(|e| {
            matrix_sdk::Error::Io(io::Error::other(format!(
                "Failed to start ASWebAuthenticationSession: {e}"
            )))
        })?;

    // Publish the cancel handle so the modal's Cancel button can reach it.
    // Cleared by the completion callback above.
    if let Ok(mut slot) = ACTIVE_SSO_AUTH_SESSION.lock() {
        *slot = Some((None, handle));
    }

    let callback_url_str = rx
        .await
        .map_err(|_| {
            matrix_sdk::Error::Io(io::Error::other(
                "ASWebAuthenticationSession completion handler dropped without firing",
            ))
        })?
        .map_err(|e| {
            matrix_sdk::Error::Io(io::Error::other(format!(
                "ASWebAuthenticationSession failed: {e}"
            )))
        })?;

    let callback_url = Url::parse(&callback_url_str).map_err(|e| {
        matrix_sdk::Error::Io(io::Error::other(format!(
            "Invalid SSO callback URL: {e}"
        )))
    })?;

    auth.login_with_sso_callback(callback_url.into())
        .map_err(|e| {
            matrix_sdk::Error::Io(io::Error::other(format!(
                "Failed to parse SSO callback for loginToken: {e}"
            )))
        })?
        .initial_device_display_name("Rinx")
        .request_refresh_token()
        .await
}


/// Room permissions delivered to room menus, spaces and invitation dialogs.
#[derive(Clone, Debug)]
pub struct UserPowerLevelsUpdated {
    pub room_id: OwnedRoomId,
    pub power_levels: UserPowerLevels,
    pub epoch: u64,
}
impl UserPowerLevelsUpdated {
    pub fn is_current_for(&self, room_id: &RoomId) -> bool {
        self.epoch == crate::account_session::epoch() && self.room_id == room_id
    }
}

fn publish_user_power_levels(room_id: OwnedRoomId, power_levels: UserPowerLevels, epoch: u64) {
    if epoch != crate::account_session::epoch() { return; }
    enqueue_rooms_list_update(RoomsListUpdate::UpdatePowerLevels {room_id: room_id.clone(), power_levels});
    let senders = ALL_JOINED_ROOMS.lock().unwrap().get(&room_id)
        .map(JoinedRoomDetails::all_timeline_update_senders).unwrap_or_default();
    for sender in senders {
        let _ = sender.send(TimelineUpdate::UserPowerLevels(power_levels));
    }
    Cx::post_action(UserPowerLevelsUpdated {room_id, power_levels, epoch});
    SignalToUI::set_ui_signal();
}

bitflags! {
    /// The powers that a user has in a given room.
    #[derive(Copy, Clone, Debug, PartialEq, Eq)]
    pub struct UserPowerLevels: u64 {
        const Ban = 1 << 0;
        const Invite = 1 << 1;
        const Kick = 1 << 2;
        const Redact = 1 << 3;
        const NotifyRoom = 1 << 4;
        // -------------------------------------
        // -- Copied from TimelineEventType ----
        // -- Unused powers are commented out --
        // -------------------------------------
        // const CallAnswer = 1 << 5;
        // const CallInvite = 1 << 6;
        // const CallHangup = 1 << 7;
        // const CallCandidates = 1 << 8;
        // const CallNegotiate = 1 << 9;
        // const CallReject = 1 << 10;
        // const CallSdpStreamMetadataChanged = 1 << 11;
        // const CallSelectAnswer = 1 << 12;
        // const KeyVerificationReady = 1 << 13;
        // const KeyVerificationStart = 1 << 14;
        // const KeyVerificationCancel = 1 << 15;
        // const KeyVerificationAccept = 1 << 16;
        // const KeyVerificationKey = 1 << 17;
        // const KeyVerificationMac = 1 << 18;
        // const KeyVerificationDone = 1 << 19;
        const Location = 1 << 20;
        const Message = 1 << 21;
        // const PollStart = 1 << 22;
        // const UnstablePollStart = 1 << 23;
        // const PollResponse = 1 << 24;
        // const UnstablePollResponse = 1 << 25;
        // const PollEnd = 1 << 26;
        // const UnstablePollEnd = 1 << 27;
        // const Beacon = 1 << 28;
        const Reaction = 1 << 29;
        // const RoomEncrypted = 1 << 30;
        const RoomMessage = 1 << 31;
        const RoomRedaction = 1 << 32;
        const Sticker = 1 << 33;
        // const CallNotify = 1 << 34;
        // const PolicyRuleRoom = 1 << 35;
        // const PolicyRuleServer = 1 << 36;
        // const PolicyRuleUser = 1 << 37;
        // const RoomAliases = 1 << 38;
        // const RoomAvatar = 1 << 39;
        // const RoomCanonicalAlias = 1 << 40;
        // const RoomCreate = 1 << 41;
        // const RoomEncryption = 1 << 42;
        // const RoomGuestAccess = 1 << 43;
        // const RoomHistoryVisibility = 1 << 44;
        // const RoomJoinRules = 1 << 45;
        // const RoomMember = 1 << 46;
        // const RoomName = 1 << 47;
        const RoomPinnedEvents = 1 << 48;
        // const RoomPowerLevels = 1 << 49;
        // const RoomServerAcl = 1 << 50;
        // const RoomThirdPartyInvite = 1 << 51;
        const RoomTombstone = 1 << 52;
        // const RoomTopic = 1 << 53;
        // const SpaceChild = 1 << 54;
        // const SpaceParent = 1 << 55;
        // const BeaconInfo = 1 << 56;
        // const CallMember = 1 << 57;
        // const MemberHints = 1 << 58;
        const ModOrAdmin = 1 << 59;
        const ServicePowered = 1 << 60;
        const ServiceRepairable = 1 << 61;
    }
}
impl UserPowerLevels {
    pub fn from(power_levels: &RoomPowerLevels, user_id: &UserId) -> Self {
        let mut retval = UserPowerLevels::empty();
        let user_power = power_levels.for_user(user_id);
        retval.set(Self::ModOrAdmin, matrix_sdk::room::RoomMemberRole::suggested_role_for_power_level(user_power) != matrix_sdk::room::RoomMemberRole::User);
        retval.set(UserPowerLevels::Ban, user_power >= power_levels.ban);
        retval.set(UserPowerLevels::Invite, user_power >= power_levels.invite);
        let service = crate::home::agent_service::Access::for_levels(power_levels, user_id);
        retval.set(Self::ServicePowered, service.powered);
        retval.set(Self::ServiceRepairable, service.repairable);
        retval.set(UserPowerLevels::Kick, user_power >= power_levels.kick);
        retval.set(UserPowerLevels::Redact, user_power >= power_levels.redact);
        retval.set(UserPowerLevels::NotifyRoom, user_power >= power_levels.notifications.room);
        retval.set(UserPowerLevels::Location, user_power >= power_levels.for_message(MessageLikeEventType::Location));
        retval.set(UserPowerLevels::Message, user_power >= power_levels.for_message(MessageLikeEventType::Message));
        retval.set(UserPowerLevels::Reaction, user_power >= power_levels.for_message(MessageLikeEventType::Reaction));
        retval.set(UserPowerLevels::RoomMessage, user_power >= power_levels.for_message(MessageLikeEventType::RoomMessage));
        retval.set(UserPowerLevels::RoomRedaction, user_power >= power_levels.for_message(MessageLikeEventType::RoomRedaction));
        retval.set(UserPowerLevels::Sticker, user_power >= power_levels.for_message(MessageLikeEventType::Sticker));
        retval.set(UserPowerLevels::RoomPinnedEvents, user_power >= power_levels.for_state(StateEventType::RoomPinnedEvents));
        retval.set(UserPowerLevels::RoomTombstone, user_power >= power_levels.for_state(StateEventType::RoomTombstone));
        retval
    }

    pub async fn from_room(room: &Room, user_id: &UserId) -> Option<Self> {
        let room_power_levels = room.power_levels().await.ok()?;
        Some(UserPowerLevels::from(&room_power_levels, user_id))
    }

    pub fn assumed_until_fetched() -> Self {
        Self::all() - (Self::ServicePowered | Self::ServiceRepairable | Self::Ban | Self::Invite | Self::Kick | Self::Redact | Self::ModOrAdmin | Self::RoomTombstone)
    }

    pub fn is_mod_or_admin(self) -> bool { self.contains(Self::ModOrAdmin) }

    pub fn can_ban(self) -> bool {
        self.contains(UserPowerLevels::Ban)
    }

    pub fn can_unban(self) -> bool {
        self.can_ban() && self.can_kick()
    }

    pub(crate) fn agent_access(self) -> crate::home::agent_service::Access {
        crate::home::agent_service::Access {
            powered: self.contains(Self::ServicePowered),
            repairable: self.contains(Self::ServiceRepairable),
        }
    }

    pub fn can_invite(self) -> bool {
        self.contains(UserPowerLevels::Invite)
    }

    pub fn can_kick(self) -> bool {
        self.contains(UserPowerLevels::Kick)
    }

    pub fn can_redact(self) -> bool {
        self.contains(UserPowerLevels::Redact)
    }

    pub fn can_notify_room(self) -> bool {
        self.contains(UserPowerLevels::NotifyRoom)
    }

    pub fn can_redact_own(self) -> bool {
        self.contains(UserPowerLevels::RoomRedaction)
    }

    pub fn can_redact_others(self) -> bool {
        self.can_redact_own() && self.contains(UserPowerLevels::Redact)
    }

    pub fn can_send_location(self) -> bool {
        self.contains(UserPowerLevels::Location)
    }

    pub fn can_send_message(self) -> bool {
        self.contains(UserPowerLevels::RoomMessage)
        || self.contains(UserPowerLevels::Message)
    }

    pub fn can_send_reaction(self) -> bool {
        self.contains(UserPowerLevels::Reaction)
    }

    pub fn can_send_sticker(self) -> bool {
        self.contains(UserPowerLevels::Sticker)
    }

    #[doc(alias("unpin"))]
    pub fn can_pin(self) -> bool {
        self.contains(UserPowerLevels::RoomPinnedEvents)
    }

    pub fn can_upgrade_room(self) -> bool {
        self.contains(UserPowerLevels::RoomTombstone)
    }
}


/// Drops session state and signals the login loop to wait for re-login.
/// Keeps `REQUEST_SENDER` alive, and also the `matrix_worker_task
/// which needs to keep running to receive the next login request.
pub async fn clear_app_state(config: &LogoutConfig) -> Result<()> {
    // perform_server_logout already drained the pinned owner before the epoch
    // changed. Never resolve a second revocation target during UI cleanup.
    crate::account_session::close().await;
    let (done, ready) = tokio::sync::oneshot::channel();
    submit_async_request(MatrixRequest::ClearWorkerSession(done));
    let _ = ready.await;
    replace_client(None);
    SYNC_SERVICE.lock().unwrap().take();
    SYNC_SERVICE_ASSUMED_RUNNING.store(false, Ordering::Release);
    set_blocked_users(HashSet::default());
    ALL_JOINED_ROOMS.lock().unwrap().clear();
    OWN_DISPLAY_NAME.lock().unwrap().take();
    crate::persistence::startup_hydration::clear_runtime_cache();
    crate::persistence::message_search_index::evict_if_owner_mismatch(None);
    LOGOUT_NOTIFY.notify_one();

    let on_clear_appstate = Arc::new(Notify::new());
    Cx::post_action(LogoutAction::ClearAppState { on_clear_appstate: on_clear_appstate.clone() });

    match tokio::time::timeout(config.app_state_cleanup_timeout, on_clear_appstate.notified()).await {
        Ok(_) => {
            crate::account_session::open();
            let _ = crate::accounts::refresh();
            log!("Received signal that UI-side app state was cleaned successfully");
            Ok(())
        }
        Err(_) => Err(anyhow!("Timed out waiting for UI-side app state cleanup")),
    }
}


// Serialize admission only. No guard may survive an await. The winning flag
// remains set until that transition finishes draining the previous account.
pub(crate) static ACCOUNT_TRANSITION: std::sync::Mutex<()> = std::sync::Mutex::new(());
static ACCOUNT_CHANGING: AtomicBool = AtomicBool::new(false);
pub fn account_changing() -> bool { ACCOUNT_CHANGING.load(Ordering::Acquire) }

pub fn request_account_change(target: Option<OwnedUserId>) -> bool {
    request_account_change_inner(target, false)
}
pub(crate) fn reauthentication_origin() -> Option<String> {OAUTH_REAUTH.lock().unwrap().as_ref().map(|(origin,_)|origin.clone())}
/// Reauthorize the current OAuth identity while retaining its device/store.
pub fn request_reauthenticate() -> bool {
    let oauth=get_client().is_some_and(|c| c.oauth().full_session().is_some());
    request_account_change_inner(None, oauth)
}
fn request_account_change_inner(target: Option<OwnedUserId>, reauthenticate: bool) -> bool {
    let _transition = ACCOUNT_TRANSITION.lock().unwrap_or_else(|e| e.into_inner());
    if is_logout_in_progress() || (token_expired() && get_client().is_some()) || target.as_ref().is_some_and(|id| current_user_id().as_ref() == Some(id)) { return false; }
    // The experimental TSP wallet service still has process-wide identity state.
    // Refuse a switch until that independent service gains an account boundary.
    if cfg!(feature = "tsp") {
        enqueue_popup_notification("Account switching is unavailable in builds with experimental TSP wallets.", PopupKind::Error, None);
        return false;
    }
    if REQUEST_SENDER.lock().unwrap().is_none() { return false; }
    if ACCOUNT_CHANGING.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() { return false; }
    crate::login::homeserver::cancel_pending_mobile_oauth();
    #[cfg(target_os = "ios")]
    cancel_active_sso_auth_session();
    if reauthenticate {
        let Some(client)=get_client().filter(|c| c.oauth().full_session().is_some()) else { ACCOUNT_CHANGING.store(false, Ordering::Release);return false; };
        let Some(user)=client.user_id() else { ACCOUNT_CHANGING.store(false, Ordering::Release);return false; };
        *OAUTH_REAUTH.lock().unwrap()=Some((client.homeserver().to_string(),user.to_owned()));
        crate::hagency::backend::Service::retire_current();
        submit_async_request(MatrixRequest::Reauthenticate);
    } else {
        crate::hagency::backend::Service::retire_current();
        submit_async_request(MatrixRequest::ChangeAccount(target));
    }
    true
}

async fn change_account_ui() -> Result<()> {
    let _ = replace_client(None);
    SYNC_SERVICE.lock().unwrap().take();
    SYNC_SERVICE_ASSUMED_RUNNING.store(false, Ordering::Release);
    set_blocked_users(HashSet::default());
    ALL_JOINED_ROOMS.lock().unwrap().clear();
    OWN_DISPLAY_NAME.lock().unwrap().take();
    crate::persistence::startup_hydration::clear_runtime_cache();
    crate::persistence::message_search_index::evict_if_owner_mismatch(None);
    let on_clear_appstate = Arc::new(Notify::new());
    Cx::post_action(LogoutAction::ClearAppState { on_clear_appstate: on_clear_appstate.clone() });
    tokio::time::timeout(Duration::from_secs(15), on_clear_appstate.notified()).await
        .map_err(|_| anyhow!("Timed out clearing the previous account. Please restart Rinx."))?;
    Cx::post_action(crate::home::navigation_tab_bar::NavigationBarAction::CloseSettings);
    Ok(())
}

/// Test-only SDK installation without owner, daemon or synchronization startup.
#[cfg(test)]
pub(crate) fn install_crypto_test_client(client: Option<Client>) {
    CLIENT.replace(client, || {});
}

/// Isolated Matrix link tests install no sync service, owner or daemon.
#[cfg(test)]
pub(crate) fn install_link_test_client(client: Option<Client>) {
    CLIENT.replace(client, || {});
}

/// Direct media transport must reproduce the SDK's terminal-session notification.
pub(crate) fn notify_invalid_matrix_session(client: &matrix_sdk::Client, epoch: u64, soft_logout: bool) -> bool {
    let Some(session) = crate::matrix_context::SessionPin::capture(client) else { return false; };
    if epoch != session.epoch() || !mark_token_expired(&session) { return false; }
    let msg = if soft_logout { "Your login session has expired.\n\nPlease log in again." }
        else { "Your login token is no longer valid.\n\nPlease log in again." };
    Cx::post_action(LoginAction::LoginFailure(msg.into()));
    true
}

include!("timeline_retention.rs");

#[cfg(test)]
mod composer_send_tests;

#[cfg(test)]
mod room_restore_tests;

#[cfg(test)]
mod send_again_tests;

#[cfg(test)]
mod cross_signing_bootstrap_tests;

#[cfg(test)]
mod wave3_sync_tests {
    use super::*;
    use matrix_sdk::ruma::{
        MilliSecondsSinceUnixEpoch, UInt, api::Direction, owned_event_id, owned_room_id,
        owned_user_id, presence::PresenceState,
    };
    use serde_json::json;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{body_json, method, path_regex, query_param},
    };

    #[test]
    fn delta_range_tracker_bounds_push_front_set_insert_remove_and_reset() {
        // Pure back-pagination: 50 PushFronts on a 2000-item timeline scans only 0..50.
        let mut d = DeltaRangeTracker::default();
        for _ in 0..50 {
            d.note_push_front();
        }
        assert_eq!(d.scan_range(2050), 0..50);

        // Single Set near top of a 2000-item timeline scans strictly 3..4 (1 item).
        let mut d = DeltaRangeTracker::default();
        d.note_set(3);
        assert_eq!(d.scan_range(2000), 3..4);

        // Set at 3 followed by PushFront shifts the modified item to 4 and covers 0..5.
        d.note_push_front();
        assert_eq!(d.scan_range(2001), 0..5);

        // Append 4 items at tail of 2000-item timeline scans 2000..2004.
        let mut d = DeltaRangeTracker::default();
        d.note_append(2000, 2004);
        assert_eq!(d.scan_range(2004), 2000..2004);

        // Insert at 7 scans only 7..8; subsequent Remove at 2 shifts it to 6..7.
        let mut d = DeltaRangeTracker::default();
        d.note_insert(7);
        assert_eq!(d.scan_range(2000), 7..8);
        d.note_remove(2);
        assert_eq!(d.scan_range(1999), 6..7);

        // Pure Remove leaves scan range empty (removals handled via removed_event_ids).
        let mut d = DeltaRangeTracker::default();
        d.note_remove(10);
        assert_eq!(d.scan_range(1999), 0..0);

        // Full rescan on Reset / Clear covers 0..len.
        let mut d = DeltaRangeTracker::default();
        d.note_set(5);
        d.note_full_rescan();
        assert_eq!(d.scan_range(150), 0..150);
    }

    #[test]
    fn timeline_event_id_tracker_tracks_additions_duplicates_and_removals() {
        let mut tracker = TimelineEventIdTracker::default();
        let mut removed = Vec::new();
        tracker.add_id("$a");
        tracker.add_id("$b");
        tracker.add_id("$a");
        assert_eq!(tracker.count("$a"), 2);
        assert_eq!(tracker.count("$b"), 1);

        // Removing one duplicate keeps `$a` present and does not mark it removed.
        tracker.remove_id("$a", &mut removed);
        assert_eq!(tracker.count("$a"), 1);
        assert!(removed.is_empty());

        // Removing last copy marks it removed.
        tracker.remove_id("$a", &mut removed);
        assert!(!tracker.contains("$a"));
        assert_eq!(removed, vec!["$a".to_owned()]);

        // Re-adding in the same batch restores presence so caller filters it out.
        tracker.add_id("$a");
        assert!(tracker.contains("$a"));
        assert_eq!(tracker.count("$a"), 1);
    }

    #[test]
    fn closest_event_for_timestamp_binary_searches_backward_and_forward() {
        let events = vec![
            (owned_event_id!("$e300"), 300),
            (owned_event_id!("$e100"), 100),
            (owned_event_id!("$e200"), 200),
        ];
        // Backward: latest <= ts.
        let (id, ts) = closest_event_for_timestamp(events.clone(), 250, Direction::Backward).unwrap();
        assert_eq!(id.as_str(), "$e200");
        assert_eq!(u64::from(ts.get()), 200);
        // Exact match.
        let (id, _) = closest_event_for_timestamp(events.clone(), 200, Direction::Backward).unwrap();
        assert_eq!(id.as_str(), "$e200");
        // Before earliest -> clamps to earliest.
        let (id, _) = closest_event_for_timestamp(events.clone(), 50, Direction::Backward).unwrap();
        assert_eq!(id.as_str(), "$e100");
        // Forward: earliest >= ts.
        let (id, ts) = closest_event_for_timestamp(events.clone(), 150, Direction::Forward).unwrap();
        assert_eq!(id.as_str(), "$e200");
        assert_eq!(u64::from(ts.get()), 200);
        // After latest -> clamps to latest.
        let (id, _) = closest_event_for_timestamp(events, 999, Direction::Forward).unwrap();
        assert_eq!(id.as_str(), "$e300");
        assert!(closest_event_for_timestamp(Vec::new(), 100, Direction::Backward).is_none());
    }

    #[tokio::test]
    async fn msc3030_jump_to_timestamp_uses_server_endpoint_and_falls_back_locally() {
        let server = MockServer::start().await;
        let room_ok = owned_room_id!("!msc3030_ok:example.org");
        let room_fb = owned_room_id!("!msc3030_fb:example.org");

        // 1. Server implements MSC3030 `/timestamp_to_event`.
        Mock::given(method("GET"))
            .and(path_regex(".*/rooms/.*msc3030_ok.*timestamp_to_event$"))
            .and(query_param("ts", "1700000500000"))
            .and(query_param("dir", "b"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "event_id": "$server_hit",
                "origin_server_ts": 1700000499000u64
            })))
            .mount(&server)
            .await;

        // 2. Server returns 404 M_UNRECOGNIZED on room_fb -> fallback to local EventCache.
        Mock::given(method("GET"))
            .and(path_regex(".*/rooms/.*msc3030_fb.*timestamp_to_event$"))
            .respond_with(ResponseTemplate::new(404).set_body_json(json!({
                "errcode": "M_UNRECOGNIZED",
                "error": "Unrecognized request"
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path_regex(".*/sync"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "next_batch": "s1",
                "rooms": {
                    "join": {
                        "!msc3030_fb:example.org": {
                            "state": {
                                "events": [
                                    {"type":"m.room.create","state_key":"","event_id":"$c1","sender":"@alice:example.org","origin_server_ts":1,"content":{"creator":"@alice:example.org","room_version":"10"}},
                                    {"type":"m.room.member","state_key":"@alice:example.org","event_id":"$j1","sender":"@alice:example.org","origin_server_ts":2,"content":{"membership":"join"}}
                                ]
                            },
                            "timeline": {
                                "limited": false,
                                "prev_batch": "p1",
                                "events": [
                                    {"type":"m.room.message","event_id":"$early","sender":"@alice:example.org","origin_server_ts":1000,"content":{"msgtype":"m.text","body":"early"}},
                                    {"type":"m.room.message","event_id":"$mid","sender":"@alice:example.org","origin_server_ts":2000,"content":{"msgtype":"m.text","body":"mid"}},
                                    {"type":"m.room.message","event_id":"$late","sender":"@alice:example.org","origin_server_ts":3000,"content":{"msgtype":"m.text","body":"late"}}
                                ]
                            }
                        }
                    }
                }
            })))
            .mount(&server)
            .await;

        let client = Client::builder()
            .homeserver_url(server.uri())
            .with_event_cache(true)
            .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11])
            .build()
            .await
            .unwrap();
        client
            .matrix_auth()
            .restore_session(
                serde_json::from_value(json!({
                    "access_token": "tok",
                    "user_id": "@alice:example.org",
                    "device_id": "DEV1"
                }))
                .unwrap(),
                Default::default(),
            )
            .await
            .unwrap();
        client
            .sync_once(matrix_sdk::config::SyncSettings::default().timeout(Duration::ZERO))
            .await
            .unwrap();

        let (hit_id, hit_ts) = resolve_event_by_timestamp(
            &client,
            &room_ok,
            MilliSecondsSinceUnixEpoch(UInt::new_saturating(1700000500000)),
            Direction::Backward,
        )
        .await
        .unwrap();
        assert_eq!(hit_id.as_str(), "$server_hit");
        assert_eq!(u64::from(hit_ts.get()), 1700000499000);

        let (fb_back_id, fb_back_ts) = resolve_event_by_timestamp(
            &client,
            &room_fb,
            MilliSecondsSinceUnixEpoch(UInt::new_saturating(2500)),
            Direction::Backward,
        )
        .await
        .unwrap();
        assert_eq!(fb_back_id.as_str(), "$mid");
        assert_eq!(u64::from(fb_back_ts.get()), 2000);

        let (fb_fwd_id, fb_fwd_ts) = resolve_event_by_timestamp(
            &client,
            &room_fb,
            MilliSecondsSinceUnixEpoch(UInt::new_saturating(2500)),
            Direction::Forward,
        )
        .await
        .unwrap();
        assert_eq!(fb_fwd_id.as_str(), "$late");
        assert_eq!(u64::from(fb_fwd_ts.get()), 3000);
    }

    #[tokio::test]
    async fn matrix_presence_set_and_get_hit_standard_v3_endpoints() {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path_regex(".*/presence/.*alice.*/status$"))
            .and(body_json(json!({
                "presence": "unavailable",
                "status_msg": "In deep focus"
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path_regex(".*/presence/.*bob.*/status$"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "presence": "online",
                "currently_active": true,
                "last_active_ago": 1500,
                "status_msg": "Available"
            })))
            .mount(&server)
            .await;

        let client = Client::builder()
            .homeserver_url(server.uri())
            .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11])
            .build()
            .await
            .unwrap();
        client
            .matrix_auth()
            .restore_session(
                serde_json::from_value(json!({
                    "access_token": "tok",
                    "user_id": "@alice:example.org",
                    "device_id": "DEV2"
                }))
                .unwrap(),
                Default::default(),
            )
            .await
            .unwrap();

        let set_action = send_set_presence(
            &client,
            PresenceState::Unavailable,
            Some("In deep focus".to_owned()),
        )
        .await;
        assert_eq!(
            set_action,
            PresenceAction::Updated {
                presence: PresenceState::Unavailable,
                status_msg: Some("In deep focus".to_owned()),
            }
        );

        let bob = owned_user_id!("@bob:example.org");
        let get_action = send_get_presence(&client, bob.clone()).await;
        assert_eq!(
            get_action,
            PresenceAction::Fetched {
                user_id: bob,
                presence: PresenceState::Online,
                status_msg: Some("Available".to_owned()),
                currently_active: Some(true),
                last_active_ago: Some(Duration::from_millis(1500)),
            }
        );
    }
}
