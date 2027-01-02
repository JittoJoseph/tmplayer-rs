# Working on this repository

Read [docs/architecture.md](docs/architecture.md) before touching `gfx`, `mpv`, `stream` or `app`.

- **Never copy a frame.** The video goes from the decoder to the screen on the GPU. A change that
  reads it back, or draws it inside the UI, brings back the lag this app was written to end.
- **The UI thread never waits.** No `Mpv::get`, `Td::call`, file or network work from a frame.
  (`Mpv::get` is for the benchmark and tests.)
- **Draw when something changed.** Ask for a repaint at a time, never on every frame.
- **What comes from Telegram is a stranger's.** Names, captions, sizes, ids and file names are
  checked where they enter, and every parser has a test with garbage in it.
- **The session is shared with the other TMPlayer.** Never open it in both, never delete from its
  folders what this app did not put there, and never run TDLib at another version on it.
- **Secrets stay in `local.properties` and `release.key`.** Never print or commit them.
- **Two systems.** What only Windows or macOS has goes in `src/os`, with the same function in both
  files. Here is a check of the Mac side on Windows that needs no Mac, all but the linking:
  `cargo check --target aarch64-apple-darwin`, with `CC_aarch64_apple_darwin` set to any program that
  makes an empty file. Pushing a branch builds, tests and opens both on GitHub.
- **Titles only.** A video that is no title has no place on any page.
- **Few comments.** One only where the code cannot say it: what would break, or what a system does
  oddly. One or two lines, and none that repeats the code.
- **Writing:** no em dashes or en dashes anywhere. In what people read, it is a "video".
- **Before a commit:** `cargo test`, no warnings, and for anything near playback the benchmark:

```powershell
.\target\release\tmplayer.exe --home D:\Temp\tmrs --own-session --bench some.mkv --overlay
```
