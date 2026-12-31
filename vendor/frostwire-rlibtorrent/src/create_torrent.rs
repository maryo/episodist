//! Building `.torrent` files (v1, v2 or hybrid): [`CreateTorrent`], the equivalent of jlibtorrent's
//! `TorrentBuilder` (libtorrent's `create_torrent`).

use crate::error::{Error, Result};
use crate::ffi_util::{cstring, lt_error, take_bytes};
use crate::flags::CreateFlags;
use crate::hash::Sha1Hash;
use rlibtorrent_sys as sys;
use std::path::Path;

/// Builder for a `.torrent` of a file or a directory.
///
/// Hashing the content happens in [`CreateTorrent::build`], which returns the bencoded file. Use
/// [`CreateTorrent::build_with_progress`] to follow the hashing piece by piece.
///
/// ```
/// use rlibtorrent::{CreateTorrent, TorrentInfo};
///
/// let dir = std::env::temp_dir().join("rlibtorrent-doc-create");
/// std::fs::create_dir_all(&dir)?;
/// std::fs::write(dir.join("a.bin"), vec![7u8; 100_000])?;
/// let bytes = CreateTorrent::new()
///     .piece_size(32 * 1024)
///     .tracker("http://tracker.invalid/announce")
///     .comment("hello")
///     .build(&dir)?;
/// let info = TorrentInfo::from_bytes(&bytes)?;
/// assert_eq!(info.comment(), "hello");
/// assert_eq!(info.trackers().len(), 1);
/// # Ok::<(), rlibtorrent::Error>(())
/// ```
#[derive(Debug, Clone, Default)]
pub struct CreateTorrent {
    piece_size: i32,
    flags: CreateFlags,
    trackers: Vec<(String, i32)>,
    web_seeds: Vec<String>,
    nodes: Vec<(String, u16)>,
    collections: Vec<String>,
    similar: Vec<Sha1Hash>,
    comment: Option<String>,
    creator: Option<String>,
    creation_date: Option<i64>,
    private: bool,
}

impl CreateTorrent {
    /// A builder with libtorrent's defaults (piece size chosen from the content size, v1 + v2 hybrid).
    pub fn new() -> Self {
        Self::default()
    }

    /// Piece size in bytes (a power of two, at least 16 KiB); 0 lets libtorrent choose.
    pub fn piece_size(mut self, bytes: i32) -> Self {
        self.piece_size = bytes;
        self
    }

    /// The piece size set so far (0: automatic).
    pub fn get_piece_size(&self) -> i32 {
        self.piece_size
    }

    /// libtorrent create flags, e.g. [`CreateFlags::V1_ONLY`].
    pub fn flags(mut self, flags: CreateFlags) -> Self {
        self.flags = flags;
        self
    }

    /// Adds a tracker in its own tier (the n-th call is tier n).
    pub fn tracker(mut self, url: &str) -> Self {
        let tier = i32::try_from(self.trackers.len()).unwrap_or(i32::MAX);
        self.trackers.push((url.to_string(), tier));
        self
    }

    /// Adds a tracker in an explicit tier.
    pub fn tracker_in_tier(mut self, url: &str, tier: i32) -> Self {
        self.trackers.push((url.to_string(), tier));
        self
    }

    /// The trackers added so far as (url, tier).
    pub fn trackers(&self) -> &[(String, i32)] {
        &self.trackers
    }

    /// Adds a web seed (BEP 19).
    pub fn web_seed(mut self, url: &str) -> Self {
        self.web_seeds.push(url.to_string());
        self
    }

    /// The web seeds added so far.
    pub fn web_seeds(&self) -> &[String] {
        &self.web_seeds
    }

    /// Adds a DHT bootstrap node stored in the torrent.
    pub fn node(mut self, host: &str, port: u16) -> Self {
        self.nodes.push((host.to_string(), port));
        self
    }

    /// The DHT nodes added so far.
    pub fn nodes(&self) -> &[(String, u16)] {
        &self.nodes
    }

    /// Adds a collection name (BEP 38).
    pub fn collection(mut self, name: &str) -> Self {
        self.collections.push(name.to_string());
        self
    }

    /// The collections added so far.
    pub fn collections(&self) -> &[String] {
        &self.collections
    }

    /// Adds a similar torrent by v1 info hash (BEP 38).
    pub fn similar_torrent(mut self, hash: Sha1Hash) -> Self {
        self.similar.push(hash);
        self
    }

    /// The similar torrents added so far.
    pub fn similar_torrents(&self) -> &[Sha1Hash] {
        &self.similar
    }

    /// Sets the comment.
    pub fn comment(mut self, comment: &str) -> Self {
        self.comment = Some(comment.to_string());
        self
    }

    /// The comment, if set.
    pub fn get_comment(&self) -> Option<&str> {
        self.comment.as_deref()
    }

    /// Sets the `created by` field.
    pub fn creator(mut self, creator: &str) -> Self {
        self.creator = Some(creator.to_string());
        self
    }

    /// The creator, if set.
    pub fn get_creator(&self) -> Option<&str> {
        self.creator.as_deref()
    }

    /// Sets the creation time (seconds since the Unix epoch); libtorrent uses now when unset.
    pub fn creation_date(mut self, unix_seconds: i64) -> Self {
        self.creation_date = Some(unix_seconds);
        self
    }

    /// Marks the torrent private (no DHT, PEX or LSD).
    pub fn private(mut self, private: bool) -> Self {
        self.private = private;
        self
    }

    /// True when the torrent will be private.
    pub fn is_private(&self) -> bool {
        self.private
    }

    /// Hashes the file or directory at `path` and returns the bencoded `.torrent`.
    pub fn build(&self, path: impl AsRef<Path>) -> Result<Vec<u8>> {
        self.build_with_progress(path, |_, _| {})
    }

    /// Like [`CreateTorrent::build`], calling `progress(piece, total_pieces)` after each piece is hashed.
    pub fn build_with_progress(
        &self,
        path: impl AsRef<Path>,
        mut progress: impl FnMut(i32, i32),
    ) -> Result<Vec<u8>> {
        let p = cstring(&path.as_ref().to_string_lossy())?;
        // SAFETY: p is a valid C string for the call.
        let ct = unsafe { sys::rlt_ct_new(p.as_ptr(), self.piece_size, self.flags.bits()) };
        if ct.is_null() {
            return Err(lt_error());
        }
        let guard = Builder(ct);
        self.configure(&guard)?;

        extern "C" fn trampoline(piece: i32, total: i32, user: *mut std::ffi::c_void) {
            // SAFETY: user is the `&mut &mut dyn FnMut` created below and alive for the whole generate call.
            let f = unsafe { &mut *(user.cast::<&mut dyn FnMut(i32, i32)>()) };
            f(piece, total);
        }
        let mut dynf: &mut dyn FnMut(i32, i32) = &mut progress;
        // SAFETY: guard.0 is a live builder; trampoline and the pointer to `dynf` outlive the call, and
        // libtorrent calls the callback synchronously on this thread.
        let bytes = take_bytes(unsafe {
            sys::rlt_ct_generate(
                guard.0,
                Some(trampoline),
                (&mut dynf as *mut &mut dyn FnMut(i32, i32)).cast(),
            )
        });
        if bytes.is_empty() {
            return Err(match lt_error() {
                Error::Libtorrent(m) if m.is_empty() => {
                    Error::Libtorrent("torrent creation failed".into())
                }
                e => e,
            });
        }
        Ok(bytes)
    }

    fn configure(&self, b: &Builder) -> Result<()> {
        let c = b.0;
        for (url, tier) in &self.trackers {
            let u = cstring(url)?;
            // SAFETY: c is live; u is valid for the call (copied by the shim).
            unsafe { sys::rlt_ct_add_tracker(c, u.as_ptr(), *tier) };
        }
        for url in &self.web_seeds {
            let u = cstring(url)?;
            // SAFETY: as above.
            unsafe { sys::rlt_ct_add_url_seed(c, u.as_ptr()) };
        }
        for (host, port) in &self.nodes {
            let h = cstring(host)?;
            // SAFETY: as above.
            unsafe { sys::rlt_ct_add_node(c, h.as_ptr(), i32::from(*port)) };
        }
        for name in &self.collections {
            let n = cstring(name)?;
            // SAFETY: as above.
            unsafe { sys::rlt_ct_add_collection(c, n.as_ptr()) };
        }
        for h in &self.similar {
            // SAFETY: c is live; the hash is 20 readable bytes.
            unsafe { sys::rlt_ct_add_similar_torrent(c, h.0.as_ptr()) };
        }
        if let Some(s) = &self.comment {
            let s = cstring(s)?;
            // SAFETY: as above.
            unsafe { sys::rlt_ct_set_comment(c, s.as_ptr()) };
        }
        if let Some(s) = &self.creator {
            let s = cstring(s)?;
            // SAFETY: as above.
            unsafe { sys::rlt_ct_set_creator(c, s.as_ptr()) };
        }
        if let Some(t) = self.creation_date {
            // SAFETY: c is live.
            unsafe { sys::rlt_ct_set_creation_date(c, t) };
        }
        // SAFETY: c is live.
        unsafe { sys::rlt_ct_set_private(c, i32::from(self.private)) };
        Ok(())
    }
}

struct Builder(*mut sys::rlt_ct);

impl Drop for Builder {
    fn drop(&mut self) {
        // SAFETY: the builder is owned here and freed exactly once.
        unsafe { sys::rlt_ct_free(self.0) }
    }
}
