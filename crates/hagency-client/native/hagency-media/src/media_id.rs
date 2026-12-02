//! Bounded Matrix media repository identifier (`mxc://server/media`).
//! Repository path only, not an HTTP URL or evidence of an authenticated event.

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[error("invalid bounded Matrix media identifier")]
pub struct MediaIdError;

/// Repository path only, not an HTTP URL or evidence of an authenticated event.
/// No Debug/Deserialize or setters; callers retain the original host input.
pub struct MediaId {
    server: String,
    media: String,
}

impl MediaId {
    /// Bounded repository identity only; never an HTTP destination or event proof.
    pub fn to_mxc(&self) -> String {
        format!("mxc://{}/{}", self.server, self.media)
    }

    pub fn new(mxc: &str) -> Result<Self, MediaIdError> {
        if mxc.len() > 517 || !mxc.is_ascii() {
            return Err(MediaIdError);
        }
        let (server, media) = mxc
            .strip_prefix("mxc://")
            .and_then(|s| s.split_once('/'))
            .ok_or(MediaIdError)?;
        if server.is_empty()
            || server.len() > 255
            || matches!(server, "." | "..")
            || server
                .bytes()
                .any(|b| b <= 32 || matches!(b, b'%' | b'/' | b'\\' | b'?' | b'#' | b'@'))
            || media.is_empty()
            || media.len() > 255
            || !media
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(MediaIdError);
        }
        ruma_common::ServerName::parse(server).map_err(|_| MediaIdError)?;
        // Validate components directly: pinned ruma's MxcUri validator allows
        // an empty media ID and stores the slash offset in a u8. Do not let a
        // long server trigger its narrowing cast/NonZeroU8 unwrap.
        Ok(Self {
            server: server.into(),
            media: media.into(),
        })
    }
}
