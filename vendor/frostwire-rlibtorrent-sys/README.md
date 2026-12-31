# frostwire-rlibtorrent-sys

Raw FFI to [libtorrent](https://www.libtorrent.org) 2.1 (RC_2_1) through a small C ABI shim, for
[`frostwire-rlibtorrent`](https://crates.io/crates/frostwire-rlibtorrent). Use that crate, not this one.

The libtorrent sources it needs are bundled (`libtorrent/`, BSD-3-Clause, see THIRD_PARTY.md) and built
statically with CMake at compile time. The host needs a C++17 compiler, CMake >= 3.16, Boost headers and
OpenSSL development files; see
[docs/BUILD.md](https://github.com/frostwire/frostwire-rlibtorrent/blob/main/docs/BUILD.md).

MIT licensed. Built by [FrostWire](https://www.frostwire.com).
