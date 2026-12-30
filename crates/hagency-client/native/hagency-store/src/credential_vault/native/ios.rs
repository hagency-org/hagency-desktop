//! iOS Keychain Services (`kSecClassGenericPassword`) native credential store.
//!
//! Entries are written under `org.hagency.hagency.credentials.v1` with explicit
//! `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly` protection so background
//! Matrix E2EE persistence remains available after the device's first unlock
//! while installation-scoped keys never leave the device via backups or sync.

#[cfg(target_os = "ios")]
use super::super::SecretRef;
use super::super::{Error, MAX_NATIVE_BYTES};
#[cfg(target_os = "ios")]
use std::sync::Mutex;
#[cfg(target_os = "ios")]
use zeroize::Zeroizing;

pub(super) const SERVICE: &str = "org.hagency.hagency.credentials.v1";

// Apple Security.framework OSStatus codes (SecBase.h).
pub(super) const ERR_SEC_SUCCESS: i32 = 0;
pub(super) const ERR_SEC_DISK_FULL: i32 = -34;
pub(super) const ERR_SEC_PARAM: i32 = -50;
pub(super) const ERR_SEC_WR_PERM: i32 = -61;
pub(super) const ERR_SEC_ALLOCATE: i32 = -108;
pub(super) const ERR_SEC_USER_CANCELED: i32 = -128;
pub(super) const ERR_SEC_BAD_REQ: i32 = -909;
pub(super) const ERR_SEC_AUTH_FAILED: i32 = -25293;
pub(super) const ERR_SEC_DUPLICATE_ITEM: i32 = -25299;
pub(super) const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;
pub(super) const ERR_SEC_INTERACTION_NOT_ALLOWED: i32 = -25308;
pub(super) const ERR_SEC_INTERACTION_REQUIRED: i32 = -25315;
pub(super) const ERR_SEC_DECODE: i32 = -26275;
pub(super) const ERR_SEC_MISSING_ENTITLEMENT: i32 = -34018;

#[cfg(target_os = "ios")]
static IOS_KEYCHAIN_SERIAL: Mutex<()> = Mutex::new(());

/// Rejects empty service/account strings because iOS Keychain treats empty
/// attribute strings as wildcards during lookup, update, and deletion.
pub(super) fn validate_account(account: &str) -> Result<&str, Error> {
    if account.is_empty() {
        return Err(Error::Invalid);
    }
    Ok(account)
}

pub(super) fn validate_secret_len(len: usize) -> Result<(), Error> {
    if len > MAX_NATIVE_BYTES {
        return Err(Error::Invalid);
    }
    Ok(())
}

pub(super) fn classify_os_status(status: i32) -> Error {
    match status {
        ERR_SEC_ITEM_NOT_FOUND => Error::Missing,
        ERR_SEC_INTERACTION_NOT_ALLOWED => Error::Locked,
        ERR_SEC_INTERACTION_REQUIRED => Error::InteractionRequired,
        ERR_SEC_USER_CANCELED
        | ERR_SEC_AUTH_FAILED
        | ERR_SEC_MISSING_ENTITLEMENT
        | ERR_SEC_WR_PERM => Error::Denied,
        ERR_SEC_DUPLICATE_ITEM => Error::Conflict,
        ERR_SEC_PARAM | ERR_SEC_BAD_REQ => Error::Invalid,
        ERR_SEC_DECODE => Error::Integrity,
        _ => Error::Unavailable,
    }
}

pub(super) fn classify_os_status_write(status: i32) -> Error {
    match status {
        ERR_SEC_DISK_FULL | ERR_SEC_ALLOCATE => Error::WriteResourcesExhausted,
        _ => classify_os_status(status),
    }
}

#[cfg(target_os = "ios")]
#[allow(unsafe_code)]
mod ffi {
    use core_foundation::string::CFStringRef;

    // SAFETY: `kSecAttrAccessible` is an exported `extern const CFStringRef`
    // symbol in Apple's `Security.framework` (SecItem.h, available since iOS 4.0);
    // `Security.framework` is linked by `security-framework-sys`.
    unsafe extern "C" {
        #[allow(non_upper_case_globals)]
        pub(super) static kSecAttrAccessible: CFStringRef;
    }
}

#[cfg(target_os = "ios")]
pub(super) fn get(reference: &SecretRef) -> Result<Zeroizing<Vec<u8>>, Error> {
    use security_framework::passwords::{PasswordOptions, generic_password};

    let _guard = IOS_KEYCHAIN_SERIAL.lock().map_err(|_| Error::Unavailable)?;
    let entry_name = reference.entry_name()?;
    let account = validate_account(&entry_name)?;
    let options = PasswordOptions::new_generic_password(SERVICE, account);
    let secret =
        Zeroizing::new(generic_password(options).map_err(|err| classify_os_status(err.code()))?);
    validate_secret_len(secret.len())?;
    Ok(secret)
}

#[cfg(target_os = "ios")]
pub(super) fn put(reference: &SecretRef, bytes: &[u8]) -> Result<(), Error> {
    validate_secret_len(bytes.len())?;
    let _guard = IOS_KEYCHAIN_SERIAL.lock().map_err(|_| Error::Unavailable)?;
    let entry_name = reference.entry_name()?;
    let account = validate_account(&entry_name)?;
    put_generic_password_accessible(SERVICE, account, bytes)
}

#[cfg(target_os = "ios")]
pub(super) fn remove(reference: &SecretRef) -> Result<(), Error> {
    use security_framework::passwords::delete_generic_password;

    let _guard = IOS_KEYCHAIN_SERIAL.lock().map_err(|_| Error::Unavailable)?;
    let entry_name = reference.entry_name()?;
    let account = validate_account(&entry_name)?;
    delete_generic_password(SERVICE, account).map_err(|err| classify_os_status(err.code()))
}

#[cfg(target_os = "ios")]
#[allow(unsafe_code)]
fn put_generic_password_accessible(
    service: &str,
    account: &str,
    secret: &[u8],
) -> Result<(), Error> {
    use core_foundation::{
        base::{CFType, TCFType},
        data::CFData,
        dictionary::CFDictionary,
        string::{CFString, CFStringRef},
    };
    use security_framework_sys::{
        access_control::kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        item::{
            kSecAttrAccount, kSecAttrService, kSecClass, kSecClassGenericPassword, kSecValueData,
        },
        keychain_item::{SecItemAdd, SecItemUpdate},
    };

    let static_cf_string = |raw: CFStringRef| -> CFString {
        // SAFETY: Only invoked with non-null static `kSec*` `CFStringRef` constants
        // exported by `Security.framework`. `wrap_under_get_rule` retains the
        // constant so `CFString::drop` balances the retain count.
        unsafe { CFString::wrap_under_get_rule(raw) }
    };

    // SAFETY: All `kSec*` symbols below are immutable `CFStringRef` globals
    // exported by Apple's `Security.framework` and initialized on framework load.
    let (
        key_class,
        val_generic_password,
        key_service,
        key_account,
        key_accessible,
        val_accessible,
        key_value_data,
    ) = unsafe {
        (
            static_cf_string(kSecClass),
            static_cf_string(kSecClassGenericPassword),
            static_cf_string(kSecAttrService),
            static_cf_string(kSecAttrAccount),
            static_cf_string(ffi::kSecAttrAccessible),
            static_cf_string(kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly),
            static_cf_string(kSecValueData),
        )
    };

    let cf_service = CFString::new(service);
    let cf_account = CFString::new(account);
    let cf_data = CFData::from_buffer(secret);

    let add_dict: CFDictionary<CFString, CFType> = CFDictionary::from_CFType_pairs(&[
        (key_class.clone(), val_generic_password.as_CFType()),
        (key_service.clone(), cf_service.as_CFType()),
        (key_account.clone(), cf_account.as_CFType()),
        (key_accessible.clone(), val_accessible.as_CFType()),
        (key_value_data.clone(), cf_data.as_CFType()),
    ]);

    // SAFETY: `add_dict` is a valid retained `CFDictionaryRef` alive for the call,
    // and `SecItemAdd` accepts a null out-pointer when no returned object is requested.
    let status = unsafe { SecItemAdd(add_dict.as_concrete_TypeRef(), std::ptr::null_mut()) };
    if status == ERR_SEC_SUCCESS {
        return Ok(());
    }
    if status != ERR_SEC_DUPLICATE_ITEM {
        return Err(classify_os_status_write(status));
    }

    // Existing `(service, account)` entry (e.g. `Vault::check_native_readiness` probe):
    // keep `kSecAttrAccessible` out of the search query and update both data and
    // accessibility atomically via `SecItemUpdate`.
    let query_dict: CFDictionary<CFString, CFType> = CFDictionary::from_CFType_pairs(&[
        (key_class, val_generic_password.as_CFType()),
        (key_service, cf_service.as_CFType()),
        (key_account, cf_account.as_CFType()),
    ]);
    let update_dict: CFDictionary<CFString, CFType> = CFDictionary::from_CFType_pairs(&[
        (key_accessible, val_accessible.as_CFType()),
        (key_value_data, cf_data.as_CFType()),
    ]);

    // SAFETY: `query_dict` and `update_dict` are valid retained `CFDictionaryRef`s
    // alive for the duration of `SecItemUpdate`.
    let update_status = unsafe {
        SecItemUpdate(
            query_dict.as_concrete_TypeRef(),
            update_dict.as_concrete_TypeRef(),
        )
    };
    if update_status == ERR_SEC_SUCCESS {
        return Ok(());
    }
    if update_status == ERR_SEC_ITEM_NOT_FOUND {
        // Concurrent removal between `SecItemAdd` and `SecItemUpdate`: retry add once.
        // SAFETY: `add_dict` remains valid and unchanged.
        let retry_status =
            unsafe { SecItemAdd(add_dict.as_concrete_TypeRef(), std::ptr::null_mut()) };
        if retry_status == ERR_SEC_SUCCESS {
            return Ok(());
        }
        return Err(classify_os_status_write(retry_status));
    }
    Err(classify_os_status_write(update_status))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::credential_vault::{Purpose, Scope, SecretRef, Vault};

    #[test]
    fn ios_service_namespace_account_and_length_guards() {
        assert_eq!(SERVICE, "org.hagency.hagency.credentials.v1");
        assert_eq!(validate_account(""), Err(Error::Invalid));

        let scope = Scope::new(
            "0123456789abcdef0123456789abcdef",
            Purpose::Readiness,
            b"native-credential-readiness-v1",
        )
        .unwrap();
        let reference = Vault::fresh_reference(&scope).unwrap();
        let entry_name = reference.entry_name().unwrap();
        assert_eq!(validate_account(&entry_name), Ok(entry_name.as_str()));

        let single = SecretRef::single(scope).unwrap().entry_name().unwrap();
        assert_eq!(validate_account(&single), Ok(single.as_str()));

        assert_eq!(validate_secret_len(0), Ok(()));
        assert_eq!(validate_secret_len(MAX_NATIVE_BYTES), Ok(()));
        assert_eq!(
            validate_secret_len(MAX_NATIVE_BYTES + 1),
            Err(Error::Invalid)
        );
    }

    #[test]
    fn ios_os_status_mapping_covers_missing_locked_denied_and_exhaustion() {
        assert_eq!(classify_os_status(ERR_SEC_ITEM_NOT_FOUND), Error::Missing);
        assert_eq!(
            classify_os_status_write(ERR_SEC_ITEM_NOT_FOUND),
            Error::Missing
        );

        assert_eq!(
            classify_os_status(ERR_SEC_INTERACTION_NOT_ALLOWED),
            Error::Locked
        );
        assert_eq!(
            classify_os_status_write(ERR_SEC_INTERACTION_NOT_ALLOWED),
            Error::Locked
        );
        assert_eq!(
            classify_os_status(ERR_SEC_INTERACTION_REQUIRED),
            Error::InteractionRequired
        );

        for denied in [
            ERR_SEC_USER_CANCELED,
            ERR_SEC_AUTH_FAILED,
            ERR_SEC_MISSING_ENTITLEMENT,
            ERR_SEC_WR_PERM,
        ] {
            assert_eq!(classify_os_status(denied), Error::Denied);
            assert_eq!(classify_os_status_write(denied), Error::Denied);
        }

        assert_eq!(classify_os_status(ERR_SEC_DUPLICATE_ITEM), Error::Conflict);
        assert_eq!(classify_os_status(ERR_SEC_PARAM), Error::Invalid);
        assert_eq!(classify_os_status(ERR_SEC_BAD_REQ), Error::Invalid);
        assert_eq!(classify_os_status(ERR_SEC_DECODE), Error::Integrity);

        for exhausted in [ERR_SEC_DISK_FULL, ERR_SEC_ALLOCATE] {
            assert_eq!(
                classify_os_status_write(exhausted),
                Error::WriteResourcesExhausted
            );
            assert_eq!(classify_os_status(exhausted), Error::Unavailable);
        }

        const ERR_SEC_NOT_AVAILABLE: i32 = -25291;
        const ERR_SEC_READ_ONLY: i32 = -25292;
        for unavailable in [
            ERR_SEC_SUCCESS,
            ERR_SEC_NOT_AVAILABLE,
            ERR_SEC_READ_ONLY,
            -99999,
        ] {
            assert_eq!(classify_os_status(unavailable), Error::Unavailable);
            assert_eq!(classify_os_status_write(unavailable), Error::Unavailable);
        }
    }
}
