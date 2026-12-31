//! Alerts: libtorrent's event stream. [`Alert`] is the equivalent of jlibtorrent's `Alert`, and the typed
//! payload [`AlertKind`] replaces the ~100 subclasses of jlibtorrent's `alerts` package (`TorrentFinishedAlert`
//! becomes `AlertKind::TorrentFinished`, and so on).
//!
//! Poll them with [`Session::pop_alerts`](crate::Session::pop_alerts). Every alert is an owned value with
//! the common fields (type id, category, timestamp, message, torrent handle) and a typed payload in
//! [`AlertKind`]. Alert kinds this crate does not decode yet arrive as [`AlertKind::Other`] with the
//! libtorrent name and message, so nothing is dropped.
//!
//! ```no_run
//! use rlibtorrent::{AlertKind, Session, SettingsPack};
//! use std::time::Duration;
//!
//! let session = Session::new(&SettingsPack::new())?;
//! if session.wait_for_alert(Duration::from_millis(500)) {
//!     for alert in session.pop_alerts() {
//!         match alert.kind {
//!             AlertKind::TorrentFinished => println!("done: {}", alert.message),
//!             _ => {}
//!         }
//!     }
//! }
//! # Ok::<(), rlibtorrent::Error>(())
//! ```

mod type_ids;

pub use type_ids::ALERT_TYPES;

use crate::add_torrent_params::AddTorrentParams;
use crate::entry::Entry;
use crate::ffi_util::{borrow_bytes, borrow_string};
use crate::flags::AlertCategory;
use crate::info_hash::InfoHash;
use crate::torrent_handle::TorrentHandle;
use crate::torrent_info::TorrentInfo;
use crate::torrent_status::{TorrentState, TorrentStatus};
use rlibtorrent_sys as sys;

/// The `i2p_socket` bit of [`PeerInfo::flags`].
const PEER_FLAG_I2P_SOCKET: u32 = 1 << 16;

impl PeerInfo {
    /// True when this peer is connected over I2P, in which case `ip` is not meaningful (jlibtorrent
    /// `PeerInfo.isI2p()`).
    pub fn is_i2p(&self) -> bool {
        self.flags & PEER_FLAG_I2P_SOCKET != 0
    }

    /// The `.b32.i2p` address of an I2P peer: the lower case base32 text of the destination hash without
    /// padding, then `.b32.i2p` (jlibtorrent `PeerInfo.i2pAddress()`). `None` for a peer that is not on I2P or
    /// whose destination is unknown.
    ///
    /// ```
    /// # fn demo(peer: &rlibtorrent::PeerInfo) {
    /// let who = peer.i2p_address().unwrap_or_else(|| peer.ip.clone());
    /// # let _ = who;
    /// # }
    /// ```
    pub fn i2p_address(&self) -> Option<String> {
        let hex = self.i2p_destination.as_deref()?;
        let hash = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
            .collect::<Option<Vec<u8>>>()?;
        Some(format!("{}.b32.i2p", base32_lower(&hash)))
    }

    /// Progress in parts per million (`progress` is the fraction).
    ///
    /// <!-- libtorrent:peer_info::progress_ppm -->
    /// indicates the download progress of the peer in the range \[0, 1000000\] (parts per million).
    pub fn progress_ppm(&self) -> i32 {
        (f64::from(self.progress) * 1_000_000.0).round() as i32
    }
}

/// RFC 4648 base32 in lower case, without padding.
fn base32_lower(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let (mut out, mut buffer, mut bits) = (String::new(), 0u32, 0u32);
    for b in bytes {
        buffer = (buffer << 8) | u32::from(*b);
        bits += 8;
        while bits >= 5 {
            out.push(char::from(ALPHABET[((buffer >> (bits - 5)) & 31) as usize]));
            bits -= 5;
        }
        buffer &= (1 << bits) - 1;
    }
    if bits > 0 {
        out.push(char::from(ALPHABET[((buffer << (5 - bits)) & 31) as usize]));
    }
    out
}

/// The address of a peer: an IP endpoint, or an I2P destination (identified by its SHA-256 hash).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerEndpoint {
    /// IP address in text form, or the hex SHA-256 hash of the I2P destination.
    pub address: String,
    /// Port, 0 for I2P peers.
    pub port: u16,
    /// True for an I2P peer.
    pub i2p: bool,
}

/// A connected peer as reported by a `PeerInfo` alert (jlibtorrent `PeerInfo`).
#[derive(Debug, Clone, PartialEq)]
pub struct PeerInfo {
    /// Remote IP, empty for I2P peers.
    pub ip: String,
    /// Remote port, 0 for I2P peers.
    pub port: u16,
    /// Client name from the peer id or extension handshake.
    ///
    /// <!-- libtorrent:peer_info::client -->
    /// A human readable string describing the software at the other end of the connection. In some cases this information is not available, then it will contain a string that may give away something about which software is running in the other end. In the case of a web seed, the server type and version will be a part of this string. This is UTF-8 encoded.
    pub client: String,
    /// libtorrent peer flags.
    ///
    /// <!-- libtorrent:peer_info::flags -->
    /// tells you in which state the peer is in. It is set to any combination of the peer_flags_t flags above.
    pub flags: u32,
    /// libtorrent peer source flags (tracker, DHT, PEX, LSD, ...).
    ///
    /// <!-- libtorrent:peer_info::source -->
    /// a combination of flags describing from which sources this peer was received. A combination of the peer_source_flags_t above.
    pub source: u32,
    /// Download speed, bytes/s.
    pub down_speed: i32,
    /// Upload speed, bytes/s.
    ///
    /// <!-- libtorrent:peer_info::up_speed -->
    /// the current upload and download speed we have to and from this peer (including any protocol messages). updated about once per second
    pub up_speed: i32,
    /// Payload download speed, bytes/s.
    pub payload_down_speed: i32,
    /// Payload upload speed, bytes/s.
    ///
    /// <!-- libtorrent:peer_info::payload_up_speed -->
    /// The transfer rates of payload data only updated about once per second
    pub payload_up_speed: i32,
    /// Bytes downloaded from this peer.
    ///
    /// <!-- libtorrent:peer_info::total_download -->
    /// the total number of bytes downloaded from and uploaded to this peer. These numbers do not include the protocol chatter, but only the payload data.
    pub total_download: i64,
    /// Bytes uploaded to this peer.
    pub total_upload: i64,
    /// Fraction of the torrent the peer has.
    ///
    /// <!-- libtorrent:peer_info::progress -->
    /// the progress of the peer in the range \[0, 1\]. This is always 0 when floating point operations are disabled, instead use `progress_ppm`.
    pub progress: f32,
    /// libtorrent connection type bits.
    ///
    /// <!-- libtorrent:peer_info::connection_type -->
    /// the kind of connection this peer uses. See connection_type_t.
    pub connection_type: i32,
    /// Pieces the peer has.
    ///
    /// <!-- libtorrent:peer_info::num_pieces -->
    /// the number of pieces this peer has.
    pub num_pieces: i32,
    /// For I2P peers, the hex of the destination hash.
    ///
    /// <!-- libtorrent:peer_info::i2p_destination -->
    /// If this peer is an i2p peer, this function returns the destination address of the peer
    pub i2p_destination: Option<String>,
    /// The 20-byte peer id.
    pub peer_id: [u8; 20],
}

/// The typed payload of an alert.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum AlertKind {
    /// `add_torrent_alert`: the result of an asynchronous add. `error` is `None` on success.
    ///
    /// <!-- libtorrent:add_torrent_alert -->
    /// This alert is always posted when a torrent was attempted to be added and contains the return status of the add operation. The torrent handle of the new torrent can be found as the `handle` member in the base class. If adding the torrent failed, `error` contains the error code.
    AddTorrent {
        /// The params the torrent was added with (carry the metadata once known).
        ///
        /// <!-- libtorrent:add_torrent_alert::params -->
        /// This contains copies of the most important fields from the original add_torrent_params object, passed to add_torrent() or async_add_torrent(). Specifically, these fields are copied:
        ///
        /// * version
        /// * ti
        /// * name
        /// * save_path
        /// * userdata
        /// * tracker_id
        /// * flags
        /// * info_hash
        ///
        /// the info_hash field will be updated with the info-hash of the torrent specified by `ti`.
        params: AddTorrentParams,
        /// libtorrent's error message, when the add failed.
        ///
        /// <!-- libtorrent:add_torrent_alert::error -->
        /// set to the error, if one occurred while adding the torrent.
        error: Option<String>,
    },
    /// `torrent_removed_alert`.
    ///
    /// <!-- libtorrent:torrent_removed_alert -->
    /// The `torrent_removed_alert` is posted whenever a torrent is removed. Since the torrent handle in its base class will usually be invalid (since the torrent is already removed) it has the info hash as a member, to identify it. It's posted when the `alert_category::status` bit is set in the alert_mask.
    ///
    /// Note that the `handle` remains valid for some time after torrent_removed_alert is posted, as long as some internal libtorrent task (such as an I/O task) refers to it. Additionally, other alerts like save_resume_data_alert may be posted after torrent_removed_alert. To synchronize on whether the torrent has been removed or not, call torrent_handle::in_session(). This will return true before torrent_removed_alert is posted, and false afterward.
    ///
    /// Even though the `handle` member doesn't point to an existing torrent anymore, it is still useful for comparing to other handles, which may also no longer point to existing torrents, but to the same non-existing torrents.
    ///
    /// The `torrent_handle` acts as a `weak_ptr`, even though its object no longer exists, it can still compare equal to another weak pointer which points to the same non-existent object.
    TorrentRemoved {
        /// The info hash of the removed torrent (its handle is no longer valid).
        info_hash: InfoHash,
    },
    /// `torrent_finished_alert`: all wanted pieces are downloaded.
    ///
    /// <!-- libtorrent:torrent_finished_alert -->
    /// This alert is generated when a torrent switches from being a downloader to a seed. It will only be generated once per torrent. It contains a torrent_handle to the torrent in question.
    TorrentFinished,
    /// `torrent_paused_alert`.
    ///
    /// <!-- libtorrent:torrent_paused_alert -->
    /// This alert is generated as a response to a `torrent_handle::pause` request. It is generated once all disk IO is complete and the files in the torrent have been closed. This is useful for synchronizing with the disk.
    TorrentPaused,
    /// `torrent_resumed_alert`.
    ///
    /// <!-- libtorrent:torrent_resumed_alert -->
    /// This alert is generated as a response to a torrent_handle::resume() request. It is generated when a torrent goes from a paused state to an active state.
    TorrentResumed,
    /// `torrent_checked_alert`: the initial file check finished.
    ///
    /// <!-- libtorrent:torrent_checked_alert -->
    /// This alert is posted when a torrent completes checking. i.e. when it transitions out of the `checking files` state into a state where it is ready to start downloading
    TorrentChecked,
    /// `state_changed_alert`.
    ///
    /// <!-- libtorrent:state_changed_alert -->
    /// Generated whenever a torrent changes its state.
    StateChanged {
        /// The new state.
        ///
        /// <!-- libtorrent:state_changed_alert::state -->
        /// the new state of the torrent.
        state: TorrentState,
        /// The previous state.
        previous: TorrentState,
    },
    /// `state_update_alert`: statuses of the torrents that changed (from `post_torrent_updates`).
    ///
    /// <!-- libtorrent:state_update_alert -->
    /// This alert is only posted when requested by the user, by calling session::post_torrent_updates() on the session. It contains the torrent status of all torrents that changed since last time this message was posted. Its category is `alert_category::status`, but it's not subject to filtering, since it's only manually posted anyway.
    StateUpdate {
        /// One status per changed torrent.
        statuses: Vec<TorrentStatus>,
    },
    /// `save_resume_data_alert`: the answer to `save_resume_data`.
    ///
    /// <!-- libtorrent:save_resume_data_alert -->
    /// This alert is generated as a response to a `torrent_handle::save_resume_data` request. It is generated once the disk IO thread is done writing the state for this torrent.
    SaveResumeData {
        /// The params to persist with [`AddTorrentParams::write_resume_data`].
        ///
        /// <!-- libtorrent:save_resume_data_alert::params -->
        /// the `params` object is populated with the torrent file whose resume data was saved. It is suitable to be:
        ///
        /// * added to a session with add_torrent() or async_add_torrent()
        /// * saved to disk with write_resume_data()
        /// * turned into a magnet link with make_magnet_uri()
        /// * saved as a .torrent file with write_torrent_file()
        params: AddTorrentParams,
    },
    /// `save_resume_data_failed_alert`.
    ///
    /// <!-- libtorrent:save_resume_data_failed_alert -->
    /// This alert is generated instead of `save_resume_data_alert` if there was an error generating the resume data. `error` describes what went wrong.
    SaveResumeDataFailed {
        /// The failure message.
        ///
        /// <!-- libtorrent:save_resume_data_failed_alert::error -->
        /// the error code from the resume_data failure
        error: String,
    },
    /// `metadata_received_alert`: a magnet link got its metadata.
    ///
    /// <!-- libtorrent:metadata_received_alert -->
    /// This alert is generated when the metadata has been completely received and the torrent can start downloading. It is not generated on torrents that are started with metadata, but only those that needs to download it from peers (via ut_metadata).
    ///
    /// There are no additional data members in this alert.
    ///
    /// Typically, when receiving this alert, you would want to trigger saving its resume data. You do that by calling save_resume_data() on the torrent handle, like this: .. code:: c++
    ///
    /// torrent_handle h = alert-&gt;handle; h.save_resume_data(torrent_handle::save_info_dict);
    ///
    /// In the handler for the save_resume_alert, you can save the resume data but also a copy of torrent file: .. code:: c++
    ///
    /// save_resume_data_alert* alert = ...; std::vector&lt;char&gt; buf = write_resume_data_buf(alert-&gt;params); std::ofstream f("resume-data"); f.write(buf.data(), buf.size());
    ///
    /// If writing a .torrent file that may be a v2 torrent and may not yet have downloaded the piece layers from its peers, you need to specify the allow_missing_piece_layer flag.
    ///
    /// ```text
    /// std::vector<char> buf = write_torrent_file_buf(alert->params
    ///     , write_flags::allow_missing_piece_layer);
    /// std::ofstream f("resume-data");
    /// f.write(buf.data(), buf.size());
    /// ```
    MetadataReceived,
    /// `metadata_failed_alert`.
    ///
    /// <!-- libtorrent:metadata_failed_alert -->
    /// This alert is generated when the metadata has been completely received and the info-hash failed to match it. i.e. the metadata that was received was corrupt. libtorrent will automatically retry to fetch it in this case. This is only relevant when running a torrent-less download, with the metadata extension provided by libtorrent.
    MetadataFailed {
        /// The failure message.
        ///
        /// <!-- libtorrent:metadata_failed_alert::error -->
        /// indicates what failed when parsing the metadata. This error is what's returned from lazy_bdecode().
        error: String,
    },
    /// `listen_succeeded_alert`.
    ///
    /// <!-- libtorrent:listen_succeeded_alert -->
    /// This alert is posted when the listen port succeeds to be opened on a particular interface. `address` and `port` is the endpoint that successfully was opened for listening.
    ListenSucceeded {
        /// The local address.
        ///
        /// <!-- libtorrent:listen_succeeded_alert::address -->
        /// the address libtorrent ended up listening on. This address refers to the local interface.
        address: String,
        /// The port.
        ///
        /// <!-- libtorrent:listen_succeeded_alert::port -->
        /// the port libtorrent ended up listening on.
        port: u16,
        /// libtorrent's socket type (0 tcp, 1 tcp_ssl, 2 udp, 3 i2p, ...).
        ///
        /// <!-- libtorrent:listen_succeeded_alert::socket_type -->
        /// the type of listen socket this alert refers to.
        socket_type: i32,
    },
    /// `listen_failed_alert`.
    ///
    /// <!-- libtorrent:listen_failed_alert -->
    /// This alert is generated when none of the ports, given in the port range, to session can be opened for listening. The `listen_interface` member is the interface that failed, `error` is the error code describing the failure.
    ///
    /// In the case an endpoint was created before generating the alert, it is represented by `address` and `port`. The combinations of socket type and operation in which such address and port are not valid are: accept  - i2p accept  - socks5 enum_if - tcp
    ///
    /// libtorrent may sometimes try to listen on port 0, if all other ports failed. Port 0 asks the operating system to pick a port that's free). If that fails you may see a listen_failed_alert with port 0 even if you didn't ask to listen on it.
    ListenFailed {
        /// The interface that failed.
        ///
        /// <!-- libtorrent:listen_failed_alert::address -->
        /// the address libtorrent attempted to listen on see alert documentation for validity of this value
        address: String,
        /// The port.
        ///
        /// <!-- libtorrent:listen_failed_alert::port -->
        /// the port libtorrent attempted to listen on see alert documentation for validity of this value
        port: u16,
        /// Failure message.
        ///
        /// <!-- libtorrent:listen_failed_alert::error -->
        /// the error the system returned
        error: String,
    },
    /// `torrent_error_alert`: the torrent stopped because of an error.
    ///
    /// <!-- libtorrent:torrent_error_alert -->
    /// This is posted whenever a torrent is transitioned into the error state. If the error code is duplicate_torrent (error_code_enum) error, it suggests two magnet links ended up resolving to the same hybrid torrent. For more details, see BitTorrent-v2-torrents_.
    TorrentError {
        /// The error message.
        ///
        /// <!-- libtorrent:torrent_error_alert::error -->
        /// specifies which error the torrent encountered.
        error: String,
        /// The file involved, if any.
        ///
        /// <!-- libtorrent:torrent_error_alert::filename -->
        /// the filename (or object) the error occurred on.
        filename: String,
    },
    /// `file_error_alert`.
    ///
    /// <!-- libtorrent:file_error_alert -->
    /// If the storage fails to read or write files that it needs access to, this alert is generated and the torrent is paused.
    FileError {
        /// The file.
        ///
        /// <!-- libtorrent:file_error_alert::filename -->
        /// the file that experienced the error
        filename: String,
        /// The error message.
        ///
        /// <!-- libtorrent:file_error_alert::error -->
        /// the error code describing the error.
        error: String,
    },
    /// `piece_finished_alert`.
    ///
    /// <!-- libtorrent:piece_finished_alert -->
    /// this alert is posted every time a piece completes downloading and passes the hash check. This alert derives from torrent_alert which contains the torrent_handle to the torrent the piece belongs to. Note that being downloaded and passing the hash check may happen before the piece is also fully flushed to disk. So torrent_handle::have_piece() may still return false
    PieceFinished {
        /// Piece index.
        piece: i32,
    },
    /// `block_finished_alert`.
    ///
    /// <!-- libtorrent:block_finished_alert -->
    /// This alert is generated when a block request receives a response.
    BlockFinished {
        /// The peer the block came from.
        peer: PeerEndpoint,
        /// Piece index.
        piece: i32,
        /// Block index within the piece.
        block: i32,
    },
    /// `hash_failed_alert`.
    ///
    /// <!-- libtorrent:hash_failed_alert -->
    /// This alert is generated when a finished piece fails its hash check. You can get the handle to the torrent which got the failed piece and the index of the piece itself from the alert.
    HashFailed {
        /// Piece index.
        piece: i32,
    },
    /// `file_completed_alert`.
    ///
    /// <!-- libtorrent:file_completed_alert -->
    /// This is posted whenever an individual file completes its download. i.e. All pieces overlapping this file have passed their hash check.
    FileCompleted {
        /// File index.
        ///
        /// <!-- libtorrent:file_completed_alert::index -->
        /// refers to the index of the file that completed.
        index: i32,
    },
    /// `file_renamed_alert`.
    ///
    /// <!-- libtorrent:file_renamed_alert -->
    /// This is posted as a response to a torrent_handle::rename_file() call, if the rename operation succeeds.
    FileRenamed {
        /// File index.
        ///
        /// <!-- libtorrent:file_renamed_alert::index -->
        /// refers to the index of the file that was renamed,
        index: i32,
        /// The new name.
        ///
        /// <!-- libtorrent:file_renamed_alert::new_name -->
        /// returns the new and previous file name, respectively.
        new_name: String,
    },
    /// `storage_moved_alert`.
    ///
    /// <!-- libtorrent:storage_moved_alert -->
    /// The `storage_moved_alert` is generated when all the disk IO has completed and the files have been moved, as an effect of a call to `torrent_handle::move_storage`. This is useful to synchronize with the actual disk. The `storage_path()` member return the new path of the storage.
    StorageMoved {
        /// The new path.
        path: String,
        /// The old path.
        old_path: String,
    },
    /// `read_piece_alert`.
    ///
    /// <!-- libtorrent:read_piece_alert -->
    /// This alert is posted when the asynchronous read operation initiated by a call to torrent_handle::read_piece() is completed. If the read failed, the torrent is paused and an error state is set and the buffer member of the alert is 0. If successful, `buffer` points to a buffer containing all the data of the piece. `piece` is the piece index that was read. `size` is the number of bytes that was read.
    ///
    /// If the operation fails, `error` will indicate what went wrong.
    ReadPiece {
        /// Piece index.
        piece: i32,
        /// The piece bytes (empty on error).
        data: Vec<u8>,
        /// libtorrent error code, 0 on success.
        error_code: i32,
    },
    /// `tracker_error_alert`.
    ///
    /// <!-- libtorrent:tracker_error_alert -->
    /// This alert is generated on tracker time outs, premature disconnects, invalid response or a HTTP response other than "200 OK". From the alert you can get the handle to the torrent the tracker belongs to.
    TrackerError {
        /// The tracker URL.
        url: String,
        /// libtorrent's error message.
        ///
        /// <!-- libtorrent:tracker_error_alert::error -->
        /// the error code indicating why the tracker announce failed. If it is is `lt::errors::tracker_failure` the failure_reason() might contain a more detailed description of why the tracker rejected the request. HTTP status codes indicating errors are also set in this field.
        error: String,
        /// The failure reason the tracker sent.
        ///
        /// <!-- libtorrent:tracker_error_alert::failure_reason -->
        /// if the tracker sent a "failure reason" string, it will be returned here.
        failure_reason: String,
        /// Consecutive failures.
        ///
        /// <!-- libtorrent:tracker_error_alert::times_in_row -->
        /// This member says how many times in a row this tracker has failed.
        times_in_row: i32,
    },
    /// `tracker_warning_alert`.
    ///
    /// <!-- libtorrent:tracker_warning_alert -->
    /// This alert is triggered if the tracker reply contains a warning field. Usually this means that the tracker announce was successful, but the tracker has a message to the client.
    TrackerWarning {
        /// The tracker URL.
        url: String,
        /// The warning.
        warning: String,
    },
    /// `tracker_reply_alert`.
    ///
    /// <!-- libtorrent:tracker_reply_alert -->
    /// This alert is only for informational purpose. It is generated when a tracker announce succeeds. It is generated regardless what kind of tracker was used, be it UDP, HTTP or the DHT.
    TrackerReply {
        /// The tracker URL.
        url: String,
        /// Peers in the reply.
        ///
        /// <!-- libtorrent:tracker_reply_alert::num_peers -->
        /// tells how many peers the tracker returned in this response. This is not expected to be greater than the `num_want` settings. These are not necessarily all new peers, some of them may already be connected.
        num_peers: i32,
    },
    /// `tracker_announce_alert`.
    ///
    /// <!-- libtorrent:tracker_announce_alert -->
    /// This alert is generated each time a tracker announce is sent (or attempted to be sent). There are no extra data members in this alert. The url can be found in the base class however.
    TrackerAnnounce {
        /// The tracker URL.
        url: String,
        /// The announce event (0 none, 1 completed, 2 started, 3 stopped, 4 paused).
        ///
        /// <!-- libtorrent:tracker_announce_alert::event -->
        /// specifies what event was sent to the tracker. See event_t.
        event: i32,
    },
    /// `scrape_reply_alert`.
    ///
    /// <!-- libtorrent:scrape_reply_alert -->
    /// This alert is generated when a scrape request succeeds.
    ScrapeReply {
        /// The tracker URL.
        url: String,
        /// Seeds.
        complete: i32,
        /// Leechers.
        ///
        /// <!-- libtorrent:scrape_reply_alert::incomplete -->
        /// the data returned in the scrape response. These numbers may be -1 if the response was malformed.
        incomplete: i32,
    },
    /// `scrape_failed_alert`.
    ///
    /// <!-- libtorrent:scrape_failed_alert -->
    /// If a scrape request fails, this alert is generated. This might be due to the tracker timing out, refusing connection or returning an http response code indicating an error.
    ScrapeFailed {
        /// The tracker URL.
        url: String,
        /// The message.
        ///
        /// <!-- libtorrent:scrape_failed_alert::error -->
        /// the error itself. This may indicate that the tracker sent an error message (`error::tracker_failure`), in which case it can be retrieved by calling `error_message()`.
        error: String,
    },
    /// `peer_connect_alert`.
    ///
    /// <!-- libtorrent:peer_connect_alert -->
    /// This alert is posted every time an incoming peer connection both successfully passes the protocol handshake and is associated with a torrent, or an outgoing peer connection attempt succeeds. For arbitrary incoming connections, see incoming_connection_alert.
    PeerConnect {
        /// The peer.
        peer: PeerEndpoint,
        /// libtorrent socket type.
        socket_type: i32,
    },
    /// `peer_disconnected_alert`.
    ///
    /// <!-- libtorrent:peer_disconnected_alert -->
    /// This alert is generated when a peer is disconnected for any reason (other than the ones covered by peer_error_alert ).
    PeerDisconnected {
        /// The peer.
        peer: PeerEndpoint,
        /// The message.
        ///
        /// <!-- libtorrent:peer_disconnected_alert::error -->
        /// tells you what error caused peer to disconnect.
        error: String,
        /// libtorrent's close reason code.
        ///
        /// <!-- libtorrent:peer_disconnected_alert::reason -->
        /// the reason the peer disconnected (if specified)
        reason: i32,
    },
    /// `peer_error_alert`.
    ///
    /// <!-- libtorrent:peer_error_alert -->
    /// This alert is generated when a peer sends invalid data over the peer-peer protocol. The peer will be disconnected, but you get its ip address from the alert, to identify it.
    PeerError {
        /// The peer.
        peer: PeerEndpoint,
        /// The message.
        ///
        /// <!-- libtorrent:peer_error_alert::error -->
        /// tells you what error caused this alert.
        error: String,
    },
    /// `peer_ban_alert`.
    ///
    /// <!-- libtorrent:peer_ban_alert -->
    /// This alert is generated when a peer is banned because it has sent too many corrupt pieces to us. `ip` is the endpoint to the peer that was banned.
    PeerBan {
        /// The peer.
        peer: PeerEndpoint,
    },
    /// `peer_info_alert`: the answer to `post_peer_info`.
    PeerInfoList {
        /// Connected peers.
        peers: Vec<PeerInfo>,
    },
    /// `session_stats_alert`: the counters, in the order of `session_stats_metrics`.
    ///
    /// <!-- libtorrent:session_stats_alert -->
    /// The session_stats_alert is posted when the user requests session statistics by calling post_session_stats() on the session object. This alert does not have a category, since it's only posted in response to an API call. It is not subject to the alert_mask filter.
    ///
    /// the `message()` member function returns a string representation of the values that properly match the line returned in `session_stats_header_alert::message()`.
    ///
    /// this specific output is parsed by tools/parse_session_stats.py if this is changed, that parser should also be changed
    SessionStats {
        /// Counter values.
        ///
        /// <!-- libtorrent:session_stats_alert::counters -->
        /// An array are a mix of *counters* and *gauges*, which meanings can be queries via the session_stats_metrics() function on the session. The mapping from a specific metric to an index into this array is constant for a specific version of libtorrent, but may differ for other versions. The intended usage is to request the mapping, i.e. call session_stats_metrics(), once on startup, and then use that mapping to interpret these values throughout the process' runtime.
        ///
        /// For more information, see the session-statistics_ section.
        counters: Vec<i64>,
    },
    /// `dht_stats_alert`: active lookups and routing table buckets.
    ///
    /// <!-- libtorrent:dht_stats_alert -->
    /// contains current DHT state. Posted in response to session::post_dht_stats().
    DhtStats {
        /// Lookups in flight.
        lookups: Vec<DhtLookup>,
        /// Routing table buckets.
        buckets: Vec<DhtRoutingBucket>,
    },
    /// `dht_get_peers_reply_alert`: peers found for an info hash.
    ///
    /// <!-- libtorrent:dht_get_peers_reply_alert -->
    /// Posted when we receive a response to a DHT get_peers request.
    DhtGetPeersReply {
        /// The peers as (ip, port).
        peers: Vec<(String, u16)>,
    },
    /// `dht_live_nodes_alert`: live DHT nodes near an id.
    ///
    /// <!-- libtorrent:dht_live_nodes_alert -->
    /// posted in response to a call to session::dht_live_nodes(). It contains the live nodes from the DHT routing table of one of the DHT nodes running locally.
    DhtLiveNodes {
        /// Nodes as (id hex, ip, port).
        nodes: Vec<DhtNode>,
    },
    /// `dht_sample_infohashes_alert` (BEP 51).
    ///
    /// <!-- libtorrent:dht_sample_infohashes_alert -->
    /// posted as a response to a call to session::dht_sample_infohashes() with the information from the DHT response message.
    DhtSampleInfohashes {
        /// Sampled info hashes (hex).
        samples: Vec<String>,
        /// Nodes the answer pointed to.
        ///
        /// <!-- libtorrent:dht_sample_infohashes_alert::nodes -->
        /// This is the set of more DHT nodes returned by the request.
        ///
        /// The information is included so that indexing nodes can perform a key space traversal with a single RPC per node by adjusting the target value for each RPC.
        nodes: Vec<DhtNode>,
    },
    /// `file_progress_alert`: bytes done per file.
    ///
    /// <!-- libtorrent:file_progress_alert -->
    /// posted when torrent_handle::post_file_progress() is called
    FileProgress {
        /// One entry per file.
        files: Vec<i64>,
    },
    /// `file_priorities_alert`.
    ///
    /// <!-- libtorrent:file_priorities_alert -->
    /// posted when torrent_handle::post_file_priorities() is called
    FilePriorities {
        /// One priority per file.
        ///
        /// <!-- libtorrent:file_priorities_alert::priorities -->
        /// the download priority of each file in the torrent
        priorities: Vec<u8>,
    },
    /// `dht_put_alert` (jlibtorrent `DhtPutAlert`): a DHT put finished. For an immutable item `target` is its
    /// hash and `public_key` is all zeros; for a mutable one `public_key`, `signature`, `salt` and `seq`
    /// identify it.
    ///
    /// <!-- libtorrent:dht_put_alert -->
    /// this is posted when a DHT put operation completes. This is useful if the client is waiting for a put to complete before shutting down for instance.
    DhtPut {
        /// The target hash of an immutable item (hex).
        ///
        /// <!-- libtorrent:dht_put_alert::target -->
        /// the target hash the item was stored under if this was an *immutable* item.
        target: String,
        /// The public key of a mutable item (hex), all zeros for an immutable one.
        public_key: String,
        /// The signature of a mutable item (hex).
        signature: String,
        /// The salt of a mutable item.
        salt: String,
        /// The sequence number of a mutable item.
        seq: i64,
        /// How many nodes stored the item.
        ///
        /// <!-- libtorrent:dht_put_alert::num_success -->
        /// DHT put operation usually writes item to k nodes, maybe the node is stale so no response, or the node doesn't support 'put', or the token for write is out of date, etc. num_success is the number of successful responses we got from the puts.
        num_success: i32,
    },
    /// `dht_immutable_item_alert`: an immutable item (BEP 44) was fetched.
    ///
    /// <!-- libtorrent:dht_immutable_item_alert -->
    /// this alert is posted as a response to a call to session::get_item(), specifically the overload for looking up immutable items in the DHT.
    DhtImmutableItem {
        /// The item's target hash (hex).
        ///
        /// <!-- libtorrent:dht_immutable_item_alert::target -->
        /// the target hash of the immutable item. This must match the SHA-1 hash of the bencoded form of `item`.
        target: String,
        /// The stored value.
        ///
        /// <!-- libtorrent:dht_immutable_item_alert::item -->
        /// the data for this item
        item: Option<Entry>,
    },
    /// `dht_mutable_item_alert`: a mutable item (BEP 44) was fetched.
    ///
    /// <!-- libtorrent:dht_mutable_item_alert -->
    /// this alert is posted as a response to a call to session::get_item(), specifically the overload for looking up mutable items in the DHT.
    DhtMutableItem {
        /// The publisher's public key (hex).
        key: String,
        /// The signature (hex).
        signature: String,
        /// The sequence number.
        ///
        /// <!-- libtorrent:dht_mutable_item_alert::seq -->
        /// the sequence number of this item
        seq: i64,
        /// The salt.
        ///
        /// <!-- libtorrent:dht_mutable_item_alert::salt -->
        /// the salt, if any, used to lookup and store this item. If no salt was used, this is an empty string
        salt: String,
        /// The stored value.
        ///
        /// <!-- libtorrent:dht_mutable_item_alert::item -->
        /// the data for this item
        item: Option<Entry>,
        /// True when the item came from the nodes closest to the target.
        ///
        /// <!-- libtorrent:dht_mutable_item_alert::authoritative -->
        /// the last response for mutable data is authoritative.
        authoritative: bool,
    },
    /// `dht_direct_response_alert`: the answer (or timeout) of `dht_direct_request`.
    ///
    /// <!-- libtorrent:dht_direct_response_alert -->
    /// This is posted exactly once for every call to session_handle::dht_direct_request. If the request failed, response() will return a default constructed bdecode_node.
    DhtDirectResponse {
        /// The node that answered.
        endpoint: String,
        /// The bencoded response, `None` on timeout.
        response: Option<Entry>,
    },
    /// `piece_info_alert`: pieces being downloaded, with their blocks (from `post_download_queue`).
    ///
    /// <!-- libtorrent:piece_info_alert -->
    /// posted when torrent_handle::post_download_queue() is called
    PieceInfo {
        /// The pieces in progress.
        pieces: Vec<PartialPieceInfo>,
    },
    /// `piece_availability_alert`: how many peers have each piece.
    ///
    /// <!-- libtorrent:piece_availability_alert -->
    /// posted when torrent_handle::post_piece_availability() is called
    PieceAvailability {
        /// One count per piece.
        availability: Vec<i32>,
    },
    /// `external_ip_alert`.
    ///
    /// <!-- libtorrent:external_ip_alert -->
    /// Whenever libtorrent learns about the machines external IP, this alert is generated. The external IP address can be acquired from the tracker (if it supports that) or from peers that supports the extension protocol. The address can be accessed through the `external_address` member.
    ExternalIp {
        /// Our address as seen from outside.
        address: String,
    },
    /// `dht_pkt_alert` (jlibtorrent `DhtPktAlert`): a raw DHT packet, posted when the `dht_log_notification`
    /// category is enabled. The node is available as the `node` and `node_port` fields.
    ///
    /// <!-- libtorrent:dht_pkt_alert -->
    /// This alert is posted every time a DHT message is sent or received. It is only posted if the `alert_category::dht_log` alert category is enabled. It contains a verbatim copy of the message.
    DhtPkt {
        /// True for a packet received from the node, false for one sent to it.
        incoming: bool,
        /// The bencoded packet (jlibtorrent `DhtPktAlert.pktBuf()`).
        packet: Vec<u8>,
    },
    /// `torrent_conflict_alert` (jlibtorrent `TorrentConflictAlert`): two magnet links resolved to the same
    /// torrent. The torrent the alert is about (`Alert::torrent`) downloaded the metadata.
    ///
    /// <!-- libtorrent:torrent_conflict_alert -->
    /// this alert is posted when two separate torrents (magnet links) resolve to the same torrent, thus causing the same torrent being added twice. In that case, both torrents enter an error state with `duplicate_torrent` as the error code. This alert is posted containing the metadata. For more information, see BitTorrent-v2-torrents_. The torrent this alert originated from was the one that downloaded the metadata (i.e. the `handle` member from the torrent_alert base class).
    TorrentConflict {
        /// The torrent whose swarm did not download the metadata but collided with it
        /// (jlibtorrent `getConflictingTorrent()`).
        ///
        /// <!-- libtorrent:torrent_conflict_alert::conflicting_torrent -->
        /// the handle to the torrent in conflict. The swarm associated with this torrent handle did not download the metadata, but the downloaded metadata collided with this swarm's info-hash.
        conflicting_torrent: Option<TorrentHandle>,
        /// The metadata that was received (jlibtorrent `getMetadata()`). One way to resolve the conflict is
        /// to remove both torrents and add this one again.
        ///
        /// <!-- libtorrent:torrent_conflict_alert::metadata -->
        /// the metadata that was received by one of the torrents in conflict. One way to resolve the conflict is to remove both failing torrents and re-add it using this metadata
        metadata: Option<TorrentInfo>,
    },
    /// An alert type without a typed payload yet. `peer` is set for peer alerts.
    Other {
        /// libtorrent's `what()` name, e.g. `"dht_bootstrap"`.
        name: String,
        /// The peer, for peer alerts.
        peer: Option<PeerEndpoint>,
    },
}

/// The value of a generic alert field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldValue {
    /// An integer, enum, flag set or strong typedef.
    Int(i64),
    /// A string, hash (lower-case hex), address or error message.
    Str(String),
}

/// A named member of an alert, e.g. `tracker_url` of a tracker alert. Every public member of every
/// libtorrent alert class that is a scalar, string, hash, address or error code is available this way
/// (the list per alert is in `docs/alert-fields.tsv`); error codes appear as `<name>` (the value) and
/// `<name>_message`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlertField {
    /// libtorrent's member name.
    pub name: String,
    /// Its value.
    pub value: FieldValue,
}

/// One block of a piece being downloaded (jlibtorrent `BlockInfo`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockInfo {
    /// The peer the block was requested from (empty when none).
    pub peer: String,
    /// Its port.
    pub peer_port: u16,
    /// 0 none, 1 requested, 2 writing, 3 finished.
    pub state: u8,
    /// Peers the block was requested from.
    pub num_peers: u16,
    /// Bytes received so far.
    pub bytes_progress: u32,
    /// Size of the block.
    pub block_size: u32,
}

/// A piece in progress (jlibtorrent `PartialPieceInfo`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartialPieceInfo {
    /// The piece index.
    ///
    /// <!-- libtorrent:partial_piece_info::piece_index -->
    /// the index of the piece in question. `blocks_in_piece` is the number of blocks in this particular piece. This number will be the same for most pieces, but the last piece may have fewer blocks than the standard pieces.
    pub piece_index: i32,
    /// Blocks in the piece.
    ///
    /// <!-- libtorrent:partial_piece_info::blocks_in_piece -->
    /// the number of blocks in this piece
    pub blocks_in_piece: i32,
    /// Blocks downloaded and hashed.
    ///
    /// <!-- libtorrent:partial_piece_info::finished -->
    /// the number of blocks that are in the finished state
    pub finished: i32,
    /// Blocks being written to disk.
    ///
    /// <!-- libtorrent:partial_piece_info::writing -->
    /// the number of blocks that are in the writing state
    pub writing: i32,
    /// Blocks requested.
    ///
    /// <!-- libtorrent:partial_piece_info::requested -->
    /// the number of blocks that are in the requested state
    pub requested: i32,
    /// The blocks, in order.
    ///
    /// <!-- libtorrent:partial_piece_info::blocks -->
    /// this is an array of `blocks_in_piece` number of items. One for each block in the piece.
    ///
    /// .. warning:: This is a pointer that points to an array that's owned by the session object. The next time get_download_queue() is called, it will be invalidated. In the case of piece_info_alert, these pointers point into the alert object itself, and will be invalidated when the alert destruct.
    pub blocks: Vec<BlockInfo>,
}

/// A DHT node as reported in alerts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DhtNode {
    /// Node id (hex).
    pub id: String,
    /// IP address.
    pub ip: String,
    /// UDP port.
    pub port: u16,
}

/// An active DHT lookup (jlibtorrent `DhtLookup`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DhtLookup {
    /// The kind of lookup, e.g. `get_peers`.
    pub kind: String,
    /// Requests in flight.
    ///
    /// <!-- libtorrent:dht_lookup::outstanding_requests -->
    /// the number of outstanding request to individual nodes this lookup has right now
    pub outstanding_requests: i32,
    /// Requests that timed out.
    ///
    /// <!-- libtorrent:dht_lookup::timeouts -->
    /// the total number of requests that have timed out so far for this lookup
    pub timeouts: i32,
    /// Responses received.
    ///
    /// <!-- libtorrent:dht_lookup::responses -->
    /// the total number of responses we have received for this lookup so far for this lookup
    pub responses: i32,
    /// Branch factor.
    ///
    /// <!-- libtorrent:dht_lookup::branch_factor -->
    /// the branch factor for this lookup. This is the number of nodes we keep outstanding requests to in parallel by default. when nodes time out we may increase this.
    pub branch_factor: i32,
    /// Nodes left to query.
    ///
    /// <!-- libtorrent:dht_lookup::nodes_left -->
    /// the number of nodes left that could be queries for this lookup. Many of these are likely to be part of the trail while performing the lookup and would never end up actually being queried.
    pub nodes_left: i32,
    /// Seconds since the last request was sent.
    ///
    /// <!-- libtorrent:dht_lookup::last_sent -->
    /// the number of seconds ago the last message was sent that's still outstanding
    pub last_sent: i32,
    /// Seconds since the first timeout.
    ///
    /// <!-- libtorrent:dht_lookup::first_timeout -->
    /// the number of outstanding requests that have exceeded the short timeout and are considered timed out in the sense that they increased the branch factor
    pub first_timeout: i32,
    /// The lookup target (hex).
    ///
    /// <!-- libtorrent:dht_lookup::target -->
    /// the node-id or info-hash target for this lookup
    pub target: String,
}

/// A DHT routing table bucket (jlibtorrent `DhtRoutingBucket`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DhtRoutingBucket {
    /// Nodes in the bucket.
    ///
    /// <!-- libtorrent:dht_routing_bucket::num_nodes -->
    /// the total number of nodes and replacement nodes in the routing table
    pub num_nodes: i32,
    /// Replacement nodes.
    pub num_replacements: i32,
    /// Seconds since the bucket was last active.
    ///
    /// <!-- libtorrent:dht_routing_bucket::last_active -->
    /// number of seconds since last activity
    pub last_active: i32,
}

/// One libtorrent alert.
#[derive(Debug, Clone)]
pub struct Alert {
    /// libtorrent's alert type id (see [`ALERT_TYPES`]).
    pub type_id: i32,
    /// The categories the alert belongs to.
    pub category: AlertCategory,
    /// Milliseconds since the Unix epoch.
    pub timestamp_ms: i64,
    /// libtorrent's human readable description.
    pub message: String,
    /// The torrent the alert is about (torrent alerts only).
    pub torrent: Option<TorrentHandle>,
    /// The typed payload.
    pub kind: AlertKind,
    /// Every public member of the alert class as named fields.
    pub fields: Vec<AlertField>,
}

impl Alert {
    /// An integer field by libtorrent member name.
    ///
    /// ```no_run
    /// # fn demo(alert: &rlibtorrent::Alert) {
    /// if let Some(piece) = alert.field_int("piece_index") {
    ///     println!("piece {piece}");
    /// }
    /// # }
    /// ```
    pub fn field_int(&self, name: &str) -> Option<i64> {
        self.fields
            .iter()
            .find(|f| f.name == name)
            .and_then(|f| match f.value {
                FieldValue::Int(v) => Some(v),
                FieldValue::Str(_) => None,
            })
    }

    /// A string field by libtorrent member name.
    pub fn field_str(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|f| f.name == name)
            .and_then(|f| match &f.value {
                FieldValue::Str(s) => Some(s.as_str()),
                FieldValue::Int(_) => None,
            })
    }

    /// The libtorrent class name of the alert, e.g. `"torrent_finished_alert"`, from the type id.
    ///
    /// ```
    /// use rlibtorrent::alert::{type_name, ALERT_TYPES};
    /// assert_eq!(type_name(ALERT_TYPES[0].0), Some("torrent_removed_alert"));
    /// ```
    pub fn type_name(&self) -> Option<&'static str> {
        type_name(self.type_id)
    }
}

/// The class name for a type id, if libtorrent defines one.
pub fn type_name(id: i32) -> Option<&'static str> {
    ALERT_TYPES.iter().find(|(i, _)| *i == id).map(|(_, n)| *n)
}

/// The class name libtorrent itself reports for a type id (empty when unknown). The table behind
/// [`type_name`] is generated from the headers; a test keeps the two in agreement.
pub fn native_type_name(id: i32) -> String {
    // SAFETY: rlt_alert_type_name returns a static NUL-terminated string.
    unsafe { borrow_string(sys::rlt_alert_type_name(id)) }
}

/// The number of alert types libtorrent defines at the pinned revision (including types this build does
/// not compile in).
pub fn native_num_alert_types() -> i32 {
    // SAFETY: plain integer query.
    unsafe { sys::rlt_num_alert_types() }
}

fn peer_endpoint(a: &sys::rlt_alert) -> PeerEndpoint {
    // SAFETY: s0 is null or a valid string owned by the batch for the duration of the decode.
    let address = unsafe { borrow_string(a.s0) };
    PeerEndpoint {
        address,
        port: a.i0 as u16,
        i2p: a.i4 == 1,
    }
}

fn peer_info(p: &sys::rlt_peer_info) -> PeerInfo {
    // SAFETY: the strings are null or valid, owned by the batch for the duration of the decode.
    let (ip, client, dest) = unsafe {
        (
            borrow_string(p.ip),
            borrow_string(p.client),
            borrow_string(p.i2p_destination),
        )
    };
    PeerInfo {
        ip,
        port: p.port as u16,
        client,
        flags: p.flags,
        source: p.source,
        down_speed: p.down_speed,
        up_speed: p.up_speed,
        payload_down_speed: p.payload_down_speed,
        payload_up_speed: p.payload_up_speed,
        total_download: p.total_download,
        total_upload: p.total_upload,
        progress: p.progress,
        connection_type: p.connection_type,
        num_pieces: p.num_pieces,
        i2p_destination: (!p.i2p_destination.is_null()).then_some(dest),
        peer_id: p.pid,
    }
}

/// Converts one native alert into an owned [`Alert`].
///
/// # Safety
/// `a` must be a valid alert from a live `rlt_alerts` batch (all pointers valid for the call).
pub(crate) unsafe fn decode(a: &sys::rlt_alert) -> Alert {
    // SAFETY: the caller guarantees the pointers in `a`.
    let (message, what, s0, s1, s2) = unsafe {
        (
            borrow_string(a.message),
            borrow_string(a.what),
            borrow_string(a.s0),
            borrow_string(a.s1),
            borrow_string(a.s2),
        )
    };
    // SAFETY: as above.
    let torrent = unsafe { TorrentHandle::from_borrowed(a.torrent) };
    let kind = match what.as_str() {
        "add_torrent" => AlertKind::AddTorrent {
            // SAFETY: params is null or a live atp of the batch; it is cloned.
            params: unsafe { clone_params(a.params) },
            error: (a.i0 != 0).then_some(s0),
        },
        "torrent_removed" => {
            // SAFETY: bytes/bytes_len describe a buffer of the batch.
            let b = unsafe { borrow_bytes(a.bytes, a.bytes_len) };
            let info_hash = match (a.i0 != 0, a.i1 != 0, b.len()) {
                (true, true, 20) => InfoHash::from_v1(b.try_into().unwrap_or([0; 20])),
                (true, _, 20) => InfoHash::from_v1(b.try_into().unwrap_or([0; 20])),
                (_, true, 32) => InfoHash::from_v2(b.try_into().unwrap_or([0; 32])),
                _ => InfoHash::default(),
            };
            AlertKind::TorrentRemoved { info_hash }
        }
        "torrent_finished" => AlertKind::TorrentFinished,
        "torrent_paused" => AlertKind::TorrentPaused,
        "torrent_resumed" => AlertKind::TorrentResumed,
        "torrent_checked" => AlertKind::TorrentChecked,
        "state_changed" => AlertKind::StateChanged {
            state: TorrentState::from_raw(a.i0 as i32),
            previous: TorrentState::from_raw(a.i1 as i32),
        },
        "state_update" => {
            let statuses = if a.statuses.is_null() {
                Vec::new()
            } else {
                // SAFETY: statuses points to n_statuses initialised entries of the batch.
                unsafe { std::slice::from_raw_parts(a.statuses, a.n_statuses) }
                    .iter()
                    // SAFETY: each entry is fully initialised with valid strings.
                    .map(|s| unsafe { TorrentStatus::from_raw(s) })
                    .collect()
            };
            AlertKind::StateUpdate { statuses }
        }
        // SAFETY: params is null or a live atp of the batch; it is cloned.
        "save_resume_data" => AlertKind::SaveResumeData {
            params: unsafe { clone_params(a.params) },
        },
        "save_resume_data_failed" => AlertKind::SaveResumeDataFailed { error: s0 },
        "metadata_received" => AlertKind::MetadataReceived,
        "metadata_failed" => AlertKind::MetadataFailed { error: s0 },
        "listen_succeeded" => AlertKind::ListenSucceeded {
            address: s0,
            port: a.i0 as u16,
            socket_type: a.i1 as i32,
        },
        "listen_failed" => AlertKind::ListenFailed {
            address: s0,
            port: a.i0 as u16,
            error: s1,
        },
        "torrent_error" => AlertKind::TorrentError {
            error: s0,
            filename: s1,
        },
        "file_error" => AlertKind::FileError {
            filename: s0,
            error: s1,
        },
        "piece_finished" => AlertKind::PieceFinished { piece: a.i0 as i32 },
        "block_finished" => AlertKind::BlockFinished {
            peer: peer_endpoint(a),
            block: a.i1 as i32,
            piece: a.i2 as i32,
        },
        "hash_failed" => AlertKind::HashFailed { piece: a.i0 as i32 },
        "file_completed" => AlertKind::FileCompleted { index: a.i0 as i32 },
        "file_renamed" => AlertKind::FileRenamed {
            index: a.i0 as i32,
            new_name: s0,
        },
        "storage_moved" => AlertKind::StorageMoved {
            path: s0,
            old_path: s1,
        },
        "read_piece" => AlertKind::ReadPiece {
            piece: a.i0 as i32,
            error_code: a.i1 as i32,
            // SAFETY: bytes/bytes_len describe a buffer of the batch.
            data: unsafe { borrow_bytes(a.bytes, a.bytes_len) },
        },
        "tracker_error" => AlertKind::TrackerError {
            url: s0,
            error: s1,
            failure_reason: s2,
            times_in_row: a.i1 as i32,
        },
        "tracker_warning" => AlertKind::TrackerWarning {
            url: s0,
            warning: s1,
        },
        "tracker_reply" => AlertKind::TrackerReply {
            url: s0,
            num_peers: a.i0 as i32,
        },
        "tracker_announce" => AlertKind::TrackerAnnounce {
            url: s0,
            event: a.i0 as i32,
        },
        "scrape_reply" => AlertKind::ScrapeReply {
            url: s0,
            incomplete: a.i0 as i32,
            complete: a.i1 as i32,
        },
        "scrape_failed" => AlertKind::ScrapeFailed { url: s0, error: s1 },
        "peer_connect" => AlertKind::PeerConnect {
            peer: peer_endpoint(a),
            socket_type: a.i1 as i32,
        },
        "peer_disconnected" => AlertKind::PeerDisconnected {
            peer: peer_endpoint(a),
            error: s1,
            reason: a.i2 as i32,
        },
        "peer_error" => AlertKind::PeerError {
            peer: peer_endpoint(a),
            error: s1,
        },
        "peer_ban" => AlertKind::PeerBan {
            peer: peer_endpoint(a),
        },
        "peer_info" => {
            let peers = if a.peers.is_null() {
                Vec::new()
            } else {
                // SAFETY: peers points to n_peers initialised entries of the batch.
                unsafe { std::slice::from_raw_parts(a.peers, a.n_peers) }
                    .iter()
                    .map(peer_info)
                    .collect()
            };
            AlertKind::PeerInfoList { peers }
        }
        "session_stats" => {
            // SAFETY: bytes/bytes_len describe a buffer of the batch holding native-endian i64 counters.
            let b = unsafe { borrow_bytes(a.bytes, a.bytes_len) };
            let counters = b
                .chunks_exact(8)
                .map(|c| i64::from_ne_bytes(c.try_into().unwrap_or([0; 8])))
                .collect();
            AlertKind::SessionStats { counters }
        }
        "external_ip" => AlertKind::ExternalIp { address: s0 },
        "dht_immutable_item" | "dht_mutable_item" | "dht_direct_response" => {
            // SAFETY: fields/n_fields describe an array of the batch.
            let fields = unsafe { decode_fields(a) };
            item_alert(&what, &fields)
        }
        "dht_put" => {
            // SAFETY: fields/n_fields describe an array of the batch.
            let fields = unsafe { decode_fields(a) };
            AlertKind::DhtPut {
                target: field_s(&fields, "target"),
                public_key: field_s(&fields, "public_key"),
                signature: field_s(&fields, "signature"),
                salt: field_s(&fields, "salt"),
                seq: field_i(&fields, "seq"),
                num_success: field_i(&fields, "num_success") as i32,
            }
        }
        "piece_info" => {
            // SAFETY: fields/n_fields describe an array of the batch.
            let fields = unsafe { decode_fields(a) };
            piece_info(&fields)
        }
        "dht_get_peers_reply"
        | "dht_live_nodes"
        | "dht_sample_infohashes"
        | "file_progress"
        | "file_priorities" => {
            // SAFETY: fields/n_fields describe an array of the batch.
            let fields = unsafe { decode_fields(a) };
            list_alert(&what, &fields)
        }
        "dht_stats" => {
            // SAFETY: fields/n_fields describe an array of the batch.
            let fields = unsafe { decode_fields(a) };
            dht_stats(&fields)
        }
        "piece_availability" => {
            // SAFETY: bytes/bytes_len describe a buffer of the batch holding native-endian i32 counts.
            let b = unsafe { borrow_bytes(a.bytes, a.bytes_len) };
            let availability = b
                .chunks_exact(4)
                .map(|c| i32::from_ne_bytes(c.try_into().unwrap_or([0; 4])))
                .collect();
            AlertKind::PieceAvailability { availability }
        }
        "dht_pkt" => AlertKind::DhtPkt {
            incoming: a.i0 == 0,
            // SAFETY: bytes/bytes_len describe a buffer of the batch.
            packet: unsafe { borrow_bytes(a.bytes, a.bytes_len) }.to_vec(),
        },
        "torrent_conflict" => AlertKind::TorrentConflict {
            // SAFETY: torrent2 is null or a live handle of the batch; it is cloned.
            conflicting_torrent: unsafe { TorrentHandle::from_borrowed(a.torrent2) },
            // SAFETY: tinfo is null or a live torrent info of the batch; it is cloned.
            metadata: (!a.tinfo.is_null())
                .then(|| TorrentInfo::from_raw(unsafe { sys::rlt_tinfo_clone(a.tinfo) }).ok())
                .flatten(),
        },
        _ => AlertKind::Other {
            peer: (!a.s0.is_null() && a.bytes_len == 20).then(|| peer_endpoint(a)),
            name: what,
        },
    };
    Alert {
        type_id: a.type_,
        category: AlertCategory(a.category),
        timestamp_ms: a.timestamp_ms,
        message,
        torrent,
        kind,
        // SAFETY: fields/n_fields describe an array of the batch; names and strings are valid for the call.
        fields: unsafe { decode_fields(a) },
    }
}

/// # Safety
/// `a.fields` must be null or point to `a.n_fields` valid entries.
unsafe fn decode_fields(a: &sys::rlt_alert) -> Vec<AlertField> {
    if a.fields.is_null() {
        return Vec::new();
    }
    // SAFETY: the caller guarantees the array.
    unsafe { std::slice::from_raw_parts(a.fields, a.n_fields) }
        .iter()
        .map(|f| AlertField {
            // SAFETY: names are static C strings; string values are owned by the batch.
            name: unsafe { borrow_string(f.name) },
            value: if f.kind == 0 {
                FieldValue::Int(f.i)
            } else {
                FieldValue::Str(unsafe { borrow_string(f.s) })
            },
        })
        .collect()
}

/// Clones a borrowed native `add_torrent_params` (null gives empty params).
///
/// # Safety
/// `p` must be null or a live `rlt_atp`.
unsafe fn clone_params(p: *const sys::rlt_atp) -> AddTorrentParams {
    if p.is_null() {
        return AddTorrentParams::new();
    }
    // SAFETY: the caller guarantees p is live.
    AddTorrentParams::from_raw(unsafe { sys::rlt_atp_clone(p) }).unwrap_or_default()
}

fn dht_stats(fields: &[AlertField]) -> AlertKind {
    let int = |name: &str| {
        fields
            .iter()
            .find(|f| f.name == name)
            .and_then(|f| match f.value {
                FieldValue::Int(v) => Some(v),
                FieldValue::Str(_) => None,
            })
    };
    let text = |name: &str| {
        fields
            .iter()
            .find(|f| f.name == name)
            .and_then(|f| match &f.value {
                FieldValue::Str(v) => Some(v.clone()),
                FieldValue::Int(_) => None,
            })
            .unwrap_or_default()
    };
    let n = |name: &str| i32::try_from(int(name).unwrap_or(0)).unwrap_or(0);
    let lookups = (0..int("active_requests_count").unwrap_or(0))
        .map(|i| {
            let k = |f: &str| format!("active_request.{i}.{f}");
            DhtLookup {
                kind: text(&k("type")),
                outstanding_requests: n(&k("outstanding_requests")),
                timeouts: n(&k("timeouts")),
                responses: n(&k("responses")),
                branch_factor: n(&k("branch_factor")),
                nodes_left: n(&k("nodes_left")),
                last_sent: n(&k("last_sent")),
                first_timeout: n(&k("first_timeout")),
                target: text(&k("target")),
            }
        })
        .collect();
    let buckets = (0..int("routing_table_count").unwrap_or(0))
        .map(|i| {
            let k = |f: &str| format!("routing_table.{i}.{f}");
            DhtRoutingBucket {
                num_nodes: n(&k("num_nodes")),
                num_replacements: n(&k("num_replacements")),
                last_active: n(&k("last_active")),
            }
        })
        .collect();
    AlertKind::DhtStats { lookups, buckets }
}

fn field_i(fields: &[AlertField], name: &str) -> i64 {
    fields
        .iter()
        .find(|f| f.name == name)
        .and_then(|f| match f.value {
            FieldValue::Int(v) => Some(v),
            FieldValue::Str(_) => None,
        })
        .unwrap_or(0)
}

fn field_s(fields: &[AlertField], name: &str) -> String {
    fields
        .iter()
        .find(|f| f.name == name)
        .and_then(|f| match &f.value {
            FieldValue::Str(v) => Some(v.clone()),
            FieldValue::Int(_) => None,
        })
        .unwrap_or_default()
}

fn dht_nodes(fields: &[AlertField]) -> Vec<DhtNode> {
    (0..field_i(fields, "nodes_count"))
        .map(|i| DhtNode {
            id: field_s(fields, &format!("nodes.{i}.id")),
            ip: field_s(fields, &format!("nodes.{i}.ip")),
            port: field_i(fields, &format!("nodes.{i}.port")) as u16,
        })
        .collect()
}

/// Alerts whose vector members the shim flattens into indexed fields.
fn list_alert(what: &str, fields: &[AlertField]) -> AlertKind {
    match what {
        "dht_get_peers_reply" => AlertKind::DhtGetPeersReply {
            peers: (0..field_i(fields, "peers_count"))
                .map(|i| {
                    (
                        field_s(fields, &format!("peers.{i}.ip")),
                        field_i(fields, &format!("peers.{i}.port")) as u16,
                    )
                })
                .collect(),
        },
        "dht_live_nodes" => AlertKind::DhtLiveNodes {
            nodes: dht_nodes(fields),
        },
        "dht_sample_infohashes" => AlertKind::DhtSampleInfohashes {
            samples: (0..field_i(fields, "samples_count"))
                .map(|i| field_s(fields, &format!("samples.{i}")))
                .collect(),
            nodes: dht_nodes(fields),
        },
        "file_progress" => AlertKind::FileProgress {
            files: (0..field_i(fields, "files_count"))
                .map(|i| field_i(fields, &format!("files.{i}")))
                .collect(),
        },
        _ => AlertKind::FilePriorities {
            priorities: (0..field_i(fields, "priorities_count"))
                .map(|i| field_i(fields, &format!("priorities.{i}")) as u8)
                .collect(),
        },
    }
}

fn piece_info(fields: &[AlertField]) -> AlertKind {
    let blocks: Vec<BlockInfo> = (0..field_i(fields, "blocks_count"))
        .map(|i| BlockInfo {
            peer: field_s(fields, &format!("blocks.{i}.peer_ip")),
            peer_port: field_i(fields, &format!("blocks.{i}.peer_port")) as u16,
            state: field_i(fields, &format!("blocks.{i}.state")) as u8,
            num_peers: field_i(fields, &format!("blocks.{i}.num_peers")) as u16,
            bytes_progress: field_i(fields, &format!("blocks.{i}.bytes_progress")) as u32,
            block_size: field_i(fields, &format!("blocks.{i}.block_size")) as u32,
        })
        .collect();
    let mut next = 0usize;
    let pieces = (0..field_i(fields, "pieces_count"))
        .map(|i| {
            let k = |f: &str| format!("pieces.{i}.{f}");
            let n = field_i(fields, &k("blocks_in_piece")).max(0) as usize;
            let slice = blocks
                .get(next..(next + n).min(blocks.len()))
                .unwrap_or(&[])
                .to_vec();
            next += n;
            PartialPieceInfo {
                piece_index: field_i(fields, &k("piece_index")) as i32,
                blocks_in_piece: n as i32,
                finished: field_i(fields, &k("finished")) as i32,
                writing: field_i(fields, &k("writing")) as i32,
                requested: field_i(fields, &k("requested")) as i32,
                blocks: slice,
            }
        })
        .collect();
    AlertKind::PieceInfo { pieces }
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    s.as_bytes()
        .chunks_exact(2)
        .map(|p| {
            let d = |c: u8| (c as char).to_digit(16).map(|v| v as u8);
            Some((d(p[0])? << 4) | d(p[1])?)
        })
        .collect()
}

fn entry_field(fields: &[AlertField], name: &str) -> Option<Entry> {
    // An entry the shim marked as not defined is the "nothing found" answer of a DHT get, not an empty string.
    let defined = format!("{name}_defined");
    if fields.iter().any(|f| f.name == defined) && field_i(fields, &defined) == 0 {
        return None;
    }
    unhex(&field_s(fields, name)).and_then(|b| Entry::decode(&b).ok())
}

/// DHT alerts that carry a bencoded value (passed through the shim as hex).
fn item_alert(what: &str, fields: &[AlertField]) -> AlertKind {
    match what {
        "dht_immutable_item" => AlertKind::DhtImmutableItem {
            target: field_s(fields, "target"),
            item: entry_field(fields, "item_hex"),
        },
        "dht_mutable_item" => AlertKind::DhtMutableItem {
            key: field_s(fields, "key"),
            signature: field_s(fields, "signature"),
            seq: field_i(fields, "seq"),
            salt: field_s(fields, "salt"),
            item: entry_field(fields, "item_hex"),
            authoritative: field_i(fields, "authoritative") != 0,
        },
        _ => AlertKind::DhtDirectResponse {
            endpoint: format!(
                "{}:{}",
                field_s(fields, "endpoint"),
                field_i(fields, "endpoint_port")
            ),
            response: entry_field(fields, "response_hex"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CreateTorrent;

    fn blank_alert(what: &std::ffi::CStr) -> sys::rlt_alert {
        // SAFETY: rlt_alert is plain data; all-zero (null pointers, zero counts) is a valid value.
        let mut a: sys::rlt_alert = unsafe { std::mem::zeroed() };
        a.what = what.as_ptr();
        a.message = what.as_ptr();
        a
    }

    /// A conflict alert hands over the metadata and the conflicting torrent without touching either
    /// pointer after the call (the metadata is cloned out of the batch).
    #[test]
    fn test_decode_torrent_conflict_clones_the_metadata() {
        let dir = std::env::temp_dir().join(format!("rlt-conflict-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("f.bin"), vec![7u8; 40_000]).unwrap();
        let bytes = CreateTorrent::new().build(dir.join("f.bin")).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let info = TorrentInfo::from_bytes(&bytes).unwrap();
        let mut raw = blank_alert(c"torrent_conflict");
        raw.tinfo = info.as_ptr();
        // SAFETY: every pointer of `raw` is null or points at `info`, which outlives the call.
        let alert = unsafe { decode(&raw) };
        match alert.kind {
            AlertKind::TorrentConflict {
                conflicting_torrent,
                metadata,
            } => {
                assert!(conflicting_torrent.is_none());
                assert_eq!(metadata.expect("metadata").name(), "f.bin");
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    fn peer(flags: u32, destination: Option<&str>) -> PeerInfo {
        PeerInfo {
            ip: "0.0.0.0".into(),
            port: 0,
            client: String::new(),
            flags,
            source: 0,
            down_speed: 0,
            up_speed: 0,
            payload_down_speed: 0,
            payload_up_speed: 0,
            total_download: 0,
            total_upload: 0,
            progress: 0.0,
            connection_type: 0,
            num_pieces: 0,
            i2p_destination: destination.map(str::to_string),
            peer_id: [0; 20],
        }
    }

    /// The `.b32.i2p` address is the base32 of the 32 byte destination hash, as in jlibtorrent.
    #[test]
    fn test_i2p_address_is_the_base32_of_the_destination_hash() {
        let hex = "00".repeat(32);
        let p = peer(PEER_FLAG_I2P_SOCKET, Some(&hex));
        assert!(p.is_i2p());
        assert_eq!(
            p.i2p_address().unwrap(),
            format!("{}.b32.i2p", "a".repeat(52))
        );
        let ff = peer(PEER_FLAG_I2P_SOCKET, Some(&"ff".repeat(32)));
        assert_eq!(
            ff.i2p_address().unwrap(),
            format!("{}7q.b32.i2p", "7".repeat(50))
        );
        assert!(!peer(0, None).is_i2p());
        assert_eq!(peer(0, None).i2p_address(), None);
        assert_eq!(peer(0, Some("zz")).i2p_address(), None);
        assert_eq!(base32_lower(b"foobar"), "mzxw6ytboi");
    }

    /// A DHT packet alert carries the bytes and the direction.
    #[test]
    fn test_decode_dht_pkt_carries_packet_and_direction() {
        let packet = b"d1:y1:qe";
        let mut raw = blank_alert(c"dht_pkt");
        raw.bytes = packet.as_ptr();
        raw.bytes_len = packet.len();
        raw.i0 = 1;
        // SAFETY: bytes points at `packet`, which outlives the call; the other pointers are null.
        let alert = unsafe { decode(&raw) };
        match alert.kind {
            AlertKind::DhtPkt {
                incoming,
                packet: p,
            } => {
                assert!(!incoming);
                assert_eq!(p, packet);
            }
            other => panic!("unexpected {other:?}"),
        }
    }
}
