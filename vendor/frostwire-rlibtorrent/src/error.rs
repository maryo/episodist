//! The one error type of the crate: [`Error`] replaces the Java exceptions that jlibtorrent throws
//! (`IllegalArgumentException`, `LibTorrentException`, `IOException` from the wrappers).

use std::fmt;

/// Everything that can go wrong in rlibtorrent.
///
/// The enum is hand-written (no `thiserror`) and `#[non_exhaustive]`: new failure classes can be added
/// without breaking callers.
///
/// ```
/// use rlibtorrent::{Error, TorrentInfo};
///
/// let err = TorrentInfo::from_bytes(b"not a torrent").unwrap_err();
/// assert!(matches!(err, Error::Libtorrent(_)));
/// println!("{err}");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// libtorrent reported a failure; the message is libtorrent's own.
    Libtorrent(String),
    /// A [`TorrentHandle`](crate::TorrentHandle) that no longer refers to a torrent in its session
    /// (it was removed, or never added).
    InvalidHandle,
    /// An argument the safe API refuses before reaching libtorrent (embedded NUL, unknown setting name,
    /// setting of another type, index out of range).
    InvalidArgument(String),
    /// Reading or writing a file failed.
    Io(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Libtorrent(m) => write!(f, "libtorrent: {m}"),
            Error::InvalidHandle => {
                f.write_str("the torrent handle is not valid (torrent removed?)")
            }
            Error::InvalidArgument(m) => write!(f, "invalid argument: {m}"),
            Error::Io(m) => write!(f, "I/O error: {m}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e.to_string())
    }
}

/// Result alias used by the whole crate.
pub type Result<T> = std::result::Result<T, Error>;
