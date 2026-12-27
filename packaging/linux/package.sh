#!/usr/bin/env bash
# Run from the workspace root after a Linux x86_64 release build.
set -euo pipefail
version=$(sed -n 's/^version = "\([^"]*\)"$/\1/p' Cargo.toml)
: "${version:?Missing workspace version}"
name="Aegisub-Rust-$version-linux-x86_64"
work=$(mktemp -d)
dir="$work/$name"
mkdir -p dist "$dir"
cp -R assets LICENSE README.md README_CN.md "$dir/"
install -m755 target/release/{aegisub-rust,aegisub-cli} "$dir/"
desktop-file-validate packaging/linux/aegisub-rust.desktop
install -m644 packaging/linux/aegisub-rust.desktop "$dir/"
test -s "$dir/assets/icons/aegisub.png"
test -n "$(find "$dir/assets/fonts" -type f -size +100k -print -quit)"
tar -czf "dist/$name.tar.gz" -C "$work" "$name"

root="$work/deb"
mkdir -p "$root/DEBIAN" "$root/usr/bin" "$root/usr/share/aegisub-rust" "$root/usr/share/doc/aegisub-rust"
install -m755 "$dir"/{aegisub-rust,aegisub-cli} "$root/usr/bin/"
cp -R "$dir/assets" "$root/usr/share/aegisub-rust/"
install -Dm644 "$dir/assets/icons/aegisub.png" "$root/usr/share/icons/hicolor/256x256/apps/aegisub-rust.png"
install -Dm644 "$dir/aegisub-rust.desktop" "$root/usr/share/applications/aegisub-rust.desktop"
install -m644 README.md README_CN.md "$root/usr/share/doc/aegisub-rust/"
install -m644 LICENSE "$root/usr/share/doc/aegisub-rust/copyright"

# Derive direct library dependencies (including versioned glibc) from both ELF files.
mkdir "$work/debian"
cat > "$work/debian/control" <<EOF
Source: aegisub-rust
Section: video
Priority: optional
Maintainer: Aegisub Rust contributors <noreply@github.com>
Standards-Version: 4.6.2

Package: aegisub-rust
Architecture: amd64
Description: Subtitle editor
EOF
deps=$(cd "$work" && dpkg-shlibdeps -O "$root"/usr/bin/{aegisub-rust,aegisub-cli})
deps=${deps#shlibs:Depends=}
test -n "$deps"
cat > "$root/DEBIAN/control" <<EOF
Package: aegisub-rust
Version: $version
Architecture: amd64
Section: video
Priority: optional
Maintainer: Aegisub Rust contributors <noreply@github.com>
Homepage: https://github.com/samgum/aegisub-rust
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: $deps, libgl1, libegl1, libxkbcommon0, libxkbcommon-x11-0, libx11-6, libxcursor1, libxi6, libxrandr2, libwayland-client0
Recommends: ffmpeg, xdg-desktop-portal
Description: Aegisub Rust subtitle editor and CLI
 Edit and time subtitles with a graphical editor, CLI and MCP server.
 Includes automation scripts, translations and a CJK fallback font.
EOF
dpkg-deb --root-owner-group -Zxz -z3 --build "$root" "dist/$name.deb"
dpkg-deb --info "dist/$name.deb"
dpkg-deb --extract "dist/$name.deb" "$work/extracted"
cmp "$work/extracted/usr/bin/aegisub-rust" "$dir/aegisub-rust"
"$work/extracted/usr/bin/aegisub-cli" --help
tar -tzf "dist/$name.tar.gz" > "$work/manifest"
grep -Fx "$name/aegisub-rust" "$work/manifest"
