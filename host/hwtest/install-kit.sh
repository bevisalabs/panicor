#!/usr/bin/env bash
# Install a panicor kit (make-kit.sh) on the test machine (PLAN.md C35). Run as root from the
# unpacked kit:
#
#   sudo panicor-kit-ID/tools/install-kit.sh [--force]
#
#   --force   overwrite an existing /etc/panicor/host.key or device record
#   ROOT=DIR  install the files under DIR instead of / (trial run: no package, no udev, no
#             systemctl)
#
# Installs the package for this distribution (dpkg or pacman), the host identity into
# /etc/panicor (root only), the device record into /var/lib/panicor, the udev rule for the
# dongle, then runs `panicord --check`. Nothing is enabled and dry_run stays true: see
# docs/test-machine.md for the next steps.
set -euo pipefail
kit="$(cd "$(dirname "$0")/.." && pwd)"
root="${ROOT:-/}"
force=0
[ "${1:-}" = --force ] && force=1
real=0
[ "$root" = / ] && real=1
[ "$real" = 0 ] || [ "$(id -u)" = 0 ] || { echo "run as root (or ROOT=DIR for a trial)"; exit 2; }

(cd "$kit" && sha256sum --quiet -c SHA256SUMS) || { echo "kit damaged: checksums do not match"; exit 1; }

if [ "$real" = 1 ]; then
    if command -v dpkg >/dev/null && ls "$kit"/packages/*.deb >/dev/null 2>&1; then
        dpkg -i "$kit"/packages/*.deb
    elif command -v pacman >/dev/null; then
        pacman -U --noconfirm "$kit"/packages/*.pkg.tar.zst
    else
        echo "neither dpkg nor pacman: install the binaries by hand (see README.md, Install)"; exit 1
    fi
fi

etc="$root/etc/panicor"
lib="$root/var/lib/panicor"
install -d -m 0700 "$etc" "$lib"
for f in "$kit"/var/lib/panicor/*.rec; do
    if [ -e "$lib/$(basename "$f")" ] && [ "$force" = 0 ]; then
        echo "$lib/$(basename "$f") exists: keep it (--force replaces it with the kit's)"; exit 1
    fi
done
if [ -e "$etc/host.key" ] && [ "$force" = 0 ] && ! cmp -s "$etc/host.key" "$kit/etc/panicor/host.key"; then
    echo "$etc/host.key exists and differs: another identity is installed (--force replaces it)"; exit 1
fi
install -m 0644 "$kit"/etc/panicor/{host.crt,ca.crt,ca.name,ca.role} "$etc/"
install -m 0600 "$kit/etc/panicor/host.key" "$etc/"
if [ -e "$etc/panicor.toml" ] && [ "$force" = 0 ]; then
    install -m 0600 "$kit/etc/panicor/panicor.toml" "$etc/panicor.toml.kit"
    echo "kept the existing $etc/panicor.toml; the kit's is $etc/panicor.toml.kit"
else
    install -m 0600 "$kit/etc/panicor/panicor.toml" "$etc/panicor.toml"
fi
install -m 0600 "$kit"/var/lib/panicor/* "$lib/"
install -D -m 0644 "$kit/etc/udev/rules.d/99-panicor.rules" "$root/etc/udev/rules.d/99-panicor.rules"
install -d -m 0755 "$root/usr/local/share/panicor-hwtest"
install -m 0755 "$kit"/tools/{listen.py,poweroff-probe.sh} "$root/usr/local/share/panicor-hwtest/"
install -m 0644 "$kit"/docs/*.md "$root/usr/local/share/panicor-hwtest/"

if [ "$real" = 0 ]; then
    echo "trial install into $root done"
    exit 0
fi
udevadm control --reload
udevadm trigger --subsystem-match=tty
sleep 1
[ -e /dev/panicor ] && echo "dongle: /dev/panicor -> $(readlink -f /dev/panicor)" \
    || echo "dongle not seen yet (plug it in; the udev rule gives it /dev/panicor)"
panicord --config /etc/panicor/panicor.toml --check || true
cat <<'EOF'

Installed, nothing enabled, dry_run = true. Next (docs: /usr/local/share/panicor-hwtest/test-machine.md):
  panicorctl status
  sudo panicord --config /etc/panicor/panicor.toml --dry-run      # arms, Ctrl-C disarms
  sudo panicorctl control                                          # hardening, tuning, dry_run
EOF
