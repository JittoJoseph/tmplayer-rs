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
sleep 6
pgrep -x TMPlayer >/dev/null || { log; echo 'TMPlayer ended by itself' >&2; exit 1; }
screencapture -x "$shots/app.png" || true
ok 'it opens from Applications'
osascript -e 'tell application id "org.tmplayer.rs" to quit' >/dev/null 2>&1 || pkill -TERM -x TMPlayer
for _ in $(seq 20); do pgrep -x TMPlayer >/dev/null || break; sleep 0.5; done
if pgrep -x TMPlayer >/dev/null; then log; echo 'it did not quit' >&2; exit 1; fi
ok 'it quits'

# Whether the middle of the screen shows the whole test picture, which has next to no black there.
# Parts that were not drawn are black.
picture() {
  sips -s format bmp "$1" --out "$shots/check.bmp" >/dev/null
  python3 -I - "$shots/check.bmp" <<'PY'
import struct, sys
b = open(sys.argv[1], 'rb').read()
start, (w, h), bits = struct.unpack_from('<I', b, 10)[0], struct.unpack_from('<ii', b, 18), struct.unpack_from('<H', b, 28)[0]
n, h = bits // 8, abs(h)
row = (w * n + 3) // 4 * 4
seen = [max(b[start + y * row + x * n:][:3]) < 8 for y in range(h * 3 // 10, h * 7 // 10, 7) for x in range(w * 3 // 10, w * 7 // 10, 7)]
black = 100 * sum(seen) / len(seen)
print(f'{black:.1f}% black')
sys.exit(black > 15)
PY
  rm -f "$shots/check.bmp"
}

if [ -n "${2:-}" ]; then
  /Applications/TMPlayer.app/Contents/MacOS/TMPlayer --home "$home" --own-session --bench "$2" --overlay --seconds 3 > "$shots/bench.txt" 2>&1 &
  app=$!
  for i in 1 2 3; do sleep 3; screencapture -x "$shots/playing-$i.png"; done
  for _ in $(seq 60); do kill -0 $app 2>/dev/null || break; sleep 1; done
  if kill -0 $app 2>/dev/null; then kill $app; log; echo 'the benchmark did not end' >&2; exit 1; fi
  wait $app || { cat "$shots/bench.txt"; log; exit 1; }
  # These Macs have no graphics chip for OpenGL: how smooth it is says little about a real one.
  cat "$shots/bench.txt"
  for i in 1 2 3; do picture "$shots/playing-$i.png" || { log; echo 'the video cannot be seen whole' >&2; exit 1; }; done
  ok 'it plays, and the video is seen'
fi
if [ -n "${2:-}" ]; then
  # Hidden for a while, shown again, and paused with the key for it on a keyboard.
  quiet=$(mktemp -d)
  open -n --env TMPLAYER_LOG=debug /Applications/TMPlayer.app --args "$PWD/$2" --home "$quiet" --own-session --offline --mpv-mute=yes
  sleep 1; app=$(pgrep -x TMPlayer)
  show() { osascript -e "tell application \"System Events\" to set visible of (first process whose unix id is $app) to $1" || true; }
  sleep 2; show false; sleep 3; show true; sleep 2
  screencapture -x "$shots/back.png"
  pressed() { grep -q 'pressed outside the window' "$quiet/tmplayer.log"; }
  swift - <<'SWIFT' || true
import AppKit
print("may press keys:", CGPreflightPostEventAccess())
for down in [10, 11] {
  let e = NSEvent.otherEvent(with: .systemDefined, location: .zero, modifierFlags: .init(rawValue: UInt(down << 8)), timestamp: 0, windowNumber: 0, context: nil, subtype: 8, data1: (16 << 16) | (down << 8), data2: -1)
  print("event:", e?.cgEvent != nil)
  e?.cgEvent?.post(tap: .cghidEventTap)
  usleep(50000)
}
usleep(200000)
SWIFT
  sleep 1
  if ! pressed; then
    echo 'the key did not arrive; through the Control Center'
    osascript <<'APPLE' || true
tell application "System Events" to tell process "ControlCenter"
  set found to {}
  repeat with m in menu bar items of menu bar 1
    set end of found to (description of m & " / " & (value of attribute "AXIdentifier" of m))
  end repeat
  log found
  click (first menu bar item of menu bar 1 whose value of attribute "AXIdentifier" contains "now-playing" or description contains "Now Playing")
  delay 1.5
  log (entire contents of window 1)
end tell
APPLE
    screencapture -x "$shots/center.png"
  fi
  sleep 5; screencapture -x "$shots/key.png"
  osascript -e 'tell application id "org.tmplayer.rs" to quit' >/dev/null 2>&1 || kill -TERM $app
  for _ in $(seq 20); do pgrep -x TMPlayer >/dev/null || break; sleep 0.5; done
  cp "$quiet/tmplayer.log" "$shots/quiet.log"
  grep -E 'pictures a second|not followed|unseen|pressed' "$shots/quiet.log" || true
  grep -qE ' [1-9][0-9]* unseen' "$shots/quiet.log" || { echo 'it draws while nobody sees it'; exit 1; }
  grep -q 'pressed outside the window: Toggle' "$shots/quiet.log" || { echo 'the key for pausing does nothing'; exit 1; }
  grep -q 'not followed' "$shots/quiet.log" || { echo 'it follows the screen while it is paused'; exit 1; }
  ok 'hidden it rests, and the key pauses it'
fi
cp "$home/tmplayer.log" "$shots/" 2>/dev/null || true
