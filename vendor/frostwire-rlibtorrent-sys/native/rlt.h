/*
 * rlt: the C ABI shim between rlibtorrent and libtorrent.
 *
 * MIT, Copyright FrostWire, LLC. libtorrent itself is BSD-3-Clause (see vendor/libtorrent/LICENSE).
 *
 * Conventions
 *  - Opaque heap handles, created by rlt_*_new / returned by rlt_*, released by the matching rlt_*_free.
 *  - Functions returning int return 0 on success and -1 on failure; rlt_last_error() then holds the message
 *    of the calling thread. No C++ exception ever crosses this boundary.
 *  - Strings are NUL terminated UTF-8 unless a length is passed. Buffers returned as rlt_bytes or char*
 *    are malloc'd by the shim and released with rlt_bytes_free / rlt_string_free.
 *  - Everything in rlt_alert and rlt_torrent_status that is a pointer stays valid until the owning
 *    rlt_alerts batch (or the status, for rlt_torrent_status_clear) is released.
 */
#ifndef RLT_H
#define RLT_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* ---- errors, memory, version ------------------------------------------------------------------- */

/** Message of the last failed call on this thread (empty when none). Valid until the next call. */
const char* rlt_last_error(void);
/** libtorrent version string, e.g. "2.1.2.0". Static. */
const char* rlt_libtorrent_version(void);

typedef struct rlt_bytes {
    uint8_t* data;
    size_t len;
} rlt_bytes;

void rlt_bytes_free(rlt_bytes b);
void rlt_string_free(char* s);

/** 20 bytes for v1, 32 for v2; has_v1/has_v2 say which are set. */
typedef struct rlt_info_hash {
    uint8_t v1[20];
    uint8_t v2[32];
    int32_t has_v1;
    int32_t has_v2;
} rlt_info_hash;

/* ---- settings_pack ----------------------------------------------------------------------------- */

typedef struct rlt_settings rlt_settings;

enum { RLT_SETTING_STRING = 0, RLT_SETTING_INT = 1, RLT_SETTING_BOOL = 2 };

/** Preset: 0 default, 1 min_memory_usage, 2 high_performance_seed. */
rlt_settings* rlt_settings_new(int preset);
rlt_settings* rlt_settings_clone(const rlt_settings* s);
void rlt_settings_free(rlt_settings* s);

/** RLT_SETTING_* of a setting name, or -1 when libtorrent has no such setting. */
int rlt_setting_kind(const char* name);
/** Name of the i-th setting of a kind, or NULL past the end. Static. */
const char* rlt_setting_name_at(int kind, int index);
int rlt_setting_count(int kind);

int rlt_settings_set_str(rlt_settings* s, const char* name, const char* value);
int rlt_settings_set_int(rlt_settings* s, const char* name, int64_t value);
int rlt_settings_set_bool(rlt_settings* s, const char* name, int value);
/** 1 when the pack holds a value for this setting, 0 when not, -1 for an unknown name. */
int rlt_settings_has(const rlt_settings* s, const char* name);
/** The value as a malloc'd string (rlt_string_free), NULL for an unknown name. */
char* rlt_settings_get_str(const rlt_settings* s, const char* name);
int rlt_settings_get_int(const rlt_settings* s, const char* name, int64_t* out);
int rlt_settings_get_bool(const rlt_settings* s, const char* name, int* out);

/* ---- torrent_info ------------------------------------------------------------------------------ */

typedef struct rlt_tinfo rlt_tinfo; /* shared_ptr<const torrent_info> */

rlt_tinfo* rlt_tinfo_from_buffer(const uint8_t* data, size_t len);
rlt_tinfo* rlt_tinfo_from_file(const char* path);
/** Like rlt_tinfo_from_file with libtorrent's load_torrent_limits (the six int limits, in header order). */
rlt_tinfo* rlt_tinfo_from_file_limits(const char* path, int32_t max_buffer_size, int32_t max_pieces,
                                      int32_t max_decode_depth, int32_t max_decode_tokens,
                                      int32_t max_duplicate_filenames, int32_t max_directory_depth);
/** Like rlt_tinfo_from_buffer with libtorrent's load_torrent_limits (the six int limits, in header order).
 *  max_buffer_size only applies to files in libtorrent. */
rlt_tinfo* rlt_tinfo_from_buffer_limits(const uint8_t* data, size_t len, int32_t max_buffer_size, int32_t max_pieces,
                                        int32_t max_decode_depth, int32_t max_decode_tokens,
                                        int32_t max_duplicate_filenames, int32_t max_directory_depth);
rlt_tinfo* rlt_tinfo_clone(const rlt_tinfo* t);
void rlt_tinfo_free(rlt_tinfo* t);

char* rlt_tinfo_name(const rlt_tinfo* t);
char* rlt_tinfo_comment(const rlt_tinfo* t);
char* rlt_tinfo_creator(const rlt_tinfo* t);
int64_t rlt_tinfo_creation_date(const rlt_tinfo* t);
int64_t rlt_tinfo_total_size(const rlt_tinfo* t);
int32_t rlt_tinfo_piece_length(const rlt_tinfo* t);
int32_t rlt_tinfo_num_pieces(const rlt_tinfo* t);
int32_t rlt_tinfo_num_files(const rlt_tinfo* t);
int32_t rlt_tinfo_is_private(const rlt_tinfo* t);
int32_t rlt_tinfo_is_i2p(const rlt_tinfo* t);
rlt_info_hash rlt_tinfo_info_hash(const rlt_tinfo* t);
rlt_bytes rlt_tinfo_metadata(const rlt_tinfo* t);
rlt_bytes rlt_tinfo_hash_for_piece(const rlt_tinfo* t, int32_t piece);
int32_t rlt_tinfo_piece_size(const rlt_tinfo* t, int32_t piece);
char* rlt_tinfo_file_path(const rlt_tinfo* t, int32_t file);
char* rlt_tinfo_file_name(const rlt_tinfo* t, int32_t file);
int64_t rlt_tinfo_file_size(const rlt_tinfo* t, int32_t file);
int64_t rlt_tinfo_file_offset(const rlt_tinfo* t, int32_t file);
int32_t rlt_tinfo_file_flags(const rlt_tinfo* t, int32_t file);
int32_t rlt_tinfo_num_trackers(const rlt_tinfo* t);
char* rlt_tinfo_tracker_url(const rlt_tinfo* t, int32_t i);
int32_t rlt_tinfo_tracker_tier(const rlt_tinfo* t, int32_t i);
int32_t rlt_tinfo_num_web_seeds(const rlt_tinfo* t);
char* rlt_tinfo_web_seed_url(const rlt_tinfo* t, int32_t i);
int32_t rlt_tinfo_num_collections(const rlt_tinfo* t);
char* rlt_tinfo_collection(const rlt_tinfo* t, int32_t i);
int32_t rlt_tinfo_num_similar_torrents(const rlt_tinfo* t);
/** Writes the i-th similar torrent's 20 byte info hash into out20; returns -1 when i is out of range. */
int rlt_tinfo_similar_torrent(const rlt_tinfo* t, int32_t i, uint8_t* out20);
int32_t rlt_tinfo_num_nodes(const rlt_tinfo* t);
char* rlt_tinfo_node_host(const rlt_tinfo* t, int32_t i);
int32_t rlt_tinfo_node_port(const rlt_tinfo* t, int32_t i);

/* ---- add_torrent_params ------------------------------------------------------------------------ */

typedef struct rlt_atp rlt_atp;

rlt_atp* rlt_atp_new(void);
rlt_atp* rlt_atp_clone(const rlt_atp* a);
void rlt_atp_free(rlt_atp* a);

rlt_atp* rlt_atp_load_file(const char* path);
rlt_atp* rlt_atp_load_buffer(const uint8_t* data, size_t len);
rlt_atp* rlt_atp_parse_magnet(const char* uri);
rlt_atp* rlt_atp_read_resume(const uint8_t* data, size_t len);
rlt_bytes rlt_atp_write_resume(const rlt_atp* a);

void rlt_atp_set_save_path(rlt_atp* a, const char* path);
char* rlt_atp_save_path(const rlt_atp* a);
void rlt_atp_set_name(rlt_atp* a, const char* name);
char* rlt_atp_name(const rlt_atp* a);
void rlt_atp_set_flags(rlt_atp* a, uint64_t flags);
uint64_t rlt_atp_flags(const rlt_atp* a);
void rlt_atp_set_info_hash(rlt_atp* a, const rlt_info_hash* h);
rlt_info_hash rlt_atp_info_hash(const rlt_atp* a);
void rlt_atp_set_tinfo(rlt_atp* a, const rlt_tinfo* t);
rlt_tinfo* rlt_atp_tinfo(const rlt_atp* a); /* NULL when no metadata */
void rlt_atp_add_tracker(rlt_atp* a, const char* url, int32_t tier);
int32_t rlt_atp_num_trackers(const rlt_atp* a);
char* rlt_atp_tracker_url(const rlt_atp* a, int32_t i);
int32_t rlt_atp_tracker_tier(const rlt_atp* a, int32_t i);
void rlt_atp_add_url_seed(rlt_atp* a, const char* url);
int32_t rlt_atp_num_url_seeds(const rlt_atp* a);
char* rlt_atp_url_seed(const rlt_atp* a, int32_t i);
void rlt_atp_add_peer(rlt_atp* a, const char* host, int32_t port);
/** Adds a peer that must never be connected to; 0 on success, -1 (rlt_last_error) for a bad address. */
int rlt_atp_add_banned_peer(rlt_atp* a, const char* host, int32_t port);
size_t rlt_atp_num_banned_peers(const rlt_atp* a);
/** Address of the i-th banned peer (malloc'd, rlt_string_free) and its port in *port; NULL past the end. */
char* rlt_atp_banned_peer(const rlt_atp* a, size_t i, int32_t* port);
/** Number of files that have a verified-leaf-hashes bitfield (v2 resume data); 0 when none. */
size_t rlt_atp_num_verified_leaf_files(const rlt_atp* a);
/** Writes the bits (one byte, 0 or 1, per leaf) of a file's bitfield into out (up to cap); returns the bit count. */
size_t rlt_atp_verified_leaf_hashes(const rlt_atp* a, size_t file, uint8_t* out, size_t cap);
void rlt_atp_set_limits(rlt_atp* a, int32_t upload, int32_t download, int32_t max_conn, int32_t max_uploads);
void rlt_atp_set_file_priorities(rlt_atp* a, const uint8_t* prios, size_t n);
int64_t rlt_atp_total_downloaded(const rlt_atp* a);
int64_t rlt_atp_total_uploaded(const rlt_atp* a);

/* ---- torrent_status ---------------------------------------------------------------------------- */

typedef struct rlt_torrent rlt_torrent;

typedef struct rlt_torrent_status {
    const rlt_torrent* handle; /* borrowed from the owning batch; NULL for rlt_torrent_status_get */
    int32_t state;
    uint64_t flags;
    float progress;
    int32_t progress_ppm;
    int32_t error_code;
    int32_t queue_position;
    int64_t total_download, total_upload, total_payload_download, total_payload_upload;
    int64_t total_failed_bytes, total_redundant_bytes, total_done, total, total_wanted_done, total_wanted;
    int64_t all_time_upload, all_time_download;
    int64_t added_time, completed_time, last_seen_complete;
    int32_t storage_mode;
    int32_t download_rate, upload_rate, download_payload_rate, upload_payload_rate;
    int32_t num_seeds, num_peers, num_complete, num_incomplete, list_seeds, list_peers, connect_candidates;
    int32_t num_pieces, distributed_full_copies, distributed_fraction;
    float distributed_copies;
    int32_t block_size, num_uploads, num_connections, uploads_limit, connections_limit;
    int32_t up_bandwidth_queue, down_bandwidth_queue, seed_rank;
    int32_t is_seeding, is_finished, has_metadata, has_incoming, moving_storage;
    int64_t last_upload, last_download, active_duration, finished_duration, seeding_duration; /* seconds */
    int64_t next_announce; /* seconds */
    rlt_info_hash info_hash;
    char* name;
    char* save_path;
    char* error;
    char* current_tracker;
    int32_t announcing_to_trackers, announcing_to_lsd, announcing_to_dht;
    uint8_t* pieces; /* one byte (0/1) per piece when requested with query_pieces, else NULL */
    size_t n_pieces;
    uint8_t* verified_pieces; /* likewise for query_verified_pieces */
    size_t n_verified_pieces;
} rlt_torrent_status;

void rlt_torrent_status_clear(rlt_torrent_status* s);

/* ---- alerts ------------------------------------------------------------------------------------ */

typedef struct rlt_peer_info {
    char* ip; /* host without port */
    int32_t port;
    char* client;
    uint32_t flags;
    uint32_t source;
    int32_t down_speed, up_speed, payload_down_speed, payload_up_speed;
    int64_t total_download, total_upload;
    float progress;
    int32_t connection_type;
    int32_t num_pieces;
    char* i2p_destination;
    uint8_t pid[20];
} rlt_peer_info;

/** A named value of an alert: kind 0 = integer (`i`), kind 1 = string (`s`). */
typedef struct rlt_field {
    const char* name;
    int32_t kind;
    int64_t i;
    const char* s;
} rlt_field;

/**
 * One alert. `type` is libtorrent's alert type id (alert::type()). Payload slots (s0..s2, i0..i4, bytes,
 * statuses, params, peers) are filled per alert kind by fill_alert() in rlt.cpp.
 */
typedef struct rlt_alert {
    int32_t type;
    uint32_t category;
    int64_t timestamp_ms; /* unix epoch */
    const rlt_torrent* torrent; /* borrowed; NULL for session alerts */
    const char* message;
    const char* what;
    const char* s0;
    const char* s1;
    const char* s2;
    int64_t i0, i1, i2, i3, i4;
    const uint8_t* bytes;
    size_t bytes_len;
    const rlt_torrent_status* statuses;
    size_t n_statuses;
    const struct rlt_atp* params; /* save_resume_data, add_torrent: borrowed, clone to keep */
    const rlt_peer_info* peers;
    size_t n_peers;
    const rlt_field* fields; /* every public member of the alert class, see tools/gen_alert_fields.py */
    size_t n_fields;
    const rlt_torrent* torrent2; /* second torrent of torrent_conflict_alert (conflicting_torrent), else NULL */
    const struct rlt_tinfo* tinfo; /* metadata of torrent_conflict_alert, else NULL; borrowed from the batch */
} rlt_alert;

typedef struct rlt_alerts rlt_alerts;

size_t rlt_alerts_len(const rlt_alerts* a);
const rlt_alert* rlt_alerts_at(const rlt_alerts* a, size_t i);
void rlt_alerts_free(rlt_alerts* a);
/** Name of an alert type id ("torrent_finished_alert") or "" if unknown. Static. */
const char* rlt_alert_type_name(int32_t type);
int32_t rlt_num_alert_types(void);

/* ---- torrent_handle ---------------------------------------------------------------------------- */

rlt_torrent* rlt_torrent_clone(const rlt_torrent* t);
void rlt_torrent_free(rlt_torrent* t);
int rlt_torrent_is_valid(const rlt_torrent* t);
int rlt_torrent_equals(const rlt_torrent* a, const rlt_torrent* b);
/** libtorrent's torrent_handle::id(): identifies the torrent inside its session, 0 for an invalid handle. */
uint32_t rlt_torrent_id(const rlt_torrent* t);
rlt_info_hash rlt_torrent_info_hash(const rlt_torrent* t);

int rlt_torrent_status_get(const rlt_torrent* t, uint32_t flags, rlt_torrent_status* out);
int rlt_torrent_pause(const rlt_torrent* t, uint8_t flags);
int rlt_torrent_resume(const rlt_torrent* t);
int rlt_torrent_force_recheck(const rlt_torrent* t);
int rlt_torrent_force_reannounce(const rlt_torrent* t, int32_t seconds, int32_t tracker_index, uint8_t flags);
int rlt_torrent_force_dht_announce(const rlt_torrent* t);
int rlt_torrent_save_resume_data(const rlt_torrent* t, uint8_t flags);
int rlt_torrent_need_save_resume_data(const rlt_torrent* t);
int rlt_torrent_set_flags(const rlt_torrent* t, uint64_t flags, uint64_t mask);
/* Episodist: download in order only first..=last (sequential download set too); the rest by priority. */
int rlt_torrent_set_sequential_range(const rlt_torrent* t, int32_t first, int32_t last);
int rlt_torrent_unset_flags(const rlt_torrent* t, uint64_t flags);
uint64_t rlt_torrent_flags(const rlt_torrent* t);
int rlt_torrent_set_upload_limit(const rlt_torrent* t, int32_t limit);
int rlt_torrent_set_download_limit(const rlt_torrent* t, int32_t limit);
int32_t rlt_torrent_upload_limit(const rlt_torrent* t);
int32_t rlt_torrent_download_limit(const rlt_torrent* t);
int rlt_torrent_set_max_connections(const rlt_torrent* t, int32_t n);
int rlt_torrent_set_max_uploads(const rlt_torrent* t, int32_t n);
int32_t rlt_torrent_max_connections(const rlt_torrent* t);
int32_t rlt_torrent_max_uploads(const rlt_torrent* t);
rlt_tinfo* rlt_torrent_tinfo(const rlt_torrent* t); /* NULL when no metadata yet */
/** torrent_file_with_hashes(): a copy that also holds the v2 piece layers. NULL when no metadata yet. */
rlt_tinfo* rlt_torrent_tinfo_with_hashes(const rlt_torrent* t);
int rlt_torrent_connect_peer(const rlt_torrent* t, const char* host, int32_t port, uint8_t flags, uint8_t source);
int rlt_torrent_add_tracker(const rlt_torrent* t, const char* url, int32_t tier);
int rlt_torrent_replace_trackers(const rlt_torrent* t, const char* const* urls, const int32_t* tiers, size_t n);
int32_t rlt_torrent_num_trackers(const rlt_torrent* t);
char* rlt_torrent_tracker_url(const rlt_torrent* t, int32_t i);
int32_t rlt_torrent_tracker_tier(const rlt_torrent* t, int32_t i);
int rlt_torrent_add_url_seed(const rlt_torrent* t, const char* url);
int rlt_torrent_remove_url_seed(const rlt_torrent* t, const char* url);
int rlt_torrent_prioritize_files(const rlt_torrent* t, const uint8_t* prios, size_t n);
rlt_bytes rlt_torrent_file_priorities(const rlt_torrent* t);
int rlt_torrent_set_piece_priority(const rlt_torrent* t, int32_t piece, uint8_t prio);
int rlt_torrent_piece_priority(const rlt_torrent* t, int32_t piece);
int rlt_torrent_have_piece(const rlt_torrent* t, int32_t piece);
int rlt_torrent_move_storage(const rlt_torrent* t, const char* path, uint8_t flags);
int rlt_torrent_rename_file(const rlt_torrent* t, int32_t file, const char* name);
int rlt_torrent_clear_error(const rlt_torrent* t);
int rlt_torrent_set_ssl_certificate(const rlt_torrent* t, const char* cert, const char* key, const char* dh,
                                    const char* passphrase);
int rlt_torrent_queue_position(const rlt_torrent* t);
int rlt_torrent_queue_up(const rlt_torrent* t);
int rlt_torrent_queue_down(const rlt_torrent* t);
int rlt_torrent_queue_top(const rlt_torrent* t);
int rlt_torrent_queue_bottom(const rlt_torrent* t);
int rlt_torrent_set_queue_position(const rlt_torrent* t, int32_t pos);
int rlt_torrent_read_piece(const rlt_torrent* t, int32_t piece);
int rlt_torrent_add_piece(const rlt_torrent* t, int32_t piece, const uint8_t* data, size_t len, uint32_t flags);
int rlt_torrent_scrape_tracker(const rlt_torrent* t, int32_t tracker_index);
int rlt_torrent_flush_cache(const rlt_torrent* t);
int rlt_torrent_post_status(const rlt_torrent* t, uint32_t flags);
int rlt_torrent_post_peer_info(const rlt_torrent* t);
int rlt_torrent_post_file_progress(const rlt_torrent* t, uint8_t flags);
int rlt_torrent_post_piece_availability(const rlt_torrent* t);
int rlt_torrent_post_download_queue(const rlt_torrent* t);
int rlt_torrent_post_trackers(const rlt_torrent* t);
int rlt_torrent_post_file_priorities(const rlt_torrent* t);
int rlt_torrent_post_file_status(const rlt_torrent* t);
/** Per-file bytes done; returns the number of files and a malloc'd int64 array (free with rlt_string_free). */
size_t rlt_torrent_file_progress(const rlt_torrent* t, uint8_t flags, int64_t** out_values);

/* ---- session ----------------------------------------------------------------------------------- */

typedef struct rlt_session rlt_session;

rlt_session* rlt_session_new(const rlt_settings* s);
/** Restore a session from the bytes of rlt_session_save_state; `s` (may be NULL) overrides the settings. */
rlt_session* rlt_session_new_from_state(const uint8_t* state, size_t len, const rlt_settings* s);
void rlt_session_free(rlt_session* s);

int rlt_session_apply_settings(rlt_session* s, const rlt_settings* pack);
rlt_settings* rlt_session_get_settings(const rlt_session* s);
rlt_torrent* rlt_session_add_torrent(rlt_session* s, const rlt_atp* params);
int rlt_session_async_add_torrent(rlt_session* s, const rlt_atp* params);
int rlt_session_remove_torrent(rlt_session* s, const rlt_torrent* t, uint8_t flags);
rlt_torrent* rlt_session_find_torrent(const rlt_session* s, const rlt_info_hash* h);
/** Handles of all torrents; the array and each element are owned by the caller (rlt_torrent_array_free). */
size_t rlt_session_torrents(const rlt_session* s, rlt_torrent*** out);
void rlt_torrent_array_free(rlt_torrent** arr, size_t n);

int rlt_session_pause(rlt_session* s);
int rlt_session_resume(rlt_session* s);
int rlt_session_is_paused(const rlt_session* s);
int rlt_session_is_dht_running(const rlt_session* s);
int32_t rlt_session_listen_port(const rlt_session* s);
int32_t rlt_session_ssl_listen_port(const rlt_session* s);

/** Waits up to timeout_ms for alerts; returns 1 when some are pending. */
int rlt_session_wait_for_alert(rlt_session* s, int32_t timeout_ms);
rlt_alerts* rlt_session_pop_alerts(rlt_session* s);
int rlt_session_post_torrent_updates(rlt_session* s, uint32_t flags);
int rlt_session_post_session_stats(rlt_session* s);
int rlt_session_post_dht_stats(rlt_session* s);
rlt_bytes rlt_session_save_state(const rlt_session* s, uint32_t flags);

/* ---- create_torrent ---------------------------------------------------------------------------- */

typedef struct rlt_ct rlt_ct;

/** Starts a torrent builder for a file or directory (create_flags_t in flags). NULL on failure. */
rlt_ct* rlt_ct_new(const char* path, int32_t piece_size, uint32_t flags);
void rlt_ct_free(rlt_ct* c);
void rlt_ct_add_tracker(rlt_ct* c, const char* url, int32_t tier);
void rlt_ct_add_url_seed(rlt_ct* c, const char* url);
void rlt_ct_add_node(rlt_ct* c, const char* host, int32_t port);
void rlt_ct_add_collection(rlt_ct* c, const char* name);
void rlt_ct_add_similar_torrent(rlt_ct* c, const uint8_t* hash20);
void rlt_ct_set_comment(rlt_ct* c, const char* s);
void rlt_ct_set_creator(rlt_ct* c, const char* s);
void rlt_ct_set_private(rlt_ct* c, int32_t is_private);
void rlt_ct_set_creation_date(rlt_ct* c, int64_t unix_time);
typedef void (*rlt_progress_fn)(int32_t piece, int32_t num_pieces, void* user);
/** Hashes the content (calling progress after each piece when given) and returns the bencoded torrent. */
rlt_bytes rlt_ct_generate(rlt_ct* c, rlt_progress_fn progress, void* user);

/* ---- DHT, IP filter, port mapping, stats, ed25519, misc --------------------------------------- */

int rlt_session_add_dht_node(rlt_session* s, const char* host, int32_t port);
int rlt_session_dht_get_peers(rlt_session* s, const uint8_t* hash20);
int rlt_session_dht_announce(rlt_session* s, const uint8_t* hash20, int32_t port, uint8_t flags);
int rlt_session_dht_live_nodes(rlt_session* s, const uint8_t* node_id20);
int rlt_session_dht_sample_infohashes(rlt_session* s, const char* host, int32_t port, const uint8_t* target20);
/** Sends a bencoded dictionary as a DHT direct request. */
int rlt_session_dht_direct_request(rlt_session* s, const char* host, int32_t port, const uint8_t* bencoded, size_t len);
/** Stores a bencoded value as an immutable item; returns its 20 byte target hash (empty on failure). */
rlt_bytes rlt_session_dht_put_immutable(rlt_session* s, const uint8_t* bencoded, size_t len);
int rlt_session_dht_get_immutable(rlt_session* s, const uint8_t* hash20);
/** Stores a bencoded value as a signed mutable item (BEP 44) under pub32 and salt, with sequence number seq. */
int rlt_session_dht_put_mutable(rlt_session* s, const uint8_t* pub32, const uint8_t* secret64, const uint8_t* salt,
                                size_t salt_len, int64_t seq, const uint8_t* bencoded, size_t len);
int rlt_session_dht_get_mutable(rlt_session* s, const uint8_t* pub32, const uint8_t* salt, size_t salt_len);

typedef struct rlt_ip_filter rlt_ip_filter;

rlt_ip_filter* rlt_ip_filter_new(void);
rlt_ip_filter* rlt_ip_filter_clone(const rlt_ip_filter* f);
void rlt_ip_filter_free(rlt_ip_filter* f);
/** Adds a range with access flags (1 blocks); 0 on success, -1 for a bad address or ends of different IP versions. */
int rlt_ip_filter_add_rule(rlt_ip_filter* f, const char* first, const char* last, uint32_t flags);
/** The access flags of an address, -1 for a bad address. */
int rlt_ip_filter_access(const rlt_ip_filter* f, const char* addr);
int rlt_ip_filter_is_empty(const rlt_ip_filter* f);
/** Installs a copy of the filter on the session (replacing the session's rules). */
int rlt_session_set_ip_filter(rlt_session* s, const rlt_ip_filter* f);
/** A copy of the session's current filter. */
rlt_ip_filter* rlt_session_get_ip_filter(const rlt_session* s);

int rlt_session_ip_filter_add(rlt_session* s, const char* first, const char* last, uint32_t flags);
int rlt_session_ip_filter_clear(rlt_session* s);
/** Access flags (1 = blocked) the filter assigns to an address, -1 on a bad address. */
int rlt_session_ip_filter_access(const rlt_session* s, const char* addr);
int rlt_session_port_filter_add(rlt_session* s, int32_t first, int32_t last, uint32_t flags);
int rlt_session_port_filter_clear(rlt_session* s);

/** protocol: 0 none, 1 tcp, 2 udp. Writes up to cap mapping handles into out; returns how many exist. */
int rlt_session_add_port_mapping(rlt_session* s, int32_t protocol, int32_t external_port, int32_t local_port,
                                 int32_t* out, size_t cap);
int rlt_session_delete_port_mapping(rlt_session* s, int32_t handle);
int rlt_session_reopen_network_sockets(rlt_session* s, uint8_t flags);
int rlt_session_is_listening(const rlt_session* s);

int32_t rlt_stats_metric_count(void);
const char* rlt_stats_metric_name(int32_t i);
/** 0 counter, 1 gauge. */
int32_t rlt_stats_metric_type(int32_t i);
/** Index of the metric inside the counters array of a session_stats_alert. */
int32_t rlt_stats_metric_value_index(int32_t i);
int32_t rlt_stats_find_idx(const char* name);

/** Fills seed(32). */
void rlt_ed25519_create_seed(uint8_t* seed32);
void rlt_ed25519_create_keypair(const uint8_t* seed32, uint8_t* pub32, uint8_t* secret64);
void rlt_ed25519_sign(const uint8_t* msg, size_t len, const uint8_t* pub32, const uint8_t* secret64, uint8_t* sig64);
int rlt_ed25519_verify(const uint8_t* sig64, const uint8_t* msg, size_t len, const uint8_t* pub32);

int rlt_torrent_prioritize_pieces(const rlt_torrent* t, const uint8_t* prios, size_t n);
rlt_bytes rlt_torrent_piece_priorities(const rlt_torrent* t);
int rlt_torrent_file_priority(const rlt_torrent* t, int32_t file);
size_t rlt_torrent_num_url_seeds(const rlt_torrent* t);
char* rlt_torrent_url_seed(const rlt_torrent* t, size_t i);
/** Maps a torrent byte range to files: fills up to cap triples (file, offset, size); returns the count. */
size_t rlt_tinfo_map_block(const rlt_tinfo* t, int32_t piece, int64_t offset, int32_t size, int64_t* out, size_t cap);
/** Maps a file range to a piece range: out = (piece, start, length). */
int rlt_tinfo_map_file(const rlt_tinfo* t, int32_t file, int64_t offset, int32_t size, int32_t* out3);
int32_t rlt_tinfo_piece_size_for_req(const rlt_tinfo* t, int32_t piece);
void rlt_atp_add_dht_node(rlt_atp* a, const char* host, int32_t port);
size_t rlt_atp_num_dht_nodes(const rlt_atp* a);
char* rlt_atp_dht_node_host(const rlt_atp* a, size_t i);
int32_t rlt_atp_dht_node_port(const rlt_atp* a, size_t i);
void rlt_atp_set_tracker_id(rlt_atp* a, const char* id);
char* rlt_atp_tracker_id(const rlt_atp* a);
void rlt_atp_set_storage_mode(rlt_atp* a, int32_t mode);
int32_t rlt_atp_storage_mode(const rlt_atp* a);
int32_t rlt_atp_version(const rlt_atp* a);
void rlt_atp_set_piece_priorities(rlt_atp* a, const uint8_t* prios, size_t n);
void rlt_settings_clear(rlt_settings* s);
int rlt_settings_clear_name(rlt_settings* s, const char* name);
void rlt_ed25519_add_scalar_public(const uint8_t* pub32, const uint8_t* scalar32, uint8_t* out32);
void rlt_ed25519_add_scalar_secret(const uint8_t* secret64, const uint8_t* scalar32, uint8_t* out64);
void rlt_ed25519_key_exchange(const uint8_t* pub32, const uint8_t* secret64, uint8_t* out32);
int32_t rlt_boost_version_num(void);
int64_t rlt_openssl_version_num(void);
char* rlt_torrent_make_magnet(const rlt_torrent* t);
char* rlt_tinfo_make_magnet(const rlt_tinfo* t);
int rlt_torrent_set_piece_deadline(const rlt_torrent* t, int32_t piece, int32_t deadline_ms, uint8_t flags);
int rlt_torrent_reset_piece_deadline(const rlt_torrent* t, int32_t piece);
int rlt_torrent_clear_piece_deadlines(const rlt_torrent* t);
/** Connects to an I2P peer identified by the 32 byte SHA-256 hash of its destination. */
int rlt_torrent_connect_peer_i2p(const rlt_torrent* t, const uint8_t* dest_hash32, uint8_t source);

/* ---- peer classes (bandwidth groups) ----------------------------------------------------------- */

typedef struct rlt_peer_class_info {
    int32_t ignore_unchoke_slots;
    int32_t connection_limit_factor;
    char* label; /* released by rlt_peer_class_info_clear */
    int32_t upload_limit, download_limit, upload_priority, download_priority;
} rlt_peer_class_info;

int32_t rlt_session_create_peer_class(rlt_session* s, const char* name); /* -1 on failure */
int rlt_session_delete_peer_class(rlt_session* s, int32_t id);
int rlt_session_get_peer_class(const rlt_session* s, int32_t id, rlt_peer_class_info* out);
int rlt_session_set_peer_class(rlt_session* s, int32_t id, const rlt_peer_class_info* info);
void rlt_peer_class_info_clear(rlt_peer_class_info* i);
/** Assigns the peer classes in `class_mask` (bit n = class n) to peers whose address is in first..=last. */
int rlt_session_peer_class_filter_add(rlt_session* s, const char* first, const char* last, uint32_t class_mask);
int rlt_session_peer_class_filter_clear(rlt_session* s);
/** socket kind: 0 tcp, 1 tcp_ssl, 2 utp, 3 utp_ssl, 4 i2p, 5 rtc. */
int rlt_session_peer_class_type_add(rlt_session* s, int32_t socket_kind, int32_t class_id);
int rlt_session_peer_class_type_remove(rlt_session* s, int32_t socket_kind, int32_t class_id);

/* ---- tracker details, disk io, build info ----------------------------------------------------- */

typedef struct rlt_tracker_ih {
    int32_t fails, updating, is_working;
    char* message;
    int32_t last_error;
    int32_t scrape_complete, scrape_incomplete, scrape_downloaded;
    int64_t next_announce, min_announce; /* seconds from now, negative when unset */
} rlt_tracker_ih;

typedef struct rlt_tracker_endpoint {
    char* local_ip;
    int32_t local_port;
    int32_t enabled;
    rlt_tracker_ih ih[2]; /* [0] v1, [1] v2 */
} rlt_tracker_endpoint;

typedef struct rlt_tracker_info {
    char* url;
    char* tracker_id;
    int32_t tier, fail_limit, source, verified;
    rlt_tracker_endpoint* endpoints;
    size_t n_endpoints;
} rlt_tracker_info;

/** Full announce_entry of tracker i; release with rlt_tracker_info_clear. */
int rlt_torrent_tracker_info(const rlt_torrent* t, int32_t i, rlt_tracker_info* out);
void rlt_tracker_info_clear(rlt_tracker_info* t);

/** disk_io: 0 default, 1 posix, 2 pread, 3 mmap, 4 disabled. */
/** Like rlt_session_new with a disk I/O backend (0 default, 1 posix, 2 pread, 3 mmap, 4 disabled) and session_flags_t. */
rlt_session* rlt_session_new_ex(const rlt_settings* s, int32_t disk_io, uint32_t flags);

/* ---- network enumeration (libtorrent's enum_net, no session needed) ---------------------------------- */

/**
 * The local interfaces as text, one per line, tab separated: address, netmask, name, friendly name, description,
 * preferred (1 or 0). Empty on failure (rlt_last_error), which is also what a machine without interfaces yields.
 */
rlt_bytes rlt_enum_interfaces(void);
/** The routing table as text, one route per line, tab separated: destination, netmask, gateway, source hint, name, mtu. */
rlt_bytes rlt_enum_routes(void);
/**
 * The gateway of an interface (one line in the rlt_enum_interfaces format) given routes (lines in the
 * rlt_enum_routes format), as an address string malloc'd (rlt_string_free); NULL when there is none.
 */
char* rlt_get_gateway(const char* interface_line, const char* routes_text);

int32_t rlt_libtorrent_version_num(void);
const char* rlt_libtorrent_revision(void);
const char* rlt_boost_version(void);
const char* rlt_openssl_version(void);

#ifdef __cplusplus
}
#endif

#endif
