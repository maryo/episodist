# Episodist's changes

frostwire-rlibtorrent 0.2.1 and frostwire-rlibtorrent-sys 0.2.1 as published, with one addition:
`TorrentHandle::set_sequential_range(first, last)` (sys: `rlt_torrent_set_sequential_range`, in
native/rlt.h and rlt.cpp, src/ffi.rs), libtorrent 2.1's `torrent_handle::set_sequential_range`.

Why: in sequential download libtorrent picks every wanted piece from its cursor on in index order,
the file priorities 1–6 not looked at (src/piece_picker.cpp, pick_pieces). Pieces of the episode
being watched held up by slow peers, the fast ones went on to later episodes. With the range set to
the current episode, the rest is picked by priority (the next episode first).

A fix in libtorrent itself (native sources in frostwire-rlibtorrent-sys/libtorrent): in sequential
download, src/piece_picker.cpp, pick_pieces, the loop over top priority pieces (7) stopped at the
first piece of m_pieces not at top priority. m_pieces is sorted by priority times availability, so
a top priority piece many peers have (a video's end: players fetch it first) sorts after lower
priority pieces few have, and it came only when the cursor got to it. The loop now goes over every
piece, skipping those not at top priority.
