# torrent-pilot

A trial for Episodist's downloading, on its own (not part of the workspace): a torrent's biggest
file is downloaded from its start on, with its end first, so that a player (DMS) can play it
while it downloads. libtorrent through FrostWire's bindings (`frostwire-rlibtorrent`).

    torrent-pilot <magnet or .torrent file> <folder> [deadline|sequential] [seconds]

- `deadline` (default): pieces get deadlines (libtorrent's way for streaming): the last 8 MB at
  once, then a window of 16 MB ahead of the first missing piece.
- `sequential`: libtorrent's sequential download with the first and last pieces first (as
  qBittorrent's "sequential order" with "first and last pieces first").
- `seconds`: stop after so long (to measure on a big file).

Environment: `PILOT_UPLOAD` (kB/s limit), `PILOT_DEFAULT_TIMEOUTS` (keep libtorrent's 60/20 s
request timeouts instead of 5 s).

## Building for Windows (in Docker)

The image adds CMake, Ninja, Boost 1.87's headers and Clang 19 to Episodist's; LibreSSL (OpenSSL
compatible, built with CMake: OpenSSL itself needs Microsoft's nmake) is built once into
`target/libressl-win`, with the static C runtime as FrostWire's libtorrent build uses.

    docker build -t episodist-pilot-build tools/torrent-pilot
    docker run --rm -v "$PWD:/work" -v episodist-cargo:/usr/local/cargo/registry \
        -v episodist-xwin:/root/.cache/cargo-xwin episodist-pilot-build sh /work/tools/torrent-pilot/build-ssl.sh
    docker run --rm -v "$PWD:/work" -w /work/tools/torrent-pilot \
        -v episodist-cargo:/usr/local/cargo/registry -v episodist-xwin:/root/.cache/cargo-xwin \
        -e CARGO_TARGET_DIR=/work/target/docker-pilot -e CMAKE_GENERATOR=Ninja \
        -e CMAKE_TOOLCHAIN_FILE=/work/tools/torrent-pilot/toolchain.cmake -e BOOST_ROOT=/opt/boost \
        -e OPENSSL_ROOT_DIR=/work/target/libressl-win/install \
        episodist-pilot-build cargo xwin build --release --target x86_64-pc-windows-msvc

## Findings (27 Dec 2026)

- librqbit (pure Rust) stalled for up to a minute on one piece: a piece has one owner and is
  taken over only from much slower peers; a stealing patch made it worse (pieces bounced).
- libtorrent builds and runs; the start grew steadily, with single pieces waiting 10–40 s, on a
  line limited to ~40 Mb/s at the time (all tests: HTTP, 8 connections, torrents) — not a fair
  measurement yet. To repeat on a fast line, then try playing from DMS while it downloads.
