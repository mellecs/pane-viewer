#!/bin/sh
# Builds the Linux packages into dist/ from target/release/pane-viewer:
# a tarball, a .deb and, if `appimagetool` is in the PATH, an AppImage.
set -eu
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p dist

# tree PREFIX: standard /usr layout.
tree() {
    install -Dm755 target/release/pane-viewer "$1/bin/pane-viewer"
    install -Dm644 data/pane-viewer.desktop "$1/share/applications/pane-viewer.desktop"
    install -Dm644 assets/icon.png "$1/share/icons/hicolor/512x512/apps/pane-viewer.png"
    install -Dm644 assets/fonts/OFL.txt "$1/share/doc/pane-viewer/OFL.txt"
}

tarball="$work/pane-viewer-linux-x86_64"
install -Dm755 target/release/pane-viewer "$tarball/pane-viewer"
install -m644 assets/icon.png "$tarball/pane-viewer.png"
install -m644 data/pane-viewer.desktop LICENSE README.md assets/fonts/OFL.txt "$tarball"
tar -C "$work" --owner=0 --group=0 -czf dist/pane-viewer-linux-x86_64.tar.gz pane-viewer-linux-x86_64

deb="$work/deb"
tree "$deb/usr"
cat > "$deb/usr/share/doc/pane-viewer/copyright" <<EOF
Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/
Upstream-Name: Pane Viewer
Source: https://github.com/mellecs/pane-viewer

Files: *
Copyright: mellecs
License: GPL-3.0-or-later
 The full text is in /usr/share/common-licenses/GPL-3.

Files: assets/fonts/*
Copyright: The Inter Project Authors
License: OFL-1.1
 The full text is in /usr/share/doc/pane-viewer/OFL.txt.
EOF
mkdir "$deb/DEBIAN"
# Windowing libraries are loaded at run time, so they are listed by hand.
cat > "$deb/DEBIAN/control" <<EOF
Package: pane-viewer
Version: $version
Architecture: amd64
Maintainer: mellecs <227622036+mellecs@users.noreply.github.com>
Installed-Size: $(du -sk "$deb/usr" | cut -f1)
Depends: libc6 (>= 2.35), libgcc-s1, libwayland-client0, libxkbcommon0
Recommends: libheif1, xdg-desktop-portal, libx11-6, libx11-xcb1, libxcursor1, libxi6, libxkbcommon-x11-0
Section: graphics
Priority: optional
Homepage: https://github.com/mellecs/pane-viewer
Description: Lightweight image viewer with a glass look
 Views JPEG, PNG, GIF, WebP, TIFF, SVG, JPEG XL, HEIC, AVIF and more, with
 crop and rotate, slideshow and thumbnails. Draws on the CPU, without OpenGL.
EOF
dpkg-deb --root-owner-group -Zxz --build "$deb" "dist/pane-viewer_${version}_amd64.deb" >/dev/null

if command -v appimagetool >/dev/null; then
    app="$work/AppDir"
    tree "$app/usr"
    ln -s usr/bin/pane-viewer "$app/AppRun"
    cp data/pane-viewer.desktop "$app/"
    cp assets/icon.png "$app/pane-viewer.png"
    ln -s pane-viewer.png "$app/.DirIcon"
    ARCH=x86_64 appimagetool --no-appstream "$app" dist/PaneViewer-x86_64.AppImage
fi
ls -l dist
