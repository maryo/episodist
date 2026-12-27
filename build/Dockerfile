# Build image for episodist: Linux host, Windows (MSVC) target via cargo-xwin.
# The MSVC CRT and Windows SDK are downloaded by cargo-xwin at build time into a cache
# volume; they are not part of this image (Microsoft's license does not allow redistributing them).
# libtorrent (built with CMake by frostwire-rlibtorrent) needs CMake, Ninja, Boost's headers
# (1.87 from boost.org: Debian's 1.74 takes LibreSSL for an old OpenSSL) and Clang 19
# (Microsoft's C++ headers ask for it; Debian has 14); LibreSSL is built by build-ssl.sh.
FROM rust:1-bookworm

RUN apt-get update \
 && apt-get install -y --no-install-recommends lld llvm cmake ninja-build wget bzip2 gnupg lsb-release software-properties-common libssl-dev \
 && wget -qO /tmp/llvm.sh https://apt.llvm.org/llvm.sh && bash /tmp/llvm.sh 19 \
 && for t in clang clang++ clang-cl lld lld-link llvm-lib llvm-ar llvm-rc llvm-dlltool; do \
      [ -e /usr/bin/$t-19 ] && ln -sf /usr/bin/$t-19 /usr/bin/$t; \
      [ -e /usr/lib/llvm-19/bin/$t ] && ln -sf /usr/lib/llvm-19/bin/$t /usr/bin/$t; true; done \
 && mkdir -p /opt/boost/include \
 && wget -qO- https://archives.boost.io/release/1.87.0/source/boost_1_87_0.tar.bz2 | tar xj -C /tmp boost_1_87_0/boost \
 && mv /tmp/boost_1_87_0/boost /opt/boost/include/ && rm -rf /tmp/boost_1_87_0 \
 && rm -rf /var/lib/apt/lists/*

RUN rustup target add x86_64-pc-windows-msvc \
 && cargo install --locked cargo-xwin

ENV XWIN_ACCEPT_LICENSE=1 BOOST_ROOT=/opt/boost CMAKE_GENERATOR=Ninja
WORKDIR /work
