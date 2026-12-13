#!/bin/sh
# Build episodist in Docker. Usage: build/build.sh [windows|linux] [extra cargo args]
set -eu
cd "$(dirname "$0")/.."
target="${1:-windows}"; [ $# -gt 0 ] && shift
docker build -q -t episodist-build build >/dev/null
# OpenSubtitles' key for this app, built in when build/opensubtitles.key is there (kept out of git)
key=""; [ -f build/opensubtitles.key ] && key="$(tr -d ' \n\r' < build/opensubtitles.key)"
run() {
    docker run --rm -v "$PWD:/work" \
        -e EPISODIST_OPENSUBTITLES_KEY="$key" \
        -v episodist-cargo:/usr/local/cargo/registry \
        -v episodist-xwin:/root/.cache/cargo-xwin \
        -e CARGO_TARGET_DIR=/work/target/docker \
        episodist-build "$@"
}
case "$target" in
    windows) run cargo xwin build --release --target x86_64-pc-windows-msvc --workspace "$@"
             echo "target/docker/x86_64-pc-windows-msvc/release/episodist.exe" ;;
    linux)   run cargo build --release "$@"
             echo "target/docker/release/episodist" ;;
    *) echo "unknown target: $target" >&2; exit 2 ;;
esac
