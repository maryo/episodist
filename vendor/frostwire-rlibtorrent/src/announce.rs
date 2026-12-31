//! Tracker state of a torrent: [`AnnounceEntry`], [`AnnounceEndpoint`] and [`AnnounceInfohash`], the equivalents
//! of jlibtorrent's `AnnounceEntry`, `AnnounceEndpoint` and `AnnounceInfohash`.

use crate::ffi_util::borrow_string;
use rlibtorrent_sys as sys;

/// Announce state for one info hash (v1 or v2) on one tracker endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnounceInfohash {
    /// Consecutive failures.
    pub fails: u8,
    /// True while an announce is in flight.
    pub updating: bool,
    /// True when the last announce worked (`fails == 0`).
    ///
    /// <!-- libtorrent:announce_infohash::is_working -->
    /// returns true if the last time we tried to announce to this tracker succeeded, or if we haven't tried yet.
    pub is_working: bool,
    /// The tracker's last message or error text.
    ///
    /// <!-- libtorrent:announce_infohash::message -->
    /// if this tracker has returned an error or warning message that message is stored here
    pub message: String,
    /// libtorrent error code of the last failure (0 none).
    ///
    /// <!-- libtorrent:announce_infohash::last_error -->
    /// if this tracker failed the last time it was contacted this error code specifies what error occurred
    pub last_error: i32,
    /// Seeds reported by a scrape, -1 unknown.
    pub scrape_complete: i32,
    /// Leechers reported by a scrape, -1 unknown.
    ///
    /// <!-- libtorrent:announce_infohash::scrape_incomplete -->
    /// if this tracker has returned scrape data, these fields are filled in with valid numbers. Otherwise they are set to -1. `incomplete` counts the number of current downloaders. `complete` counts the number of current peers completed the download, or "seeds". `downloaded` is the cumulative number of completed downloads.
    pub scrape_incomplete: i32,
    /// Completed downloads reported by a scrape, -1 unknown.
    pub scrape_downloaded: i32,
    /// Seconds until the next announce, `None` when unset.
    ///
    /// <!-- libtorrent:announce_infohash::next_announce -->
    /// the time of next tracker announce
    pub next_announce: Option<i64>,
    /// Seconds until the minimum announce interval passes, `None` when unset.
    ///
    /// <!-- libtorrent:announce_infohash::min_announce -->
    /// no announces before this time
    pub min_announce: Option<i64>,
}

/// One local endpoint (interface) a tracker is announced from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnounceEndpoint {
    /// The local address announced from.
    pub local_ip: String,
    /// The local port.
    pub local_port: u16,
    /// False when the endpoint is disabled.
    ///
    /// <!-- libtorrent:announce_endpoint::enabled -->
    /// set to false to not announce from this endpoint
    pub enabled: bool,
    /// State of the v1 info hash.
    pub v1: AnnounceInfohash,
    /// State of the v2 info hash.
    pub v2: AnnounceInfohash,
}

/// A tracker with its tier, source and per-endpoint announce state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnounceEntry {
    /// The announce URL.
    ///
    /// <!-- libtorrent:announce_entry::url -->
    /// tracker URL as it appeared in the torrent file
    pub url: String,
    /// The tracker id the tracker handed out.
    pub tracker_id: String,
    /// Tier.
    ///
    /// <!-- libtorrent:announce_entry::tier -->
    /// the tier this tracker belongs to
    pub tier: u8,
    /// Failures after which the tracker is skipped (0 never).
    ///
    /// <!-- libtorrent:announce_entry::fail_limit -->
    /// the max number of failures to announce to this tracker in a row, before this tracker is not used anymore. 0 means unlimited
    pub fail_limit: u8,
    /// Bitmask of where the tracker came from (1 torrent file, 2 client, 4 magnet link, 8 tex).
    pub source: u8,
    /// True once the tracker answered an announce.
    pub verified: bool,
    /// Per local endpoint state.
    ///
    /// <!-- libtorrent:announce_entry::endpoints -->
    /// each local listen socket (endpoint) will announce to the tracker. This list contains state per endpoint.
    pub endpoints: Vec<AnnounceEndpoint>,
}

fn secs(v: i64) -> Option<i64> {
    (v >= 0).then_some(v)
}

fn infohash(ih: &sys::rlt_tracker_ih) -> AnnounceInfohash {
    AnnounceInfohash {
        fails: ih.fails as u8,
        updating: ih.updating != 0,
        is_working: ih.is_working != 0,
        // SAFETY: message is null or a valid string owned by the enclosing tracker info.
        message: unsafe { borrow_string(ih.message) },
        last_error: ih.last_error,
        scrape_complete: ih.scrape_complete,
        scrape_incomplete: ih.scrape_incomplete,
        scrape_downloaded: ih.scrape_downloaded,
        next_announce: secs(ih.next_announce),
        min_announce: secs(ih.min_announce),
    }
}

impl AnnounceEntry {
    fn infohashes(&self) -> impl Iterator<Item = &AnnounceInfohash> {
        self.endpoints.iter().flat_map(|e| [&e.v1, &e.v2])
    }

    /// The most seeds any endpoint's scrape reported, 0 when no scrape data is available (jlibtorrent
    /// `AnnounceEntry.scrapeComplete()`).
    pub fn scrape_complete(&self) -> i32 {
        self.infohashes()
            .map(|i| i.scrape_complete)
            .fold(0, i32::max)
    }

    /// The most downloaders any endpoint's scrape reported, 0 when none (jlibtorrent
    /// `AnnounceEntry.scrapeIncomplete()`).
    pub fn scrape_incomplete(&self) -> i32 {
        self.infohashes()
            .map(|i| i.scrape_incomplete)
            .fold(0, i32::max)
    }

    /// The most completed downloads any endpoint's scrape reported, 0 when none (jlibtorrent
    /// `AnnounceEntry.scrapeDownloaded()`).
    pub fn scrape_downloaded(&self) -> i64 {
        self.infohashes()
            .map(|i| i64::from(i.scrape_downloaded))
            .fold(0, i64::max)
    }

    /// True when an enabled endpoint's last announce succeeded for either info hash (jlibtorrent
    /// `AnnounceEntry.isWorking()`).
    pub fn is_working(&self) -> bool {
        self.endpoints
            .iter()
            .any(|e| e.enabled && (e.v1.is_working || e.v2.is_working))
    }

    /// Copies a native tracker info (strings are cloned; the native one is not freed here).
    ///
    /// # Safety
    /// `t` must be initialised by the shim with valid strings and `endpoints` pointing to `n_endpoints` entries.
    pub(crate) unsafe fn from_raw(t: &sys::rlt_tracker_info) -> Self {
        let endpoints = if t.endpoints.is_null() {
            Vec::new()
        } else {
            // SAFETY: endpoints points to n_endpoints initialised entries.
            unsafe { std::slice::from_raw_parts(t.endpoints, t.n_endpoints) }
                .iter()
                .map(|e| AnnounceEndpoint {
                    // SAFETY: local_ip is null or a valid string owned by the tracker info.
                    local_ip: unsafe { borrow_string(e.local_ip) },
                    local_port: e.local_port as u16,
                    enabled: e.enabled != 0,
                    v1: infohash(&e.ih[0]),
                    v2: infohash(&e.ih[1]),
                })
                .collect()
        };
        AnnounceEntry {
            // SAFETY: url and tracker_id are null or valid strings owned by the tracker info.
            url: unsafe { borrow_string(t.url) },
            tracker_id: unsafe { borrow_string(t.tracker_id) },
            tier: t.tier as u8,
            fail_limit: t.fail_limit as u8,
            source: t.source as u8,
            verified: t.verified != 0,
            endpoints,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ih(working: bool, c: i32, i: i32, d: i32) -> AnnounceInfohash {
        AnnounceInfohash {
            fails: 0,
            updating: false,
            is_working: working,
            message: String::new(),
            last_error: 0,
            scrape_complete: c,
            scrape_incomplete: i,
            scrape_downloaded: d,
            next_announce: None,
            min_announce: None,
        }
    }

    fn endpoint(enabled: bool, v1: AnnounceInfohash, v2: AnnounceInfohash) -> AnnounceEndpoint {
        AnnounceEndpoint {
            local_ip: "127.0.0.1".into(),
            local_port: 1,
            enabled,
            v1,
            v2,
        }
    }

    fn entry(endpoints: Vec<AnnounceEndpoint>) -> AnnounceEntry {
        AnnounceEntry {
            url: "http://t.invalid/announce".into(),
            tracker_id: String::new(),
            tier: 0,
            fail_limit: 0,
            source: 0,
            verified: false,
            endpoints,
        }
    }

    /// Scrape numbers aggregate as the maximum over endpoints and both info hashes, and unknown (-1)
    /// values count as 0, as in jlibtorrent.
    #[test]
    fn test_scrape_totals_take_the_maximum_and_floor_unknowns_at_zero() {
        let e = entry(vec![
            endpoint(true, ih(false, 3, 5, 7), ih(false, -1, -1, -1)),
            endpoint(true, ih(false, 4, 2, 9), ih(false, 1, 8, 2)),
        ]);
        assert_eq!(
            (
                e.scrape_complete(),
                e.scrape_incomplete(),
                e.scrape_downloaded()
            ),
            (4, 8, 9)
        );
        let none = entry(vec![endpoint(
            true,
            ih(false, -1, -1, -1),
            ih(false, -1, -1, -1),
        )]);
        assert_eq!(
            (
                none.scrape_complete(),
                none.scrape_incomplete(),
                none.scrape_downloaded()
            ),
            (0, 0, 0)
        );
        assert_eq!(entry(vec![]).scrape_complete(), 0);
    }

    /// A tracker works when an enabled endpoint announced successfully for either info hash.
    #[test]
    fn test_is_working_needs_an_enabled_endpoint() {
        assert!(entry(vec![endpoint(true, ih(false, 0, 0, 0), ih(true, 0, 0, 0))]).is_working());
        assert!(!entry(vec![endpoint(false, ih(true, 0, 0, 0), ih(true, 0, 0, 0))]).is_working());
        assert!(!entry(vec![]).is_working());
    }
}
