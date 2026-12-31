//! Torrent identities: [`InfoHash`], the equivalent of jlibtorrent's `InfoHash`, holds the BitTorrent v1 (SHA-1)
//! and/or v2 (SHA-256) info hashes of a torrent (both for a hybrid torrent).

use rlibtorrent_sys as sys;
use std::fmt;

/// The info hash of a torrent: a v1 SHA-1 hash, a v2 SHA-256 hash, or both (hybrid torrents).
///
/// ```
/// use rlibtorrent::InfoHash;
///
/// let h = InfoHash::from_v1([0xab; 20]);
/// assert_eq!(h.to_hex(), "ab".repeat(20));
/// assert!(h.v2().is_none());
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct InfoHash {
    v1: Option<[u8; 20]>,
    v2: Option<[u8; 32]>,
}

impl InfoHash {
    /// A v1-only info hash.
    pub fn from_v1(hash: [u8; 20]) -> Self {
        InfoHash {
            v1: Some(hash),
            v2: None,
        }
    }

    /// A v2-only info hash.
    pub fn from_v2(hash: [u8; 32]) -> Self {
        InfoHash {
            v1: None,
            v2: Some(hash),
        }
    }

    /// A hybrid info hash.
    pub fn hybrid(v1: [u8; 20], v2: [u8; 32]) -> Self {
        InfoHash {
            v1: Some(v1),
            v2: Some(v2),
        }
    }

    /// The v1 (SHA-1) hash, if any.
    ///
    /// <!-- libtorrent:info_hash_t::v1 -->
    /// the v1 (SHA-1) info-hash and the v2 (SHA-256) info-hash. For a hybrid torrent both are populated. For a pure v1 or pure v2 torrent, the unused field is the all-zero hash.
    pub fn v1(&self) -> Option<&[u8; 20]> {
        self.v1.as_ref()
    }

    /// The v2 (SHA-256) hash, if any.
    pub fn v2(&self) -> Option<&[u8; 32]> {
        self.v2.as_ref()
    }

    /// True when both a v1 and a v2 hash are present.
    pub fn is_hybrid(&self) -> bool {
        self.v1.is_some() && self.v2.is_some()
    }

    /// Lower-case hex of the hash that identifies the torrent in a magnet link: the v1 hash when present,
    /// else the v2 hash (empty when neither is set).
    pub fn to_hex(&self) -> String {
        match (&self.v1, &self.v2) {
            (Some(h), _) => hex(h),
            (None, Some(h)) => hex(h),
            (None, None) => String::new(),
        }
    }

    pub(crate) fn from_raw(raw: &sys::rlt_info_hash) -> Self {
        InfoHash {
            v1: (raw.has_v1 != 0).then_some(raw.v1),
            v2: (raw.has_v2 != 0).then_some(raw.v2),
        }
    }

    pub(crate) fn to_raw(self) -> sys::rlt_info_hash {
        sys::rlt_info_hash {
            v1: self.v1.unwrap_or([0; 20]),
            v2: self.v2.unwrap_or([0; 32]),
            has_v1: i32::from(self.v1.is_some()),
            has_v2: i32::from(self.v2.is_some()),
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

impl fmt::Debug for InfoHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "InfoHash({})", self.to_hex())
    }
}

impl fmt::Display for InfoHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}
