#!/bin/sh
# LibreSSL (OpenSSL compatible) for Windows, with the static C runtime as libtorrent is, built once with cargo-xwin's clang-cl into
# /work/target/libressl-win (run inside the trial's build image, with cargo-xwin's cache volume).
set -eu
v=4.4.1
out=/work/target/libressl-win
[ -f "$out/install/include/openssl/ssl.h" ] && exit 0
# cargo-xwin downloads Microsoft's headers and libraries on first use
[ -d /root/.cache/cargo-xwin/xwin/crt ] || cargo xwin env --target x86_64-pc-windows-msvc >/dev/null
mkdir -p "$out" && cd "$out"
[ -d "libressl-$v" ] || wget -qO- "https://ftp.openbsd.org/pub/OpenBSD/LibreSSL/libressl-$v.tar.gz" | tar xz
cmake -S "libressl-$v" -B build -G Ninja \
    -DCMAKE_TOOLCHAIN_FILE=/root/.cache/cargo-xwin/cmake/clang-cl/x86_64-pc-windows-msvc-toolchain.cmake \
    -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX="$out/install" \
    -DLIBRESSL_APPS=OFF -DLIBRESSL_TESTS=OFF -DBUILD_SHARED_LIBS=OFF -DENABLE_ASM=OFF -DCMAKE_POLICY_DEFAULT_CMP0091=NEW -DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded >/dev/null
cmake --build build -j"$(nproc)" >/dev/null
cmake --install build >/dev/null
ls "$out/install/lib"
