<p align="center"><img src="logo/rlibtorrent_logo_color.svg" alt="rlibtorrent logo" width="200" height="200"></p>

# rlibtorrent

[![docs](https://docs.frostwire.com/badges/rlibtorrent.svg)](https://docs.frostwire.com/rlibtorrent/coverage/)
[![ci](https://github.com/frostwire/frostwire-rlibtorrent/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/frostwire/frostwire-rlibtorrent/actions/workflows/ci.yml)
[![audit](https://github.com/frostwire/frostwire-rlibtorrent/actions/workflows/audit.yml/badge.svg?branch=main)](https://github.com/frostwire/frostwire-rlibtorrent/actions/workflows/audit.yml) <!-- PARITY-BADGE:START -->[![JLibtorrent parity 100%](https://img.shields.io/badge/JLibtorrent_parity-100%25-brightgreen)](docs/PARITY.md)<!-- PARITY-BADGE:END -->

A Rust port of [jlibtorrent](https://github.com/frostwire/frostwire-jlibtorrent): the same
BitTorrent engine API that FrostWire is built on, for Rust programs. The port aims at full
functionality parity with jlibtorrent (session management, torrent handles, alerts, settings,
DHT, I2P, torrent creation and more), under the same MIT license.

## Status

Early but working. The engine is the real libtorrent (pinned submodule, RC_2_1 at `5a3b1433d`, the same
revision as jlibtorrent) behind a small C ABI shim; the Rust API is safe, documented and tested.

- Sessions, settings (generated typed names), torrents from files, magnet links and resume data, alerts
  (all 98 types carry their data), status snapshots, trackers, peers, file and piece priorities.
- DHT including BEP 44 mutable and immutable items (blocking helpers on `SessionManager`), ed25519, IP and
  port filters, port mapping, per-torrent peer networks (I2P only, clearnet only, mixed) and I2P settings,
  SSL torrents, v1/v2/hybrid torrent creation, session statistics, network enumeration, BEP 33 bloom filters.
- `SessionManager` with alert listeners, `fetch_magnet` and live statistics.
- Parity with jlibtorrent is tracked row by row in [PARITY](docs/PARITY.md); the crate documentation maps each
  rlibtorrent type to the jlibtorrent class it mirrors.
- Proven over loopback in tests (two sessions in one process, no internet).

Version 0.2.1 matches jlibtorrent 2.1.3.2 (libtorrent `5a3b1433d`, per-torrent I2P control with `PeerNetworks`) and builds on Windows (MSVC); see the [CHANGELOG](CHANGELOG.md).

## JLibtorrent Parity

<!-- PARITY-REPORT:START -->
Parity with [jlibtorrent](https://github.com/frostwire/frostwire-jlibtorrent) is **100%** (`ported / (ported + todo)`, excluding justified `n/a` items) and enforced by CI (`make parity-check`).

| Scope | Ported | N/A (justified) | Todo | Total | Parity |
|---|---:|---:|---:|---:|---:|
| API (types, methods, enums, SWIG) | 1678 | 301 | 0 | 1979 | 100% |
| Tests (`@Test` -> `#[test]`) | 273 | 96 | 0 | 369 | 100% |
| **Combined** | **1951** | **397** | **0** | **2348** | **100%** |

Missing (`todo`): none. Full row-by-row ledger in [docs/PARITY.md](docs/PARITY.md).
<!-- PARITY-REPORT:END -->

Docs: [examples](rlibtorrent/examples/README.md) (runnable, documented, most of them offline), [DESIGN](docs/DESIGN.md) (binding decision), [BUILD](docs/BUILD.md) (Boost, OpenSSL, CMake),
[PARITY](docs/PARITY.md) (every public jlibtorrent type and method: ported, not applicable, or todo).

Install from [crates.io](https://crates.io/crates/frostwire-rlibtorrent) (the package is `frostwire-rlibtorrent`,
the library is `rlibtorrent`; libtorrent is bundled and built from source, so the host needs a C++17 compiler,
CMake, Boost headers and OpenSSL, see [BUILD](docs/BUILD.md)):

```
cargo add frostwire-rlibtorrent
```

API docs: <https://docs.frostwire.com/rlibtorrent/latest/>

Working on the crate itself:

```
git clone --recurse-submodules https://github.com/frostwire/frostwire-rlibtorrent
cd frostwire-rlibtorrent
make test     # builds libtorrent (about a minute) and runs the loopback tests
make gates    # what CI runs
```

```rust
use rlibtorrent::{AddTorrentParams, Session, SettingsPack};

let session = Session::new(&SettingsPack::new())?;
let mut params = AddTorrentParams::from_magnet("magnet:?xt=urn:btih:...")?;
params.set_save_path("/tmp/downloads")?;
let handle = session.add_torrent(&params)?;
println!("{:?}", handle.status()?.state);
```

## Support FrostWire

rlibtorrent is built and maintained by the [FrostWire](https://www.frostwire.com) team, who have been
shipping BitTorrent software since 2004. If it is useful to you, please help keep this work going:

- **[Support FrostWire: frostwire.com/give](https://www.frostwire.com/give)**
- If you build something with it, a link back to [frostwire.com](https://www.frostwire.com) helps a lot.

## License

MIT, see [LICENSE.md](LICENSE.md).
