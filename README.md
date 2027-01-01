# TMPlayer for Windows, in Rust

A player for the videos already in your own Telegram chats. This is the Windows desktop app of
[TMPlayer](https://github.com/JittoJoseph/TMPlayer), written again from nothing in Rust so that a
video stays smooth in fullscreen, on a 4K screen, and while the window moves between screens.

It has no server and no catalogue: it signs in to Telegram on your PC and lists the videos in the
chats you are in. See [tmplayer.org/legal](https://tmplayer.org/legal).

## Get it

[Download the latest version](https://github.com/JittoJoseph/tmplayer-rs/releases/latest) for Windows
10 or 11, unpack the zip to a folder of your own and open `TMPlayer.exe`. Windows may ask once, since
the program has no paid certificate.

From then on it updates itself: it asks GitHub for a newer version at the start and every six hours,
downloads it in the background, and puts it in place the next time it starts. The Update button at
the top does that at once. Updates are signed, and one that does not start is taken back.

## What it does

- Opens like a TV app: a large banner, rows of posters, and a page for every title with its
  episodes, its versions, its cast and what is like it.
- Puts what you have in rows by genre and language, and suggests from it by what you watched. That
  is worked out on your PC. Browse narrows everything by kind, genre and language together.
- Works from the sofa: arrows, Enter and Esc reach everything.
- Signs in with a QR code or a phone number. If TMPlayer is already on the PC, its sign in is used.
- Brings copies of one title together and episodes into series, by reading their file names.
- Searches all your chats at once. The videos of a single chat are under Settings, Telegram.
- Streams from Telegram while it downloads, seeks anywhere, and continues where you stopped.
- Shows a picture of the place under the pointer on the seek bar, also while it still streams.
- Goes on to the next episode, and offers to skip an intro that is marked as a chapter.
- Opens the episodes of a series over the video (the button beside the sound track, or E): a season at
  a time, with what was seen and how much of the rest is left.
- Plays with [mpv](https://mpv.io): hardware decoding, HDR tone mapping, ASS subtitles, several sound tracks.
- Keeps streamed videos up to a limit (2 GB to start with) and deletes the oldest past it.
- Saves a video to a folder of yours when you ask: right-click it, or More while it plays.
- Plays on a television in your network that knows DLNA. Windows asks once whether TMPlayer may be
  reached from the network; without that the television cannot fetch the video.
- Finds subtitles at OpenSubtitles, with a free key of your own.
- Keeps My List and what you watched, for one person and one Telegram account.

Not here, and in the original: Android, TV, web, macOS and Linux, sync between devices, several
Telegram accounts, Chromecast, translations.

### Artwork

Posters and descriptions come from TMDB. This product uses the TMDB API but is not endorsed or
certified by TMDB. The title and year read from a file name are looked up, nothing else. Without a
key of your own that goes by way of the original project's server at tmplayer.org; with a free key
from [themoviedb.org](https://www.themoviedb.org/settings/api), put in Settings, it goes straight to
TMDB. Settings can also turn it off.

## Build

Needs Windows 10 or 11, Rust, and the Visual Studio C++ build tools.

```powershell
.\scripts\fetch-natives.ps1   # libmpv and TDLib, pinned and hash-checked, into .\natives
```

Put an API pair from [my.telegram.org](https://my.telegram.org) in `local.properties`, which git ignores:

```
TG_API_ID=...
TG_API_HASH=...
```

`TMDB_API_KEY` and `OPENSUBTITLES_API_KEY` may stand there too. They become part of the program,
so anyone who has it can read them.

```powershell
cargo run --release
cargo test
.\scripts\package.ps1                          # .\dist\TMPlayer, ready to copy anywhere
.\scripts\package.ps1 -InstallTo D:\Apps\TMPlayer-rs
```

To work on it: `--offline` shows the list of the last run without going to Telegram, `--home <folder>`
keeps settings and history elsewhere, and `--aside` opens the window out of sight without taking
the focus, for a script to drive. With `TMPLAYER_LOG=debug` set, the log says more about streaming.

`--updates <folder>` takes releases from a folder, as `package.ps1 -Release` makes one in `.\dist\release`.

### A new version

```powershell
.\scripts\release.ps1 0.5.1
```

That tests, commits and tags it. GitHub builds the tag and publishes the release, with the API pair
and the signing key from the repository's secrets `TG_API_ID`, `TG_API_HASH` and `UPDATE_KEY`. The
signing key is also in `release.key`, which git ignores. Keep a copy of it: without it no installed
app takes an update again. A fork makes its own with
`cargo run --release --example sign -- new release.key` and puts what that prints in `assets/update.pub`.

How it is put together, and why: [docs/architecture.md](docs/architecture.md).

## Licence

GPL 3, like TMPlayer. The typeface is [Manrope](https://github.com/sharanda/manrope), under the SIL
Open Font License. libmpv, FFmpeg and TDLib come under their own licences.
