#!/usr/bin/env bash
# Build the kit that moves panicor and its dongle to a separate test machine (PLAN.md C35).
#
#   host/hwtest/make-kit.sh [--from DIR] [--out DIR] [--retire]
#
#   --from DIR   host directory with the identity, panicor.toml and records (default ~/.panicor)
#   --out DIR    where the kit goes (default DIR/move; never inside the repository)
#   --retire     afterwards park this machine's device record (records/moved-DATE/), so the
#                dongle cannot be armed here by mistake: from now on the test machine is its
#                only host (two hosts with their own records refuse each other's sessions)
#
# The kit (one tar, mode 0600) holds:
#   packages/        panicor .deb (Debian 13+) and Arch package, built from this tree
#   etc/panicor/     host.crt, host.key, ca.crt, ca.name, ca.role, panicor.toml (paths for
#                    /etc/panicor and /var/lib/panicor, dry_run = true, device = /dev/panicor)
#   var/lib/panicor/ the device record (and its log)
#   etc/udev/rules.d/99-panicor.rules   for this dongle's serial number
#   tools/           install-kit.sh, listen.py, poweroff-probe.sh
#   docs/            test-machine.md, hardware-tests.md
#
# NOT in the kit: ca.key, the Secure Boot signing key and the backup key. They stay here;
# firmware images are signed here and only the signed image goes to the test machine.
#
# WARNING: the tar contains host.key, the private key the dongle trusts. Move it over a
# trusted channel (scp to the test machine, or a stick you wipe afterwards), delete it here
# after the install.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
from="$HOME/.panicor"
out=""
retire=0
while [ $# -gt 0 ]; do
    case $1 in
        --from) from=$2; shift ;;
        --out) out=$2; shift ;;
        --retire) retire=1 ;;
        *) sed -n '2,30p' "$0"; exit 2 ;;
    esac
    shift
done
out="${out:-$from/move}"
case "$(cd "$(dirname "$out")" 2>/dev/null && pwd)/" in
    "$repo"/*) echo "refusing --out inside the repository (the kit holds a private key)"; exit 2 ;;
esac
cfg="$from/panicor.toml"
[ -f "$cfg" ] || { echo "missing $cfg"; exit 1; }
for f in host.crt host.key ca.crt ca.name ca.role; do
    [ -f "$from/$f" ] || { echo "missing $from/$f"; exit 1; }
done

value() { sed -n "s/^$1 = \"\(.*\)\"/\1/p" "$cfg" | head -1; }
identity=$(value device_identity)
device=$(value device)
records=$(value record_dir)
[ -n "$identity" ] && [ -n "$device" ] && [ -n "$records" ] || { echo "$cfg: device, device_identity or record_dir missing"; exit 1; }
short=${identity:0:16}
rec="$records/$short.rec"
[ -f "$rec" ] || { echo "missing the device record $rec"; exit 1; }
# by-id name: usb-Espressif_USB_JTAG_serial_debug_unit_<SERIAL>-if00
serial=$(basename "$device" | sed -n 's/^usb-Espressif_USB_JTAG_serial_debug_unit_\(.*\)-if[0-9]*$/\1/p')
[ -n "$serial" ] || { echo "cannot read the dongle's serial number from device = $device"; exit 1; }

echo "== packages (release build of this tree)"
pkgs=$(bash "$repo/host/dist.sh" | grep -E '\.(deb|pkg\.tar\.zst)$')
[ "$(echo "$pkgs" | wc -l)" = 2 ] || { echo "dist.sh did not print two packages:"; echo "$pkgs"; exit 1; }

stage="$out/panicor-kit-$short"
rm -rf "$stage"
umask 077
mkdir -p "$stage"/{packages,etc/panicor,var/lib/panicor,etc/udev/rules.d,tools,docs}
while read -r p; do cp "$p" "$stage/packages/"; done <<<"$pkgs"
for f in host.crt host.key ca.crt ca.name ca.role; do cp -p "$from/$f" "$stage/etc/panicor/"; done
cp -p "$rec" "$stage/var/lib/panicor/"
[ -f "$records/$short.log" ] && cp -p "$records/$short.log" "$stage/var/lib/panicor/"

# panicor.toml for the test machine: same settings, system paths, dry run first.
sed -e "s#^device = .*#device = \"/dev/panicor\"#" \
    -e "s#^dry_run = .*#dry_run = true#" \
    -e "s#\"$from/#\"/etc/panicor/#g" \
    -e "s#^record_dir = .*#record_dir = \"/var/lib/panicor\"#" \
    -e "s#^state_dir = .*#state_dir = \"/run/panicor\"#" \
    "$cfg" >"$stage/etc/panicor/panicor.toml"
if grep -n "$from\|$HOME" "$stage/etc/panicor/panicor.toml"; then
    echo "panicor.toml still has paths of this machine (above): fix them in $cfg or here"; exit 1
fi
sed "s/SERIAL/$serial/" "$repo/host/systemd/99-panicor.rules" >"$stage/etc/udev/rules.d/99-panicor.rules"

cp "$here/install-kit.sh" "$here/listen.py" "$here/poweroff-probe.sh" "$stage/tools/"
cp "$repo/docs/test-machine.md" "$repo/docs/hardware-tests.md" "$stage/docs/"
(cd "$stage" && find . -type f ! -name SHA256SUMS -print0 | sort -z | xargs -0 sha256sum >SHA256SUMS)

tar="$out/panicor-kit-$short.tar"
tar -C "$out" -cf "$tar" "panicor-kit-$short"
chmod 0600 "$tar"
rm -rf "$stage"
echo "== kit: $tar ($(du -h "$tar" | cut -f1))"
echo "   dongle serial $serial, identity $short, record $(sed -n 's/^\(boot_count\|session_count\) = //p' "$rec" | paste -sd/) (boot/session)"
echo "   WARNING: it contains host.key. Copy it over a trusted channel, delete it here after the install:"
echo "     scp $tar root@TESTMACHINE:/root/   then on the test machine:"
echo "     tar -xf panicor-kit-$short.tar && sudo panicor-kit-$short/tools/install-kit.sh"

if [ "$retire" = 1 ]; then
    park="$records/moved-$(date +%Y%m%d-%H%M%S)"
    mkdir -p "$park"
    mv "$rec" "$park/"
    [ -f "$records/$short.log" ] && mv "$records/$short.log" "$park/"
    echo "== this machine's record parked in $park: panicord here refuses the dongle from now on"
fi
