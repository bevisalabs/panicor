#!/usr/bin/env bash
# End-to-end test of panicord in a test VM (PLAN.md C16):
#
#   vmtest.sh NAME [--real]      NAME: debian | arch
#
# The dongle is the linux-device firmware build on this host (persistent flash, eFuse-like
# identity key), attached to the guest as a USB serial device (/dev/ttyUSB0). Steps: reset
# the VM, install the bundle
# (dist.sh) with install.sh, init + enroll inside the guest, then
#   1 panicord --check
#   2 armed through systemd (dry run), motion -> trigger
#   3 watchdog: SIGSTOP while armed -> the VM resets
#   4 watchdog: a clean disarm does not reset
#   5 SIGKILL while armed (no watchdog) -> the restarted unit triggers (armed marker)
#   6 --real: real trigger (dry_run = false): key wipe + power off, time measured
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
name=${1:?usage: vmtest.sh debian|arch [--real]}
real=${2:-}
# shellcheck disable=SC1091
. "$here/vm.env"
w="$VM_WORK/$name"
vmctl="$here/vmctl.py"
dev_elf="$root/firmware/test/linux-device/build/panicor-linux-device.elf"
pass=0
fail=0
ok() { echo "PASS: $1"; pass=$((pass + 1)); }
bad() { echo "FAIL: $1"; fail=$((fail + 1)); }
step() { echo "== $*"; }

[ -x "$dev_elf" ] || { echo "build firmware/test/linux-device first"; exit 2; }
bundle=$(bash "$root/host/dist.sh" | tail -1)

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
rm -f "$PANICOR_SIM_FLASH" "$PANICOR_SIM_EFUSE_KEY" "$PANICOR_SIM_MOTION" "$PANICOR_SIM_STALL" "$PANICOR_SIM_TAMPER"
python3 -I "$root/firmware/test/linux-device/sim_flash.py" create "$PANICOR_SIM_FLASH" \
    "$root/firmware/test/linux-device/build/partition_table/partition-table.bin"
"$dev_elf" >"$w/dongle.log" 2>&1 &
dongle_pid=$!
for _ in $(seq 100); do [ -e "$PANICOR_PTY_LINK" ] && break; sleep 0.05; done
pty=$(readlink -f "$PANICOR_PTY_LINK")

# --- VM ---
"$here/vm.sh" stop "$name" >/dev/null 2>&1
"$here/vm.sh" reset "$name"
rm -rf "$w/share"/*
tar -C "$w/share" -xzf "$bundle"
bdir=$(basename "$bundle" .tar.gz)
PANICOR_DONGLE="$pty" "$here/vm.sh" start "$name" >/dev/null

boot() { # unlock the disk and log in on the serial console
    "$vmctl" "$name" unlock 240 && "$vmctl" "$name" login 240
}
sud() { "$vmctl" "$name" sudo "$@"; }
armed_within() { # $1 seconds: wait for ARMED of the current panicord unit run (invocation)
    sud "for i in \$(seq $(($1 * 2))); do inv=\$(systemctl show -p InvocationID --value panicord); [ -n \"\$inv\" ] && journalctl _SYSTEMD_INVOCATION_ID=\$inv --no-pager | grep -q 'ARMED' && exit 0; sleep 0.5; done; exit 1" $(($1 + 30)) >/dev/null
}
set_cfg() { # $1 = sed expression on /etc/panicor/panicor.toml
    sud "sed -i '$1' /etc/panicor/panicor.toml" 30 >/dev/null
}

step "boot $name"
boot || { bad "boot"; exit 1; }
ok "unlock + login over the serial console"

step "install"
if sud "mkdir -p /mnt/host && mount -t 9p -o trans=virtio,version=9p2000.L host /mnt/host && /mnt/host/$bdir/install.sh" 300; then
    ok "install.sh"
else
    bad "install.sh"
fi
# The dongle as in production: a udev rule gives it /dev/panicor and the systemd device unit
# the service waits for. Only the USB serial driver differs (QEMU usb-serial is an FTDI
# adapter, ttyUSB; the ESP32-H2 is ttyACM), so the unit may also open ttyUSB devices.
sud "printf '%s\n' 'SUBSYSTEM==\"tty\", ATTRS{idVendor}==\"0403\", ATTRS{idProduct}==\"6001\", SYMLINK+=\"panicor\", TAG+=\"systemd\", MODE=\"0600\"' > /etc/udev/rules.d/99-panicor.rules && udevadm control --reload && udevadm trigger --subsystem-match=tty --action=add && udevadm settle && mkdir -p /etc/systemd/system/panicord.service.d && printf '[Service]\nDeviceAllow=char-ttyUSB rw\n' > /etc/systemd/system/panicord.service.d/vmtest.conf && systemctl daemon-reload && ls -l /dev/panicor" 60 && ok "udev rule: /dev/panicor" || bad "udev rule: /dev/panicor"

step "enrol"
if sud "panicor-provision init --dir /etc/panicor && panicor-provision enroll --dir /etc/panicor --port /dev/panicor --burn-ecdsa-key > /root/enroll.txt 2>&1; rc=\$?; tail -3 /root/enroll.txt; exit \$rc" 120; then
    ok "enroll over /dev/panicor"
else
    bad "enroll"; sud "cat /root/enroll.txt" 30
fi
sud "sed -n '/^# panicord configuration snippet/,/^# udev rule/p' /root/enroll.txt | sed '1d;\$d' > /root/snippet.toml
grep -v -e '^device = ' -e '^\[pki\]' -e '^ca_cert' -e '^host_cert' -e '^host_key' -e '^device_identity' -e '^dry_run' \
    /etc/panicor/panicor.toml.example > /root/rest.toml
{ echo 'dry_run = true'; grep -v -e '^\[system\]' -e '^record_dir' /root/snippet.toml; cat /root/rest.toml; } > /etc/panicor/panicor.toml
sed -i 's#^device = .*#device = \"/dev/panicor\"#; s/^mlock = true/mlock = true\nwatchdog = \"\/dev\/watchdog0\"/' /etc/panicor/panicor.toml
chmod 600 /etc/panicor/panicor.toml; sync; grep -E '^(device|dry_run|watchdog|device_identity) ' /etc/panicor/panicor.toml" 60

step "1 check"
sud "panicord --config /etc/panicor/panicor.toml --check" 60 && ok "panicord --check" || bad "panicord --check"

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

if [ "$real" = --real ]; then
    step "6 real trigger: key wipe + power off"
    set_cfg 's/^dry_run = true/dry_run = false/'
    sud "systemctl start panicord" 60 >/dev/null
    if armed_within 30; then
        t0=$(date +%s%N)
        touch "$PANICOR_SIM_MOTION"
        for _ in $(seq 300); do "$here/vm.sh" status "$name" | grep -q stopped && break; sleep 0.05; done
        ms=$((($(date +%s%N) - t0) / 1000000))
        rm -f "$PANICOR_SIM_MOTION"
        if "$here/vm.sh" status "$name" | grep -q stopped; then
            ok "real trigger: VM powered off ${ms} ms after the motion (incl. detection)"
        else
            bad "VM still running after the real trigger"
        fi
    else
        bad "arming (real trigger)"
    fi
fi

echo "$name: $pass passed, $fail failed (serial log $w/serial.log, dongle log $w/dongle.log)"
[ "$fail" = 0 ]
