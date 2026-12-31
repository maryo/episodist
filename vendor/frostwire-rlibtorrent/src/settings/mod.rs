//! Session settings: [`SettingsPack`], the equivalent of jlibtorrent's `SettingsPack`.
//!
//! A [`SettingsPack`] holds the settings you want to change; everything not set keeps libtorrent's
//! default. Settings are addressed by name, with generated constants in [`strings`], [`ints`] and
//! [`bools`] so a typo is a compile error instead of a runtime one:
//!
//! ```
//! use rlibtorrent::{settings, SettingsPack};
//!
//! let mut pack = SettingsPack::new();
//! pack.set_str(settings::strings::LISTEN_INTERFACES, "127.0.0.1:0")?
//!     .set_int(settings::ints::DOWNLOAD_RATE_LIMIT, 1_000_000)?
//!     .set_bool(settings::bools::ENABLE_DHT, false)?;
//! assert_eq!(pack.get_int(settings::ints::DOWNLOAD_RATE_LIMIT)?, 1_000_000);
//! # Ok::<(), rlibtorrent::Error>(())
//! ```

mod names;

pub use names::{bools, ints, strings};

use crate::error::{Error, Result};
use crate::ffi_util::{check, cstring, lt_error, take_string};
use rlibtorrent_sys as sys;

/// The default WebTorrent STUN server libtorrent uses.
pub const DEFAULT_WEBTORRENT_STUN_SERVER: &str = "stun.l.google.com:19302";

/// The type of a setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingKind {
    /// A string setting.
    Str,
    /// An integer setting.
    Int,
    /// A boolean setting.
    Bool,
}

impl SettingKind {
    fn raw(self) -> i32 {
        match self {
            SettingKind::Str => sys::RLT_SETTING_STRING,
            SettingKind::Int => sys::RLT_SETTING_INT,
            SettingKind::Bool => sys::RLT_SETTING_BOOL,
        }
    }
}

/// The kind of the setting with this name, or `None` when libtorrent has no such setting.
///
/// ```
/// use rlibtorrent::settings::{kind_of, SettingKind};
/// assert_eq!(kind_of("download_rate_limit"), Some(SettingKind::Int));
/// assert_eq!(kind_of("no_such_setting"), None);
/// ```
pub fn kind_of(name: &str) -> Option<SettingKind> {
    let c = cstring(name).ok()?;
    // SAFETY: c is a valid NUL-terminated string for the duration of the call.
    match unsafe { sys::rlt_setting_kind(c.as_ptr()) } {
        0 => Some(SettingKind::Str),
        1 => Some(SettingKind::Int),
        2 => Some(SettingKind::Bool),
        _ => None,
    }
}

/// All setting names of a kind, in libtorrent's order.
///
/// ```
/// use rlibtorrent::settings::{names_of, SettingKind};
/// assert!(names_of(SettingKind::Bool).contains(&"enable_dht".to_string()));
/// ```
pub fn names_of(kind: SettingKind) -> Vec<String> {
    // SAFETY: plain integer queries; returned names are static C strings copied immediately.
    unsafe {
        let n = sys::rlt_setting_count(kind.raw());
        (0..n)
            .filter_map(|i| {
                let p = sys::rlt_setting_name_at(kind.raw(), i);
                (!p.is_null()).then(|| crate::ffi_util::borrow_string(p))
            })
            .collect()
    }
}

/// An owned libtorrent `settings_pack`.
///
/// Clone-able, `Send` and `Sync` (it is plain data once built). Apply it with
/// [`Session::apply_settings`](crate::Session::apply_settings) or pass it to
/// [`Session::new`](crate::Session::new).
pub struct SettingsPack {
    raw: *mut sys::rlt_settings,
}

// SAFETY: a settings_pack is plain owned data with no thread affinity or shared state; every access goes
// through &self/&mut self, so Rust's aliasing rules cover the rest.
unsafe impl Send for SettingsPack {}
// SAFETY: see above; &self methods only read.
unsafe impl Sync for SettingsPack {}

impl SettingsPack {
    /// libtorrent's default settings.
    pub fn new() -> Self {
        Self::preset(0)
    }

    /// The `min_memory_usage` preset: small caches, few connections.
    pub fn min_memory_usage() -> Self {
        Self::preset(1)
    }

    /// The `high_performance_seed` preset: many connections and large caches for a busy seed box.
    pub fn high_performance_seed() -> Self {
        Self::preset(2)
    }

    fn preset(kind: i32) -> Self {
        // SAFETY: rlt_settings_new returns a fresh owned pack (or null on allocation failure, handled below).
        let raw = unsafe { sys::rlt_settings_new(kind) };
        assert!(!raw.is_null(), "out of memory creating a settings pack");
        SettingsPack { raw }
    }

    pub(crate) fn from_raw(raw: *mut sys::rlt_settings) -> Result<Self> {
        if raw.is_null() {
            Err(lt_error())
        } else {
            Ok(SettingsPack { raw })
        }
    }

    pub(crate) fn as_ptr(&self) -> *const sys::rlt_settings {
        self.raw
    }

    /// Sets a string setting, e.g. [`strings::LISTEN_INTERFACES`].
    ///
    /// <!-- libtorrent:settings_pack::set_str -->
    /// set a configuration option in the settings_pack. `name` is one of the enum values from string_types, int_types or bool_types. They must match the respective type of the set_* function.
    pub fn set_str(&mut self, name: &str, value: &str) -> Result<&mut Self> {
        let (n, v) = (cstring(name)?, cstring(value)?);
        // SAFETY: raw is a live pack owned by self; n and v are valid C strings for the call.
        check(unsafe { sys::rlt_settings_set_str(self.raw, n.as_ptr(), v.as_ptr()) })?;
        Ok(self)
    }

    /// Sets an integer setting, e.g. [`ints::DOWNLOAD_RATE_LIMIT`].
    pub fn set_int(&mut self, name: &str, value: i64) -> Result<&mut Self> {
        let n = cstring(name)?;
        // SAFETY: raw is a live pack owned by self; n is a valid C string for the call.
        check(unsafe { sys::rlt_settings_set_int(self.raw, n.as_ptr(), value) })?;
        Ok(self)
    }

    /// Sets a boolean setting, e.g. [`bools::ENABLE_DHT`].
    pub fn set_bool(&mut self, name: &str, value: bool) -> Result<&mut Self> {
        let n = cstring(name)?;
        // SAFETY: raw is a live pack owned by self; n is a valid C string for the call.
        check(unsafe { sys::rlt_settings_set_bool(self.raw, n.as_ptr(), i32::from(value)) })?;
        Ok(self)
    }

    /// Removes every value from the pack (it then changes nothing when applied).
    ///
    /// <!-- libtorrent:settings_pack::clear -->
    /// clear the settings pack from all settings
    pub fn clear(&mut self) -> &mut Self {
        // SAFETY: raw is a live pack owned by self.
        unsafe { sys::rlt_settings_clear(self.raw) };
        self
    }

    /// Removes the value of one setting from the pack.
    pub fn clear_setting(&mut self, name: &str) -> Result<&mut Self> {
        let n = cstring(name)?;
        // SAFETY: raw is live; n is a valid C string.
        check(unsafe { sys::rlt_settings_clear_name(self.raw, n.as_ptr()) })?;
        Ok(self)
    }

    /// True when this pack holds a value for `i2p_hostname`, so applying it changes the setting (jlibtorrent
    /// `hasI2pHostname`).
    pub fn has_i2p_hostname(&self) -> bool {
        self.has(strings::I2P_HOSTNAME).unwrap_or(false)
    }

    /// True when this pack holds a value for `i2p_port` (jlibtorrent `hasI2pPort`).
    pub fn has_i2p_port(&self) -> bool {
        self.has(ints::I2P_PORT).unwrap_or(false)
    }

    /// True when this pack holds a value for `allow_i2p_mixed` (jlibtorrent `hasAllowI2pMixed`).
    pub fn has_allow_i2p_mixed(&self) -> bool {
        self.has(bools::ALLOW_I2P_MIXED).unwrap_or(false)
    }

    /// True when this pack holds a value for the setting (the defaults pack from [`SettingsPack::new`]
    /// holds all of them).
    pub fn has(&self, name: &str) -> Result<bool> {
        let n = cstring(name)?;
        // SAFETY: raw is live; n is a valid C string.
        match unsafe { sys::rlt_settings_has(self.raw, n.as_ptr()) } {
            -1 => Err(Error::InvalidArgument(format!("unknown setting: {name}"))),
            v => Ok(v == 1),
        }
    }

    /// Reads a string setting.
    ///
    /// <!-- libtorrent:settings_pack::get_str -->
    /// queries the current configuration option from the settings_pack. `name` is one of the enumeration values from string_types, int_types or bool_types. The enum value must match the type of the get_* function. If the specified setting field has not been set, the default value is returned.
    pub fn get_str(&self, name: &str) -> Result<String> {
        let n = cstring(name)?;
        // SAFETY: raw is live; n is valid; the returned string is malloc'd and taken by take_string.
        let p = unsafe { sys::rlt_settings_get_str(self.raw, n.as_ptr()) };
        if p.is_null() {
            return Err(crate::ffi_util::lt_error());
        }
        Ok(take_string(p))
    }

    /// Reads an integer setting.
    pub fn get_int(&self, name: &str) -> Result<i64> {
        let n = cstring(name)?;
        let mut out = 0i64;
        // SAFETY: raw is live; n is valid; out is a valid i64 destination.
        check(unsafe { sys::rlt_settings_get_int(self.raw, n.as_ptr(), &mut out) })?;
        Ok(out)
    }

    /// Reads a boolean setting.
    pub fn get_bool(&self, name: &str) -> Result<bool> {
        let n = cstring(name)?;
        let mut out = 0i32;
        // SAFETY: raw is live; n is valid; out is a valid i32 destination.
        check(unsafe { sys::rlt_settings_get_bool(self.raw, n.as_ptr(), &mut out) })?;
        Ok(out != 0)
    }
}

impl Default for SettingsPack {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for SettingsPack {
    fn clone(&self) -> Self {
        // SAFETY: raw is live; the clone is a fresh owned pack.
        let raw = unsafe { sys::rlt_settings_clone(self.raw) };
        assert!(!raw.is_null(), "out of memory cloning a settings pack");
        SettingsPack { raw }
    }
}

impl Drop for SettingsPack {
    fn drop(&mut self) {
        // SAFETY: raw is owned by self and freed exactly once.
        unsafe { sys::rlt_settings_free(self.raw) }
    }
}

impl std::fmt::Debug for SettingsPack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SettingsPack { .. }")
    }
}
