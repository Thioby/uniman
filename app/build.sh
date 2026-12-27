#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

# SwiftUI's macros (@State etc.) need Xcode's toolchain; Command Line Tools alone fails to load them.
if [ -z "${DEVELOPER_DIR:-}" ] && [ -d /Applications/Xcode.app/Contents/Developer ]; then
    export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
fi

cargo build --release
swift build --package-path app -c release

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
bundle=target/Uniman.app
rm -rf "$bundle"
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Helpers" "$bundle/Contents/Resources"
cp app/.build/release/UnimanApp "$bundle/Contents/MacOS/UnimanApp"
cp app/AppIcon.icns "$bundle/Contents/Resources/AppIcon.icns"
cp -R app/.build/release/UnimanApp_UnimanKit.bundle "$bundle/Contents/Resources/"
cp target/release/uniman "$bundle/Contents/Helpers/uniman"
sed "s/VERSION/$version/" app/Info.plist > "$bundle/Contents/Info.plist"
codesign --force --sign - "$bundle/Contents/Helpers/uniman"
codesign --force --sign - "$bundle"
echo "$bundle"
