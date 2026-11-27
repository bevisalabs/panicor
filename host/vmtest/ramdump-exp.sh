#!/usr/bin/env bash
# What stays in RAM after a reboot, a power-off and panicord's trigger (PLAN.md C19):
#
#   ramdump-exp.sh NAME      NAME: debian | arch (the VM is reset first)
#
# Per scenario, on a fresh boot: read the root volume key (cryptsetup luksDump
# --dump-volume-key), load a file with a random marker text (plaintext in the page cache),
# then
#   reboot    systemctl reboot; RAM dump at the LUKS prompt of the next boot, before unlocking
#   poweroff  systemctl poweroff; RAM dump of the stopped VM (QEMU -no-shutdown keeps the RAM:
#             the worst case of a power cut, no decay)
#   trigger   panicord's trigger code (examples/trigger_now: key wipe + sysrq o); same dump
#   trigdropwait / trigdroppar  the trigger with the page cache emptied after the wipe, waiting
#             for it / in parallel with the power-off (PLAN.md C24)
#   hookreboot / hookpoweroff  (PKG=1: the panicor package is installed) plain systemctl
#             reboot / poweroff, so the package's shutdown hook runs at the end (PLAN.md C20)
# SCENARIOS="..." selects; INIT_ON_FREE=1 / LOCKDOWN=MODE boot the guest with init_on_free=1 /
# lockdown=MODE first.
# Each dump (2 GB) is searched with ramsearch.py and deleted at once. QEMU's reset does no
# memory training: this shows what the software leaves, not what a real firmware overwrites.
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
name=${1:?usage: ramdump-exp.sh debian|arch}
# shellcheck disable=SC1091
. "$here/vm.env"
w="$VM_WORK/$name"
vmctl="$here/vmctl.py"
out="$w/ramdump-exp.txt"
dump="$w/ram.elf"
trig="$root/host/target/release/examples/trigger_now"
[ -x "$trig" ] || { echo "cargo build --release --examples -p panicord first"; exit 2; }
export VM_NO_SHUTDOWN=1
trap 'rm -f "$dump"; "$here/vm.sh" stop "$name" >/dev/null 2>&1' EXIT

sud() { "$vmctl" "$name" sudo "$@"; }
qmp() { "$vmctl" "$name" qmp "$1"; }
start() {
    "$here/vm.sh" stop "$name" >/dev/null 2>&1
    "$here/vm.sh" start "$name" >/dev/null && "$vmctl" "$name" unlock 240 && "$vmctl" "$name" login 240 &&
        sud "mkdir -p /mnt/host && mount -t 9p -o trans=virtio,version=9p2000.L host /mnt/host && cp /mnt/host/trigger_now /root/ && chmod +x /root/trigger_now" 60 >/dev/null
}
space_ok() {
    local free; free=$(df --output=avail -k "$VM_WORK" | tail -1)
    [ "$free" -gt 3500000 ] || { echo "ABORT: less than 3.5 GB free on the host for the RAM dump"; exit 3; }
}

"$here/vm.sh" stop "$name" >/dev/null 2>&1
"$here/vm.sh" reset "$name"
mkdir -p "$w/share"; rm -rf "$w/share"/*; cp "$trig" "$w/share/"
if [ -n "${PKG:-}" ]; then
    pkgs=$(bash "$root/host/dist.sh")
    cp $pkgs "$w/share/"
fi
start || { echo "boot failed"; exit 1; }
if [ -n "${PKG:-}" ]; then
    case $name in
        debian) sud "dpkg -i /mnt/host/panicor_*.deb" 120 >/dev/null ;;
        *) sud "pacman -U --noconfirm /mnt/host/panicor-*.pkg.tar.zst" 120 >/dev/null ;;
    esac
fi
params="${INIT_ON_FREE:+init_on_free=1 }${LOCKDOWN:+lockdown=$LOCKDOWN}"
if [ -n "$params" ]; then
    case $name in
        debian) sud "sed -i 's/^GRUB_CMDLINE_LINUX_DEFAULT=\"/&$params /' /etc/default/grub && update-grub" 120 >/dev/null ;;
        *) sud "sed -i '1s/\$/ $params/' /etc/kernel/cmdline && mkinitcpio -P" 300 >/dev/null ;;
    esac
    sud "sync" 30 >/dev/null
    start || { echo "boot failed"; exit 1; }
fi
echo "# $name $(sud "uname -r" 30 | tail -1), init_on_free: $(sud "grep -o 'init_on_free=[^ ]*' /proc/cmdline || echo default" 30 | tail -1), lockdown: $(sud "cat /sys/kernel/security/lockdown" 30 | tail -1)" | tee "$out"

prepare() { # sets KEY and MARKER
    local src pw
    # the crypt device under / (also with LVM inside LUKS)
    src=$(sud "lsblk -nlso NAME,TYPE \$(findmnt -no SOURCE / | sed 's/\\[.*//') | awk '\$2 == \"crypt\" {print \$1; exit}'" 30 | tail -1)
    local dev; dev=$(sud "cryptsetup status $src | awk '/device:/ {print \$2}'" 30 | tail -1)
    pw=$(printf '%s' "$VM_LUKS_PASSPHRASE" | sed "s/'/'\\\\''/g")
    KEY=$(sud "printf '%s' '$pw' | cryptsetup luksDump --dump-volume-key --batch-mode --key-file - $dev 2>/dev/null" 60 |
        python3 -I -c 'import re,sys
t=sys.stdin.read(); i=max(t.find("MK dump:"), t.find("Volume key:"))
h=[]
for line in t[i:].splitlines():
    p=re.findall(r"\b[0-9a-f]{2}\b", line.split(":",1)[-1] if ":" in line else line)
    if not p and h: break
    h+=p
print("".join(h))')
    # marker1: on disk (clean in the page cache), marker2: written just before, not yet on disk
    MARKER="PANICORMARK-$(head -c 9 /dev/urandom | base64 | tr '+/' 'xy')"
    DMARKER="PANICORDIRTY-$(head -c 9 /dev/urandom | base64 | tr '+/' 'xy')"
    sud "for i in \$(seq 2000); do echo $MARKER; done > /var/tmp/marker.txt; sync; cat /var/tmp/marker.txt >/dev/null; for i in \$(seq 2000); do echo $DMARKER; done > /var/tmp/dirty.txt" 60 >/dev/null
    echo "  root: $src on $dev, key ${#KEY} hex digits, markers $MARKER (clean) $DMARKER (dirty)"
    [ "${#KEY}" -ge 64 ] || { echo "ABORT: could not read the volume key"; exit 1; }
}

search() { # label
    space_ok
    rm -f "$dump"
    qmp "{\"execute\":\"dump-guest-memory\",\"arguments\":{\"paging\":false,\"protocol\":\"file:$dump\"}}" >/dev/null
    echo "$1: $(python3 -I "$here/ramsearch.py" "$dump" "$KEY" "$MARKER" "$DMARKER" | sed 's/marker1/clean/; s/marker2/dirty/')" | tee -a "$out"
    rm -f "$dump"
}

wait_stopped() { # until the guest powered off (status "shutdown" with -no-shutdown)
    for _ in $(seq 300); do qmp '{"execute":"query-status"}' | grep -q '"shutdown"' && return 0; sleep 0.2; done
    return 1
}

for scenario in ${SCENARIOS:-baseline reboot poweroff trigger}; do
    prepare
    case $scenario in
        baseline) search "baseline (running, unlocked)"; continue ;;
        reboot|hookreboot)
            sud "nohup systemctl reboot >/dev/null 2>&1 &" 30 >/dev/null
            "$vmctl" "$name" expect "([Pp]assphrase|unlock disk)[^\\n]*:" 300 >/dev/null || { echo "reboot: no LUKS prompt" | tee -a "$out"; }
            search "$scenario (next boot, LUKS prompt, not unlocked)" ;;
        poweroff|hookpoweroff)
            sud "nohup systemctl poweroff >/dev/null 2>&1 &" 30 >/dev/null
            wait_stopped && search "$scenario (orderly, RAM as left at the power cut)" || echo "$scenario: VM did not stop" | tee -a "$out" ;;
        trigger|trigdropwait|trigdroppar)
            arg=""; [ "$scenario" = trigdropwait ] && arg=drop-wait; [ "$scenario" = trigdroppar ] && arg=drop-par
            sud "nohup /root/trigger_now $arg >/dev/null 2>&1 &" 30 >/dev/null
            wait_stopped && search "$scenario (panicord wipe ${arg:+, $arg }+ sysrq o)" || echo "$scenario: VM did not stop" | tee -a "$out" ;;
    esac
    start || { echo "boot failed"; exit 1; }
done
