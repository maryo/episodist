# Build image for episodist: Linux host, Windows (MSVC) target via cargo-xwin.
# The MSVC CRT and Windows SDK are downloaded by cargo-xwin at build time into a cache
# volume; they are not part of this image (Microsoft's license does not allow redistributing them).
FROM rust:1-bookworm

RUN apt-get update \
 && apt-get install -y --no-install-recommends clang lld llvm \
 && rm -rf /var/lib/apt/lists/*

RUN rustup target add x86_64-pc-windows-msvc \
 && cargo install --locked cargo-xwin

ENV XWIN_ACCEPT_LICENSE=1
WORKDIR /work
