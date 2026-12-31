//! IP address filters: [`IpFilter`], the equivalent of jlibtorrent's `IpFilter`.
//!
//! A filter assigns access flags to address ranges; the only flag libtorrent defines is [`IpFilter::BLOCKED`].
//! Build one, then install it with [`Session::set_ip_filter`](crate::Session::set_ip_filter), or read the
//! session's with [`Session::ip_filter`](crate::Session::ip_filter). The session-level
//! `ip_filter_add_rule` calls edit the same filter in place.
//!
//! ```
//! use rlibtorrent::IpFilter;
//!
//! let mut filter = IpFilter::new();
//! assert!(filter.is_empty());
//! filter.block("10.0.0.0", "10.255.255.255")?;
//! assert!(filter.is_blocked("10.1.2.3")?);
//! assert!(!filter.is_blocked("192.0.2.1")?);
//! # Ok::<(), rlibtorrent::Error>(())
//! ```

use crate::error::{Error, Result};
use crate::ffi_util::{check, check_ptr, cstring};
use rlibtorrent_sys as sys;
use std::net::IpAddr;

/// A set of address ranges with access flags (jlibtorrent `IpFilter`, libtorrent's `ip_filter`).
pub struct IpFilter {
    raw: *mut sys::rlt_ip_filter,
}

// SAFETY: the native filter is plain data with no thread affinity; mutation needs `&mut self`.
unsafe impl Send for IpFilter {}
// SAFETY: every `&self` method only reads the filter.
unsafe impl Sync for IpFilter {}

impl IpFilter {
    /// The access flag that blocks an address (`ip_filter::blocked`).
    pub const BLOCKED: u32 = 1;

    pub(crate) fn from_raw(raw: *mut sys::rlt_ip_filter) -> Result<Self> {
        check_ptr(raw).map(|raw| IpFilter { raw })
    }

    pub(crate) fn as_ptr(&self) -> *const sys::rlt_ip_filter {
        self.raw
    }

    /// An empty filter that allows everything.
    pub fn new() -> Self {
        // SAFETY: no arguments; a null result (out of memory) is reported by the expect below.
        Self::from_raw(unsafe { sys::rlt_ip_filter_new() })
            .expect("out of memory creating an IP filter")
    }

    /// True when the filter has no rules.
    pub fn is_empty(&self) -> bool {
        // SAFETY: raw is live for &self.
        unsafe { sys::rlt_ip_filter_is_empty(self.raw) != 0 }
    }

    /// Blocks the addresses from `first` to `last`, both included (jlibtorrent `block`).
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] when an end is not an IP address or the ends are of different IP versions.
    pub fn block(&mut self, first: &str, last: &str) -> Result<&mut Self> {
        self.add_rule(first, last, true)
    }

    /// Adds a range with the given verdict; later rules override earlier ones where they overlap (jlibtorrent
    /// `addRule`).
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] when an end is not an IP address or the ends are of different IP versions.
    pub fn add_rule(&mut self, first: &str, last: &str, blocked: bool) -> Result<&mut Self> {
        let (a, b) = (cstring(first)?, cstring(last)?);
        let flags = if blocked { Self::BLOCKED } else { 0 };
        // SAFETY: raw is live; a and b are valid C strings for the call.
        check(unsafe { sys::rlt_ip_filter_add_rule(self.raw, a.as_ptr(), b.as_ptr(), flags) })
            .map_err(|e| Error::InvalidArgument(format!("{first}..{last}: {e}")))?;
        Ok(self)
    }

    /// The raw access flags of an address ([`IpFilter::BLOCKED`] is bit 0).
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] when `address` is not an IP address.
    pub fn access(&self, address: &str) -> Result<u32> {
        let a = cstring(address)?;
        // SAFETY: raw is live for &self; a is valid for the call.
        match unsafe { sys::rlt_ip_filter_access(self.raw, a.as_ptr()) } {
            -1 => Err(Error::InvalidArgument(format!(
                "not an IP address: {address}"
            ))),
            v => Ok(v as u32),
        }
    }

    /// True when the filter blocks the address (jlibtorrent `isBlocked(String)`).
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] when `address` is not an IP address.
    pub fn is_blocked(&self, address: &str) -> Result<bool> {
        Ok(self.access(address)? & Self::BLOCKED != 0)
    }

    /// True when the filter blocks the address (jlibtorrent `isBlocked(Address)`).
    pub fn is_blocked_ip(&self, address: IpAddr) -> bool {
        self.is_blocked(&address.to_string()).unwrap_or(false)
    }
}

impl Default for IpFilter {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for IpFilter {
    fn clone(&self) -> Self {
        // SAFETY: raw is live for &self.
        Self::from_raw(unsafe { sys::rlt_ip_filter_clone(self.raw) })
            .expect("out of memory cloning an IP filter")
    }
}

impl Drop for IpFilter {
    fn drop(&mut self) {
        // SAFETY: raw is owned by self and freed exactly once.
        unsafe { sys::rlt_ip_filter_free(self.raw) }
    }
}

impl std::fmt::Debug for IpFilter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IpFilter")
            .field("empty", &self.is_empty())
            .finish()
    }
}
