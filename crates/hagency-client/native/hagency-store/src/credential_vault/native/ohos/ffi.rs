//! Minimal API 9 bindings for huks/native_huks_{api,param,type}.h.
//! HUKS owns the key and parameter sets. All blob storage is caller-owned.
use super::*;
use std::{
    ffi::{c_char, c_void},
    ptr,
};

const ALIAS: &[u8] = b"org.hagency.hagency.vault.master.v1";

#[repr(C)]
struct HuksResult {
    code: i32,
    message: *const c_char,
    data: *mut u8,
}

#[derive(Clone, Copy)]
#[repr(C)]
struct Blob {
    size: u32,
    data: *mut u8,
}

impl Blob {
    // Input blobs are read-only even though OH_Huks_Blob uses uint8_t*.
    fn input(bytes: &[u8]) -> Self {
        Self {
            size: bytes.len() as u32,
            data: bytes.as_ptr().cast_mut(),
        }
    }

    fn output(bytes: &mut [u8]) -> Self {
        Self {
            size: bytes.len() as u32,
            data: bytes.as_mut_ptr(),
        }
    }
}

#[repr(C)]
union Value {
    uint: u32,
    blob: Blob,
}

#[repr(C)]
struct HuksParam {
    tag: u32,
    value: Value,
}

unsafe extern "C" {
    fn OH_Huks_InitParamSet(set: *mut *mut c_void) -> HuksResult;
    fn OH_Huks_AddParams(set: *mut c_void, params: *const HuksParam, count: u32) -> HuksResult;
    fn OH_Huks_BuildParamSet(set: *mut *mut c_void) -> HuksResult;
    fn OH_Huks_FreeParamSet(set: *mut *mut c_void);
    fn OH_Huks_IsKeyItemExist(alias: *const Blob, set: *const c_void) -> HuksResult;
    fn OH_Huks_GenerateKeyItem(
        alias: *const Blob,
        set: *const c_void,
        out: *mut c_void,
    ) -> HuksResult;
    fn OH_Huks_InitSession(
        alias: *const Blob,
        set: *const c_void,
        handle: *mut Blob,
        token: *mut Blob,
    ) -> HuksResult;
    fn OH_Huks_FinishSession(
        handle: *const Blob,
        set: *const c_void,
        input: *const Blob,
        output: *mut Blob,
    ) -> HuksResult;
    fn OH_Huks_AbortSession(handle: *const Blob, set: *const c_void) -> HuksResult;
}

struct ParamSet(*mut c_void);

impl ParamSet {
    fn build(params: &[Param<'_>]) -> Result<Self, Error> {
        let raw: Vec<_> = params
            .iter()
            .map(|p| match *p {
                Param::Uint(tag, uint) => HuksParam {
                    tag,
                    value: Value { uint },
                },
                Param::Bytes(tag, bytes) => HuksParam {
                    tag,
                    value: Value {
                        blob: Blob::input(bytes),
                    },
                },
            })
            .collect();
        let mut set = Self(ptr::null_mut());
        // SAFETY: Init allocates the set, Add consumes the typed array and
        // Build copies its blob contents while all input borrows are live.
        unsafe {
            status(OH_Huks_InitParamSet(&mut set.0).code, false)?;
            status(
                OH_Huks_AddParams(set.0, raw.as_ptr(), raw.len() as u32).code,
                false,
            )?;
            status(OH_Huks_BuildParamSet(&mut set.0).code, false)?;
        }
        Ok(set)
    }
}

impl Drop for ParamSet {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: sole owner, including partially built parameter sets.
            unsafe { OH_Huks_FreeParamSet(&mut self.0) };
        }
    }
}

pub(super) fn ensure_key() -> Result<(), Error> {
    let alias = Blob::input(ALIAS);
    // SAFETY: ALIAS is static. No lookup options or key output are requested.
    let code = unsafe { OH_Huks_IsKeyItemExist(&alias, ptr::null()).code };
    if code != ITEM_NOT_EXIST {
        return status(code, false);
    }
    let set = ParamSet::build(&aes_params(ENCRYPT | DECRYPT))?;
    // SAFETY: set owns the built parameters for the duration of the call.
    status(
        unsafe { OH_Huks_GenerateKeyItem(&alias, set.0, ptr::null_mut()).code },
        false,
    )
}

pub(super) fn run(
    params: &[Param<'_>],
    input: &[u8],
    decrypt: bool,
) -> Result<Zeroizing<Vec<u8>>, Error> {
    let set = ParamSet::build(params)?;
    let alias = Blob::input(ALIAS);
    let mut handle_bytes = Zeroizing::new([0u8; 8]);
    let mut handle = Blob::output(&mut *handle_bytes);
    let data = Blob::input(input);
    // Even failed GCM verification may have written plaintext into this buffer.
    let mut bytes = Zeroizing::new(vec![0; input.len() + GCM_TAG_LEN]);
    let mut output = Blob::output(&mut bytes);
    // SAFETY: input is bounded by MAX_NATIVE_BYTES. All pointers remain
    // valid through finish/abort. The NDK writes a uint64_t session handle
    // and takes the output capacity from the blob before reporting its size.
    unsafe {
        status(
            OH_Huks_InitSession(&alias, set.0, &mut handle, ptr::null_mut()).code,
            decrypt,
        )?;
        // A single Finish handles the entire small input. No unauthenticated
        // intermediate output is returned to the caller.
        let result = OH_Huks_FinishSession(&handle, set.0, &data, &mut output);
        if result.code != 0 {
            let _ = OH_Huks_AbortSession(&handle, set.0);
            status(result.code, decrypt)?;
        }
    }
    if output.size as usize > bytes.len() {
        return Err(Error::Integrity);
    }
    bytes.truncate(output.size as usize);
    Ok(bytes)
}
