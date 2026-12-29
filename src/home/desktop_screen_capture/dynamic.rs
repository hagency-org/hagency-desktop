//! Resolve optional Linux libraries as a unit. The owning API table outlives
//! every native resource and callback using its function pointers.
use std::ffi::{CStr, c_void};

pub(super) struct Library(*mut c_void);
impl Library {
    pub(super) fn open(name: &CStr) -> Option<Self> {
        let handle = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        (!handle.is_null()).then(|| Self(handle))
    }

    /// SAFETY: T must be the exact function pointer type of this C symbol.
    pub(super) unsafe fn symbol<T: Copy>(&self, name: &CStr) -> Option<T> {
        let ptr = unsafe { libc::dlsym(self.0, name.as_ptr()) };
        (!ptr.is_null()).then(|| unsafe { std::mem::transmute_copy(&ptr) })
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        unsafe {
            libc::dlclose(self.0);
        }
    }
}
