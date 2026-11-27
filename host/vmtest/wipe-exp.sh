#!/usr/bin/env bash
# Key-wipe timing experiment under write load (PLAN.md C18): how long the dm-crypt suspend
# needed for the key wipe takes, per strategy, without powering anything off.
#
#   wipe-exp.sh NAME [REPS]     NAME: debian | arch (VM is reset first)
#
# Variants (VARIANTS="..." to choose): immediate (wipe at once), syncpar (sync started at the
# same moment as the wipe), sync500 (sync first, wipe when it is done or after
# 500 ms: the current trigger), stopwriters (SIGSTOP the writers first), dirty64 (vm.dirty_bytes
# 64 MB), nowq (dm-crypt without its write/read workqueues). Loads: buffered, O_DIRECT, fsync.
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
name=${1:?usage: wipe-exp.sh debian|arch [REPS]}
reps=${2:-5}
# shellcheck disable=SC1091
. "$here/vm.env"
w="$VM_WORK/$name"
vmctl="$here/vmctl.py"
out="$w/wipe-exp.txt"
trap '"$here/vm.sh" stop "$name" >/dev/null 2>&1' EXIT
bench="$root/host/target/release/examples/wipe_bench"
[ -x "$bench" ] || { echo "cargo build --release --example wipe_bench -p panicord first"; exit 2; }

"$here/vm.sh" stop "$name" >/dev/null 2>&1
"$here/vm.sh" reset "$name"
mkdir -p "$w/share"; rm -rf "$w/share"/*
cp "$bench" "$here/wipe-exp-guest.sh" "$w/share/"
"$here/vm.sh" start "$name" >/dev/null
"$vmctl" "$name" unlock 240 && "$vmctl" "$name" login 240 || { echo "boot failed"; exit 1; }
"$vmctl" "$name" sudo "mkdir -p /mnt/host && mount -t 9p -o trans=virtio,version=9p2000.L host /mnt/host && cp /mnt/host/wipe_bench /mnt/host/wipe-exp-guest.sh /root/ && chmod +x /root/wipe_bench" 60 >/dev/null
{
    echo "# $name $("$vmctl" "$name" sudo "uname -r; nproc; free -m | sed -n 2p" 30 | tr '\n' ' ')"
    "$vmctl" "$name" sudo "VARIANTS='${VARIANTS:-}' sh /root/wipe-exp-guest.sh /root/wipe_bench $reps 2>&1 | grep RESULT" 7200
} | tee "$out"
echo "# median / max total ms per variant and load" | tee -a "$out"
grep RESULT "$out" | awk '{split($5,t,"="); split($7,s,"="); print $2" "$3" "s[2]}' | sort -k1,1 -k2,2 -k3,3n |
    awk '{k=$1" "$2; v[k]=v[k]" "$3; n[k]++} END {for (k in v) {split(substr(v[k],2),a," "); printf "%-22s median %5d max %5d (n=%d)\n", k, a[int((n[k]+1)/2)], a[n[k]], n[k]}}' | sort | tee -a "$out"
