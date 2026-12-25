//! Shared Android Keystore and OHOS HUKS envelope and private file format.
use super::{Error, MAX_NATIVE_BYTES};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    path::Path,
};

pub(super) const BLOB_VERSION: u8 = 1;
pub(super) const GCM_IV_LEN: usize = 12;
pub(super) const GCM_TAG_LEN: usize = 16;
const HEADER_LEN: usize = 2;
pub(super) const MIN_BLOB_BYTES: usize = HEADER_LEN + GCM_IV_LEN + GCM_TAG_LEN;
pub(super) const MAX_BLOB_BYTES: usize = HEADER_LEN + GCM_IV_LEN + MAX_NATIVE_BYTES + GCM_TAG_LEN;

pub(super) fn entry_file_name(entry_name: &str) -> Result<String, Error> {
    if entry_name.is_empty() {
        return Err(Error::Invalid);
    }
    let digest = Sha256::digest(entry_name.as_bytes());
    Ok(format!("{}.bin", super::super::hex(&digest)))
}

/// Encodes `[version(1B = 1) || iv_len(1B = 12) || iv(12B) || ciphertext_with_tag]`.
pub(super) fn encode_sealed_blob(iv: &[u8], ciphertext_with_tag: &[u8]) -> Result<Vec<u8>, Error> {
    if iv.len() != GCM_IV_LEN
        || ciphertext_with_tag.len() < GCM_TAG_LEN
        || ciphertext_with_tag.len() > MAX_NATIVE_BYTES + GCM_TAG_LEN
    {
        return Err(Error::Integrity);
    }
    let iv_len = u8::try_from(iv.len()).map_err(|_| Error::Integrity)?;
    let mut out = Vec::with_capacity(HEADER_LEN + iv.len() + ciphertext_with_tag.len());
    out.push(BLOB_VERSION);
    out.push(iv_len);
    out.extend_from_slice(iv);
    out.extend_from_slice(ciphertext_with_tag);
    Ok(out)
}

/// Decodes and validates `[version(1B = 1) || iv_len(1B = 12) || iv(12B) || ciphertext_with_tag]`.
pub(super) fn decode_sealed_blob(blob: &[u8]) -> Result<(&[u8], &[u8]), Error> {
    if blob.len() < MIN_BLOB_BYTES || blob.len() > MAX_BLOB_BYTES {
        return Err(Error::Integrity);
    }
    if blob[0] != BLOB_VERSION {
        return Err(Error::Integrity);
    }
    let iv_len = usize::from(blob[1]);
    if iv_len != GCM_IV_LEN {
        return Err(Error::Integrity);
    }
    let ct_offset = HEADER_LEN + iv_len;
    let ciphertext_with_tag = &blob[ct_offset..];
    if ciphertext_with_tag.len() < GCM_TAG_LEN
        || ciphertext_with_tag.len() > MAX_NATIVE_BYTES + GCM_TAG_LEN
    {
        return Err(Error::Integrity);
    }
    Ok((&blob[HEADER_LEN..ct_offset], ciphertext_with_tag))
}

fn classify_io_write_error(error: std::io::Error) -> Error {
    if error.kind() == std::io::ErrorKind::StorageFull
        || matches!(error.raw_os_error(), Some(28 | 122))
    {
        return Error::WriteResourcesExhausted;
    }
    if error.kind() == std::io::ErrorKind::PermissionDenied {
        return Error::Denied;
    }
    Error::Storage
}

fn classify_private_error(error: crate::Error) -> Error {
    match error {
        crate::Error::Private => Error::Integrity,
        crate::Error::PlatformUnavailable => Error::Unavailable,
        crate::Error::Io(io_err) if io_err.kind() == std::io::ErrorKind::NotFound => Error::Missing,
        crate::Error::Io(io_err) if io_err.kind() == std::io::ErrorKind::PermissionDenied => {
            Error::Denied
        }
        _ => Error::Storage,
    }
}

pub(super) fn classify_private_write_error(error: crate::Error) -> Error {
    match error {
        crate::Error::Io(io_err) => classify_io_write_error(io_err),
        other => classify_private_error(other),
    }
}

pub(super) fn write_sealed_file(
    vault_dir: &Path,
    file_name: &str,
    blob: &[u8],
) -> Result<(), Error> {
    if blob.len() < MIN_BLOB_BYTES || blob.len() > MAX_BLOB_BYTES {
        return Err(Error::Integrity);
    }
    crate::private::directory(vault_dir).map_err(classify_private_write_error)?;
    let target = vault_dir.join(file_name);
    let mut nonce = [0u8; 8];
    getrandom::fill(&mut nonce).map_err(|_| Error::Randomness)?;
    let temp_path = vault_dir.join(format!(".{}.tmp", super::super::hex(&nonce)));

    let stage_result = (|| -> Result<(), Error> {
        let mut file =
            crate::private::open(&temp_path, true).map_err(classify_private_write_error)?;
        file.write_all(blob).map_err(classify_io_write_error)?;
        file.sync_all().map_err(classify_io_write_error)?;
        drop(file);
        std::fs::rename(&temp_path, &target).map_err(classify_io_write_error)?;
        Ok(())
    })();
    if let Err(err) = stage_result {
        let _ = std::fs::remove_file(&temp_path);
        return Err(err);
    }

    let verified = crate::private::open(&target, false).map_err(classify_private_error)?;
    drop(verified);
    #[cfg(unix)]
    {
        std::fs::File::open(vault_dir)
            .and_then(|dir| dir.sync_all())
            .map_err(classify_io_write_error)?;
    }
    Ok(())
}

pub(super) fn read_sealed_file(vault_dir: &Path, file_name: &str) -> Result<Vec<u8>, Error> {
    match std::fs::symlink_metadata(vault_dir) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Err(Error::Missing),
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            return Err(Error::Denied);
        }
        Err(_) => return Err(Error::Storage),
        Ok(_) => crate::private::directory(vault_dir).map_err(classify_private_error)?,
    }

    let path = vault_dir.join(file_name);
    match std::fs::symlink_metadata(&path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Err(Error::Missing),
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            return Err(Error::Denied);
        }
        Err(_) => return Err(Error::Storage),
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_file() => {
            return Err(Error::Integrity);
        }
        Ok(_) => {}
    }

    let file = crate::private::open(&path, false).map_err(classify_private_error)?;
    let mut bytes = Vec::new();
    file.take(MAX_BLOB_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Storage)?;
    if bytes.len() < MIN_BLOB_BYTES || bytes.len() > MAX_BLOB_BYTES {
        return Err(Error::Integrity);
    }
    Ok(bytes)
}

pub(super) fn remove_sealed_file(vault_dir: &Path, file_name: &str) -> Result<(), Error> {
    match std::fs::symlink_metadata(vault_dir) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Err(Error::Missing),
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            return Err(Error::Denied);
        }
        Err(_) => return Err(Error::Storage),
        Ok(_) => crate::private::directory(vault_dir).map_err(classify_private_error)?,
    }

    let path = vault_dir.join(file_name);
    match std::fs::symlink_metadata(&path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Err(Error::Missing),
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            return Err(Error::Denied);
        }
        Err(_) => return Err(Error::Storage),
        Ok(meta) if meta.is_dir() => return Err(Error::Integrity),
        Ok(_) => {}
    }

    match std::fs::remove_file(&path) {
        Ok(()) => {
            #[cfg(unix)]
            if let Ok(dir) = std::fs::File::open(vault_dir) {
                let _ = dir.sync_all();
            }
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Err(Error::Missing),
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => Err(Error::Denied),
        Err(_) => Err(Error::Storage),
    }
}
