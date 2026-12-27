#!/bin/sh
# Build episodist in Docker. Usage: build/build.sh [windows|linux] [extra cargo args]
set -eu
cd "$(dirname "$0")/.."
target="${1:-windows}"; [ $# -gt 0 ] && shift
docker build -q -t episodist-build build >/dev/null
# OpenSubtitles' key for this app, built in when build/opensubtitles.key is there (kept out of git)
# (mixed with "episodist", so that it is not there as readable text; the program unmixes it)
key=""; [ -f build/opensubtitles.key ] && key="$(python3 -c 'import sys; k=open(sys.argv[1]).read().strip().encode(); m=b"episodist"; print(bytes(c ^ m[i % len(m)] for i, c in enumerate(k)).hex())' build/opensubtitles.key)"
run() {
    docker run --rm -v "$PWD:/work" \
        -e EPISODIST_OPENSUBTITLES_KEY="$key" \
        -v episodist-cargo:/usr/local/cargo/registry \
        -v episodist-xwin:/root/.cache/cargo-xwin \
        -e CARGO_TARGET_DIR=/work/target/docker \
        episodist-build "$@"
}
case "$target" in
    # the context menu's DLL first: it goes inside episodist.exe; LibreSSL for libtorrent
    # (built once), libtorrent with clang-cl and the instructions it needs (build/toolchain.cmake)
    windows) run sh /work/build/build-ssl.sh
             run cargo xwin build --release --target x86_64-pc-windows-msvc -p episodist_shell "$@"
             run env EPISODIST_SHELL_DLL=/work/target/docker/x86_64-pc-windows-msvc/release/episodist_shell.dll \
                 CMAKE_TOOLCHAIN_FILE=/work/build/toolchain.cmake OPENSSL_ROOT_DIR=/work/target/libressl-win/install \
                 cargo xwin build --release --target x86_64-pc-windows-msvc -p episodist "$@"
             echo "target/docker/x86_64-pc-windows-msvc/release/episodist.exe" ;;
    linux)   run cargo build --release "$@"
             echo "target/docker/release/episodist" ;;
    *) echo "unknown target: $target" >&2; exit 2 ;;
esac
