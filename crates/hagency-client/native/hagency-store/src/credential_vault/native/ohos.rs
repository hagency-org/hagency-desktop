//! HarmonyOS NEXT. Only HUKS uses the app's persistent AES key. Files contain
//! versioned GCM envelopes bound to the complete, validated SecretRef.
use super::{Error, MAX_NATIVE_BYTES, SecretRef, sealed::*};
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

#[cfg(target_env = "ohos")]
#[allow(unsafe_code)]
mod ffi;
#[cfg(test)]
mod tests;

// native_huks_type.h (API 9). The upper nibble specifies the union member.
const UINT: u32 = 2 << 28;
const BYTES: u32 = 5 << 28;
const ALGORITHM: u32 = UINT | 1;
const PURPOSE: u32 = UINT | 2;
const KEY_SIZE: u32 = UINT | 3;
const PADDING: u32 = UINT | 5;
const BLOCK_MODE: u32 = UINT | 6;
const ASSOCIATED_DATA: u32 = BYTES | 8;
const NONCE: u32 = BYTES | 9;
const AE_TAG: u32 = BYTES | 10009;
const ENCRYPT: u32 = 1;
const DECRYPT: u32 = 2;
const ALG_AES: u32 = 20;
const MODE_GCM: u32 = 32;
const PADDING_NONE: u32 = 0;
const ITEM_NOT_EXIST: i32 = 12000011;

#[derive(Debug, PartialEq)]
enum Param<'a> {
    Uint(u32, u32),
    Bytes(u32, &'a [u8]),
}

fn aes_params(purpose: u32) -> [Param<'static>; 5] {
    [
        Param::Uint(ALGORITHM, ALG_AES),
        Param::Uint(KEY_SIZE, 256),
        Param::Uint(PURPOSE, purpose),
        Param::Uint(PADDING, PADDING_NONE),
        Param::Uint(BLOCK_MODE, MODE_GCM),
    ]
}

fn session_params<'a>(nonce: &'a [u8], aad: &'a [u8], tag: Option<&'a [u8]>) -> Vec<Param<'a>> {
    let mut params = Vec::from(aes_params(if tag.is_some() { DECRYPT } else { ENCRYPT }));
    params.push(Param::Bytes(NONCE, nonce));
    params.push(Param::Bytes(ASSOCIATED_DATA, aad));
    if let Some(tag) = tag {
        params.push(Param::Bytes(AE_TAG, tag));
    }
    params
}

// A missing envelope is Missing. An existing envelope whose master key
// disappeared cannot be authenticated. Never generate a key on this path.
fn status(code: i32, decrypt: bool) -> Result<(), Error> {
    match code {
        0 => Ok(()),
        201 | 12000008 => Err(Error::Denied),
        12000006 | ITEM_NOT_EXIST if decrypt => Err(Error::Integrity),
        12000007 => Err(Error::Integrity),
        12000009 => Err(Error::Locked),
        _ => Err(Error::Unavailable),
    }
}

struct Entry {
    dir: PathBuf,
    name: String,
    aad: String,
}

impl Entry {
    fn new(root: &Path, reference: &SecretRef) -> Result<Self, Error> {
        if !root.is_absolute() {
            return Err(Error::Unavailable);
        }
        let aad = reference.entry_name()?;
        Ok(Self {
            dir: root.join("credential-vault-ohos-v1"),
            name: entry_file_name(&aad)?,
            aad,
        })
    }

    fn read(&self, run: Session) -> Result<Zeroizing<Vec<u8>>, Error> {
        let record = read_sealed_file(&self.dir, &self.name)?;
        let (nonce, sealed) = decode_sealed_blob(&record)?;
        let (ciphertext, tag) = sealed.split_at(sealed.len() - GCM_TAG_LEN);
        let params = session_params(nonce, self.aad.as_bytes(), Some(tag));
        let plaintext = run(&params, ciphertext, true)?;
        if plaintext.len() != ciphertext.len() {
            return Err(Error::Integrity);
        }
        Ok(plaintext)
    }

    fn write(&self, bytes: &[u8], run: Session) -> Result<(), Error> {
        if bytes.len() > MAX_NATIVE_BYTES {
            return Err(Error::Invalid);
        }
        let mut nonce = [0; GCM_IV_LEN];
        getrandom::fill(&mut nonce).map_err(|_| Error::Randomness)?;
        let params = session_params(&nonce, self.aad.as_bytes(), None);
        let sealed = run(&params, bytes, false)?;
        if sealed.len() != bytes.len() + GCM_TAG_LEN {
            return Err(Error::Integrity);
        }
        let record = encode_sealed_blob(&nonce, &sealed)?;
        write_sealed_file(&self.dir, &self.name, &record)
    }

    fn remove(&self) -> Result<(), Error> {
        // The key is shared by all accounts, purposes and references.
        remove_sealed_file(&self.dir, &self.name)
    }
}

type Session = fn(&[Param<'_>], &[u8], bool) -> Result<Zeroizing<Vec<u8>>, Error>;

#[cfg(target_env = "ohos")]
fn entry(reference: &SecretRef) -> Result<Entry, Error> {
    let root = std::env::var_os("HAGENCY_OHOS_FILES_DIR")
        .or_else(|| std::env::var_os("HOME"))
        .ok_or(Error::Unavailable)?;
    Entry::new(Path::new(&root), reference)
}

#[cfg(target_env = "ohos")]
pub(super) fn get(reference: &SecretRef) -> Result<Zeroizing<Vec<u8>>, Error> {
    entry(reference)?.read(ffi::run)
}

#[cfg(target_env = "ohos")]
pub(super) fn put(reference: &SecretRef, bytes: &[u8]) -> Result<(), Error> {
    let entry = entry(reference)?;
    // On API 12 generating the same alias twice can overwrite a live key.
    // Serialize check + generation across NativeStore instances and processes.
    crate::private::directory(&entry.dir).map_err(classify_private_write_error)?;
    let lock = std::fs::File::open(&entry.dir).map_err(|_| Error::Storage)?;
    lock.lock().map_err(|_| Error::Storage)?;
    ffi::ensure_key()?;
    drop(lock);
    entry.write(bytes, ffi::run)
}

#[cfg(target_env = "ohos")]
pub(super) fn remove(reference: &SecretRef) -> Result<(), Error> {
    entry(reference)?.remove()
}
