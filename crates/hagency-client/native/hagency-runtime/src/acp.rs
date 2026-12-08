//! Complete Agent Client Protocol (ACP) v1 stdio JSON-RPC 2.0 foundation.
//!
//! Implements the full ACP v1 specification (protocolVersion = 1):
//! - Agent methods: `initialize`, `authenticate`, `logout`, `session/new`,
//!   `session/load`, `session/resume`, `session/list`, `session/close`,
//!   `session/delete`, `session/fork`, `session/set_mode`, `session/set_model`,
//!   `session/set_config_option`, `session/prompt`, `session/cancel`.
//! - Client methods: `session/request_permission`, `session/update` (all 19
//!   update kinds), `fs/read_text_file`, `fs/write_text_file`,
//!   `terminal/create`, `terminal/output`, `terminal/wait_for_exit`,
//!   `terminal/kill`, `terminal/release`, `elicitation/create`,
//!   `elicitation/complete`.
//! - Protocol methods: bidirectional `$/cancel_request` with `-32800`.
//!
//! This layer is pure protocol & bounded IO; it grants no Hagency execution or
//! approval authority on its own.
pub mod elicitation;
pub mod fs;
pub mod schema;
pub mod session;
pub mod terminal;
#[cfg(test)]
mod tests;

pub const PROTOCOL_VERSION: u16 = 1;
/// Bounded JSON-RPC NDJSON frame limit (4 MiB — accommodates image/diff payloads).
pub const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;
/// Bounded single-frame text cap for host summaries.
pub const MAX_TEXT_BYTES: usize = 256 * 1024;
/// Partial line timeout before aborting a wedged stream.
pub const PARTIAL_FRAME_MS: u64 = 10_000;

/// Official ACP v1 JSON-RPC method names (`schema/v1/meta.json` + unstable).
pub mod methods {
    // Agent methods (Client -> Agent)
    pub const INITIALIZE: &str = "initialize";
    pub const AUTHENTICATE: &str = "authenticate";
    pub const LOGOUT: &str = "logout";
    pub const SESSION_NEW: &str = "session/new";
    pub const SESSION_LOAD: &str = "session/load";
    pub const SESSION_RESUME: &str = "session/resume";
    pub const SESSION_LIST: &str = "session/list";
    pub const SESSION_CLOSE: &str = "session/close";
    pub const SESSION_DELETE: &str = "session/delete";
    pub const SESSION_FORK: &str = "session/fork";
    pub const SESSION_SET_MODE: &str = "session/set_mode";
    pub const SESSION_SET_MODEL: &str = "session/set_model";
    pub const SESSION_SET_CONFIG_OPTION: &str = "session/set_config_option";
    pub const SESSION_PROMPT: &str = "session/prompt";
    pub const SESSION_CANCEL: &str = "session/cancel";

    // Client methods (Agent -> Client)
    pub const SESSION_REQUEST_PERMISSION: &str = "session/request_permission";
    pub const SESSION_UPDATE: &str = "session/update";
    pub const FS_READ_TEXT_FILE: &str = "fs/read_text_file";
    pub const FS_WRITE_TEXT_FILE: &str = "fs/write_text_file";
    pub const TERMINAL_CREATE: &str = "terminal/create";
    pub const TERMINAL_OUTPUT: &str = "terminal/output";
    pub const TERMINAL_WAIT_FOR_EXIT: &str = "terminal/wait_for_exit";
    pub const TERMINAL_KILL: &str = "terminal/kill";
    pub const TERMINAL_RELEASE: &str = "terminal/release";
    pub const ELICITATION_CREATE: &str = "elicitation/create";
    pub const ELICITATION_COMPLETE: &str = "elicitation/complete";

    // Bidirectional protocol methods
    pub const CANCEL_REQUEST: &str = "$/cancel_request";
}

/// Official ACP v1 JSON-RPC 2.0 error codes (`schema/v1/schema.json`).
pub mod error_code {
    pub const PARSE_ERROR: i64 = -32700;
    pub const INVALID_REQUEST: i64 = -32600;
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
    pub const INTERNAL_ERROR: i64 = -32603;
    pub const REQUEST_CANCELLED: i64 = -32800;
    pub const AUTHENTICATION_REQUIRED: i64 = -32000;
    pub const RESOURCE_NOT_FOUND: i64 = -32002;
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("ACP stream is closed")]
    Closed,
    #[error("invalid ACP JSON-RPC envelope")]
    Envelope,
    #[error("unsupported ACP protocol version or capability")]
    Unsupported,
    #[error("ACP frame capacity exceeded")]
    Capacity,
    #[error("ACP operation timed out")]
    Timeout,
    #[error("ACP stream ended with an incomplete frame")]
    UnexpectedEof,
    #[error("invalid ACP host state")]
    State,
    #[error("invalid ACP host input")]
    Input,
    #[error("ACP operation was cancelled")]
    Cancelled,
    #[error("ACP agent authentication required")]
    AuthenticationRequired,
    #[error("ACP resource or session not found")]
    ResourceNotFound,
    #[error("ACP RPC error ({code}): {message}")]
    Rpc { code: i64, message: String },
    #[error("ACP IO failure: {0}")]
    Io(std::io::ErrorKind),
}

impl From<crate::json::Error> for Error {
    fn from(error: crate::json::Error) -> Self {
        match error {
            crate::json::Error::Envelope => Self::Envelope,
            crate::json::Error::Capacity => Self::Capacity,
        }
    }
}

impl Error {
    pub fn from_rpc(code: i64, message: impl Into<String>) -> Self {
        match code {
            error_code::AUTHENTICATION_REQUIRED => Self::AuthenticationRequired,
            error_code::RESOURCE_NOT_FOUND => Self::ResourceNotFound,
            error_code::REQUEST_CANCELLED => Self::Cancelled,
            _ => Self::Rpc {
                code,
                message: truncate_error(message.into()),
            },
        }
    }
}

fn truncate_error(mut message: String) -> String {
    const MAX: usize = 512;
    if message.len() > MAX {
        let mut end = MAX;
        while end > 0 && !message.is_char_boundary(end) {
            end -= 1;
        }
        message.truncate(end);
    }
    message
}
