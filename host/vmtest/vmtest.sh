#!/usr/bin/env bash
# End-to-end test of panicord in a test VM (PLAN.md C16):
#
#   vmtest.sh NAME [--real|--load]      NAME: debian | arch
#
# The dongle is the linux-device firmware build on this host (persistent flash, eFuse-like
# identity key), attached to the guest as a USB serial device (/dev/ttyUSB0). Steps: reset
# the VM, install the bundle
# (dist.sh: .deb / Arch package) with dpkg / pacman, init + enroll inside the guest, then
#   1 panicord --check
#   2 armed through systemd (dry run), motion -> trigger
#   3 watchdog: SIGSTOP while armed -> the VM resets
#   4 watchdog: a clean disarm does not reset
#   5 SIGKILL while armed (no watchdog) -> the restarted unit triggers (armed marker)
#   6 a dm-crypt volume opened while armed is taken over and covered (dry run)
#   7 --real / --load: real trigger (dry_run = false), every step timed against the power loss
#   8 --load: real trigger while writing (buffered, O_DIRECT, fsync loop, all at once); after
#     each power-off: boot, no filesystem errors, the device record arms again
#   9 --load: a file written right before the trigger survives in demo mode
#   --coord (PLAN.md C20-C22): refused plain reboots, panicorctl reboot/poweroff with a
#     workload service, motion during the shutdown, unannounced reboot, power button,
#     Ctrl-Alt-Del (armed: trigger), shutdown cap, the hook without panicord, removal/purge/reinstall
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
name=${1:?usage: vmtest.sh debian|arch [--real|--load|--stoptest|--coord|--control]}
real=${2:-}
# shellcheck disable=SC1091
. "$here/vm.env"
w="$VM_WORK/$name"
vmctl="$here/vmctl.py"
dev_build="${PANICOR_DEV_BUILD:-$root/firmware/test/linux-device/build-idf6}"
dev_elf="$dev_build/panicor-linux-device.elf"
pass=0
fail=0
ok() { echo "PASS: $1"; pass=$((pass + 1)); }
bad() { echo "FAIL: $1"; fail=$((fail + 1)); }
step() { echo "== $*"; }

[ -x "$dev_elf" ] || { echo "build firmware/test/linux-device first (idf.py --preview -B build-idf6 build)"; exit 2; }
pkgs=$(bash "$root/host/dist.sh")
deb=$(echo "$pkgs" | grep '\.deb$'); apkg=$(echo "$pkgs" | grep '\.pkg\.tar\.zst$')
[ -f "$deb" ] && [ -f "$apkg" ] || { echo "package build failed"; exit 2; }

# --- dongle on the host ---
dongle_pid=""
cleanup() {
    [ -n "$dongle_pid" ] && kill "$dongle_pid" 2>/dev/null
    "$here/vm.sh" stop "$name" >/dev/null 2>&1
}
trap cleanup EXIT
mkdir -p "$w"
export PANICOR_PTY_LINK="$w/dongle-tty" PANICOR_SIM_FLASH="$w/dongle-flash.bin" \
    PANICOR_SIM_EFUSE_KEY="$w/dongle-efuse.bin" PANICOR_SIM_MOTION="$w/motion" \
    PANICOR_SIM_STALL="$w/stall" PANICOR_SIM_TAMPER="$w/tamper"
rm -f "$PANICOR_PTY_LINK" "$PANICOR_SIM_FLASH" "$PANICOR_SIM_EFUSE_KEY" "$PANICOR_SIM_MOTION" "$PANICOR_SIM_STALL" "$PANICOR_SIM_TAMPER"
python3 -I "$root/firmware/test/linux-device/sim_flash.py" create "$PANICOR_SIM_FLASH" \
    "$dev_build/partition_table/partition-table.bin"
"$dev_elf" >"$w/dongle.log" 2>&1 &
dongle_pid=$!
for _ in $(seq 100); do [ -e "$PANICOR_PTY_LINK" ] && break; sleep 0.05; done
pty=$(readlink -f "$PANICOR_PTY_LINK")

# --- VM ---
"$here/vm.sh" stop "$name" >/dev/null 2>&1
"$here/vm.sh" reset "$name"
rm -rf "$w/share"/*
cp "$deb" "$apkg" "$w/share/"
case $name in
    debian) pkg_install="dpkg -i /mnt/host/$(basename "$deb")"; pkg_remove="dpkg -r panicor"; pkg_purge="dpkg -P panicor" ;;
    *) pkg_install="pacman -U --noconfirm /mnt/host/$(basename "$apkg")"; pkg_remove="pacman -R --noconfirm panicor"; pkg_purge="$pkg_remove" ;;
esac
PANICOR_DONGLE="$pty" "$here/vm.sh" start "$name" >/dev/null

boot() { # unlock the disk and log in on the serial console
    "$vmctl" "$name" unlock 240 && "$vmctl" "$name" login 240
}
sud() { "$vmctl" "$name" sudo "$@"; }
armed_within() { # $1 seconds: wait for ARMED of the current panicord unit run (invocation)
    sud "for i in \$(seq $(($1 * 2))); do inv=\$(systemctl show -p InvocationID --value panicord); [ -n \"\$inv\" ] && journalctl _SYSTEMD_INVOCATION_ID=\$inv --no-pager | grep -q 'ARMED' && exit 0; sleep 0.5; done; exit 1" $(($1 + 30)) >/dev/null
}
set_cfg() { # $1 = sed expression on /etc/panicor/panicor.toml (synced: power-offs follow)
    sud "sed -i '$1' /etc/panicor/panicor.toml && sync" 30 >/dev/null
}

step "boot $name"
boot || { bad "boot"; exit 1; }
ok "unlock + login over the serial console"

step "install the package"
if sud "mkdir -p /mnt/host && mount -t 9p -o trans=virtio,version=9p2000.L host /mnt/host && $pkg_install && test -x /usr/bin/panicorctl && test -x /usr/lib/systemd/system-shutdown/panicor && systemctl cat panicord >/dev/null" 300; then
    ok "package installed ($name)"
else
    bad "package install"
fi
# LOCKDOWN=integrity|confidentiality: boot the guest with kernel lockdown (PLAN.md C23)
if [ -n "${LOCKDOWN:-}" ]; then
    step "kernel lockdown=$LOCKDOWN"
    case $name in
        debian) sud "sed -i 's/^GRUB_CMDLINE_LINUX_DEFAULT=\"/&lockdown=$LOCKDOWN /' /etc/default/grub && update-grub && sync" 120 >/dev/null ;;
        *) sud "sed -i '1s/\$/ lockdown=$LOCKDOWN/' /etc/kernel/cmdline && mkinitcpio -P && sync" 300 >/dev/null ;;
    esac
    off=$(stat -c %s "$w/serial.log")
    sud "nohup systemctl reboot >/dev/null 2>&1 &" 30 >/dev/null
    for _ in $(seq 1200); do tail -c +"$off" "$w/serial.log" | grep -aq "BdsDxe: loading" && break; sleep 0.1; done
    boot && sud "mkdir -p /mnt/host && mount -t 9p -o trans=virtio,version=9p2000.L host /mnt/host" 60 >/dev/null
    sud "cat /sys/kernel/security/lockdown" 30 | grep -q "\[$LOCKDOWN\]" && ok "kernel lockdown active: [$LOCKDOWN]" || { bad "lockdown not active"; exit 1; }
fi
# The dongle as in production: a udev rule gives it /dev/panicor and the systemd device unit
# the service waits for. Only the USB serial driver differs (QEMU usb-serial is an FTDI
# adapter, ttyUSB; the ESP32-C5 is ttyACM), so the unit may also open ttyUSB devices.
sud "printf '%s\n' 'SUBSYSTEM==\"tty\", ATTRS{idVendor}==\"0403\", ATTRS{idProduct}==\"6001\", SYMLINK+=\"panicor\", TAG+=\"systemd\", MODE=\"0600\"' > /etc/udev/rules.d/99-panicor.rules && udevadm control --reload && udevadm trigger --subsystem-match=tty --action=add && udevadm settle && mkdir -p /etc/systemd/system/panicord.service.d && printf '[Service]\nDeviceAllow=char-ttyUSB rw\n' > /etc/systemd/system/panicord.service.d/vmtest.conf && systemctl daemon-reload && ls -l /dev/panicor" 60 && ok "udev rule: /dev/panicor" || bad "udev rule: /dev/panicor"

if [ "$real" = --control ]; then
    # --- C25: everything through panicorctl control --lines (stdin), then checks ---
    ftdi_rule() { sud "printf '%s\n' 'SUBSYSTEM==\"tty\", ATTRS{idVendor}==\"0403\", ATTRS{idProduct}==\"6001\", SYMLINK+=\"panicor\", TAG+=\"systemd\", MODE=\"0600\"' > /etc/udev/rules.d/99-panicor.rules && udevadm control --reload && udevadm trigger --subsystem-match=tty --action=add && udevadm settle && sync" 60 >/dev/null; }
    # an unfinished setup opens the wizard first: past its system check, then q (PLAN.md C38)
    wiz='\nq\n'
    ctl_lines() { # $1 = input lines (\n separated); output to stdout
        sud "printf '$1' | panicorctl control --lines 2>&1" 600
    }
    item() { # $1 = key: prints "level value" of a status item (from --json)
        sud "panicorctl status --json" 120 | grep '^{' | python3 -I -c "import json,sys; d=json.load(sys.stdin); print(next((i['level']+' '+i['value'] for s in d['sections'] for i in s['items'] if i['key']=='$1'), 'missing'))"
    }
    header() { sud "panicorctl status --json" 120 | grep '^{' | python3 -I -c "import json,sys; d=json.load(sys.stdin); print(d['$1'])"; }

    step "C25 status before anything"
    j=$(sud "panicorctl status --json" 120 | grep '^{')
    echo "$j" | python3 -I -c "import json,sys; d=json.load(sys.stdin); assert d['sections']" && ok "status --json is valid JSON" || bad "status --json: $j"
    [ "$(item config | cut -d' ' -f1)" = bad ] && ok "status: panicor.toml missing reported" || bad "status: config state"

    step "C25 init + enrol through control"
    out=$(ctl_lines "${wiz}init\\nn\\nenroll\\n/dev/panicor\\nburn\\n$(printf 'y\\n%.0s' $(seq 14))q\\n")
    echo "$out" | grep -aE "enrolled|FAILED|Write this|burn" | head -12
    grep -aq "Enrol the dongle: enrolled" <<<"$out" && ok "enrolled through control (eFuse burn after typing burn)" || bad "enrolment through control"
    ftdi_rule   # the printed rule is for the real dongle (303a:1001); the VM's is an FTDI adapter
    [ "$(item enrolment | cut -d' ' -f1)" = ok ] && ok "status: enrolment ok" || bad "status: enrolment $(item enrolment)"
    [ "$(item config | cut -d' ' -f1)" = ok ] && ok "status: panicor.toml created and valid" || bad "status: config $(item config)"

    step "C25 adopt: kernel.sysrq, init_on_free, power_off_ms, watchdog, calibration"
    sud "echo 438 > /proc/sys/kernel/sysrq" 30 >/dev/null   # same start on both (Arch has 16 already)
    sud "head -c 400M /dev/urandom > /var/tmp/cachefill && sync && cat /var/tmp/cachefill > /dev/null" 300 >/dev/null
    out=$(ctl_lines "${wiz}sysrq\\ny\\ninit_on_free\\ny\\nset:trigger.power_off_ms\\n20000\\nset:trigger.power_off_ms\\n900\\nyes\\ny\\nwatchdog\\ny\\ncalibrate\\nq\\n")
    echo "$out" | grep -aE "^  [-+] |FAILED|outside|ms per GB|kernel.sysrq =|takes effect" | head -14
    grep -aq "outside" <<<"$out" && ok "control refuses an out-of-range value" || bad "out-of-range value accepted"
    [ "$(sud "cat /proc/sys/kernel/sysrq" 30 | tail -1)" = 16 ] && ok "kernel.sysrq = 16 active at once" || bad "kernel.sysrq not 16"
    sud "grep -aq 'kernel.sysrq = 16' /etc/sysctl.d/99-panicor.conf && grep -aq 'power_off_ms = 900' /etc/panicor/panicor.toml && grep -aq '^watchdog = \"/dev/watchdog0\"' /etc/panicor/panicor.toml" 30 \
        && ok "files written: sysctl drop-in, power_off_ms, watchdog" || { bad "files not as expected"; sud "cat /etc/sysctl.d/99-panicor.conf; grep -v '^#' /etc/panicor/panicor.toml" 30; }
    grep -aq "ms per GB" <<<"$out" && ok "calibration measured on this VM: $(echo "$out" | grep -o '[0-9]* ms per GB' | head -1)" || bad "calibration"
    header reboot_needed | grep -aq init_on_free && ok "status: reboot needed for init_on_free=1" || bad "status: no reboot-needed note"
    sud "panicord --config /etc/panicor/panicor.toml --check" 60 >/dev/null && ok "panicord accepts the adopted configuration" || bad "panicord --check after adopting"

    step "C25 after the reboot"
    off=$(stat -c %s "$w/serial.log")
    sud "sync; nohup systemctl reboot >/dev/null 2>&1 &" 30 >/dev/null
    for _ in $(seq 1200); do tail -c +"$off" "$w/serial.log" | grep -aq "BdsDxe: loading" && break; sleep 0.1; done
    boot || { bad "boot"; exit 1; }
    sud "grep -o init_on_free=1 /proc/cmdline" 30 | grep -aq init_on_free && ok "init_on_free=1 active after the reboot" || bad "init_on_free not active"
    [ -z "$(header reboot_needed | tr -d '[]')" ] && ok "status: nothing waits for a reboot any more" || bad "status: still reboot needed: $(header reboot_needed)"
    [ "$(item drop_cache)" = "ok emptied" ] && ok "status: page cache emptied after the wipe (init_on_free active)" || bad "status: drop_cache $(item drop_cache)"
    item drop_time
    [ "$(item 'SysRq keyboard' | cut -d' ' -f1)" = ok ] && ok "status: SysRq keyboard ok (kernel.sysrq = 16 after the boot)" || bad "status: sysrq"
    out=$(ctl_lines "${wiz}enable\\nq\\n")
    armed_within 60 && ok "Service -> Arm now and after every boot, through control: armed" || bad "not armed after enable"
    sud "journalctl -u panicord -b --no-pager | grep -aq 'page cache after the wipe: emptied'" 30 && ok "panicord: page cache emptied in the trigger" || bad "panicord: drop_cache not active"
    [ "$(header daemon)" = "ARMED (dry run: only logs)" ] && ok "status header: armed (dry run)" || bad "status header: $(header daemon)"

    step "panicorctl disarm and arm"
    # the emulated USB link stalls for more than 300 ms now and then: an alarm, which ends the dry run
    sud "sed -i '/^dry_run/a [link]\ntimeout_ms = 1000' /etc/panicor/panicor.toml && panicord --config /etc/panicor/panicor.toml --check >/dev/null && systemctl restart panicord" 60 >/dev/null || bad "link timeout for the VM"
    armed_within 60 || bad "not armed with the new link timeout"
    panicord_log() { sud "journalctl -u panicord -b --no-pager -o short-monotonic | grep -v ': check ' | tail -25" 30; }
    out=$(sud "panicorctl disarm 2>&1; echo rc=\$?" 60)
    grep -aq "DISARMED until the next reboot" <<<"$out" && grep -aq "rc=0" <<<"$out" && ok "disarm until the next reboot" || { bad "disarm: $out"; panicord_log; }
    [ "$(header daemon)" = "DISARMED" ] && ok "status header: DISARMED" || bad "status header: $(header daemon)"
    sud "! systemctl is-active -q panicord && systemctl is-enabled -q panicord" 30 >/dev/null && ok "panicord ended, still set for the next boot" || bad "unit state after disarm"
    sud "journalctl -t panicorctl -b --no-pager | grep -aq 'disarming requested by' && journalctl -u panicord -b --no-pager | grep -aq 'stop requested: disarmed'" 30 >/dev/null \
        && ok "journal: who disarmed, and a clean disarm" || bad "journal of the disarm"
    out=$(sud "panicorctl arm 2>&1; echo rc=\$?" 60)
    grep -aq "ARMED: dry run" <<<"$out" && grep -aq "rc=0" <<<"$out" && ok "arm waits until armed" || bad "arm: $out"
    out=$(sud "panicorctl disarm --permanent 2>&1; echo rc=\$?" 60)
    grep -aq "also after a reboot" <<<"$out" && grep -aq "rc=0" <<<"$out" && sud "! systemctl is-enabled -q panicord" 30 >/dev/null && ok "disarm --permanent" || bad "disarm --permanent: $out"
    out=$(ctl_lines "${wiz}enable\\nq\\n")
    grep -aq "ARMED: dry run" <<<"$out" && [ "$(header daemon)" = "ARMED (dry run: only logs)" ] && ok "armed again, now and after every boot, through control" || bad "arm through control: $(tail -5 <<<"$out")"
    out=$(ctl_lines "disarm\\nn\\ndisarm\\ny\\nq\\n")
    grep -aq "still armed, nothing changed" <<<"$out" && [ "$(header daemon)" = "DISARMED" ] && ok "disarm through control asks first" || { bad "disarm through control: $(tail -5 <<<"$out")"; panicord_log; }
    echo "$name: $pass passed, $fail failed"
    [ "$fail" = 0 ]; exit
fi

step "enrol (panicorctl setup --answers)"
# udev_rule = false: the simulated dongle is an FTDI adapter (the rule above), not the
# Espressif USB serial the enrolment's rule matches
sud "printf '%s\\n' 'recommendations = true' 'confirm_irreversible = true' '[identity]' 'role = \"dev\"' \
    '[enroll]' 'port = \"/dev/panicor\"' 'burn_ecdsa_key = true' 'udev_rule = false' '[settings]' '\"system.watchdog\" = \"/dev/watchdog0\"' > /root/answers.toml" 30 >/dev/null
if sud "panicorctl setup --answers /root/answers.toml > /root/setup.txt 2>&1; rc=\$?; tail -3 /root/setup.txt; exit \$rc" 120; then
    ok "setup --answers: identity, enrolment over /dev/panicor, values"
else
    bad "setup --answers"; sud "cat /root/answers.toml /root/setup.txt" 30
fi
sud "sync; grep -E '^(dry_run|watchdog|on_hotplug|topology) ' /etc/panicor/panicor.toml" 30

step "1 check"
sud "panicord --config /etc/panicor/panicor.toml --check" 60 && ok "panicord --check" || bad "panicord --check"

if [ "$real" = --coord ]; then
    # --- C20/C21/C22: coordinated reboot/power-off, the caught shutdown paths, removal ---
    qpid() { cat "$w/qemu.pid" 2>/dev/null; }
    alive() { kill -0 "$(qpid)" 2>/dev/null; }
    wait_down() { # $1 s: until QEMU ended (power-off)
        for _ in $(seq $(($1 * 10))); do alive || return 0; sleep 0.1; done; return 1
    }
    restart() { PANICOR_DONGLE="$pty" "$here/vm.sh" start "$name" >/dev/null && boot && sud "mkdir -p /mnt/host && mount -t 9p -o trans=virtio,version=9p2000.L host /mnt/host" 60 >/dev/null; }
    serial_since() { tail -c +"$1" "$w/serial.log" | tr -d '\r' | grep -a "$2"; }
    mark() { stat -c %s "$w/serial.log"; }
    # what comes after a shutdown request: "reboot" (next LUKS prompt, QEMU alive) or "off"
    outcome_of() { # $1 s; serial output since $off
        local t=$(($1 * 10))
        for _ in $(seq "$t"); do
            alive || { echo off; return; }
            tail -c +"$off" "$w/serial.log" | grep -aq "BdsDxe: loading" && { echo reboot; return; }
            sleep 0.1
        done
        echo running
    }
    # stand-in for Docker & co.: writes all the time; its stop takes STOP_DELAY s and writes
    sud "mkdir -p /var/lib/vmtest && echo 3 > /etc/vmtest-stop-delay && printf '%s\n' '[Unit]' 'Description=vmtest workload' '[Service]' 'ExecStart=/bin/sh -c \"while :; do date +%%s.%%N >> /var/lib/vmtest/data; sleep 0.1; done\"' 'ExecStop=/bin/sh -c \"sleep \$\$(cat /etc/vmtest-stop-delay); echo clean-stop >> /var/lib/vmtest/stopped\"' 'TimeoutStopSec=300' '[Install]' 'WantedBy=multi-user.target' > /etc/systemd/system/vmtest-workload.service && systemctl daemon-reload && systemctl enable --now vmtest-workload && systemctl enable panicord && sync" 60 >/dev/null
    set_cfg 's/^dry_run = true/dry_run = false/'
    before() { # a file written right before the shutdown, not synced: prints its checksum
        sud "head -c 16M /dev/urandom > /var/lib/vmtest/before.bin && sha256sum /var/lib/vmtest/before.bin | cut -c1-64" 60 | tail -1
    }
    after_boot_checks() { # label sum
        local got; got=$(sud "sha256sum /var/lib/vmtest/before.bin | cut -c1-64" 60 | tail -1)
        [ "$got" = "$2" ] && ok "$1: data written right before the shutdown intact" || bad "$1: data lost (${got:-missing})"
        sud "tail -1 /var/lib/vmtest/stopped 2>/dev/null; rm -f /var/lib/vmtest/stopped" 30 | grep -q clean-stop \
            && ok "$1: the workload was stopped in order (its stop ran and wrote)" || bad "$1: workload not stopped cleanly"
        local e; e=$(fs_errors)
        [ -z "$e" ] && ok "$1: no filesystem errors" || bad "$1: filesystem errors: $e"
        armed_within 60 && ok "$1: panicord armed again after the boot (enabled, record intact)" || bad "$1: not armed after the boot"
    }
    fs_errors() { sud "dmesg | grep -iE \"EXT4-fs error|BTRFS (error|critical)|I/O error|corruption\" | grep -v journald | head -3" 30 | grep -v "__panicor_\|^\$ "; }

    step "C1 armed: plain reboot/power-off requests are refused"
    sud "systemctl start panicord" 60 >/dev/null
    armed_within 30 || bad "arming"
    out=$(sud "systemctl reboot 2>&1; echo rc=\$?" 30)
    sleep 2
    if alive && echo "$out" | grep -q panicorctl; then ok "root systemctl reboot refused, points to panicorctl"; else bad "systemctl reboot not refused: $out"; fi
    out=$("$vmctl" "$name" run "busctl call org.freedesktop.login1 /org/freedesktop/login1 org.freedesktop.login1.Manager Reboot b false 2>&1; echo rc=\$?" 30)
    sleep 2
    if alive && ! echo "$out" | grep -q "rc=0"; then ok "desktop/logind reboot as user refused"; else bad "logind reboot as user not refused: $out"; fi

    step "C2 panicorctl reboot while armed"
    sum=$(before)
    off=$(mark)
    sud "nohup panicorctl reboot >/dev/null 2>&1 &" 30 >/dev/null
    res=$(outcome_of 120)
    [ "$res" = reboot ] && ok "coordinated reboot: the VM rebooted (no trigger)" || bad "coordinated reboot: $res"
    serial_since "$off" "panicor hook: keys wiped" >/dev/null && ok "shutdown hook wiped the keys before the reboot" || bad "no hook key wipe on the serial console"
    serial_since "$off" "panicor: TRIGGER" >/dev/null && bad "a trigger fired during the coordinated reboot" || ok "no trigger during the coordinated reboot"
    if [ "$res" = reboot ]; then boot && sud "mkdir -p /mnt/host && mount -t 9p -o trans=virtio,version=9p2000.L host /mnt/host" 60 >/dev/null && after_boot_checks "reboot" "$sum"; else restart; fi
    sud "journalctl -b -1 -u panicord --no-pager | grep -q 'coordinated reboot: disarmed'" 30 && ok "journal: coordinated reboot disarmed" || bad "journal: no coordinated disarm"

    step "C3 panicorctl poweroff while armed"
    sum=$(before); off=$(mark)
    sud "nohup panicorctl poweroff >/dev/null 2>&1 &" 30 >/dev/null
    for _ in $(seq 1200); do serial_since "$off" "panicor hook: keys wiped" >/dev/null && break; alive || break; sleep 0.1; done
    th=$(date +%s%N)
    res=$(outcome_of 120)
    dt=$((($(date +%s%N) - th) / 1000000))
    [ "$res" = off ] && ok "coordinated power-off: the VM powered off" || bad "coordinated power-off: $res"
    [ "$res" = off ] && [ "$dt" -le 5000 ] && ok "power cut ${dt} ms after the hook's key wipe" || bad "power cut only ${dt} ms after the hook"
    serial_since "$off" "panicor hook: keys wiped" >/dev/null && ok "hook wiped the keys before the power-off" || bad "no hook key wipe"
    serial_since "$off" "panicor: TRIGGER" >/dev/null && bad "a trigger fired during the coordinated power-off" || ok "no trigger"
    restart && after_boot_checks "poweroff" "$sum"

    step "C4 motion during a coordinated shutdown triggers"
    sud "echo 30 > /etc/vmtest-stop-delay && sync" 30 >/dev/null
    off=$(mark)
    sud "nohup panicorctl poweroff >/dev/null 2>&1 &" 30 >/dev/null
    sleep 6
    t0=$(date +%s%N); touch "$PANICOR_SIM_MOTION"
    if wait_down 10; then ok "motion 6 s into the shutdown: powered off $((($(date +%s%N) - t0) / 1000000)) ms later"; else bad "motion during the shutdown: still running"; fi
    rm -f "$PANICOR_SIM_MOTION"
    serial_since "$off" "panicor: motion threshold exceeded" >/dev/null && ok "serial: trigger reason motion" || bad "serial: no motion trigger"
    restart; sud "echo 3 > /etc/vmtest-stop-delay; rm -f /var/lib/vmtest/stopped; sync" 30 >/dev/null; armed_within 60 >/dev/null

    step "C5 unannounced reboot: refused through logind, triggers when forced through PID 1 (F1)"
    sud "systemctl reboot -i 2>&1 | tail -1" 30
    sleep 3
    alive && ok "systemctl reboot -i (logind) without panicorctl: refused, still armed" || { bad "systemctl reboot -i went through"; restart; }
    off=$(mark)
    sud "nohup systemctl start reboot.target --job-mode=replace-irreversibly >/dev/null 2>&1 &" 30 >/dev/null
    res=$(outcome_of 60)
    [ "$res" = off ] && ok "reboot through PID 1 without panicorctl: power-off instead of a reboot" || bad "unannounced reboot: $res"
    serial_since "$off" "unannounced\|stop signal during" >/dev/null && ok "serial: reason unannounced shutdown" || bad "serial: reason not seen"
    restart; armed_within 60 >/dev/null

    step "C6/C37 power button while armed: trigger"
    off=$(mark)
    "$vmctl" "$name" qmp '{"execute":"system_powerdown"}' >/dev/null
    res=$(outcome_of 120)
    [ "$res" = off ] && ok "power button: powered off" || bad "power button: $res"
    serial_since "$off" "panicor: TRIGGER" >/dev/null && ok "power button: trigger" || bad "power button: no trigger"
    restart; armed_within 60 >/dev/null

    step "C7/C37 Ctrl-Alt-Del: armed -> trigger, not armed -> reboot"
    off=$(mark)
    "$vmctl" "$name" key ctrl+alt+delete >/dev/null
    res=$(outcome_of 120)
    [ "$res" = off ] && ok "Ctrl-Alt-Del while armed: powered off" || bad "Ctrl-Alt-Del armed: $res"
    serial_since "$off" "panicor: TRIGGER" >/dev/null && ok "Ctrl-Alt-Del: trigger" || bad "Ctrl-Alt-Del: no trigger"
    restart
    sud "systemctl stop panicord" 60 >/dev/null
    off=$(mark)
    "$vmctl" "$name" key ctrl+alt+delete >/dev/null
    res=$(outcome_of 120)
    [ "$res" = reboot ] && ok "Ctrl-Alt-Del not armed: reboot" || bad "Ctrl-Alt-Del not armed: $res"
    [ "$res" = reboot ] && boot || restart
    sud "mkdir -p /mnt/host && mount -t 9p -o trans=virtio,version=9p2000.L host /mnt/host" 60 >/dev/null
    armed_within 60 >/dev/null

    step "C8 coordinated shutdown beyond shutdown_cap_s triggers"
    set_cfg '/^shutdown_cap_s = /d; s/^\[system\]/[system]\nshutdown_cap_s = 15/'
    sud "echo 60 > /etc/vmtest-stop-delay; systemctl restart panicord; sync" 60 >/dev/null
    armed_within 60 || bad "arming (cap)"
    off=$(mark); t0=$(date +%s)
    sud "nohup panicorctl reboot >/dev/null 2>&1 &" 30 >/dev/null
    res=$(outcome_of 90)
    el=$(($(date +%s) - t0))
    [ "$res" = off ] && [ "$el" -ge 14 ] && [ "$el" -le 40 ] && ok "cap 15 s: powered off after $el s (instead of the reboot)" || bad "cap: $res after $el s"
    serial_since "$off" "shutdown_cap_s" >/dev/null && ok "serial: reason shutdown cap" || bad "serial: cap reason not seen"
    restart; set_cfg '/^shutdown_cap_s = /d'; sud "echo 3 > /etc/vmtest-stop-delay; systemctl restart panicord; sync" 60 >/dev/null

    step "C9 shutdown hook without panicord"
    sud "systemctl disable --now panicord" 60 >/dev/null
    off=$(mark)
    sud "nohup systemctl reboot >/dev/null 2>&1 &" 30 >/dev/null
    res=$(outcome_of 120)
    [ "$res" = reboot ] && serial_since "$off" "panicor hook: keys wiped" >/dev/null && ok "plain reboot without panicord: hook wiped the keys" || bad "hook without panicord: $res"
    [ "$res" = reboot ] && boot || restart
    sud "mkdir -p /mnt/host && mount -t 9p -o trans=virtio,version=9p2000.L host /mnt/host" 60 >/dev/null

    step "C10 removal while armed, purge, reinstall"
    sud "systemctl enable --now panicord" 60 >/dev/null
    armed_within 60 || bad "arming (removal)"
    sud "$pkg_remove" 120 | tail -3
    sleep 3
    alive && ok "removal while armed: no trigger" || { bad "removal while armed powered off"; restart; }
    left=$(sud "ls -d /usr/bin/panicord /usr/bin/panicorctl /usr/bin/panicor-provision /usr/lib/systemd/system/panicord.service /usr/lib/systemd/system-shutdown/panicor /usr/lib/systemd/system.conf.d/panicor.conf /etc/systemd/system/ctrl-alt-del.target /usr/share/panicor 2>/dev/null" 30 | grep -v '^\$' | grep '^/')
    [ -z "$left" ] && ok "removed: no package file left" || bad "left after removal: $left"
    sud "systemctl show -p CtrlAltDelBurstAction | grep -q reboot-force && systemctl cat ctrl-alt-del.target | grep -q /usr/lib/systemd/system" 30 \
        && ok "Ctrl-Alt-Del and its burst action are systemd's again" || bad "Ctrl-Alt-Del not restored"
    sud "ls /etc/panicor/host.key /var/lib/panicor/*.rec" 30 >/dev/null && ok "removal kept keys and device records" || bad "removal deleted keys or records"
    if [ "$name" = debian ]; then
        sud "$pkg_purge" 120 >/dev/null
        sud "test ! -e /var/lib/panicor && test -e /etc/panicor/host.key" 30 && ok "purge: records gone, key material kept" || bad "purge"
        sud "cp /root/enroll.txt /dev/null" 30 >/dev/null
    fi
    sud "$pkg_install" 120 >/dev/null && ok "reinstall" || bad "reinstall"
    if [ "$name" = debian ]; then
        # purge removed the records: enrol again (the device keeps its identity, new epoch)
        echo "NOTE: debian: re-enrolment needed after purge"
    else
        sud "systemctl enable --now panicord" 60 >/dev/null
        armed_within 60 && ok "reinstalled package arms with the kept configuration and record" || bad "reinstall: no arming"
    fi
    echo "$name: $pass passed, $fail failed"
    [ "$fail" = 0 ]; exit
fi

step "2 dry run through systemd, motion"
sud "systemctl start panicord" 60 >/dev/null
if armed_within 30; then
    ok "armed through systemd (watchdog configured)"
    touch "$PANICOR_SIM_MOTION"
    sleep 3
    rm -f "$PANICOR_SIM_MOTION"
    sud "journalctl -u panicord -b --no-pager | grep -q 'triggered: motion'" 30 && ok "motion -> trigger (dry run)" || bad "motion trigger"
else
    bad "arming through systemd"; sud "journalctl -u panicord -b --no-pager | tail -8" 30
fi

step "3 watchdog: SIGSTOP while armed resets the VM"
sud "journalctl --rotate >/dev/null 2>&1; systemctl start panicord" 60 >/dev/null
if armed_within 30; then
    start=$(date +%s)
    sud "kill -STOP \$(systemctl show -p MainPID --value panicord)" 30 >/dev/null
    if "$vmctl" "$name" expect "BdsDxe|GNU GRUB|Linux Boot Manager" 60 >/dev/null; then
        ok "VM reset by the watchdog $(($(date +%s) - start)) s after SIGSTOP"
    else
        bad "no watchdog reset"
    fi
    boot || bad "boot after the watchdog reset"
else
    bad "arming (watchdog)"
fi

step "4 watchdog: clean disarm, no reset"
sud "systemctl start panicord" 60 >/dev/null
if armed_within 30; then
    sud "systemctl stop panicord" 60 >/dev/null
    if "$vmctl" "$name" expect "BdsDxe|GNU GRUB|Linux Boot Manager" 20 >/dev/null 2>&1; then
        bad "VM reset after a clean disarm"
        boot
    else
        ok "clean disarm: watchdog stopped (no reset within 20 s)"
    fi
else
    bad "arming (disarm test)"
fi

step "5 SIGKILL while armed (watchdog off) -> restart triggers"
set_cfg 's#^watchdog = #\#watchdog = #'
sud "systemctl start panicord" 60 >/dev/null
if armed_within 30; then
    sud "kill -KILL \$(systemctl show -p MainPID --value panicord)" 30 >/dev/null
    sleep 6
    sud "journalctl -u panicord -b --no-pager | grep -q 'previous panicord ended while armed'" 30 \
        && ok "restart after SIGKILL triggers (armed marker)" || bad "no trigger after SIGKILL"
else
    bad "arming (SIGKILL test)"
fi
sud "systemctl reset-failed panicord; rm -f /run/panicor/armed" 30 >/dev/null

if [ "$real" = --stoptest ]; then
    step "S clean stop while armed (dry_run = false; STOPTEST_DRY=1: dry run, journal kept), ${STOPTEST_N:-5} times"
    [ -n "${STOPTEST_DRY:-}" ] || set_cfg 's/^dry_run = true/dry_run = false/'
    for i in $(seq "${STOPTEST_N:-5}"); do
        sud "systemctl start panicord" 60 >/dev/null
        armed_within 30 || { bad "stop test $i: arming"; continue; }
        off=$(stat -c %s "$w/serial.log")
        sud "systemctl stop panicord; systemctl reset-failed panicord" 60 >/dev/null
        sleep 8
        if kill -0 "$(cat "$w/qemu.pid")" 2>/dev/null; then
            ok "stop test $i: VM still running after a clean stop"
        else
            bad "stop test $i: VM powered off on a clean stop; serial since the stop: $(tail -c +"$off" "$w/serial.log" | grep -a 'panicor:' | tr -d '\r' | tr '\n' '|')"
            PANICOR_DONGLE="$pty" "$here/vm.sh" start "$name" >/dev/null && boot
        fi
    done
    sud "journalctl -u panicord -b --no-pager | grep -E 'stop|disarm|TRIGGER|shutdown|rule out' | tail -${STOPTEST_N:-5}0" 30
    echo "$name: $pass passed, $fail failed"
    exit 0
fi

# --- 6: a dm-crypt volume opened while armed is covered (dry run) ---
step "6 dm-crypt volume opened while armed (dry run)"
sud "truncate -s 64M /var/tmp/luks.img && printf panicortest | cryptsetup luksFormat --batch-mode --type luks2 --pbkdf pbkdf2 --pbkdf-force-iterations 1000 --key-file - /var/tmp/luks.img" 120 >/dev/null
sud "systemctl start panicord" 60 >/dev/null
if armed_within 30; then
    sud "printf panicortest | cryptsetup open --key-file - /var/tmp/luks.img panicortest" 60 >/dev/null
    sleep 3
    sud "journalctl -u panicord -b --no-pager | grep -q \"dm-crypt device .panicortest. appeared while armed\"" 30 \
        && ok "volume opened while armed is taken over" || bad "volume opened while armed not taken over"
    touch "$PANICOR_SIM_MOTION"; sleep 3; rm -f "$PANICOR_SIM_MOTION"
    sud "journalctl -u panicord -b --no-pager | grep -q \"would wipe dm-crypt key of .panicortest.\"" 30 \
        && ok "trigger covers it (dry run wipe)" || bad "trigger does not cover the new volume"
else
    bad "arming (rescan test)"
fi
sud "systemctl reset-failed panicord; cryptsetup close panicortest; sync" 60 >/dev/null

restart() { # power the VM on again after a power-off, unlock, log in
    PANICOR_DONGLE="$pty" "$here/vm.sh" start "$name" >/dev/null && boot
}
fs_errors() { # filesystem errors in the kernel log of this boot
    # (journald renaming its unclean journal file after a power loss is expected, not an error)
    sud "dmesg | grep -iE \"EXT4-fs error|BTRFS (error|critical)|I/O error|corruption\" | grep -v journald | head -3" 30 | grep -v "__panicor_\|^\$ "
}
results="$w/trigger-times.txt"
: >"$results"

# real_trigger LABEL [COMMAND started in the guest before the trigger]
# Arms for real, starts COMMAND (load), triggers by motion and times every step against the
# power loss with host timestamps of the serial console lines. Then powers the VM on again
# and checks: no filesystem errors, the device record still arms.
space_ok() { # the overlay grows with every write in the guest: stop before the host disk is full
    local free; free=$(df --output=avail -k "$VM_WORK" | tail -1)
    [ "$free" -gt 1500000 ] || { echo "ABORT: less than 1.5 GB free on the host for $VM_WORK"; exit 3; }
}
real_trigger() {
    space_ok
    local label=$1 load=${2:-}
    sud "systemctl start panicord" 60 >/dev/null
    if ! armed_within 30; then bad "$label: arming"; sud "journalctl -u panicord -b --no-pager | tail -6" 30; return 1; fi
    if [ -n "$load" ]; then
        sud "rm -f /var/tmp/load-*; nohup sh -c '$load' >/dev/null 2>&1 &" 30 >/dev/null
        sleep 4
    fi
    local ts="$w/ts-$label.log" pid
    python3 -I "$here/serialts.py" "$w/serial.log" >"$ts" & local tsp=$!
    sleep 0.2
    pid=$(cat "$w/qemu.pid")
    local t0; t0=$(date +%s%N)
    touch "$PANICOR_SIM_MOTION"
    for _ in $(seq 3000); do kill -0 "$pid" 2>/dev/null || break; sleep 0.002; done
    local tend; tend=$(date +%s%N)
    sleep 0.1; kill "$tsp" 2>/dev/null; rm -f "$PANICOR_SIM_MOTION"
    if kill -0 "$pid" 2>/dev/null; then bad "$label: VM still running 6 s after the trigger"; return 1; fi
    at() { awk -v m="$1" 'index($0, m) { print $1; exit }' "$ts"; }
    ms() { [ -n "$1" ] && echo $((($1 - t0) / 1000000)) || echo "-"; }
    local line
    line="$label: motion->power lost $(ms "$tend") ms | TRIGGER $(ms "$(at 'panicor: TRIGGER')") sync done $(ms "$(at 'panicor: sync done')") wipe done $(ms "$(at 'panicor: wipe done')") power off $(ms "$(at 'panicor: power off')") kernel 'Power down' $(ms "$(at 'reboot: Power down')") ms"
    echo "$line" >>"$results"
    ok "$line"
    restart || { bad "$label: boot after the power-off"; return 1; }
    local e; e=$(fs_errors)
    [ -z "$e" ] && ok "$label: no filesystem errors after the power-off" || bad "$label: filesystem errors: $e"
    sud "systemctl start panicord" 60 >/dev/null
    armed_within 30 && ok "$label: device record intact, arms again" || bad "$label: does not arm again"
    sud "systemctl stop panicord; sleep 1; systemctl reset-failed panicord" 60 >/dev/null
    if ! "$vmctl" "$name" sudo "true" 20 >/dev/null 2>&1; then
        bad "$label: VM went down on a clean stop (serial: $(grep -a 'panicor:' "$w/serial.log" | tail -3 | tr '\n' ' '))"
        restart
    fi
}

if [ "$real" = --real ] || [ "$real" = --load ]; then
    step "7 real trigger, idle (a volume opened while armed is wiped too)"
    set_cfg 's/^dry_run = true/dry_run = false/'
    sud "printf panicortest | cryptsetup open --key-file - /var/tmp/luks.img panicortest" 60 >/dev/null
    real_trigger idle
fi

if [ "$real" = --load ]; then
    step "8 real trigger under disk load"
    real_trigger buffered 'dd if=/dev/zero of=/var/tmp/load-b bs=1M count=300 status=none'
    real_trigger direct 'dd if=/dev/zero of=/var/tmp/load-d bs=1M count=150 oflag=direct status=none'
    real_trigger fsync 'while :; do date >> /var/tmp/load-f; sync /var/tmp/load-f; done'
    real_trigger all 'dd if=/dev/zero of=/var/tmp/load-b bs=1M count=300 status=none & dd if=/dev/zero of=/var/tmp/load-d bs=1M count=150 oflag=direct status=none & while :; do date >> /var/tmp/load-f; sync /var/tmp/load-f; done'

    step "9 demo mode: data written right before the trigger survives"
    for mode in protect demo; do
        set_cfg "s/^mode = .*/mode = \"$mode\"/"
        sum=$(sud "head -c 64M /dev/urandom > /var/tmp/demo.bin && sha256sum /var/tmp/demo.bin | cut -c1-64" 60 | tail -1)
        real_trigger "file-$mode" || continue
        after=$(sud "sha256sum /var/tmp/demo.bin 2>/dev/null | cut -c1-64" 60 | tail -1)
        if [ "$mode" = demo ]; then
            [ "$after" = "$sum" ] && ok "demo: 64 MB file written right before the trigger intact" \
                || bad "demo: file lost or damaged (${after:-missing})"
        else
            [ "$after" = "$sum" ] && echo "NOTE: protect: the file survived too (sync finished within sync_ms)" \
                || echo "NOTE: protect: the file did not survive (expected: power loss semantics)"
        fi
    done
fi
echo "trigger times: $results"; cat "$results" 2>/dev/null
echo "$name: $pass passed, $fail failed (serial log $w/serial.log, dongle log $w/dongle.log)"
[ "$fail" = 0 ]
