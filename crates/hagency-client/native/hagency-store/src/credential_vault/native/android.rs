//! Android hardware Keystore (`AndroidKeyStore`) + AES-256-GCM native credential store.
//!
//! Pure JNI against Android API 23+ framework classes (`java.security.KeyStore`,
//! `javax.crypto.KeyGenerator`, `android.security.keystore.KeyGenParameterSpec`,
//! `javax.crypto.Cipher`, `javax.crypto.spec.GCMParameterSpec`) without custom
//! Java classes or AARs. A non-exportable 256-bit AES-GCM master key seals each
//! secret with a Keystore-generated 12-byte IV and binds the canonical
//! `entry_name` as AEAD Associated Data (AAD) inside private `0700`/`0600`
//! atomic files under `<Context.getFilesDir()>/credentials-keystore-v1/`.

#[cfg(target_os = "android")]
use super::super::SecretRef;
use super::super::{Error, MAX_NATIVE_BYTES};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
};
#[cfg(target_os = "android")]
use std::sync::Mutex;
#[cfg(target_os = "android")]
use zeroize::Zeroizing;

pub(super) const KEYSTORE_PROVIDER: &str = "AndroidKeyStore";
pub(super) const MASTER_KEY_ALIAS: &str = "org.hagency.hagency.vault.master.v1";
pub(super) const STORAGE_SUBDIR: &str = "credentials-keystore-v1";
pub(super) const CIPHER_TRANSFORMATION: &str = "AES/GCM/NoPadding";
pub(super) const KEY_ALGORITHM_AES: &str = "AES";
pub(super) const BLOCK_MODE_GCM: &str = "GCM";
pub(super) const ENCRYPTION_PADDING_NONE: &str = "NoPadding";
pub(super) const KEY_SIZE_BITS: i32 = 256;
pub(super) const GCM_TAG_BITS: i32 = 128;
// KeyProperties.PURPOSE_ENCRYPT (1) | KeyProperties.PURPOSE_DECRYPT (2).
pub(super) const PURPOSE_ENCRYPT_DECRYPT: i32 = 1 | 2;
pub(super) const CIPHER_ENCRYPT_MODE: i32 = 1;
pub(super) const CIPHER_DECRYPT_MODE: i32 = 2;

pub(super) const BLOB_VERSION: u8 = 1;
pub(super) const GCM_IV_LEN: usize = 12;
pub(super) const GCM_TAG_LEN: usize = 16;
const HEADER_LEN: usize = 2;
pub(super) const MIN_BLOB_BYTES: usize = HEADER_LEN + GCM_IV_LEN + GCM_TAG_LEN;
pub(super) const MAX_BLOB_BYTES: usize = HEADER_LEN + GCM_IV_LEN + MAX_NATIVE_BYTES + GCM_TAG_LEN;

#[cfg(target_os = "android")]
static ANDROID_KEYSTORE_SERIAL: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CryptoOp {
    Setup,
    Encrypt,
    Decrypt,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ExceptionEntry {
    pub(super) class_name: String,
    pub(super) message: Option<String>,
}

pub(super) fn validate_secret_len(len: usize) -> Result<(), Error> {
    if len > MAX_NATIVE_BYTES {
        return Err(Error::Invalid);
    }
    Ok(())
}

pub(super) fn vault_directory(files_dir: &Path) -> Result<PathBuf, Error> {
    if files_dir.as_os_str().is_empty() || !files_dir.is_absolute() {
        return Err(Error::Unavailable);
    }
    Ok(files_dir.join(STORAGE_SUBDIR))
}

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

fn classify_private_write_error(error: crate::Error) -> Error {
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

/// Pure-Rust classifier for thrown Java/Android Keystore causal exception chains.
/// Never logs or exposes exception messages.
pub(super) fn classify_exception_chain(chain: &[ExceptionEntry], op: CryptoOp) -> Error {
    for entry in chain {
        if matches!(
            entry.class_name.as_str(),
            "javax.crypto.AEADBadTagException"
                | "javax.crypto.BadPaddingException"
                | "javax.crypto.IllegalBlockSizeException"
                | "android.security.keystore.KeyPermanentlyInvalidatedException"
        ) {
            return Error::Integrity;
        }
    }

    for entry in chain {
        if entry.class_name == "android.security.keystore.UserNotAuthenticatedException" {
            return Error::Locked;
        }
        if entry.class_name == "android.security.KeyStoreException"
            && let Some(msg) = entry.message.as_deref()
        {
            let lower = msg.to_ascii_lowercase();
            if lower.contains("locked")
                || lower.contains("uninitialized")
                || lower.contains("user not authenticated")
            {
                return Error::Locked;
            }
        }
    }

    for entry in chain {
        if matches!(
            entry.class_name.as_str(),
            "java.lang.SecurityException" | "java.security.AccessControlException"
        ) {
            return Error::Denied;
        }
    }

    for entry in chain {
        if entry.class_name == "java.lang.OutOfMemoryError" {
            return match op {
                CryptoOp::Encrypt => Error::WriteResourcesExhausted,
                CryptoOp::Setup | CryptoOp::Decrypt => Error::Unavailable,
            };
        }
    }

    if op == CryptoOp::Decrypt
        && chain
            .iter()
            .any(|e| e.class_name == "java.security.InvalidAlgorithmParameterException")
    {
        return Error::Integrity;
    }

    Error::Unavailable
}

#[cfg(target_os = "android")]
pub(super) fn get(reference: &SecretRef) -> Result<Zeroizing<Vec<u8>>, Error> {
    let _guard = ANDROID_KEYSTORE_SERIAL
        .lock()
        .map_err(|_| Error::Unavailable)?;
    let entry_name = reference.entry_name()?;
    let file_name = entry_file_name(&entry_name)?;
    with_android_vault(CryptoOp::Decrypt, |env, vault_dir| {
        let raw_blob = read_sealed_file(vault_dir, &file_name)?;
        let (iv, ciphertext_with_tag) = decode_sealed_blob(&raw_blob)?;
        let secret_key = load_master_key(env, false)?;
        let plaintext = decrypt_with_keystore(
            env,
            &secret_key,
            iv,
            entry_name.as_bytes(),
            ciphertext_with_tag,
        )?;
        validate_secret_len(plaintext.len())?;
        Ok(plaintext)
    })
}

#[cfg(target_os = "android")]
pub(super) fn put(reference: &SecretRef, bytes: &[u8]) -> Result<(), Error> {
    validate_secret_len(bytes.len())?;
    let _guard = ANDROID_KEYSTORE_SERIAL
        .lock()
        .map_err(|_| Error::Unavailable)?;
    let entry_name = reference.entry_name()?;
    let file_name = entry_file_name(&entry_name)?;
    with_android_vault(CryptoOp::Encrypt, |env, vault_dir| {
        let secret_key = load_master_key(env, true)?;
        let (iv, ciphertext_with_tag) =
            encrypt_with_keystore(env, &secret_key, entry_name.as_bytes(), bytes)?;
        let blob = encode_sealed_blob(&iv, &ciphertext_with_tag)?;
        write_sealed_file(vault_dir, &file_name, &blob)
    })
}

#[cfg(target_os = "android")]
pub(super) fn remove(reference: &SecretRef) -> Result<(), Error> {
    let _guard = ANDROID_KEYSTORE_SERIAL
        .lock()
        .map_err(|_| Error::Unavailable)?;
    let entry_name = reference.entry_name()?;
    let file_name = entry_file_name(&entry_name)?;
    with_android_vault(CryptoOp::Setup, |_env, vault_dir| {
        remove_sealed_file(vault_dir, &file_name)
    })
}

#[cfg(target_os = "android")]
enum LocalFrameError {
    Vault(Error),
    Jni(jni::errors::Error),
}

#[cfg(target_os = "android")]
impl From<jni::errors::Error> for LocalFrameError {
    fn from(error: jni::errors::Error) -> Self {
        Self::Jni(error)
    }
}

#[cfg(target_os = "android")]
fn clear_pending_exception(env: &jni::JNIEnv<'_>) {
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
}

#[cfg(target_os = "android")]
fn scrub_jbyte_array(env: &jni::JNIEnv<'_>, array: &jni::objects::JByteArray<'_>) {
    if array.is_null() || env.exception_check().unwrap_or(true) {
        return;
    }
    if let Ok(len) = env.get_array_length(array)
        && let Ok(len_usize) = usize::try_from(len)
        && len_usize > 0
    {
        let zeros: Vec<jni::sys::jbyte> = vec![0; len_usize];
        let _ = env.set_byte_array_region(array, 0, &zeros);
        clear_pending_exception(env);
    }
}

#[cfg(target_os = "android")]
fn extract_exception_chain<'local>(
    env: &mut jni::JNIEnv<'local>,
    root: &jni::objects::JObject<'_>,
) -> Vec<ExceptionEntry> {
    use jni::objects::JString;

    const MAX_DEPTH: usize = 4;
    let mut chain = Vec::with_capacity(MAX_DEPTH);
    let Ok(mut current) = env.new_local_ref(root) else {
        clear_pending_exception(env);
        return chain;
    };

    for _ in 0..MAX_DEPTH {
        if current.is_null() {
            break;
        }
        let Ok(cls) = env.get_object_class(&current) else {
            clear_pending_exception(env);
            break;
        };
        let class_name = match env.call_method(&cls, "getName", "()Ljava/lang/String;", &[]) {
            Ok(val) => match val.l() {
                Ok(name_obj) if !name_obj.is_null() => {
                    let name_jstr = JString::from(name_obj);
                    match env.get_string(&name_jstr) {
                        Ok(java_str) => String::from(java_str),
                        Err(_) => {
                            clear_pending_exception(env);
                            break;
                        }
                    }
                }
                _ => break,
            },
            Err(_) => {
                clear_pending_exception(env);
                break;
            }
        };

        let message = match env.call_method(&current, "getMessage", "()Ljava/lang/String;", &[]) {
            Ok(val) => match val.l() {
                Ok(msg_obj) if !msg_obj.is_null() => {
                    let msg_jstr = JString::from(msg_obj);
                    match env.get_string(&msg_jstr) {
                        Ok(java_str) => Some(String::from(java_str)),
                        Err(_) => {
                            clear_pending_exception(env);
                            None
                        }
                    }
                }
                _ => None,
            },
            Err(_) => {
                clear_pending_exception(env);
                None
            }
        };

        chain.push(ExceptionEntry {
            class_name,
            message,
        });

        let next = match env.call_method(&current, "getCause", "()Ljava/lang/Throwable;", &[]) {
            Ok(val) => match val.l() {
                Ok(cause_obj) => cause_obj,
                Err(_) => break,
            },
            Err(_) => {
                clear_pending_exception(env);
                break;
            }
        };
        if next.is_null() || env.is_same_object(&current, &next).unwrap_or(true) {
            break;
        }
        current = next;
    }
    chain
}

#[cfg(target_os = "android")]
fn take_and_classify_jni_error(
    env: &mut jni::JNIEnv<'_>,
    jni_err: jni::errors::Error,
    op: CryptoOp,
) -> Error {
    if matches!(
        jni_err,
        jni::errors::Error::JniCall(jni::errors::JniError::NoMemory)
    ) {
        clear_pending_exception(env);
        return match op {
            CryptoOp::Encrypt => Error::WriteResourcesExhausted,
            CryptoOp::Setup | CryptoOp::Decrypt => Error::Unavailable,
        };
    }
    if !env.exception_check().unwrap_or(false) {
        return Error::Unavailable;
    }
    let Ok(throwable) = env.exception_occurred() else {
        clear_pending_exception(env);
        return Error::Unavailable;
    };
    // Clear pending exception immediately so subsequent JNI calls inspecting
    // `throwable` never violate JNI / ART CheckJNI pending-exception invariants.
    clear_pending_exception(env);
    if throwable.is_null() {
        return Error::Unavailable;
    }
    let root = jni::objects::JObject::from(throwable);
    let chain = env
        .with_local_frame(32, |frame_env| {
            Ok::<_, jni::errors::Error>(extract_exception_chain(frame_env, &root))
        })
        .unwrap_or_default();
    let _ = env.delete_local_ref(root);
    clear_pending_exception(env);
    classify_exception_chain(&chain, op)
}

#[cfg(target_os = "android")]
fn with_android_vault<T, F>(op: CryptoOp, f: F) -> Result<T, Error>
where
    F: FnOnce(&mut jni::JNIEnv<'_>, &Path) -> Result<T, Error>,
{
    let outer = robius_android_env::with_activity(|env, activity| {
        if env.exception_check().unwrap_or(true) {
            clear_pending_exception(env);
            return Err(Error::Unavailable);
        }
        if activity.is_null() {
            return Err(Error::Unavailable);
        }
        let frame_res: Result<T, LocalFrameError> = env.with_local_frame(64, |frame_env| {
            let res = (|| -> Result<T, Error> {
                let files_dir = context_files_dir(frame_env, activity)?;
                let vault_dir = vault_directory(&files_dir)?;
                f(frame_env, &vault_dir)
            })();
            clear_pending_exception(frame_env);
            res.map_err(LocalFrameError::Vault)
        });
        match frame_res {
            Ok(value) => Ok(value),
            Err(LocalFrameError::Vault(err)) => {
                clear_pending_exception(env);
                Err(err)
            }
            Err(LocalFrameError::Jni(jni_err)) => {
                Err(take_and_classify_jni_error(env, jni_err, op))
            }
        }
    });
    match outer {
        Ok(inner) => inner,
        Err(_) => Err(Error::Unavailable),
    }
}

#[cfg(target_os = "android")]
fn context_files_dir(
    env: &mut jni::JNIEnv<'_>,
    context: &jni::objects::JObject<'_>,
) -> Result<PathBuf, Error> {
    use jni::objects::JString;

    if context.is_null() {
        return Err(Error::Unavailable);
    }
    let files_dir_obj = env
        .call_method(context, "getFilesDir", "()Ljava/io/File;", &[])
        .map_err(|err| take_and_classify_jni_error(env, err, CryptoOp::Setup))?
        .l()
        .map_err(|_| Error::Unavailable)?;
    if files_dir_obj.is_null() {
        return Err(Error::Unavailable);
    }
    let abs_path_obj = env
        .call_method(
            &files_dir_obj,
            "getAbsolutePath",
            "()Ljava/lang/String;",
            &[],
        )
        .map_err(|err| take_and_classify_jni_error(env, err, CryptoOp::Setup))?
        .l()
        .map_err(|_| Error::Unavailable)?;
    if abs_path_obj.is_null() {
        return Err(Error::Unavailable);
    }
    let abs_path_jstr = JString::from(abs_path_obj);
    let abs_path: String = env
        .get_string(&abs_path_jstr)
        .map_err(|err| take_and_classify_jni_error(env, err, CryptoOp::Setup))?
        .into();
    if abs_path.is_empty() {
        return Err(Error::Unavailable);
    }
    Ok(PathBuf::from(abs_path))
}

#[cfg(target_os = "android")]
fn load_master_key<'local>(
    env: &mut jni::JNIEnv<'local>,
    create_if_missing: bool,
) -> Result<jni::objects::JObject<'local>, Error> {
    use jni::objects::{JObject, JValue};

    let op = if create_if_missing {
        CryptoOp::Encrypt
    } else {
        CryptoOp::Decrypt
    };
    let provider_jstr = env
        .new_string(KEYSTORE_PROVIDER)
        .map_err(|err| take_and_classify_jni_error(env, err, op))?;
    let alias_jstr = env
        .new_string(MASTER_KEY_ALIAS)
        .map_err(|err| take_and_classify_jni_error(env, err, op))?;
    let null_obj = JObject::null();

    let keystore = env
        .call_static_method(
            "java/security/KeyStore",
            "getInstance",
            "(Ljava/lang/String;)Ljava/security/KeyStore;",
            &[JValue::from(&provider_jstr)],
        )
        .map_err(|err| take_and_classify_jni_error(env, err, op))?
        .l()
        .map_err(|_| Error::Unavailable)?;
    if keystore.is_null() {
        return Err(Error::Unavailable);
    }

    env.call_method(
        &keystore,
        "load",
        "(Ljava/security/KeyStore$LoadStoreParameter;)V",
        &[JValue::from(&null_obj)],
    )
    .map_err(|err| take_and_classify_jni_error(env, err, op))?
    .v()
    .map_err(|_| Error::Unavailable)?;

    let existing = env
        .call_method(
            &keystore,
            "getKey",
            "(Ljava/lang/String;[C)Ljava/security/Key;",
            &[JValue::from(&alias_jstr), JValue::from(&null_obj)],
        )
        .map_err(|err| take_and_classify_jni_error(env, err, op))?
        .l()
        .map_err(|_| Error::Unavailable)?;

    if !existing.is_null() {
        let is_secret_key = env
            .is_instance_of(&existing, "javax/crypto/SecretKey")
            .map_err(|err| take_and_classify_jni_error(env, err, op))?;
        if !is_secret_key {
            return Err(Error::Integrity);
        }
        return Ok(existing);
    }

    if !create_if_missing {
        return Err(Error::Integrity);
    }

    generate_master_key(env, &provider_jstr, &alias_jstr)
}

#[cfg(target_os = "android")]
fn generate_master_key<'local>(
    env: &mut jni::JNIEnv<'local>,
    provider_jstr: &jni::objects::JString<'local>,
    alias_jstr: &jni::objects::JString<'local>,
) -> Result<jni::objects::JObject<'local>, Error> {
    use jni::objects::JValue;

    let op = CryptoOp::Encrypt;
    let aes_jstr = env
        .new_string(KEY_ALGORITHM_AES)
        .map_err(|err| take_and_classify_jni_error(env, err, op))?;
    let gcm_jstr = env
        .new_string(BLOCK_MODE_GCM)
        .map_err(|err| take_and_classify_jni_error(env, err, op))?;
    let nopadding_jstr = env
        .new_string(ENCRYPTION_PADDING_NONE)
        .map_err(|err| take_and_classify_jni_error(env, err, op))?;

    let block_modes = env
        .new_object_array(1, "java/lang/String", &gcm_jstr)
        .map_err(|err| take_and_classify_jni_error(env, err, op))?;
    let paddings = env
        .new_object_array(1, "java/lang/String", &nopadding_jstr)
        .map_err(|err| take_and_classify_jni_error(env, err, op))?;

    let builder = env
        .new_object(
            "android/security/keystore/KeyGenParameterSpec$Builder",
            "(Ljava/lang/String;I)V",
            &[
                JValue::from(alias_jstr),
                JValue::Int(PURPOSE_ENCRYPT_DECRYPT),
            ],
        )
        .map_err(|err| take_and_classify_jni_error(env, err, op))?;
    if builder.is_null() {
        return Err(Error::Unavailable);
    }

    let builder = env
        .call_method(
            &builder,
            "setBlockModes",
            "([Ljava/lang/String;)Landroid/security/keystore/KeyGenParameterSpec$Builder;",
            &[JValue::from(&block_modes)],
        )
        .map_err(|err| take_and_classify_jni_error(env, err, op))?
        .l()
        .map_err(|_| Error::Unavailable)?;
    if builder.is_null() {
        return Err(Error::Unavailable);
    }

    let builder = env
        .call_method(
            &builder,
            "setEncryptionPaddings",
            "([Ljava/lang/String;)Landroid/security/keystore/KeyGenParameterSpec$Builder;",
            &[JValue::from(&paddings)],
        )
        .map_err(|err| take_and_classify_jni_error(env, err, op))?
        .l()
        .map_err(|_| Error::Unavailable)?;
    if builder.is_null() {
        return Err(Error::Unavailable);
    }

    let builder = env
        .call_method(
            &builder,
            "setKeySize",
            "(I)Landroid/security/keystore/KeyGenParameterSpec$Builder;",
            &[JValue::Int(KEY_SIZE_BITS)],
        )
        .map_err(|err| take_and_classify_jni_error(env, err, op))?
        .l()
        .map_err(|_| Error::Unavailable)?;
    if builder.is_null() {
        return Err(Error::Unavailable);
    }

    let builder = env
        .call_method(
            &builder,
            "setRandomizedEncryptionRequired",
            "(Z)Landroid/security/keystore/KeyGenParameterSpec$Builder;",
            &[JValue::from(true)],
        )
        .map_err(|err| take_and_classify_jni_error(env, err, op))?
        .l()
        .map_err(|_| Error::Unavailable)?;
    if builder.is_null() {
        return Err(Error::Unavailable);
    }

    let spec = env
        .call_method(
            &builder,
            "build",
            "()Landroid/security/keystore/KeyGenParameterSpec;",
            &[],
        )
        .map_err(|err| take_and_classify_jni_error(env, err, op))?
        .l()
        .map_err(|_| Error::Unavailable)?;
    if spec.is_null() {
        return Err(Error::Unavailable);
    }

    let key_generator = env
        .call_static_method(
            "javax/crypto/KeyGenerator",
            "getInstance",
            "(Ljava/lang/String;Ljava/lang/String;)Ljavax/crypto/KeyGenerator;",
            &[JValue::from(&aes_jstr), JValue::from(provider_jstr)],
        )
        .map_err(|err| take_and_classify_jni_error(env, err, op))?
        .l()
        .map_err(|_| Error::Unavailable)?;
    if key_generator.is_null() {
        return Err(Error::Unavailable);
    }

    env.call_method(
        &key_generator,
        "init",
        "(Ljava/security/spec/AlgorithmParameterSpec;)V",
        &[JValue::from(&spec)],
    )
    .map_err(|err| take_and_classify_jni_error(env, err, op))?
    .v()
    .map_err(|_| Error::Unavailable)?;

    let secret_key = env
        .call_method(
            &key_generator,
            "generateKey",
            "()Ljavax/crypto/SecretKey;",
            &[],
        )
        .map_err(|err| take_and_classify_jni_error(env, err, op))?
        .l()
        .map_err(|_| Error::Unavailable)?;
    if secret_key.is_null() {
        return Err(Error::Unavailable);
    }
    Ok(secret_key)
}

#[cfg(target_os = "android")]
fn encrypt_with_keystore<'local>(
    env: &mut jni::JNIEnv<'local>,
    secret_key: &jni::objects::JObject<'local>,
    aad: &[u8],
    plaintext: &[u8],
) -> Result<(Vec<u8>, Vec<u8>), Error> {
    use jni::objects::{JByteArray, JValue};

    let op = CryptoOp::Encrypt;
    let transform_jstr = env
        .new_string(CIPHER_TRANSFORMATION)
        .map_err(|err| take_and_classify_jni_error(env, err, op))?;

    let cipher = env
        .call_static_method(
            "javax/crypto/Cipher",
            "getInstance",
            "(Ljava/lang/String;)Ljavax/crypto/Cipher;",
            &[JValue::from(&transform_jstr)],
        )
        .map_err(|err| take_and_classify_jni_error(env, err, op))?
        .l()
        .map_err(|_| Error::Unavailable)?;
    if cipher.is_null() {
        return Err(Error::Unavailable);
    }

    // Android Keystore enforces hardware-generated random IVs in ENCRYPT_MODE:
    // never pass an external GCMParameterSpec here; retrieve it via `getIV()`.
    env.call_method(
        &cipher,
        "init",
        "(ILjava/security/Key;)V",
        &[JValue::Int(CIPHER_ENCRYPT_MODE), JValue::from(secret_key)],
    )
    .map_err(|err| take_and_classify_jni_error(env, err, op))?
    .v()
    .map_err(|_| Error::Unavailable)?;

    let iv_obj = env
        .call_method(&cipher, "getIV", "()[B", &[])
        .map_err(|err| take_and_classify_jni_error(env, err, op))?
        .l()
        .map_err(|_| Error::Unavailable)?;
    if iv_obj.is_null() {
        return Err(Error::Integrity);
    }
    let iv_array = JByteArray::from(iv_obj);
    let iv = env
        .convert_byte_array(&iv_array)
        .map_err(|err| take_and_classify_jni_error(env, err, op))?;
    if iv.len() != GCM_IV_LEN {
        return Err(Error::Integrity);
    }

    let aad_array = env
        .byte_array_from_slice(aad)
        .map_err(|err| take_and_classify_jni_error(env, err, op))?;
    env.call_method(&cipher, "updateAAD", "([B)V", &[JValue::from(&aad_array)])
        .map_err(|err| take_and_classify_jni_error(env, err, op))?
        .v()
        .map_err(|_| Error::Unavailable)?;

    let plaintext_array = env
        .byte_array_from_slice(plaintext)
        .map_err(|err| take_and_classify_jni_error(env, err, op))?;
    let ct_call = env.call_method(
        &cipher,
        "doFinal",
        "([B)[B",
        &[JValue::from(&plaintext_array)],
    );
    let ct_obj = match ct_call {
        Ok(val) => {
            scrub_jbyte_array(env, &plaintext_array);
            val.l().map_err(|_| Error::Unavailable)?
        }
        Err(err) => {
            let mapped = take_and_classify_jni_error(env, err, op);
            scrub_jbyte_array(env, &plaintext_array);
            return Err(mapped);
        }
    };
    if ct_obj.is_null() {
        return Err(Error::Integrity);
    }
    let ct_array = JByteArray::from(ct_obj);
    let ciphertext_with_tag = env
        .convert_byte_array(&ct_array)
        .map_err(|err| take_and_classify_jni_error(env, err, op))?;
    if ciphertext_with_tag.len() != plaintext.len() + GCM_TAG_LEN {
        return Err(Error::Integrity);
    }
    Ok((iv, ciphertext_with_tag))
}

#[cfg(target_os = "android")]
fn decrypt_with_keystore<'local>(
    env: &mut jni::JNIEnv<'local>,
    secret_key: &jni::objects::JObject<'local>,
    iv: &[u8],
    aad: &[u8],
    ciphertext_with_tag: &[u8],
) -> Result<Zeroizing<Vec<u8>>, Error> {
    use jni::objects::{JByteArray, JValue};

    let op = CryptoOp::Decrypt;
    if iv.len() != GCM_IV_LEN || ciphertext_with_tag.len() < GCM_TAG_LEN {
        return Err(Error::Integrity);
    }

    let transform_jstr = env
        .new_string(CIPHER_TRANSFORMATION)
        .map_err(|err| take_and_classify_jni_error(env, err, op))?;
    let cipher = env
        .call_static_method(
            "javax/crypto/Cipher",
            "getInstance",
            "(Ljava/lang/String;)Ljavax/crypto/Cipher;",
            &[JValue::from(&transform_jstr)],
        )
        .map_err(|err| take_and_classify_jni_error(env, err, op))?
        .l()
        .map_err(|_| Error::Unavailable)?;
    if cipher.is_null() {
        return Err(Error::Unavailable);
    }

    let iv_array = env
        .byte_array_from_slice(iv)
        .map_err(|err| take_and_classify_jni_error(env, err, op))?;
    let gcm_spec = env
        .new_object(
            "javax/crypto/spec/GCMParameterSpec",
            "(I[B)V",
            &[JValue::Int(GCM_TAG_BITS), JValue::from(&iv_array)],
        )
        .map_err(|err| take_and_classify_jni_error(env, err, op))?;
    if gcm_spec.is_null() {
        return Err(Error::Unavailable);
    }

    env.call_method(
        &cipher,
        "init",
        "(ILjava/security/Key;Ljava/security/spec/AlgorithmParameterSpec;)V",
        &[
            JValue::Int(CIPHER_DECRYPT_MODE),
            JValue::from(secret_key),
            JValue::from(&gcm_spec),
        ],
    )
    .map_err(|err| take_and_classify_jni_error(env, err, op))?
    .v()
    .map_err(|_| Error::Unavailable)?;

    let aad_array = env
        .byte_array_from_slice(aad)
        .map_err(|err| take_and_classify_jni_error(env, err, op))?;
    env.call_method(&cipher, "updateAAD", "([B)V", &[JValue::from(&aad_array)])
        .map_err(|err| take_and_classify_jni_error(env, err, op))?
        .v()
        .map_err(|_| Error::Unavailable)?;

    let ct_array = env
        .byte_array_from_slice(ciphertext_with_tag)
        .map_err(|err| take_and_classify_jni_error(env, err, op))?;
    let pt_obj = env
        .call_method(&cipher, "doFinal", "([B)[B", &[JValue::from(&ct_array)])
        .map_err(|err| take_and_classify_jni_error(env, err, op))?
        .l()
        .map_err(|_| Error::Unavailable)?;
    if pt_obj.is_null() {
        return Err(Error::Integrity);
    }
    let pt_array = JByteArray::from(pt_obj);
    let plaintext = match env.convert_byte_array(&pt_array) {
        Ok(bytes) => {
            let zeroized = Zeroizing::new(bytes);
            scrub_jbyte_array(env, &pt_array);
            zeroized
        }
        Err(err) => {
            let mapped = take_and_classify_jni_error(env, err, op);
            scrub_jbyte_array(env, &pt_array);
            return Err(mapped);
        }
    };
    if plaintext.len() + GCM_TAG_LEN != ciphertext_with_tag.len() {
        return Err(Error::Integrity);
    }
    Ok(plaintext)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::credential_vault::{
        DocumentKey, Purpose, Scope, SecretRef, SecretStore, Unreferenced, Vault,
    };
    use hmac::{Hmac, Mac};
    use std::sync::Arc;
    use zeroize::Zeroizing;

    #[test]
    fn android_keystore_spec_constants_and_directory_derivation() {
        assert_eq!(KEYSTORE_PROVIDER, "AndroidKeyStore");
        assert_eq!(MASTER_KEY_ALIAS, "org.hagency.hagency.vault.master.v1");
        assert_eq!(STORAGE_SUBDIR, "credentials-keystore-v1");
        assert_eq!(CIPHER_TRANSFORMATION, "AES/GCM/NoPadding");
        assert_eq!(KEY_ALGORITHM_AES, "AES");
        assert_eq!(BLOCK_MODE_GCM, "GCM");
        assert_eq!(ENCRYPTION_PADDING_NONE, "NoPadding");
        assert_eq!(KEY_SIZE_BITS, 256);
        assert_eq!(GCM_TAG_BITS, 128);
        assert_eq!(PURPOSE_ENCRYPT_DECRYPT, 3);
        assert_eq!(CIPHER_ENCRYPT_MODE, 1);
        assert_eq!(CIPHER_DECRYPT_MODE, 2);

        assert_eq!(vault_directory(Path::new("")), Err(Error::Unavailable));
        assert_eq!(
            vault_directory(Path::new("relative/files")),
            Err(Error::Unavailable)
        );

        let temp = tempfile::tempdir().unwrap();
        assert_eq!(
            vault_directory(temp.path()).unwrap(),
            temp.path().join("credentials-keystore-v1")
        );

        assert_eq!(validate_secret_len(MAX_NATIVE_BYTES), Ok(()));
        assert_eq!(
            validate_secret_len(MAX_NATIVE_BYTES + 1),
            Err(Error::Invalid)
        );
    }

    #[test]
    fn android_entry_file_name_is_opaque_deterministic_sha256_bin() {
        assert_eq!(entry_file_name(""), Err(Error::Invalid));

        let installation = "0123456789abcdef0123456789abcdef";
        let s1 = Scope::new(installation, Purpose::Session, b"user-a/device-1").unwrap();
        let s2 = Scope::new(installation, Purpose::Database, b"user-a/device-1").unwrap();
        let r1 = SecretRef::single(s1).unwrap();
        let r2 = SecretRef::single(s2).unwrap();

        let f1 = entry_file_name(&r1.entry_name().unwrap()).unwrap();
        let f1_again = entry_file_name(&r1.entry_name().unwrap()).unwrap();
        let f2 = entry_file_name(&r2.entry_name().unwrap()).unwrap();

        assert_eq!(f1, f1_again);
        assert_ne!(f1, f2);
        assert_eq!(f1.len(), 68);
        assert!(f1.ends_with(".bin"));
        assert!(
            f1[..64]
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        );
        assert!(!f1.contains("session"));
        assert!(!f1.contains(installation));
    }

    #[test]
    fn android_sealed_blob_codec_enforces_header_iv_and_tag_bounds() {
        let iv = [0x42u8; GCM_IV_LEN];
        for pt_len in [0usize, 1, 32, 512, MAX_NATIVE_BYTES] {
            let ct = vec![0xA5u8; pt_len + GCM_TAG_LEN];
            let blob = encode_sealed_blob(&iv, &ct).unwrap();
            assert_eq!(blob[0], BLOB_VERSION);
            assert_eq!(usize::from(blob[1]), GCM_IV_LEN);
            let (decoded_iv, decoded_ct) = decode_sealed_blob(&blob).unwrap();
            assert_eq!(decoded_iv, iv.as_slice());
            assert_eq!(decoded_ct, ct.as_slice());
        }

        // Reject non-12-byte IVs and undersized/oversized ciphertexts on encode.
        assert_eq!(
            encode_sealed_blob(&[0u8; 11], &[0u8; GCM_TAG_LEN]),
            Err(Error::Integrity)
        );
        assert_eq!(
            encode_sealed_blob(&[0u8; 16], &[0u8; GCM_TAG_LEN]),
            Err(Error::Integrity)
        );
        assert_eq!(
            encode_sealed_blob(&iv, &[0u8; GCM_TAG_LEN - 1]),
            Err(Error::Integrity)
        );
        assert_eq!(
            encode_sealed_blob(&iv, &[0u8; MAX_NATIVE_BYTES + GCM_TAG_LEN + 1]),
            Err(Error::Integrity)
        );

        // Reject truncated, oversized, wrong-version, and wrong-iv_len blobs on decode.
        let valid = encode_sealed_blob(&iv, &[0x11u8; 32 + GCM_TAG_LEN]).unwrap();
        for truncated in 0..MIN_BLOB_BYTES {
            assert_eq!(
                decode_sealed_blob(&valid[..truncated]),
                Err(Error::Integrity)
            );
        }
        assert_eq!(
            decode_sealed_blob(&[BLOB_VERSION; MAX_BLOB_BYTES + 1]),
            Err(Error::Integrity)
        );

        for bad_version in [0u8, 2, 0xFF] {
            let mut mutated = valid.clone();
            mutated[0] = bad_version;
            assert_eq!(decode_sealed_blob(&mutated), Err(Error::Integrity));
        }

        for bad_iv_len in [0u8, 1, 11, 13, 16, 255] {
            let mut mutated = valid.clone();
            mutated[1] = bad_iv_len;
            assert_eq!(decode_sealed_blob(&mutated), Err(Error::Integrity));
        }
    }

    #[test]
    fn android_private_file_storage_atomic_overwrite_permissions_and_tamper_checks() {
        let temp = tempfile::tempdir().unwrap();
        let vault_dir = vault_directory(temp.path()).unwrap();
        let file_name =
            entry_file_name("0123456789abcdef0123456789abcdef.readiness.digest.01").unwrap();

        assert_eq!(
            read_sealed_file(&vault_dir, &file_name),
            Err(Error::Missing)
        );
        assert_eq!(
            remove_sealed_file(&vault_dir, &file_name),
            Err(Error::Missing)
        );

        let first_blob = encode_sealed_blob(&[1u8; GCM_IV_LEN], &[2u8; 32 + GCM_TAG_LEN]).unwrap();
        write_sealed_file(&vault_dir, &file_name, &first_blob).unwrap();
        assert_eq!(
            read_sealed_file(&vault_dir, &file_name).unwrap(),
            first_blob
        );

        // Atomic overwrite on repeated `put` (e.g. `check_native_readiness`).
        let second_blob = encode_sealed_blob(&[3u8; GCM_IV_LEN], &[4u8; 48 + GCM_TAG_LEN]).unwrap();
        write_sealed_file(&vault_dir, &file_name, &second_blob).unwrap();
        assert_eq!(
            read_sealed_file(&vault_dir, &file_name).unwrap(),
            second_blob
        );

        // No temporary staging files left behind.
        let entries: Vec<_> = std::fs::read_dir(&vault_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, [file_name.clone()]);

        let target_path = vault_dir.join(&file_name);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = std::fs::metadata(&vault_dir).unwrap().permissions().mode() & 0o777;
            let file_mode = std::fs::metadata(&target_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(dir_mode, 0o700);
            assert_eq!(file_mode, 0o600);

            // Widened file permissions fail closed.
            std::fs::set_permissions(&target_path, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert_eq!(
                read_sealed_file(&vault_dir, &file_name),
                Err(Error::Integrity)
            );
            std::fs::set_permissions(&target_path, std::fs::Permissions::from_mode(0o600)).unwrap();
            assert_eq!(
                read_sealed_file(&vault_dir, &file_name).unwrap(),
                second_blob
            );

            // Symlink replacement fails closed instead of following or reporting Missing.
            let symlink_name =
                entry_file_name("0123456789abcdef0123456789abcdef.session.digest.02").unwrap();
            std::os::unix::fs::symlink(&target_path, vault_dir.join(&symlink_name)).unwrap();
            assert_eq!(
                read_sealed_file(&vault_dir, &symlink_name),
                Err(Error::Integrity)
            );
            std::fs::remove_file(vault_dir.join(&symlink_name)).unwrap();
        }

        remove_sealed_file(&vault_dir, &file_name).unwrap();
        assert_eq!(
            remove_sealed_file(&vault_dir, &file_name),
            Err(Error::Missing)
        );
        assert_eq!(
            read_sealed_file(&vault_dir, &file_name),
            Err(Error::Missing)
        );
    }

    #[test]
    fn android_aad_bound_vault_flow_detects_cross_entry_file_swap() {
        type HmacSha256 = Hmac<Sha256>;

        /// Simulates the Android Keystore AEAD contract (12B random IV + 16B tag
        /// bound to `entry_name` AAD) on top of the real Android file & blob codec.
        struct SimulatedKeystoreStore {
            files_dir: PathBuf,
            master_key: [u8; 32],
        }
        impl SimulatedKeystoreStore {
            fn stream_xor(key: &[u8; 32], iv: &[u8], data: &[u8]) -> Vec<u8> {
                data.iter()
                    .enumerate()
                    .map(|(idx, byte)| {
                        let block = (idx / 32) as u64;
                        let mut h = Sha256::new();
                        h.update(key);
                        h.update(iv);
                        h.update(block.to_le_bytes());
                        let mask = h.finalize();
                        byte ^ mask[idx % 32]
                    })
                    .collect()
            }
            fn compute_tag(
                key: &[u8; 32],
                iv: &[u8],
                aad: &[u8],
                ciphertext: &[u8],
            ) -> [u8; GCM_TAG_LEN] {
                let mut mac = HmacSha256::new_from_slice(key).unwrap();
                mac.update(iv);
                mac.update(&(aad.len() as u64).to_be_bytes());
                mac.update(aad);
                mac.update(&(ciphertext.len() as u64).to_be_bytes());
                mac.update(ciphertext);
                let full = mac.finalize().into_bytes();
                let mut tag = [0u8; GCM_TAG_LEN];
                tag.copy_from_slice(&full[..GCM_TAG_LEN]);
                tag
            }
        }
        impl SecretStore for SimulatedKeystoreStore {
            fn get(&self, reference: &SecretRef) -> Result<Zeroizing<Vec<u8>>, Error> {
                let entry_name = reference.entry_name()?;
                let file_name = entry_file_name(&entry_name)?;
                let vault_dir = vault_directory(&self.files_dir)?;
                let raw = read_sealed_file(&vault_dir, &file_name)?;
                let (iv, ct_and_tag) = decode_sealed_blob(&raw)?;
                let split = ct_and_tag.len() - GCM_TAG_LEN;
                let (ct, tag) = ct_and_tag.split_at(split);
                let expected_tag =
                    Self::compute_tag(&self.master_key, iv, entry_name.as_bytes(), ct);
                if tag != expected_tag.as_slice() {
                    return Err(Error::Integrity);
                }
                let pt = Zeroizing::new(Self::stream_xor(&self.master_key, iv, ct));
                validate_secret_len(pt.len())?;
                Ok(pt)
            }
            fn put(&self, reference: &SecretRef, bytes: &[u8]) -> Result<(), Error> {
                validate_secret_len(bytes.len())?;
                let entry_name = reference.entry_name()?;
                let file_name = entry_file_name(&entry_name)?;
                let vault_dir = vault_directory(&self.files_dir)?;
                let mut iv = [0u8; GCM_IV_LEN];
                getrandom::fill(&mut iv).map_err(|_| Error::Randomness)?;
                let mut ct_and_tag = Self::stream_xor(&self.master_key, &iv, bytes);
                let tag =
                    Self::compute_tag(&self.master_key, &iv, entry_name.as_bytes(), &ct_and_tag);
                ct_and_tag.extend_from_slice(&tag);
                let blob = encode_sealed_blob(&iv, &ct_and_tag)?;
                write_sealed_file(&vault_dir, &file_name, &blob)
            }
            fn remove(&self, reference: &SecretRef) -> Result<(), Error> {
                let entry_name = reference.entry_name()?;
                let file_name = entry_file_name(&entry_name)?;
                let vault_dir = vault_directory(&self.files_dir)?;
                remove_sealed_file(&vault_dir, &file_name)
            }
        }

        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(SimulatedKeystoreStore {
            files_dir: temp.path().to_path_buf(),
            master_key: [0x7Bu8; 32],
        });
        let vault = Vault::new(store.clone());
        let installation = "0123456789abcdef0123456789abcdef";

        // Repeated startup readiness checks overwrite the single probe file cleanly.
        vault.check_native_readiness(installation).unwrap();
        vault.check_native_readiness(installation).unwrap();

        let scope = Scope::new(installation, Purpose::Session, b"account-identity").unwrap();
        let ref_a = Vault::fresh_reference(&scope).unwrap();
        let ref_b = Vault::fresh_reference(&scope).unwrap();
        let secret_a = DocumentKey::random_secret().unwrap();
        let secret_b = DocumentKey::random_secret().unwrap();

        vault.create_at(&ref_a, &secret_a).unwrap();
        vault.create_at(&ref_b, &secret_b).unwrap();
        assert_eq!(
            vault.load(&ref_a, &scope).unwrap().as_slice(),
            secret_a.as_slice()
        );

        // Cross-entry file replacement attack: copy ref_a's ciphertext over ref_b's file.
        let vault_dir = vault_directory(temp.path()).unwrap();
        let file_a = vault_dir.join(entry_file_name(&ref_a.entry_name().unwrap()).unwrap());
        let file_b = vault_dir.join(entry_file_name(&ref_b.entry_name().unwrap()).unwrap());
        let bytes_a = std::fs::read(&file_a).unwrap();
        write_sealed_file(
            &vault_dir,
            &entry_file_name(&ref_b.entry_name().unwrap()).unwrap(),
            &bytes_a,
        )
        .unwrap();
        assert_eq!(vault.load(&ref_b, &scope).unwrap_err(), Error::Integrity);

        let proof_b = Unreferenced::after_complete_inventory(&ref_b, &[ref_a]).unwrap();
        vault.remove_unreferenced(&ref_b, &proof_b).unwrap();
        // Idempotent unreferenced cleanup when already absent.
        vault.remove_unreferenced(&ref_b, &proof_b).unwrap();
        assert!(!file_b.exists());
    }

    #[test]
    fn android_java_exception_chain_classification_maps_tag_lock_denial_and_oom() {
        let entry = |class_name: &str, message: Option<&str>| ExceptionEntry {
            class_name: class_name.to_owned(),
            message: message.map(ToOwned::to_owned),
        };

        assert_eq!(
            classify_exception_chain(
                &[entry("javax.crypto.AEADBadTagException", None)],
                CryptoOp::Decrypt
            ),
            Error::Integrity
        );
        assert_eq!(
            classify_exception_chain(
                &[
                    entry("java.security.ProviderException", Some("keystore failure")),
                    entry("javax.crypto.AEADBadTagException", None),
                ],
                CryptoOp::Decrypt
            ),
            Error::Integrity
        );
        assert_eq!(
            classify_exception_chain(
                &[entry(
                    "android.security.keystore.KeyPermanentlyInvalidatedException",
                    None
                )],
                CryptoOp::Decrypt
            ),
            Error::Integrity
        );
        assert_eq!(
            classify_exception_chain(
                &[entry(
                    "java.security.InvalidAlgorithmParameterException",
                    Some("Unsupported IV length")
                )],
                CryptoOp::Decrypt
            ),
            Error::Integrity
        );
        assert_eq!(
            classify_exception_chain(
                &[entry(
                    "java.security.InvalidAlgorithmParameterException",
                    None
                )],
                CryptoOp::Encrypt
            ),
            Error::Unavailable
        );

        assert_eq!(
            classify_exception_chain(
                &[
                    entry("java.security.InvalidKeyException", None),
                    entry(
                        "android.security.keystore.UserNotAuthenticatedException",
                        Some("User not authenticated")
                    ),
                ],
                CryptoOp::Decrypt
            ),
            Error::Locked
        );
        assert_eq!(
            classify_exception_chain(
                &[entry(
                    "android.security.KeyStoreException",
                    Some("Keystore is locked")
                )],
                CryptoOp::Encrypt
            ),
            Error::Locked
        );
        assert_eq!(
            classify_exception_chain(
                &[entry(
                    "android.security.KeyStoreException",
                    Some("Internal Keymint hardware error")
                )],
                CryptoOp::Encrypt
            ),
            Error::Unavailable
        );

        assert_eq!(
            classify_exception_chain(
                &[entry(
                    "java.lang.SecurityException",
                    Some("permission denied")
                )],
                CryptoOp::Setup
            ),
            Error::Denied
        );

        assert_eq!(
            classify_exception_chain(
                &[entry("java.lang.OutOfMemoryError", None)],
                CryptoOp::Encrypt
            ),
            Error::WriteResourcesExhausted
        );
        assert_eq!(
            classify_exception_chain(
                &[entry("java.lang.OutOfMemoryError", None)],
                CryptoOp::Decrypt
            ),
            Error::Unavailable
        );
        assert_eq!(
            classify_exception_chain(&[], CryptoOp::Setup),
            Error::Unavailable
        );
    }
}
