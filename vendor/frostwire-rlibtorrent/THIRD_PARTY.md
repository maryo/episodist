# Third-party notices

rlibtorrent is MIT licensed (see LICENSE.md). It builds and links the following software, whose notice
must travel with binaries that include it.

## libtorrent (rlibtorrent-sys/libtorrent, copied from the vendor/libtorrent git submodule)

Used as the BitTorrent engine, statically linked into programs that depend on `frostwire-rlibtorrent-sys`.
Source: <https://github.com/arvidn/libtorrent>, pinned at revision 5a3b1433d5201c06b03593309858d35d9356a847.
License: BSD-3-Clause. libtorrent's own license text (rlibtorrent-sys/libtorrent/LICENSE) follows; its bundled
dependencies carry their own notices in that file.

Copyright (c) 2003-2020, Arvid Norberg
All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions
are met:

    * Redistributions of source code must retain the above copyright
      notice, this list of conditions and the following disclaimer.
    * Redistributions in binary form must reproduce the above copyright
      notice, this list of conditions and the following disclaimer in
      the documentation and/or other materials provided with the distribution.
    * Neither the name of the author nor the names of its
      contributors may be used to endorse or promote products derived
      from this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE
ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT OWNER OR CONTRIBUTORS BE
LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR
CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF
SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS
INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN
CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE)
ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE
POSSIBILITY OF SUCH DAMAGE.


## Boost and OpenSSL

Boost (Boost Software License 1.0) headers are used at build time. OpenSSL (Apache-2.0 for 3.x, OpenSSL
license for older versions) is linked as found on the build machine; see docs/BUILD.md.
