#!/bin/sh
# Builds dist/NotchSend.app. With "zip" it also packs dist/NotchSend-<version>.zip.
set -e
cd "$(dirname "$0")"
export PATH="$HOME/.cargo/bin:$PATH" MACOSX_DEPLOYMENT_TARGET=14.0
# Keeps this Mac's folder names out of the program.
export RUSTFLAGS="--remap-path-prefix=$HOME=~"
cargo build --release
app=dist/NotchSend.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/release/notchsend "$app/Contents/MacOS/"
cp Info.plist "$app/Contents/"
cp assets/AppIcon.icns "$app/Contents/Resources/"
codesign --force --sign - "$app"
if [ "$1" = zip ]; then
    version=$(plutil -extract CFBundleShortVersionString raw Info.plist)
    rm -f "dist/NotchSend-$version.zip"
    ditto -c -k --keepParent "$app" "dist/NotchSend-$version.zip"
fi
du -sh "$app"
