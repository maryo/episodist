//! Rolling statistics: [`IntSeries`] and [`TorrentStats`], the equivalents of jlibtorrent's `IntSeries` and
//! `TorrentStats`: a fixed window of samples per torrent, fed by `StateUpdate` alerts.
//!
//! ```
//! use rlibtorrent::series::IntSeries;
//!
//! let mut s = IntSeries::new(3);
//! for v in 1..=5 {
//!     s.add(v);
//! }
//! assert_eq!(s.size(), 3);
//! assert_eq!((s.get(0), s.get(2), s.last()), (Some(3), Some(5), 5));
//! ```

use crate::flags::TorrentFlags;
use crate::hash::Sha1Hash;
use crate::torrent_status::{TorrentState, TorrentStatus};

/// A circular buffer of the most recent `capacity` integer samples.
///
/// `get(0)` is the oldest sample kept and `get(size() - 1)` the newest. (jlibtorrent's `IntSeries.last()`
/// returns 0 whenever its write index is 0; this port always returns the newest sample.)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntSeries {
    buffer: Vec<i64>,
    head: usize,
    len: usize,
}

impl IntSeries {
    /// A series holding up to `capacity` samples (at least 1).
    pub fn new(capacity: usize) -> Self {
        IntSeries {
            buffer: vec![0; capacity.max(1)],
            head: 0,
            len: 0,
        }
    }

    /// Adds a sample, dropping the oldest one when full.
    pub fn add(&mut self, value: i64) {
        let cap = self.buffer.len();
        let idx = (self.head + self.len) % cap;
        self.buffer[idx] = value;
        if self.len < cap {
            self.len += 1;
        } else {
            self.head = (self.head + 1) % cap;
        }
    }

    /// The sample at `index`, 0 being the oldest.
    pub fn get(&self, index: usize) -> Option<i64> {
        (index < self.len).then(|| self.buffer[(self.head + index) % self.buffer.len()])
    }

    /// The newest sample, 0 when empty.
    pub fn last(&self) -> i64 {
        self.len
            .checked_sub(1)
            .and_then(|i| self.get(i))
            .unwrap_or(0)
    }

    /// Number of samples stored.
    pub fn size(&self) -> usize {
        self.len
    }

    /// Maximum number of samples.
    pub fn capacity(&self) -> usize {
        self.buffer.len()
    }

    /// The samples from oldest to newest.
    pub fn to_vec(&self) -> Vec<i64> {
        (0..self.len).filter_map(|i| self.get(i)).collect()
    }
}

/// Which series of a [`TorrentStats`] to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeriesMetric {
    /// When each sample was taken (milliseconds since the Unix epoch).
    Time,
    /// Download rate in bytes/s.
    DownloadRate,
    /// Upload rate in bytes/s.
    UploadRate,
}

/// Rolling statistics of one torrent. Feed it every `StateUpdate` status with [`TorrentStats::update`].
///
/// ```
/// use rlibtorrent::series::{SeriesMetric, TorrentStats};
/// use rlibtorrent::Sha1Hash;
///
/// let stats = TorrentStats::new(Sha1Hash([1; 20]), 60);
/// assert_eq!(stats.max_samples(), 60);
/// assert_eq!(stats.series(SeriesMetric::DownloadRate).size(), 0);
/// ```
#[derive(Debug, Clone)]
pub struct TorrentStats {
    info_hash: Sha1Hash,
    max_samples: usize,
    time: IntSeries,
    download: IntSeries,
    upload: IntSeries,
    last: Option<TorrentStatus>,
}

impl TorrentStats {
    /// Statistics for the torrent with this v1 info hash, keeping `max_samples` samples per series.
    pub fn new(info_hash: Sha1Hash, max_samples: usize) -> Self {
        TorrentStats {
            info_hash,
            max_samples,
            time: IntSeries::new(max_samples),
            download: IntSeries::new(max_samples),
            upload: IntSeries::new(max_samples),
            last: None,
        }
    }

    /// Samples kept per series.
    pub fn max_samples(&self) -> usize {
        self.max_samples
    }

    /// One of the series.
    pub fn series(&self, metric: SeriesMetric) -> &IntSeries {
        match metric {
            SeriesMetric::Time => &self.time,
            SeriesMetric::DownloadRate => &self.download,
            SeriesMetric::UploadRate => &self.upload,
        }
    }

    /// The newest sample of a series.
    pub fn last(&self, metric: SeriesMetric) -> i64 {
        self.series(metric).last()
    }

    /// Records a status; statuses of other torrents are ignored.
    pub fn update(&mut self, status: &TorrentStatus) {
        if status.info_hash.v1() != Some(&self.info_hash.0) {
            return;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
        self.time.add(now);
        self.download.add(i64::from(status.download_rate));
        self.upload.add(i64::from(status.upload_rate));
        self.last = Some(status.clone());
    }

    fn get<T: Default>(&self, f: impl Fn(&TorrentStatus) -> T) -> T {
        self.last.as_ref().map(f).unwrap_or_default()
    }

    /// Total bytes downloaded.
    pub fn total_download(&self) -> i64 {
        self.get(|s| s.total_download)
    }
    /// Total bytes uploaded.
    pub fn total_upload(&self) -> i64 {
        self.get(|s| s.total_upload)
    }
    /// Total payload bytes downloaded.
    pub fn total_payload_download(&self) -> i64 {
        self.get(|s| s.total_payload_download)
    }
    /// Total payload bytes uploaded.
    pub fn total_payload_upload(&self) -> i64 {
        self.get(|s| s.total_payload_upload)
    }
    /// Bytes done.
    pub fn total_done(&self) -> i64 {
        self.get(|s| s.total_done)
    }
    /// Wanted bytes done.
    pub fn total_wanted_done(&self) -> i64 {
        self.get(|s| s.total_wanted_done)
    }
    /// Wanted bytes.
    pub fn total_wanted(&self) -> i64 {
        self.get(|s| s.total_wanted)
    }
    /// Lifetime uploaded bytes.
    pub fn all_time_upload(&self) -> i64 {
        self.get(|s| s.all_time_upload)
    }
    /// Lifetime downloaded bytes.
    pub fn all_time_download(&self) -> i64 {
        self.get(|s| s.all_time_download)
    }
    /// Progress in `0.0..=1.0`.
    pub fn progress(&self) -> f32 {
        self.get(|s| s.progress)
    }
    /// Progress in parts per million.
    pub fn progress_ppm(&self) -> i32 {
        self.get(|s| s.progress_ppm)
    }
    /// Current download rate.
    pub fn download_rate(&self) -> i32 {
        self.get(|s| s.download_rate)
    }
    /// Current upload rate.
    pub fn upload_rate(&self) -> i32 {
        self.get(|s| s.upload_rate)
    }
    /// Current payload download rate.
    pub fn download_payload_rate(&self) -> i32 {
        self.get(|s| s.download_payload_rate)
    }
    /// Current payload upload rate.
    pub fn upload_payload_rate(&self) -> i32 {
        self.get(|s| s.upload_payload_rate)
    }
    /// Connected seeds.
    pub fn num_seeds(&self) -> i32 {
        self.get(|s| s.num_seeds)
    }
    /// Connected peers.
    pub fn num_peers(&self) -> i32 {
        self.get(|s| s.num_peers)
    }
    /// Known seeds.
    pub fn list_seeds(&self) -> i32 {
        self.get(|s| s.list_seeds)
    }
    /// Known peers.
    pub fn list_peers(&self) -> i32 {
        self.get(|s| s.list_peers)
    }
    /// Pieces we have.
    pub fn num_pieces(&self) -> i32 {
        self.get(|s| s.num_pieces)
    }
    /// Connections.
    pub fn num_connections(&self) -> i32 {
        self.get(|s| s.num_connections)
    }
    /// The torrent state (`CheckingFiles` before the first update).
    pub fn state(&self) -> TorrentState {
        self.last
            .as_ref()
            .map_or(TorrentState::CheckingFiles, |s| s.state)
    }
    /// True when resume data should be saved.
    pub fn need_save_resume(&self) -> bool {
        self.get(|s| s.flags.contains(TorrentFlags::NEED_SAVE_RESUME))
    }
    /// True when the torrent is paused.
    pub fn is_paused(&self) -> bool {
        self.get(|s| s.flags.contains(TorrentFlags::PAUSED))
    }
    /// True when pieces are downloaded in order.
    pub fn is_sequential_download(&self) -> bool {
        self.get(|s| s.flags.contains(TorrentFlags::SEQUENTIAL_DOWNLOAD))
    }
    /// True while seeding.
    pub fn is_seeding(&self) -> bool {
        self.get(|s| s.is_seeding)
    }
    /// True when all wanted pieces are done.
    pub fn is_finished(&self) -> bool {
        self.get(|s| s.is_finished)
    }
}
