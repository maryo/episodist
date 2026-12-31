//! Which peer networks a torrent may use: [`PeerNetworks`], the equivalent of jlibtorrent's `PeerNetworks`.
//!
//! It is a typed view of the two torrent flags [`TorrentFlags::ALLOW_I2P_PEERS`] and
//! [`TorrentFlags::ALLOW_CLEARNET_PEERS`]. Choose it when adding a torrent with
//! [`AddTorrentParams::set_peer_networks`](crate::AddTorrentParams::set_peer_networks); the choice cannot be
//! changed on a running torrent, and it is saved in resume data.
//!
//! ```
//! use rlibtorrent::{PeerNetworks, TorrentFlags};
//!
//! let flags = PeerNetworks::I2pOnly.apply_to(TorrentFlags::PAUSED);
//! assert!(flags.contains(TorrentFlags::PAUSED));
//! assert_eq!(PeerNetworks::from_flags(flags), PeerNetworks::I2pOnly);
//! assert!(PeerNetworks::Mixed.allows_i2p() && PeerNetworks::Mixed.allows_clearnet());
//! ```

use crate::flags::TorrentFlags;

/// The peer networks one torrent may use (jlibtorrent `PeerNetworks`).
///
/// Clearnet is everything that is not I2P: TCP, uTP, WebRTC, web seeds, the DHT, local service discovery and
/// non-I2P trackers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PeerNetworks {
    /// No explicit choice: the I2P torrent flag and the session's `allow_i2p_mixed` setting decide. This is
    /// the default.
    #[default]
    Auto,
    /// Only I2P peers.
    I2pOnly,
    /// Only clearnet peers.
    ClearnetOnly,
    /// Both I2P and clearnet peers.
    Mixed,
}

impl PeerNetworks {
    /// The choice for these two booleans (jlibtorrent `of(boolean, boolean)`).
    pub const fn of(i2p: bool, clearnet: bool) -> Self {
        match (i2p, clearnet) {
            (true, true) => PeerNetworks::Mixed,
            (true, false) => PeerNetworks::I2pOnly,
            (false, true) => PeerNetworks::ClearnetOnly,
            (false, false) => PeerNetworks::Auto,
        }
    }

    /// True when I2P peers are allowed explicitly.
    pub const fn allows_i2p(self) -> bool {
        matches!(self, PeerNetworks::I2pOnly | PeerNetworks::Mixed)
    }

    /// True when clearnet peers are allowed explicitly.
    pub const fn allows_clearnet(self) -> bool {
        matches!(self, PeerNetworks::ClearnetOnly | PeerNetworks::Mixed)
    }

    /// The torrent flags that express this choice (empty for [`PeerNetworks::Auto`]).
    pub const fn flags(self) -> TorrentFlags {
        TorrentFlags(
            (if self.allows_i2p() {
                TorrentFlags::ALLOW_I2P_PEERS.0
            } else {
                0
            }) | (if self.allows_clearnet() {
                TorrentFlags::ALLOW_CLEARNET_PEERS.0
            } else {
                0
            }),
        )
    }

    /// The choice that `flags` express.
    pub const fn from_flags(flags: TorrentFlags) -> Self {
        Self::of(
            flags.contains(TorrentFlags::ALLOW_I2P_PEERS),
            flags.contains(TorrentFlags::ALLOW_CLEARNET_PEERS),
        )
    }

    /// `flags` with the two network bits replaced by this choice; every other flag is kept.
    pub const fn apply_to(self, flags: TorrentFlags) -> TorrentFlags {
        let mask = TorrentFlags::ALLOW_I2P_PEERS.0 | TorrentFlags::ALLOW_CLEARNET_PEERS.0;
        TorrentFlags((flags.0 & !mask) | self.flags().0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [PeerNetworks; 4] = [
        PeerNetworks::Auto,
        PeerNetworks::I2pOnly,
        PeerNetworks::ClearnetOnly,
        PeerNetworks::Mixed,
    ];

    /// Every choice survives the trip through flags, and `of` agrees with the predicates.
    #[test]
    fn test_choice_round_trips_through_flags() {
        for n in ALL {
            assert_eq!(PeerNetworks::from_flags(n.flags()), n);
            assert_eq!(PeerNetworks::of(n.allows_i2p(), n.allows_clearnet()), n);
        }
        assert_eq!(PeerNetworks::Auto.flags(), TorrentFlags::NONE);
        assert_eq!(PeerNetworks::default(), PeerNetworks::Auto);
    }

    /// Applying a choice replaces the old network bits and keeps all others.
    #[test]
    fn test_apply_to_replaces_only_the_network_bits() {
        let start = TorrentFlags::PAUSED | TorrentFlags::ALLOW_I2P_PEERS;
        let out = PeerNetworks::ClearnetOnly.apply_to(start);
        assert!(out.contains(TorrentFlags::PAUSED));
        assert!(!out.contains(TorrentFlags::ALLOW_I2P_PEERS));
        assert!(out.contains(TorrentFlags::ALLOW_CLEARNET_PEERS));
        assert_eq!(PeerNetworks::Auto.apply_to(out), TorrentFlags::PAUSED);
    }
}
