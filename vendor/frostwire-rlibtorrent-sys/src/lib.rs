//! Raw FFI to libtorrent through the `rlt` C ABI shim.
//!
//! This crate is the unsafe boundary of rlibtorrent: struct layouts that mirror `native/rlt.h`, and
//! the `extern "C"` declarations in [`ffi`] (generated from that header by `tools/gen_sys.py`). Use the
//! safe `rlibtorrent` crate instead of calling anything here directly.
//!
//! The pinned libtorrent and the shim are built from source by `build.rs`; see `docs/BUILD.md`.
#![allow(non_camel_case_types, clippy::missing_safety_doc, missing_docs)]

pub mod ffi;

pub use ffi::*;

macro_rules! opaque {
    ($($(#[$m:meta])* $name:ident),* $(,)?) => {
        $(
            $(#[$m])*
            #[repr(C)]
            pub struct $name {
                _private: [u8; 0],
                _pin: core::marker::PhantomData<(*mut u8, core::marker::PhantomPinned)>,
            }
        )*
    };
}

opaque! {
    /// `lt::settings_pack`.
    rlt_settings,
    /// `shared_ptr<const torrent_info>` plus the .torrent fields that live on `add_torrent_params`.
    rlt_tinfo,
    /// `lt::add_torrent_params`.
    rlt_atp,
    /// `lt::torrent_handle`.
    rlt_torrent,
    /// A batch of converted alerts.
    rlt_alerts,
    /// `lt::session`.
    rlt_session,
    /// A `lt::create_torrent` builder.
    rlt_ct,
    /// A `lt::ip_filter`.
    rlt_ip_filter,
}

/// Progress callback of torrent creation: piece just hashed, total pieces, user pointer.
pub type rlt_progress_fn = unsafe extern "C" fn(i32, i32, *mut core::ffi::c_void);

/// Heap bytes owned by the caller; release with [`rlt_bytes_free`].
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct rlt_bytes {
    /// Start of the buffer, null when `len` is 0.
    pub data: *mut u8,
    /// Length in bytes.
    pub len: usize,
}

/// A v1 and/or v2 info hash.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct rlt_info_hash {
    /// SHA-1 (v1) hash.
    pub v1: [u8; 20],
    /// SHA-256 (v2) hash.
    pub v2: [u8; 32],
    /// Non-zero when `v1` is set.
    pub has_v1: i32,
    /// Non-zero when `v2` is set.
    pub has_v2: i32,
}

/// Snapshot of `lt::torrent_status`; strings are owned, release with [`rlt_torrent_status_clear`].
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct rlt_torrent_status {
    pub handle: *const rlt_torrent,
    pub state: i32,
    pub flags: u64,
    pub progress: f32,
    pub progress_ppm: i32,
    pub error_code: i32,
    pub queue_position: i32,
    pub total_download: i64,
    pub total_upload: i64,
    pub total_payload_download: i64,
    pub total_payload_upload: i64,
    pub total_failed_bytes: i64,
    pub total_redundant_bytes: i64,
    pub total_done: i64,
    pub total: i64,
    pub total_wanted_done: i64,
    pub total_wanted: i64,
    pub all_time_upload: i64,
    pub all_time_download: i64,
    pub added_time: i64,
    pub completed_time: i64,
    pub last_seen_complete: i64,
    pub storage_mode: i32,
    pub download_rate: i32,
    pub upload_rate: i32,
    pub download_payload_rate: i32,
    pub upload_payload_rate: i32,
    pub num_seeds: i32,
    pub num_peers: i32,
    pub num_complete: i32,
    pub num_incomplete: i32,
    pub list_seeds: i32,
    pub list_peers: i32,
    pub connect_candidates: i32,
    pub num_pieces: i32,
    pub distributed_full_copies: i32,
    pub distributed_fraction: i32,
    pub distributed_copies: f32,
    pub block_size: i32,
    pub num_uploads: i32,
    pub num_connections: i32,
    pub uploads_limit: i32,
    pub connections_limit: i32,
    pub up_bandwidth_queue: i32,
    pub down_bandwidth_queue: i32,
    pub seed_rank: i32,
    pub is_seeding: i32,
    pub is_finished: i32,
    pub has_metadata: i32,
    pub has_incoming: i32,
    pub moving_storage: i32,
    pub last_upload: i64,
    pub last_download: i64,
    pub active_duration: i64,
    pub finished_duration: i64,
    pub seeding_duration: i64,
    pub next_announce: i64,
    pub info_hash: rlt_info_hash,
    pub name: *mut core::ffi::c_char,
    pub save_path: *mut core::ffi::c_char,
    pub error: *mut core::ffi::c_char,
    pub current_tracker: *mut core::ffi::c_char,
    pub announcing_to_trackers: i32,
    pub announcing_to_lsd: i32,
    pub announcing_to_dht: i32,
    pub pieces: *mut u8,
    pub n_pieces: usize,
    pub verified_pieces: *mut u8,
    pub n_verified_pieces: usize,
}

/// Snapshot of `lt::peer_info`; pointers belong to the owning alert batch.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct rlt_peer_info {
    pub ip: *mut core::ffi::c_char,
    pub port: i32,
    pub client: *mut core::ffi::c_char,
    pub flags: u32,
    pub source: u32,
    pub down_speed: i32,
    pub up_speed: i32,
    pub payload_down_speed: i32,
    pub payload_up_speed: i32,
    pub total_download: i64,
    pub total_upload: i64,
    pub progress: f32,
    pub connection_type: i32,
    pub num_pieces: i32,
    pub i2p_destination: *mut core::ffi::c_char,
    pub pid: [u8; 20],
}

/// A named alert member: `kind` 0 is an integer in `i`, 1 is a string in `s`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct rlt_field {
    pub name: *const core::ffi::c_char,
    pub kind: i32,
    pub i: i64,
    pub s: *const core::ffi::c_char,
}

/// One alert; see `native/rlt.h` for the slot conventions.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct rlt_alert {
    pub type_: i32,
    pub category: u32,
    pub timestamp_ms: i64,
    pub torrent: *const rlt_torrent,
    pub message: *const core::ffi::c_char,
    pub what: *const core::ffi::c_char,
    pub s0: *const core::ffi::c_char,
    pub s1: *const core::ffi::c_char,
    pub s2: *const core::ffi::c_char,
    pub i0: i64,
    pub i1: i64,
    pub i2: i64,
    pub i3: i64,
    pub i4: i64,
    pub bytes: *const u8,
    pub bytes_len: usize,
    pub statuses: *const rlt_torrent_status,
    pub n_statuses: usize,
    pub params: *const rlt_atp,
    pub peers: *const rlt_peer_info,
    pub n_peers: usize,
    pub fields: *const rlt_field,
    pub n_fields: usize,
    pub torrent2: *const rlt_torrent,
    pub tinfo: *const rlt_tinfo,
}

/// `RLT_SETTING_STRING`.
pub const RLT_SETTING_STRING: i32 = 0;
/// `RLT_SETTING_INT`.
pub const RLT_SETTING_INT: i32 = 1;
/// `RLT_SETTING_BOOL`.
pub const RLT_SETTING_BOOL: i32 = 2;

/// Per-infohash announce state of one tracker endpoint.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct rlt_tracker_ih {
    pub fails: i32,
    pub updating: i32,
    pub is_working: i32,
    pub message: *mut core::ffi::c_char,
    pub last_error: i32,
    pub scrape_complete: i32,
    pub scrape_incomplete: i32,
    pub scrape_downloaded: i32,
    pub next_announce: i64,
    pub min_announce: i64,
}

/// One local endpoint a tracker is announced from.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct rlt_tracker_endpoint {
    pub local_ip: *mut core::ffi::c_char,
    pub local_port: i32,
    pub enabled: i32,
    pub ih: [rlt_tracker_ih; 2],
}

/// An announce entry with its endpoints; release with [`rlt_tracker_info_clear`].
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct rlt_tracker_info {
    pub url: *mut core::ffi::c_char,
    pub tracker_id: *mut core::ffi::c_char,
    pub tier: i32,
    pub fail_limit: i32,
    pub source: i32,
    pub verified: i32,
    pub endpoints: *mut rlt_tracker_endpoint,
    pub n_endpoints: usize,
}

/// Settings of a peer class; release `label` with [`rlt_peer_class_info_clear`].
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct rlt_peer_class_info {
    pub ignore_unchoke_slots: i32,
    pub connection_limit_factor: i32,
    pub label: *mut core::ffi::c_char,
    pub upload_limit: i32,
    pub download_limit: i32,
    pub upload_priority: i32,
    pub download_priority: i32,
}
