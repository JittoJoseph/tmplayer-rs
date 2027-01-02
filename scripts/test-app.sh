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

# Whether the middle of the screen shows more than one colour.
picture() {
  sips -s format bmp "$1" --out "$home/screen.bmp" >/dev/null
  python3 - "$home/screen.bmp" <<'PY'
import struct, sys
b = open(sys.argv[1], 'rb').read()
start, (w, h), bits = struct.unpack_from('<I', b, 10)[0], struct.unpack_from('<ii', b, 18), struct.unpack_from('<H', b, 28)[0]
n, h = bits // 8, abs(h)
row = (w * n + 3) // 4 * 4
seen = {bytes(v >> 5 for v in b[start + y * row + x * n:][:3]) for y in range(h * 3 // 10, h * 7 // 10, 7) for x in range(w * 3 // 10, w * 7 // 10, 7)}
print(f'{len(seen)} colours')
sys.exit(len(seen) < 5)
PY
}

for how in $HOW; do
  for n in 1 2 3 4 5 6; do
    h=$(mktemp -d); more=()
    [ $how = software ] && echo '{"settings":{"software_decoding":true}}' > "$h/data.json"
    [ $how = dumb ] && more=(--mpv-gpu-dumb-mode=yes)
    TMPLAYER_LOG=debug /Applications/TMPlayer.app/Contents/MacOS/TMPlayer --home "$h" --own-session --bench "$2" --overlay --from 3 --seconds 1 ${more[@]+"${more[@]}"} > "$shots/out.txt" 2>&1 &
    app=$!
    sleep 4; screencapture -x "$shots/$how-$n.png"
    for _ in $(seq 20); do kill -0 $app 2>/dev/null || break; sleep 1; done
    kill $app 2>/dev/null || true
    echo "TRY $how $n screen: $(picture "$shots/$how-$n.png" || true) surfaces: $(grep -o 'colours [0-9]*' "$h/tmplayer.log" | sort | uniq -c | tr '\n' ';')"
    grep probe "$h/tmplayer.log" | sed -n '4p' || true
    cp "$h/tmplayer.log" "$shots/$how-$n.log"
  done
done
cp "$home/tmplayer.log" "$shots/" 2>/dev/null || true
