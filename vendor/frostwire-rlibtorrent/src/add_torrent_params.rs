//! Parameters for adding a torrent: [`AddTorrentParams`], the equivalent of jlibtorrent's `AddTorrentParams`.

use crate::error::{Error, Result};
use crate::ffi_util::{check, check_ptr, cstring, take_bytes, take_string};
use crate::flags::TorrentFlags;
use crate::info_hash::InfoHash;
use crate::peer_networks::PeerNetworks;
use crate::torrent_info::TorrentInfo;
use rlibtorrent_sys as sys;
use std::path::Path;

/// Everything libtorrent needs to add a torrent: where it comes from (a `.torrent`, a magnet link, resume
/// data or a bare info hash), where to save it, flags, trackers, limits.
///
/// The usual starting points are [`AddTorrentParams::from_file`], [`AddTorrentParams::from_magnet`] and
/// [`AddTorrentParams::from_resume_data`]. Pass the result to [`Session::add_torrent`](crate::Session::add_torrent).
///
/// ```
/// use rlibtorrent::{AddTorrentParams, TorrentFlags};
///
/// let mut params = AddTorrentParams::from_magnet(
///     "magnet:?xt=urn:btih:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa&dn=example&tr=http://tracker.invalid/announce",
/// )?;
/// params.set_save_path("/tmp/downloads")?.set_flags(TorrentFlags::PAUSED | TorrentFlags::AUTO_MANAGED);
/// assert_eq!(params.name(), "example");
/// assert_eq!(params.trackers().len(), 1);
/// # Ok::<(), rlibtorrent::Error>(())
/// ```
pub struct AddTorrentParams {
    raw: *mut sys::rlt_atp,
}

// SAFETY: add_torrent_params is plain owned data; mutation needs &mut self.
unsafe impl Send for AddTorrentParams {}
// SAFETY: &self methods only read.
unsafe impl Sync for AddTorrentParams {}

impl AddTorrentParams {
    pub(crate) fn from_raw(raw: *mut sys::rlt_atp) -> Result<Self> {
        check_ptr(raw).map(|raw| AddTorrentParams { raw })
    }

    pub(crate) fn as_ptr(&self) -> *const sys::rlt_atp {
        self.raw
    }

    /// Empty params with libtorrent's defaults (flags: auto managed, update subscribe, apply IP filter).
    pub fn new() -> Self {
        // SAFETY: returns a fresh owned object.
        Self::from_raw(unsafe { sys::rlt_atp_new() })
            .expect("out of memory creating add_torrent_params")
    }

    /// Params for the `.torrent` file at `path`.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self> {
        let p = cstring(&path.as_ref().to_string_lossy())?;
        // SAFETY: p is a valid C string for the call.
        Self::from_raw(unsafe { sys::rlt_atp_load_file(p.as_ptr()) })
    }

    /// Params for the bytes of a `.torrent` file.
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        // SAFETY: data is a valid slice for the call.
        Self::from_raw(unsafe { sys::rlt_atp_load_buffer(data.as_ptr(), data.len()) })
    }

    /// Params for a magnet link (`magnet:?xt=urn:btih:...`, also v2 `urn:btmh:`).
    pub fn from_magnet(uri: &str) -> Result<Self> {
        let u = cstring(uri)?;
        // SAFETY: u is a valid C string for the call.
        Self::from_raw(unsafe { sys::rlt_atp_parse_magnet(u.as_ptr()) })
    }

    /// Params from bencoded resume data (as saved by [`AddTorrentParams::write_resume_data`]).
    pub fn from_resume_data(data: &[u8]) -> Result<Self> {
        // SAFETY: data is a valid slice for the call.
        Self::from_raw(unsafe { sys::rlt_atp_read_resume(data.as_ptr(), data.len()) })
    }

    /// Params for a torrent identified only by its info hash (metadata is fetched from peers).
    pub fn from_info_hash(hash: InfoHash) -> Self {
        let p = Self::new();
        let raw = hash.to_raw();
        // SAFETY: p.raw is live; raw is a valid struct for the call.
        unsafe { sys::rlt_atp_set_info_hash(p.raw, &raw) };
        p
    }

    /// Serialises the params (including progress state, once they came from a save_resume_data alert) as
    /// bencoded resume data.
    pub fn write_resume_data(&self) -> Result<Vec<u8>> {
        // SAFETY: raw is live for &self.
        let v = take_bytes(unsafe { sys::rlt_atp_write_resume(self.raw) });
        if v.is_empty() {
            Err(crate::ffi_util::lt_error())
        } else {
            Ok(v)
        }
    }

    /// Where to save the files.
    pub fn set_save_path(&mut self, path: &str) -> Result<&mut Self> {
        let c = cstring(path)?;
        // SAFETY: raw is live; c is valid for the call (the shim copies it).
        unsafe { sys::rlt_atp_set_save_path(self.raw, c.as_ptr()) };
        Ok(self)
    }

    /// The save path.
    ///
    /// <!-- libtorrent:add_torrent_params::save_path -->
    /// The path to the directory where the torrent is or will be stored.
    ///
    /// .. note:: On windows this path (and other paths) are interpreted as UNC paths. This means they must use backslashes as directory separators and may not contain the special directories "." or "..".
    ///
    /// Setting this to an absolute path performs slightly better than a relative path.
    pub fn save_path(&self) -> String {
        // SAFETY: raw is live for &self.
        take_string(unsafe { sys::rlt_atp_save_path(self.raw) })
    }

    /// Overrides the display name (used before metadata arrives).
    pub fn set_name(&mut self, name: &str) -> Result<&mut Self> {
        let c = cstring(name)?;
        // SAFETY: raw is live; c is valid for the call.
        unsafe { sys::rlt_atp_set_name(self.raw, c.as_ptr()) };
        Ok(self)
    }

    /// The name, empty when unset.
    ///
    /// <!-- libtorrent:add_torrent_params::name -->
    /// in case there's no other name in this torrent, this name will be used. The name out of the torrent_info object takes precedence if available.
    pub fn name(&self) -> String {
        // SAFETY: raw is live for &self.
        take_string(unsafe { sys::rlt_atp_name(self.raw) })
    }

    /// Replaces the torrent flags.
    pub fn set_flags(&mut self, flags: TorrentFlags) -> &mut Self {
        // SAFETY: raw is live.
        unsafe { sys::rlt_atp_set_flags(self.raw, flags.bits()) };
        self
    }

    /// The torrent flags.
    ///
    /// <!-- libtorrent:add_torrent_params::flags -->
    /// flags controlling aspects of this torrent and how it's added. See torrent_flags_t for details.
    ///
    /// .. note:: The `flags` field is initialized with default flags by the constructor. In order to preserve default behavior when clearing or setting other flags, make sure to bitwise OR or in a flag or bitwise AND the inverse of a flag to clear it.
    pub fn flags(&self) -> TorrentFlags {
        // SAFETY: raw is live for &self.
        TorrentFlags(unsafe { sys::rlt_atp_flags(self.raw) })
    }

    /// The info hash (from the metadata when present).
    pub fn info_hash(&self) -> InfoHash {
        // SAFETY: raw is live for &self.
        InfoHash::from_raw(&unsafe { sys::rlt_atp_info_hash(self.raw) })
    }

    /// Supplies the metadata.
    pub fn set_torrent_info(&mut self, info: &TorrentInfo) -> &mut Self {
        // SAFETY: both pointers are live.
        unsafe { sys::rlt_atp_set_tinfo(self.raw, info.as_ptr()) };
        self
    }

    /// The metadata, when the params carry it.
    pub fn torrent_info(&self) -> Option<TorrentInfo> {
        // SAFETY: raw is live for &self.
        let p = unsafe { sys::rlt_atp_tinfo(self.raw) };
        (!p.is_null()).then(|| TorrentInfo::from_raw(p).expect("non-null"))
    }

    /// Adds a tracker in a tier.
    pub fn add_tracker(&mut self, url: &str, tier: i32) -> Result<&mut Self> {
        let c = cstring(url)?;
        // SAFETY: raw is live; c is valid for the call.
        unsafe { sys::rlt_atp_add_tracker(self.raw, c.as_ptr(), tier) };
        Ok(self)
    }

    /// The trackers as (url, tier).
    ///
    /// <!-- libtorrent:add_torrent_params::trackers -->
    /// If the torrent doesn't have a tracker, but relies on the DHT to find peers, the `trackers` can specify tracker URLs for the torrent.
    pub fn trackers(&self) -> Vec<(String, i32)> {
        // SAFETY: raw is live for &self; indices stay below the count.
        unsafe {
            (0..sys::rlt_atp_num_trackers(self.raw))
                .map(|i| {
                    (
                        take_string(sys::rlt_atp_tracker_url(self.raw, i)),
                        sys::rlt_atp_tracker_tier(self.raw, i),
                    )
                })
                .collect()
        }
    }

    /// Adds a web seed (BEP 19 URL seed).
    pub fn add_url_seed(&mut self, url: &str) -> Result<&mut Self> {
        let c = cstring(url)?;
        // SAFETY: raw is live; c is valid for the call.
        unsafe { sys::rlt_atp_add_url_seed(self.raw, c.as_ptr()) };
        Ok(self)
    }

    /// The web seed URLs.
    pub fn url_seeds(&self) -> Vec<String> {
        // SAFETY: raw is live for &self; indices stay below the count.
        unsafe {
            (0..sys::rlt_atp_num_url_seeds(self.raw))
                .map(|i| take_string(sys::rlt_atp_url_seed(self.raw, i)))
                .collect()
        }
    }

    /// Adds a peer to connect to as soon as the torrent starts.
    pub fn add_peer(&mut self, host: &str, port: u16) -> Result<&mut Self> {
        let c = cstring(host)?;
        if host.parse::<std::net::IpAddr>().is_err() {
            return Err(Error::InvalidArgument(format!("not an IP address: {host}")));
        }
        // SAFETY: raw is live; c is valid for the call.
        unsafe { sys::rlt_atp_add_peer(self.raw, c.as_ptr(), i32::from(port)) };
        Ok(self)
    }

    /// Bans a peer from this torrent: it will never be connected to (jlibtorrent `bannedPeers(List)`).
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] when `host` is not an IP address.
    ///
    /// ```
    /// let mut p = rlibtorrent::AddTorrentParams::new();
    /// p.add_banned_peer("192.0.2.7", 6881)?;
    /// assert_eq!(p.banned_peers(), vec![("192.0.2.7".to_string(), 6881)]);
    /// assert!(p.add_banned_peer("not an ip", 1).is_err());
    /// # Ok::<(), rlibtorrent::Error>(())
    /// ```
    pub fn add_banned_peer(&mut self, host: &str, port: u16) -> Result<&mut Self> {
        let c = cstring(host)?;
        // SAFETY: raw is live; c is valid for the call.
        check(unsafe { sys::rlt_atp_add_banned_peer(self.raw, c.as_ptr(), i32::from(port)) })
            .map_err(|_| Error::InvalidArgument(format!("not an IP address: {host}")))?;
        Ok(self)
    }

    /// The banned peers as (address, port) pairs (jlibtorrent `bannedPeers()`).
    ///
    /// <!-- libtorrent:add_torrent_params::banned_peers -->
    /// peers banned from this torrent. They will not be connected to
    pub fn banned_peers(&self) -> Vec<(String, u16)> {
        // SAFETY: raw is live; each index is below the count and `port` is a valid out pointer.
        unsafe {
            (0..sys::rlt_atp_num_banned_peers(self.raw))
                .filter_map(|i| {
                    let mut port = 0i32;
                    let p = sys::rlt_atp_banned_peer(self.raw, i, &mut port);
                    (!p.is_null()).then(|| (take_string(p), port as u16))
                })
                .collect()
        }
    }

    /// The v2 leaf hashes that were verified against the root hash, one `Vec<bool>` per file, from resume
    /// data (jlibtorrent `get_verified_leaf_hashes()`). Empty when the params carry none, which for a v2
    /// torrent with merkle trees means every leaf hash is verified.
    pub fn verified_leaf_hashes(&self) -> Vec<Vec<bool>> {
        // SAFETY: raw is live; the buffer passed has exactly the capacity reported to the call.
        unsafe {
            (0..sys::rlt_atp_num_verified_leaf_files(self.raw))
                .map(|file| {
                    let n =
                        sys::rlt_atp_verified_leaf_hashes(self.raw, file, std::ptr::null_mut(), 0);
                    let mut bits = vec![0u8; n];
                    sys::rlt_atp_verified_leaf_hashes(self.raw, file, bits.as_mut_ptr(), n);
                    bits.into_iter().map(|b| b != 0).collect()
                })
                .collect()
        }
    }

    /// Which peer networks the torrent may use, as set by [`set_peer_networks`](Self::set_peer_networks) or the
    /// flags (jlibtorrent `peerNetworks()`); [`PeerNetworks::Auto`] when neither network flag is set.
    pub fn peer_networks(&self) -> PeerNetworks {
        PeerNetworks::from_flags(self.flags())
    }

    /// Chooses which peer networks the torrent may use: I2P only, clearnet only, both, or the automatic
    /// policy (jlibtorrent `peerNetworks(PeerNetworks)`). Every other flag is kept. The choice is final once the
    /// torrent is added, and it is saved in resume data.
    ///
    /// ```
    /// use rlibtorrent::{AddTorrentParams, PeerNetworks};
    ///
    /// let mut p = AddTorrentParams::new();
    /// p.set_peer_networks(PeerNetworks::I2pOnly);
    /// assert_eq!(p.peer_networks(), PeerNetworks::I2pOnly);
    /// ```
    pub fn set_peer_networks(&mut self, networks: PeerNetworks) -> &mut Self {
        let flags = networks.apply_to(self.flags());
        self.set_flags(flags)
    }

    /// Per-torrent limits: upload and download rate in bytes/s (-1 unlimited), connections, upload slots.
    pub fn set_limits(
        &mut self,
        upload: i32,
        download: i32,
        max_connections: i32,
        max_uploads: i32,
    ) -> &mut Self {
        // SAFETY: raw is live.
        unsafe {
            sys::rlt_atp_set_limits(self.raw, upload, download, max_connections, max_uploads)
        };
        self
    }

    /// Initial per-file priorities (0 skips the file, 4 is normal, 7 is top).
    pub fn set_file_priorities(&mut self, priorities: &[u8]) -> &mut Self {
        // SAFETY: raw is live; the slice is valid for the call (the shim copies it).
        unsafe {
            sys::rlt_atp_set_file_priorities(self.raw, priorities.as_ptr(), priorities.len())
        };
        self
    }

    /// Adds a DHT bootstrap node used for this torrent.
    pub fn add_dht_node(&mut self, host: &str, port: u16) -> Result<&mut Self> {
        let c = cstring(host)?;
        // SAFETY: raw is live; c is valid for the call.
        unsafe { sys::rlt_atp_add_dht_node(self.raw, c.as_ptr(), i32::from(port)) };
        Ok(self)
    }

    /// The DHT bootstrap nodes of the params.
    pub fn dht_nodes(&self) -> Vec<(String, u16)> {
        // SAFETY: raw is live for &self; indices stay below the count.
        unsafe {
            (0..sys::rlt_atp_num_dht_nodes(self.raw))
                .map(|i| {
                    (
                        take_string(sys::rlt_atp_dht_node_host(self.raw, i)),
                        sys::rlt_atp_dht_node_port(self.raw, i) as u16,
                    )
                })
                .collect()
        }
    }

    /// Sets the tracker id sent with announces.
    pub fn set_tracker_id(&mut self, id: &str) -> Result<&mut Self> {
        let c = cstring(id)?;
        // SAFETY: raw is live; c is valid for the call.
        unsafe { sys::rlt_atp_set_tracker_id(self.raw, c.as_ptr()) };
        Ok(self)
    }

    /// The tracker id.
    pub fn tracker_id(&self) -> String {
        // SAFETY: raw is live for &self.
        take_string(unsafe { sys::rlt_atp_tracker_id(self.raw) })
    }

    /// Sets the storage mode (0 allocate, 1 sparse).
    pub fn set_storage_mode(&mut self, mode: i32) -> &mut Self {
        // SAFETY: raw is live.
        unsafe { sys::rlt_atp_set_storage_mode(self.raw, mode) };
        self
    }

    /// The storage mode.
    ///
    /// <!-- libtorrent:add_torrent_params::storage_mode -->
    /// One of the values from storage_mode_t. For more information, see storage-allocation_.
    pub fn storage_mode(&self) -> i32 {
        // SAFETY: raw is live for &self.
        unsafe { sys::rlt_atp_storage_mode(self.raw) }
    }

    /// The libtorrent version the params were created with (for forward compatibility).
    ///
    /// <!-- libtorrent:add_torrent_params::version -->
    /// filled in by the constructor and should be left untouched. It is used for forward binary compatibility.
    pub fn version(&self) -> i32 {
        // SAFETY: raw is live for &self.
        unsafe { sys::rlt_atp_version(self.raw) }
    }

    /// Initial per-piece priorities.
    pub fn set_piece_priorities(&mut self, priorities: &[u8]) -> &mut Self {
        // SAFETY: raw is live; the slice is valid for the call.
        unsafe {
            sys::rlt_atp_set_piece_priorities(self.raw, priorities.as_ptr(), priorities.len())
        };
        self
    }

    /// Total bytes downloaded in earlier sessions (from resume data).
    pub fn total_downloaded(&self) -> i64 {
        // SAFETY: raw is live for &self.
        unsafe { sys::rlt_atp_total_downloaded(self.raw) }
    }

    /// Total bytes uploaded in earlier sessions (from resume data).
    ///
    /// <!-- libtorrent:add_torrent_params::total_uploaded -->
    /// the total number of bytes uploaded and downloaded by this torrent so far.
    pub fn total_uploaded(&self) -> i64 {
        // SAFETY: raw is live for &self.
        unsafe { sys::rlt_atp_total_uploaded(self.raw) }
    }
}

impl Default for AddTorrentParams {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for AddTorrentParams {
    fn clone(&self) -> Self {
        // SAFETY: raw is live for &self.
        Self::from_raw(unsafe { sys::rlt_atp_clone(self.raw) })
            .expect("out of memory cloning add_torrent_params")
    }
}

impl Drop for AddTorrentParams {
    fn drop(&mut self) {
        // SAFETY: raw is owned by self and freed exactly once.
        unsafe { sys::rlt_atp_free(self.raw) }
    }
}

impl std::fmt::Debug for AddTorrentParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AddTorrentParams")
            .field("name", &self.name())
            .field("info_hash", &self.info_hash())
            .field("save_path", &self.save_path())
            .finish()
    }
}
