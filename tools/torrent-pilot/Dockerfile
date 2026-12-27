# The trial's build image: Episodist's (cargo-xwin) plus what libtorrent needs to be built:
# CMake, Ninja, Boost's headers (1.87 from boost.org: Debian's 1.74 takes LibreSSL for an old
# OpenSSL) and Clang 19 (Microsoft's C++ headers ask for it; Debian has 14).
FROM episodist-build
RUN apt-get update \
 && apt-get install -y --no-install-recommends cmake ninja-build wget bzip2 gnupg lsb-release software-properties-common \
 && wget -qO /tmp/llvm.sh https://apt.llvm.org/llvm.sh && bash /tmp/llvm.sh 19 \
 && for t in clang clang++ clang-cl lld lld-link llvm-lib llvm-ar llvm-rc llvm-dlltool; do \
      [ -e /usr/bin/$t-19 ] && ln -sf /usr/bin/$t-19 /usr/bin/$t; \
      [ -e /usr/lib/llvm-19/bin/$t ] && ln -sf /usr/lib/llvm-19/bin/$t /usr/bin/$t; true; done \
 && mkdir -p /opt/boost/include \
 && wget -qO- https://archives.boost.io/release/1.87.0/source/boost_1_87_0.tar.bz2 | tar xj -C /tmp boost_1_87_0/boost \
 && mv /tmp/boost_1_87_0/boost /opt/boost/include/ && rm -rf /tmp/boost_1_87_0 \
 && rm -rf /var/lib/apt/lists/*
