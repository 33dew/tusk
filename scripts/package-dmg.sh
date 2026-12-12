#!/bin/sh
set -eu

ROOT=$(cd "$(dirname "$0")/.." && pwd)
APP="$ROOT/target/release/Tusk.app"
VERSION=${VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -n 1)}
DIST="$ROOT/target/dist"
NAME="Tusk-$VERSION"

[ -d "$APP" ] || { echo "Run scripts/bundle-macos.sh first" >&2; exit 1; }

rm -rf "$DIST"
mkdir -p "$DIST/stage"
cp -R "$APP" "$DIST/stage/"
ln -s /Applications "$DIST/stage/Applications"
hdiutil create -volname "Tusk $VERSION" -srcfolder "$DIST/stage" -fs HFS+ -format UDZO -ov "$DIST/$NAME.dmg" >/dev/null
rm -rf "$DIST/stage"
(cd "$ROOT/target/release" && ditto -c -k --keepParent Tusk.app "$DIST/$NAME.zip")
(cd "$DIST" && shasum -a 256 "$NAME.dmg" "$NAME.zip" > SHA256SUMS)

echo "$DIST/$NAME.dmg"
