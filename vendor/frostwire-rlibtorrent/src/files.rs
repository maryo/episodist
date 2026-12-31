//! File layout views: [`FileStorage`], [`FileSlice`] and [`PeerRequest`], the equivalents of jlibtorrent's
//! `FileStorage`, `FileSlice` and `PeerRequest`, plus [`PieceBitfield`] (jlibtorrent's `PieceIndexBitfield`) and
//! [`PiecesTracker`].

use crate::error::{Error, Result};
use crate::torrent_info::{FileEntry, TorrentInfo};

/// File flag: the file is a pad file inserted for piece alignment.
pub const FLAG_PAD_FILE: u8 = 1;
/// File flag: the file is hidden.
pub const FLAG_HIDDEN: u8 = 2;
/// File flag: the file is executable.
pub const FLAG_EXECUTABLE: u8 = 4;
/// File flag: the file is a symlink.
pub const FLAG_SYMLINK: u8 = 8;

/// The part of a file covered by a byte range (result of mapping a piece range to files).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileSlice {
    /// Index of the file.
    ///
    /// <!-- libtorrent:file_slice::file_index -->
    /// the index of the file
    pub file_index: i32,
    /// Offset inside the file.
    ///
    /// <!-- libtorrent:file_slice::offset -->
    /// the offset from the start of the file, in bytes
    pub offset: i64,
    /// Number of bytes.
    ///
    /// <!-- libtorrent:file_slice::size -->
    /// the size of the window, in bytes
    pub size: i32,
}

/// A byte range inside a piece (result of mapping a file range to pieces).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerRequest {
    /// Piece index.
    ///
    /// <!-- libtorrent:peer_request::piece -->
    /// The index of the piece in which the range starts.
    pub piece: i32,
    /// Start offset inside the piece.
    ///
    /// <!-- libtorrent:peer_request::start -->
    /// The byte offset within that piece where the range starts.
    pub start: i32,
    /// Length in bytes.
    ///
    /// <!-- libtorrent:peer_request::length -->
    /// The size of the range, in bytes.
    pub length: i32,
}

/// A read-only view of a torrent's file layout.
///
/// Building new layouts is [`CreateTorrent`](crate::CreateTorrent)'s job (it walks a directory); this view
/// only reads what a parsed torrent already has.
///
/// ```
/// use rlibtorrent::{CreateTorrent, TorrentInfo};
/// use rlibtorrent::files::FileStorage;
///
/// let dir = std::env::temp_dir().join("rlibtorrent-doc-files");
/// std::fs::create_dir_all(&dir)?;
/// std::fs::write(dir.join("x.bin"), vec![1u8; 20_000])?;
/// let info = TorrentInfo::from_bytes(&CreateTorrent::new().build(&dir)?)?;
/// let fs = FileStorage::new(&info);
/// assert_eq!(fs.name(), "rlibtorrent-doc-files");
/// assert!(fs.num_files() >= 1);
/// assert_eq!(fs.file_index_at_offset(0), Some(0));
/// # Ok::<(), rlibtorrent::Error>(())
/// ```
#[derive(Debug, Clone)]
pub struct FileStorage {
    info: TorrentInfo,
    files: Vec<FileEntry>,
}

impl FileStorage {
    /// The layout of a torrent.
    pub fn new(info: &TorrentInfo) -> Self {
        FileStorage {
            info: info.clone(),
            files: info.files(),
        }
    }

    /// The torrent this view reads.
    pub fn torrent_info(&self) -> &TorrentInfo {
        &self.info
    }

    /// Always true: a view exists only for a parsed torrent.
    ///
    /// <!-- libtorrent:file_storage::is_valid -->
    /// returns true if the piece length has been initialized on the file_storage. This is typically taken as a proxy of whether the file_storage as a whole is initialized or not.
    pub fn is_valid(&self) -> bool {
        true
    }

    /// Torrent name (root directory for multi-file torrents).
    pub fn name(&self) -> String {
        self.info.name()
    }

    /// Number of files, pad files included.
    ///
    /// <!-- libtorrent:file_storage::num_files -->
    /// returns the number of files in the file_storage
    pub fn num_files(&self) -> i32 {
        self.info.num_files()
    }

    /// Total size of all files.
    ///
    /// <!-- libtorrent:file_storage::total_size -->
    /// returns the total number of bytes all the files in this torrent spans including pad files
    pub fn total_size(&self) -> i64 {
        self.info.total_size()
    }

    /// Piece length.
    pub fn piece_length(&self) -> i32 {
        self.info.piece_length()
    }

    /// Number of pieces.
    pub fn num_pieces(&self) -> i32 {
        self.info.num_pieces()
    }

    /// Size of a piece.
    ///
    /// <!-- libtorrent:file_storage::piece_size -->
    /// returns the piece size of `index`. This will be the same as piece_length(), except for the last piece, which may be shorter.
    pub fn piece_size(&self, piece: i32) -> i32 {
        self.info.piece_size(piece)
    }

    fn entry(&self, file: i32) -> Result<&FileEntry> {
        usize::try_from(file)
            .ok()
            .and_then(|i| self.files.get(i))
            .ok_or_else(|| Error::InvalidArgument(format!("file {file} out of range")))
    }

    /// Path of a file relative to the save path.
    pub fn file_path(&self, file: i32) -> Result<&str> {
        self.entry(file).map(|e| e.path.as_str())
    }

    /// Path of a file below `save_path`.
    ///
    /// <!-- libtorrent:file_storage::file_absolute_path -->
    /// returns true if the file at the specified index has been renamed to have an absolute path, i.e. is not anchored in the save path of the torrent.
    pub fn file_absolute_path(&self, file: i32, save_path: &str) -> Result<String> {
        self.entry(file)
            .map(|e| format!("{}/{}", save_path.trim_end_matches('/'), e.path))
    }

    /// File name without directories.
    pub fn file_name(&self, file: i32) -> Result<&str> {
        self.entry(file).map(|e| e.name.as_str())
    }

    /// File size.
    pub fn file_size(&self, file: i32) -> Result<i64> {
        self.entry(file).map(|e| e.size)
    }

    /// Offset of the file in the torrent's byte space.
    pub fn file_offset(&self, file: i32) -> Result<i64> {
        self.entry(file).map(|e| e.offset)
    }

    /// The file flags ([`FLAG_PAD_FILE`], ...).
    ///
    /// <!-- libtorrent:file_storage::file_flags -->
    /// returns a bitmask of flags from file_flags_t that apply to file at `index`.
    pub fn file_flags(&self, file: i32) -> Result<u8> {
        self.entry(file).map(|e| e.flags)
    }

    /// True when the file is a pad file.
    pub fn pad_file_at(&self, file: i32) -> Result<bool> {
        self.file_flags(file).map(|f| f & FLAG_PAD_FILE != 0)
    }

    /// The file that contains a byte offset of the torrent.
    ///
    /// <!-- libtorrent:file_storage::file_index_at_offset -->
    /// returns the index of the file at the given offset or piece in the torrent
    pub fn file_index_at_offset(&self, offset: i64) -> Option<i32> {
        if offset < 0 {
            return None;
        }
        self.files
            .iter()
            .position(|f| offset >= f.offset && offset < f.offset + f.size)
            .and_then(|i| i32::try_from(i).ok())
    }

    /// The files covered by `size` bytes at `offset` of a piece.
    ///
    /// <!-- libtorrent:file_storage::map_block -->
    /// returns a list of file_slice objects representing the portions of files the specified piece index, byte offset and size range overlaps. this is the inverse mapping of map_file().
    ///
    /// Preconditions of this function is that the input range is within the torrents address space. `piece` may not be negative and
    ///
    /// `piece` * piece_size + `offset` + `size`
    ///
    /// may not exceed the total size of the torrent.
    pub fn map_block(&self, piece: i32, offset: i64, size: i32) -> Vec<FileSlice> {
        self.info
            .map_block(piece, offset, size)
            .into_iter()
            .map(|(file_index, offset, size)| FileSlice {
                file_index,
                offset,
                size,
            })
            .collect()
    }

    /// The piece range covering `size` bytes at `offset` of a file.
    ///
    /// <!-- libtorrent:file_storage::map_file -->
    /// returns a peer_request representing the piece index, byte offset and size the specified file range overlaps. This is the inverse mapping over map_block(). Note that the `peer_request` return type is meant to hold bittorrent block requests, which may not be larger than 16 kiB. Mapping a range larger than that may return an overflown integer.
    pub fn map_file(&self, file: i32, offset: i64, size: i32) -> Result<PeerRequest> {
        self.info
            .map_file(file, offset, size)
            .map(|(piece, start, length)| PeerRequest {
                piece,
                start,
                length,
            })
    }

    /// Every file in order.
    pub fn files(&self) -> &[FileEntry] {
        &self.files
    }
}

/// A growable bit set indexed by piece (jlibtorrent `PieceIndexBitfield`).
///
/// ```
/// use rlibtorrent::files::PieceBitfield;
///
/// let mut b = PieceBitfield::new(10);
/// b.set_bit(3);
/// b.set_bit(7);
/// assert_eq!(b.count(), 2);
/// assert_eq!(b.find_first_set(), Some(3));
/// assert_eq!(b.find_last_clear(), Some(9));
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PieceBitfield {
    bits: Vec<bool>,
}

impl PieceBitfield {
    /// A bitfield of `size` cleared bits.
    pub fn new(size: usize) -> Self {
        PieceBitfield {
            bits: vec![false; size],
        }
    }

    /// From a status' bool vector.
    pub fn from_bools(bits: Vec<bool>) -> Self {
        PieceBitfield { bits }
    }

    /// Number of bits.
    ///
    /// <!-- libtorrent:bitfield::size -->
    /// returns the size of the bitfield in bits.
    pub fn size(&self) -> usize {
        self.bits.len()
    }

    /// True when it has no bits at all.
    pub fn is_empty(&self) -> bool {
        self.bits.is_empty()
    }

    /// Resizes, filling new bits with `value`.
    ///
    /// <!-- libtorrent:bitfield::resize -->
    /// set the size of the bitfield to `bits` length. If the bitfield is extended, the new bits are initialized to `val`.
    pub fn resize(&mut self, size: usize, value: bool) {
        self.bits.resize(size, value);
    }

    /// The bit at `index` (false out of range).
    pub fn get_bit(&self, index: usize) -> bool {
        self.bits.get(index).copied().unwrap_or(false)
    }

    /// Sets a bit (ignored out of range).
    pub fn set_bit(&mut self, index: usize) {
        if let Some(b) = self.bits.get_mut(index) {
            *b = true;
        }
    }

    /// Clears a bit (ignored out of range).
    ///
    /// <!-- libtorrent:bitfield::clear_bit -->
    /// set bit at `index` to 0 (clear_bit) or 1 (set_bit).
    pub fn clear_bit(&mut self, index: usize) {
        if let Some(b) = self.bits.get_mut(index) {
            *b = false;
        }
    }

    /// Sets every bit.
    ///
    /// <!-- libtorrent:bitfield::set_all -->
    /// set all bits in the bitfield to 1 (set_all) or 0 (clear_all).
    pub fn set_all(&mut self) {
        self.bits.iter_mut().for_each(|b| *b = true);
    }

    /// Clears every bit.
    pub fn clear_all(&mut self) {
        self.bits.iter_mut().for_each(|b| *b = false);
    }

    /// Removes every bit (size becomes 0).
    ///
    /// <!-- libtorrent:bitfield::clear -->
    /// make the bitfield empty, of zero size.
    pub fn clear(&mut self) {
        self.bits.clear();
    }

    /// Number of set bits.
    ///
    /// <!-- libtorrent:bitfield::count -->
    /// count the number of bits in the bitfield that are set to 1.
    pub fn count(&self) -> usize {
        self.bits.iter().filter(|b| **b).count()
    }

    /// True when every bit is set (an empty field counts as all set).
    pub fn is_all_set(&self) -> bool {
        self.bits.iter().all(|b| *b)
    }

    /// True when no bit is set.
    pub fn is_none_set(&self) -> bool {
        !self.bits.iter().any(|b| *b)
    }

    /// Index of the first set bit.
    ///
    /// <!-- libtorrent:bitfield::find_first_set -->
    /// returns the index of the first set bit in the bitfield, i.e. 1 bit.
    pub fn find_first_set(&self) -> Option<usize> {
        self.bits.iter().position(|b| *b)
    }

    /// Index of the last clear bit.
    ///
    /// <!-- libtorrent:bitfield::find_last_clear -->
    /// returns the index to the last cleared bit in the bitfield, i.e. 0 bit.
    pub fn find_last_clear(&self) -> Option<usize> {
        self.bits.iter().rposition(|b| !*b)
    }
}

/// Tracks which pieces are complete and how many bytes of each file are available *in order* from its
/// start, which is what streaming a file while it downloads needs (jlibtorrent `PiecesTracker`).
///
/// ```
/// use rlibtorrent::files::PiecesTracker;
/// use rlibtorrent::{CreateFlags, CreateTorrent, TorrentInfo};
///
/// let dir = std::env::temp_dir().join("rlibtorrent-doc-tracker");
/// std::fs::create_dir_all(&dir)?;
/// std::fs::write(dir.join("v.bin"), vec![1u8; 40_000])?;
/// let t = CreateTorrent::new().flags(CreateFlags::V1_ONLY).piece_size(16 * 1024).build(&dir)?;
/// let mut tracker = PiecesTracker::new(&TorrentInfo::from_bytes(&t)?)?;
/// tracker.set_complete(0, true);
/// tracker.set_complete(1, true);
/// assert_eq!(tracker.sequential_downloaded_pieces(0), 2);
/// assert_eq!(tracker.sequential_downloaded_bytes(0), 32 * 1024);
/// # Ok::<(), rlibtorrent::Error>(())
/// ```
#[derive(Debug, Clone)]
pub struct PiecesTracker {
    /// Per file: (piece index, bytes of the file inside that piece).
    files: Vec<Vec<(i32, i64)>>,
    complete: Vec<bool>,
}

impl PiecesTracker {
    /// Builds the per-file piece map of a torrent.
    pub fn new(info: &TorrentInfo) -> Result<Self> {
        let num_pieces = usize::try_from(info.num_pieces()).unwrap_or(0);
        let mut files = Vec::new();
        for file in 0..info.num_files() {
            let size = info.file(file)?.size;
            if size == 0 {
                files.push(Vec::new());
                continue;
            }
            let first = info.map_file(file, 0, 1)?.0;
            let last = info.map_file(file, size - 1, 1)?.0;
            let mut pieces = Vec::new();
            for piece in first..=last {
                let bytes = info
                    .map_block(piece, 0, info.piece_size(piece))
                    .into_iter()
                    .filter(|(f, _, _)| *f == file)
                    .map(|(_, _, n)| i64::from(n))
                    .sum();
                pieces.push((piece, bytes));
            }
            files.push(pieces);
        }
        Ok(PiecesTracker {
            files,
            complete: vec![false; num_pieces],
        })
    }

    /// Number of files.
    pub fn num_files(&self) -> usize {
        self.files.len()
    }

    /// Number of pieces.
    pub fn num_pieces(&self) -> usize {
        self.complete.len()
    }

    /// True when the piece is marked complete.
    pub fn is_complete(&self, piece: usize) -> bool {
        self.complete.get(piece).copied().unwrap_or(false)
    }

    /// Marks a piece (ignored out of range).
    pub fn set_complete(&mut self, piece: usize, complete: bool) {
        if let Some(c) = self.complete.get_mut(piece) {
            *c = complete;
        }
    }

    fn run(&self, file: usize) -> impl Iterator<Item = &(i32, i64)> {
        self.files
            .get(file)
            .into_iter()
            .flatten()
            .take_while(|(piece, _)| {
                self.is_complete(usize::try_from(*piece).unwrap_or(usize::MAX))
            })
    }

    /// Bytes available from the start of the file without a gap.
    pub fn sequential_downloaded_bytes(&self, file: usize) -> i64 {
        self.run(file).map(|(_, bytes)| *bytes).sum()
    }

    /// Pieces available from the start of the file without a gap.
    pub fn sequential_downloaded_pieces(&self, file: usize) -> usize {
        self.run(file).count()
    }
}
