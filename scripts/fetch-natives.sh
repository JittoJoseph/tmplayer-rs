#!/bin/bash
# Downloads the native libraries TMPlayer loads at run time into ./natives, for macOS on Apple silicon.
# They come from public registries at a pinned version and are refused if the hash differs. The same
# TDLib as on Windows, see fetch-natives.ps1. libmpv is newer here: before 0.6.0 it has no sound on macOS 27.
set -euo pipefail
cd "$(dirname "$0")/.."

mpv_url=https://repo1.maven.org/maven2/org/openani/mediamp/mediamp-mpv-runtime-macos-arm64/0.6.0/mediamp-mpv-runtime-macos-arm64-0.6.0.jar
mpv_sha256=c78f9153037af9839f692ae61188bf4298a4b56b0d8d0fddbc58d1fdb07ff8e0
td_url=https://registry.npmjs.org/@prebuilt-tdlib/darwin-arm64/-/darwin-arm64-0.1008070.0.tgz
td_sha512=0a7e3f7e48131bb35bdea7594e5ad1268a7aa7e0b6de389159b21c757a1eea146c2f2ed86947868378127cb9dd1029265e2cea979ce12fc6b14c8dbbee556ffa

# By the names they look for each other by. The rest of the package is second names of the same
# files, and a bridge to Java.
wanted=(mpv.2 ass.9 avcodec.62 avdevice.62 avfilter.11 avformat.62 avutil.60 swresample.6 swscale.9
  placebo.351 shaderc_shared.1 vulkan.1.4.326 lcms2.2 freetype.6 fribidi.0 harfbuzz.0 unibreak.6
  glib-2.0.0 graphite2.3.3.1 intl.8 pcre2-8.0 png16.16)

tmp=$(mktemp -d)
trap 'rm -rf "${tmp:?}"' EXIT
mkdir -p natives

curl -fsSL --retry 3 "$mpv_url" -o "$tmp/mpv.jar"
echo "$mpv_sha256  $tmp/mpv.jar" | shasum -a 256 -c - >/dev/null || { echo 'libmpv: the download does not match its pinned hash' >&2; exit 1; }
unzip -joq "$tmp/mpv.jar" '*.dylib' -d "$tmp/mpv"
for name in "${wanted[@]}"; do cp "$tmp/mpv/lib$name.dylib" natives/; done

curl -fsSL --retry 3 "$td_url" -o "$tmp/td.tgz"
echo "$td_sha512  $tmp/td.tgz" | shasum -a 512 -c - >/dev/null || { echo 'TDLib: the download does not match its pinned hash' >&2; exit 1; }
tar -xzf "$tmp/td.tgz" -C "$tmp" package/libtdjson.dylib
cp "$tmp/package/libtdjson.dylib" natives/
echo "$(ls natives/*.dylib | wc -l | tr -d ' ') libraries in natives"
