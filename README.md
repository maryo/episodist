# Episodist

Renames TV episodes (and their subtitles) using [TVmaze](https://www.tvmaze.com) – no API key needed.

![Episodist on Windows: a season from Downloads, renamed and moved into the library](docs/screenshot.png)

On Windows it is a window (WinUI 3), also opened from Explorer's context menu on videos,
subtitles or folders: the new names side by side with the current ones, moving into the library
(`Show\Season N\`), the languages of subtitles inside the videos, missing subtitles found on
titulky.com and OpenSubtitles, and their timing checked and fixed against the video's own.
It is also a command line tool (Windows and Linux):

```
episodist rename "E:\TV Shows\Nocturne"        # preview, then asks
episodist rename -n <paths>                    # preview only
episodist rename -y <paths>                    # rename without asking
episodist rename -f 2 <paths>                  # format number 2 (see `episodist formats`)
episodist rename -f "{show} {season}x{episode:2}" <paths>
episodist formats                              # list formats, rendered on an example
```

Works with any layout: `Show\Season 1\…`, `Show\S01\…`, `Show\1. série\…`, a show folder
without seasons, a Downloads folder full of releases, release folders (`Show.S01.1080p…\`).

Show name, in order: show folder above a season folder → name before `S01E05` in the file name
(year split off) → release folder → parent folder. Ambiguous names are resolved by the exact
name/year, by titles of episodes already in the folder, or by asking (the choice is remembered).

Season: `S01E05` in the name → season folder → the show's only season → the season whose
episode of that number has the title found in the file name.

Safety: nothing is overwritten; episodes whose title is not known yet are skipped; names that
differ only in letter case / punctuation are kept (`--exact` to change that); a file whose name
contains the title of a *different* episode is skipped ("check the numbering").

Settings: `%APPDATA%\episodist\config.json` (Linux: `~/.config/episodist/config.json`) – last
used format, own formats, Windows-compatible names, subtitle language code (keep/remove),
extra season folder patterns, extra episode regexes, remembered shows.

License: GPL-3.0-or-later.

## Building

Everything builds in Docker (one Linux image, also usable in CI):

```sh
build/build.sh windows   # → target/docker/x86_64-pc-windows-msvc/release/episodist.exe
build/build.sh linux     # → target/docker/release/episodist
```

The Windows build uses [cargo-xwin](https://github.com/rust-cross/cargo-xwin) (MSVC target, `lld-link`).
It downloads the MSVC CRT and Windows SDK into the `episodist-xwin` Docker volume; they are not
baked into the image, because Microsoft's license does not allow redistributing them.
