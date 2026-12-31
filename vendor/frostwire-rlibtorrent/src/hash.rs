//! Fixed-size hashes: [`Sha1Hash`] and [`Sha256Hash`], the equivalents of jlibtorrent's `Sha1Hash` and
//! `Sha256Hash`: value types with hex conversion and ordering.
//!
//! ```
//! use rlibtorrent::hash::Sha1Hash;
//!
//! let h: Sha1Hash = "0123456789abcdef0123456789abcdef01234567".parse()?;
//! assert_eq!(h.to_hex(), "0123456789abcdef0123456789abcdef01234567");
//! assert_eq!(h.count_leading_zeroes(), 7);
//! assert!(!h.is_all_zeros());
//! # Ok::<(), rlibtorrent::Error>(())
//! ```

use crate::error::{Error, Result};
use std::fmt;
use std::str::FromStr;

macro_rules! hash_type {
    ($(#[$m:meta])* $name:ident, $len:expr) => {
        $(#[$m])*
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(pub [u8; $len]);

        impl $name {
            /// Number of bytes.
            pub const LEN: usize = $len;

            /// All bits zero.
            pub const fn zero() -> Self {
                $name([0; $len])
            }

            /// All bits one (the largest value).
            pub const fn max() -> Self {
                $name([0xff; $len])
            }

            /// All bits zero (the smallest value); same as [`zero`](Self::zero).
            pub const fn min() -> Self {
                Self::zero()
            }

            /// From raw bytes; `None` when the length is wrong.
            pub fn from_slice(bytes: &[u8]) -> Option<Self> {
                bytes.try_into().ok().map($name)
            }

            /// The raw bytes.
            pub const fn as_bytes(&self) -> &[u8; $len] {
                &self.0
            }

            /// Lower-case hex.
            pub fn to_hex(&self) -> String {
                use std::fmt::Write;
                self.0.iter().fold(String::with_capacity($len * 2), |mut s, b| {
                    let _ = write!(s, "{b:02x}");
                    s
                })
            }

            /// True when every byte is zero.
            pub fn is_all_zeros(&self) -> bool {
                self.0.iter().all(|b| *b == 0)
            }

            /// Resets to all zeros.
            pub fn clear(&mut self) {
                self.0 = [0; $len];
            }

            /// The number of leading zero bits.
            pub fn count_leading_zeroes(&self) -> u32 {
                let mut n = 0;
                for b in self.0 {
                    if b == 0 {
                        n += 8;
                    } else {
                        return n + b.leading_zeros();
                    }
                }
                n
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::zero()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.to_hex())
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({})", stringify!($name), self.to_hex())
            }
        }

        impl FromStr for $name {
            type Err = Error;

            fn from_str(s: &str) -> Result<Self> {
                parse_hex::<$len>(s).map($name)
            }
        }
    };
}

hash_type! {
    /// A 20 byte SHA-1 hash (BitTorrent v1 info hashes, piece hashes, DHT node ids).
    Sha1Hash, 20
}

hash_type! {
    /// A 32 byte SHA-256 hash (BitTorrent v2 info hashes and merkle roots).
    Sha256Hash, 32
}

fn parse_hex<const N: usize>(s: &str) -> Result<[u8; N]> {
    let bytes = s.as_bytes();
    if bytes.len() != N * 2 {
        return Err(Error::InvalidArgument(format!(
            "expected {} hex digits, got {}",
            N * 2,
            bytes.len()
        )));
    }
    let digit = |c: u8| -> Result<u8> {
        match c {
            b'0'..=b'9' => Ok(c - b'0'),
            b'a'..=b'f' => Ok(c - b'a' + 10),
            b'A'..=b'F' => Ok(c - b'A' + 10),
            _ => Err(Error::InvalidArgument(format!(
                "not a hex digit: {:?}",
                c as char
            ))),
        }
    };
    let mut out = [0u8; N];
    for (i, pair) in bytes.chunks_exact(2).enumerate() {
        out[i] = (digit(pair[0])? << 4) | digit(pair[1])?;
    }
    Ok(out)
}

impl Sha1Hash {
    /// The hash of a v1 [`InfoHash`](crate::InfoHash), if it has one.
    pub fn from_info_hash(h: &crate::InfoHash) -> Option<Self> {
        h.v1().copied().map(Sha1Hash)
    }
}
