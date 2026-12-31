//! Conversions across the C boundary: strings, byte buffers, last-error messages.
//!
//! This is one of the few modules of the safe crate that contains `unsafe`. Every block states the
//! invariant it relies on. Everything else in the crate goes through these helpers.

use crate::error::{Error, Result};
use rlibtorrent_sys as sys;
use std::ffi::{CStr, CString};
use std::os::raw::c_char;

/// Converts a Rust string to a C string, refusing embedded NUL bytes.
pub(crate) fn cstring(s: &str) -> Result<CString> {
    CString::new(s)
        .map_err(|_| Error::InvalidArgument(format!("string contains a NUL byte: {s:?}")))
}

/// The message of the last failed shim call on this thread.
pub(crate) fn last_error() -> String {
    // SAFETY: rlt_last_error returns a NUL-terminated string valid until the next shim call on this
    // thread; it is copied before any other call.
    unsafe { CStr::from_ptr(sys::rlt_last_error()) }
        .to_string_lossy()
        .into_owned()
}

/// Turns the last shim error into an [`Error::Libtorrent`].
pub(crate) fn lt_error() -> Error {
    Error::Libtorrent(last_error())
}

/// Maps a shim `int` status (0 ok, otherwise failure) to a `Result`.
pub(crate) fn check(rc: i32) -> Result<()> {
    if rc == 0 {
        Ok(())
    } else {
        Err(lt_error())
    }
}

/// Copies a NUL-terminated string the shim allocated with malloc, then frees it. Null gives `""`.
pub(crate) fn take_string(p: *mut c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: p is a NUL-terminated malloc'd string from the shim, owned by us; it is freed exactly
    // once, right after the copy.
    unsafe {
        let s = CStr::from_ptr(p).to_string_lossy().into_owned();
        sys::rlt_string_free(p);
        s
    }
}

/// Copies a borrowed NUL-terminated string (null gives `""`).
///
/// # Safety
/// `p` must be null or point to a NUL-terminated string that stays valid for the call.
pub(crate) unsafe fn borrow_string(p: *const c_char) -> String {
    if p.is_null() {
        String::new()
    } else {
        // SAFETY: the caller guarantees p is a valid NUL-terminated string.
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }
}

/// Copies a shim-owned byte buffer into a `Vec`, then frees it.
pub(crate) fn take_bytes(b: sys::rlt_bytes) -> Vec<u8> {
    let v = if b.data.is_null() || b.len == 0 {
        Vec::new()
    } else {
        // SAFETY: data points to len initialised bytes allocated by the shim.
        unsafe { std::slice::from_raw_parts(b.data, b.len) }.to_vec()
    };
    // SAFETY: b came from the shim and is freed exactly once (rlt_bytes_free accepts a null data pointer).
    unsafe { sys::rlt_bytes_free(b) };
    v
}

/// Copies a borrowed byte range.
///
/// # Safety
/// `p` must be null (with `len == 0`) or point to `len` readable bytes.
pub(crate) unsafe fn borrow_bytes(p: *const u8, len: usize) -> Vec<u8> {
    if p.is_null() || len == 0 {
        Vec::new()
    } else {
        // SAFETY: the caller guarantees p points to len readable bytes.
        unsafe { std::slice::from_raw_parts(p, len) }.to_vec()
    }
}

/// Wraps a shim-returned pointer: non-null is Ok, null becomes the last shim error.
pub(crate) fn check_ptr<T>(p: *mut T) -> Result<*mut T> {
    if p.is_null() {
        Err(lt_error())
    } else {
        Ok(p)
    }
}
