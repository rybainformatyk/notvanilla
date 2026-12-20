#!/usr/bin/env bash
# Robi z gotowych programów paczkę .deb i archiwum z instalatorem dla innych dystrybucji.
# Użycie: packaging/linux.sh WERSJA FOLDER_Z_PROGRAMAMI
set -euo pipefail
version=$1
programs=$(cd "$2" && pwd)
cd "$(dirname "$0")/.."
out=wydanie
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$out"

name="NotVanilla-$version-linux-x64"
install -Dm755 -t "$work/$name" "$programs/nv" "$programs/notvanilla" packaging/install.sh
install -Dm644 -t "$work/$name" packaging/notvanilla.desktop crates/gui/assets/notvanilla.png "$out/LICENCJE.txt"
tar -C "$work" --owner=0 --group=0 -czf "$out/$name.tar.gz" "$name"

deb="$work/deb"
install -Dm755 -t "$deb/usr/bin" "$programs/nv" "$programs/notvanilla"
install -Dm644 -t "$deb/usr/share/applications" packaging/notvanilla.desktop
install -Dm644 -t "$deb/usr/share/icons/hicolor/256x256/apps" crates/gui/assets/notvanilla.png
install -Dm644 "$out/LICENCJE.txt" "$deb/usr/share/doc/notvanilla/copyright"
mkdir -p "$deb/DEBIAN"
cat > "$deb/DEBIAN/control" <<EOF
Package: notvanilla
Version: $version
Architecture: amd64
Maintainer: Pineapple <256399362+rybainformatyk@users.noreply.github.com>
Homepage: https://github.com/rybainformatyk/notvanilla
Section: games
Priority: optional
Installed-Size: $(du -sk "$deb/usr" | cut -f1)
Depends: libc6 (>= 2.35), libgcc-s1, libgl1, libegl1, libx11-6, libx11-xcb1, libxcursor1, libxi6, libxkbcommon0, libxkbcommon-x11-0
Recommends: xdg-desktop-portal, xdg-utils
Description: Game mod manager with full undo
 Installs game mods together with the loaders they need and restores
 the original files when a mod is removed.
EOF
dpkg-deb --root-owner-group --build "$deb" "$out/NotVanilla-$version-linux-x64.deb"
