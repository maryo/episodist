//! Bit flags: [`TorrentFlags`] (jlibtorrent's `torrent_flags_t`), [`AlertCategory`] (`alert_category_t`),
//! [`PauseFlags`], [`RemoveFlags`] (`remove_flags_t`), [`ResumeDataFlags`], [`SaveStateFlags`] and the other flag
//! sets, each the equivalent of the jlibtorrent type of the same name.

use std::ops::{BitAnd, BitOr, BitOrAssign, Not};

macro_rules! flag_type {
    ($(#[$m:meta])* $name:ident($inner:ty) { $($(#[$cm:meta])* $c:ident = $bit:expr),* $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
        pub struct $name(pub $inner);

        impl $name {
            $(
                $(#[$cm])*
                pub const $c: $name = $name((1 as $inner) << $bit);
            )*

            /// No flags set.
            pub const NONE: $name = $name(0);

            /// The raw bits.
            pub const fn bits(self) -> $inner {
                self.0
            }

            /// True when every bit of `other` is set in `self`.
            pub const fn contains(self, other: $name) -> bool {
                self.0 & other.0 == other.0
            }
        }

        impl BitOr for $name {
            type Output = $name;
            fn bitor(self, rhs: $name) -> $name {
                $name(self.0 | rhs.0)
            }
        }
        impl BitOrAssign for $name {
            fn bitor_assign(&mut self, rhs: $name) {
                self.0 |= rhs.0;
            }
        }
        impl BitAnd for $name {
            type Output = $name;
            fn bitand(self, rhs: $name) -> $name {
                $name(self.0 & rhs.0)
            }
        }
        impl Not for $name {
            type Output = $name;
            fn not(self) -> $name {
                $name(!self.0)
            }
        }
    };
}

flag_type! {
    /// Per-torrent behaviour flags (`lt::torrent_flags_t`, jlibtorrent `TorrentFlags`).
    ///
    /// ```
    /// use rlibtorrent::TorrentFlags;
    /// let f = TorrentFlags::PAUSED | TorrentFlags::SEQUENTIAL_DOWNLOAD;
    /// assert!(f.contains(TorrentFlags::PAUSED));
    /// assert!(!f.contains(TorrentFlags::SEED_MODE));
    /// ```
    TorrentFlags(u64) {
        /// Skip hash checking: the files are known complete.
        ///
        /// <!-- libtorrent:torrent_flags::seed_mode -->
        /// If `seed_mode` is set, libtorrent will assume that all files are present for this torrent and that they all match the hashes in the torrent file. Each time a peer requests to download a block, the piece is verified against the hash, unless it has been verified already. If a hash fails, the torrent will automatically leave the seed mode and recheck all the files. The use case for this mode is if a torrent is created and seeded, or if the user already know that the files are complete, this is a way to avoid the initial file checks, and significantly reduce the startup time.
        ///
        /// Setting `seed_mode` on a torrent without metadata (a .torrent file) is a no-op and will be ignored.
        ///
        /// It is not possible to *set* the `seed_mode` flag on a torrent after it has been added to a session. It is possible to *clear* it though.
        SEED_MODE = 0,
        /// The torrent does not download, only uploads (set by libtorrent on disk errors).
        ///
        /// <!-- libtorrent:torrent_flags::upload_mode -->
        /// If `upload_mode` is set, the torrent will be initialized in upload-mode, which means it will not make any piece requests. This state is typically entered on disk I/O errors, and if the torrent is also auto managed, it will be taken out of this state periodically (see `settings_pack::optimistic_disk_retry`).
        ///
        /// This mode can be used to avoid race conditions when adjusting priorities of pieces before allowing the torrent to start downloading.
        ///
        /// If the torrent is auto-managed (`auto_managed`), the torrent will eventually be taken out of upload-mode, regardless of how it got there. If it's important to manually control when the torrent leaves upload mode, don't make it auto managed.
        UPLOAD_MODE = 1,
        /// Share mode: download for the benefit of the swarm.
        ///
        /// <!-- libtorrent:torrent_flags::share_mode -->
        /// determines if the torrent should be added in *share mode* or not. Share mode indicates that we are not interested in downloading the torrent, but merely want to improve our share ratio (i.e. increase it). A torrent started in share mode will do its best to never download more than it uploads to the swarm. If the swarm does not have enough demand for upload capacity, the torrent will not download anything. This mode is intended to be safe to add any number of torrents to, without manual screening, without the risk of downloading more than is uploaded.
        ///
        /// A torrent in share mode sets the priority to all pieces to 0, except for the pieces that are downloaded, when pieces are decided to be downloaded. This affects the progress bar, which might be set to "100% finished" most of the time. Do not change file or piece priorities for torrents in share mode, it will make it not work.
        ///
        /// The share mode has one setting, the share ratio target, see `settings_pack::share_mode_target` for more info.
        SHARE_MODE = 2,
        /// Apply the session's IP filter to this torrent's peers.
        ///
        /// <!-- libtorrent:torrent_flags::apply_ip_filter -->
        /// determines if the IP filter should apply to this torrent or not. By default all torrents are subject to filtering by the IP filter (i.e. this flag is set by default). This is useful if certain torrents needs to be exempt for some reason, being an auto-update torrent for instance.
        APPLY_IP_FILTER = 3,
        /// The torrent is paused.
        ///
        /// <!-- libtorrent:torrent_flags::paused -->
        /// specifies whether or not the torrent is paused. i.e. it won't connect to the tracker or any of the peers until it's resumed. Note that a paused torrent that also has the auto_managed flag set can be started at any time by libtorrent's queuing logic. See queuing_.
        PAUSED = 4,
        /// The queue system manages pausing and resuming.
        ///
        /// <!-- libtorrent:torrent_flags::auto_managed -->
        /// If the torrent is auto-managed (`auto_managed`), the torrent may be resumed at any point, regardless of how it paused. If it's important to manually control when the torrent is paused and resumed, don't make it auto managed.
        ///
        /// If `auto_managed` is set, the torrent will be queued, started and seeded automatically by libtorrent. When this is set, the torrent should also be started as paused. The default queue order is the order the torrents were added. They are all downloaded in that order. For more details, see queuing_.
        AUTO_MANAGED = 5,
        /// Adding a torrent that already exists is an error.
        ///
        /// <!-- libtorrent:torrent_flags::duplicate_is_error -->
        /// used in add_torrent_params to indicate that it's an error to attempt to add a torrent that's already in the session. If it's not considered an error, a handle to the existing torrent is returned. This flag is not saved by write_resume_data(), since it is only meant for adding torrents.
        DUPLICATE_IS_ERROR = 6,
        /// Subscribe to state_update_alert.
        ///
        /// <!-- libtorrent:torrent_flags::update_subscribe -->
        /// on by default and means that this torrent will be part of state updates when calling post_torrent_updates(). This flag is not saved by write_resume_data().
        UPDATE_SUBSCRIBE = 7,
        /// Super seeding (initial seeding) mode.
        ///
        /// <!-- libtorrent:torrent_flags::super_seeding -->
        /// sets the torrent into super seeding/initial seeding mode. If the torrent is not a seed, this flag has no effect.
        SUPER_SEEDING = 8,
        /// Download pieces in order.
        ///
        /// <!-- libtorrent:torrent_flags::sequential_download -->
        /// sets the sequential download state for the torrent. In this mode the piece picker will pick pieces with low index numbers before pieces with high indices. The actual pieces that are picked depend on other factors still, such as which pieces a peer has and whether it is in parole mode or "prefer whole pieces"-mode. Sequential mode is not ideal for streaming media. For that, see set_piece_deadline() instead.
        SEQUENTIAL_DOWNLOAD = 9,
        /// Pause the torrent once its metadata is ready.
        ///
        /// <!-- libtorrent:torrent_flags::stop_when_ready -->
        /// When this flag is set, the torrent will *force stop* whenever it transitions from a non-data-transferring state into a data-transferring state (referred to as being ready to download or seed). This is useful for torrents that should not start downloading or seeding yet, but want to be made ready to do so. A torrent may need to have its files checked for instance, so it needs to be started and possibly queued for checking (auto-managed and started) but as soon as it's done, it should be stopped.
        ///
        /// *Force stopped* means auto-managed is set to false and it's paused. As if the auto_manages flag is cleared and the paused flag is set on the torrent.
        ///
        /// Note that the torrent may transition into a downloading state while setting this flag, and since the logic is edge triggered you may miss the edge. To avoid this race, if the torrent already is in a downloading state when this call is made, it will trigger the stop-when-ready immediately.
        ///
        /// When the stop-when-ready logic fires, the flag is cleared. Any subsequent transitions between downloading and non-downloading states will not be affected, until this flag is set again.
        ///
        /// The behavior is more robust when setting this flag as part of adding the torrent. See add_torrent_params.
        ///
        /// The stop-when-ready flag fixes the inherent race condition of waiting for the state_changed_alert and then call pause(). The download/seeding will most likely start in between posting the alert and receiving the call to pause.
        ///
        /// A downloading state is one where peers are being connected. Which means just downloading the metadata via the `ut_metadata` extension counts as a downloading state. In order to stop a torrent once the metadata has been downloaded, instead set all file priorities to dont_download
        STOP_WHEN_READY = 10,
        /// Replace the torrent's trackers with the ones in the params.
        ///
        /// <!-- libtorrent:torrent_flags::override_trackers -->
        /// when this flag is set, the tracker list in the add_torrent_params object override any trackers from the torrent file. If the flag is not set, the trackers from the add_torrent_params object will be added to the list of trackers used by the torrent. This flag is set by read_resume_data() if there are trackers present in the resume data file. This effectively makes the trackers saved in the resume data take precedence over the original trackers. This includes if there's an empty list of trackers, to support the case where they were explicitly removed in the previous session. This flag is not saved by write_resume_data()
        OVERRIDE_TRACKERS = 11,
        /// Replace the torrent's web seeds with the ones in the params.
        ///
        /// <!-- libtorrent:torrent_flags::override_web_seeds -->
        /// If this flag is set, the web seeds from the add_torrent_params object will override any web seeds in the torrent file. If it's not set, web seeds in the add_torrent_params object will be added to the list of web seeds used by the torrent. This flag is set by read_resume_data() if there are web seeds present in the resume data file. This effectively makes the web seeds saved in the resume data take precedence over the original ones. This includes if there's an empty list of web seeds, to support the case where they were explicitly removed in the previous session. This flag is not saved by write_resume_data()
        OVERRIDE_WEB_SEEDS = 12,
        /// Resume data should be saved (read-only, set by libtorrent).
        ///
        /// <!-- libtorrent:torrent_flags::need_save_resume -->
        /// if this flag is set (which it is by default) the torrent will be considered needing to save its resume data immediately, in the category if_metadata_changed. See resume_data_flags_t and save_resume_data() for details.
        ///
        /// This flag is cleared by a successful call to save_resume_data() This flag is not saved by write_resume_data(), since it represents an ephemeral state of a running torrent.
        NEED_SAVE_RESUME = 13,
        /// Pinned: exempt from queue limits.
        PINNED = 14,
        /// Let the params override values from resume data.
        OVERRIDE_RESUME_DATA = 15,
        /// Merge resume-data trackers with the params' trackers.
        MERGE_RESUME_TRACKERS = 16,
        /// Use the save path stored in the resume data.
        USE_RESUME_SAVE_PATH = 17,
        /// Merge resume-data web seeds with the params' web seeds.
        MERGE_RESUME_HTTP_SEEDS = 18,
        /// Do not use the DHT for this torrent.
        ///
        /// <!-- libtorrent:torrent_flags::disable_dht -->
        /// set this flag to disable DHT for this torrent. This lets you have the DHT enabled for the whole client, and still have specific torrents not participating in it. i.e. not announcing to the DHT nor picking up peers from it.
        DISABLE_DHT = 19,
        /// Do not use local service discovery for this torrent.
        ///
        /// <!-- libtorrent:torrent_flags::disable_lsd -->
        /// set this flag to disable local service discovery for this torrent.
        DISABLE_LSD = 20,
        /// Do not use peer exchange for this torrent.
        ///
        /// <!-- libtorrent:torrent_flags::disable_pex -->
        /// set this flag to disable peer exchange for this torrent.
        DISABLE_PEX = 21,
        /// Do not verify the files when adding (trust the resume data).
        ///
        /// <!-- libtorrent:torrent_flags::no_verify_files -->
        /// if this flag is set, the resume data will be assumed to be correct without validating it against any files on disk. This may be used when restoring a session by loading resume data from disk. It will save time and also delay any hard disk errors until files are actually needed. If the resume data cannot be trusted, or if a torrent is added for the first time to some save path that may already have some of the files, this flag should not be set.
        NO_VERIFY_FILES = 22,
        /// New files default to priority 0 (not downloaded).
        ///
        /// <!-- libtorrent:torrent_flags::default_dont_download -->
        /// default all file priorities to dont_download. This is useful for adding magnet links where the number of files is unknown, but the file_priorities is still set for some files. Any file not covered by the file_priorities list will be set to normal download priority, unless this flag is set, in which case they will be set to 0 (dont_download).
        DEFAULT_DONT_DOWNLOAD = 23,
        /// An I2P torrent: its peers are reached through the I2P network.
        ///
        /// <!-- libtorrent:torrent_flags::i2p_torrent -->
        /// marks the torrent as an "i2p torrent". It is used to decide which peers are allowed when neither allow_i2p_peers nor allow_clearnet_peers is set. In that case, an i2p torrent only uses i2p peers, unless the allow_i2p_mixed setting is enabled, and a torrent without this flag uses both i2p and clearnet peers (i2p peers on the off-chance that a tracker returns them and the session is configured with a SAM connection).
        ///
        /// To control which peers a torrent may use, prefer setting allow_i2p_peers and allow_clearnet_peers, which take precedence over this flag and allow_i2p_mixed.
        ///
        /// Changing this flag on a running torrent does not disconnect or remove peers that are already connected or in the peer list. Whether the ut_pex and i2p_pex extensions are enabled, and whether the DHT nodes from the .torrent file are pinged, is decided when the torrent is added.
        ///
        /// This flag is set automatically when adding a torrent that has at least one tracker whose hostname ends with .i2p. It's also set by parse_magnet_uri(), load_torrent_file() and friends, and read_resume_data() if the tracker list contains such URL.
        I2P_TORRENT = 24,
        /// Disable v1 hashes of a hybrid torrent (behave as a v2 torrent).
        ///
        /// <!-- libtorrent:torrent_flags::disable_v1_hashes -->
        /// For hybrid (v1+v2) torrents, skip SHA-1 (v1) piece hash validation and only verify SHA-256 (v2) hashes. Saves CPU and disk I/O by avoiding the read-back required to compute v1 hashes for incomplete pieces, when v2 validation alone is sufficient. Has no effect on v1-only or v2-only torrents. Cannot be changed after the torrent is added.
        DISABLE_V1_HASHES = 25,
        /// The torrent may use I2P peers (jlibtorrent `TorrentFlags.ALLOW_I2P_PEERS`).
        ///
        /// Together with [`ALLOW_CLEARNET_PEERS`](Self::ALLOW_CLEARNET_PEERS) it selects the peer networks of one
        /// torrent: only this flag means I2P only, only the clearnet flag means clearnet only, both mean mixed,
        /// none means automatic (see [`I2P_TORRENT`](Self::I2P_TORRENT)). When either is set they take
        /// precedence over `I2P_TORRENT` and the `allow_i2p_mixed` setting. It can only be set when the torrent
        /// is added; prefer [`PeerNetworks`](crate::PeerNetworks) to combining the flags by hand.
        ///
        /// <!-- libtorrent:torrent_flags::allow_i2p_peers -->
        /// allow_i2p_peers and allow_clearnet_peers select which networks the torrent may use to find and connect to peers. Clearnet covers everything that isn't i2p: TCP, uTP, WebRTC, web seeds, the DHT, local service discovery and non-i2p trackers.
        ///
        /// ========= ============== ============================================ i2p       clearnet       peers ========= ============== ============================================ not set   not set        determined by i2p_torrent and allow_i2p_mixed set       not set        i2p only not set   set            clearnet only set       set            both i2p and clearnet (mixed) ========= ============== ============================================
        ///
        /// When neither flag is set (the default), an i2p torrent (see i2p_torrent) only uses i2p peers, unless the allow_i2p_mixed setting is enabled. Other torrents use both i2p and clearnet peers. When either flag is set, the flags take precedence over i2p_torrent and allow_i2p_mixed. Mixing i2p and clearnet peers requires setting both flags.
        ///
        /// These flags cannot be changed after the torrent is added. To change them, remove the torrent and add it back with the new flags (and its resume data).
        ALLOW_I2P_PEERS = 26,
        /// The torrent may use clearnet peers: everything that is not I2P (TCP, uTP, WebRTC, web seeds, the DHT,
        /// local service discovery and non-I2P trackers). See [`ALLOW_I2P_PEERS`](Self::ALLOW_I2P_PEERS); like
        /// it, it can only be set when the torrent is added (jlibtorrent `TorrentFlags.ALLOW_CLEARNET_PEERS`).
        ALLOW_CLEARNET_PEERS = 27,
    }
}

impl TorrentFlags {
    /// Every flag bit (a mask for `TorrentHandle::set_flags_masked`).
    pub const ALL: TorrentFlags = TorrentFlags(u64::MAX);
}

flag_type! {
    /// Alert categories (`lt::alert_category_t`): the alert mask selects which categories a session posts.
    ///
    /// ```
    /// use rlibtorrent::AlertCategory;
    /// let mask = AlertCategory::ERROR | AlertCategory::STATUS;
    /// assert_ne!(mask, AlertCategory::ALL);
    /// ```
    AlertCategory(u32) {
        /// Errors.
        ///
        /// <!-- libtorrent:alert_category::error -->
        /// Enables alerts that report an error. This includes:
        ///
        /// * tracker errors
        /// * tracker warnings
        /// * file errors
        /// * resume data failures
        /// * web seed errors
        /// * .torrent files errors
        /// * listen socket errors
        /// * port mapping errors
        ERROR = 0,
        /// Peer events.
        ///
        /// <!-- libtorrent:alert_category::peer -->
        /// Enables alerts when peers send invalid requests, get banned or snubbed.
        PEER = 1,
        /// Port mapping (UPnP, NAT-PMP) events.
        ///
        /// <!-- libtorrent:alert_category::port_mapping -->
        /// Enables alerts for port mapping events. For NAT-PMP and UPnP.
        PORT_MAPPING = 2,
        /// Storage events.
        ///
        /// <!-- libtorrent:alert_category::storage -->
        /// Enables alerts for events related to the storage. File errors and synchronization events for moving the storage, renaming files etc.
        STORAGE = 3,
        /// Tracker events.
        ///
        /// <!-- libtorrent:alert_category::tracker -->
        /// Enables all tracker events. Includes announcing to trackers, receiving responses, warnings and errors.
        TRACKER = 4,
        /// Connection events.
        ///
        /// <!-- libtorrent:alert_category::connect -->
        /// Low level alerts for when peers are connected and disconnected.
        CONNECT = 5,
        /// Torrent status changes.
        ///
        /// <!-- libtorrent:alert_category::status -->
        /// Enables alerts for when a torrent or the session changes state.
        STATUS = 6,
        /// IP block events.
        ///
        /// <!-- libtorrent:alert_category::ip_block -->
        /// Alerts when a peer is blocked by the ip blocker or port blocker.
        IP_BLOCK = 8,
        /// Performance warnings.
        ///
        /// <!-- libtorrent:alert_category::performance_warning -->
        /// Alerts when some limit is reached that might limit the download or upload rate.
        PERFORMANCE_WARNING = 9,
        /// DHT events.
        ///
        /// <!-- libtorrent:alert_category::dht -->
        /// Alerts on events in the DHT node. For incoming searches or bootstrapping being done etc.
        DHT = 10,
        /// Session statistics.
        ///
        /// <!-- libtorrent:alert_category::stats -->
        /// If you enable these alerts, you will receive a stats_alert approximately once every second, for every active torrent. These alerts contain all statistics counters for the interval since the lasts stats alert.
        STATS = 11,
        /// Session log.
        ///
        /// <!-- libtorrent:alert_category::session_log -->
        /// Enables debug logging alerts. These are available unless libtorrent was built with logging disabled (`TORRENT_DISABLE_LOGGING`). The alerts being posted are log_alert and are session wide.
        SESSION_LOG = 13,
        /// Torrent log.
        ///
        /// <!-- libtorrent:alert_category::torrent_log -->
        /// Enables debug logging alerts for torrents. These are available unless libtorrent was built with logging disabled (`TORRENT_DISABLE_LOGGING`). The alerts being posted are torrent_log_alert and are torrent wide debug events.
        TORRENT_LOG = 14,
        /// Peer log.
        ///
        /// <!-- libtorrent:alert_category::peer_log -->
        /// Enables debug logging alerts for peers. These are available unless libtorrent was built with logging disabled (`TORRENT_DISABLE_LOGGING`). The alerts being posted are peer_log_alert and low-level peer events and messages.
        PEER_LOG = 15,
        /// Incoming requests.
        ///
        /// <!-- libtorrent:alert_category::incoming_request -->
        /// enables the incoming_request_alert.
        INCOMING_REQUEST = 16,
        /// DHT log.
        ///
        /// <!-- libtorrent:alert_category::dht_log -->
        /// enables dht_log_alert, debug logging for the DHT
        DHT_LOG = 17,
        /// DHT operations.
        ///
        /// <!-- libtorrent:alert_category::dht_operation -->
        /// enable events from pure dht operations not related to torrents
        DHT_OPERATION = 18,
        /// Port mapping log.
        ///
        /// <!-- libtorrent:alert_category::port_mapping_log -->
        /// enables port mapping log events. This log is useful for debugging the UPnP or NAT-PMP implementation
        PORT_MAPPING_LOG = 19,
        /// Piece picker log.
        ///
        /// <!-- libtorrent:alert_category::picker_log -->
        /// enables verbose logging from the piece picker.
        PICKER_LOG = 20,
        /// File progress.
        ///
        /// <!-- libtorrent:alert_category::file_progress -->
        /// alerts when files complete downloading
        FILE_PROGRESS = 21,
        /// Piece progress.
        ///
        /// <!-- libtorrent:alert_category::piece_progress -->
        /// alerts when pieces complete downloading or fail hash check
        PIECE_PROGRESS = 22,
        /// Upload events.
        ///
        /// <!-- libtorrent:alert_category::upload -->
        /// alerts when we upload blocks to other peers
        UPLOAD = 23,
        /// Block progress.
        ///
        /// <!-- libtorrent:alert_category::block_progress -->
        /// alerts on individual blocks being requested, downloading, finished, rejected, time-out and cancelled. This is likely to post alerts at a high rate.
        BLOCK_PROGRESS = 24,
    }
}

impl AlertCategory {
    /// Every category (what libtorrent calls `alert_category::all`).
    pub const ALL: AlertCategory = AlertCategory(0x7fff_ffff);
}

flag_type! {
    /// Flags for [`Session::remove_torrent`](crate::Session::remove_torrent).
    RemoveFlags(u8) {
        /// Also delete the downloaded files.
        DELETE_FILES = 0,
        /// Also delete the part file.
        DELETE_PARTFILE = 1,
    }
}

flag_type! {
    /// Flags for [`TorrentHandle::save_resume_data`](crate::TorrentHandle::save_resume_data).
    ResumeDataFlags(u8) {
        /// Flush the disk cache first.
        FLUSH_DISK_CACHE = 0,
        /// Include the info dictionary (metadata) in the resume data.
        SAVE_INFO_DICT = 1,
        /// Only save when any counters (upload/download, active time, scrape) changed since the last save.
        IF_COUNTERS_CHANGED = 3,
        /// Only save when blocks were downloaded or verified since the last save.
        IF_DOWNLOAD_PROGRESS = 4,
        /// Only save when configuration options (priorities, rate limits, flags, rename, move) changed.
        IF_CONFIG_CHANGED = 5,
        /// Only save when torrent state (paused, upload mode, super-seeding, seed mode) changed.
        IF_STATE_CHANGED = 6,
        /// Only save when metadata (trackers, web seeds, magnet metadata) changed.
        IF_METADATA_CHANGED = 7,
    }
}

impl ResumeDataFlags {
    /// Save resume data only if anything meaningful has changed since the last save
    /// (`IF_COUNTERS_CHANGED | IF_DOWNLOAD_PROGRESS | IF_CONFIG_CHANGED | IF_STATE_CHANGED | IF_METADATA_CHANGED`,
    /// jlibtorrent `TorrentHandle.ONLY_IF_MODIFIED`).
    pub const ONLY_IF_MODIFIED: ResumeDataFlags = ResumeDataFlags(
        Self::IF_COUNTERS_CHANGED.0
            | Self::IF_DOWNLOAD_PROGRESS.0
            | Self::IF_CONFIG_CHANGED.0
            | Self::IF_STATE_CHANGED.0
            | Self::IF_METADATA_CHANGED.0,
    );
}

flag_type! {
    /// Flags for starting a session (`session_flags_t`, jlibtorrent `SessionHandle.PAUSED`).
    SessionFlags(u32) {
        /// The session starts paused; call [`Session::resume`](crate::Session::resume) to start. libtorrent 2.1
        /// removed the constructor flag, so the session is paused as soon as it exists, before the caller gets it.
        PAUSED = 2,
    }
}

flag_type! {
    /// Flags for [`TorrentHandle::pause`](crate::TorrentHandle::pause).
    PauseFlags(u8) {
        /// Wait for outstanding requests before pausing.
        GRACEFUL_PAUSE = 0,
    }
}

flag_type! {
    /// What to compute for [`TorrentHandle::status`](crate::TorrentHandle::status) (`status_flags_t`).
    StatusFlags(u32) {
        /// Query distributed copies.
        QUERY_DISTRIBUTED_COPIES = 0,
        /// Accurate download counters.
        QUERY_ACCURATE_DOWNLOAD_COUNTERS = 1,
        /// Query when the torrent was last seen complete.
        QUERY_LAST_SEEN_COMPLETE = 2,
        /// Query the piece bitfield.
        QUERY_PIECES = 3,
        /// Query the verified-pieces bitfield.
        QUERY_VERIFIED_PIECES = 4,
        /// Query the torrent file.
        QUERY_TORRENT_FILE = 5,
        /// Query the name.
        QUERY_NAME = 6,
        /// Query the save path.
        QUERY_SAVE_PATH = 7,
    }
}

impl StatusFlags {
    /// Everything libtorrent can compute (the default).
    pub const ALL: StatusFlags = StatusFlags(0xffff_ffff);
}

flag_type! {
    /// Flags for [`CreateTorrent::flags`](crate::CreateTorrent::flags) (`lt::create_flags_t`).
    CreateFlags(u32) {
        /// Align large files to piece boundaries (jlibtorrent `TorrentBuilder.alignment`).
        OPTIMIZE_ALIGNMENT = 0,
        /// Store merkle trees (deprecated BEP 30 style).
        MERKLE = 1,
        /// Record file modification times.
        MODIFICATION_TIME = 2,
        /// Keep symlinks as symlinks.
        SYMLINKS = 3,
        /// Support mutable torrents (BEP 52 layouts).
        MUTABLE_TORRENT_SUPPORT = 4,
        /// Create a v2-only torrent.
        V2_ONLY = 5,
        /// Create a v1-only torrent.
        V1_ONLY = 6,
        /// Sort files canonically (needed for reproducible hybrid torrents).
        CANONICAL_FILES = 7,
        /// Omit file attributes.
        NO_ATTRIBUTES = 8,
        /// Canonical files without padding after the last file.
        CANONICAL_FILES_NO_TAIL_PADDING = 9,
        /// Allow piece sizes that are not a power of two.
        ALLOW_ODD_PIECE_SIZE = 31,
    }
}

flag_type! {
    /// Flags for [`Session::save_state_with`](crate::Session::save_state_with) (`lt::save_state_flags_t`).
    SaveStateFlags(u32) {
        /// Save the session settings.
        SAVE_SETTINGS = 0,
        /// Save DHT settings.
        SAVE_DHT_SETTINGS = 1,
        /// Save the DHT state (node id and routing table).
        SAVE_DHT_STATE = 2,
        /// Save encryption settings.
        SAVE_ENCRYPTION_SETTINGS = 3,
        /// Save as a map instead of a list.
        SAVE_AS_MAP = 4,
        /// Save the proxy settings.
        SAVE_PROXY = 5,
        /// Save the I2P proxy settings.
        SAVE_I2P_PROXY = 6,
        /// Save extension state (for example smart ban).
        SAVE_EXTENSION_STATE = 11,
        /// Save the IP filter.
        SAVE_IP_FILTER = 12,
    }
}

impl SaveStateFlags {
    /// Everything.
    pub const ALL: SaveStateFlags = SaveStateFlags(0xffff_ffff);
}

flag_type! {
    /// Piece picker decisions reported by `picker_log` alerts (`lt::picker_flags_t`).
    PickerFlags(u32) {
        /// Prefer partial pieces by ratio.
        PARTIAL_RATIO = 0,
        /// Prioritize partial pieces.
        PRIORITIZE_PARTIALS = 1,
        /// Rarest first among partial pieces.
        RAREST_FIRST_PARTIALS = 2,
        /// Rarest first.
        RAREST_FIRST = 3,
        /// Reverse rarest first.
        REVERSE_RAREST_FIRST = 4,
        /// Suggested pieces.
        SUGGESTED_PIECES = 5,
        /// Prioritized sequential pieces.
        PRIO_SEQUENTIAL_PIECES = 6,
        /// Sequential pieces.
        SEQUENTIAL_PIECES = 7,
        /// Reverse pieces.
        REVERSE_PIECES = 8,
        /// Time critical pieces.
        TIME_CRITICAL = 9,
        /// Random pieces.
        RANDOM_PIECES = 10,
        /// Prefer contiguous blocks.
        PREFER_CONTIGUOUS = 11,
        /// Reverse sequential.
        REVERSE_SEQUENTIAL = 12,
        /// First backup picker.
        BACKUP1 = 13,
        /// Second backup picker.
        BACKUP2 = 14,
        /// End game mode.
        END_GAME = 15,
        /// Extent affinity.
        EXTENT_AFFINITY = 16,
    }
}
