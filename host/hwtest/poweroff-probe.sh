#!/usr/bin/env bash
# Test machine: power it off by one route and mark the moment in the kernel log, for
# measuring on real hardware which route works and how fast (PLAN.md C18, step 6).
#
#   sudo poweroff-probe.sh --yes ROUTE [--load] [--netconsole IP[:PORT]]
#     ROUTE: sysrq    echo o > /proc/sysrq-trigger
#            syscall  systemctl poweroff -ff --no-sync  (the reboot(POWER_OFF) system call)
#     --load            write to the root filesystem (buffered, O_DIRECT, fsync loop) first
#     --netconsole IP   send the kernel log to listen.py on IP (UDP 6666) via netconsole
#
# THIS POWERS THE MACHINE OFF WITHOUT SYNCING: unsaved data is lost. Use a test machine.
# On the second machine: python3 listen.py udp   (or listen.py serial /dev/ttyUSB0).
# Write down per run: the RESULT line, whether the power really went off (fans, LEDs, power
# meter: standby watts) and anything odd (hang, reboot instead of power-off, black screen
# with fans running). docs/hardware-tests.md 1.7 has the table.
set -euo pipefail
yes= route= load= nc=
while [ $# -gt 0 ]; do
    case $1 in
        --yes) yes=1 ;;
        --load) load=1 ;;
        --netconsole) nc=$2; shift ;;
        sysrq|syscall) route=$1 ;;
        *) sed -n '2,17p' "$0"; exit 2 ;;
    esac
    shift
done
[ -n "$route" ] || { sed -n '2,17p' "$0"; exit 2; }
[ -n "$yes" ] || { echo "refusing without --yes: this powers the machine off without syncing"; exit 2; }
[ "$(id -u)" = 0 ] || { echo "run as root"; exit 2; }

echo "kernel $(uname -r), lockdown: $(cat /sys/kernel/security/lockdown 2>/dev/null || echo n/a)"
if [ -n "$nc" ]; then
    ip=${nc%%:*}; port=${nc##*:}; [ "$port" = "$nc" ] && port=6666
    dev=$(ip route get "$ip" | awk '{for (i=1;i<NF;i++) if ($i=="dev") print $(i+1); exit}')
    modprobe -r netconsole 2>/dev/null || true
    modprobe netconsole netconsole="@/$dev,$port@$ip/"
    dmesg -n 8   # everything to the consoles
    echo "netconsole -> $ip:$port via $dev"
fi
if [ -n "$load" ]; then
    rm -f /var/tmp/hwtest-load-*
    dd if=/dev/zero of=/var/tmp/hwtest-load-b bs=1M count=4000 status=none &
    dd if=/dev/zero of=/var/tmp/hwtest-load-d bs=1M count=4000 oflag=direct status=none &
    (while :; do date >> /var/tmp/hwtest-load-f; sync /var/tmp/hwtest-load-f; done) &
    echo "load running, power-off in 5 s"; sleep 5
else
    echo "power-off in 3 s"; sleep 3
fi
printf '<3>hwtest: go route=%s load=%s\n' "$route" "${load:-0}" > /dev/kmsg
case $route in
    sysrq) echo o > /proc/sysrq-trigger ;;
    syscall) systemctl poweroff -ff --no-sync ;;
esac
sleep 30
echo "still running 30 s after the power-off request ($route)" | tee /dev/kmsg
