#!/bin/sh
# Guest side of wipe-exp.sh (runs as root in the test VM). A LUKS test volume on a loop file,
# written to continuously; per variant and load: suspend + key wipe timed (wipe_bench), then
# luksResume. REPS per combination.
set -u
bench=${1:?wipe_bench path}; reps=${2:-5}
img=/var/tmp/wexp.img; name=wexp; mnt=/mnt/wexp; pw=wexptest
now() { date +%s%N; }
if ! [ -e /dev/mapper/$name ]; then
    truncate -s 700M $img
    printf $pw | cryptsetup luksFormat --batch-mode --type luks2 --pbkdf pbkdf2 --pbkdf-force-iterations 1000 --key-file - $img
    printf $pw | cryptsetup open --key-file - $img $name
    mkfs.ext4 -q /dev/mapper/$name
    mkdir -p $mnt && mount /dev/mapper/$name $mnt
fi
writers=""
start_load() {
    case $1 in
        buffered) (while :; do dd if=/dev/zero of=$mnt/b bs=1M count=400 conv=notrunc status=none; done) & ;;
        direct) (while :; do dd if=/dev/zero of=$mnt/d bs=1M count=200 oflag=direct conv=notrunc status=none; done) & ;;
        fsync) (while :; do date >> $mnt/f; sync $mnt/f; done) & ;;
    esac
    writers="$writers $!"
    sleep 3
}
stop_load() {
    printf $pw | cryptsetup luksResume --key-file - $name
    for p in $writers; do pkill -CONT -P $p 2>/dev/null; kill -CONT $p 2>/dev/null; pkill -P $p; kill $p; done 2>/dev/null
    wait 2>/dev/null; writers=""
    sync
}
orig_dirty=$(sysctl -n vm.dirty_bytes) orig_bg=$(sysctl -n vm.dirty_background_bytes)
orig_ratio=$(sysctl -n vm.dirty_ratio) orig_bgratio=$(sysctl -n vm.dirty_background_ratio)
restore_dirty() {
    if [ "$orig_dirty" != 0 ]; then sysctl -q vm.dirty_bytes=$orig_dirty; else sysctl -q vm.dirty_ratio=$orig_ratio; fi
    if [ "$orig_bg" != 0 ]; then sysctl -q vm.dirty_background_bytes=$orig_bg; else sysctl -q vm.dirty_background_ratio=$orig_bgratio; fi
}

one() { # variant load
    v=$1; l=$2
    case $v in
        nowq) printf $pw | cryptsetup refresh --key-file - --perf-no_write_workqueue --perf-no_read_workqueue $name ;;
        dirty64) sysctl -q vm.dirty_bytes=67108864 vm.dirty_background_bytes=16777216 ;;
    esac
    start_load $l
    t0=$(now)
    case $v in
        sync500)
            sync & sp=$!
            i=0; while kill -0 $sp 2>/dev/null && [ $i -lt 50 ]; do sleep 0.01; i=$((i + 1)); done ;;
        syncpar)
            sync & ;;
        stopwriters)
            for p in $writers; do pkill -STOP -P $p; kill -STOP $p; done ;;
    esac
    t1=$(now)
    r=$($bench $name)
    t2=$(now)
    echo "RESULT $v $l pre=$(( (t1 - t0) / 1000000 )) suspend=${r% *} wipe=${r#* } total=$(( (t2 - t0) / 1000000 ))"
    stop_load
    case $v in
        nowq) printf $pw | cryptsetup refresh --key-file - $name ;;
        dirty64) restore_dirty ;;
    esac
}

for rep in $(seq $reps); do
    for l in buffered direct fsync; do
        for v in ${VARIANTS:-immediate sync500 syncpar stopwriters dirty64 nowq}; do one $v $l; done
    done
done
umount $mnt; cryptsetup close $name; rm -f $img
