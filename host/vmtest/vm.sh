#!/usr/bin/env bash
# Test VMs for panicord (PLAN.md C16), QEMU without libvirt.
#
#   vm.sh reset      NAME   discard all changes: fresh overlay on the prepared base (or on the
#                           untouched original image if there is no base yet), fresh UEFI vars
#   vm.sh start      NAME   start in the background (serial console, QMP, watchdog, dongle)
#   vm.sh stop       NAME   power off hard
#   vm.sh status     NAME
#   vm.sh save-base  NAME   (VM stopped) keep the current state as the base that reset returns to
#   vm.sh drop-base  NAME   forget the base: reset goes back to the original image
#
# NAME: debian | arch. Settings and test credentials: vm.env (template vm.env.example).
#
# Layers: original image (never written) <- base.qcow2 (prepared: serial console) <- run.qcow2
# Sockets in $VM_WORK/NAME: serial.sock (ttyS0 console, also logged to serial.log),
# qmp.sock. The dongle: PANICOR_DONGLE=/dev/pts/N (a linux-device pty) becomes a USB
# serial device in the guest (/dev/ttyUSB0).
# Shared folder: $VM_WORK/NAME/share, mount in the guest with
#   mount -t 9p -o trans=virtio,version=9p2000.L host /mnt
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
[ -f "$here/vm.env" ] || { echo "missing $here/vm.env (see vm.env.example)"; exit 2; }
# shellcheck disable=SC1091
. "$here/vm.env"

cmd=${1:-}
name=${2:-}
case "$name" in
    debian) image="$VM_IMAGES/debian13-enc.qcow2"; ssh_port=10022 ;;
    arch) image="$VM_IMAGES/archlinux-1.qcow2"; ssh_port=10023 ;;
    *) sed -n '2,20p' "$0"; exit 2 ;;
esac
w="$VM_WORK/$name"
mkdir -p "$w/share"
ovmf_code=/usr/share/edk2/x64/OVMF_CODE.secboot.4m.fd
ovmf_vars=/usr/share/edk2/x64/OVMF_VARS.4m.fd

running() { [ -f "$w/qemu.pid" ] && kill -0 "$(cat "$w/qemu.pid")" 2>/dev/null; }

case "$cmd" in
reset)
    running && { echo "$name is running; stop it first"; exit 1; }
    rm -f "$w/run.qcow2" "$w/vars.fd" "$w/serial.log"
    if [ -f "$w/base.qcow2" ]; then
        qemu-img create -q -f qcow2 -F qcow2 -b "$w/base.qcow2" "$w/run.qcow2"
        cp "$w/base-vars.fd" "$w/vars.fd"
        echo "$name reset to the prepared base"
    else
        qemu-img create -q -f qcow2 -F qcow2 -b "$image" "$w/run.qcow2"
        cp "$ovmf_vars" "$w/vars.fd"
        echo "$name reset to the original image"
    fi
    ;;
start)
    running && { echo "$name already running"; exit 0; }
    [ -f "$w/run.qcow2" ] || "$0" reset "$name"
    dongle=()
    if [ -n "${PANICOR_DONGLE:-}" ]; then
        # A USB serial adapter like the real (USB) dongle: unlike a second COM port it is not
        # used as console input by the firmware or the boot loader.
        # fixed PCI slot: an automatic one would shift the disk and break path-based boot entries
        dongle=(-device qemu-xhci,id=xhci,addr=0x10 -chardev "serial,id=dongle,path=$PANICOR_DONGLE"
                -device usb-serial,bus=xhci.0,chardev=dongle)
    fi
    rm -f "$w/serial.sock" "$w/qmp.sock"
    # VM_NO_SHUTDOWN=1: a guest power-off stops the VM instead of ending QEMU, so its RAM can
    # still be dumped (ramdump-exp.sh)
    noshut=()
    [ -n "${VM_NO_SHUTDOWN:-}" ] && noshut=(-no-shutdown)
    qemu-system-x86_64 \
        -name "panicor-$name" -enable-kvm -machine q35,smm=on -cpu host -m 2048 -smp 2 \
        -global driver=cfi.pflash01,property=secure,value=on \
        -drive if=pflash,format=raw,unit=0,readonly=on,file="$ovmf_code" \
        -drive if=pflash,format=raw,unit=1,file="$w/vars.fd" \
        -drive if=virtio,format=qcow2,file="$w/run.qcow2",discard=unmap \
        -nic user,model=virtio-net-pci,hostfwd=tcp:127.0.0.1:"$ssh_port"-:22 \
        -device bochs-display -display none \
        -chardev socket,id=ser0,path="$w/serial.sock",server=on,wait=off,logfile="$w/serial.log",logappend=on \
        -serial chardev:ser0 \
        "${dongle[@]}" "${noshut[@]}" \
        -qmp unix:"$w/qmp.sock",server=on,wait=off \
        -global ICH9-LPC.noreboot=off -action watchdog=reset \
        -virtfs local,path="$w/share",mount_tag=host,security_model=none,id=share \
        -device virtio-rng-pci \
        -pidfile "$w/qemu.pid" -daemonize
    echo "$name started (ssh 127.0.0.1:$ssh_port, console: vmctl.py $name console)"
    ;;
stop)
    if running; then kill "$(cat "$w/qemu.pid")"; sleep 1; fi
    rm -f "$w/qemu.pid"
    ;;
status)
    running && echo "$name running (pid $(cat "$w/qemu.pid"))" || echo "$name stopped"
    ;;
save-base)
    running && { echo "stop $name first"; exit 1; }
    [ -f "$w/run.qcow2" ] || { echo "nothing to save"; exit 1; }
    if [ -f "$w/base.qcow2" ]; then
        qemu-img commit -q "$w/run.qcow2"        # fold the changes into the existing base
    else
        mv "$w/run.qcow2" "$w/base.qcow2"
    fi
    cp "$w/vars.fd" "$w/base-vars.fd"
    rm -f "$w/run.qcow2"
    "$0" reset "$name"
    ;;
drop-base)
    running && { echo "stop $name first"; exit 1; }
    rm -f "$w/base.qcow2" "$w/base-vars.fd"
    "$0" reset "$name"
    ;;
*)
    sed -n '2,20p' "$0"; exit 2 ;;
esac
