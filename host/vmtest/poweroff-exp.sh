#!/usr/bin/env bash
# Power-off route experiment in a test VM (PLAN.md C18, step 6):
#
#   poweroff-exp.sh NAME [REPS]      NAME: debian | arch, REPS per variant (default 3)
#
# Compares the two routes panicord uses, idle and while writing to the encrypted root:
#   sysrq    sysrq o through /proc/sysrq-trigger
#   syscall  reboot(LINUX_REBOOT_CMD_POWER_OFF)
# both through panicord's own code (examples/poweroff_route.rs, copied in over the 9p share).
# It writes a marker to the kernel log right before the power-off; the host timestamps
# the serial console lines (serialts.py) and the end of the QEMU process. Also records the
# kernel lockdown state (sysrq must work under lockdown). The VM is reset first; the original
# image is never touched.
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
name=${1:?usage: poweroff-exp.sh debian|arch [REPS]}
reps=${2:-3}
# shellcheck disable=SC1091
. "$here/vm.env"
w="$VM_WORK/$name"
vmctl="$here/vmctl.py"
out="$w/poweroff-exp.txt"
trap '"$here/vm.sh" stop "$name" >/dev/null 2>&1' EXIT
root="$(cd "$here/../.." && pwd)"
route_bin="$root/host/target/release/examples/poweroff_route"
[ -x "$route_bin" ] || { echo "cargo build --release --examples -p panicord first"; exit 2; }
mkdir -p "$w/share"; rm -rf "$w/share"/*; cp "$route_bin" "$w/share/"

boot() { "$vmctl" "$name" unlock 240 && "$vmctl" "$name" login 240; }
sud() { "$vmctl" "$name" sudo "$@"; }
start() {
    "$here/vm.sh" start "$name" >/dev/null && boot &&
        sud "mkdir -p /mnt/host && mount -t 9p -o trans=virtio,version=9p2000.L host /mnt/host && cp /mnt/host/poweroff_route /root/ && chmod +x /root/poweroff_route" 60 >/dev/null
}

"$here/vm.sh" stop "$name" >/dev/null 2>&1
"$here/vm.sh" reset "$name"
start || { echo "boot failed"; exit 1; }
lockdown=$(sud "cat /sys/kernel/security/lockdown 2>/dev/null || echo n/a" 30 | tail -1)
kernel=$(sud "uname -r" 30 | tail -1)
echo "# $name kernel $kernel, lockdown: $lockdown" | tee "$out"

load_cmd='dd if=/dev/zero of=/var/tmp/load-b bs=1M count=300 status=none & dd if=/dev/zero of=/var/tmp/load-d bs=1M count=150 oflag=direct status=none & while :; do date >> /var/tmp/load-f; sync /var/tmp/load-f; done'

space_ok() { # the overlay grows with every write in the guest: stop before the host disk is full
    local free; free=$(df --output=avail -k "$VM_WORK" | tail -1)
    [ "$free" -gt 1500000 ] || { echo "ABORT: less than 1.5 GB free on the host for $VM_WORK"; exit 3; }
}
run() { # route load rep
    space_ok
    local route=$1 load=$2 cmd
    cmd="/root/poweroff_route $route"
    if [ "$load" = load ]; then
        sud "rm -f /var/tmp/load-*; nohup sh -c '$load_cmd' >/dev/null 2>&1 &" 30 >/dev/null
        sleep 4
    fi
    local ts="$w/ts-exp.log" tsp pid t_go tend
    python3 -I "$here/serialts.py" "$w/serial.log" >"$ts" & tsp=$!
    sleep 0.2
    pid=$(cat "$w/qemu.pid")
    sud "nohup sh -c 'sleep 0.5; $cmd' >/dev/null 2>&1 &" 30 >/dev/null
    for _ in $(seq 10000); do kill -0 "$pid" 2>/dev/null || break; sleep 0.002; done
    tend=$(date +%s%N)
    sleep 0.1; kill "$tsp" 2>/dev/null
    t_go=$(awk 'index($0, "panicor: route test: go") { print $1; exit }' "$ts")
    local t_pd; t_pd=$(awk 'index($0, "reboot: Power down") { print $1; exit }' "$ts")
    if kill -0 "$pid" 2>/dev/null; then
        echo "$route $load: VM still running after 20 s" | tee -a "$out"
        "$here/vm.sh" stop "$name" >/dev/null 2>&1
    elif [ -n "$t_go" ]; then
        echo "$route $load $(( (tend - t_go) / 1000000 )) ms (kernel 'Power down' after $([ -n "$t_pd" ] && echo $(( (t_pd - t_go) / 1000000 )) || echo -) ms)" | tee -a "$out"
    else
        echo "$route $load: marker not seen" | tee -a "$out"
    fi
    start || { echo "boot failed"; exit 1; }
}

for _ in $(seq "$reps"); do
    for route in sysrq syscall; do
        for load in idle load; do run "$route" "$load"; done
    done
done
echo "# per variant: min / median / max ms (marker -> power lost)" | tee -a "$out"
for v in "sysrq idle" "sysrq load" "syscall idle" "syscall load"; do
    grep "^$v [0-9]* ms" "$out" | awk '{print $3}' | sort -n | awk -v v="$v" '{a[NR]=$1} END {if (NR) printf "%s: %d / %d / %d (n=%d)\n", v, a[1], a[int((NR+1)/2)], a[NR], NR}' | tee -a "$out"
done
