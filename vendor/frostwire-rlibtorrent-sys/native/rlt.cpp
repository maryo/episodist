// rlt: the C ABI shim between rlibtorrent and libtorrent. See rlt.h for the conventions.
// MIT, Copyright FrostWire, LLC. libtorrent itself is BSD-3-Clause (vendor/libtorrent/LICENSE).

#include "rlt.h"

#include <boost/version.hpp>
#include <openssl/opensslv.h>
#include <chrono>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <memory>
#include <mutex>
#include <string>
#include <type_traits>
#include <vector>

#include "libtorrent/add_torrent_params.hpp"
#include "libtorrent/alert_types.hpp"
#include "libtorrent/bdecode.hpp"
#include "libtorrent/create_torrent.hpp"
#include "libtorrent/disabled_disk_io.hpp"
#include "libtorrent/mmap_disk_io.hpp"
#include "libtorrent/posix_disk_io.hpp"
#include "libtorrent/pread_disk_io.hpp"
#include "libtorrent/announce_entry.hpp"
#include "libtorrent/aux_/enum_net.hpp"
#include <boost/asio/io_context.hpp>
#include <sstream>
#include "libtorrent/error_code.hpp"
#include "libtorrent/entry.hpp"
#include "libtorrent/ip_filter.hpp"
#include "libtorrent/kademlia/ed25519.hpp"
#include "libtorrent/kademlia/item.hpp"
#include "libtorrent/kademlia/types.hpp"
#include "libtorrent/portmap.hpp"
#include "libtorrent/peer_class.hpp"
#include "libtorrent/peer_class_type_filter.hpp"
#include "libtorrent/session_stats.hpp"
#include "libtorrent/hex.hpp"
#include "libtorrent/load_torrent.hpp"
#include "libtorrent/magnet_uri.hpp"
#include "libtorrent/read_resume_data.hpp"
#include "libtorrent/session.hpp"
#include "libtorrent/session_params.hpp"
#include "libtorrent/settings_pack.hpp"
#include "libtorrent/torrent_flags.hpp"
#include "libtorrent/torrent_handle.hpp"
#include "libtorrent/torrent_info.hpp"
#include "libtorrent/torrent_status.hpp"
#include "libtorrent/version.hpp"
#include "libtorrent/write_resume_data.hpp"

namespace lt = libtorrent;

// ------------------------------------------------------------------------------------------------
// Opaque handle definitions and helpers
// ------------------------------------------------------------------------------------------------

struct rlt_settings { lt::settings_pack p; };
// libtorrent 2.1 (ABI 4) keeps the .torrent fields that are not part of the info dictionary (trackers,
// comment, creator, creation date, DHT nodes, web seeds) on add_torrent_params, not on torrent_info.
// rlt_tinfo carries both: `meta` is empty when the torrent_info came from a live torrent handle.
struct rlt_tinfo { std::shared_ptr<lt::torrent_info const> ti; lt::add_torrent_params meta; };
struct rlt_atp { lt::add_torrent_params p; };
struct rlt_torrent { lt::torrent_handle h; };
struct rlt_session {
    lt::session s;
    std::mutex mtx; // serialises read-modify-write of the filters below
    lt::ip_filter ip_filter;
    lt::port_filter port_filter;
    lt::ip_filter peer_class_filter;
    lt::peer_class_type_filter peer_class_type_filter;
    explicit rlt_session(lt::session&& x) : s(std::move(x)) {}
};

namespace {

thread_local std::string g_last_error;

void set_error(std::string msg) { g_last_error = std::move(msg); }

#define RLT_TRY try {
#define RLT_CATCH(fail_value)                                                    \
    }                                                                            \
    catch (std::exception const& e) { set_error(e.what()); return fail_value; } \
    catch (...) { set_error("unknown C++ exception"); return fail_value; }

#define RLT_VOID_CALL(expr) RLT_TRY expr; return 0; RLT_CATCH(-1)

char* dup_str(std::string const& s)
{
    char* out = static_cast<char*>(std::malloc(s.size() + 1));
    if (out == nullptr) return nullptr;
    std::memcpy(out, s.data(), s.size());
    out[s.size()] = '\0';
    return out;
}

rlt_bytes make_bytes(void const* data, size_t len)
{
    rlt_bytes b{nullptr, 0};
    if (len == 0) return b;
    b.data = static_cast<uint8_t*>(std::malloc(len));
    if (b.data == nullptr) return b;
    std::memcpy(b.data, data, len);
    b.len = len;
    return b;
}

rlt_bytes make_bytes(std::vector<char> const& v) { return make_bytes(v.data(), v.size()); }

rlt_info_hash to_info_hash(lt::info_hash_t const& ih)
{
    rlt_info_hash out;
    std::memset(&out, 0, sizeof(out));
    if (ih.has_v1()) {
        out.has_v1 = 1;
        std::memcpy(out.v1, ih.v1.data(), 20);
    }
    if (ih.has_v2()) {
        out.has_v2 = 1;
        std::memcpy(out.v2, ih.v2.data(), 32);
    }
    return out;
}

lt::info_hash_t from_info_hash(rlt_info_hash const& h)
{
    lt::sha1_hash v1;
    lt::sha256_hash v2;
    if (h.has_v1) std::memcpy(v1.data(), h.v1, 20);
    if (h.has_v2) std::memcpy(v2.data(), h.v2, 32);
    if (h.has_v1 && h.has_v2) return lt::info_hash_t(v1, v2);
    if (h.has_v2) return lt::info_hash_t(v2);
    return lt::info_hash_t(v1);
}

int64_t unix_ms_from(lt::time_point t)
{
    auto const age = lt::clock_type::now() - t;
    auto const now = std::chrono::system_clock::now() - age;
    return std::chrono::duration_cast<std::chrono::milliseconds>(now.time_since_epoch()).count();
}

// Seconds since a steady-clock instant; -1 when the instant was never set.
int64_t seconds_since(lt::time_point t)
{
    if (t.time_since_epoch().count() == 0) return -1;
    return std::chrono::duration_cast<std::chrono::seconds>(lt::clock_type::now() - t).count();
}

template <class D>
int64_t to_secs(D d) { return std::chrono::duration_cast<std::chrono::seconds>(d).count(); }

lt::sha1_hash hash20(const uint8_t* p)
{
    lt::sha1_hash h;
    std::memcpy(h.data(), p, 20);
    return h;
}

lt::tcp::endpoint make_endpoint(char const* host, int32_t port)
{
    lt::error_code ec;
    auto addr = lt::make_address(host, ec);
    if (ec) throw std::runtime_error("invalid IP address: " + std::string(host));
    return lt::tcp::endpoint(addr, static_cast<std::uint16_t>(port));
}

} // namespace

// libtorrent 2.1 removed torrent_file_with_hashes() (ABI < 4). This builds the same thing from the handle, like
// jlibtorrent's torrent_file_with_hashes_ex: the info dictionary, the v2 piece layers the torrent has, its trackers
// and web seeds, loaded back through load_torrent_buffer().
namespace {
lt::add_torrent_params torrent_file_with_hashes_ex(lt::torrent_handle const& th, lt::error_code& ec)
{
    std::shared_ptr<lt::torrent_info const> ti = th.torrent_file();
    if (!ti || !ti->is_valid()) {
        ec = lt::errors::torrent_missing_info;
        return {};
    }

    lt::entry e;
    auto const info = ti->info_section();
    e["info"].preformatted().assign(info.data(), info.data() + info.size());

    std::vector<lt::announce_entry> const trackers = th.trackers();
    if (!trackers.empty()) {
        e["announce"] = trackers.front().url;
        lt::entry::list_type& tiers = e["announce-list"].list();
        int tier = -1;
        for (auto const& t : trackers) {
            if (tiers.empty() || t.tier != tier) {
                tiers.emplace_back(lt::entry::list_type());
                tier = t.tier;
            }
            tiers.back().list().emplace_back(t.url);
        }
    }

    std::set<std::string> const url_seeds = th.url_seeds();
    if (!url_seeds.empty()) {
        lt::entry::list_type& l = e["url-list"].list();
        for (auto const& u : url_seeds) l.emplace_back(u);
    }

    if (ti->v2()) {
        lt::file_storage const& fs = ti->layout();
        std::vector<std::vector<lt::sha256_hash>> const layers = th.piece_layers();
        lt::entry::dictionary_type& pl = e["piece layers"].dict();
        for (lt::file_index_t f : fs.file_range()) {
            int const i = static_cast<int>(f);
            if (fs.pad_file_at(f) || fs.file_size(f) <= fs.piece_length()) continue;
            if (i >= int(layers.size()) || int(layers[std::size_t(i)].size()) != fs.file_num_pieces(f)) continue;
            std::string& layer = pl[fs.root(f).to_string()].string();
            if (!layer.empty()) continue; // files with the same content share a root
            for (auto const& h : layers[std::size_t(i)]) layer += h.to_string();
        }
        if (pl.empty()) e.dict().erase("piece layers");
    }

    std::vector<char> buf;
    lt::bencode(std::back_inserter(buf), e);
    return lt::load_torrent_buffer(buf, ec, lt::load_torrent_limits{});
}
} // namespace

extern "C" {

// ------------------------------------------------------------------------------------------------
// Errors, memory, version
// ------------------------------------------------------------------------------------------------

const char* rlt_last_error(void) { return g_last_error.c_str(); }
const char* rlt_libtorrent_version(void) { return lt::version(); }
void rlt_bytes_free(rlt_bytes b) { std::free(b.data); }
void rlt_string_free(char* s) { std::free(s); }

// ------------------------------------------------------------------------------------------------
// settings_pack
// ------------------------------------------------------------------------------------------------

rlt_settings* rlt_settings_new(int preset)
{
    RLT_TRY
    switch (preset) {
        case 1: return new rlt_settings{lt::min_memory_usage()};
        case 2: return new rlt_settings{lt::high_performance_seed()};
        default: return new rlt_settings{lt::default_settings()};
    }
    RLT_CATCH(nullptr)
}

rlt_settings* rlt_settings_clone(const rlt_settings* s)
{
    RLT_TRY return new rlt_settings{s->p}; RLT_CATCH(nullptr)
}

void rlt_settings_free(rlt_settings* s) { delete s; }

int rlt_setting_kind(const char* name)
{
    int const idx = lt::setting_by_name(name);
    if (idx < 0) return -1;
    switch (idx & lt::settings_pack::type_mask) {
        case lt::settings_pack::string_type_base: return RLT_SETTING_STRING;
        case lt::settings_pack::int_type_base: return RLT_SETTING_INT;
        case lt::settings_pack::bool_type_base: return RLT_SETTING_BOOL;
    }
    return -1;
}

static int base_of(int kind)
{
    switch (kind) {
        case RLT_SETTING_STRING: return lt::settings_pack::string_type_base;
        case RLT_SETTING_INT: return lt::settings_pack::int_type_base;
        case RLT_SETTING_BOOL: return lt::settings_pack::bool_type_base;
    }
    return -1;
}

int rlt_setting_count(int kind)
{
    switch (kind) {
        case RLT_SETTING_STRING: return lt::settings_pack::num_string_settings;
        case RLT_SETTING_INT: return lt::settings_pack::num_int_settings;
        case RLT_SETTING_BOOL: return lt::settings_pack::num_bool_settings;
    }
    return 0;
}

const char* rlt_setting_name_at(int kind, int index)
{
    if (index < 0 || index >= rlt_setting_count(kind)) return nullptr;
    char const* n = lt::name_for_setting(base_of(kind) + index);
    return (n != nullptr && n[0] != '\0') ? n : nullptr;
}

static int checked_index(char const* name, int kind)
{
    int const idx = lt::setting_by_name(name);
    if (idx < 0) { set_error(std::string("unknown setting: ") + name); return -1; }
    if (rlt_setting_kind(name) != kind) { set_error(std::string("setting has another type: ") + name); return -1; }
    return idx;
}

int rlt_settings_set_str(rlt_settings* s, const char* name, const char* value)
{
    RLT_TRY int i = checked_index(name, RLT_SETTING_STRING); if (i < 0) return -1; s->p.set_str(i, value); return 0; RLT_CATCH(-1)
}
int rlt_settings_set_int(rlt_settings* s, const char* name, int64_t value)
{
    RLT_TRY int i = checked_index(name, RLT_SETTING_INT); if (i < 0) return -1; s->p.set_int(i, static_cast<int>(value)); return 0; RLT_CATCH(-1)
}
int rlt_settings_set_bool(rlt_settings* s, const char* name, int value)
{
    RLT_TRY int i = checked_index(name, RLT_SETTING_BOOL); if (i < 0) return -1; s->p.set_bool(i, value != 0); return 0; RLT_CATCH(-1)
}
int rlt_settings_has(const rlt_settings* s, const char* name)
{
    int const i = lt::setting_by_name(name);
    return i < 0 ? -1 : (s->p.has_val(i) ? 1 : 0);
}
char* rlt_settings_get_str(const rlt_settings* s, const char* name)
{
    RLT_TRY int i = checked_index(name, RLT_SETTING_STRING); if (i < 0) return nullptr; return dup_str(s->p.get_str(i)); RLT_CATCH(nullptr)
}
int rlt_settings_get_int(const rlt_settings* s, const char* name, int64_t* out)
{
    RLT_TRY int i = checked_index(name, RLT_SETTING_INT); if (i < 0) return -1; *out = s->p.get_int(i); return 0; RLT_CATCH(-1)
}
int rlt_settings_get_bool(const rlt_settings* s, const char* name, int* out)
{
    RLT_TRY int i = checked_index(name, RLT_SETTING_BOOL); if (i < 0) return -1; *out = s->p.get_bool(i) ? 1 : 0; return 0; RLT_CATCH(-1)
}

// ------------------------------------------------------------------------------------------------
// torrent_info
// ------------------------------------------------------------------------------------------------

static rlt_tinfo* tinfo_from_params(lt::add_torrent_params&& p)
{
    if (!p.ti) throw std::runtime_error("the torrent has no info dictionary");
    auto ti = p.ti;
    return new rlt_tinfo{ti, std::move(p)};
}
rlt_tinfo* rlt_tinfo_from_buffer(const uint8_t* data, size_t len)
{
    RLT_TRY
    return tinfo_from_params(lt::load_torrent_buffer(
        lt::span<char const>(reinterpret_cast<char const*>(data), static_cast<std::ptrdiff_t>(len))));
    RLT_CATCH(nullptr)
}
rlt_tinfo* rlt_tinfo_from_file_limits(const char* path, int32_t max_buffer_size, int32_t max_pieces,
                                      int32_t max_decode_depth, int32_t max_decode_tokens,
                                      int32_t max_duplicate_filenames, int32_t max_directory_depth)
{
    RLT_TRY
    lt::load_torrent_limits cfg;
    cfg.max_buffer_size = max_buffer_size;
    cfg.max_pieces = max_pieces;
    cfg.max_decode_depth = max_decode_depth;
    cfg.max_decode_tokens = max_decode_tokens;
    cfg.max_duplicate_filenames = max_duplicate_filenames;
    cfg.max_directory_depth = max_directory_depth;
    return tinfo_from_params(lt::load_torrent_file(std::string(path), cfg));
    RLT_CATCH(nullptr)
}
rlt_tinfo* rlt_tinfo_from_buffer_limits(const uint8_t* data, size_t len, int32_t max_buffer_size, int32_t max_pieces,
                                        int32_t max_decode_depth, int32_t max_decode_tokens,
                                        int32_t max_duplicate_filenames, int32_t max_directory_depth)
{
    RLT_TRY
    lt::load_torrent_limits cfg;
    cfg.max_buffer_size = max_buffer_size;
    cfg.max_pieces = max_pieces;
    cfg.max_decode_depth = max_decode_depth;
    cfg.max_decode_tokens = max_decode_tokens;
    cfg.max_duplicate_filenames = max_duplicate_filenames;
    cfg.max_directory_depth = max_directory_depth;
    return tinfo_from_params(lt::load_torrent_buffer(
        lt::span<char const>(reinterpret_cast<char const*>(data), static_cast<std::ptrdiff_t>(len)), cfg));
    RLT_CATCH(nullptr)
}
rlt_tinfo* rlt_tinfo_from_file(const char* path)
{
    RLT_TRY return tinfo_from_params(lt::load_torrent_file(std::string(path))); RLT_CATCH(nullptr)
}
rlt_tinfo* rlt_tinfo_clone(const rlt_tinfo* t)
{
    RLT_TRY return new rlt_tinfo{t->ti, t->meta}; RLT_CATCH(nullptr)
}
void rlt_tinfo_free(rlt_tinfo* t) { delete t; }

char* rlt_tinfo_name(const rlt_tinfo* t) { return dup_str(t->ti->name()); }
char* rlt_tinfo_comment(const rlt_tinfo* t) { return dup_str(t->meta.comment); }
char* rlt_tinfo_creator(const rlt_tinfo* t) { return dup_str(t->meta.created_by); }
int64_t rlt_tinfo_creation_date(const rlt_tinfo* t) { return static_cast<int64_t>(t->meta.creation_date); }
int64_t rlt_tinfo_total_size(const rlt_tinfo* t) { return t->ti->total_size(); }
int32_t rlt_tinfo_piece_length(const rlt_tinfo* t) { return t->ti->piece_length(); }
int32_t rlt_tinfo_num_pieces(const rlt_tinfo* t) { return t->ti->num_pieces(); }
int32_t rlt_tinfo_num_files(const rlt_tinfo* t) { return t->ti->num_files(); }
int32_t rlt_tinfo_is_private(const rlt_tinfo* t) { return t->ti->priv() ? 1 : 0; }
int32_t rlt_tinfo_is_i2p(const rlt_tinfo* t) { return t->ti->is_i2p() ? 1 : 0; }
rlt_info_hash rlt_tinfo_info_hash(const rlt_tinfo* t) { return to_info_hash(t->ti->info_hashes()); }
rlt_bytes rlt_tinfo_metadata(const rlt_tinfo* t)
{
    auto const s = t->ti->info_section();
    return make_bytes(s.data(), static_cast<size_t>(s.size()));
}
rlt_bytes rlt_tinfo_hash_for_piece(const rlt_tinfo* t, int32_t piece)
{
    RLT_TRY
    auto const h = t->ti->hash_for_piece(lt::piece_index_t(piece));
    return make_bytes(h.data(), 20);
    RLT_CATCH((rlt_bytes{nullptr, 0}))
}
int32_t rlt_tinfo_piece_size(const rlt_tinfo* t, int32_t piece) { return t->ti->piece_size(lt::piece_index_t(piece)); }

static lt::file_storage const& fs_of(const rlt_tinfo* t) { return t->ti->layout(); }

char* rlt_tinfo_file_path(const rlt_tinfo* t, int32_t f) { return dup_str(fs_of(t).file_path(lt::file_index_t(f))); }
char* rlt_tinfo_file_name(const rlt_tinfo* t, int32_t f) { return dup_str(std::string(fs_of(t).file_name(lt::file_index_t(f)))); }
int64_t rlt_tinfo_file_size(const rlt_tinfo* t, int32_t f) { return fs_of(t).file_size(lt::file_index_t(f)); }
int64_t rlt_tinfo_file_offset(const rlt_tinfo* t, int32_t f) { return fs_of(t).file_offset(lt::file_index_t(f)); }
int32_t rlt_tinfo_file_flags(const rlt_tinfo* t, int32_t f) { return static_cast<int32_t>(static_cast<std::uint8_t>(fs_of(t).file_flags(lt::file_index_t(f)))); }
int32_t rlt_tinfo_num_trackers(const rlt_tinfo* t) { return static_cast<int32_t>(t->meta.trackers.size()); }
char* rlt_tinfo_tracker_url(const rlt_tinfo* t, int32_t i) { return dup_str(t->meta.trackers.at(static_cast<size_t>(i))); }
int32_t rlt_tinfo_tracker_tier(const rlt_tinfo* t, int32_t i)
{
    size_t const k = static_cast<size_t>(i);
    return k < t->meta.tracker_tiers.size() ? t->meta.tracker_tiers[k] : 0;
}
int32_t rlt_tinfo_num_collections(const rlt_tinfo* t) { return static_cast<int32_t>(t->ti->collections().size()); }
char* rlt_tinfo_collection(const rlt_tinfo* t, int32_t i)
{
    auto const v = t->ti->collections();
    return dup_str(v.at(static_cast<size_t>(i)));
}
int32_t rlt_tinfo_num_similar_torrents(const rlt_tinfo* t) { return static_cast<int32_t>(t->ti->similar_torrents().size()); }
int rlt_tinfo_similar_torrent(const rlt_tinfo* t, int32_t i, uint8_t* out20)
{
    auto const v = t->ti->similar_torrents();
    if (i < 0 || static_cast<size_t>(i) >= v.size()) return -1;
    std::memcpy(out20, v[static_cast<size_t>(i)].data(), 20);
    return 0;
}
int32_t rlt_tinfo_num_web_seeds(const rlt_tinfo* t) { return static_cast<int32_t>(t->meta.url_seeds.size()); }
char* rlt_tinfo_web_seed_url(const rlt_tinfo* t, int32_t i)
{
    size_t const k = static_cast<size_t>(i);
    size_t const n = t->meta.url_seeds.size();
    (void)n;
    return dup_str(t->meta.url_seeds.at(k));
}
int32_t rlt_tinfo_num_nodes(const rlt_tinfo* t) { return static_cast<int32_t>(t->meta.dht_nodes.size()); }
char* rlt_tinfo_node_host(const rlt_tinfo* t, int32_t i) { return dup_str(t->meta.dht_nodes.at(static_cast<size_t>(i)).first); }
int32_t rlt_tinfo_node_port(const rlt_tinfo* t, int32_t i) { return t->meta.dht_nodes.at(static_cast<size_t>(i)).second; }

// ------------------------------------------------------------------------------------------------
// add_torrent_params
// ------------------------------------------------------------------------------------------------

rlt_atp* rlt_atp_new(void)
{
    RLT_TRY return new rlt_atp{lt::add_torrent_params()}; RLT_CATCH(nullptr)
}
rlt_atp* rlt_atp_clone(const rlt_atp* a)
{
    RLT_TRY return new rlt_atp{a->p}; RLT_CATCH(nullptr)
}
void rlt_atp_free(rlt_atp* a) { delete a; }

rlt_atp* rlt_atp_load_file(const char* path)
{
    RLT_TRY return new rlt_atp{lt::load_torrent_file(std::string(path))}; RLT_CATCH(nullptr)
}
rlt_atp* rlt_atp_load_buffer(const uint8_t* data, size_t len)
{
    RLT_TRY
    return new rlt_atp{lt::load_torrent_buffer(
        lt::span<char const>(reinterpret_cast<char const*>(data), static_cast<std::ptrdiff_t>(len)))};
    RLT_CATCH(nullptr)
}
rlt_atp* rlt_atp_parse_magnet(const char* uri)
{
    RLT_TRY
    lt::error_code ec;
    lt::add_torrent_params p = lt::parse_magnet_uri(uri, ec);
    if (ec) { set_error(ec.message()); return nullptr; }
    return new rlt_atp{std::move(p)};
    RLT_CATCH(nullptr)
}
rlt_atp* rlt_atp_read_resume(const uint8_t* data, size_t len)
{
    RLT_TRY
    lt::error_code ec;
    lt::add_torrent_params p = lt::read_resume_data(
        lt::span<char const>(reinterpret_cast<char const*>(data), static_cast<std::ptrdiff_t>(len)), ec);
    if (ec) { set_error(ec.message()); return nullptr; }
    return new rlt_atp{std::move(p)};
    RLT_CATCH(nullptr)
}
rlt_bytes rlt_atp_write_resume(const rlt_atp* a)
{
    RLT_TRY return make_bytes(lt::write_resume_data_buf(a->p)); RLT_CATCH((rlt_bytes{nullptr, 0}))
}

void rlt_atp_set_save_path(rlt_atp* a, const char* path) { a->p.save_path = path; }
char* rlt_atp_save_path(const rlt_atp* a) { return dup_str(a->p.save_path); }
void rlt_atp_set_name(rlt_atp* a, const char* name) { a->p.name = name; }
char* rlt_atp_name(const rlt_atp* a) { return dup_str(a->p.name); }
void rlt_atp_set_flags(rlt_atp* a, uint64_t flags) { a->p.flags = lt::torrent_flags_t(flags); }
uint64_t rlt_atp_flags(const rlt_atp* a) { return static_cast<uint64_t>(a->p.flags); }
void rlt_atp_set_info_hash(rlt_atp* a, const rlt_info_hash* h) { a->p.info_hashes = from_info_hash(*h); }
rlt_info_hash rlt_atp_info_hash(const rlt_atp* a)
{
    if (a->p.ti) return to_info_hash(a->p.ti->info_hashes());
    return to_info_hash(a->p.info_hashes);
}
void rlt_atp_set_tinfo(rlt_atp* a, const rlt_tinfo* t) { a->p.ti = t->ti; }
rlt_tinfo* rlt_atp_tinfo(const rlt_atp* a)
{
    if (!a->p.ti) return nullptr;
    return new rlt_tinfo{a->p.ti, a->p};
}
void rlt_atp_add_tracker(rlt_atp* a, const char* url, int32_t tier)
{
    a->p.trackers.emplace_back(url);
    a->p.tracker_tiers.push_back(tier);
}
int32_t rlt_atp_num_trackers(const rlt_atp* a) { return static_cast<int32_t>(a->p.trackers.size()); }
char* rlt_atp_tracker_url(const rlt_atp* a, int32_t i) { return dup_str(a->p.trackers.at(static_cast<size_t>(i))); }
int32_t rlt_atp_tracker_tier(const rlt_atp* a, int32_t i)
{
    size_t const k = static_cast<size_t>(i);
    return k < a->p.tracker_tiers.size() ? a->p.tracker_tiers[k] : 0;
}
void rlt_atp_add_url_seed(rlt_atp* a, const char* url) { a->p.url_seeds.emplace_back(url); }
int32_t rlt_atp_num_url_seeds(const rlt_atp* a) { return static_cast<int32_t>(a->p.url_seeds.size()); }
char* rlt_atp_url_seed(const rlt_atp* a, int32_t i) { return dup_str(a->p.url_seeds.at(static_cast<size_t>(i))); }
void rlt_atp_add_peer(rlt_atp* a, const char* host, int32_t port)
{
    try { a->p.peers.push_back(make_endpoint(host, port)); } catch (std::exception const& e) { set_error(e.what()); }
}
int rlt_atp_add_banned_peer(rlt_atp* a, const char* host, int32_t port)
{
    RLT_TRY a->p.banned_peers.push_back(make_endpoint(host, port)); return 0; RLT_CATCH(-1)
}
size_t rlt_atp_num_banned_peers(const rlt_atp* a) { return a->p.banned_peers.size(); }
char* rlt_atp_banned_peer(const rlt_atp* a, size_t i, int32_t* port)
{
    if (i >= a->p.banned_peers.size()) return nullptr;
    auto const& ep = a->p.banned_peers[i];
    *port = ep.port();
    return dup_str(ep.address().to_string());
}
size_t rlt_atp_num_verified_leaf_files(const rlt_atp* a) { return a->p.verified_leaf_hashes.size(); }
size_t rlt_atp_verified_leaf_hashes(const rlt_atp* a, size_t file, uint8_t* out, size_t cap)
{
    if (file >= a->p.verified_leaf_hashes.size()) return 0;
    auto const& bits = a->p.verified_leaf_hashes[lt::file_index_t(static_cast<int>(file))];
    size_t const n = static_cast<size_t>(bits.size());
    for (size_t i = 0; i < n && i < cap; ++i) out[i] = bits[static_cast<int>(i)] ? 1 : 0;
    return n;
}
void rlt_atp_set_limits(rlt_atp* a, int32_t upload, int32_t download, int32_t max_conn, int32_t max_uploads)
{
    a->p.upload_limit = upload;
    a->p.download_limit = download;
    a->p.max_connections = max_conn;
    a->p.max_uploads = max_uploads;
}
void rlt_atp_set_file_priorities(rlt_atp* a, const uint8_t* prios, size_t n)
{
    a->p.file_priorities.clear();
    for (size_t i = 0; i < n; ++i) a->p.file_priorities.push_back(lt::download_priority_t(prios[i]));
}
int64_t rlt_atp_total_downloaded(const rlt_atp* a) { return a->p.total_downloaded; }
int64_t rlt_atp_total_uploaded(const rlt_atp* a) { return a->p.total_uploaded; }

} // extern "C"

// ------------------------------------------------------------------------------------------------
// torrent_status
// ------------------------------------------------------------------------------------------------

namespace {

void fill_status(rlt_torrent_status& o, lt::torrent_status const& s)
{
    std::memset(&o, 0, sizeof(o));
    o.state = static_cast<int32_t>(s.state);
    o.flags = static_cast<uint64_t>(s.flags);
    o.progress = s.progress;
    o.progress_ppm = s.progress_ppm;
    o.error_code = s.errc.value();
    o.queue_position = static_cast<int32_t>(static_cast<int>(s.queue_position));
    o.total_download = s.total_download;
    o.total_upload = s.total_upload;
    o.total_payload_download = s.total_payload_download;
    o.total_payload_upload = s.total_payload_upload;
    o.total_failed_bytes = s.total_failed_bytes;
    o.total_redundant_bytes = s.total_redundant_bytes;
    o.total_done = s.total_done;
    o.total = s.total;
    o.total_wanted_done = s.total_wanted_done;
    o.total_wanted = s.total_wanted;
    o.all_time_upload = s.all_time_upload;
    o.all_time_download = s.all_time_download;
    o.added_time = s.added_time;
    o.completed_time = s.completed_time;
    o.last_seen_complete = s.last_seen_complete;
    o.storage_mode = static_cast<int32_t>(s.storage_mode);
    o.download_rate = s.download_rate;
    o.upload_rate = s.upload_rate;
    o.download_payload_rate = s.download_payload_rate;
    o.upload_payload_rate = s.upload_payload_rate;
    o.num_seeds = s.num_seeds;
    o.num_peers = s.num_peers;
    o.num_complete = s.num_complete;
    o.num_incomplete = s.num_incomplete;
    o.list_seeds = s.list_seeds;
    o.list_peers = s.list_peers;
    o.connect_candidates = s.connect_candidates;
    o.num_pieces = s.num_pieces;
    o.distributed_full_copies = s.distributed_full_copies;
    o.distributed_fraction = s.distributed_fraction;
    o.distributed_copies = s.distributed_copies;
    o.block_size = s.block_size;
    o.num_uploads = s.num_uploads;
    o.num_connections = s.num_connections;
    o.uploads_limit = s.uploads_limit;
    o.connections_limit = s.connections_limit;
    o.up_bandwidth_queue = s.up_bandwidth_queue;
    o.down_bandwidth_queue = s.down_bandwidth_queue;
    o.seed_rank = s.seed_rank;
    o.is_seeding = s.is_seeding;
    o.is_finished = s.is_finished;
    o.has_metadata = s.has_metadata;
    o.has_incoming = s.has_incoming;
    o.moving_storage = s.moving_storage;
    o.last_upload = seconds_since(s.last_upload);
    o.last_download = seconds_since(s.last_download);
    o.active_duration = to_secs(s.active_duration);
    o.finished_duration = to_secs(s.finished_duration);
    o.seeding_duration = to_secs(s.seeding_duration);
    o.next_announce = to_secs(s.next_announce);
    o.info_hash = to_info_hash(s.info_hashes);
    o.name = dup_str(s.name);
    o.save_path = dup_str(s.save_path);
    o.error = dup_str(s.errc ? s.errc.message() : std::string());
    o.current_tracker = dup_str(s.current_tracker);
    o.announcing_to_trackers = s.announcing_to_trackers;
    o.announcing_to_lsd = s.announcing_to_lsd;
    o.announcing_to_dht = s.announcing_to_dht;
    auto bits = [](lt::typed_bitfield<lt::piece_index_t> const& bf, size_t& n) -> uint8_t* {
        n = static_cast<size_t>(bf.size());
        if (n == 0) return nullptr;
        auto* p = static_cast<uint8_t*>(std::malloc(n));
        if (p == nullptr) { n = 0; return nullptr; }
        for (size_t i = 0; i < n; ++i) p[i] = bf.get_bit(lt::piece_index_t(static_cast<int>(i))) ? 1 : 0;
        return p;
    };
    o.pieces = bits(s.pieces, o.n_pieces);
    o.verified_pieces = bits(s.verified_pieces, o.n_verified_pieces);
}

} // namespace

extern "C" {

void rlt_torrent_status_clear(rlt_torrent_status* s)
{
    std::free(s->name);
    std::free(s->save_path);
    std::free(s->error);
    std::free(s->current_tracker);
    std::free(s->pieces);
    std::free(s->verified_pieces);
    s->name = s->save_path = s->error = s->current_tracker = nullptr;
    s->pieces = s->verified_pieces = nullptr;
    s->n_pieces = s->n_verified_pieces = 0;
}

// ------------------------------------------------------------------------------------------------
// torrent_handle
// ------------------------------------------------------------------------------------------------

rlt_torrent* rlt_torrent_clone(const rlt_torrent* t)
{
    RLT_TRY return new rlt_torrent{t->h}; RLT_CATCH(nullptr)
}
void rlt_torrent_free(rlt_torrent* t) { delete t; }
int rlt_torrent_is_valid(const rlt_torrent* t) { return t->h.is_valid() ? 1 : 0; }
int rlt_torrent_equals(const rlt_torrent* a, const rlt_torrent* b) { return a->h == b->h ? 1 : 0; }
uint32_t rlt_torrent_id(const rlt_torrent* t) { return t->h.id(); }
rlt_info_hash rlt_torrent_info_hash(const rlt_torrent* t)
{
    RLT_TRY return to_info_hash(t->h.info_hashes()); RLT_CATCH(rlt_info_hash{})
}

int rlt_torrent_status_get(const rlt_torrent* t, uint32_t flags, rlt_torrent_status* out)
{
    RLT_TRY
    if (!t->h.is_valid()) { set_error("invalid torrent handle"); return -1; }
    fill_status(*out, t->h.status(lt::status_flags_t(flags)));
    return 0;
    RLT_CATCH(-1)
}
int rlt_torrent_pause(const rlt_torrent* t, uint8_t f) { RLT_VOID_CALL(t->h.pause(lt::pause_flags_t(f))) }
int rlt_torrent_resume(const rlt_torrent* t) { RLT_VOID_CALL(t->h.resume()) }
int rlt_torrent_force_recheck(const rlt_torrent* t) { RLT_VOID_CALL(t->h.force_recheck()) }
int rlt_torrent_force_reannounce(const rlt_torrent* t, int32_t seconds, int32_t idx, uint8_t flags)
{
    RLT_VOID_CALL(t->h.force_reannounce(seconds, idx, lt::reannounce_flags_t(flags)))
}
int rlt_torrent_force_dht_announce(const rlt_torrent* t) { RLT_VOID_CALL(t->h.force_dht_announce()) }
int rlt_torrent_save_resume_data(const rlt_torrent* t, uint8_t f) { RLT_VOID_CALL(t->h.save_resume_data(lt::resume_data_flags_t(f))) }
int rlt_torrent_need_save_resume_data(const rlt_torrent* t)
{
    RLT_TRY return t->h.need_save_resume_data() ? 1 : 0; RLT_CATCH(-1)
}
int rlt_torrent_set_flags(const rlt_torrent* t, uint64_t flags, uint64_t mask)
{
    RLT_VOID_CALL(t->h.set_flags(lt::torrent_flags_t(flags), lt::torrent_flags_t(mask)))
}
int rlt_torrent_set_sequential_range(const rlt_torrent* t, int32_t first, int32_t last)
{
    RLT_VOID_CALL(t->h.set_sequential_range(lt::piece_index_t(first), lt::piece_index_t(last)))
}
int rlt_torrent_unset_flags(const rlt_torrent* t, uint64_t flags) { RLT_VOID_CALL(t->h.unset_flags(lt::torrent_flags_t(flags))) }
uint64_t rlt_torrent_flags(const rlt_torrent* t)
{
    RLT_TRY return static_cast<uint64_t>(t->h.flags()); RLT_CATCH(0)
}
int rlt_torrent_set_upload_limit(const rlt_torrent* t, int32_t v) { RLT_VOID_CALL(t->h.set_upload_limit(v)) }
int rlt_torrent_set_download_limit(const rlt_torrent* t, int32_t v) { RLT_VOID_CALL(t->h.set_download_limit(v)) }
int32_t rlt_torrent_upload_limit(const rlt_torrent* t) { RLT_TRY return t->h.upload_limit(); RLT_CATCH(-1) }
int32_t rlt_torrent_download_limit(const rlt_torrent* t) { RLT_TRY return t->h.download_limit(); RLT_CATCH(-1) }
int rlt_torrent_set_max_connections(const rlt_torrent* t, int32_t v) { RLT_VOID_CALL(t->h.set_max_connections(v)) }
int rlt_torrent_set_max_uploads(const rlt_torrent* t, int32_t v) { RLT_VOID_CALL(t->h.set_max_uploads(v)) }
int32_t rlt_torrent_max_connections(const rlt_torrent* t) { RLT_TRY return t->h.max_connections(); RLT_CATCH(-1) }
int32_t rlt_torrent_max_uploads(const rlt_torrent* t) { RLT_TRY return t->h.max_uploads(); RLT_CATCH(-1) }
rlt_tinfo* rlt_torrent_tinfo(const rlt_torrent* t)
{
    RLT_TRY
    auto ti = t->h.torrent_file();
    if (!ti) return nullptr;
    return new rlt_tinfo{ti, lt::add_torrent_params()};
    RLT_CATCH(nullptr)
}
rlt_tinfo* rlt_torrent_tinfo_with_hashes(const rlt_torrent* t)
{
    RLT_TRY
    lt::error_code ec;
    lt::add_torrent_params p = torrent_file_with_hashes_ex(t->h, ec);
    if (ec || !p.ti) return nullptr;
    return tinfo_from_params(std::move(p));
    RLT_CATCH(nullptr)
}
int rlt_torrent_connect_peer(const rlt_torrent* t, const char* host, int32_t port, uint8_t flags, uint8_t source)
{
    RLT_VOID_CALL(t->h.connect_peer(make_endpoint(host, port), lt::peer_source_flags_t(source), lt::pex_flags_t(flags)))
}
int rlt_torrent_add_tracker(const rlt_torrent* t, const char* url, int32_t tier)
{
    RLT_TRY
    lt::announce_entry e(url);
    e.tier = static_cast<std::uint8_t>(tier);
    t->h.add_tracker(e);
    return 0;
    RLT_CATCH(-1)
}
int rlt_torrent_replace_trackers(const rlt_torrent* t, const char* const* urls, const int32_t* tiers, size_t n)
{
    RLT_TRY
    std::vector<lt::announce_entry> v;
    for (size_t i = 0; i < n; ++i) {
        lt::announce_entry e(urls[i]);
        e.tier = static_cast<std::uint8_t>(tiers[i]);
        v.push_back(e);
    }
    t->h.replace_trackers(v);
    return 0;
    RLT_CATCH(-1)
}
int32_t rlt_torrent_num_trackers(const rlt_torrent* t) { RLT_TRY return static_cast<int32_t>(t->h.trackers().size()); RLT_CATCH(-1) }
char* rlt_torrent_tracker_url(const rlt_torrent* t, int32_t i) { RLT_TRY return dup_str(t->h.trackers().at(static_cast<size_t>(i)).url); RLT_CATCH(nullptr) }
int32_t rlt_torrent_tracker_tier(const rlt_torrent* t, int32_t i) { RLT_TRY return t->h.trackers().at(static_cast<size_t>(i)).tier; RLT_CATCH(-1) }
int rlt_torrent_add_url_seed(const rlt_torrent* t, const char* url) { RLT_VOID_CALL(t->h.add_url_seed(url)) }
int rlt_torrent_remove_url_seed(const rlt_torrent* t, const char* url) { RLT_VOID_CALL(t->h.remove_url_seed(url)) }
int rlt_torrent_prioritize_files(const rlt_torrent* t, const uint8_t* prios, size_t n)
{
    RLT_TRY
    std::vector<lt::download_priority_t> v;
    for (size_t i = 0; i < n; ++i) v.push_back(lt::download_priority_t(prios[i]));
    t->h.prioritize_files(v);
    return 0;
    RLT_CATCH(-1)
}
rlt_bytes rlt_torrent_file_priorities(const rlt_torrent* t)
{
    RLT_TRY
    auto const v = t->h.get_file_priorities();
    std::vector<char> out;
    for (auto p : v) out.push_back(static_cast<char>(static_cast<std::uint8_t>(p)));
    return make_bytes(out);
    RLT_CATCH((rlt_bytes{nullptr, 0}))
}
int rlt_torrent_set_piece_priority(const rlt_torrent* t, int32_t piece, uint8_t prio)
{
    RLT_VOID_CALL(t->h.piece_priority(lt::piece_index_t(piece), lt::download_priority_t(prio)))
}
int rlt_torrent_piece_priority(const rlt_torrent* t, int32_t piece)
{
    RLT_TRY return static_cast<int>(static_cast<std::uint8_t>(t->h.piece_priority(lt::piece_index_t(piece)))); RLT_CATCH(-1)
}
int rlt_torrent_have_piece(const rlt_torrent* t, int32_t piece)
{
    RLT_TRY return t->h.have_piece(lt::piece_index_t(piece)) ? 1 : 0; RLT_CATCH(-1)
}
int rlt_torrent_move_storage(const rlt_torrent* t, const char* path, uint8_t flags)
{
    RLT_VOID_CALL(t->h.move_storage(path, static_cast<lt::move_flags_t>(flags)))
}
int rlt_torrent_rename_file(const rlt_torrent* t, int32_t file, const char* name)
{
    RLT_VOID_CALL(t->h.rename_file(lt::file_index_t(file), name))
}
int rlt_torrent_clear_error(const rlt_torrent* t) { RLT_VOID_CALL(t->h.clear_error()) }
int rlt_torrent_set_ssl_certificate(const rlt_torrent* t, const char* cert, const char* key, const char* dh, const char* pass)
{
    lt::torrent_handle h = t->h;
    RLT_VOID_CALL(h.set_ssl_certificate(cert, key, dh, pass))
}
int rlt_torrent_queue_position(const rlt_torrent* t) { RLT_TRY return static_cast<int>(t->h.queue_position()); RLT_CATCH(-1) }
int rlt_torrent_queue_up(const rlt_torrent* t) { RLT_VOID_CALL(t->h.queue_position_up()) }
int rlt_torrent_queue_down(const rlt_torrent* t) { RLT_VOID_CALL(t->h.queue_position_down()) }
int rlt_torrent_queue_top(const rlt_torrent* t) { RLT_VOID_CALL(t->h.queue_position_top()) }
int rlt_torrent_queue_bottom(const rlt_torrent* t) { RLT_VOID_CALL(t->h.queue_position_bottom()) }
int rlt_torrent_set_queue_position(const rlt_torrent* t, int32_t pos) { RLT_VOID_CALL(t->h.queue_position_set(lt::queue_position_t(pos))) }
int rlt_torrent_read_piece(const rlt_torrent* t, int32_t piece) { RLT_VOID_CALL(t->h.read_piece(lt::piece_index_t(piece))) }
int rlt_torrent_add_piece(const rlt_torrent* t, int32_t piece, const uint8_t* data, size_t len, uint32_t flags)
{
    RLT_VOID_CALL(t->h.add_piece(lt::piece_index_t(piece),
        std::vector<char>(reinterpret_cast<char const*>(data), reinterpret_cast<char const*>(data) + len),
        lt::add_piece_flags_t(static_cast<std::uint8_t>(flags))))
}
int rlt_torrent_scrape_tracker(const rlt_torrent* t, int32_t idx) { RLT_VOID_CALL(t->h.scrape_tracker(idx)) }
int rlt_torrent_flush_cache(const rlt_torrent* t) { RLT_VOID_CALL(t->h.flush_cache()) }
int rlt_torrent_post_status(const rlt_torrent* t, uint32_t flags) { RLT_VOID_CALL(t->h.post_status(lt::status_flags_t(flags))) }
int rlt_torrent_post_peer_info(const rlt_torrent* t) { RLT_VOID_CALL(t->h.post_peer_info()) }
int rlt_torrent_post_file_progress(const rlt_torrent* t, uint8_t f) { RLT_VOID_CALL(t->h.post_file_progress(lt::file_progress_flags_t(f))) }
int rlt_torrent_post_piece_availability(const rlt_torrent* t) { RLT_VOID_CALL(t->h.post_piece_availability()) }
int rlt_torrent_post_download_queue(const rlt_torrent* t) { RLT_VOID_CALL(t->h.post_download_queue()) }
int rlt_torrent_post_trackers(const rlt_torrent* t) { RLT_VOID_CALL(t->h.post_trackers()) }
int rlt_torrent_post_file_priorities(const rlt_torrent* t) { RLT_VOID_CALL(t->h.post_file_priorities()) }
int rlt_torrent_post_file_status(const rlt_torrent* t) { RLT_VOID_CALL(t->h.post_file_status()) }
size_t rlt_torrent_file_progress(const rlt_torrent* t, uint8_t flags, int64_t** out)
{
    RLT_TRY
    auto const v = t->h.file_progress(lt::file_progress_flags_t(flags));
    *out = static_cast<int64_t*>(std::malloc(v.size() * sizeof(int64_t) + 1));
    if (*out == nullptr) return 0;
    for (size_t i = 0; i < v.size(); ++i) (*out)[i] = v[i];
    return v.size();
    RLT_CATCH(0)
}

// ------------------------------------------------------------------------------------------------
// session
// ------------------------------------------------------------------------------------------------

rlt_session* rlt_session_new(const rlt_settings* s)
{
    RLT_TRY
    lt::session_params params = s != nullptr ? lt::session_params(s->p) : lt::session_params();
    return new rlt_session(lt::session(std::move(params)));
    RLT_CATCH(nullptr)
}
rlt_session* rlt_session_new_from_state(const uint8_t* state, size_t len, const rlt_settings* s)
{
    RLT_TRY
    lt::session_params params = lt::read_session_params(
        lt::span<char const>(reinterpret_cast<char const*>(state), static_cast<std::ptrdiff_t>(len)));
    if (s != nullptr) params.settings = s->p;
    return new rlt_session(lt::session(std::move(params)));
    RLT_CATCH(nullptr)
}
void rlt_session_free(rlt_session* s) { delete s; }

int rlt_session_apply_settings(rlt_session* s, const rlt_settings* pack) { RLT_VOID_CALL(s->s.apply_settings(pack->p)) }
rlt_settings* rlt_session_get_settings(const rlt_session* s)
{
    RLT_TRY return new rlt_settings{s->s.get_settings()}; RLT_CATCH(nullptr)
}
rlt_torrent* rlt_session_add_torrent(rlt_session* s, const rlt_atp* params)
{
    RLT_TRY
    lt::error_code ec;
    lt::torrent_handle h = s->s.add_torrent(params->p, ec);
    if (ec) { set_error(ec.message()); return nullptr; }
    return new rlt_torrent{h};
    RLT_CATCH(nullptr)
}
int rlt_session_async_add_torrent(rlt_session* s, const rlt_atp* params) { RLT_VOID_CALL(s->s.async_add_torrent(params->p)) }
int rlt_session_remove_torrent(rlt_session* s, const rlt_torrent* t, uint8_t flags)
{
    RLT_VOID_CALL(s->s.remove_torrent(t->h, lt::remove_flags_t(flags)))
}
rlt_torrent* rlt_session_find_torrent(const rlt_session* s, const rlt_info_hash* h)
{
    RLT_TRY
    lt::torrent_handle th = s->s.find_torrent(from_info_hash(*h).get_best());
    if (!th.is_valid()) return nullptr;
    return new rlt_torrent{th};
    RLT_CATCH(nullptr)
}
size_t rlt_session_torrents(const rlt_session* s, rlt_torrent*** out)
{
    RLT_TRY
    auto const v = s->s.get_torrents();
    *out = static_cast<rlt_torrent**>(std::malloc(v.size() * sizeof(rlt_torrent*) + 1));
    if (*out == nullptr) return 0;
    for (size_t i = 0; i < v.size(); ++i) (*out)[i] = new rlt_torrent{v[i]};
    return v.size();
    RLT_CATCH(0)
}
void rlt_torrent_array_free(rlt_torrent** arr, size_t n)
{
    if (arr == nullptr) return;
    for (size_t i = 0; i < n; ++i) delete arr[i];
    std::free(arr);
}

int rlt_session_pause(rlt_session* s) { RLT_VOID_CALL(s->s.pause()) }
int rlt_session_resume(rlt_session* s) { RLT_VOID_CALL(s->s.resume()) }
int rlt_session_is_paused(const rlt_session* s) { RLT_TRY return s->s.is_paused() ? 1 : 0; RLT_CATCH(-1) }
int rlt_session_is_dht_running(const rlt_session* s) { RLT_TRY return s->s.is_dht_running() ? 1 : 0; RLT_CATCH(-1) }
int32_t rlt_session_listen_port(const rlt_session* s) { RLT_TRY return s->s.listen_port(); RLT_CATCH(-1) }
int32_t rlt_session_ssl_listen_port(const rlt_session* s) { RLT_TRY return s->s.ssl_listen_port(); RLT_CATCH(-1) }

int rlt_session_wait_for_alert(rlt_session* s, int32_t timeout_ms)
{
    RLT_TRY return s->s.wait_for_alert(lt::milliseconds(timeout_ms)) ? 1 : 0; RLT_CATCH(-1)
}
int rlt_session_post_torrent_updates(rlt_session* s, uint32_t flags) { RLT_VOID_CALL(s->s.post_torrent_updates(lt::status_flags_t(flags))) }
int rlt_session_post_session_stats(rlt_session* s) { RLT_VOID_CALL(s->s.post_session_stats()) }
int rlt_session_post_dht_stats(rlt_session* s) { RLT_VOID_CALL(s->s.post_dht_stats()) }
rlt_bytes rlt_session_save_state(const rlt_session* s, uint32_t flags)
{
    RLT_TRY
    auto const params = s->s.session_state(lt::save_state_flags_t(flags));
    return make_bytes(lt::write_session_params_buf(params, lt::save_state_flags_t(flags)));
    RLT_CATCH((rlt_bytes{nullptr, 0}))
}

// ------------------------------------------------------------------------------------------------
// create_torrent
// ------------------------------------------------------------------------------------------------

struct rlt_ct {
    std::string full;
    std::unique_ptr<lt::create_torrent> ct;
};

rlt_ct* rlt_ct_new(const char* path, int32_t piece_size, uint32_t flags)
{
    RLT_TRY
    auto c = std::make_unique<rlt_ct>();
    c->full = path;
    std::vector<lt::create_file_entry> entries = lt::list_files(c->full, lt::create_flags_t(flags));
    if (entries.empty()) { set_error("no files found at " + c->full); return nullptr; }
    c->ct = std::make_unique<lt::create_torrent>(std::move(entries), piece_size, lt::create_flags_t(flags));
    return c.release();
    RLT_CATCH(nullptr)
}
void rlt_ct_free(rlt_ct* c) { delete c; }
void rlt_ct_add_tracker(rlt_ct* c, const char* url, int32_t tier) { c->ct->add_tracker(url, tier); }
void rlt_ct_add_url_seed(rlt_ct* c, const char* url) { c->ct->add_url_seed(url); }
void rlt_ct_add_node(rlt_ct* c, const char* host, int32_t port) { c->ct->add_node(std::make_pair(std::string(host), static_cast<int>(port))); }
void rlt_ct_add_collection(rlt_ct* c, const char* name) { c->ct->add_collection(name); }
void rlt_ct_add_similar_torrent(rlt_ct* c, const uint8_t* h) { c->ct->add_similar_torrent(hash20(h)); }
void rlt_ct_set_comment(rlt_ct* c, const char* s) { c->ct->set_comment(s); }
void rlt_ct_set_creator(rlt_ct* c, const char* s) { c->ct->set_creator(s); }
void rlt_ct_set_private(rlt_ct* c, int32_t is_private) { c->ct->set_priv(is_private != 0); }
void rlt_ct_set_creation_date(rlt_ct* c, int64_t t) { c->ct->set_creation_date(static_cast<std::time_t>(t)); }
rlt_bytes rlt_ct_generate(rlt_ct* c, rlt_progress_fn progress, void* user)
{
    RLT_TRY
    lt::error_code ec;
    int const n = c->ct->num_pieces();
    std::string const parent = lt::parent_path(lt::complete(c->full));
    if (progress != nullptr) {
        lt::set_piece_hashes(*c->ct, parent, [&](lt::piece_index_t p) { progress(static_cast<int32_t>(static_cast<int>(p)), n, user); }, ec);
    } else {
        lt::set_piece_hashes(*c->ct, parent, ec);
    }
    if (ec) { set_error(ec.message()); return rlt_bytes{nullptr, 0}; }
    return make_bytes(c->ct->generate_buf());
    RLT_CATCH((rlt_bytes{nullptr, 0}))
}

} // extern "C"

// ------------------------------------------------------------------------------------------------
// alerts
// ------------------------------------------------------------------------------------------------

struct rlt_alerts;
namespace { void extra_fields(rlt_alerts& b, std::vector<rlt_field>& fv, lt::alert const* a); }

struct rlt_alerts {
    std::vector<rlt_alert> items;
    std::deque<std::string> strings;
    std::deque<rlt_torrent> torrents;
    std::deque<rlt_tinfo> tinfos;
    std::deque<rlt_atp> params;
    std::deque<std::vector<rlt_torrent_status>> status_arrays;
    std::deque<std::vector<rlt_peer_info>> peer_arrays;
    std::deque<std::vector<uint8_t>> blobs;
    std::deque<std::vector<rlt_field>> field_arrays;

    std::vector<rlt_field>& new_fields(rlt_alert&)
    {
        field_arrays.emplace_back();
        return field_arrays.back();
    }
    void add_int(std::vector<rlt_field>& v, char const* name, std::int64_t value)
    {
        v.push_back(rlt_field{name, 0, value, nullptr});
    }
    void add_str(std::vector<rlt_field>& v, char const* name, std::string value)
    {
        v.push_back(rlt_field{name, 1, 0, keep(std::move(value))});
    }
    void finish_fields(rlt_alert& o, std::vector<rlt_field>& v, lt::alert const* a)
    {
        extra_fields(*this, v, a);
        o.fields = v.data();
        o.n_fields = v.size();
    }

    char const* keep(std::string s)
    {
        strings.push_back(std::move(s));
        return strings.back().c_str();
    }
    rlt_torrent const* keep(lt::torrent_handle const& h)
    {
        torrents.push_back(rlt_torrent{h});
        return &torrents.back();
    }
    ~rlt_alerts()
    {
        for (auto& v : status_arrays) for (auto& s : v) rlt_torrent_status_clear(&s);
        for (auto& v : peer_arrays) for (auto& p : v) { std::free(p.ip); std::free(p.client); std::free(p.i2p_destination); }
    }
};

namespace {

rlt_peer_info convert_peer(lt::peer_info const& p)
{
    rlt_peer_info o;
    std::memset(&o, 0, sizeof(o));
    if (!(p.flags & lt::peer_info::i2p_socket)) {
        auto const ep = p.remote_endpoint();
        o.ip = dup_str(ep.address().to_string());
        o.port = ep.port();
    } else {
        o.ip = dup_str("");
    }
    o.client = dup_str(p.client);
    o.flags = static_cast<uint32_t>(p.flags);
    o.source = static_cast<uint32_t>(static_cast<std::uint8_t>(p.source));
    o.down_speed = p.down_speed;
    o.up_speed = p.up_speed;
    o.payload_down_speed = p.payload_down_speed;
    o.payload_up_speed = p.payload_up_speed;
    o.total_download = p.total_download;
    o.total_upload = p.total_upload;
    o.progress = p.progress;
    o.connection_type = static_cast<int32_t>(static_cast<std::uint8_t>(p.connection_type));
    o.num_pieces = p.pieces.count();
    if (p.flags & lt::peer_info::i2p_socket) {
        auto const d = p.i2p_destination();
        o.i2p_destination = dup_str(lt::aux::to_hex(std::string(d.data(), d.size())));
    }
    std::memcpy(o.pid, p.pid.data(), 20);
    return o;
}

// Peer alerts carry either a TCP endpoint or an I2P destination hash. s0 = address (or the hex of the
// destination hash), i0 = port (0 for I2P), i4 = 1 when the peer is an I2P peer.
void fill_peer_endpoint(rlt_alerts& b, rlt_alert& o, lt::peer_endpoint_t const& ep)
{
    if (auto const* tcp = std::get_if<lt::aux::noexcept_movable<lt::tcp::endpoint>>(&ep)) {
        o.s0 = b.keep(tcp->address().to_string());
        o.i0 = tcp->port();
        o.i4 = 0;
    } else {
        auto const& h = std::get<lt::sha256_hash>(ep);
        o.s0 = b.keep(lt::aux::to_hex(std::string(h.data(), h.size())));
        o.i0 = 0;
        o.i4 = 1;
    }
}

// Scalars, enums and libtorrent's strong typedefs (which only convert explicitly, through their int).
template <class T>
std::int64_t to_i64(T const& v)
{
    if constexpr (std::is_enum_v<T>) return static_cast<std::int64_t>(static_cast<std::underlying_type_t<T>>(v));
    else if constexpr (std::is_arithmetic_v<T>) return static_cast<std::int64_t>(v);
    else return static_cast<std::int64_t>(static_cast<int>(v));
}

template <class U, class Tag>
std::int64_t to_i64(lt::flags::bitfield_flag<U, Tag> const& v) { return static_cast<std::int64_t>(static_cast<U>(v)); }

std::string to_std_string(std::string const& s) { return s; }
std::string to_std_string(char const* s) { return s != nullptr ? std::string(s) : std::string(); }
std::string to_std_string(lt::string_view s) { return std::string(s); }

std::string hex_of(char const* data, size_t len)
{
    static char const digits[] = "0123456789abcdef";
    std::string out;
    out.reserve(len * 2);
    for (size_t i = 0; i < len; ++i) {
        auto const c = static_cast<unsigned char>(data[i]);
        out.push_back(digits[c >> 4]);
        out.push_back(digits[c & 15]);
    }
    return out;
}
template <class T>
std::string hash_hex(T const& h) { return hex_of(h.data(), h.size()); }
std::string hash_hex(lt::info_hash_t const& h)
{
    if (h.has_v1()) return hex_of(h.v1.data(), 20);
    if (h.has_v2()) return hex_of(h.v2.data(), 32);
    return std::string();
}

// Fields that are vectors in libtorrent: flattened into indexed names (`active_request.0.type`).
template <class Pairs>
void node_fields(rlt_alerts& b, std::vector<rlt_field>& fv, Pairs const& nodes)
{
    b.add_int(fv, "nodes_count", static_cast<std::int64_t>(nodes.size()));
    for (size_t i = 0; i < nodes.size(); ++i) {
        std::string const base = "nodes." + std::to_string(i) + ".";
        b.add_str(fv, b.keep(base + "id"), hex_of(nodes[i].first.data(), 20));
        b.add_str(fv, b.keep(base + "ip"), nodes[i].second.address().to_string());
        b.add_int(fv, b.keep(base + "port"), nodes[i].second.port());
    }
}

void extra_fields(rlt_alerts& b, std::vector<rlt_field>& fv, lt::alert const* a)
{
    if (a == nullptr) return;
    if (a->type() == lt::dht_get_peers_reply_alert::alert_type) {
        auto const peers = static_cast<lt::dht_get_peers_reply_alert const*>(a)->peers();
        b.add_int(fv, "peers_count", static_cast<std::int64_t>(peers.size()));
        for (size_t i = 0; i < peers.size(); ++i) {
            std::string const base = "peers." + std::to_string(i) + ".";
            b.add_str(fv, b.keep(base + "ip"), peers[i].address().to_string());
            b.add_int(fv, b.keep(base + "port"), peers[i].port());
        }
        return;
    }
    if (a->type() == lt::dht_live_nodes_alert::alert_type) {
        node_fields(b, fv, static_cast<lt::dht_live_nodes_alert const*>(a)->nodes());
        return;
    }
    if (a->type() == lt::dht_sample_infohashes_alert::alert_type) {
        auto const* x = static_cast<lt::dht_sample_infohashes_alert const*>(a);
        node_fields(b, fv, x->nodes());
        auto const samples = x->samples();
        b.add_int(fv, "samples_count", static_cast<std::int64_t>(samples.size()));
        for (size_t i = 0; i < samples.size(); ++i)
            b.add_str(fv, b.keep("samples." + std::to_string(i)), hex_of(samples[i].data(), 20));
        return;
    }
    if (a->type() == lt::file_progress_alert::alert_type) {
        auto const* x = static_cast<lt::file_progress_alert const*>(a);
        b.add_int(fv, "files_count", static_cast<std::int64_t>(x->files.size()));
        for (size_t i = 0; i < x->files.size(); ++i)
            b.add_int(fv, b.keep("files." + std::to_string(i)), x->files[lt::file_index_t(static_cast<int>(i))]);
        return;
    }
    if (a->type() == lt::file_priorities_alert::alert_type) {
        auto const* x = static_cast<lt::file_priorities_alert const*>(a);
        b.add_int(fv, "priorities_count", static_cast<std::int64_t>(x->priorities.size()));
        for (size_t i = 0; i < x->priorities.size(); ++i)
            b.add_int(fv, b.keep("priorities." + std::to_string(i)), static_cast<std::uint8_t>(x->priorities[i]));
        return;
    }
    if (a->type() == lt::file_status_alert::alert_type) {
        auto const* x = static_cast<lt::file_status_alert const*>(a);
        b.add_int(fv, "state_count", static_cast<std::int64_t>(x->state.size()));
        for (size_t i = 0; i < x->state.size(); ++i)
            b.add_int(fv, b.keep("state." + std::to_string(i) + ".file_index"), static_cast<int>(x->state[i].file_index));
        return;
    }
    // Entries are passed as the hex of their bencoding (a field string cannot hold NUL bytes).
    auto entry_hex = [&](char const* name, lt::entry const& e) {
        std::vector<char> buf;
        lt::bencode(std::back_inserter(buf), e);
        b.add_str(fv, name, hex_of(buf.data(), buf.size()));
        // libtorrent bencodes an undefined entry (the "nothing found" answer of a DHT get) as an empty string
        b.add_int(fv, b.keep(std::string(name) + "_defined"), e.type() != lt::entry::undefined_t ? 1 : 0);
    };
    auto request_fields = [&](std::string const& base, lt::peer_request const& r) {
        b.add_int(fv, b.keep(base + ".piece"), static_cast<int>(r.piece));
        b.add_int(fv, b.keep(base + ".start"), r.start);
        b.add_int(fv, b.keep(base + ".length"), r.length);
    };
    if (a->type() == lt::dht_immutable_item_alert::alert_type) {
        entry_hex("item_hex", static_cast<lt::dht_immutable_item_alert const*>(a)->item);
        return;
    }
    if (a->type() == lt::dht_mutable_item_alert::alert_type) {
        entry_hex("item_hex", static_cast<lt::dht_mutable_item_alert const*>(a)->item);
        return;
    }
    if (a->type() == lt::dht_direct_response_alert::alert_type) {
        auto const node = static_cast<lt::dht_direct_response_alert const*>(a)->response();
        if (node.type() != lt::bdecode_node::none_t) {
            auto const d = node.data_section();
            b.add_str(fv, "response_hex", hex_of(d.data(), static_cast<size_t>(d.size())));
        }
        return;
    }
    if (a->type() == lt::incoming_request_alert::alert_type) {
        request_fields("request", static_cast<lt::incoming_request_alert const*>(a)->req);
        return;
    }
    if (a->type() == lt::invalid_request_alert::alert_type) {
        request_fields("request", static_cast<lt::invalid_request_alert const*>(a)->request);
        return;
    }
    if (a->type() == lt::piece_info_alert::alert_type) {
        auto const* x = static_cast<lt::piece_info_alert const*>(a);
        b.add_int(fv, "pieces_count", static_cast<std::int64_t>(x->piece_info.size()));
        for (size_t i = 0; i < x->piece_info.size(); ++i) {
            auto const& p = x->piece_info[i];
            std::string const base = "pieces." + std::to_string(i) + ".";
            b.add_int(fv, b.keep(base + "piece_index"), static_cast<int>(p.piece_index));
            b.add_int(fv, b.keep(base + "blocks_in_piece"), p.blocks_in_piece);
            b.add_int(fv, b.keep(base + "finished"), p.finished);
            b.add_int(fv, b.keep(base + "writing"), p.writing);
            b.add_int(fv, b.keep(base + "requested"), p.requested);
        }
        b.add_int(fv, "blocks_count", static_cast<std::int64_t>(x->block_data.size()));
        for (size_t i = 0; i < x->block_data.size(); ++i) {
            auto const& bl = x->block_data[i];
            std::string const base = "blocks." + std::to_string(i) + ".";
            auto const ep = bl.peer();
            b.add_str(fv, b.keep(base + "peer_ip"), ep.address().to_string());
            b.add_int(fv, b.keep(base + "peer_port"), ep.port());
            b.add_int(fv, b.keep(base + "state"), static_cast<int>(bl.state));
            b.add_int(fv, b.keep(base + "num_peers"), bl.num_peers);
            b.add_int(fv, b.keep(base + "bytes_progress"), bl.bytes_progress);
            b.add_int(fv, b.keep(base + "block_size"), bl.block_size);
        }
        return;
    }
    if (a->type() != lt::dht_stats_alert::alert_type) return;
    auto const* x = static_cast<lt::dht_stats_alert const*>(a);
    b.add_int(fv, "active_requests_count", static_cast<std::int64_t>(x->active_requests.size()));
    for (size_t i = 0; i < x->active_requests.size(); ++i) {
        auto const& r = x->active_requests[i];
        std::string const base = "active_request." + std::to_string(i) + ".";
        auto n = [&](char const* f) { return b.keep(base + f); };
        b.add_str(fv, n("type"), r.type != nullptr ? r.type : "");
        b.add_int(fv, n("outstanding_requests"), r.outstanding_requests);
        b.add_int(fv, n("timeouts"), r.timeouts);
        b.add_int(fv, n("responses"), r.responses);
        b.add_int(fv, n("branch_factor"), r.branch_factor);
        b.add_int(fv, n("nodes_left"), r.nodes_left);
        b.add_int(fv, n("last_sent"), r.last_sent);
        b.add_int(fv, n("first_timeout"), r.first_timeout);
        b.add_str(fv, n("target"), hex_of(r.target.data(), 20));
    }
    b.add_int(fv, "routing_table_count", static_cast<std::int64_t>(x->routing_table.size()));
    for (size_t i = 0; i < x->routing_table.size(); ++i) {
        auto const& r = x->routing_table[i];
        std::string const base = "routing_table." + std::to_string(i) + ".";
        auto n = [&](char const* f) { return b.keep(base + f); };
        b.add_int(fv, n("num_nodes"), r.num_nodes);
        b.add_int(fv, n("num_replacements"), r.num_replacements);
        b.add_int(fv, n("last_active"), r.last_active);
    }
}
// Generic fields: every public member of each alert class, generated from alert_types.hpp.
void fill_fields(rlt_alerts& b, rlt_alert& o, lt::alert const* a)
{
#include "rlt_alert_fields.inc"
}

void set_blob(rlt_alerts& batch, rlt_alert& o, void const* data, size_t len)
{
    batch.blobs.emplace_back(static_cast<uint8_t const*>(data), static_cast<uint8_t const*>(data) + len);
    o.bytes = batch.blobs.back().data();
    o.bytes_len = len;
}

// Payload slots by alert kind. Anything not listed still carries type, category, timestamp, the torrent
// handle (for torrent alerts), message and what(). The meaning of each slot per alert kind is mirrored by
// the Alert decoder in rlibtorrent/src/alert.
void fill_alert(rlt_alerts& b, rlt_alert& o, lt::alert const* a)
{
    if (auto const* x = lt::alert_cast<lt::state_changed_alert>(a)) {
        o.i0 = static_cast<int>(x->state);
        o.i1 = static_cast<int>(x->prev_state);
    } else if (auto const* x = lt::alert_cast<lt::state_update_alert>(a)) {
        b.status_arrays.emplace_back();
        auto& v = b.status_arrays.back();
        v.resize(x->status.size());
        for (size_t i = 0; i < x->status.size(); ++i) {
            fill_status(v[i], x->status[i]);
            v[i].handle = b.keep(x->status[i].handle);
        }
        o.statuses = v.data();
        o.n_statuses = v.size();
    } else if (auto const* x = lt::alert_cast<lt::save_resume_data_alert>(a)) {
        b.params.push_back(rlt_atp{x->params});
        o.params = &b.params.back();
    } else if (auto const* x = lt::alert_cast<lt::add_torrent_alert>(a)) {
        b.params.push_back(rlt_atp{x->params});
        o.params = &b.params.back();
        o.i0 = x->error.value();
        if (x->error) o.s0 = b.keep(x->error.message());
    } else if (auto const* x = lt::alert_cast<lt::torrent_error_alert>(a)) {
        o.i0 = x->error.value();
        o.s0 = b.keep(x->error.message());
        o.s1 = b.keep(x->filename());
    } else if (auto const* x = lt::alert_cast<lt::file_error_alert>(a)) {
        o.s0 = b.keep(x->filename());
        o.s1 = b.keep(x->error.message());
        o.i0 = x->error.value();
    } else if (auto const* x = lt::alert_cast<lt::save_resume_data_failed_alert>(a)) {
        o.i0 = x->error.value();
        o.s0 = b.keep(x->error.message());
    } else if (auto const* x = lt::alert_cast<lt::metadata_failed_alert>(a)) {
        o.i0 = x->error.value();
        o.s0 = b.keep(x->error.message());
    } else if (auto const* x = lt::alert_cast<lt::torrent_removed_alert>(a)) {
        auto ih = to_info_hash(x->info_hashes);
        set_blob(b, o, ih.has_v1 ? static_cast<void const*>(ih.v1) : static_cast<void const*>(ih.v2), ih.has_v1 ? 20 : 32);
        o.i0 = ih.has_v1;
        o.i1 = ih.has_v2;
    } else if (auto const* x = lt::alert_cast<lt::piece_finished_alert>(a)) {
        o.i0 = static_cast<int>(x->piece_index);
    } else if (auto const* x = lt::alert_cast<lt::block_finished_alert>(a)) {
        o.i1 = x->block_index;
        o.i2 = static_cast<int>(x->piece_index);
        fill_peer_endpoint(b, o, x->ep);
    } else if (auto const* x = lt::alert_cast<lt::file_completed_alert>(a)) {
        o.i0 = static_cast<int>(x->index);
    } else if (auto const* x = lt::alert_cast<lt::read_piece_alert>(a)) {
        o.i0 = static_cast<int>(x->piece);
        o.i1 = x->error.value();
        o.i2 = x->size;
        if (x->buffer && x->size > 0) set_blob(b, o, x->buffer.get(), static_cast<size_t>(x->size));
    } else if (auto const* x = lt::alert_cast<lt::tracker_error_alert>(a)) {
        o.s0 = b.keep(x->tracker_url());
        o.s1 = b.keep(x->error.message());
        o.s2 = b.keep(x->error_message());
        o.i0 = x->error.value();
        o.i1 = x->times_in_row;
        o.i2 = static_cast<int>(x->op);
    } else if (auto const* x = lt::alert_cast<lt::tracker_warning_alert>(a)) {
        o.s0 = b.keep(x->tracker_url());
        o.s1 = b.keep(x->warning_message());
    } else if (auto const* x = lt::alert_cast<lt::tracker_reply_alert>(a)) {
        o.s0 = b.keep(x->tracker_url());
        o.i0 = x->num_peers;
    } else if (auto const* x = lt::alert_cast<lt::tracker_announce_alert>(a)) {
        o.s0 = b.keep(x->tracker_url());
        o.i0 = static_cast<int>(x->event);
    } else if (auto const* x = lt::alert_cast<lt::scrape_reply_alert>(a)) {
        o.s0 = b.keep(x->tracker_url());
        o.i0 = x->incomplete;
        o.i1 = x->complete;
    } else if (auto const* x = lt::alert_cast<lt::scrape_failed_alert>(a)) {
        o.s0 = b.keep(x->tracker_url());
        o.s1 = b.keep(x->error_message());
        o.i0 = x->error.value();
    } else if (auto const* x = lt::alert_cast<lt::listen_succeeded_alert>(a)) {
        o.s0 = b.keep(x->address.to_string());
        o.i0 = x->port;
        o.i1 = static_cast<int>(x->socket_type);
    } else if (auto const* x = lt::alert_cast<lt::listen_failed_alert>(a)) {
        o.s0 = b.keep(x->address.to_string());
        o.s1 = b.keep(x->error.message());
        o.i0 = x->port;
        o.i1 = static_cast<int>(x->socket_type);
        o.i2 = x->error.value();
        o.i3 = static_cast<int>(x->op);
    } else if (auto const* x = lt::alert_cast<lt::external_ip_alert>(a)) {
        o.s0 = b.keep(x->external_address.to_string());
    } else if (auto const* x = lt::alert_cast<lt::peer_disconnected_alert>(a)) {
        fill_peer_endpoint(b, o, x->ep);
        o.s1 = b.keep(x->error.message());
        o.i1 = x->error.value();
        o.i2 = static_cast<int>(x->reason);
        o.i3 = static_cast<int>(x->op);
        set_blob(b, o, x->pid.data(), 20);
    } else if (auto const* x = lt::alert_cast<lt::peer_error_alert>(a)) {
        fill_peer_endpoint(b, o, x->ep);
        o.s1 = b.keep(x->error.message());
        o.i1 = x->error.value();
        o.i3 = static_cast<int>(x->op);
        set_blob(b, o, x->pid.data(), 20);
    } else if (auto const* x = lt::alert_cast<lt::peer_info_alert>(a)) {
        b.peer_arrays.emplace_back();
        auto& v = b.peer_arrays.back();
        for (auto const& p : x->peer_info) v.push_back(convert_peer(p));
        o.peers = v.data();
        o.n_peers = v.size();
    } else if (auto const* x = dynamic_cast<lt::peer_alert const*>(a)) {
        // peer_connect, peer_ban, peer_snubbed, peer_unsnubbed, ... (peer_alert subclasses without extras)
        fill_peer_endpoint(b, o, x->ep);
        set_blob(b, o, x->pid.data(), 20);
        if (auto const* c = lt::alert_cast<lt::peer_connect_alert>(a)) o.i1 = static_cast<int>(c->socket_type);
    } else if (auto const* x = lt::alert_cast<lt::session_stats_alert>(a)) {
        auto const counters = x->counters();
        set_blob(b, o, counters.data(), static_cast<size_t>(counters.size()) * sizeof(std::int64_t));
    } else if (auto const* x = lt::alert_cast<lt::file_renamed_alert>(a)) {
        o.s0 = b.keep(x->new_name());
        o.i0 = static_cast<int>(x->index);
    } else if (auto const* x = lt::alert_cast<lt::storage_moved_alert>(a)) {
        o.s0 = b.keep(x->storage_path());
        o.s1 = b.keep(x->old_path());
    } else if (auto const* x = lt::alert_cast<lt::piece_availability_alert>(a)) {
        set_blob(b, o, x->piece_availability.data(), x->piece_availability.size() * sizeof(int));
    } else if (auto const* x = lt::alert_cast<lt::hash_failed_alert>(a)) {
        o.i0 = static_cast<int>(x->piece_index);
    } else if (auto const* x = lt::alert_cast<lt::dht_pkt_alert>(a)) {
        auto const buf = x->pkt_buf();
        set_blob(b, o, buf.data(), static_cast<size_t>(buf.size()));
        o.i0 = static_cast<int>(x->direction);
    } else if (auto const* x = lt::alert_cast<lt::torrent_conflict_alert>(a)) {
        o.torrent2 = b.keep(x->conflicting_torrent);
        if (x->metadata) {
            b.tinfos.push_back(rlt_tinfo{x->metadata, lt::add_torrent_params()});
            o.tinfo = &b.tinfos.back();
        }
    }
}

} // namespace

extern "C" {

rlt_alerts* rlt_session_pop_alerts(rlt_session* s)
{
    RLT_TRY
    std::vector<lt::alert*> raw;
    s->s.pop_alerts(&raw);
    auto batch = std::make_unique<rlt_alerts>();
    batch->items.reserve(raw.size());
    for (lt::alert* a : raw) {
        rlt_alert o;
        std::memset(&o, 0, sizeof(o));
        o.type = a->type();
        o.category = static_cast<uint32_t>(a->category());
        o.timestamp_ms = unix_ms_from(a->timestamp());
        o.message = batch->keep(a->message());
        o.what = a->what();
        if (auto const* ta = dynamic_cast<lt::torrent_alert const*>(a)) o.torrent = batch->keep(ta->handle);
        fill_alert(*batch, o, a);
        fill_fields(*batch, o, a);
        batch->items.push_back(o);
    }
    return batch.release();
    RLT_CATCH(nullptr)
}

size_t rlt_alerts_len(const rlt_alerts* a) { return a->items.size(); }
const rlt_alert* rlt_alerts_at(const rlt_alerts* a, size_t i) { return i < a->items.size() ? &a->items[i] : nullptr; }
void rlt_alerts_free(rlt_alerts* a) { delete a; }

int32_t rlt_num_alert_types(void) { return lt::num_alert_types; }

const char* rlt_alert_type_name(int32_t type)
{
    switch (type) {
#define RLT_ALERT_NAME(cls) case lt::cls::alert_type: return #cls;
#include "rlt_alert_names.inc"
#undef RLT_ALERT_NAME
        default: return "";
    }
}

} // extern "C"

// ------------------------------------------------------------------------------------------------
// DHT, IP filter, port mapping, stats, ed25519, misc
// ------------------------------------------------------------------------------------------------

namespace {


lt::entry decode_entry(const uint8_t* data, size_t len)
{
    lt::bdecode_node node;
    lt::error_code ec;
    lt::bdecode(reinterpret_cast<char const*>(data), reinterpret_cast<char const*>(data) + len, node, ec);
    if (ec) throw std::runtime_error("invalid bencoding: " + ec.message());
    return lt::entry(node);
}

lt::udp::endpoint make_udp_endpoint(char const* host, int32_t port)
{
    lt::error_code ec;
    auto addr = lt::make_address(host, ec);
    if (ec) throw std::runtime_error("invalid IP address: " + std::string(host));
    return lt::udp::endpoint(addr, static_cast<std::uint16_t>(port));
}

} // namespace

extern "C" {

int rlt_session_add_dht_node(rlt_session* s, const char* host, int32_t port)
{
    RLT_VOID_CALL(s->s.add_dht_node(std::make_pair(std::string(host), static_cast<int>(port))))
}
int rlt_session_dht_get_peers(rlt_session* s, const uint8_t* h) { RLT_VOID_CALL(s->s.dht_get_peers(hash20(h))) }
int rlt_session_dht_announce(rlt_session* s, const uint8_t* h, int32_t port, uint8_t flags)
{
    RLT_VOID_CALL(s->s.dht_announce(hash20(h), port, lt::dht::announce_flags_t(flags)))
}
int rlt_session_dht_live_nodes(rlt_session* s, const uint8_t* h) { RLT_VOID_CALL(s->s.dht_live_nodes(hash20(h))) }
int rlt_session_dht_sample_infohashes(rlt_session* s, const char* host, int32_t port, const uint8_t* target)
{
    RLT_VOID_CALL(s->s.dht_sample_infohashes(make_udp_endpoint(host, port), hash20(target)))
}
int rlt_session_dht_direct_request(rlt_session* s, const char* host, int32_t port, const uint8_t* data, size_t len)
{
    RLT_VOID_CALL(s->s.dht_direct_request(make_udp_endpoint(host, port), decode_entry(data, len)))
}
rlt_bytes rlt_session_dht_put_immutable(rlt_session* s, const uint8_t* data, size_t len)
{
    RLT_TRY
    lt::sha1_hash const h = s->s.dht_put_item(decode_entry(data, len));
    return make_bytes(h.data(), 20);
    RLT_CATCH((rlt_bytes{nullptr, 0}))
}
int rlt_session_dht_get_immutable(rlt_session* s, const uint8_t* h) { RLT_VOID_CALL(s->s.dht_get_item(hash20(h))) }
int rlt_session_dht_put_mutable(rlt_session* s, const uint8_t* pub, const uint8_t* secret, const uint8_t* salt,
                                size_t salt_len, int64_t seq, const uint8_t* data, size_t len)
{
    RLT_TRY
    lt::entry value = decode_entry(data, len);
    std::array<char, 32> pk;
    std::memcpy(pk.data(), pub, 32);
    std::array<char, 64> sk;
    std::memcpy(sk.data(), secret, 64);
    std::string const salt_str(reinterpret_cast<char const*>(salt), salt_len);
    s->s.dht_put_item(pk,
        [value, pk, sk, seq](lt::entry& e, std::array<char, 64>& sig, std::int64_t& seq_out, std::string const& salt_cb) {
            e = value;
            std::vector<char> buf;
            lt::bencode(std::back_inserter(buf), e);
            seq_out = seq;
            lt::dht::signature const sg = lt::dht::sign_mutable_item(
                lt::span<char const>(buf.data(), static_cast<std::ptrdiff_t>(buf.size())), salt_cb,
                lt::dht::sequence_number(seq), lt::dht::public_key(pk.data()), lt::dht::secret_key(sk.data()));
            sig = sg.bytes;
        },
        salt_str);
    return 0;
    RLT_CATCH(-1)
}
int rlt_session_dht_get_mutable(rlt_session* s, const uint8_t* pub, const uint8_t* salt, size_t salt_len)
{
    RLT_TRY
    std::array<char, 32> pk;
    std::memcpy(pk.data(), pub, 32);
    s->s.dht_get_item(pk, std::string(reinterpret_cast<char const*>(salt), salt_len));
    return 0;
    RLT_CATCH(-1)
}
struct rlt_ip_filter { lt::ip_filter f; };

rlt_ip_filter* rlt_ip_filter_new(void) { RLT_TRY return new rlt_ip_filter(); RLT_CATCH(nullptr) }
rlt_ip_filter* rlt_ip_filter_clone(const rlt_ip_filter* f) { RLT_TRY return new rlt_ip_filter{f->f}; RLT_CATCH(nullptr) }
void rlt_ip_filter_free(rlt_ip_filter* f) { delete f; }
int rlt_ip_filter_add_rule(rlt_ip_filter* f, const char* first, const char* last, uint32_t flags)
{
    RLT_TRY
    lt::error_code ec1, ec2;
    auto a = lt::make_address(first, ec1);
    auto b = lt::make_address(last, ec2);
    if (ec1 || ec2) { set_error("invalid IP address in filter range"); return -1; }
    if (a.is_v4() != b.is_v4()) { set_error("the range ends are of different IP versions"); return -1; }
    f->f.add_rule(a, b, flags);
    return 0;
    RLT_CATCH(-1)
}
int rlt_ip_filter_access(const rlt_ip_filter* f, const char* addr)
{
    RLT_TRY
    lt::error_code ec;
    auto a = lt::make_address(addr, ec);
    if (ec) { set_error("invalid IP address: " + std::string(addr)); return -1; }
    return static_cast<int>(f->f.access(a));
    RLT_CATCH(-1)
}
int rlt_ip_filter_is_empty(const rlt_ip_filter* f) { return f->f.empty() ? 1 : 0; }
int rlt_session_set_ip_filter(rlt_session* s, const rlt_ip_filter* f)
{
    RLT_TRY
    std::lock_guard<std::mutex> lock(s->mtx);
    s->ip_filter = f->f;
    s->s.set_ip_filter(s->ip_filter);
    return 0;
    RLT_CATCH(-1)
}
rlt_ip_filter* rlt_session_get_ip_filter(const rlt_session* s)
{
    RLT_TRY return new rlt_ip_filter{s->s.get_ip_filter()}; RLT_CATCH(nullptr)
}
int rlt_session_ip_filter_add(rlt_session* s, const char* first, const char* last, uint32_t flags)
{
    RLT_TRY
    lt::error_code ec1, ec2;
    auto a = lt::make_address(first, ec1);
    auto b = lt::make_address(last, ec2);
    if (ec1 || ec2) { set_error("invalid IP address in filter range"); return -1; }
    std::lock_guard<std::mutex> lock(s->mtx);
    s->ip_filter.add_rule(a, b, flags);
    s->s.set_ip_filter(s->ip_filter);
    return 0;
    RLT_CATCH(-1)
}
int rlt_session_ip_filter_clear(rlt_session* s)
{
    RLT_TRY
    std::lock_guard<std::mutex> lock(s->mtx);
    s->ip_filter = lt::ip_filter();
    s->s.set_ip_filter(s->ip_filter);
    return 0;
    RLT_CATCH(-1)
}
int rlt_session_ip_filter_access(const rlt_session* s, const char* addr)
{
    RLT_TRY
    lt::error_code ec;
    auto a = lt::make_address(addr, ec);
    if (ec) { set_error("invalid IP address: " + std::string(addr)); return -1; }
    return static_cast<int>(s->s.get_ip_filter().access(a));
    RLT_CATCH(-1)
}
int rlt_session_port_filter_add(rlt_session* s, int32_t first, int32_t last, uint32_t flags)
{
    RLT_TRY
    std::lock_guard<std::mutex> lock(s->mtx);
    s->port_filter.add_rule(static_cast<std::uint16_t>(first), static_cast<std::uint16_t>(last), flags);
    s->s.set_port_filter(s->port_filter);
    return 0;
    RLT_CATCH(-1)
}
int rlt_session_port_filter_clear(rlt_session* s)
{
    RLT_TRY
    std::lock_guard<std::mutex> lock(s->mtx);
    s->port_filter = lt::port_filter();
    s->s.set_port_filter(s->port_filter);
    return 0;
    RLT_CATCH(-1)
}

int rlt_session_add_port_mapping(rlt_session* s, int32_t protocol, int32_t external_port, int32_t local_port,
                                 int32_t* out, size_t cap)
{
    RLT_TRY
    auto const handles = s->s.add_port_mapping(static_cast<lt::portmap_protocol>(protocol), external_port, local_port);
    for (size_t i = 0; i < handles.size() && i < cap; ++i) out[i] = static_cast<int32_t>(static_cast<int>(handles[i]));
    return static_cast<int>(handles.size());
    RLT_CATCH(-1)
}
int rlt_session_delete_port_mapping(rlt_session* s, int32_t handle)
{
    RLT_VOID_CALL(s->s.delete_port_mapping(lt::port_mapping_t(handle)))
}
int rlt_session_reopen_network_sockets(rlt_session* s, uint8_t flags)
{
    RLT_VOID_CALL(s->s.reopen_network_sockets(lt::reopen_network_flags_t(flags)))
}
int rlt_session_is_listening(const rlt_session* s) { RLT_TRY return s->s.is_listening() ? 1 : 0; RLT_CATCH(-1) }

static std::vector<lt::stats_metric> const& metrics()
{
    static std::vector<lt::stats_metric> const m = lt::session_stats_metrics();
    return m;
}
int32_t rlt_stats_metric_count(void) { return static_cast<int32_t>(metrics().size()); }
const char* rlt_stats_metric_name(int32_t i)
{
    return (i >= 0 && static_cast<size_t>(i) < metrics().size()) ? metrics()[static_cast<size_t>(i)].name : nullptr;
}
int32_t rlt_stats_metric_type(int32_t i)
{
    if (i < 0 || static_cast<size_t>(i) >= metrics().size()) return -1;
    return metrics()[static_cast<size_t>(i)].type == lt::metric_type_t::counter ? 0 : 1;
}
int32_t rlt_stats_metric_value_index(int32_t i)
{
    return (i >= 0 && static_cast<size_t>(i) < metrics().size()) ? metrics()[static_cast<size_t>(i)].value_index : -1;
}
int32_t rlt_stats_find_idx(const char* name) { return lt::find_metric_idx(name); }

void rlt_ed25519_create_seed(uint8_t* seed32)
{
    auto const seed = lt::dht::ed25519_create_seed();
    std::memcpy(seed32, seed.data(), 32);
}
void rlt_ed25519_create_keypair(const uint8_t* seed32, uint8_t* pub32, uint8_t* secret64)
{
    std::array<char, 32> seed;
    std::memcpy(seed.data(), seed32, 32);
    auto const kp = lt::dht::ed25519_create_keypair(seed);
    std::memcpy(pub32, std::get<0>(kp).bytes.data(), 32);
    std::memcpy(secret64, std::get<1>(kp).bytes.data(), 64);
}
void rlt_ed25519_sign(const uint8_t* msg, size_t len, const uint8_t* pub32, const uint8_t* secret64, uint8_t* sig64)
{
    lt::dht::public_key pk(reinterpret_cast<char const*>(pub32));
    lt::dht::secret_key sk(reinterpret_cast<char const*>(secret64));
    auto const sig = lt::dht::ed25519_sign(
        lt::span<char const>(reinterpret_cast<char const*>(msg), static_cast<std::ptrdiff_t>(len)), pk, sk);
    std::memcpy(sig64, sig.bytes.data(), 64);
}
int rlt_ed25519_verify(const uint8_t* sig64, const uint8_t* msg, size_t len, const uint8_t* pub32)
{
    lt::dht::signature sig(reinterpret_cast<char const*>(sig64));
    lt::dht::public_key pk(reinterpret_cast<char const*>(pub32));
    return lt::dht::ed25519_verify(sig,
        lt::span<char const>(reinterpret_cast<char const*>(msg), static_cast<std::ptrdiff_t>(len)), pk) ? 1 : 0;
}

void rlt_ed25519_add_scalar_public(const uint8_t* pub32, const uint8_t* scalar32, uint8_t* out32)
{
    std::array<char, 32> sc;
    std::memcpy(sc.data(), scalar32, 32);
    auto const r = lt::dht::ed25519_add_scalar(lt::dht::public_key(reinterpret_cast<char const*>(pub32)), sc);
    std::memcpy(out32, r.bytes.data(), 32);
}
void rlt_ed25519_add_scalar_secret(const uint8_t* secret64, const uint8_t* scalar32, uint8_t* out64)
{
    std::array<char, 32> sc;
    std::memcpy(sc.data(), scalar32, 32);
    auto const r = lt::dht::ed25519_add_scalar(lt::dht::secret_key(reinterpret_cast<char const*>(secret64)), sc);
    std::memcpy(out64, r.bytes.data(), 64);
}
void rlt_ed25519_key_exchange(const uint8_t* pub32, const uint8_t* secret64, uint8_t* out32)
{
    auto const r = lt::dht::ed25519_key_exchange(lt::dht::public_key(reinterpret_cast<char const*>(pub32)),
                                                 lt::dht::secret_key(reinterpret_cast<char const*>(secret64)));
    std::memcpy(out32, r.data(), 32);
}
int32_t rlt_boost_version_num(void) { return BOOST_VERSION; }
int64_t rlt_openssl_version_num(void)
{
#ifdef OPENSSL_VERSION_NUMBER
    return static_cast<int64_t>(OPENSSL_VERSION_NUMBER);
#else
    return 0;
#endif
}

char* rlt_torrent_make_magnet(const rlt_torrent* t)
{
    RLT_TRY
    lt::add_torrent_params p;
    p.ti = t->h.torrent_file();
    p.info_hashes = t->h.info_hashes();
    p.name = t->h.status(lt::status_flags_t{}).name;
    for (auto const& tr : t->h.trackers()) {
        p.trackers.push_back(tr.url);
        p.tracker_tiers.push_back(tr.tier);
    }
    return dup_str(lt::make_magnet_uri(p));
    RLT_CATCH(nullptr)
}
char* rlt_tinfo_make_magnet(const rlt_tinfo* t)
{
    RLT_TRY
    lt::add_torrent_params p = t->meta;
    p.ti = t->ti;
    return dup_str(lt::make_magnet_uri(p));
    RLT_CATCH(nullptr)
}
int rlt_torrent_set_piece_deadline(const rlt_torrent* t, int32_t piece, int32_t deadline_ms, uint8_t flags)
{
    RLT_VOID_CALL(t->h.set_piece_deadline(lt::piece_index_t(piece), deadline_ms, lt::deadline_flags_t(flags)))
}
int rlt_torrent_reset_piece_deadline(const rlt_torrent* t, int32_t piece) { RLT_VOID_CALL(t->h.reset_piece_deadline(lt::piece_index_t(piece))) }
int rlt_torrent_clear_piece_deadlines(const rlt_torrent* t) { RLT_VOID_CALL(t->h.clear_piece_deadlines()) }
int rlt_torrent_connect_peer_i2p(const rlt_torrent* t, const uint8_t* dest, uint8_t source)
{
    RLT_TRY
    lt::sha256_hash h;
    std::memcpy(h.data(), dest, 32);
    t->h.connect_peer(h, lt::peer_source_flags_t(source));
    return 0;
    RLT_CATCH(-1)
}

} // extern "C"

extern "C" {

int rlt_torrent_prioritize_pieces(const rlt_torrent* t, const uint8_t* prios, size_t n)
{
    RLT_TRY
    std::vector<lt::download_priority_t> v;
    for (size_t i = 0; i < n; ++i) v.push_back(lt::download_priority_t(prios[i]));
    t->h.prioritize_pieces(v);
    return 0;
    RLT_CATCH(-1)
}
rlt_bytes rlt_torrent_piece_priorities(const rlt_torrent* t)
{
    RLT_TRY
    auto const v = t->h.get_piece_priorities();
    std::vector<char> out;
    for (auto p : v) out.push_back(static_cast<char>(static_cast<std::uint8_t>(p)));
    return make_bytes(out);
    RLT_CATCH((rlt_bytes{nullptr, 0}))
}
int rlt_torrent_file_priority(const rlt_torrent* t, int32_t file)
{
    RLT_TRY return static_cast<int>(static_cast<std::uint8_t>(t->h.file_priority(lt::file_index_t(file)))); RLT_CATCH(-1)
}
size_t rlt_torrent_num_url_seeds(const rlt_torrent* t) { RLT_TRY return t->h.url_seeds().size(); RLT_CATCH(0) }
char* rlt_torrent_url_seed(const rlt_torrent* t, size_t i)
{
    RLT_TRY
    auto const seeds = t->h.url_seeds();
    if (i >= seeds.size()) return nullptr;
    auto it = seeds.begin();
    std::advance(it, static_cast<std::ptrdiff_t>(i));
    return dup_str(*it);
    RLT_CATCH(nullptr)
}
size_t rlt_tinfo_map_block(const rlt_tinfo* t, int32_t piece, int64_t offset, int32_t size, int64_t* out, size_t cap)
{
    RLT_TRY
    auto const slices = t->ti->map_block(lt::piece_index_t(piece), offset, size);
    for (size_t i = 0; i < slices.size() && i < cap; ++i) {
        out[i * 3] = static_cast<int>(slices[i].file_index);
        out[i * 3 + 1] = slices[i].offset;
        out[i * 3 + 2] = slices[i].size;
    }
    return slices.size();
    RLT_CATCH(0)
}
int rlt_tinfo_map_file(const rlt_tinfo* t, int32_t file, int64_t offset, int32_t size, int32_t* out3)
{
    RLT_TRY
    auto const r = t->ti->map_file(lt::file_index_t(file), offset, size);
    out3[0] = static_cast<int>(r.piece);
    out3[1] = r.start;
    out3[2] = r.length;
    return 0;
    RLT_CATCH(-1)
}
int32_t rlt_tinfo_piece_size_for_req(const rlt_tinfo* t, int32_t piece) { return t->ti->piece_size_for_req(lt::piece_index_t(piece)); }
void rlt_atp_add_dht_node(rlt_atp* a, const char* host, int32_t port) { a->p.dht_nodes.emplace_back(std::string(host), static_cast<int>(port)); }
size_t rlt_atp_num_dht_nodes(const rlt_atp* a) { return a->p.dht_nodes.size(); }
char* rlt_atp_dht_node_host(const rlt_atp* a, size_t i) { return i < a->p.dht_nodes.size() ? dup_str(a->p.dht_nodes[i].first) : nullptr; }
int32_t rlt_atp_dht_node_port(const rlt_atp* a, size_t i) { return i < a->p.dht_nodes.size() ? a->p.dht_nodes[i].second : -1; }
void rlt_atp_set_tracker_id(rlt_atp* a, const char* id) { a->p.trackerid = id; }
char* rlt_atp_tracker_id(const rlt_atp* a) { return dup_str(a->p.trackerid); }
void rlt_atp_set_storage_mode(rlt_atp* a, int32_t mode) { a->p.storage_mode = static_cast<lt::storage_mode_t>(mode); }
int32_t rlt_atp_storage_mode(const rlt_atp* a) { return static_cast<int32_t>(a->p.storage_mode); }
int32_t rlt_atp_version(const rlt_atp* a) { return a->p.version; }
void rlt_atp_set_piece_priorities(rlt_atp* a, const uint8_t* prios, size_t n)
{
    a->p.piece_priorities.clear();
    for (size_t i = 0; i < n; ++i) a->p.piece_priorities.push_back(lt::download_priority_t(prios[i]));
}
void rlt_settings_clear(rlt_settings* s) { s->p.clear(); }
int rlt_settings_clear_name(rlt_settings* s, const char* name)
{
    RLT_TRY
    int const i = lt::setting_by_name(name);
    if (i < 0) { set_error(std::string("unknown setting: ") + name); return -1; }
    s->p.clear(i);
    return 0;
    RLT_CATCH(-1)
}

} // extern "C"

// ------------------------------------------------------------------------------------------------
// Tracker details, disk io, build info
// ------------------------------------------------------------------------------------------------

namespace {

int64_t secs_from_now(lt::time_point32 t)
{
    if (t == (lt::time_point32::min)()) return -1;
    return std::chrono::duration_cast<std::chrono::seconds>(t - lt::clock_type::now()).count();
}

} // namespace

extern "C" {

int rlt_torrent_tracker_info(const rlt_torrent* t, int32_t i, rlt_tracker_info* out)
{
    RLT_TRY
    auto const trackers = t->h.trackers();
    if (i < 0 || static_cast<size_t>(i) >= trackers.size()) { set_error("tracker index out of range"); return -1; }
    auto const& e = trackers[static_cast<size_t>(i)];
    std::memset(out, 0, sizeof(*out));
    out->url = dup_str(e.url);
    out->tracker_id = dup_str(e.trackerid);
    out->tier = e.tier;
    out->fail_limit = e.fail_limit;
    out->source = e.source;
    out->verified = e.verified;
    out->n_endpoints = e.endpoints.size();
    if (!e.endpoints.empty()) {
        out->endpoints = static_cast<rlt_tracker_endpoint*>(std::calloc(e.endpoints.size(), sizeof(rlt_tracker_endpoint)));
        if (out->endpoints == nullptr) { out->n_endpoints = 0; return 0; }
        for (size_t k = 0; k < e.endpoints.size(); ++k) {
            auto const& ep = e.endpoints[k];
            auto& o = out->endpoints[k];
            o.local_ip = dup_str(ep.local_endpoint.address().to_string());
            o.local_port = ep.local_endpoint.port();
            o.enabled = ep.enabled;
            for (int v = 0; v < 2; ++v) {
                auto const& ih = ep.info_hashes[static_cast<lt::protocol_version>(v)];
                o.ih[v].fails = ih.fails;
                o.ih[v].updating = ih.updating;
                o.ih[v].is_working = ih.fails == 0;
                o.ih[v].message = dup_str(ih.message);
                o.ih[v].last_error = ih.last_error.value();
                o.ih[v].scrape_complete = ih.scrape_complete;
                o.ih[v].scrape_incomplete = ih.scrape_incomplete;
                o.ih[v].scrape_downloaded = ih.scrape_downloaded;
                o.ih[v].next_announce = secs_from_now(ih.next_announce);
                o.ih[v].min_announce = secs_from_now(ih.min_announce);
            }
        }
    }
    return 0;
    RLT_CATCH(-1)
}
void rlt_tracker_info_clear(rlt_tracker_info* t)
{
    std::free(t->url);
    std::free(t->tracker_id);
    for (size_t k = 0; k < t->n_endpoints; ++k) {
        std::free(t->endpoints[k].local_ip);
        std::free(t->endpoints[k].ih[0].message);
        std::free(t->endpoints[k].ih[1].message);
    }
    std::free(t->endpoints);
    std::memset(t, 0, sizeof(*t));
}

rlt_session* rlt_session_new_ex(const rlt_settings* s, int32_t disk_io, uint32_t flags)
{
    RLT_TRY
    lt::session_params params = s != nullptr ? lt::session_params(s->p) : lt::session_params();
    switch (disk_io) {
        case 1: params.disk_io_constructor = lt::posix_disk_io_constructor; break;
        case 2: params.disk_io_constructor = lt::pread_disk_io_constructor; break;
        case 3: params.disk_io_constructor = lt::mmap_disk_io_constructor; break;
        case 4: params.disk_io_constructor = lt::disabled_disk_io_constructor; break;
        default: break;
    }
    auto session = std::make_unique<rlt_session>(lt::session(std::move(params)));
    // The constructor flag was removed in libtorrent 2.1 (ABI 4); pausing before the pointer is returned has the
    // same effect, as nothing can be added to the session before the caller has it.
    if (flags & 4u) session->s.pause();
    return session.release();
    RLT_CATCH(nullptr)
}

namespace {
std::string clean_field(std::string s)
{
    for (auto& ch : s) if (ch == '\t' || ch == '\n' || ch == '\r') ch = ' ';
    return s;
}
std::vector<std::string> split_tabs(std::string const& line)
{
    std::vector<std::string> out;
    std::string cur;
    for (char ch : line) {
        if (ch == '\t') { out.push_back(cur); cur.clear(); } else cur.push_back(ch);
    }
    out.push_back(cur);
    return out;
}
void copy_name(char* dst, size_t cap, std::string const& s)
{
    std::memset(dst, 0, cap);
    std::memcpy(dst, s.data(), std::min(s.size(), cap - 1));
}
} // namespace

rlt_bytes rlt_enum_interfaces(void)
{
    RLT_TRY
    boost::asio::io_context ios;
    lt::error_code ec;
    auto const v = lt::aux::enum_net_interfaces(ios, ec);
    if (ec) { set_error(ec.message()); return rlt_bytes{nullptr, 0}; }
    std::ostringstream o;
    for (auto const& i : v) {
        o << i.interface_address.to_string() << '\t' << i.netmask.to_string() << '\t' << clean_field(i.name) << '\t'
          << clean_field(i.friendly_name) << '\t' << clean_field(i.description) << '\t' << (i.preferred ? 1 : 0) << '\n';
    }
    std::string const s = o.str();
    return make_bytes(s.data(), s.size());
    RLT_CATCH((rlt_bytes{nullptr, 0}))
}

rlt_bytes rlt_enum_routes(void)
{
    RLT_TRY
    boost::asio::io_context ios;
    lt::error_code ec;
    auto const v = lt::aux::enum_routes(ios, ec);
    if (ec) { set_error(ec.message()); return rlt_bytes{nullptr, 0}; }
    std::ostringstream o;
    for (auto const& r : v) {
        o << r.destination.to_string() << '\t' << r.netmask.to_string() << '\t' << r.gateway.to_string() << '\t'
          << r.source_hint.to_string() << '\t' << clean_field(r.name) << '\t' << r.mtu << '\n';
    }
    std::string const s = o.str();
    return make_bytes(s.data(), s.size());
    RLT_CATCH((rlt_bytes{nullptr, 0}))
}

char* rlt_get_gateway(const char* interface_line, const char* routes_text)
{
    RLT_TRY
    auto const f = split_tabs(interface_line);
    if (f.size() < 6) throw std::runtime_error("bad interface line");
    lt::aux::ip_interface iface;
    iface.interface_address = lt::make_address(f[0]);
    iface.netmask = lt::make_address(f[1]);
    copy_name(iface.name, sizeof(iface.name), f[2]);
    copy_name(iface.friendly_name, sizeof(iface.friendly_name), f[3]);
    copy_name(iface.description, sizeof(iface.description), f[4]);
    iface.preferred = f[5] == "1";
    std::vector<lt::aux::ip_route> routes;
    std::istringstream in(routes_text);
    std::string line;
    while (std::getline(in, line)) {
        if (line.empty()) continue;
        auto const r = split_tabs(line);
        if (r.size() < 6) throw std::runtime_error("bad route line");
        lt::aux::ip_route route;
        route.destination = lt::make_address(r[0]);
        route.netmask = lt::make_address(r[1]);
        route.gateway = lt::make_address(r[2]);
        route.source_hint = lt::make_address(r[3]);
        copy_name(route.name, sizeof(route.name), r[4]);
        route.mtu = std::stoi(r[5]);
        routes.push_back(route);
    }
    auto const gw = lt::aux::get_gateway(iface, routes);
    if (!gw) return nullptr;
    return dup_str(gw->to_string());
    RLT_CATCH(nullptr)
}

int32_t rlt_libtorrent_version_num(void) { return LIBTORRENT_VERSION_NUM; }
const char* rlt_libtorrent_revision(void)
{
#ifdef RLT_LT_REVISION
    return RLT_LT_REVISION;
#else
    return "unknown";
#endif
}
const char* rlt_boost_version(void) { return BOOST_LIB_VERSION; }
const char* rlt_openssl_version(void)
{
#ifdef OPENSSL_VERSION_TEXT
    return OPENSSL_VERSION_TEXT;
#else
    return "unknown";
#endif
}

} // extern "C"

extern "C" {

int32_t rlt_session_create_peer_class(rlt_session* s, const char* name)
{
    RLT_TRY return static_cast<int32_t>(static_cast<std::uint32_t>(s->s.create_peer_class(name))); RLT_CATCH(-1)
}
int rlt_session_delete_peer_class(rlt_session* s, int32_t id) { RLT_VOID_CALL(s->s.delete_peer_class(lt::peer_class_t(id))) }
int rlt_session_get_peer_class(const rlt_session* s, int32_t id, rlt_peer_class_info* out)
{
    RLT_TRY
    auto const i = s->s.get_peer_class(lt::peer_class_t(id));
    out->ignore_unchoke_slots = i.ignore_unchoke_slots;
    out->connection_limit_factor = i.connection_limit_factor;
    out->label = dup_str(i.label);
    out->upload_limit = i.upload_limit;
    out->download_limit = i.download_limit;
    out->upload_priority = i.upload_priority;
    out->download_priority = i.download_priority;
    return 0;
    RLT_CATCH(-1)
}
int rlt_session_set_peer_class(rlt_session* s, int32_t id, const rlt_peer_class_info* info)
{
    RLT_TRY
    lt::peer_class_info i = s->s.get_peer_class(lt::peer_class_t(id));
    i.ignore_unchoke_slots = info->ignore_unchoke_slots != 0;
    i.connection_limit_factor = info->connection_limit_factor;
    if (info->label != nullptr) i.label = info->label;
    i.upload_limit = info->upload_limit;
    i.download_limit = info->download_limit;
    i.upload_priority = info->upload_priority;
    i.download_priority = info->download_priority;
    s->s.set_peer_class(lt::peer_class_t(id), i);
    return 0;
    RLT_CATCH(-1)
}
void rlt_peer_class_info_clear(rlt_peer_class_info* i)
{
    std::free(i->label);
    i->label = nullptr;
}
int rlt_session_peer_class_filter_add(rlt_session* s, const char* first, const char* last, uint32_t class_mask)
{
    RLT_TRY
    lt::error_code ec1, ec2;
    auto a = lt::make_address(first, ec1);
    auto b = lt::make_address(last, ec2);
    if (ec1 || ec2) { set_error("invalid IP address in filter range"); return -1; }
    std::lock_guard<std::mutex> lock(s->mtx);
    s->peer_class_filter.add_rule(a, b, class_mask);
    s->s.set_peer_class_filter(s->peer_class_filter);
    return 0;
    RLT_CATCH(-1)
}
int rlt_session_peer_class_filter_clear(rlt_session* s)
{
    RLT_TRY
    std::lock_guard<std::mutex> lock(s->mtx);
    s->peer_class_filter = lt::ip_filter();
    s->s.set_peer_class_filter(s->peer_class_filter);
    return 0;
    RLT_CATCH(-1)
}
static lt::socket_type_t kind_to_socket(int32_t k)
{
    switch (k) {
        case 1: return lt::socket_type_t::tcp_ssl;
        case 2: return lt::socket_type_t::utp;
        case 3: return lt::socket_type_t::utp_ssl;
        case 4: return lt::socket_type_t::i2p;
        case 5: return lt::socket_type_t::rtc;
        default: return lt::socket_type_t::tcp;
    }
}
int rlt_session_peer_class_type_add(rlt_session* s, int32_t kind, int32_t class_id)
{
    RLT_TRY
    std::lock_guard<std::mutex> lock(s->mtx);
    s->peer_class_type_filter.add(static_cast<lt::peer_class_type_filter::socket_type_t>(kind_to_socket(kind)), lt::peer_class_t(class_id));
    s->s.set_peer_class_type_filter(s->peer_class_type_filter);
    return 0;
    RLT_CATCH(-1)
}
int rlt_session_peer_class_type_remove(rlt_session* s, int32_t kind, int32_t class_id)
{
    RLT_TRY
    std::lock_guard<std::mutex> lock(s->mtx);
    s->peer_class_type_filter.remove(static_cast<lt::peer_class_type_filter::socket_type_t>(kind_to_socket(kind)), lt::peer_class_t(class_id));
    s->s.set_peer_class_type_filter(s->peer_class_type_filter);
    return 0;
    RLT_CATCH(-1)
}

} // extern "C"
