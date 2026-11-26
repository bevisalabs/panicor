#!/usr/bin/env bash
# Install panicord and panicor-provision on Debian (13+) or Arch Linux.
#
#   sudo ./install.sh [--bin DIR]            install or update
#   sudo ./install.sh --uninstall [--purge]  remove (--purge also /etc/panicor, /var/lib/panicor)
#
# DIR holds panicord and panicor-provision (default: ./bin next to this script, as in the
# bundle from dist.sh, else ../host/target/release). Installs:
#   /usr/local/bin/panicord, /usr/local/bin/panicor-provision
#   /etc/systemd/system/panicord.service
#   /etc/panicor/ (0700) with panicor.toml.example; an existing panicor.toml is never touched
#   /usr/local/share/panicor/99-panicor.rules.example (udev template; enroll prints the rule)
# Nothing is enabled or started: the dongle must be enrolled first (see the printed steps).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
bin=""
uninstall=0
purge=0
while [ $# -gt 0 ]; do
    case "$1" in
        --bin) bin="$2"; shift 2 ;;
        --uninstall) uninstall=1; shift ;;
        --purge) purge=1; shift ;;
        -h|--help) sed -n '2,15p' "$0"; exit 0 ;;
        *) echo "unknown argument: $1"; exit 2 ;;
    esac
done
[ "$(id -u)" = 0 ] || { echo "run as root (sudo $0)"; exit 1; }

distro=other
if [ -r /etc/os-release ]; then
    # shellcheck disable=SC1091
    . /etc/os-release
    case " ${ID:-} ${ID_LIKE:-} " in
        *" debian "*) distro=debian ;;
        *" arch "*) distro=arch ;;
    esac
fi
pkg_hint() { # $1 = debian package, $2 = arch package
    case "$distro" in
        debian) echo "apt install $1" ;;
        arch) echo "pacman -S $2" ;;
        *) echo "install $1" ;;
    esac
}
warn() { echo "WARNING: $*"; }

if [ "$uninstall" = 1 ]; then
    systemctl disable --now panicord.service 2>/dev/null || true
    rm -f /usr/local/bin/panicord /usr/local/bin/panicor-provision /etc/systemd/system/panicord.service
    rm -rf /usr/local/share/panicor
    systemctl daemon-reload
    if [ "$purge" = 1 ]; then
        rm -rf /etc/panicor /var/lib/panicor
        echo "removed, including /etc/panicor and /var/lib/panicor"
    else
        echo "removed (kept /etc/panicor and /var/lib/panicor; --purge removes them)"
    fi
    exit 0
fi

# --- sources ---
if [ -z "$bin" ]; then
    if [ -x "$here/bin/panicord" ]; then bin="$here/bin"; else bin="$here/target/release"; fi
fi
for b in panicord panicor-provision; do
    [ -x "$bin/$b" ] || { echo "missing $bin/$b (build: cargo build --release, or use dist.sh)"; exit 1; }
done
data="$here"
[ -f "$data/systemd/panicord.service" ] || { echo "missing $data/systemd/panicord.service"; exit 1; }

# --- checks (report only) ---
echo "system: ${PRETTY_NAME:-unknown} ($distro)"
[ "$distro" = other ] && warn "only Debian and Arch Linux are tested"
command -v systemctl >/dev/null || { echo "systemd is required"; exit 1; }
need_glibc=$(objdump -T "$bin/panicord" 2>/dev/null | grep -o 'GLIBC_[0-9.]*' | sort -V | tail -1 | tr -d 'GLIBC_' || true)
have_glibc=$(getconf GNU_LIBC_VERSION 2>/dev/null | awk '{print $2}')
if [ -n "$need_glibc" ] && [ -n "$have_glibc" ] && [ "$(printf '%s\n%s\n' "$need_glibc" "$have_glibc" | sort -V | head -1)" != "$need_glibc" ]; then
    echo "the binaries need glibc $need_glibc, this system has $have_glibc: build them on an older system"
    exit 1
fi
command -v systemd-inhibit >/dev/null || warn "systemd-inhibit missing (system.inhibit_suspend needs it)"
if ! modinfo dm_crypt >/dev/null 2>&1 && ! grep -q dm_crypt /proc/modules 2>/dev/null; then
    warn "dm_crypt not available: the key wipe needs dm-crypt ($(pkg_hint cryptsetup cryptsetup))"
fi
if ls /dev/watchdog? >/dev/null 2>&1; then
    for w in /sys/class/watchdog/watchdog*; do
        [ -d "$w" ] || continue
        echo "watchdog: /dev/$(basename "$w") ($(cat "$w/identity" 2>/dev/null || echo unknown), nowayout=$(cat "$w/nowayout" 2>/dev/null || echo ?))"
    done
    rw=$(systemctl show -p RuntimeWatchdogUSec --value 2>/dev/null || echo "")
    case "$rw" in ""|0|infinity) ;; *) warn "systemd uses the hardware watchdog (RuntimeWatchdogSec=$rw): panicord cannot open it" ;; esac
else
    echo "watchdog: none found (optional; e.g. iTCO_wdt, sp5100_tco, softdog for tests)"
fi

# --- install ---
install -D -m 0755 "$bin/panicord" /usr/local/bin/panicord
install -D -m 0755 "$bin/panicor-provision" /usr/local/bin/panicor-provision
install -D -m 0644 "$data/systemd/panicord.service" /etc/systemd/system/panicord.service
install -D -m 0644 "$data/systemd/99-panicor.rules" /usr/local/share/panicor/99-panicor.rules.example
install -d -m 0700 /etc/panicor /var/lib/panicor
install -m 0600 "$data/config/panicor.example.toml" /etc/panicor/panicor.toml.example
systemctl daemon-reload

# On disk before anyone relies on it: a power loss soon after would otherwise lose the
# installation (btrfs commits every 30 s).
sync

cat <<EOF

installed panicord and panicor-provision to /usr/local/bin. Next steps:
  1. host identity:  panicor-provision init --dir /etc/panicor          (or --no-ca)
  2. enrol the dongle: panicor-provision enroll --dir /etc/panicor --port /dev/ttyACM0
  3. cp /etc/panicor/panicor.toml.example /etc/panicor/panicor.toml, insert the printed
     snippet, keep dry_run = true; optional: system.watchdog = "/dev/watchdog0"
  4. panicord --config /etc/panicor/panicor.toml --check
  5. udev rule (printed by enroll) to /etc/udev/rules.d/99-panicor.rules
  6. systemctl enable --now panicord   (after testing: dry_run = false)
EOF
