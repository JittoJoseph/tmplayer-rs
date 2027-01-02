#!/bin/bash
# Puts the disk image through what people do with it: open it, drag TMPlayer out, start it, play a
# video. For a Mac that is thrown away afterwards.
#   scripts/test-app.sh <folder for pictures> [video]
set -euo pipefail
[ -n "${CI:-}" ] || { echo 'This puts TMPlayer in Applications. It is for GitHub only.' >&2; exit 1; }
cd "$(dirname "$0")/.."
shots=$1
mkdir -p "$shots"
dmg=$(ls dist/release/*.dmg)
ok() { echo "ok: $1"; }

hdiutil attach -nobrowse -noautoopen -mountpoint /tmp/tmplayer-dmg "$dmg" >/dev/null
[ -L /tmp/tmplayer-dmg/Applications ] && [ -f /tmp/tmplayer-dmg/.DS_Store ]
ok 'the disk image opens, with the way to Applications'
open /tmp/tmplayer-dmg && sleep 4 && screencapture -x "$shots/dmg.png" || true
osascript -e 'tell application "Finder" to close every window' >/dev/null 2>&1 || true
ditto /tmp/tmplayer-dmg/TMPlayer.app /Applications/TMPlayer.app
hdiutil detach /tmp/tmplayer-dmg -quiet || hdiutil detach /tmp/tmplayer-dmg -force -quiet
codesign --verify --deep --strict /Applications/TMPlayer.app
ok 'the app is whole after it was copied'

home=$(mktemp -d)
log() { cat "$home/tmplayer.log" 2>/dev/null || true; }
open -n /Applications/TMPlayer.app --args --offline --home "$home"
sleep 10
pgrep -x TMPlayer >/dev/null || { log; echo 'TMPlayer ended by itself' >&2; exit 1; }
screencapture -x "$shots/app.png" || true
ok 'it opens from Applications'
osascript -e 'tell application id "org.tmplayer.rs" to quit' >/dev/null 2>&1 || pkill -TERM -x TMPlayer
for _ in $(seq 20); do pgrep -x TMPlayer >/dev/null || break; sleep 0.5; done
if pgrep -x TMPlayer >/dev/null; then log; echo 'it did not quit' >&2; exit 1; fi
ok 'it quits'

if [ -n "${2:-}" ]; then
  /Applications/TMPlayer.app/Contents/MacOS/TMPlayer --home "$home" --own-session --bench "$2" --overlay --seconds 4 > "$shots/bench.txt" 2>&1 &
  app=$!
  for i in 1 2 3 4; do sleep 5; screencapture -x "$shots/playing-$i.png" || true; done
  for _ in $(seq 60); do kill -0 $app 2>/dev/null || break; sleep 1; done
  if kill -0 $app 2>/dev/null; then kill $app; log; echo 'the benchmark did not end' >&2; exit 1; fi
  wait $app || { cat "$shots/bench.txt"; log; exit 1; }
  cat "$shots/bench.txt"
  ok 'it plays'
fi
cp "$home/tmplayer.log" "$shots/" 2>/dev/null || true
