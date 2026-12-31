//! BEP 33 bloom filters for DHT scrapes (jlibtorrent `bloom_filter_128`, `bloom_filter_256`).
//!
//! A DHT node that is asked to *scrape* an info hash answers with two bloom filters instead of a list of
//! peers: one with the seeds and one with the downloaders it knows. A bloom filter is a fixed size bit set
//! that can say "probably in the set" or "definitely not", and can estimate how many distinct elements were
//! added. That makes swarm size cheap to report and cheap to merge. Elements are hashed by the first four
//! bytes of the SHA-1 of the peer's IP address.
//!
//! The example fills a filter with made up peer hashes, estimates how many there are, shows that `find` never
//! misses an element that was added, and moves the filter across a byte buffer the way it travels in a DHT
//! reply. It needs no network.
//!
//! ```text
//! cargo run -p frostwire-rlibtorrent --example scrape_bloom_filter
//! ```

use rlibtorrent::bloom_filter::BloomFilter256;
use rlibtorrent::Sha1Hash;

/// A stand in for "SHA-1 of an IP address": spreads a number over the first bytes of a hash.
fn fake_peer(n: u32) -> Sha1Hash {
    let mut h = [0u8; 20];
    for (i, b) in h.iter_mut().enumerate() {
        *b = (n.wrapping_mul(2_654_435_761).rotate_left(i as u32 * 5) >> (i % 24)) as u8;
    }
    Sha1Hash(h)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut seeds = BloomFilter256::new();
    println!("empty filter estimates {:.1} elements", seeds.size());
    for n in [10, 100, 400] {
        let mut f = BloomFilter256::new();
        (0..n).for_each(|i| f.set(&fake_peer(i)));
        println!("after adding {n:>3} peers the estimate is {:.0}", f.size());
        assert!(
            (0..n).all(|i| f.find(&fake_peer(i))),
            "a bloom filter has no false negatives"
        );
    }

    (0..50).for_each(|i| seeds.set(&fake_peer(i)));
    // As bytes, the way a scrape reply carries it (256 bytes).
    let wire = seeds.to_bytes();
    let received = BloomFilter256::from_bytes(&wire)?;
    println!(
        "{} bytes on the wire, estimate after receiving {:.0}",
        wire.len(),
        received.size()
    );
    println!(
        "peer 7 present: {}, peer 5000 present: {}",
        received.find(&fake_peer(7)),
        received.find(&fake_peer(5000))
    );
    Ok(())
}
