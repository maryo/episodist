//! Session statistics metrics: [`StatsMetric`] and [`MetricType`], the equivalents of jlibtorrent's `StatsMetric`
//! and the list returned by `LibTorrent.sessionStatsMetrics`, via [`metrics`] and [`find_idx`].
//!
//! A `SessionStats` alert carries the counters in an array; metric `m` lives at `counters[m.value_index]`.
//!
//! ```
//! let idx = rlibtorrent::stats::find_idx("net.sent_bytes").expect("known metric");
//! assert!(rlibtorrent::stats::metrics().iter().any(|m| m.value_index == idx));
//! ```

use crate::ffi_util::borrow_string;
use rlibtorrent_sys as sys;

/// Whether a metric only grows or can go up and down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetricType {
    /// Monotonically increasing.
    Counter,
    /// A level that can change both ways.
    Gauge,
}

/// One session statistics metric.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatsMetric {
    /// libtorrent's name, e.g. `net.sent_bytes`.
    pub name: String,
    /// Counter or gauge.
    pub kind: MetricType,
    /// Index of this metric in the counters of a `SessionStats` alert.
    pub value_index: usize,
}

/// All metrics, with the index of each in the counters of a `SessionStats` alert.
pub fn metrics() -> Vec<StatsMetric> {
    // SAFETY: plain queries; names are static C strings.
    unsafe {
        (0..sys::rlt_stats_metric_count())
            .map(|i| StatsMetric {
                name: borrow_string(sys::rlt_stats_metric_name(i)),
                kind: if sys::rlt_stats_metric_type(i) == 0 {
                    MetricType::Counter
                } else {
                    MetricType::Gauge
                },
                value_index: usize::try_from(sys::rlt_stats_metric_value_index(i)).unwrap_or(0),
            })
            .collect()
    }
}

/// The counters index of a metric by name.
pub fn find_idx(name: &str) -> Option<usize> {
    let c = crate::ffi_util::cstring(name).ok()?;
    // SAFETY: c is a valid C string for the call.
    let i = unsafe { sys::rlt_stats_find_idx(c.as_ptr()) };
    usize::try_from(i).ok()
}

macro_rules! metric_names {
    ($($(#[$m:meta])* $c:ident = $n:expr),* $(,)?) => { $(
        $(#[$m])*
        pub const $c: &str = $n;
    )* };
}

// BEGIN lt-docs metrics (tools/lt_rust_docs.py)
metric_names! {
    /// Name of the session statistics metric `dht.dht_nodes` (gauge: goes up and down).
    ///
    /// <!-- libtorrent:metric:dht.dht_nodes -->
    /// The number of nodes in the DHT routing table
    DHT_NODES_GAUGE_NAME = "dht.dht_nodes",
    /// Name of the session statistics metric `disk.file_pool_hits` (counter: only increases).
    ///
    /// <!-- libtorrent:metric:disk.file_pool_hits -->
    /// The number of file pool hits (the file we want is already open) and misses (we need to open the file).
    FILE_POOL_HITS_COUNTER_NAME = "disk.file_pool_hits",
    /// Name of the session statistics metric `disk.file_pool_misses` (counter: only increases).
    ///
    /// <!-- libtorrent:metric:disk.file_pool_misses -->
    /// The number of file pool hits (the file we want is already open) and misses (we need to open the file).
    FILE_POOL_MISSES_COUNTER_NAME = "disk.file_pool_misses",
    /// Name of the session statistics metric `disk.file_pool_race` (counter: only increases).
    ///
    /// <!-- libtorrent:metric:disk.file_pool_race -->
    /// If one thread is opening a file for reading, and nother thread is opening the same file for writing, the file may be opened twice. This is resolved once the files are inserted into the pool. The handle opened for writing wins. Each such occurance increments this counter.
    FILE_POOL_RACE_COUNTER_NAME = "disk.file_pool_race",
    /// Name of the session statistics metric `disk.file_pool_size` (gauge: goes up and down).
    ///
    /// <!-- libtorrent:metric:disk.file_pool_size -->
    /// The number of open file handles kept by the file pool
    FILE_POOL_SIZE_GAUGE_NAME = "disk.file_pool_size",
    /// Name of the session statistics metric `disk.file_pool_thread_stall` (counter: only increases).
    ///
    /// <!-- libtorrent:metric:disk.file_pool_thread_stall -->
    /// A "thread stall" is when one thread wants to open file A, but another thread is already working on opening the same file. The first thread must then wait for the second thread to complete, before returning.
    FILE_POOL_THREAD_STALL_COUNTER_NAME = "disk.file_pool_thread_stall",
    /// Name of the session statistics metric `net.recv_bytes` (counter: only increases).
    ///
    /// Total bytes received by the session: payload plus BitTorrent protocol messages. Unit: bytes. Does not include the IP header cost, see `net.recv_ip_overhead_bytes`.
    NET_RECV_BYTES_COUNTER_NAME = "net.recv_bytes",
    /// Name of the session statistics metric `net.recv_ip_overhead_bytes` (counter: only increases).
    ///
    /// Estimated IP/TCP/UDP header bytes of everything received. Unit: bytes. Computed like `net.sent_ip_overhead_bytes`.
    NET_RECV_IP_OVERHEAD_BYTES_COUNTER_NAME = "net.recv_ip_overhead_bytes",
    /// Name of the session statistics metric `net.recv_payload_bytes` (counter: only increases).
    ///
    /// Bytes of torrent payload (piece data) received by the session. Unit: bytes. Included in `net.recv_bytes`.
    NET_RECV_PAYLOAD_BYTES_COUNTER_NAME = "net.recv_payload_bytes",
    /// Name of the session statistics metric `net.sent_bytes` (counter: only increases).
    ///
    /// Total bytes sent by the session: payload plus BitTorrent protocol messages. Unit: bytes. Does not include the IP header cost, see `net.sent_ip_overhead_bytes`.
    NET_SENT_BYTES_COUNTER_NAME = "net.sent_bytes",
    /// Name of the session statistics metric `net.sent_ip_overhead_bytes` (counter: only increases).
    ///
    /// Estimated IP/TCP/UDP header bytes of everything sent. Unit: bytes. An estimate: libtorrent assumes an MTU of 1500 and adds the header size per packet.
    NET_SENT_IP_OVERHEAD_BYTES_COUNTER_NAME = "net.sent_ip_overhead_bytes",
    /// Name of the session statistics metric `net.sent_payload_bytes` (counter: only increases).
    ///
    /// Bytes of torrent payload (piece data) sent by the session. Unit: bytes. Included in `net.sent_bytes`.
    NET_SENT_PAYLOAD_BYTES_COUNTER_NAME = "net.sent_payload_bytes",
}
// END lt-docs metrics
