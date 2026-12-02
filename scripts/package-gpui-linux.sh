#!/usr/bin/env sh
# Package the GPUI build for Linux: .deb, .rpm, and AppImage.
#
#   sh scripts/package-gpui-linux.sh 0.2.11 [path/to/postlite]
#
# The release workflow runs this on ubuntu-22.04 after `cargo build --release`. Asset names match
# the ones the Tauri build publishes, so the GPUI packages replace them in the same release.
# Set OUT_DIR to change where the artifacts land (default: dist/).
set -eu

VERSION=${1:-}
BIN=${2:-}
if [ -z "$VERSION" ]; then
    echo "Usage: $0 VERSION [BINARY]" >&2
    exit 2
fi

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
BIN=${BIN:-"$ROOT/src-gpui/target/release/postlite"}
ICON="$ROOT/src-tauri/icons/128x128.png"
OUT_DIR=${OUT_DIR:-"$ROOT/dist"}
NAME="postlite"
APP_ID="app.postlite.desktop"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

[ -x "$BIN" ] || { echo "No release binary at $BIN" >&2; exit 1; }
[ -f "$ICON" ] || { echo "No icon at $ICON" >&2; exit 1; }
mkdir -p "$OUT_DIR"

STAGE="$WORK/stage"
install -Dm755 "$BIN" "$STAGE/usr/bin/$NAME"
install -Dm644 "$ICON" "$STAGE/usr/share/icons/hicolor/128x128/apps/$APP_ID.png"
mkdir -p "$STAGE/usr/share/applications"
cat >"$STAGE/usr/share/applications/$APP_ID.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Postlite
GenericName=API Client
Comment=Send and inspect HTTP API requests
Exec=$NAME
Icon=$APP_ID
Terminal=false
Categories=Development;Network;
Keywords=api;http;rest;request;postman;
StartupWMClass=$APP_ID
DESKTOP

# --- Debian package -------------------------------------------------------------------------
DEB="$WORK/deb"
mkdir -p "$DEB/DEBIAN"
cp -R "$STAGE/usr" "$DEB/"
cat >"$DEB/DEBIAN/control" <<CONTROL
Package: $NAME
Version: $VERSION
Architecture: amd64
Maintainer: postlite contributors
Section: devel
Priority: optional
Depends: libc6, libssl3, libx11-6, libx11-xcb1, libxcb1, libxcb-render0, libxcb-shape0, libxcb-xfixes0, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libfontconfig1, libvulkan1
Description: Lightweight desktop HTTP client
 Postlite sends and inspects HTTP API requests, organizes them into collections,
 and stores everything in a single JSON workspace file.
CONTROL
dpkg-deb --root-owner-group --build "$DEB" "$OUT_DIR/${NAME}_${VERSION}_amd64.deb"

# --- RPM package ----------------------------------------------------------------------------
RPMROOT="$WORK/rpm"
mkdir -p "$RPMROOT/BUILD" "$RPMROOT/RPMS" "$RPMROOT/SOURCES" "$RPMROOT/SPECS" "$RPMROOT/SRPMS"
cat >"$RPMROOT/SPECS/$NAME.spec" <<SPEC
Name: $NAME
Version: $VERSION
Release: 1
Summary: Lightweight desktop HTTP client
License: MIT
URL: https://github.com/postlite/postlite
Requires: openssl-libs, libxkbcommon, fontconfig, vulkan-loader
%description
Postlite sends and inspects HTTP API requests, organizes them into collections,
and stores everything in a single JSON workspace file.
%install
mkdir -p %{buildroot}/usr/bin
mkdir -p %{buildroot}/usr/share/applications
mkdir -p %{buildroot}/usr/share/icons/hicolor/128x128/apps
install -m 755 $BIN %{buildroot}/usr/bin/$NAME
install -m 644 $ICON %{buildroot}/usr/share/icons/hicolor/128x128/apps/$APP_ID.png
install -m 644 $STAGE/usr/share/applications/$APP_ID.desktop %{buildroot}/usr/share/applications/$APP_ID.desktop
%files
/usr/bin/$NAME
/usr/share/applications/$APP_ID.desktop
/usr/share/icons/hicolor/128x128/apps/$APP_ID.png
%changelog
SPEC
rpmbuild --define "_topdir $RPMROOT" -bb "$RPMROOT/SPECS/$NAME.spec" >/dev/null
cp "$RPMROOT"/RPMS/*/"$NAME-$VERSION-1."*.rpm "$OUT_DIR/${NAME}-${VERSION}-1.x86_64.rpm"

# --- AppImage -------------------------------------------------------------------------------
APPDIR="$WORK/$NAME.AppDir"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" "$APPDIR/usr/share/icons/hicolor/128x128/apps"
install -Dm755 "$BIN" "$APPDIR/usr/bin/$NAME"
install -Dm644 "$ICON" "$APPDIR/usr/share/icons/hicolor/128x128/apps/$APP_ID.png"
install -Dm644 "$STAGE/usr/share/applications/$APP_ID.desktop" "$APPDIR/$APP_ID.desktop"
cp "$ICON" "$APPDIR/$APP_ID.png"
ln -sf "$APP_ID.png" "$APPDIR/.DirIcon"
# The AppImage runtime executes AppRun at the image root; without it the image is not launchable.
cat >"$APPDIR/AppRun" <<APPRUN
#!/bin/sh
exec "\$APPDIR/usr/bin/$NAME" "\$@"
APPRUN
chmod +x "$APPDIR/AppRun"

APPIMAGETOOL=${APPIMAGETOOL:-appimagetool}
APPIMAGE="$OUT_DIR/${NAME}_${VERSION}_amd64.AppImage"
rm -f "$APPIMAGE"
# The tool is itself an AppImage; extract-and-run avoids needing FUSE on the runner.
if ! ARCH=x86_64 "$APPIMAGETOOL" --appimage-extract-and-run "$APPDIR" "$APPIMAGE"; then
    rm -f "$APPIMAGE"
    ARCH=x86_64 "$APPIMAGETOOL" "$APPDIR" "$APPIMAGE"
fi

echo "Packaged:"
ls -1 "$OUT_DIR"
