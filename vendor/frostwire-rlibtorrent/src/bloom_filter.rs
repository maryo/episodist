//! Bloom filters of the DHT scrape extension (BEP 33): [`BloomFilter`], with the sizes jlibtorrent exposes as
//! `bloom_filter_128` ([`BloomFilter128`]) and `bloom_filter_256` ([`BloomFilter256`]).
//!
//! This is plain safe Rust, a port of libtorrent's `bloom_filter<N>` (two bits per element, taken from the first
//! four bytes of the element's SHA-1 hash), so the bytes are interchangeable with the ones libtorrent puts in
//! the `BFsd` and `BFpe` keys of a scrape response.
//!
//! ```
//! use rlibtorrent::bloom_filter::BloomFilter256;
//! use rlibtorrent::Sha1Hash;
//!
//! let mut seeds = BloomFilter256::new();
//! let mut peer = [0u8; 20];
//! peer[..4].copy_from_slice(&[1, 2, 3, 4]);
//! let peer = Sha1Hash(peer);
//! assert!(!seeds.find(&peer));
//! seeds.set(&peer);
//! assert!(seeds.find(&peer));
//! assert!(seeds.size() > 0.9); // an empty filter estimates 0.5 elements, like libtorrent's
//!
//! let copy = BloomFilter256::from_bytes(&seeds.to_bytes())?;
//! assert_eq!(copy, seeds);
//! # Ok::<(), rlibtorrent::Error>(())
//! ```

use crate::error::{Error, Result};
use crate::hash::Sha1Hash;

/// A bloom filter of `N` bytes (`N * 8` bits), libtorrent's `bloom_filter<N>`.
///
/// Elements are [`Sha1Hash`] values. The filter never has false negatives; [`size`](Self::size) estimates how
/// many distinct elements were set.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct BloomFilter<const N: usize> {
    bits: [u8; N],
}

/// A 128 byte bloom filter (jlibtorrent `bloom_filter_128`).
pub type BloomFilter128 = BloomFilter<128>;
/// A 256 byte bloom filter (jlibtorrent `bloom_filter_256`), the size BEP 33 uses.
pub type BloomFilter256 = BloomFilter<256>;

impl<const N: usize> Default for BloomFilter<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> BloomFilter<N> {
    /// An empty filter.
    pub const fn new() -> Self {
        BloomFilter { bits: [0; N] }
    }

    /// The two bit positions an element maps to.
    fn indexes(k: &Sha1Hash) -> (usize, usize) {
        let b = &k.0;
        let i1 = u32::from(b[0]) | (u32::from(b[1]) << 8);
        let i2 = u32::from(b[2]) | (u32::from(b[3]) << 8);
        let m = (N * 8) as u32;
        ((i1 % m) as usize, (i2 % m) as usize)
    }

    /// True when the element may have been set (never a false negative).
    pub fn find(&self, k: &Sha1Hash) -> bool {
        let (a, b) = Self::indexes(k);
        self.bits[a / 8] & (1 << (a & 7)) != 0 && self.bits[b / 8] & (1 << (b & 7)) != 0
    }

    /// Adds an element.
    pub fn set(&mut self, k: &Sha1Hash) {
        let (a, b) = Self::indexes(k);
        self.bits[a / 8] |= 1 << (a & 7);
        self.bits[b / 8] |= 1 << (b & 7);
    }

    /// Removes every element.
    pub fn clear(&mut self) {
        self.bits = [0; N];
    }

    /// The estimated number of distinct elements set, from the number of zero bits (BEP 33).
    ///
    /// This is libtorrent's formula in single precision, so an empty filter estimates about 0.5 and a filter
    /// with every bit set estimates infinity.
    pub fn size(&self) -> f32 {
        let zeros: u32 = self.bits.iter().map(|b| b.count_zeros()).sum();
        let m = (N * 8) as i32;
        let c = (zeros as i32).min(m - 1);
        let m = m as f32;
        (c as f32 / m).ln() / (2.0 * (1.0 - 1.0 / m).ln())
    }

    /// The filter's `N` bytes (jlibtorrent `to_bytes()`).
    pub fn to_bytes(&self) -> Vec<u8> {
        self.bits.to_vec()
    }

    /// The filter's bytes as an array, without copying.
    pub const fn as_bytes(&self) -> &[u8; N] {
        &self.bits
    }

    /// A filter from exactly `N` bytes (jlibtorrent `from_bytes()`).
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] when `bytes` is not `N` bytes long.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let bits: [u8; N] = bytes.try_into().map_err(|_| {
            Error::InvalidArgument(format!("a bloom filter is {N} bytes, got {}", bytes.len()))
        })?;
        Ok(BloomFilter { bits })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hash(first4: [u8; 4]) -> Sha1Hash {
        let mut h = [0u8; 20];
        h[..4].copy_from_slice(&first4);
        Sha1Hash(h)
    }

    /// The first four bytes pick two bit positions, little endian, modulo the bit count.
    #[test]
    fn test_set_uses_the_first_four_bytes_like_libtorrent() {
        let mut f = BloomFilter128::new();
        f.set(&hash([1, 0, 10, 0]));
        assert_eq!(f.as_bytes()[0], 0b10);
        assert_eq!(f.as_bytes()[1], 0b100);
        // 128 bytes are 1024 bits: 1025 wraps to bit 1.
        let mut g = BloomFilter128::new();
        g.set(&hash([0x01, 0x04, 0, 0]));
        assert_eq!(g.as_bytes()[0], 0b11);
    }

    /// There are no false negatives, clearing empties the filter and the size estimate tracks the count.
    #[test]
    fn test_find_has_no_false_negatives_and_size_estimates_the_count() {
        let mut f = BloomFilter256::new();
        assert!(
            (f.size() - 0.5).abs() < 0.01,
            "empty estimates {}",
            f.size()
        );
        let items: Vec<Sha1Hash> = (0u16..100)
            .map(|i| {
                hash([
                    (i * 37) as u8,
                    (i >> 3) as u8,
                    (i * 11) as u8,
                    (i * 3) as u8,
                ])
            })
            .collect();
        items.iter().for_each(|h| f.set(h));
        assert!(items.iter().all(|h| f.find(h)));
        let estimate = f.size();
        assert!((60.0..140.0).contains(&estimate), "estimate {estimate}");
        f.clear();
        assert_eq!(f, BloomFilter256::default());
        assert!(!f.find(&items[0]));
    }

    /// A full filter has no zero bits left to count: the estimate is infinite, as in libtorrent (which only
    /// clamps the zero count from above).
    #[test]
    fn test_size_of_a_full_filter_is_infinite() {
        let f = BloomFilter::<4>::from_bytes(&[0xff; 4]).unwrap();
        assert!(f.size().is_infinite());
    }

    /// Bytes round trip and a wrong length is a typed error.
    #[test]
    fn test_bytes_round_trip_and_wrong_length_is_rejected() {
        let mut f = BloomFilter128::new();
        f.set(&hash([9, 9, 9, 9]));
        assert_eq!(BloomFilter128::from_bytes(&f.to_bytes()).unwrap(), f);
        assert!(matches!(
            BloomFilter128::from_bytes(&[0; 5]),
            Err(Error::InvalidArgument(_))
        ));
    }
}
