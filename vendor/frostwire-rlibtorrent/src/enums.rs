//! Small enums mirrored from libtorrent: [`Priority`] (jlibtorrent's `Priority`), [`StorageMode`]
//! (`StorageMode`), [`MoveFlags`], [`SocketType`], [`Operation`], [`PortmapTransport`] and
//! [`CloseReason`], each the equivalent of the jlibtorrent enum or SWIG enum of the same name.

use std::fmt;

/// Download priority of a file or piece (jlibtorrent `Priority`).
///
/// ```
/// use rlibtorrent::enums::Priority;
/// assert_eq!(Priority::from_raw(4), Priority::Normal);
/// assert_eq!(Priority::Top.to_raw(), 7);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Priority {
    /// Do not download.
    Ignore,
    /// Lowest priority that downloads.
    Low,
    /// Priority 2.
    Priority2,
    /// Priority 3.
    Priority3,
    /// The default.
    Normal,
    /// Priority 5.
    Priority5,
    /// Priority 6.
    Priority6,
    /// Highest: pieces are picked first.
    Top,
}

impl Priority {
    /// libtorrent's number (0 to 7); other values clamp to 7.
    pub fn from_raw(v: u8) -> Self {
        match v {
            0 => Priority::Ignore,
            1 => Priority::Low,
            2 => Priority::Priority2,
            3 => Priority::Priority3,
            4 => Priority::Normal,
            5 => Priority::Priority5,
            6 => Priority::Priority6,
            _ => Priority::Top,
        }
    }

    /// libtorrent's number.
    pub fn to_raw(self) -> u8 {
        self as u8
    }

    /// libtorrent's number, 0 to 7 (jlibtorrent `Priority.value()`).
    ///
    /// ```
    /// assert_eq!(rlibtorrent::enums::Priority::Top.value(), 7);
    /// ```
    pub const fn value(self) -> u8 {
        self as u8
    }

    /// The priority with this number, `None` outside 0 to 7 (jlibtorrent `Priority.fromValue(int)`).
    ///
    /// ```
    /// use rlibtorrent::enums::Priority;
    /// assert_eq!(Priority::from_value(4), Some(Priority::Normal));
    /// assert_eq!(Priority::from_value(8), None);
    /// ```
    pub fn from_value(value: i32) -> Option<Self> {
        u8::try_from(value)
            .ok()
            .filter(|v| *v <= 7)
            .map(Self::from_raw)
    }

    /// `count` copies of a priority, for `prioritize_files` / `prioritize_pieces` (jlibtorrent
    /// `Priority.array`).
    pub fn array(self, count: usize) -> Vec<u8> {
        vec![self.to_raw(); count]
    }
}

/// How a torrent's files are allocated (jlibtorrent `StorageMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StorageMode {
    /// Allocate the full files up front.
    Allocate,
    /// Sparse files (the default).
    Sparse,
}

impl StorageMode {
    /// libtorrent's number (0 allocate, 1 sparse); `None` for anything else.
    pub fn from_raw(v: i32) -> Option<Self> {
        match v {
            0 => Some(StorageMode::Allocate),
            1 => Some(StorageMode::Sparse),
            _ => None,
        }
    }

    /// libtorrent's number.
    pub fn to_raw(self) -> i32 {
        self as i32
    }
}

/// What `move_storage` does with files that already exist at the target (jlibtorrent `MoveFlags`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MoveFlags {
    /// Replace existing files (the default).
    ///
    /// <!-- libtorrent:move_flags_t::always_replace_files -->
    /// replace any files in the destination when copying or moving the storage
    AlwaysReplaceFiles,
    /// Fail when any file exists.
    ///
    /// <!-- libtorrent:move_flags_t::fail_if_exist -->
    /// if any files that we want to copy exist in the destination exist, fail the whole operation and don't perform any copy or move. There is an inherent race condition in this mode. The files are checked for existence before the operation starts. In between the check and performing the copy, the destination files may be created, in which case they are replaced.
    FailIfExist,
    /// Keep existing files and use them.
    ///
    /// <!-- libtorrent:move_flags_t::dont_replace -->
    /// if any file exist in the target, take those files instead of the ones we may have in the source.
    DontReplace,
}

impl MoveFlags {
    /// libtorrent's number.
    pub fn to_raw(self) -> u8 {
        self as u8
    }
}

/// The kind of socket in a listen or connect alert (jlibtorrent `SocketType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SocketType {
    /// Plain TCP.
    Tcp,
    /// TCP through a SOCKS5 proxy.
    Socks5,
    /// TCP through an HTTP proxy.
    Http,
    /// uTP.
    Utp,
    /// I2P.
    I2p,
    /// WebRTC data channel (WebTorrent).
    Rtc,
    /// TLS over TCP.
    TcpSsl,
    /// TLS over SOCKS5.
    Socks5Ssl,
    /// TLS over an HTTP proxy.
    HttpSsl,
    /// TLS over uTP.
    UtpSsl,
}

impl SocketType {
    /// Maps the number in `ListenSucceeded` / `PeerConnect` alerts.
    ///
    /// ```
    /// use rlibtorrent::enums::SocketType;
    /// assert_eq!(SocketType::from_raw(4), Some(SocketType::I2p));
    /// ```
    pub fn from_raw(v: i32) -> Option<Self> {
        Some(match v {
            0 => SocketType::Tcp,
            1 => SocketType::Socks5,
            2 => SocketType::Http,
            3 => SocketType::Utp,
            4 => SocketType::I2p,
            5 => SocketType::Rtc,
            6 => SocketType::TcpSsl,
            7 => SocketType::Socks5Ssl,
            8 => SocketType::HttpSsl,
            9 => SocketType::UtpSsl,
            _ => return None,
        })
    }
}

/// The operation that failed in an error alert (jlibtorrent `Operation`).
///
/// ```
/// use rlibtorrent::enums::Operation;
/// assert_eq!(Operation::from_raw(7), Operation::FileWrite);
/// assert_eq!(Operation::FileWrite.native_name(), "file_write");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Operation {
    /// `unknown`.
    ///
    /// <!-- libtorrent:operation_t::unknown -->
    /// the error was unexpected and it is unknown which operation caused it
    Unknown,
    /// `bittorrent`.
    ///
    /// <!-- libtorrent:operation_t::bittorrent -->
    /// this is used when the bittorrent logic determines to disconnect
    Bittorrent,
    /// `iocontrol`.
    ///
    /// <!-- libtorrent:operation_t::iocontrol -->
    /// a call to iocontrol failed
    Iocontrol,
    /// `getpeername`.
    ///
    /// <!-- libtorrent:operation_t::getpeername -->
    /// a call to `getpeername()` failed (querying the remote IP of a connection)
    Getpeername,
    /// `getname`.
    ///
    /// <!-- libtorrent:operation_t::getname -->
    /// a call to getname failed (querying the local IP of a connection)
    Getname,
    /// `alloc_recvbuf`.
    ///
    /// <!-- libtorrent:operation_t::alloc_recvbuf -->
    /// an attempt to allocate a receive buffer failed
    AllocRecvbuf,
    /// `alloc_sndbuf`.
    ///
    /// <!-- libtorrent:operation_t::alloc_sndbuf -->
    /// an attempt to allocate a send buffer failed
    AllocSndbuf,
    /// `file_write`.
    ///
    /// <!-- libtorrent:operation_t::file_write -->
    /// writing to a file failed
    FileWrite,
    /// `file_read`.
    ///
    /// <!-- libtorrent:operation_t::file_read -->
    /// reading from a file failed
    FileRead,
    /// `file`.
    ///
    /// <!-- libtorrent:operation_t::file -->
    /// a non-read and non-write file operation failed
    File,
    /// `sock_write`.
    ///
    /// <!-- libtorrent:operation_t::sock_write -->
    /// a socket write operation failed
    SockWrite,
    /// `sock_read`.
    ///
    /// <!-- libtorrent:operation_t::sock_read -->
    /// a socket read operation failed
    SockRead,
    /// `sock_open`.
    ///
    /// <!-- libtorrent:operation_t::sock_open -->
    /// a call to open(), to create a socket socket failed
    SockOpen,
    /// `sock_bind`.
    ///
    /// <!-- libtorrent:operation_t::sock_bind -->
    /// a call to bind() on a socket failed
    SockBind,
    /// `available`.
    ///
    /// <!-- libtorrent:operation_t::available -->
    /// an attempt to query the number of bytes available to read from a socket failed
    Available,
    /// `encryption`.
    ///
    /// <!-- libtorrent:operation_t::encryption -->
    /// a call related to bittorrent protocol encryption failed
    Encryption,
    /// `connect`.
    ///
    /// <!-- libtorrent:operation_t::connect -->
    /// an attempt to connect a socket failed
    Connect,
    /// `ssl_handshake`.
    ///
    /// <!-- libtorrent:operation_t::ssl_handshake -->
    /// establishing an SSL connection failed
    SslHandshake,
    /// `get_interface`.
    ///
    /// <!-- libtorrent:operation_t::get_interface -->
    /// a connection failed to satisfy the bind interface setting
    GetInterface,
    /// `sock_listen`.
    ///
    /// <!-- libtorrent:operation_t::sock_listen -->
    /// a call to listen() on a socket
    SockListen,
    /// `sock_bind_to_device`.
    ///
    /// <!-- libtorrent:operation_t::sock_bind_to_device -->
    /// a call to the ioctl to bind a socket to a specific network device or adapter
    SockBindToDevice,
    /// `sock_accept`.
    ///
    /// <!-- libtorrent:operation_t::sock_accept -->
    /// a call to accept() on a socket
    SockAccept,
    /// `parse_address`.
    ///
    /// <!-- libtorrent:operation_t::parse_address -->
    /// convert a string into a valid network address
    ParseAddress,
    /// `enum_if`.
    ///
    /// <!-- libtorrent:operation_t::enum_if -->
    /// enumeration network devices or adapters
    EnumIf,
    /// `file_stat`.
    ///
    /// <!-- libtorrent:operation_t::file_stat -->
    /// invoking stat() on a file
    FileStat,
    /// `file_copy`.
    ///
    /// <!-- libtorrent:operation_t::file_copy -->
    /// copying a file
    FileCopy,
    /// `file_fallocate`.
    ///
    /// <!-- libtorrent:operation_t::file_fallocate -->
    /// allocating storage for a file
    FileFallocate,
    /// `file_hard_link`.
    ///
    /// <!-- libtorrent:operation_t::file_hard_link -->
    /// creating a hard link
    FileHardLink,
    /// `file_remove`.
    ///
    /// <!-- libtorrent:operation_t::file_remove -->
    /// removing a file
    FileRemove,
    /// `file_rename`.
    ///
    /// <!-- libtorrent:operation_t::file_rename -->
    /// renaming a file
    FileRename,
    /// `file_open`.
    ///
    /// <!-- libtorrent:operation_t::file_open -->
    /// opening a file
    FileOpen,
    /// `mkdir`.
    ///
    /// <!-- libtorrent:operation_t::mkdir -->
    /// creating a directory
    Mkdir,
    /// `check_resume`.
    ///
    /// <!-- libtorrent:operation_t::check_resume -->
    /// check fast resume data against files on disk
    CheckResume,
    /// `exception`.
    ///
    /// <!-- libtorrent:operation_t::exception -->
    /// an unknown exception
    Exception,
    /// `alloc_cache_piece`.
    ///
    /// <!-- libtorrent:operation_t::alloc_cache_piece -->
    /// allocate space for a piece in the cache
    AllocCachePiece,
    /// `partfile_move`.
    ///
    /// <!-- libtorrent:operation_t::partfile_move -->
    /// move a part-file
    PartfileMove,
    /// `partfile_read`.
    ///
    /// <!-- libtorrent:operation_t::partfile_read -->
    /// read from a part file
    PartfileRead,
    /// `partfile_write`.
    ///
    /// <!-- libtorrent:operation_t::partfile_write -->
    /// write to a part-file
    PartfileWrite,
    /// `hostname_lookup`.
    ///
    /// <!-- libtorrent:operation_t::hostname_lookup -->
    /// a hostname lookup
    HostnameLookup,
    /// `symlink`.
    ///
    /// <!-- libtorrent:operation_t::symlink -->
    /// create or read a symlink
    Symlink,
    /// `handshake`.
    ///
    /// <!-- libtorrent:operation_t::handshake -->
    /// handshake with a peer or server
    Handshake,
    /// `sock_option`.
    ///
    /// <!-- libtorrent:operation_t::sock_option -->
    /// set socket option
    SockOption,
    /// `enum_route`.
    ///
    /// <!-- libtorrent:operation_t::enum_route -->
    /// enumeration of network routes
    EnumRoute,
    /// `file_seek`.
    ///
    /// <!-- libtorrent:operation_t::file_seek -->
    /// moving read/write position in a file
    FileSeek,
    /// `timer`.
    ///
    /// <!-- libtorrent:operation_t::timer -->
    /// an async wait operation on a timer
    Timer,
    /// `file_mmap`.
    ///
    /// <!-- libtorrent:operation_t::file_mmap -->
    /// call to mmap() (or windows counterpart)
    FileMmap,
    /// `file_truncate`.
    ///
    /// <!-- libtorrent:operation_t::file_truncate -->
    /// call to ftruncate() (or SetEndOfFile() on windows)
    FileTruncate,
}

impl Operation {
    /// Maps libtorrent's number; unknown numbers give [`Operation::Unknown`].
    pub fn from_raw(v: i32) -> Self {
        match v {
            0 => Operation::Unknown,
            1 => Operation::Bittorrent,
            2 => Operation::Iocontrol,
            3 => Operation::Getpeername,
            4 => Operation::Getname,
            5 => Operation::AllocRecvbuf,
            6 => Operation::AllocSndbuf,
            7 => Operation::FileWrite,
            8 => Operation::FileRead,
            9 => Operation::File,
            10 => Operation::SockWrite,
            11 => Operation::SockRead,
            12 => Operation::SockOpen,
            13 => Operation::SockBind,
            14 => Operation::Available,
            15 => Operation::Encryption,
            16 => Operation::Connect,
            17 => Operation::SslHandshake,
            18 => Operation::GetInterface,
            19 => Operation::SockListen,
            20 => Operation::SockBindToDevice,
            21 => Operation::SockAccept,
            22 => Operation::ParseAddress,
            23 => Operation::EnumIf,
            24 => Operation::FileStat,
            25 => Operation::FileCopy,
            26 => Operation::FileFallocate,
            27 => Operation::FileHardLink,
            28 => Operation::FileRemove,
            29 => Operation::FileRename,
            30 => Operation::FileOpen,
            31 => Operation::Mkdir,
            32 => Operation::CheckResume,
            33 => Operation::Exception,
            34 => Operation::AllocCachePiece,
            35 => Operation::PartfileMove,
            36 => Operation::PartfileRead,
            37 => Operation::PartfileWrite,
            38 => Operation::HostnameLookup,
            39 => Operation::Symlink,
            40 => Operation::Handshake,
            41 => Operation::SockOption,
            42 => Operation::EnumRoute,
            43 => Operation::FileSeek,
            44 => Operation::Timer,
            45 => Operation::FileMmap,
            46 => Operation::FileTruncate,
            _ => Operation::Unknown,
        }
    }

    /// libtorrent's own name for the operation.
    pub fn native_name(self) -> &'static str {
        match self {
            Operation::Unknown => "unknown",
            Operation::Bittorrent => "bittorrent",
            Operation::Iocontrol => "iocontrol",
            Operation::Getpeername => "getpeername",
            Operation::Getname => "getname",
            Operation::AllocRecvbuf => "alloc_recvbuf",
            Operation::AllocSndbuf => "alloc_sndbuf",
            Operation::FileWrite => "file_write",
            Operation::FileRead => "file_read",
            Operation::File => "file",
            Operation::SockWrite => "sock_write",
            Operation::SockRead => "sock_read",
            Operation::SockOpen => "sock_open",
            Operation::SockBind => "sock_bind",
            Operation::Available => "available",
            Operation::Encryption => "encryption",
            Operation::Connect => "connect",
            Operation::SslHandshake => "ssl_handshake",
            Operation::GetInterface => "get_interface",
            Operation::SockListen => "sock_listen",
            Operation::SockBindToDevice => "sock_bind_to_device",
            Operation::SockAccept => "sock_accept",
            Operation::ParseAddress => "parse_address",
            Operation::EnumIf => "enum_if",
            Operation::FileStat => "file_stat",
            Operation::FileCopy => "file_copy",
            Operation::FileFallocate => "file_fallocate",
            Operation::FileHardLink => "file_hard_link",
            Operation::FileRemove => "file_remove",
            Operation::FileRename => "file_rename",
            Operation::FileOpen => "file_open",
            Operation::Mkdir => "mkdir",
            Operation::CheckResume => "check_resume",
            Operation::Exception => "exception",
            Operation::AllocCachePiece => "alloc_cache_piece",
            Operation::PartfileMove => "partfile_move",
            Operation::PartfileRead => "partfile_read",
            Operation::PartfileWrite => "partfile_write",
            Operation::HostnameLookup => "hostname_lookup",
            Operation::Symlink => "symlink",
            Operation::Handshake => "handshake",
            Operation::SockOption => "sock_option",
            Operation::EnumRoute => "enum_route",
            Operation::FileSeek => "file_seek",
            Operation::Timer => "timer",
            Operation::FileMmap => "file_mmap",
            Operation::FileTruncate => "file_truncate",
        }
    }
}

impl fmt::Display for Operation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.native_name())
    }
}

/// The transport of a port mapping (jlibtorrent `PortmapTransport`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PortmapTransport {
    /// NAT-PMP or PCP.
    NatPmp,
    /// UPnP IGD.
    ///
    /// <!-- libtorrent:portmap_transport::upnp -->
    /// UPnP IGD
    Upnp,
}

impl PortmapTransport {
    /// Maps the number in port mapping alerts.
    pub fn from_raw(v: i32) -> Option<Self> {
        match v {
            0 => Some(PortmapTransport::NatPmp),
            1 => Some(PortmapTransport::Upnp),
            _ => None,
        }
    }
}

/// Why libtorrent closed a peer connection (jlibtorrent `CloseReason`), from a `PeerDisconnected` alert's
/// `reason` field.
///
/// ```
/// use rlibtorrent::enums::CloseReason;
/// assert_eq!(CloseReason::from_raw(0), CloseReason::None);
/// assert_eq!(CloseReason::from_raw(2).native_name(), "torrent_removed");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CloseReason {
    /// `none`.
    ///
    /// <!-- libtorrent:close_reason_t::none -->
    /// no reason specified. Generic close.
    None = 0,
    /// `duplicate_peer_id`.
    ///
    /// <!-- libtorrent:close_reason_t::duplicate_peer_id -->
    /// we're already connected to
    DuplicatePeerId = 1,
    /// `torrent_removed`.
    ///
    /// <!-- libtorrent:close_reason_t::torrent_removed -->
    /// this torrent has been removed, paused or stopped from this client.
    TorrentRemoved = 2,
    /// `no_memory`.
    ///
    /// <!-- libtorrent:close_reason_t::no_memory -->
    /// client failed to allocate necessary memory for this peer connection
    NoMemory = 3,
    /// `port_blocked`.
    ///
    /// <!-- libtorrent:close_reason_t::port_blocked -->
    /// the source port of this peer is blocked
    PortBlocked = 4,
    /// `blocked`.
    ///
    /// <!-- libtorrent:close_reason_t::blocked -->
    /// the source IP has been blocked
    Blocked = 5,
    /// `upload_to_upload`.
    ///
    /// <!-- libtorrent:close_reason_t::upload_to_upload -->
    /// both ends of the connection are upload-only. staying connected would be redundant
    UploadToUpload = 6,
    /// `not_interested_upload_only`.
    ///
    /// <!-- libtorrent:close_reason_t::not_interested_upload_only -->
    /// connection was closed because the other end is upload only and does not have any pieces we're interested in
    NotInterestedUploadOnly = 7,
    /// `timeout`.
    ///
    /// <!-- libtorrent:close_reason_t::timeout -->
    /// peer connection timed out (generic timeout)
    Timeout = 8,
    /// `timed_out_interest`.
    ///
    /// <!-- libtorrent:close_reason_t::timed_out_interest -->
    /// the peers have not been interested in each other for a very long time. disconnect
    TimedOutInterest = 9,
    /// `timed_out_activity`.
    ///
    /// <!-- libtorrent:close_reason_t::timed_out_activity -->
    /// the peer has not sent any message in a long time.
    TimedOutActivity = 10,
    /// `timed_out_handshake`.
    ///
    /// <!-- libtorrent:close_reason_t::timed_out_handshake -->
    /// the peer did not complete the handshake in too long
    TimedOutHandshake = 11,
    /// `timed_out_request`.
    ///
    /// <!-- libtorrent:close_reason_t::timed_out_request -->
    /// the peer sent an interested message, but did not send a request after a very long time after being unchoked.
    TimedOutRequest = 12,
    /// `protocol_blocked`.
    ///
    /// <!-- libtorrent:close_reason_t::protocol_blocked -->
    /// the encryption mode is blocked
    ProtocolBlocked = 13,
    /// `peer_churn`.
    ///
    /// <!-- libtorrent:close_reason_t::peer_churn -->
    /// the peer was disconnected in the hopes of finding a better peer in the swarm
    PeerChurn = 14,
    /// `too_many_connections`.
    ///
    /// <!-- libtorrent:close_reason_t::too_many_connections -->
    /// we have too many peers connected
    TooManyConnections = 15,
    /// `too_many_files`.
    ///
    /// <!-- libtorrent:close_reason_t::too_many_files -->
    /// we have too many file-descriptors open
    TooManyFiles = 16,
    /// `encryption_error`.
    ///
    /// <!-- libtorrent:close_reason_t::encryption_error -->
    /// the encryption handshake failed
    EncryptionError = 256,
    /// `invalid_info_hash`.
    ///
    /// <!-- libtorrent:close_reason_t::invalid_info_hash -->
    /// the info hash sent as part of the handshake was not what we expected
    InvalidInfoHash = 257,
    /// `self_connection`.
    SelfConnection = 258,
    /// `invalid_metadata`.
    ///
    /// <!-- libtorrent:close_reason_t::invalid_metadata -->
    /// the metadata received matched the info-hash, but failed to parse. this is either someone finding a SHA1 collision, or the author of the magnet link creating it from an invalid torrent
    InvalidMetadata = 259,
    /// `metadata_too_big`.
    ///
    /// <!-- libtorrent:close_reason_t::metadata_too_big -->
    /// the advertised metadata size
    MetadataTooBig = 260,
    /// `message_too_big`.
    MessageTooBig = 261,
    /// `invalid_message_id`.
    InvalidMessageId = 262,
    /// `invalid_message`.
    InvalidMessage = 263,
    /// `invalid_piece_message`.
    InvalidPieceMessage = 264,
    /// `invalid_have_message`.
    InvalidHaveMessage = 265,
    /// `invalid_bitfield_message`.
    InvalidBitfieldMessage = 266,
    /// `invalid_choke_message`.
    InvalidChokeMessage = 267,
    /// `invalid_unchoke_message`.
    InvalidUnchokeMessage = 268,
    /// `invalid_interested_message`.
    InvalidInterestedMessage = 269,
    /// `invalid_not_interested_message`.
    InvalidNotInterestedMessage = 270,
    /// `invalid_request_message`.
    InvalidRequestMessage = 271,
    /// `invalid_reject_message`.
    InvalidRejectMessage = 272,
    /// `invalid_allow_fast_message`.
    InvalidAllowFastMessage = 273,
    /// `invalid_extended_message`.
    InvalidExtendedMessage = 274,
    /// `invalid_cancel_message`.
    InvalidCancelMessage = 275,
    /// `invalid_dht_port_message`.
    InvalidDhtPortMessage = 276,
    /// `invalid_suggest_message`.
    InvalidSuggestMessage = 277,
    /// `invalid_have_all_message`.
    InvalidHaveAllMessage = 278,
    /// `invalid_dont_have_message`.
    InvalidDontHaveMessage = 279,
    /// `invalid_have_none_message`.
    InvalidHaveNoneMessage = 280,
    /// `invalid_pex_message`.
    InvalidPexMessage = 281,
    /// `invalid_metadata_request_message`.
    InvalidMetadataRequestMessage = 282,
    /// `invalid_metadata_message`.
    InvalidMetadataMessage = 283,
    /// `invalid_metadata_offset`.
    InvalidMetadataOffset = 284,
    /// `request_when_choked`.
    ///
    /// <!-- libtorrent:close_reason_t::request_when_choked -->
    /// the peer sent a request while being choked
    RequestWhenChoked = 285,
    /// `corrupt_pieces`.
    ///
    /// <!-- libtorrent:close_reason_t::corrupt_pieces -->
    /// the peer sent corrupt data
    CorruptPieces = 286,
    /// `pex_message_too_big`.
    PexMessageTooBig = 287,
    /// `pex_too_frequent`.
    PexTooFrequent = 288,
    /// A reason this crate does not know yet.
    Unknown,
}

impl CloseReason {
    /// Maps libtorrent's number; unknown numbers give [`CloseReason::Unknown`].
    pub fn from_raw(v: i32) -> Self {
        match v {
            0 => CloseReason::None,
            1 => CloseReason::DuplicatePeerId,
            2 => CloseReason::TorrentRemoved,
            3 => CloseReason::NoMemory,
            4 => CloseReason::PortBlocked,
            5 => CloseReason::Blocked,
            6 => CloseReason::UploadToUpload,
            7 => CloseReason::NotInterestedUploadOnly,
            8 => CloseReason::Timeout,
            9 => CloseReason::TimedOutInterest,
            10 => CloseReason::TimedOutActivity,
            11 => CloseReason::TimedOutHandshake,
            12 => CloseReason::TimedOutRequest,
            13 => CloseReason::ProtocolBlocked,
            14 => CloseReason::PeerChurn,
            15 => CloseReason::TooManyConnections,
            16 => CloseReason::TooManyFiles,
            256 => CloseReason::EncryptionError,
            257 => CloseReason::InvalidInfoHash,
            258 => CloseReason::SelfConnection,
            259 => CloseReason::InvalidMetadata,
            260 => CloseReason::MetadataTooBig,
            261 => CloseReason::MessageTooBig,
            262 => CloseReason::InvalidMessageId,
            263 => CloseReason::InvalidMessage,
            264 => CloseReason::InvalidPieceMessage,
            265 => CloseReason::InvalidHaveMessage,
            266 => CloseReason::InvalidBitfieldMessage,
            267 => CloseReason::InvalidChokeMessage,
            268 => CloseReason::InvalidUnchokeMessage,
            269 => CloseReason::InvalidInterestedMessage,
            270 => CloseReason::InvalidNotInterestedMessage,
            271 => CloseReason::InvalidRequestMessage,
            272 => CloseReason::InvalidRejectMessage,
            273 => CloseReason::InvalidAllowFastMessage,
            274 => CloseReason::InvalidExtendedMessage,
            275 => CloseReason::InvalidCancelMessage,
            276 => CloseReason::InvalidDhtPortMessage,
            277 => CloseReason::InvalidSuggestMessage,
            278 => CloseReason::InvalidHaveAllMessage,
            279 => CloseReason::InvalidDontHaveMessage,
            280 => CloseReason::InvalidHaveNoneMessage,
            281 => CloseReason::InvalidPexMessage,
            282 => CloseReason::InvalidMetadataRequestMessage,
            283 => CloseReason::InvalidMetadataMessage,
            284 => CloseReason::InvalidMetadataOffset,
            285 => CloseReason::RequestWhenChoked,
            286 => CloseReason::CorruptPieces,
            287 => CloseReason::PexMessageTooBig,
            288 => CloseReason::PexTooFrequent,
            _ => CloseReason::Unknown,
        }
    }

    /// libtorrent's own name for the reason.
    pub fn native_name(self) -> &'static str {
        match self {
            CloseReason::None => "none",
            CloseReason::DuplicatePeerId => "duplicate_peer_id",
            CloseReason::TorrentRemoved => "torrent_removed",
            CloseReason::NoMemory => "no_memory",
            CloseReason::PortBlocked => "port_blocked",
            CloseReason::Blocked => "blocked",
            CloseReason::UploadToUpload => "upload_to_upload",
            CloseReason::NotInterestedUploadOnly => "not_interested_upload_only",
            CloseReason::Timeout => "timeout",
            CloseReason::TimedOutInterest => "timed_out_interest",
            CloseReason::TimedOutActivity => "timed_out_activity",
            CloseReason::TimedOutHandshake => "timed_out_handshake",
            CloseReason::TimedOutRequest => "timed_out_request",
            CloseReason::ProtocolBlocked => "protocol_blocked",
            CloseReason::PeerChurn => "peer_churn",
            CloseReason::TooManyConnections => "too_many_connections",
            CloseReason::TooManyFiles => "too_many_files",
            CloseReason::EncryptionError => "encryption_error",
            CloseReason::InvalidInfoHash => "invalid_info_hash",
            CloseReason::SelfConnection => "self_connection",
            CloseReason::InvalidMetadata => "invalid_metadata",
            CloseReason::MetadataTooBig => "metadata_too_big",
            CloseReason::MessageTooBig => "message_too_big",
            CloseReason::InvalidMessageId => "invalid_message_id",
            CloseReason::InvalidMessage => "invalid_message",
            CloseReason::InvalidPieceMessage => "invalid_piece_message",
            CloseReason::InvalidHaveMessage => "invalid_have_message",
            CloseReason::InvalidBitfieldMessage => "invalid_bitfield_message",
            CloseReason::InvalidChokeMessage => "invalid_choke_message",
            CloseReason::InvalidUnchokeMessage => "invalid_unchoke_message",
            CloseReason::InvalidInterestedMessage => "invalid_interested_message",
            CloseReason::InvalidNotInterestedMessage => "invalid_not_interested_message",
            CloseReason::InvalidRequestMessage => "invalid_request_message",
            CloseReason::InvalidRejectMessage => "invalid_reject_message",
            CloseReason::InvalidAllowFastMessage => "invalid_allow_fast_message",
            CloseReason::InvalidExtendedMessage => "invalid_extended_message",
            CloseReason::InvalidCancelMessage => "invalid_cancel_message",
            CloseReason::InvalidDhtPortMessage => "invalid_dht_port_message",
            CloseReason::InvalidSuggestMessage => "invalid_suggest_message",
            CloseReason::InvalidHaveAllMessage => "invalid_have_all_message",
            CloseReason::InvalidDontHaveMessage => "invalid_dont_have_message",
            CloseReason::InvalidHaveNoneMessage => "invalid_have_none_message",
            CloseReason::InvalidPexMessage => "invalid_pex_message",
            CloseReason::InvalidMetadataRequestMessage => "invalid_metadata_request_message",
            CloseReason::InvalidMetadataMessage => "invalid_metadata_message",
            CloseReason::InvalidMetadataOffset => "invalid_metadata_offset",
            CloseReason::RequestWhenChoked => "request_when_choked",
            CloseReason::CorruptPieces => "corrupt_pieces",
            CloseReason::PexMessageTooBig => "pex_message_too_big",
            CloseReason::PexTooFrequent => "pex_too_frequent",
            CloseReason::Unknown => "unknown",
        }
    }
}

/// The kind of proxy a session uses (jlibtorrent `ProxyType`, libtorrent's `settings_pack::proxy_type_t`).
///
/// ```
/// use rlibtorrent::enums::ProxyType;
///
/// assert_eq!(ProxyType::Socks5Pw.value(), 3);
/// assert!(ProxyType::HttpPw.needs_authentication());
/// assert_eq!(ProxyType::from_value(2), Some(ProxyType::Socks5));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProxyType {
    /// No proxy.
    None = 0,
    /// A SOCKS4 proxy (no authentication).
    Socks4 = 1,
    /// A SOCKS5 proxy without authentication.
    Socks5 = 2,
    /// A SOCKS5 proxy with a user name and password.
    Socks5Pw = 3,
    /// An HTTP proxy without authentication.
    Http = 4,
    /// An HTTP proxy with a user name and password.
    HttpPw = 5,
}

impl ProxyType {
    /// The value of the `proxy_type` setting.
    pub const fn value(self) -> i32 {
        self as i32
    }

    /// True for the types that need a user name and password.
    pub const fn needs_authentication(self) -> bool {
        matches!(self, ProxyType::Socks5Pw | ProxyType::HttpPw)
    }

    /// The type with this setting value, `None` for a value libtorrent does not define for this enum.
    pub const fn from_value(value: i32) -> Option<Self> {
        match value {
            0 => Some(ProxyType::None),
            1 => Some(ProxyType::Socks4),
            2 => Some(ProxyType::Socks5),
            3 => Some(ProxyType::Socks5Pw),
            4 => Some(ProxyType::Http),
            5 => Some(ProxyType::HttpPw),
            _ => None,
        }
    }
}
