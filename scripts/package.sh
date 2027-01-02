#!/bin/bash
# Builds TMPlayer.app for macOS in ./dist.
#   --release   also puts the disk image, and the package installed copies update themselves from,
#               in ./dist/release. scripts/sign.ps1 signs the list that goes with it.
set -euo pipefail
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)
[ -f natives/libmpv.2.dylib ] || scripts/fetch-natives.sh

export MACOSX_DEPLOYMENT_TARGET=26.0
cargo build --release --locked

app=dist/TMPlayer.app
rm -rf ./dist/TMPlayer.app
mkdir -p $app/Contents/{MacOS,Frameworks,Resources}
sed "s/@VERSION@/$version/" packaging/macos/Info.plist > $app/Contents/Info.plist
plutil -lint -s $app/Contents/Info.plist
cp target/release/tmplayer $app/Contents/MacOS/TMPlayer
cp natives/*.dylib $app/Contents/Frameworks/
cp packaging/macos/tmplayer.icns $app/Contents/Resources/
cp LICENSE $app/Contents/Resources/LICENSE.txt
cp packaging/third-party.txt $app/Contents/Resources/THIRD-PARTY.txt

# Everything it loads is in it, or is part of macOS.
for f in $app/Contents/MacOS/TMPlayer $app/Contents/Frameworks/*.dylib; do
  while read -r needs _; do
    case $needs in
      /usr/lib/* | /System/*) ;;
      @loader_path/* | @rpath/*) [ -f "$app/Contents/Frameworks/${needs##*/}" ] || { echo "$f needs $needs, which is not there" >&2; exit 1; } ;;
      *) echo "$f needs $needs, which other Macs do not have" >&2; exit 1 ;;
    esac
  done < <(otool -L "$f" | tail -n +2)
done

# Signed for its own integrity, by nobody Apple knows: that takes a paid account.
xattr -cr $app
codesign --force --sign - $app/Contents/Frameworks/*.dylib
codesign --force --sign - $app
codesign --verify --deep --strict $app
echo "Packaged in $app"
[ "${1:-}" = --release ] || exit 0

rm -rf ./dist/release
mkdir -p dist/release
name=TMPlayer-$version-macos-arm64
ditto -c -k --keepParent $app "dist/release/$name.zip"

if [ ! -x tools/dmg/bin/dmgbuild ]; then
  python3 -m venv tools/dmg
  tools/dmg/bin/pip install -q --require-hashes --only-binary :all: -r packaging/macos/requirements.txt
fi
# One picture for both kinds of screen.
tiffutil -cathidpicheck packaging/macos/dmg.png packaging/macos/dmg@2x.png -out dist/dmg.tiff
tools/dmg/bin/dmgbuild -s packaging/macos/dmg.py -D app=$app -D icon=packaging/macos/tmplayer.icns -D background=dist/dmg.tiff TMPlayer "dist/release/$name.dmg"
hdiutil verify -quiet "dist/release/$name.dmg"
ls -l dist/release
