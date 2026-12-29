//! Reopen targets for the reader, stored separately for each signed-in account.
//! Documents are fetched again through Matrix; their plaintext is not saved here.
use std::{
    io::{Read, Write},
    path::Path,
};
use ruma::{OwnedEventId, OwnedRoomId, UserId};
use serde::{Deserialize, Serialize};
use super::attachment_download::DownloadableAttachment;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ReaderTab {
    Web {
        url: String,
    },
    Article {
        room: OwnedRoomId,
        event: OwnedEventId,
    },
    Markdown {
        attachment: DownloadableAttachment,
    },
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ReaderSession {
    pub tabs: Vec<ReaderTab>,
    pub active: usize,
}

pub(crate) fn http_url(raw: &str) -> Option<url::Url> {
    if raw.chars().any(char::is_control) || raw.trim() != raw {
        return None;
    }
    let (scheme, rest) = raw.split_once("://")?;
    if !(scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
        || rest.is_empty() || rest.starts_with(['/', '?', '#', '\\'])
    {
        return None;
    }
    let url = url::Url::parse(raw).ok()?;
    url.host_str()?;
    Some(url)
}

impl ReaderTab {
    fn persistable(&self) -> bool {
        match self {
            Self::Web { url } => http_url(url).is_some_and(|url| {
                // Archive query parameters are bearer credentials. Avoid
                // relying on the current spelling of a particular parameter.
                let path = url.path().to_ascii_lowercase();
                let archive = path.contains("/msg/") || path.ends_with("/msg");
                !(archive && (url.query().is_some() || url.fragment().is_some()))
                    && url.password().is_none()
            }),
            Self::Markdown { attachment } => matches!(
                attachment.media_source, ruma::events::room::MediaSource::Plain(_)
            ),
            Self::Article { .. } => true,
        }
    }
}

impl ReaderSession {
    /// Prefer the closest preceding retained tab if the selection was private.
    pub(super) fn filtered(&self, limit: usize) -> Self {
        let mut result = Self::default();
        if limit == 0 { return result; }
        let start = self.active.min(self.tabs.len().saturating_sub(1))
            .saturating_add(1).saturating_sub(limit);
        for (index, tab) in self.tabs.iter().enumerate().skip(start)
            .filter(|(_, tab)| tab.persistable()).take(limit)
        {
            if index <= self.active {
                result.active = result.tabs.len();
            }
            result.tabs.push(tab.clone());
        }
        result
    }

    pub fn load(user: &UserId) -> anyhow::Result<Self> {
        Self::load_from(&crate::persistence::persistent_state_dir(user).join("reader_tabs.json"))
    }

    pub fn save(&self, user: &UserId) -> anyhow::Result<()> {
        self.save_to(&crate::persistence::persistent_state_dir(user).join("reader_tabs.json"))
    }

    pub fn load_from(path: &Path) -> anyhow::Result<Self> {
        let file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.into()),
        };
        let mut bytes = Vec::new();
        file.take(4 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
        anyhow::ensure!(
            bytes.len() <= 4 * 1024 * 1024,
            "Reader session exceeds its size limit"
        );
        let session: Self = serde_json::from_slice(&bytes)?;
        let clean = session.filtered(usize::MAX);
        if clean.tabs.len() != session.tabs.len() || clean.active != session.active {
            clean.save_to(path)?;
        }
        Ok(clean)
    }

    pub fn save_to(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let temporary = path.with_extension("json.tmp");
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        serde_json::to_writer(&mut file, &self.filtered(usize::MAX))?;
        file.flush()?;
        std::fs::rename(temporary, path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::attachment_download::DownloadKind;

    #[test]
    fn private_targets_are_skipped_on_save_and_scrubbed_on_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("reader_tabs.json");
        let encrypted = serde_json::from_value(serde_json::json!({
            "file": {
                "url":"mxc://example.org/private", "iv":"YVhaelpXTnlaWFFhWFp6Wg",
                "key":{"kty":"oct","key_ops":["encrypt","decrypt"],"alg":"A256CTR",
                       "k":"YzJWamNtVjBjMlZqY21WMGMyVmpjbVYwYzJWamNtVjA","ext":true},
                "hashes":{"sha256":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}, "v":"v2"
            }
        })).unwrap();
        let session = ReaderSession { active: 3, tabs: vec![
            ReaderTab::Web { url:"https://example.org/a".into() },
            ReaderTab::Markdown { attachment:DownloadableAttachment {
                media_source: encrypted, filename:"private.md".into(), size:None, kind:DownloadKind::Markdown,
            }},
            ReaderTab::Web { url:"https://example.org/msg/id?view=secret".into() },
            ReaderTab::Web { url:"https://example.org/b".into() },
        ]};
        for legacy in [false, true] {
            if legacy {
                std::fs::write(&path, serde_json::to_vec(&session).unwrap()).unwrap();
            } else {
                session.save_to(&path).unwrap();
                let saved: ReaderSession = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
                assert_eq!((saved.tabs.len(), saved.active), (2, 1));
            }
            let loaded = ReaderSession::load_from(&path).unwrap();
            assert_eq!((loaded.tabs.len(), loaded.active), (2, 1));
            let raw = std::fs::read_to_string(&path).unwrap();
            assert!(!raw.contains("secret") && !raw.contains("YzJWamNtVjBjMlZqY21WMGMyVmpjbVYwYzJWamNtVjA") && !raw.contains("YVhaelpXTnlaWFFhWFp6Wg"));
        }
        let mut private = session;
        private.active = 2;
        assert_eq!(private.filtered(20).active, 0);
    }

    #[test]
    fn round_trip_keeps_mixed_tab_order_and_selection_without_document_body() {
        let session = ReaderSession {
            active: 1,
            tabs: vec![
                ReaderTab::Web {
                    url: "https://example.org/article".into(),
                },
                ReaderTab::Markdown {
                    attachment: DownloadableAttachment {
                        media_source: ruma::events::room::MediaSource::Plain(
                            "mxc://example.org/notes".into(),
                        ),
                        filename: "notes.md".into(),
                        size: Some(123),
                        kind: DownloadKind::Markdown,
                    },
                },
                ReaderTab::Article {
                    room: "!room:example.org".try_into().unwrap(),
                    event: "$article".try_into().unwrap(),
                },
            ],
        };
        let path = std::env::temp_dir().join(format!(
            "rinx-reader-test-{}-{}.json",
            std::process::id(),
            makepad_widgets::LiveId::unique().0
        ));
        session.save_to(&path).unwrap();
        let restored = ReaderSession::load_from(&path).unwrap();
        assert_eq!(restored.active, 1);
        assert_eq!(
            serde_json::to_value(&restored).unwrap(),
            serde_json::to_value(&session).unwrap()
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        // Explicitly closing the reader replaces, rather than merges, its saved tabs.
        ReaderSession::default().save_to(&path).unwrap();
        assert!(ReaderSession::load_from(&path).unwrap().tabs.is_empty());
        std::fs::remove_file(path).unwrap();
    }
}
