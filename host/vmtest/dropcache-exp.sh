#!/usr/bin/env bash
# How long emptying the page cache takes (PLAN.md C24): per cached amount, the time of
# `echo 1 > /proc/sys/vm/drop_caches` (clean page cache only, what the trigger could do after
# the wipe) and of `echo 3` (plus dentries/inodes), kernel default and init_on_free=1 (freed
# pages are zeroed).
#
#   dropcache-exp.sh NAME [REPS]     NAME: debian | arch (the VM is reset first)
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
name=${1:?usage: dropcache-exp.sh debian|arch [REPS]}
reps=${2:-3}
# shellcheck disable=SC1091
. "$here/vm.env"
w="$VM_WORK/$name"
vmctl="$here/vmctl.py"
out="$w/dropcache-exp.txt"
trap '"$here/vm.sh" stop "$name" >/dev/null 2>&1' EXIT
sud() { "$vmctl" "$name" sudo "$@"; }
boot() { "$vmctl" "$name" unlock 240 && "$vmctl" "$name" login 240; }

"$here/vm.sh" stop "$name" >/dev/null 2>&1
"$here/vm.sh" reset "$name"
"$here/vm.sh" start "$name" >/dev/null && boot || { echo "boot failed"; exit 1; }
# a 1200 MB file of random data (not compressible, really cached)
sud "head -c 1200M /dev/urandom > /var/tmp/cachefill && sync" 300 >/dev/null
: >"$out"

measure() { # label
    for mb in 100 400 1200; do
        for mode in 1 3; do
            for _ in $(seq "$reps"); do
                r=$(sud "sync; echo 3 > /proc/sys/vm/drop_caches; dd if=/var/tmp/cachefill of=/dev/null bs=1M count=$mb status=none; c=\$(awk '/^Cached:/ {print int(\$2/1024)}' /proc/meminfo); t0=\$(date +%s%N); echo $mode > /proc/sys/vm/drop_caches; t1=\$(date +%s%N); echo \$c \$(( (t1 - t0) / 1000 ))" 120 | tail -1)
                echo "$1 read=${mb}MB mode=$mode cached_before=${r% *}MB drop_us=${r#* }" | tee -a "$out"
            done
        done
    done
}
measure "$name default"
case $name in
    debian) sud "sed -i 's/^GRUB_CMDLINE_LINUX_DEFAULT=\"/&init_on_free=1 /' /etc/default/grub && update-grub && sync" 120 >/dev/null ;;
    *) sud "sed -i '1s/\$/ init_on_free=1/' /etc/kernel/cmdline && mkinitcpio -P && sync" 300 >/dev/null ;;
esac
"$here/vm.sh" stop "$name" >/dev/null; "$here/vm.sh" start "$name" >/dev/null && boot || { echo "boot failed"; exit 1; }
sud "grep -o init_on_free=1 /proc/cmdline" 30 | grep -q init_on_free || { echo "init_on_free not active"; exit 1; }
measure "$name init_on_free"
echo "# median drop time (ms) per mode and amount read" | tee -a "$out"
awk '{split($3,m,"="); split($2,r,"="); split($5,d,"="); k=$1" "$2" mode="m[2]; v[k]=v[k]" "d[2]; n[k]++} END {for (k in v) {split(substr(v[k],2),a," "); asort(a); printf "%-40s %8.1f ms\n", k, a[int((n[k]+1)/2)]/1000}}' "$out" | sort | tee -a "$out"
