# How it is put together

## Why the picture stays smooth

The Kotlin app copies every frame from the graphics chip to memory and back, then draws it in the
same pass as its buttons. At 3840x2160 one frame is 33 MB, so the cost grows with the window.

Here the window is a [DirectComposition](https://learn.microsoft.com/en-us/windows/win32/directcomp/directcomposition-portal) tree of two layers:

```
window (no surface of its own)
 +- video   mpv's own swap chain, drawn by mpv's thread at the video's pace
 +- UI      ours, transparent, drawn only when something on it changes
```

- mpv runs with `d3d11-output-mode=composition` and hands over its swap chain. Frames are decoded
  with D3D11VA and stay on the graphics chip. Nothing of ours runs per frame.
- When the controls hide, the UI layer leaves the tree.
- On a resize, a move to another screen or a switch to fullscreen, mpv gets the new size at once.
  Until its next frame is that large, the layer is stretched to fit, so the edge never shows.
- mpv is told the refresh rate of the screen the window is on.

### On a Mac

The same two layers, as Core Animation has them: `gfx_mac.rs` paints the UI with Metal, and
`video_mac.rs` shows the video. The libmpv there is for Mac has no surface of its own to hand over,
so a thread of ours lets it draw with OpenGL into an IOSurface, graphics memory that the compositor
shows as it is. VideoToolbox decodes into the same kind of memory, so still nothing is copied. HDR
is toned down to what an ordinary screen shows.

What IINA, mpv's own window and VLC taught, and where it is:

- mpv paces the picture by the screen's refreshes, and a display link tells it of each. Three seconds
  after the last frame the link stops, so a paused video or the home screen wakes nothing
  (`Painter::rest`).
- The rate is asked for again when the link sees another one: the same screen can be set to it.
- While the window is hidden, frames are taken from mpv and not drawn. Sound and clock go on.
- In a new size the last picture keeps its shape until the next one is there.
- Keys on the keyboard and on headphones, and the Control Center, go through macOS' MediaPlayer
  (`os/media.rs`). macOS counts on by itself, so it is told only what it cannot know.
- A Mac that goes to sleep pauses the video.
- Without a graphics chip, as in a virtual machine, mpv draws in its simple way: its usual shaders
  leave out parts of the picture there.

What else differs between the systems is in `os/`, and nowhere else: folders, the window's frame,
power, fonts. `update/` has how each of them is replaced.

## The parts

| File | What it is |
|---|---|
| `app.rs` | The window and its event loop. The only place where the parts meet. |
| `gfx.rs` | Direct3D 11, the two layers, and the painter for the UI's triangles. |
| `gfx_mac.rs`, `video_mac.rs` | The same for macOS, with Metal and Core Animation. |
| `os/` | What only one system has. Both files have the same functions. |
| `mpv.rs` | libmpv, loaded at run time. Properties are observed into a `State`; nothing is asked for. |
| `stream.rs` | The `tg://` protocol: mpv reads a file TDLib is still downloading. |
| `peek.rs` | The small pictures over the seek bar, made by a second libmpv. |
| `td.rs` | TDLib's JSON interface: one receiving thread, answers matched by id. |
| `core.rs` | Everything Telegram: sign in, chats, lists, downloads, the cache. No UI in it. |
| `store.rs` | Settings and history in one JSON file, written whole and renamed into place. |
| `media.rs` | A Telegram message into a video, with every field checked. |
| `names.rs` | A file name or caption into a title, a year, a season and an episode. |
| `shelf.rs` | Videos into titles: copies together, episodes in order, what to play next. |
| `rows.rs` | Titles into rows: genres, languages, ratings, and what was watched. No UI in it. |
| `send.rs` | Forwarding to another chat: which copy of what, in which order, and the job that outlives a restart. |
| `web.rs` | HTTPS with limits on size and time, and plain HTTP for devices in the house only. |
| `meta.rs` | TMDB: posters, descriptions, episodes and cast, kept on disk. |
| `subs.rs` | OpenSubtitles: what there is for a video, and one of them. |
| `cast.rs` | DLNA: finds televisions, steers one, and serves it the video from `stream.rs`. |
| `images.rs` | Pictures, decoded off the UI thread, the least recently seen ones dropped. |
| `ui/mod.rs` | The pages and the way between them, the top bar, rows and cards, keyboard focus. |
| `ui/home.rs`, `title.rs`, `library.rs`, `settings.rs`, `player.rs` | One page each, or a few alike, in [egui](https://github.com/emilk/egui). |
| `ui/send.rs` | The cards that ask what to send and where to, and the panel with how far it is. |
| `ui/motion.rs` | How things come and go: the curves, one page giving way to the next. |
| `ui/parts.rs`, `theme.rs` | The pieces they are made of: colours, type, buttons, cards, fades. |
| `update.rs` | New versions: looked for, fetched, checked, put in place, and taken back. |
| `update/files.rs`, `update/bundle.rs` | The same, for a folder on Windows and for `TMPlayer.app`. |
| `bench.rs` | `--bench`: plays through both screens, in a window and fullscreen, and counts. |

## Threads

The UI thread never waits for anything. mpv has its own threads. TDLib has one that receives. mpv's
reader blocks in `stream.rs` on a condition that TDLib's file updates signal. Sending has one that
may wait for TDLib. Each of them wakes the window with one event, however much happened.

## Streaming

`Stream` keeps TDLib downloading from where mpv reads, far enough for 3 minutes of playback and
within 48 to 512 MB, and moves the download when the viewer jumps. A file id is only good for one
run of TDLib, so a video is always fetched again by chat and message before it plays.

A file that TDLib counts on can be gone, emptied by hand or by the other app. The reader then asks
for it again, which makes TDLib look for itself and start over.

## Pictures over the seek bar

`peek.rs` starts a second libmpv with the first look and lets it go after twenty seconds without
one. It has no sound, no subtitles and no cache, decodes on two processor threads, and jumps to the
nearest keyframe and no further, with the loop filter off. mpv draws the frame into memory at 448
pixels wide. That takes about 10 ms for 1080p and 130 ms for 4K in 10 bits, and no frame of the
video itself is lost to it, since the graphics chip has no part in it. Pictures stand for 1 to 15
seconds each, 90 are kept, and only the place the pointer is at now is worked on.

TDLib writes a file at one place at a time, so a look at a part that is not there yet has to borrow
the download. That happens only when the pointer rests, and only when playback has eleven seconds on
disk. It gets 2 MB at a time, and the download then goes back to where playback needs it. A reader
that runs dry takes it back at once. When nothing can be had, the time is shown alone.

mpv draws HDR into memory as it is and cannot turn a picture there, so `peek.rs` does both itself.

## Titles and artwork

Everything is read from names: Telegram has no titles. `names.rs` only calls something a title when
there is good reason to, such as a year, a season or a quality. The rest is not shown: TMPlayer is
for titles only. `meta.rs` then looks the title up and takes an answer only when name and year
agree, since a wrong poster is worse than none.

## Getting around with the keys

egui moves the focus to what lies within a quarter circle of it. On a page of rows there may be
nothing there, so up and down are worked out here: the nearest row, then what is closest in it.
Left and right stay within a row. The view follows whatever the keys arrive at.

## Motion

Nothing appears or goes in a single frame. Whatever can be there or not asks `motion::ease` how
much of it is, and is drawn while that is more than nothing, so it can turn around halfway. What
is on its way out takes no clicks and no keys.

- **Pages.** The shapes of the last frame of the old page are kept and drawn once more, fainter
  each time, over the new one. The new one is the real one from its first frame on.
- **Videos.** The title's picture goes dark while a video opens, and lifts from it once there is a
  frame. On the way out it goes dark with the controls as they were. Windows then leaves fullscreen.
  A Mac stays in it, since macOS would shrink a black window for a second or more.
- **Subtitles** move up with the controls, half a percent at a time.
- **At rest nothing is drawn.** `motion` asks for the next frame only until it has arrived.
- **Reduced motion** in the system's settings makes every one of these take no time.

## Casting

The television is told an address on this PC, which only its own IP may open and which holds a
random part. What devices say of themselves is not trusted: a description and a control address
must be on the machine that answered, and that must be in a private network.

## Updates

A release on GitHub has the package as a zip, the program alone, and `update.json`: every file with
its size and hash, signed with Ed25519. The public half of the key is in the program, so neither a
changed file nor someone else with access to the releases page gets anything installed. An older
version is never taken.

The app fetches the program alone when no library changed, which is 14 MB in place of 40. Files wait
in `.update\new` in the app's own folder and are checked once more before they go in. Windows lets
the files of a running program be renamed, so the old ones move to `.update\old` and the new ones
take their names, the program last. No installer or script is needed.

A version that twice does not reach eight seconds or an orderly end is replaced by the one before it,
and not taken again. No download starts while a video plays.

## Sending

A job stands in the settings file: what is left, in lots of up to 50 from one chat, and how many went.
One thread in `core.rs` takes a lot at a time. It writes down that a request is on its way before it
asks, so after a crash or a close it first looks in the other chat for what arrived, and nothing goes
twice. The newest 50 titles go last and in the order of the library; the rest goes in as few requests
as it can. When Telegram asks for a break it is kept to the second, and the pauses after it are longer.

## The session

With TMPlayer on the PC, its TDLib database is used in place, after one copy is put aside in
`%LOCALAPPDATA%\TMPlayer-rs\session-before-first-use`. TDLib locks it, so only one of the two apps
can be open; the second says so. History of the other app is read once and never written.

## Where the ideas came from

- [Immersive lists](https://developer.android.com/design/ui/tv/guides/components/immersive-list) and
  [layouts](https://developer.android.com/design/ui/tv/guides/styles/layouts) for Android TV
- [Designing for tvOS](https://developer.apple.com/design/human-interface-guidelines/designing-for-tvos)
  and its [lockups](https://developer.apple.com/design/human-interface-guidelines/lockups), Apple
- [mpv's manual](https://mpv.io/manual/stable/): composition output, `display-swapchain`, `video-sync`
- [mpv discussion 17124](https://github.com/mpv-player/mpv/discussions/17124): embedding through a swap chain
- [Composition swap chains](https://learn.microsoft.com/en-us/windows/win32/comp_swapchain/comp-swapchain)
  and [multiplane overlays](https://learn.microsoft.com/en-us/windows-hardware/drivers/display/multiplane-overlay-support), Microsoft
- [TDLib `downloadFile`](https://core.telegram.org/tdlib/docs/classtd_1_1td__api_1_1download_file.html): offsets and priorities
- [thumbfast](https://github.com/po5/thumbfast) and [IINA](https://github.com/iina/iina): pictures for the
  seek bar, and what to switch off to make one fast
- [Nami](https://github.com/subdiox/nami), [Mio](https://github.com/AobaRino/Mio) and
  [coaxn](https://github.com/jonocairns/coaxn): players with mpv under a separate UI

## What people download

| | Windows | Mac |
|---|---|---|
| To install | A setup file, by Inno Setup | A disk image, by dmgbuild |
| Goes to | `%LOCALAPPDATA%\Programs\TMPlayer` | Applications |
| Updates by | `update.json`: the files that differ | `update-macos-arm64.json`: the whole app |

Setup installs for one user, without an administrator, because the app replaces its own files when it
updates itself. The app then tells Windows' list of apps its new version. A Mac app is one signed
thing, so it is fetched and swapped whole. Installed apps ask for these files by name: never rename them.

Neither is signed with a paid certificate. The lists of files are signed with the project's own key,
and the app takes an update from nobody else.
