//! A handle to a torrent inside a session: [`TorrentHandle`], the equivalent of jlibtorrent's `TorrentHandle`.

use crate::error::{Error, Result};
use crate::ffi_util::{check, check_ptr, cstring, take_bytes, take_string};
use crate::flags::{PauseFlags, ResumeDataFlags, StatusFlags, TorrentFlags};
use crate::info_hash::InfoHash;
use crate::peer_networks::PeerNetworks;
use crate::torrent_info::{TorrentInfo, Tracker};
use crate::torrent_status::TorrentStatus;
use rlibtorrent_sys as sys;

/// `force_reannounce_with` flag: announce even if the tracker's minimum interval has not passed.
pub const REANNOUNCE_IGNORE_MIN_INTERVAL: u8 = 1;
/// `force_reannounce_with` flag: announce with high priority, skipping the announce queue.
pub const REANNOUNCE_HIGH_PRIORITY: u8 = 2;

/// A copy of libtorrent's `torrent_handle`: a weak reference to a torrent that lives in a session.
///
/// Cloning is cheap. All methods are safe to call from any thread. Once the torrent has been removed and libtorrent
/// has released it (a moment after the `TorrentRemoved` alert) every method that needs it fails with
/// [`Error::InvalidHandle`]; a handle never dangles.
///
/// ```no_run
/// use rlibtorrent::{AddTorrentParams, Session, SettingsPack};
///
/// let session = Session::new(&SettingsPack::new())?;
/// let mut params = AddTorrentParams::from_magnet("magnet:?xt=urn:btih:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")?;
/// params.set_save_path("/tmp")?;
/// let handle = session.add_torrent(&params)?;
/// handle.pause()?;
/// println!("{:?}", handle.status()?.state);
/// # Ok::<(), rlibtorrent::Error>(())
/// ```
pub struct TorrentHandle {
    raw: *mut sys::rlt_torrent,
}

// SAFETY: lt::torrent_handle is a weak_ptr plus a session pointer; its member functions post to the
// session's io thread and are documented thread safe. The shim never mutates the handle itself.
unsafe impl Send for TorrentHandle {}
// SAFETY: see above; all methods take &self.
unsafe impl Sync for TorrentHandle {}

impl TorrentHandle {
    pub(crate) fn from_raw(raw: *mut sys::rlt_torrent) -> Result<Self> {
        check_ptr(raw).map(|raw| TorrentHandle { raw })
    }

    /// Clones a handle that is borrowed from a native alert batch.
    ///
    /// # Safety
    /// `p` must be a live `rlt_torrent` (null gives `None`).
    pub(crate) unsafe fn from_borrowed(p: *const sys::rlt_torrent) -> Option<Self> {
        if p.is_null() {
            return None;
        }
        // SAFETY: the caller guarantees p is live; the clone is independent of it.
        let raw = unsafe { sys::rlt_torrent_clone(p) };
        (!raw.is_null()).then_some(TorrentHandle { raw })
    }

    pub(crate) fn as_ptr(&self) -> *const sys::rlt_torrent {
        self.raw
    }

    /// True while the torrent is in its session.
    ///
    /// <!-- libtorrent:torrent_handle::is_valid -->
    /// Returns true if this handle refers to a valid torrent and false if it hasn't been initialized or if the torrent it refers to has been removed from the session AND destructed.
    ///
    /// To tell if the torrent_handle is in the session, use torrent_handle::in_session(). This will return true before session_handle::remove_torrent() is called, and false afterward.
    ///
    /// Clients should only use is_valid() to determine if the result of session::find_torrent() was successful.
    ///
    /// Unlike other member functions which return a value, is_valid() completes immediately, without blocking on a result from the network thread. Also unlike other functions, it never throws the system_error exception.
    pub fn is_valid(&self) -> bool {
        // SAFETY: raw is live for &self.
        unsafe { sys::rlt_torrent_is_valid(self.raw) != 0 }
    }

    fn ensure_valid(&self) -> Result<()> {
        if self.is_valid() {
            Ok(())
        } else {
            Err(Error::InvalidHandle)
        }
    }

    /// The torrent's info hash.
    ///
    /// <!-- libtorrent:torrent_handle::info_hash -->
    /// returns the info-hash(es) of the torrent. If this handle is to a torrent that hasn't loaded yet (for instance by being added) by a URL, the returned value is undefined. The `info_hash()` returns the SHA-1 info-hash for v1 torrents and a truncated hash for v2 torrents. For the full v2 info-hash, use `info_hashes()` instead.
    pub fn info_hash(&self) -> Result<InfoHash> {
        self.ensure_valid()?;
        // SAFETY: raw is live for &self.
        Ok(InfoHash::from_raw(&unsafe {
            sys::rlt_torrent_info_hash(self.raw)
        }))
    }

    /// A full snapshot of the torrent's state.
    ///
    /// <!-- libtorrent:torrent_handle::status -->
    /// `status()` will return a structure with information about the status of this torrent. If the torrent_handle is invalid, it will throw system_error exception. See torrent_status. The `flags` argument filters what information is returned in the torrent_status. Some information in there is relatively expensive to calculate, and if you're not interested in it (and see performance issues), you can filter them out.
    ///
    /// The `status()` function will block until the internal libtorrent thread responds with the torrent_status object. To avoid blocking, instead call `post_status()`. It will trigger posting of a state_update_alert with a single torrent_status object for this torrent.
    ///
    /// In order to get regular updates for torrents whose status changes, consider calling session::post_torrent_updates()`` instead.
    ///
    /// By default everything is included. The flags you can use to decide what to *include* are defined in this class.
    pub fn status(&self) -> Result<TorrentStatus> {
        self.status_with(StatusFlags::ALL)
    }

    /// A snapshot computing only what `flags` asks for (cheaper for polling).
    pub fn status_with(&self, flags: StatusFlags) -> Result<TorrentStatus> {
        self.ensure_valid()?;
        // SAFETY: zeroed is a valid bit pattern for the plain-data status (null pointers, zero numbers).
        let mut raw: sys::rlt_torrent_status = unsafe { std::mem::zeroed() };
        // SAFETY: raw is a valid destination; the call fills it, and we clear its strings afterwards.
        let rc = unsafe { sys::rlt_torrent_status_get(self.raw, flags.bits(), &mut raw) };
        check(rc)?;
        // SAFETY: the shim initialised raw completely; strings are valid until clear.
        let status = unsafe { TorrentStatus::from_raw(&raw) };
        // SAFETY: raw's strings were allocated by the shim and are freed exactly once here.
        unsafe { sys::rlt_torrent_status_clear(&mut raw) };
        Ok(status)
    }

    /// Pauses the torrent (it stays in the session).
    ///
    /// <!-- libtorrent:torrent_handle::pause -->
    /// `pause()`, and `resume()` will disconnect all peers and reconnect all peers respectively. When a torrent is paused, it will however remember all share ratios to all peers and remember all potential (not connected) peers. Torrents may be paused automatically if there is a file error (e.g. disk full) or something similar. See file_error_alert.
    ///
    /// For possible values of the `flags` parameter, see pause_flags_t.
    ///
    /// To know if a torrent is paused or not, call `torrent_handle::flags()` and check for the `torrent_status::paused` flag.
    ///
    /// .. note:: Torrents that are auto-managed may be automatically resumed again. It does not make sense to pause an auto-managed torrent without making it not auto-managed first. Torrents are auto-managed by default when added to the session. For more information, see queuing_.
    pub fn pause(&self) -> Result<()> {
        self.pause_with(PauseFlags::NONE)
    }

    /// Pauses with flags, e.g. [`PauseFlags::GRACEFUL_PAUSE`].
    pub fn pause_with(&self, flags: PauseFlags) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_pause(self.raw, flags.bits()) })
    }

    /// Resumes a paused torrent.
    pub fn resume(&self) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_resume(self.raw) })
    }

    /// Re-checks the files on disk.
    ///
    /// <!-- libtorrent:torrent_handle::force_recheck -->
    /// `force_recheck` puts the torrent back in a state where it assumes to have no resume data. All peers will be disconnected and the torrent will stop announcing to the tracker. The torrent will be added to the checking queue, and will be checked (all the files will be read and compared to the piece hashes). Once the check is complete, the torrent will start connecting to peers again, as normal. The torrent will be placed last in queue, i.e. its queue position will be the highest of all torrents in the session.
    pub fn force_recheck(&self) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_force_recheck(self.raw) })
    }

    /// Announces to the trackers now (all of them with `tracker_index` -1).
    ///
    /// <!-- libtorrent:torrent_handle::force_reannounce -->
    /// `force_reannounce()` will force this torrent to do another tracker request, to receive new peers. The `seconds` argument specifies how many seconds from now to issue the tracker announces.
    ///
    /// If the tracker's `min_interval` has not passed since the last announce, the forced announce will be scheduled to happen immediately as the `min_interval` expires. This is to honor trackers minimum re-announce interval settings.
    ///
    /// The `tracker_index` argument specifies which tracker to re-announce. If set to -1 (which is the default), all trackers are re-announce.
    ///
    /// The `flags` argument can be used to affect the re-announce. See ignore_min_interval and high_priority.
    ///
    /// `force_dht_announce` will announce the torrent to the DHT immediately.
    ///
    /// `force_lsd_announce` will announce the torrent on LSD immediately.
    pub fn force_reannounce(&self, seconds: i32, tracker_index: i32) -> Result<()> {
        self.force_reannounce_with(seconds, tracker_index, 0)
    }

    /// Like [`TorrentHandle::force_reannounce`] with libtorrent's reannounce flags
    /// ([`REANNOUNCE_IGNORE_MIN_INTERVAL`], [`REANNOUNCE_HIGH_PRIORITY`]).
    pub fn force_reannounce_with(&self, seconds: i32, tracker_index: i32, flags: u8) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_force_reannounce(self.raw, seconds, tracker_index, flags) })
    }

    /// Announces to the DHT now.
    pub fn force_dht_announce(&self) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_force_dht_announce(self.raw) })
    }

    /// Asks for resume data; the answer arrives as a `SaveResumeData` alert (or `SaveResumeDataFailed`).
    ///
    /// <!-- libtorrent:torrent_handle::save_resume_data -->
    /// `save_resume_data()` and `get_resume_data()` asks libtorrent to generate fast-resume data for this torrent. The fast resume data (stored in an add_torrent_params object) can be used to resume a torrent in the next session without having to check all files for which pieces have been downloaded. It can also be used to save a .torrent file for a torrent_handle.
    ///
    /// `get_resume_data()` is synchronous and will block the calling thread until the resume data is ready and returned from the libtorrent main thread. / `save_resume_data()` is asynchronous. It will return immediately and deliver the resume data is when it's done through a save_resume_data_alert.
    ///
    /// The operation will fail, and post a save_resume_data_failed_alert instead, in the following cases:
    ///
    /// 1. The torrent is in the process of being removed.
    /// 2. No torrent state has changed since the last saving of resume data, and the only_if_modified flag is set. metadata (see libtorrent's metadata-from-peers_ extension)
    ///
    /// Note that some counters may be outdated by the time you receive the fast resume data
    ///
    /// When saving resume data because of shutting down, make sure not to remove_torrent() before you receive the save_resume_data_alert. There's no need to pause the session or torrent when saving resume data.
    ///
    /// The paused state of a torrent is saved in the resume data, so pausing all torrents before saving resume data will all torrents be restored in a paused state.
    ///
    /// .. note:: It is typically a good idea to save resume data whenever a torrent is completed or paused. If you save resume data for torrents when they are paused, you can accelerate the shutdown process by not saving resume data again for those torrents. Completed torrents should have their resume data saved when they complete and on exit, since their statistics might be updated.
    ///
    /// Example code to pause and save resume data for all torrents and wait for the alerts:
    ///
    /// ```text
    /// extern int outstanding_resume_data; // global counter of outstanding resume data
    /// std::vector<torrent_handle> handles = ses.get_torrents();
    /// for (torrent_handle const& h : handles) try
    /// {
    ///     h.save_resume_data(torrent_handle::only_if_modified);
    ///     ++outstanding_resume_data;
    /// }
    /// catch (lt::system_error const& e)
    /// {
    ///     // the handle was invalid, ignore this one and move to the next
    /// }
    ///
    /// while (outstanding_resume_data > 0)
    /// {
    ///     // if we don't get an alert within 30 seconds, abort
    ///     if (!ses.wait_for_alert(seconds(30))) break;
    ///
    /// std::vector<alert*> alerts;
    /// ses.pop_alerts(&alerts);
    ///
    /// for (alert* i : alerts)
    /// {
    ///     if (alert_cast<save_resume_data_failed_alert>(i))
    ///     {
    ///         process_alert(i);
    ///         --outstanding_resume_data;
    ///         continue;
    ///     }
    ///
    /// save_resume_data_alert const* rd = alert_cast<save_resume_data_alert>(i);
    /// if (rd == nullptr)
    /// {
    ///     process_alert(i);
    ///     continue;
    /// }
    ///
    ///         std::ofstream out((rd->params.save_path
    ///             + "/" + rd->params.name + ".fastresume").c_str()
    ///             , std::ios_base::binary);
    ///         std::vector<char> buf = write_resume_data_buf(rd->params);
    ///         out.write(buf.data(), buf.size());
    ///         --outstanding_resume_data;
    ///     }
    /// }
    /// ```
    ///
    /// .. note:: Note how `outstanding_resume_data` is a global counter in this example. This is deliberate, otherwise there is a race condition for torrents that was just asked to save their resume data, they posted the alert, but it has not been received yet. Those torrents would report that they don't need to save resume data again, and skipped by the initial loop, and thwart the counter otherwise.
    pub fn save_resume_data(&self, flags: ResumeDataFlags) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_save_resume_data(self.raw, flags.bits()) })
    }

    /// True when the torrent's state changed since the last resume data save.
    ///
    /// <!-- libtorrent:torrent_handle::need_save_resume_data -->
    /// This function returns true if anything that is stored in the resume data has changed since the last time resume data was saved. The overload that takes `flags` let you ask if specific categories of properties have changed. These flags have the same behavior as in the save_resume_data() call.
    ///
    /// This is a *blocking* call. It will wait for a response from libtorrent's main thread. A way to avoid blocking is to instead call save_resume_data() directly, specifying the conditions under which resume data should be saved.
    ///
    /// .. note:: A torrent's resume data is considered saved as soon as the save_resume_data_alert is posted. It is important to make sure this alert is received and handled in order for this function to be meaningful.
    pub fn need_save_resume_data(&self) -> Result<bool> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        Ok(unsafe { sys::rlt_torrent_need_save_resume_data(self.raw) } > 0)
    }

    /// The torrent flags.
    ///
    /// <!-- libtorrent:torrent_handle::flags -->
    /// sets and gets the torrent state flags. See torrent_flags_t. The `set_flags` overload that take a mask will affect all flags part of the mask, and set their values to what the `flags` argument is set to. This allows clearing and setting flags in a single function call. The `set_flags` overload that just takes flags, sets all the specified flags and leave any other flags unchanged. `unset_flags` clears the specified flags, while leaving any other flags unchanged.
    ///
    /// The `seed_mode` flag is special, it can only be cleared once the torrent has been added, and it can only be set as part of the add_torrent_params flags, when adding the torrent.
    ///
    /// The `disable_v1_hashes`, `allow_i2p_peers` and `allow_clearnet_peers` flags can only be set in add_torrent_params when adding the torrent. `set_flags()` and `unset_flags()` leave them unchanged.
    pub fn flags(&self) -> Result<TorrentFlags> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        Ok(TorrentFlags(unsafe { sys::rlt_torrent_flags(self.raw) }))
    }

    /// Sets the flags in `flags` (all of them) .
    pub fn set_flags(&self, flags: TorrentFlags) -> Result<()> {
        self.set_flags_masked(flags, flags)
    }

    /// Sets the bits of `mask` to the values they have in `flags`.
    pub fn set_flags_masked(&self, flags: TorrentFlags, mask: TorrentFlags) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_set_flags(self.raw, flags.bits(), mask.bits()) })
    }

    /// Downloads in order only the pieces `first..=last` (and sets sequential download); the
    /// rest by priority, as without it. (Episodist's addition: libtorrent 2.1's
    /// torrent_handle::set_sequential_range.)
    pub fn set_sequential_range(&self, first: i32, last: i32) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_set_sequential_range(self.raw, first, last) })
    }

    /// Clears the flags in `flags`.
    pub fn unset_flags(&self, flags: TorrentFlags) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_unset_flags(self.raw, flags.bits()) })
    }

    /// Upload rate limit in bytes/s (0 or -1: unlimited).
    ///
    /// <!-- libtorrent:torrent_handle::set_upload_limit -->
    /// `set_upload_limit` will limit the upload bandwidth used by this particular torrent to the limit you set. It is given as the number of bytes per second the torrent is allowed to upload. `set_download_limit` works the same way but for download bandwidth instead of upload bandwidth. Note that setting a higher limit on a torrent then the global limit (`settings_pack::upload_rate_limit`) will not override the global rate limit. The torrent can never upload more than the global rate limit.
    ///
    /// `upload_limit` and `download_limit` will return the current limit setting, for upload and download, respectively.
    ///
    /// Local peers are not rate limited by default. see peer-classes_.
    pub fn set_upload_limit(&self, limit: i32) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_set_upload_limit(self.raw, limit) })
    }

    /// Download rate limit in bytes/s (0 or -1: unlimited).
    pub fn set_download_limit(&self, limit: i32) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_set_download_limit(self.raw, limit) })
    }

    /// The upload rate limit.
    pub fn upload_limit(&self) -> Result<i32> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        Ok(unsafe { sys::rlt_torrent_upload_limit(self.raw) })
    }

    /// The download rate limit.
    pub fn download_limit(&self) -> Result<i32> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        Ok(unsafe { sys::rlt_torrent_download_limit(self.raw) })
    }

    /// Caps the number of connections for this torrent.
    ///
    /// <!-- libtorrent:torrent_handle::set_max_connections -->
    /// `set_max_connections()` sets the maximum number of connection this torrent will open. If all connections are used up, incoming connections may be refused or poor connections may be closed. This must be at least 2. The default is unlimited number of connections. If -1 is given to the function, it means unlimited. There is also a global limit of the number of connections, set by `connections_limit` in settings_pack.
    ///
    /// `max_connections()` returns the current settings.
    pub fn set_max_connections(&self, n: i32) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_set_max_connections(self.raw, n) })
    }

    /// Caps the number of upload slots for this torrent.
    ///
    /// <!-- libtorrent:torrent_handle::set_max_uploads -->
    /// `set_max_uploads()` sets the maximum number of peers that's unchoked at the same time on this torrent. If you set this to -1, there will be no limit. This defaults to infinite. The primary setting controlling this is the global unchoke slots limit, set by unchoke_slots_limit in settings_pack.
    ///
    /// `max_uploads()` returns the current settings.
    pub fn set_max_uploads(&self, n: i32) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_set_max_uploads(self.raw, n) })
    }

    /// The connection cap.
    pub fn max_connections(&self) -> Result<i32> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        Ok(unsafe { sys::rlt_torrent_max_connections(self.raw) })
    }

    /// The upload slot cap.
    pub fn max_uploads(&self) -> Result<i32> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        Ok(unsafe { sys::rlt_torrent_max_uploads(self.raw) })
    }

    /// The torrent's metadata; `None` until a magnet link has fetched it. The returned [`TorrentInfo`]
    /// owns its data and outlives the torrent.
    pub fn torrent_info(&self) -> Result<Option<TorrentInfo>> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        let p = unsafe { sys::rlt_torrent_tinfo(self.raw) };
        Ok((!p.is_null()).then(|| TorrentInfo::from_raw(p).expect("non-null")))
    }

    /// A copy of the torrent's metadata that also holds the v2 piece layers; `None` until the metadata is
    /// known (jlibtorrent `torrentFileWithHashes()`).
    ///
    /// [`torrent_info`](Self::torrent_info) leaves the layers out; they are needed to write a v2 or hybrid
    /// `.torrent` from a session. Prefer saving resume data when you can, this copies the hashes.
    pub fn torrent_file_with_hashes(&self) -> Result<Option<TorrentInfo>> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        let p = unsafe { sys::rlt_torrent_tinfo_with_hashes(self.raw) };
        Ok((!p.is_null()).then(|| TorrentInfo::from_raw(p).expect("non-null")))
    }

    /// Connects to a peer now. `flags` are libtorrent's pex flags (0 for none), `source` its peer source.
    ///
    /// <!-- libtorrent:torrent_handle::connect_peer -->
    /// `connect_peer()` is a way to manually connect to peers that one believe is a part of the torrent. If the peer does not respond, or is not a member of this torrent, it will simply be disconnected. No harm can be done by using this other than an unnecessary connection attempt is made. If the torrent is uninitialized or in queued or checking mode, this will throw system_error. The second (optional) argument will be bitwise ORed into the source mask of this peer. Typically this is one of the source flags in peer_info. i.e. `tracker`, `pex`, `dht` etc.
    ///
    /// For possible values of `flags`, see pex_flags_t.
    pub fn connect_peer(&self, host: &str, port: u16, flags: u8, source: u8) -> Result<()> {
        self.ensure_valid()?;
        let c = cstring(host)?;
        // SAFETY: raw is live; c is valid for the call.
        check(unsafe {
            sys::rlt_torrent_connect_peer(self.raw, c.as_ptr(), i32::from(port), flags, source)
        })
    }

    /// Adds a tracker.
    pub fn add_tracker(&self, url: &str, tier: i32) -> Result<()> {
        self.ensure_valid()?;
        let c = cstring(url)?;
        // SAFETY: raw is live; c is valid for the call.
        check(unsafe { sys::rlt_torrent_add_tracker(self.raw, c.as_ptr(), tier) })
    }

    /// Replaces all trackers.
    pub fn replace_trackers(&self, trackers: &[Tracker]) -> Result<()> {
        self.ensure_valid()?;
        let urls: Vec<_> = trackers
            .iter()
            .map(|t| cstring(&t.url))
            .collect::<Result<_>>()?;
        let ptrs: Vec<_> = urls.iter().map(|c| c.as_ptr()).collect();
        let tiers: Vec<i32> = trackers.iter().map(|t| i32::from(t.tier)).collect();
        // SAFETY: raw is live; ptrs and tiers hold n valid entries, and the C strings outlive the call.
        check(unsafe {
            sys::rlt_torrent_replace_trackers(self.raw, ptrs.as_ptr(), tiers.as_ptr(), ptrs.len())
        })
    }

    /// The current trackers.
    ///
    /// <!-- libtorrent:torrent_handle::trackers -->
    /// `trackers()` returns the list of trackers for this torrent. The announce entry contains both a string `url` which specify the announce url for the tracker as well as an int `tier`, which is specifies the order in which this tracker is tried. If you want libtorrent to use another list of trackers for this torrent, you can use `replace_trackers()` which takes a list of the same form as the one returned from `trackers()` and will replace it. If you want an immediate effect, you have to call force_reannounce(). See announce_entry.
    ///
    /// `post_trackers()` is the asynchronous version of `trackers()`. It will trigger a tracker_list_alert to be posted.
    ///
    /// `add_tracker()` will look if the specified tracker is already in the set. If it is, it doesn't do anything. If it's not in the current set of trackers, it will insert it in the tier specified in the announce_entry.
    ///
    /// The updated set of trackers will be saved in the resume data, and when a torrent is started with resume data, the trackers from the resume data will replace the original ones.
    pub fn trackers(&self) -> Result<Vec<Tracker>> {
        self.ensure_valid()?;
        // SAFETY: raw is live; indices stay below the count read just before.
        unsafe {
            let n = sys::rlt_torrent_num_trackers(self.raw);
            Ok((0..n.max(0))
                .map(|i| Tracker {
                    url: take_string(sys::rlt_torrent_tracker_url(self.raw, i)),
                    tier: sys::rlt_torrent_tracker_tier(self.raw, i) as u8,
                })
                .collect())
        }
    }

    /// The trackers with their full announce state (endpoints, failures, scrape data).
    pub fn announce_entries(&self) -> Result<Vec<crate::announce::AnnounceEntry>> {
        self.ensure_valid()?;
        // SAFETY: raw is live; each info is cleared after its copy; indices stay below the count.
        unsafe {
            let n = sys::rlt_torrent_num_trackers(self.raw);
            let mut out = Vec::new();
            for i in 0..n.max(0) {
                let mut info: sys::rlt_tracker_info = std::mem::zeroed();
                if sys::rlt_torrent_tracker_info(self.raw, i, &mut info) == 0 {
                    out.push(crate::announce::AnnounceEntry::from_raw(&info));
                    sys::rlt_tracker_info_clear(&mut info);
                }
            }
            Ok(out)
        }
    }

    /// Adds a web seed.
    ///
    /// <!-- libtorrent:torrent_handle::add_url_seed -->
    /// `add_url_seed()` adds another url to the torrent's list of url seeds. If the given url already exists in that list, the call has no effect. The torrent will connect to the server and try to download pieces from it, unless it's paused, queued, checking or seeding. `remove_url_seed()` removes the given url if it exists already. `url_seeds()` return a set of the url seeds currently in this torrent. Note that URLs that fails may be removed automatically from the list.
    ///
    /// See http-seeding_ for more information.
    pub fn add_url_seed(&self, url: &str) -> Result<()> {
        self.ensure_valid()?;
        let c = cstring(url)?;
        // SAFETY: raw is live; c is valid for the call.
        check(unsafe { sys::rlt_torrent_add_url_seed(self.raw, c.as_ptr()) })
    }

    /// Removes a web seed.
    pub fn remove_url_seed(&self, url: &str) -> Result<()> {
        self.ensure_valid()?;
        let c = cstring(url)?;
        // SAFETY: raw is live; c is valid for the call.
        check(unsafe { sys::rlt_torrent_remove_url_seed(self.raw, c.as_ptr()) })
    }

    /// Sets the priority of every file (0 skips, 4 normal, 7 top).
    pub fn prioritize_files(&self, priorities: &[u8]) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live; the slice is valid for the call.
        check(unsafe {
            sys::rlt_torrent_prioritize_files(self.raw, priorities.as_ptr(), priorities.len())
        })
    }

    /// The priority of every file.
    pub fn file_priorities(&self) -> Result<Vec<u8>> {
        self.ensure_valid()?;
        // SAFETY: raw is live; take_bytes frees the shim buffer.
        Ok(take_bytes(unsafe {
            sys::rlt_torrent_file_priorities(self.raw)
        }))
    }

    /// The priority of one file.
    ///
    /// <!-- libtorrent:torrent_handle::file_priority -->
    /// `index` must be in the range \[0, number_of_files).
    ///
    /// `file_priority()` queries or sets the priority of file `index`.
    ///
    /// `prioritize_files()` takes a vector that has at as many elements as there are files in the torrent. Each entry is the priority of that file. The function sets the priorities of all the pieces in the torrent based on the vector.
    ///
    /// `get_file_priorities()` returns a vector with the priorities of all files.
    ///
    /// The priority values are the same as for piece_priority(). See download_priority_t.
    ///
    /// Whenever a file priority is changed, all other piece priorities are reset to match the file priorities. In order to maintain special priorities for particular pieces, piece_priority() has to be called again for those pieces.
    ///
    /// You cannot set the file priorities on a torrent that does not yet have metadata or a torrent that is a seed. `file_priority(int, int)` and prioritize_files() are both no-ops for such torrents.
    ///
    /// Since changing file priorities may involve disk operations (of moving files in- and out of the part file), the internal accounting of file priorities happen asynchronously. i.e. setting file priorities and then immediately querying them may not yield the same priorities just set. To synchronize with the priorities taking effect, wait for the file_prio_alert.
    ///
    /// When combining file- and piece priorities, the resume file will record both. When loading the resume data, the file priorities will be applied first, then the piece priorities.
    ///
    /// Moving data from a file into the part file is currently not supported. If a file has its priority set to 0 *after* it has already been created, it will not be moved into the partfile.
    pub fn file_priority(&self, file: i32) -> Result<u8> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        match unsafe { sys::rlt_torrent_file_priority(self.raw, file) } {
            -1 => Err(crate::ffi_util::lt_error()),
            v => Ok(v as u8),
        }
    }

    /// Sets the priority of every piece (one entry per piece).
    pub fn prioritize_pieces(&self, priorities: &[u8]) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live; the slice is valid for the call.
        check(unsafe {
            sys::rlt_torrent_prioritize_pieces(self.raw, priorities.as_ptr(), priorities.len())
        })
    }

    /// The priority of every piece.
    pub fn piece_priorities(&self) -> Result<Vec<u8>> {
        self.ensure_valid()?;
        // SAFETY: raw is live; take_bytes frees the shim buffer.
        Ok(take_bytes(unsafe {
            sys::rlt_torrent_piece_priorities(self.raw)
        }))
    }

    /// Sets the position in the download queue.
    pub fn set_queue_position(&self, position: i32) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_set_queue_position(self.raw, position) })
    }

    /// The web seed URLs currently attached to the torrent.
    pub fn url_seeds(&self) -> Result<Vec<String>> {
        self.ensure_valid()?;
        // SAFETY: raw is live; indices stay below the count read just before.
        unsafe {
            let n = sys::rlt_torrent_num_url_seeds(self.raw);
            Ok((0..n)
                .map(|i| take_string(sys::rlt_torrent_url_seed(self.raw, i)))
                .collect())
        }
    }

    /// Asks for a `PieceAvailability` alert (the `piece_availability` field holds one count per piece).
    ///
    /// <!-- libtorrent:torrent_handle::post_piece_availability -->
    /// The piece availability is the number of peers that we are connected that has advertised having a particular piece. This is the information that libtorrent uses in order to prefer picking rare pieces.
    ///
    /// `post_piece_availability()` will trigger a piece_availability_alert to be posted.
    ///
    /// `piece_availability()` fills the specified `std::vector<int>` with the availability for each piece in this torrent. libtorrent does not keep track of availability for seeds, so if the torrent is seeding the availability for all pieces is reported as 0.
    pub fn post_piece_availability(&self) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_post_piece_availability(self.raw) })
    }

    /// Asks for a `FilePriorities` alert with the priority of every file.
    ///
    /// <!-- libtorrent:torrent_handle::post_file_priorities -->
    /// `post_file_priorities()` will trigger a file_priorities_alert to be posted, containing the download priority of each file in the torrent.
    pub fn post_file_priorities(&self) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_post_file_priorities(self.raw) })
    }

    /// Asks for a file status alert listing the files that are open.
    pub fn post_file_status(&self) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_post_file_status(self.raw) })
    }

    /// Asks for a `FileProgress` alert with the bytes done per file.
    pub fn post_file_progress(&self, piece_granularity: bool) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_post_file_progress(self.raw, u8::from(piece_granularity)) })
    }

    /// Asks for a download queue alert listing the pieces in progress.
    ///
    /// <!-- libtorrent:torrent_handle::post_download_queue -->
    /// `post_download_queue()` triggers a download_queue_alert to be posted. `get_download_queue()` is a synchronous call and returns a vector with information about pieces that are partially downloaded or not downloaded but partially requested. See partial_piece_info for the fields in the returned vector.
    ///
    /// .. warning:: `get_download_queue()` is prone to threading errors. The block_info pointers its return value points to are owned by the session and will be cleared the next time `get_download_queue()` is called. Therefore it's not safe to call this function from multiple threads. Using `post_download_queue()` is a safe alternative.
    pub fn post_download_queue(&self) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_post_download_queue(self.raw) })
    }

    /// True while the torrent is part of its session; same as [`TorrentHandle::is_valid`].
    ///
    /// <!-- libtorrent:torrent_handle::in_session -->
    /// Returns true if the torrent is in the session. It returns true before session::remove_torrent() is called, and false afterward.
    ///
    /// Note that this is a blocking function, unlike torrent_handle::is_valid() which returns immediately.
    pub fn in_session(&self) -> bool {
        self.is_valid()
    }

    /// Sets one piece's priority.
    pub fn set_piece_priority(&self, piece: i32, priority: u8) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_set_piece_priority(self.raw, piece, priority) })
    }

    /// One piece's priority.
    ///
    /// <!-- libtorrent:torrent_handle::piece_priority -->
    /// These functions are used to set and get the priority of individual pieces. By default all pieces have priority 4. That means that the random rarest first algorithm is effectively active for all pieces. You may however change the priority of individual pieces. There are 8 priority levels. 0 means not to download the piece at all. Otherwise, lower priority values means less likely to be picked. Piece priority takes precedence over piece availability. Every piece with priority 7 will be attempted to be picked before a priority 6 piece and so on.
    ///
    /// The default priority of pieces is 4.
    ///
    /// Piece priorities can not be changed for torrents that have not downloaded the metadata yet. Magnet links won't have metadata immediately. see the metadata_received_alert.
    ///
    /// `piece_priority` sets or gets the priority for an individual piece, specified by `index`.
    ///
    /// `prioritize_pieces` takes a vector of integers, one integer per piece in the torrent. All the piece priorities will be updated with the priorities in the vector. The second overload of `prioritize_pieces` that takes a vector of pairs will update the priorities of only select pieces, and leave all other unaffected. Each pair is (piece, priority). That is, the first item is the piece index and the second item is the priority of that piece. Invalid entries, where the piece index or priority is out of range, are not allowed.
    ///
    /// `get_piece_priorities` returns a vector with one element for each piece in the torrent. Each element is the current priority of that piece.
    ///
    /// It's possible to cancel the effect of *file* priorities by setting the priorities for the affected pieces. Care has to be taken when mixing usage of file- and piece priorities.
    pub fn piece_priority(&self, piece: i32) -> Result<u8> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        match unsafe { sys::rlt_torrent_piece_priority(self.raw, piece) } {
            -1 => Err(crate::ffi_util::lt_error()),
            v => Ok(v as u8),
        }
    }

    /// True when we have the piece.
    ///
    /// <!-- libtorrent:torrent_handle::have_piece -->
    /// Returns true if this piece has been completely downloaded and written to disk, and false otherwise.
    pub fn have_piece(&self, piece: i32) -> Result<bool> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        match unsafe { sys::rlt_torrent_have_piece(self.raw, piece) } {
            -1 => Err(crate::ffi_util::lt_error()),
            v => Ok(v == 1),
        }
    }

    /// Moves the files to another directory (progress arrives as storage alerts).
    ///
    /// <!-- libtorrent:torrent_handle::move_storage -->
    /// Moves the file(s) that this torrent are currently seeding from or downloading to. If the given `save_path` is not located on the same drive as the original save path, the files will be copied to the new drive and removed from their original location. This will block all other disk IO, and other torrents download and upload rates may drop while copying the file.
    ///
    /// Since disk IO is performed in a separate thread, this operation is also asynchronous. Once the operation completes, the `storage_moved_alert` is generated, with the new path as the message. If the move fails for some reason, `storage_moved_failed_alert` is generated instead, containing the error message.
    ///
    /// The `flags` argument determines the behavior of the copying/moving of the files in the torrent. see move_flags_t.
    ///
    /// `always_replace_files` is the default and replaces any file that exist in both the source directory and the target directory.
    ///
    /// `fail_if_exist` first check to see that none of the copy operations would cause an overwrite. If it would, it will fail. Otherwise it will proceed as if it was in `always_replace_files` mode. Note that there is an inherent race condition here. If the files in the target directory appear after the check but before the copy or move completes, they will be overwritten. When failing because of files already existing in the target path, the `error` of `move_storage_failed_alert` is set to `boost::system::errc::file_exists`.
    ///
    /// The intention is that a client may use this as a probe, and if it fails, ask the user which mode to use. The client may then re-issue the `move_storage` call with one of the other modes.
    ///
    /// `dont_replace` always keeps the existing file in the target directory, if there is one. The source files will still be removed in that case. Note that it won't automatically re-check files. If an incomplete torrent is moved into a directory with the complete files, pause, move, force-recheck and resume. Without the re-checking, the torrent will keep downloading and files in the new download directory will be overwritten.
    ///
    /// Files that have been renamed to have absolute paths are not moved by this function. Keep in mind that files that don't belong to the torrent but are stored in the torrent's directory may be moved as well. This goes for files that have been renamed to absolute paths that still end up inside the save path.
    ///
    /// When copying files, sparse regions are not likely to be preserved. This makes it proportionally more expensive to move a large torrent when only few pieces have been downloaded, since the files are then allocated with zeros in the destination directory.
    pub fn move_storage(&self, path: &str, flags: u8) -> Result<()> {
        self.ensure_valid()?;
        let c = cstring(path)?;
        // SAFETY: raw is live; c is valid for the call.
        check(unsafe { sys::rlt_torrent_move_storage(self.raw, c.as_ptr(), flags) })
    }

    /// Renames a file inside the torrent.
    ///
    /// <!-- libtorrent:torrent_handle::rename_file -->
    /// Renames the file with the given index asynchronously. The rename operation is complete when either a file_renamed_alert or file_rename_failed_alert is posted. `new_name` must not be empty.
    pub fn rename_file(&self, file: i32, name: &str) -> Result<()> {
        self.ensure_valid()?;
        let c = cstring(name)?;
        // SAFETY: raw is live; c is valid for the call.
        check(unsafe { sys::rlt_torrent_rename_file(self.raw, file, c.as_ptr()) })
    }

    /// Clears the torrent's error state.
    ///
    /// <!-- libtorrent:torrent_handle::clear_error -->
    /// If the torrent is in an error state (i.e. `torrent_status::error` is non-empty), this will clear the error and start the torrent again.
    pub fn clear_error(&self) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_clear_error(self.raw) })
    }

    /// Position in the download queue.
    ///
    /// <!-- libtorrent:torrent_handle::queue_position -->
    /// Every torrent that is added is assigned a queue position exactly one greater than the greatest queue position of all existing torrents. Torrents that are being seeded have -1 as their queue position, since they're no longer in line to be downloaded.
    ///
    /// When a torrent is removed or turns into a seed, all torrents with greater queue positions have their positions decreased to fill in the space in the sequence.
    ///
    /// `queue_position()` returns the torrent's position in the download queue. The torrents with the smallest numbers are the ones that are being downloaded. The smaller number, the closer the torrent is to the front of the line to be started.
    ///
    /// The queue position is also available in the torrent_status.
    ///
    /// The `queue_position_*()` functions adjust the torrents position in the queue. Up means closer to the front and down means closer to the back of the queue. Top and bottom refers to the front and the back of the queue respectively.
    pub fn queue_position(&self) -> Result<i32> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        Ok(unsafe { sys::rlt_torrent_queue_position(self.raw) })
    }

    /// Moves the torrent one step up the queue.
    pub fn queue_position_up(&self) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_queue_up(self.raw) })
    }

    /// Moves the torrent one step down the queue.
    pub fn queue_position_down(&self) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_queue_down(self.raw) })
    }

    /// Moves the torrent to the front of the queue.
    pub fn queue_position_top(&self) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_queue_top(self.raw) })
    }

    /// Moves the torrent to the back of the queue.
    pub fn queue_position_bottom(&self) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_queue_bottom(self.raw) })
    }

    /// Requests a piece's bytes; they arrive as a `ReadPiece` alert.
    ///
    /// <!-- libtorrent:torrent_handle::read_piece -->
    /// This function starts an asynchronous read operation of the specified piece from this torrent. You must have completed the download of the specified piece before calling this function.
    ///
    /// When the read operation is completed, it is passed back through an alert, read_piece_alert. Since this alert is a response to an explicit call, it will always be posted, regardless of the alert mask.
    ///
    /// .. note:: that if you read multiple pieces, the read operations are not guaranteed to finish in the same order as you initiated them.
    ///
    /// .. note:: the size of the buffer passed back in the alert is not necessarily piece_length() long. The last piece or pieces at the end of files (in v2 and hybrid torrents) are not full size.
    pub fn read_piece(&self, piece: i32) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_read_piece(self.raw, piece) })
    }

    /// Hands libtorrent the bytes of a piece (for a torrent in a custom storage flow).
    ///
    /// <!-- libtorrent:torrent_handle::add_piece -->
    /// This function will write `data` to the storage as piece `piece`, as if it had been downloaded from a peer.
    ///
    /// By default, data that's already been downloaded is not overwritten by this buffer. If you trust this data to be correct (and pass the piece hash check) you may pass the overwrite_existing flag. This will instruct libtorrent to overwrite any data that may already have been downloaded with this data.
    ///
    /// Since the data is written asynchronously, you may know that is passed or failed the hash check by waiting for piece_finished_alert or hash_failed_alert.
    ///
    /// Adding pieces while the torrent is being checked (i.e. in torrent_status::checking_files state) is not supported.
    ///
    /// The overload taking a raw pointer to the data is a blocking call. It won't return until the libtorrent thread has copied the data into its disk write buffer. `data` is expected to point to a buffer of as many bytes as the size of the specified piece. For v2-only torrents, pieces at the end of files may not be full sized.
    ///
    /// The data in the buffer is copied and passed on to the disk IO thread to be written at some later point in time.
    ///
    /// The overload taking a `std::vector<char>` is not blocking, it will send the buffer to the main thread and return immediately.
    pub fn add_piece(&self, piece: i32, data: &[u8], overwrite: bool) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live; data is valid for the call (the shim copies it).
        check(unsafe {
            sys::rlt_torrent_add_piece(
                self.raw,
                piece,
                data.as_ptr(),
                data.len(),
                u32::from(overwrite),
            )
        })
    }

    /// Asks the tracker for scrape data.
    ///
    /// <!-- libtorrent:torrent_handle::scrape_tracker -->
    /// `scrape_tracker()` will send a scrape request to a tracker. By default (`idx` = -1) it will scrape the last working tracker. If `idx` is &gt;= 0, the tracker with the specified index will scraped.
    ///
    /// A scrape request queries the tracker for statistics such as total number of incomplete peers, complete peers, number of downloads etc.
    ///
    /// This request will specifically update the `num_complete` and `num_incomplete` fields in the torrent_status struct once it completes. When it completes, it will generate a scrape_reply_alert. If it fails, it will generate a scrape_failed_alert.
    pub fn scrape_tracker(&self, tracker_index: i32) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_scrape_tracker(self.raw, tracker_index) })
    }

    /// Flushes this torrent's disk cache.
    ///
    /// <!-- libtorrent:torrent_handle::flush_cache -->
    /// Instructs libtorrent to flush all the disk caches for this torrent and close all file handles. This is done asynchronously and you will be notified that it's complete through cache_flushed_alert.
    ///
    /// Note that by the time you get the alert, libtorrent may have cached more data for the torrent, but you are guaranteed that whatever cached data libtorrent had by the time you called `torrent_handle::flush_cache()` has been written to disk.
    pub fn flush_cache(&self) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_flush_cache(self.raw) })
    }

    /// Posts a `StateUpdate` alert with this torrent's status.
    pub fn post_status(&self, flags: StatusFlags) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_post_status(self.raw, flags.bits()) })
    }

    /// Posts a `PeerInfo` alert with the connected peers.
    ///
    /// <!-- libtorrent:torrent_handle::post_peer_info -->
    /// Query information about connected peers for this torrent. If the torrent_handle is invalid, it will throw a system_error exception.
    ///
    /// `post_peer_info()` is asynchronous and will trigger the posting of a peer_info_alert. The alert contain a list of peer_info objects, one for each connected peer.
    ///
    /// `get_peer_info()` is synchronous and takes a reference to a vector that will be cleared and filled with one entry for each peer connected to this torrent, given the handle is valid. Each entry in the vector contains information about that particular peer. See peer_info.
    pub fn post_peer_info(&self) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_post_peer_info(self.raw) })
    }

    /// Sets the certificate files of an SSL torrent (paths of the PEM certificate, private key and
    /// Diffie-Hellman parameters, and the key passphrase).
    ///
    /// <!-- libtorrent:torrent_handle::set_ssl_certificate -->
    /// For SSL torrents, use this to specify a path to a .pem file to use as this client's certificate. The certificate must be signed by the certificate in the .torrent file to be valid.
    ///
    /// The set_ssl_certificate_buffer() overload takes the actual certificate, private key and DH params as strings, rather than paths to files.
    ///
    /// `cert` is a path to the (signed) certificate in .pem format corresponding to this torrent.
    ///
    /// `private_key` is a path to the private key for the specified certificate. This must be in .pem format.
    ///
    /// `dh_params` is a path to the Diffie-Hellman parameter file, which needs to be in .pem format. You can generate this file using the openssl command like this: `openssl dhparam -outform PEM -out dhparams.pem 512`.
    ///
    /// `passphrase` may be specified if the private key is encrypted and requires a passphrase to be decrypted.
    ///
    /// Note that when a torrent first starts up, and it needs a certificate, it will suspend connecting to any peers until it has one. It's typically desirable to resume the torrent after setting the SSL certificate.
    ///
    /// If you receive a torrent_need_cert_alert, you need to call this to provide a valid cert. If you don't have a cert you won't be allowed to connect to any peers.
    pub fn set_ssl_certificate(
        &self,
        certificate: &str,
        private_key: &str,
        dh_params: &str,
        passphrase: &str,
    ) -> Result<()> {
        self.ensure_valid()?;
        let (c, k, d, p) = (
            cstring(certificate)?,
            cstring(private_key)?,
            cstring(dh_params)?,
            cstring(passphrase)?,
        );
        // SAFETY: raw is live; all four C strings are valid for the call.
        check(unsafe {
            sys::rlt_torrent_set_ssl_certificate(
                self.raw,
                c.as_ptr(),
                k.as_ptr(),
                d.as_ptr(),
                p.as_ptr(),
            )
        })
    }

    /// A magnet link for this torrent.
    pub fn make_magnet_uri(&self) -> Result<String> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        let p = unsafe { sys::rlt_torrent_make_magnet(self.raw) };
        if p.is_null() {
            return Err(crate::ffi_util::lt_error());
        }
        Ok(take_string(p))
    }

    /// Asks libtorrent to download `piece` within `deadline_ms` milliseconds (streaming). With
    /// `alert_when_available` a `ReadPiece` alert delivers the bytes when the piece completes.
    ///
    /// <!-- libtorrent:torrent_handle::set_piece_deadline -->
    /// This function sets or resets the deadline associated with a specific piece index (`index`). libtorrent will attempt to download this entire piece before the deadline expires. This is not necessarily possible, but pieces with a more recent deadline will always be prioritized over pieces with a deadline further ahead in time. The deadline (and flags) of a piece can be changed by calling this function again.
    ///
    /// If the piece is already downloaded when this call is made, nothing happens, unless the alert_when_available flag is set, in which case it will have the same effect as calling read_piece() for `index`.
    ///
    /// `deadline` is the number of milliseconds until this piece should be completed.
    ///
    /// `reset_piece_deadline` removes the deadline from the piece. If it hasn't already been downloaded, it will no longer be considered a priority.
    ///
    /// `clear_piece_deadlines()` removes deadlines on all pieces in the torrent. As if reset_piece_deadline() was called on all pieces.
    pub fn set_piece_deadline(
        &self,
        piece: i32,
        deadline_ms: i32,
        alert_when_available: bool,
    ) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe {
            sys::rlt_torrent_set_piece_deadline(
                self.raw,
                piece,
                deadline_ms,
                u8::from(alert_when_available),
            )
        })
    }

    /// Removes the deadline of one piece.
    pub fn reset_piece_deadline(&self, piece: i32) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_reset_piece_deadline(self.raw, piece) })
    }

    /// Removes every piece deadline.
    pub fn clear_piece_deadlines(&self) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live.
        check(unsafe { sys::rlt_torrent_clear_piece_deadlines(self.raw) })
    }

    /// True when every bit of `flag` is set on the torrent right now; false for an invalid handle (jlibtorrent
    /// `hasFlag`).
    pub fn has_flag(&self, flag: TorrentFlags) -> bool {
        self.flags().is_ok_and(|f| f.contains(flag))
    }

    /// True when libtorrent has the torrent flagged as an I2P torrent (jlibtorrent `isI2pTorrent`).
    pub fn is_i2p_torrent(&self) -> bool {
        self.has_flag(TorrentFlags::I2P_TORRENT)
    }

    /// Which peer networks the torrent was added with (jlibtorrent `peerNetworks`); [`PeerNetworks::Auto`]
    /// when none was chosen, and for an invalid handle. The choice cannot be changed on a running torrent.
    pub fn peer_networks(&self) -> PeerNetworks {
        self.flags()
            .map_or(PeerNetworks::Auto, PeerNetworks::from_flags)
    }

    /// A number that identifies the torrent in its session for as long as it is in it, the same for every
    /// handle to it; 0 for an invalid handle (jlibtorrent `id`). It is what equality and hashing use.
    ///
    /// <!-- libtorrent:torrent_handle::id -->
    /// returns a unique identifier for this torrent. It's not a dense index. It's not preserved across sessions.
    pub fn id(&self) -> u32 {
        // SAFETY: raw is live.
        unsafe { sys::rlt_torrent_id(self.raw) }
    }

    /// Connects to an I2P peer given the SHA-256 hash of its destination (see `Session` I2P settings).
    pub fn connect_i2p_peer(&self, destination_hash: &[u8; 32], source: u8) -> Result<()> {
        self.ensure_valid()?;
        // SAFETY: raw is live; the hash is 32 readable bytes.
        check(unsafe {
            sys::rlt_torrent_connect_peer_i2p(self.raw, destination_hash.as_ptr(), source)
        })
    }

    /// Bytes done per file.
    ///
    /// <!-- libtorrent:torrent_handle::file_progress -->
    /// This function fills in the supplied vector, or returns a vector, with the number of bytes downloaded of each file in this torrent. The progress values are ordered the same as the files in the torrent_info.
    ///
    /// This operation is not very cheap. Its complexity is *O(n + mj)*. Where *n* is the number of files, *m* is the number of currently downloading pieces and *j* is the number of blocks in a piece.
    ///
    /// The `flags` parameter can be used to specify the granularity of the file progress. If left at the default value of 0, the progress will be as accurate as possible, but also more expensive to calculate. If `torrent_handle::piece_granularity` is specified, the progress will be specified in piece granularity. i.e. only pieces that have been fully downloaded and passed the hash check count. When specifying piece granularity, the operation is a lot cheaper, since libtorrent already keeps track of this internally and no calculation is required.
    pub fn file_progress(&self, piece_granularity: bool) -> Result<Vec<i64>> {
        self.ensure_valid()?;
        let mut out: *mut i64 = std::ptr::null_mut();
        // SAFETY: raw is live; out receives a malloc'd array of n entries (or stays null for n == 0).
        let n = unsafe {
            sys::rlt_torrent_file_progress(self.raw, u8::from(piece_granularity), &mut out)
        };
        if out.is_null() {
            return Ok(Vec::new());
        }
        // SAFETY: out points to n initialised i64 values owned by us; freed once below.
        let v = unsafe { std::slice::from_raw_parts(out, n) }.to_vec();
        // SAFETY: out was malloc'd by the shim, rlt_string_free is its free().
        unsafe { sys::rlt_string_free(out.cast()) };
        Ok(v)
    }
}

impl Clone for TorrentHandle {
    fn clone(&self) -> Self {
        // SAFETY: raw is live for &self.
        Self::from_raw(unsafe { sys::rlt_torrent_clone(self.raw) })
            .expect("out of memory cloning a torrent handle")
    }
}

impl PartialEq for TorrentHandle {
    fn eq(&self, other: &Self) -> bool {
        // SAFETY: both handles are live.
        unsafe { sys::rlt_torrent_equals(self.raw, other.raw) != 0 }
    }
}

impl Eq for TorrentHandle {}

impl std::hash::Hash for TorrentHandle {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.id().hash(state);
    }
}

impl Drop for TorrentHandle {
    fn drop(&mut self) {
        // SAFETY: raw is owned by self and freed exactly once.
        unsafe { sys::rlt_torrent_free(self.raw) }
    }
}

impl std::fmt::Debug for TorrentHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TorrentHandle")
            .field("valid", &self.is_valid())
            .finish()
    }
}
