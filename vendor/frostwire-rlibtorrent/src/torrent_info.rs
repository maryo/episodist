//! Immutable torrent metadata: [`TorrentInfo`], the equivalent of jlibtorrent's `TorrentInfo` (with [`FileEntry`] and
//! [`Tracker`] for its files and announce URLs; the file layout is a [`crate::files::FileStorage`]).

use crate::error::{Error, Result};
use crate::ffi_util::{check_ptr, cstring, take_bytes, take_string};
use crate::hash::Sha1Hash;
use crate::info_hash::InfoHash;
use rlibtorrent_sys as sys;
use std::path::Path;

/// One file of a torrent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    /// Path relative to the save path, using `/` separators, including the torrent's root directory.
    pub path: String,
    /// File name without directories.
    pub name: String,
    /// Size in bytes.
    pub size: i64,
    /// Offset of the file in the torrent's contiguous byte space.
    pub offset: i64,
    /// libtorrent's file flags (pad file, hidden, executable, symlink).
    pub flags: u8,
}

/// A tracker of a torrent with its tier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tracker {
    /// The announce URL.
    pub url: String,
    /// Tier: trackers of a lower tier are tried first.
    pub tier: u8,
}

/// A parsed `.torrent` (the metadata of a torrent).
///
/// Holds a reference-counted native `torrent_info`, so it stays valid after the torrent it came from is
/// removed from its session (the lesson of jlibtorrent's `torrent_info_ref`). Cloning is cheap.
///
/// libtorrent 2.1 keeps the fields outside the info dictionary (trackers, comment, creator, creation date,
/// DHT nodes, web seeds) beside the metadata; they are present when the `TorrentInfo` was parsed from a
/// file or buffer, and empty when it was taken from a live [`TorrentHandle`](crate::TorrentHandle).
///
/// ```
/// use rlibtorrent::{CreateTorrent, TorrentInfo};
///
/// let dir = std::env::temp_dir().join("rlibtorrent-doc-torrent-info");
/// std::fs::create_dir_all(&dir)?;
/// std::fs::write(dir.join("hello.txt"), vec![b'x'; 40_000])?;
/// let bytes = CreateTorrent::new().piece_size(16 * 1024).build(&dir)?;
/// let info = TorrentInfo::from_bytes(&bytes)?;
/// assert_eq!(info.name(), "rlibtorrent-doc-torrent-info");
/// assert_eq!(info.num_files(), 1);
/// assert_eq!(info.total_size(), 40_000);
/// assert_eq!(info.num_pieces(), 3);
/// # Ok::<(), rlibtorrent::Error>(())
/// ```
pub struct TorrentInfo {
    raw: *mut sys::rlt_tinfo,
}

// SAFETY: the native object is an immutable shared_ptr<const torrent_info> plus plain data; const access
// from several threads is safe, and the shared_ptr control block is atomic.
unsafe impl Send for TorrentInfo {}
// SAFETY: see above; every method takes &self and only reads.
unsafe impl Sync for TorrentInfo {}

/// Limits applied while parsing a `.torrent` (jlibtorrent's `load_torrent_limits`). The defaults are
/// libtorrent's.
///
/// ```
/// let l = rlibtorrent::LoadTorrentLimits::default();
/// assert_eq!(l.max_buffer_size, 10_000_000);
/// assert_eq!(l.max_pieces, 0x200000);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadTorrentLimits {
    /// The largest `.torrent` file accepted, in bytes.
    pub max_buffer_size: i32,
    /// The most pieces a torrent may have.
    pub max_pieces: i32,
    /// The deepest bencode nesting accepted.
    pub max_decode_depth: i32,
    /// The most bencode tokens accepted.
    pub max_decode_tokens: i32,
    /// The most duplicate file names accepted (libtorrent renames duplicates, up to this many).
    pub max_duplicate_filenames: i32,
    /// The deepest directory nesting of a file path accepted.
    pub max_directory_depth: i32,
}

impl Default for LoadTorrentLimits {
    fn default() -> Self {
        LoadTorrentLimits {
            max_buffer_size: 10_000_000,
            max_pieces: 0x200000,
            max_decode_depth: 100,
            max_decode_tokens: 3_000_000,
            max_duplicate_filenames: 500,
            max_directory_depth: 100,
        }
    }
}

impl TorrentInfo {
    pub(crate) fn from_raw(raw: *mut sys::rlt_tinfo) -> Result<Self> {
        check_ptr(raw).map(|raw| TorrentInfo { raw })
    }

    pub(crate) fn as_ptr(&self) -> *const sys::rlt_tinfo {
        self.raw
    }

    /// Parses the bytes of a `.torrent` file.
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        // SAFETY: data is a valid readable slice for the call.
        Self::from_raw(unsafe { sys::rlt_tinfo_from_buffer(data.as_ptr(), data.len()) })
    }

    /// Parses the bytes of a `.torrent` file under explicit limits (jlibtorrent's `load_torrent_limits`).
    ///
    /// Use it for torrents from untrusted sources, to cap memory and decode work below libtorrent's defaults.
    /// `max_buffer_size` is not applied to buffers (libtorrent checks it only when reading a file); see
    /// [`from_file_with_limits`](Self::from_file_with_limits).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Libtorrent`](crate::Error) when the data is not a valid torrent or exceeds a limit.
    ///
    /// ```
    /// use rlibtorrent::{LoadTorrentLimits, TorrentInfo};
    ///
    /// let limits = LoadTorrentLimits { max_decode_depth: 1, ..LoadTorrentLimits::default() };
    /// assert!(TorrentInfo::from_bytes_with_limits(b"d4:infod4:name1:aee", &limits).is_err());
    /// ```
    pub fn from_bytes_with_limits(data: &[u8], limits: &LoadTorrentLimits) -> Result<Self> {
        // SAFETY: data is a valid readable slice for the call.
        Self::from_raw(unsafe {
            sys::rlt_tinfo_from_buffer_limits(
                data.as_ptr(),
                data.len(),
                limits.max_buffer_size,
                limits.max_pieces,
                limits.max_decode_depth,
                limits.max_decode_tokens,
                limits.max_duplicate_filenames,
                limits.max_directory_depth,
            )
        })
    }

    /// Reads and parses a `.torrent` file under explicit limits; unlike [`from_bytes_with_limits`], this also
    /// enforces `max_buffer_size` (libtorrent applies that limit to files only).
    ///
    /// [`from_bytes_with_limits`]: Self::from_bytes_with_limits
    ///
    /// # Errors
    ///
    /// Returns [`Error::Libtorrent`](crate::Error) when the file is missing, invalid or exceeds a limit.
    pub fn from_file_with_limits(
        path: impl AsRef<Path>,
        limits: &LoadTorrentLimits,
    ) -> Result<Self> {
        let p = cstring(&path.as_ref().to_string_lossy())?;
        // SAFETY: p is a valid C string for the call.
        Self::from_raw(unsafe {
            sys::rlt_tinfo_from_file_limits(
                p.as_ptr(),
                limits.max_buffer_size,
                limits.max_pieces,
                limits.max_decode_depth,
                limits.max_decode_tokens,
                limits.max_duplicate_filenames,
                limits.max_directory_depth,
            )
        })
    }

    /// Reads and parses a `.torrent` file.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self> {
        let p = cstring(&path.as_ref().to_string_lossy())?;
        // SAFETY: p is a valid C string for the call.
        Self::from_raw(unsafe { sys::rlt_tinfo_from_file(p.as_ptr()) })
    }

    /// The torrent name (the root directory for multi-file torrents).
    ///
    /// <!-- libtorrent:torrent_info::name -->
    /// `name()` returns the name of the torrent. name contains UTF-8 encoded string.
    pub fn name(&self) -> String {
        // SAFETY: raw is live for &self.
        take_string(unsafe { sys::rlt_tinfo_name(self.raw) })
    }

    /// The comment, empty when absent.
    pub fn comment(&self) -> String {
        // SAFETY: raw is live for &self.
        take_string(unsafe { sys::rlt_tinfo_comment(self.raw) })
    }

    /// The `created by` field, empty when absent.
    pub fn creator(&self) -> String {
        // SAFETY: raw is live for &self.
        take_string(unsafe { sys::rlt_tinfo_creator(self.raw) })
    }

    /// Creation time in seconds since the Unix epoch, 0 when absent.
    pub fn creation_date(&self) -> i64 {
        // SAFETY: raw is live for &self.
        unsafe { sys::rlt_tinfo_creation_date(self.raw) }
    }

    /// Total size of all files in bytes.
    ///
    /// <!-- libtorrent:torrent_info::total_size -->
    /// `total_size()` returns the total number of bytes the torrent-file represents. Note that this is the number of pieces times the piece size (modulo the last piece possibly being smaller). With pad files, the total size will be larger than the sum of all (regular) file sizes.
    pub fn total_size(&self) -> i64 {
        // SAFETY: raw is live for &self.
        unsafe { sys::rlt_tinfo_total_size(self.raw) }
    }

    /// Piece length in bytes.
    ///
    /// <!-- libtorrent:torrent_info::piece_length -->
    /// `piece_length()` and `num_pieces()` returns the number of byte for each piece and the total number of pieces, respectively. The difference between `piece_size()` and `piece_length()` is that `piece_size()` takes the piece index as argument and gives you the exact size of that piece. It will always be the same as `piece_length()` except in the case of the last piece, which may be smaller.
    pub fn piece_length(&self) -> i32 {
        // SAFETY: raw is live for &self.
        unsafe { sys::rlt_tinfo_piece_length(self.raw) }
    }

    /// Number of pieces.
    pub fn num_pieces(&self) -> i32 {
        // SAFETY: raw is live for &self.
        unsafe { sys::rlt_tinfo_num_pieces(self.raw) }
    }

    /// Size of one piece (the last piece is usually shorter), 0 for an out of range index.
    ///
    /// <!-- libtorrent:torrent_info::piece_size -->
    /// returns the piece size of file with `index`. This will be the same as piece_length(), except for the last piece, which may be shorter.
    pub fn piece_size(&self, piece: i32) -> i32 {
        // SAFETY: raw is live for &self.
        unsafe { sys::rlt_tinfo_piece_size(self.raw, piece) }
    }

    /// Number of files.
    ///
    /// <!-- libtorrent:torrent_info::num_files -->
    /// If you need index-access to files you can use the `num_files()` along with the `file_path()`, `file_size()`-family of functions to access files using indices.
    pub fn num_files(&self) -> i32 {
        // SAFETY: raw is live for &self.
        unsafe { sys::rlt_tinfo_num_files(self.raw) }
    }

    /// True for private torrents (no DHT, PEX or LSD).
    pub fn is_private(&self) -> bool {
        // SAFETY: raw is live for &self.
        unsafe { sys::rlt_tinfo_is_private(self.raw) != 0 }
    }

    /// True when the torrent only uses I2P trackers and web seeds.
    ///
    /// <!-- libtorrent:torrent_info::is_i2p -->
    /// returns true if this is an i2p torrent. This is determined by whether or not it has a tracker whose URL domain name ends with ".i2p". i2p torrents disable the DHT and local peer discovery as well as talking to peers over anything other than the i2p network. This is not reliably set for torrents created via resume data or magnet links. Prefer using torrent::is_i2p() instead.
    pub fn is_i2p(&self) -> bool {
        // SAFETY: raw is live for &self.
        unsafe { sys::rlt_tinfo_is_i2p(self.raw) != 0 }
    }

    /// The info hash (v1, v2 or both).
    ///
    /// <!-- libtorrent:torrent_info::info_hash -->
    /// returns the info-hash of the torrent. For BitTorrent v2 support, use `info_hashes()` to get an object that may hold both a v1 and v2 info-hash
    pub fn info_hash(&self) -> InfoHash {
        // SAFETY: raw is live for &self.
        InfoHash::from_raw(&unsafe { sys::rlt_tinfo_info_hash(self.raw) })
    }

    /// A `.torrent` file for this metadata: the info dictionary (byte for byte, so the info hash is
    /// unchanged) and the first tracker as `announce` when there is one.
    pub fn to_torrent_bytes(&self) -> Vec<u8> {
        let info = self.metadata();
        let mut out = b"d".to_vec();
        if let Some(t) = self.trackers().first() {
            out.extend_from_slice(format!("8:announce{}:{}", t.url.len(), t.url).as_bytes());
        }
        out.extend_from_slice(b"4:info");
        out.extend_from_slice(&info);
        out.push(b'e');
        out
    }

    /// The raw bencoded info dictionary (the "metadata" of ut_metadata).
    pub fn metadata(&self) -> Vec<u8> {
        // SAFETY: raw is live for &self; take_bytes frees the shim buffer.
        take_bytes(unsafe { sys::rlt_tinfo_metadata(self.raw) })
    }

    /// The SHA-1 hash of a piece (v1 torrents).
    ///
    /// <!-- libtorrent:torrent_info::hash_for_piece -->
    /// `hash_for_piece()` takes a piece-index and returns the 20-bytes sha1-hash for that piece. `hash_for_piece_ptr()` returns a pointer to the 20 byte sha1 digest for the piece. Note that the string is not 0-terminated.
    pub fn hash_for_piece(&self, piece: i32) -> Result<[u8; 20]> {
        if piece < 0 || piece >= self.num_pieces() {
            return Err(Error::InvalidArgument(format!(
                "piece {piece} out of range"
            )));
        }
        // SAFETY: raw is live for &self.
        let v = take_bytes(unsafe { sys::rlt_tinfo_hash_for_piece(self.raw, piece) });
        v.try_into()
            .map_err(|_| Error::Libtorrent("torrent has no v1 piece hashes".into()))
    }

    /// The file at an index.
    pub fn file(&self, index: i32) -> Result<FileEntry> {
        if index < 0 || index >= self.num_files() {
            return Err(Error::InvalidArgument(format!("file {index} out of range")));
        }
        // SAFETY: raw is live for &self and index is in range.
        unsafe {
            Ok(FileEntry {
                path: take_string(sys::rlt_tinfo_file_path(self.raw, index)),
                name: take_string(sys::rlt_tinfo_file_name(self.raw, index)),
                size: sys::rlt_tinfo_file_size(self.raw, index),
                offset: sys::rlt_tinfo_file_offset(self.raw, index),
                flags: sys::rlt_tinfo_file_flags(self.raw, index) as u8,
            })
        }
    }

    /// All files in order.
    pub fn files(&self) -> Vec<FileEntry> {
        (0..self.num_files())
            .filter_map(|i| self.file(i).ok())
            .collect()
    }

    /// The trackers stored in the `.torrent`.
    pub fn trackers(&self) -> Vec<Tracker> {
        // SAFETY: raw is live for &self and the index stays below the count.
        unsafe {
            (0..sys::rlt_tinfo_num_trackers(self.raw))
                .map(|i| Tracker {
                    url: take_string(sys::rlt_tinfo_tracker_url(self.raw, i)),
                    tier: sys::rlt_tinfo_tracker_tier(self.raw, i) as u8,
                })
                .collect()
        }
    }

    /// The web seed URLs stored in the `.torrent`.
    pub fn web_seeds(&self) -> Vec<String> {
        // SAFETY: raw is live for &self and the index stays below the count.
        unsafe {
            (0..sys::rlt_tinfo_num_web_seeds(self.raw))
                .map(|i| take_string(sys::rlt_tinfo_web_seed_url(self.raw, i)))
                .collect()
        }
    }

    /// Maps a byte range inside a piece to the files it covers: (file index, offset in file, size).
    ///
    /// <!-- libtorrent:torrent_info::map_block -->
    /// This function will map a piece index, a byte offset within that piece and a size (in bytes) into the corresponding files with offsets where that data for that piece is supposed to be stored. See file_slice.
    pub fn map_block(&self, piece: i32, offset: i64, size: i32) -> Vec<(i32, i64, i32)> {
        let mut out = [0i64; 3 * 64];
        // SAFETY: raw is live; out has room for the 64 triples offered.
        let n = unsafe {
            sys::rlt_tinfo_map_block(self.raw, piece, offset, size, out.as_mut_ptr(), 64)
        };
        (0..n.min(64))
            .map(|i| (out[i * 3] as i32, out[i * 3 + 1], out[i * 3 + 2] as i32))
            .collect()
    }

    /// Maps a range of a file to a piece range: (piece, start in piece, length).
    ///
    /// <!-- libtorrent:torrent_info::map_file -->
    /// This function will map a range in a specific file into a range in the torrent. The `file_offset` parameter is the offset in the file, given in bytes, where 0 is the start of the file. See peer_request.
    ///
    /// The input range is assumed to be valid within the torrent. `file_offset` + `size` is not allowed to be greater than the file size. `file_index` must refer to a valid file, i.e. it cannot be &gt;= `num_files()`.
    pub fn map_file(&self, file: i32, offset: i64, size: i32) -> Result<(i32, i32, i32)> {
        if file < 0 || file >= self.num_files() {
            return Err(Error::InvalidArgument(format!("file {file} out of range")));
        }
        let mut out = [0i32; 3];
        // SAFETY: raw is live; out holds three i32.
        crate::ffi_util::check(unsafe {
            sys::rlt_tinfo_map_file(self.raw, file, offset, size, out.as_mut_ptr())
        })?;
        Ok((out[0], out[1], out[2]))
    }

    /// The piece size to use for requests (the last piece may be shorter than the piece length).
    ///
    /// <!-- libtorrent:torrent_info::piece_size_for_req -->
    /// returns the piece size appropriate for computing request lengths. for v2-only torrents, pieces at the end of files may be shorter than the main piece size. For v1 and hybrid torrents, piece sizes must be full (except for the last piece) in order to correctly compute the piece hash. Note: this is not a trivial accessor. For v2-only torrents it calls file_storage::piece_size2(), which performs an O(log n) upper_bound over the file list to find the file boundary that may shorten the piece. Cache the result when calling it repeatedly for the same piece in a hot path.
    pub fn piece_size_for_req(&self, piece: i32) -> i32 {
        // SAFETY: raw is live for &self.
        unsafe { sys::rlt_tinfo_piece_size_for_req(self.raw, piece) }
    }

    /// A magnet link for this torrent (info hash, name and trackers).
    pub fn make_magnet_uri(&self) -> String {
        // SAFETY: raw is live for &self.
        take_string(unsafe { sys::rlt_tinfo_make_magnet(self.raw) })
    }

    /// The collections this torrent belongs to (BEP 38, mutable torrents); jlibtorrent `collections()`.
    ///
    /// Both the `collections` key inside the info dictionary and the one outside of it are included.
    pub fn collections(&self) -> Vec<String> {
        // SAFETY: raw is live for &self and the index stays below the count.
        unsafe {
            (0..sys::rlt_tinfo_num_collections(self.raw))
                .map(|i| take_string(sys::rlt_tinfo_collection(self.raw, i)))
                .collect()
        }
    }

    /// The info hashes of torrents with identical content (BEP 38, mutable torrents); jlibtorrent
    /// `similarTorrents()`.
    ///
    /// <!-- libtorrent:torrent_info::similar_torrents -->
    /// These two functions are related to BEP 38 (mutable torrents). The vectors returned from these correspond to the "similar" and "collections" keys in the .torrent file. Both info-hashes and collections from within the info-dict and from outside of it are included.
    pub fn similar_torrents(&self) -> Vec<Sha1Hash> {
        // SAFETY: raw is live for &self, the index stays below the count and out has the 20 bytes the call fills.
        unsafe {
            (0..sys::rlt_tinfo_num_similar_torrents(self.raw))
                .filter_map(|i| {
                    let mut out = [0u8; 20];
                    (sys::rlt_tinfo_similar_torrent(self.raw, i, out.as_mut_ptr()) == 0)
                        .then_some(Sha1Hash(out))
                })
                .collect()
        }
    }

    /// The DHT bootstrap nodes (host, port) stored in the `.torrent`.
    pub fn nodes(&self) -> Vec<(String, u16)> {
        // SAFETY: raw is live for &self and the index stays below the count.
        unsafe {
            (0..sys::rlt_tinfo_num_nodes(self.raw))
                .map(|i| {
                    (
                        take_string(sys::rlt_tinfo_node_host(self.raw, i)),
                        sys::rlt_tinfo_node_port(self.raw, i) as u16,
                    )
                })
                .collect()
        }
    }
}

impl Clone for TorrentInfo {
    fn clone(&self) -> Self {
        // SAFETY: raw is live for &self; the clone shares the immutable metadata.
        let raw = unsafe { sys::rlt_tinfo_clone(self.raw) };
        assert!(!raw.is_null(), "out of memory cloning torrent info");
        TorrentInfo { raw }
    }
}

impl Drop for TorrentInfo {
    fn drop(&mut self) {
        // SAFETY: raw is owned by self and freed exactly once.
        unsafe { sys::rlt_tinfo_free(self.raw) }
    }
}

impl std::fmt::Debug for TorrentInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TorrentInfo")
            .field("name", &self.name())
            .field("info_hash", &self.info_hash())
            .field("total_size", &self.total_size())
            .finish()
    }
}
