#!/usr/bin/env bash
# Run from the workspace root on macOS arm64.
set -euo pipefail
version=$(sed -n 's/^version = "\([^"]*\)"$/\1/p' Cargo.toml)
: "${version:?Missing workspace version}"
name="Aegisub-Rust-$version-macos-${MAC_PACKAGE_ARCH:-arm64}"
work=$(mktemp -d)
app="$work/Aegisub-Rust.app"
mkdir -p dist "$app/Contents/"{MacOS,Resources}
sed "s/@VERSION@/$version/g" packaging/macos/Info.plist > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
cp -R assets LICENSE README.md README_CN.md "$app/Contents/Resources/"
cp assets/icons/aegisub.icns "$app/Contents/Resources/"
for bin in aegisub-rust aegisub-cli; do
  install -m755 "target/release/$bin" "$app/Contents/MacOS/$bin"
  lipo "$app/Contents/MacOS/$bin" -verify_arch arm64
  codesign --force --sign - "$app/Contents/MacOS/$bin"
done
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"
ln -s /Applications "$work/Applications"
hdiutil create -volname "Aegisub Rust $version" -srcfolder "$work" -format UDZO "dist/$name.dmg"
hdiutil verify "dist/$name.dmg"
