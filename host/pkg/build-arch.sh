#!/usr/bin/env bash
# Arch package host/dist/panicor-VERSION-1-x86_64.pkg.tar.zst (PLAN.md C22), with makepkg.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
host="$(cd "$here/.." && pwd)"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$host/Cargo.toml" | head -1)
work="$host/dist/arch-build"
rm -rf "$work"; mkdir -p "$work"
bash "$here/stage.sh" "$work/root"
sed "s/@VERSION@/$version/" "$here/PKGBUILD" >"$work/PKGBUILD"
cp "$here/panicor.install" "$work/"
(cd "$work" && PKGDEST="$host/dist" PKGEXT=.pkg.tar.zst makepkg -f --noconfirm --nodeps >/dev/null)
rm -rf "$work"
echo "$host/dist/panicor-$version-1-x86_64.pkg.tar.zst"
