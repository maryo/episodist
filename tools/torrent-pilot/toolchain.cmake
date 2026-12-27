# cargo-xwin's toolchain (clang-cl against Microsoft's headers), with the CRC32 and POPCNT
# instructions libtorrent calls allowed (MSVC allows them without asking, Clang does not; any
# x86-64 CPU since about 2008 has them).
set(CMAKE_C_FLAGS "-msse4.2 -mpopcnt")
set(CMAKE_CXX_FLAGS "-msse4.2 -mpopcnt")
include(/root/.cache/cargo-xwin/cmake/clang-cl/x86_64-pc-windows-msvc-toolchain.cmake)
