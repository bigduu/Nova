#!/usr/bin/env bash
# Wrap the same signed Nova.app as the ZIP without modifying its sealed contents.
set -euo pipefail

if [[ $# != 2 || ! "$2" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$ ]]; then
  echo "usage: $0 <directory-containing-Nova.app> <version>" >&2
  exit 2
fi
directory="$(cd "$1" && pwd)"
version="$2"
name="nova-v${version}-universal-apple-darwin-development-app.dmg"
stage="$(mktemp -d "$directory/.nova-dmg.XXXXXX")"
trap 'rm -rf "$stage"' EXIT
root="$stage/volume"
app="$root/Nova.app"
binary="$app/Contents/MacOS/nova"

mkdir "$root"
ditto "$directory/Nova.app" "$app"
ln -s /Applications "$root/Applications"
codesign --verify --deep --strict "$app"
for arch in arm64 x86_64; do
  lipo "$binary" -verify_arch "$arch"
done
if [[ "$(plutil -extract CFBundleIdentifier raw "$app/Contents/Info.plist")" != com.zenith.nova ||
      "$(plutil -extract NovaReleaseVersion raw "$app/Contents/Info.plist")" != "$version" ||
      "$("$binary" --version)" != "nova $version" ]]; then
  echo "error: staged Nova.app identity or version does not match $version" >&2
  exit 1
fi
"$binary" mcp --help >/dev/null

hdiutil create -quiet -volname "Nova $version (Development)" -srcfolder "$root" \
  -fs HFS+ -format UDZO "$stage/$name"
hdiutil verify -quiet "$stage/$name"
(cd "$stage" && shasum -a 256 "$name" > "$name.sha256")
mv "$stage/$name" "$stage/$name.sha256" "$directory/"
echo "Built DEVELOPMENT ONLY disk image: $directory/$name"
