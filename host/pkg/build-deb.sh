#!/usr/bin/env bash
# Debian package host/dist/panicor_VERSION-1_amd64.deb (PLAN.md C22). Built with ar and tar
# only, so no dpkg is needed on the build host.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
host="$(cd "$here/.." && pwd)"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$host/Cargo.toml" | head -1)
work="$host/dist/deb-build"
out="$host/dist/panicor_${version}-1_amd64.deb"
rm -rf "$work"; mkdir -p "$work/control"
bash "$here/stage.sh" "$work/root"
size=$(du -sk "$work/root" | cut -f1)
cat >"$work/control/control" <<CTL
Package: panicor
Version: ${version}-1
Architecture: amd64
Maintainer: panicor project <panicor@localhost>
Installed-Size: $size
Depends: libc6 (>= 2.36), systemd
Recommends: cryptsetup
Section: admin
Priority: optional
Description: power the machine off when it is moved (USB motion dongle)
 panicord watches the panicor dongle over an authenticated TLS link and, on movement or
 link loss, wipes the dm-crypt keys and powers the machine off. panicorctl reboot|poweroff
 shuts down in an orderly way while armed; a shutdown hook wipes the keys at the end of
 every systemd shutdown.
CTL
cp "$here/maintscripts/postinst" "$here/maintscripts/prerm" "$here/maintscripts/postrm" "$work/control/"
chmod 0755 "$work/control/postinst" "$work/control/prerm" "$work/control/postrm"
(cd "$work/root" && find . -type f -printf '%P\n' | sort | xargs -d '\n' md5sum) >"$work/control/md5sums"
echo "2.0" >"$work/debian-binary"
tar --owner=0 --group=0 --numeric-owner -C "$work/control" -cJf "$work/control.tar.xz" .
tar --owner=0 --group=0 --numeric-owner -C "$work/root" -cJf "$work/data.tar.xz" .
rm -f "$out"
(cd "$work" && ar rcD "$out" debian-binary control.tar.xz data.tar.xz)
rm -rf "$work"
echo "$out"
