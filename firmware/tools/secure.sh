#!/usr/bin/env bash
# Secure Boot v2, flash encryption and signed updates for the panicor dongle (PLAN.md C29,
# docs/hardening.md). ESP-IDF tools only. Settings: firmware/secure.env (template
# secure.env.example). Every step that burns eFuses lists them, shows the chip's eFuses
# read-only first, and needs the typed word "burn".
#
#   secure.sh keygen [backup]        RSA-3072 signing key, or the backup key (refuses to overwrite)
#   secure.sh build  MODE            build-secure-<MODE>/ (unsigned)
#   secure.sh sign   MODE            signed bootloader and app in build-secure-<MODE>/signed/
#   secure.sh efuse-check            read-only eFuse summary (then the chip is reset into the app)
#   secure.sh flash-first dev|release-stage   erase + flash the signed images; the first boot burns
#   secure.sh update MODE            signed app over the authenticated link (panicor-provision)
#
# MODE: dev (development devkit), release-stage (first boot of a release board, download mode
# kept for checking), release (everything after it; its first update burns DIS_DOWNLOAD_MODE).
# PANICOR_ENV selects another settings file (one per board), default firmware/secure.env.
set -euo pipefail

here=$(cd "$(dirname "$0")/.." && pwd)
env_file="${PANICOR_ENV:-$here/secure.env}"
[ -f "$env_file" ] || { echo "missing $env_file (copy secure.env.example and fill it in)"; exit 2; }
# shellcheck source=/dev/null
. "$env_file"
: "${PANICOR_SIGNING_KEY:?}" "${PANICOR_PORT:?}" "${PANICOR_SERIAL:?}" "${PANICOR_BOARD:=devkit}"
idf_export="${IDF_EXPORT:-$HOME/esp/esp-idf-v5.5.6/export.sh}"
# shellcheck source=/dev/null
command -v idf.py >/dev/null || . "$idf_export" >/dev/null
state="$here/build-secure-state"
mkdir -p "$state"

mode_of() {
    case "${1:-}" in dev|release|release-stage) echo "$1" ;; *) echo "mode must be dev, release-stage or release" >&2; exit 2 ;; esac
}
build_dir() { echo "$here/build-secure-$1"; }
defaults() {
    local d="sdkconfig.defaults"
    case "$1" in
    dev) d="$d;sdkconfig.defaults.secure-dev" ;;
    release) d="$d;sdkconfig.defaults.release" ;;
    release-stage) d="$d;sdkconfig.defaults.release;sdkconfig.defaults.release-stage" ;;
    esac
    # board last: it overrides the mode (devkit: no eFuse tamper marker)
    [ "$PANICOR_BOARD" = devkit ] && d="$d;sdkconfig.defaults.devkit"
    echo "$d"
}

confirm_burn() { # $1 = what
    echo
    echo "IRREVERSIBLE: $1"
    read -r -p "Type 'burn' to go on: " a
    [ "$a" = burn ] || { echo "stopped, nothing burnt"; exit 1; }
}

check_port() {
    [ -e "$PANICOR_PORT" ] || { echo "$PANICOR_PORT: no such device"; exit 1; }
    local s
    s=$(udevadm info -q property -n "$PANICOR_PORT" 2>/dev/null | sed -n 's/^ID_SERIAL_SHORT=//p')
    [ "$s" = "$PANICOR_SERIAL" ] || { echo "the dongle at $PANICOR_PORT has serial '$s', expected $PANICOR_SERIAL"; exit 1; }
}

# Read-only summary into $state/efuse-<tag>.txt; espefuse leaves the chip in the ROM download
# mode, so it is started into the app afterwards.
efuse_summary() { # $1 = tag
    check_port
    local out="$state/efuse-$1.txt"
    espefuse.py --port "$PANICOR_PORT" summary >"$out" 2>&1 || { cat "$out"; exit 1; }
    esptool.py --port "$PANICOR_PORT" --after hard_reset run >/dev/null 2>&1 || true
    grep -E "KEY_PURPOSE_[0-5] |SECURE_BOOT_EN|SPI_BOOT_CRYPT_CNT|SECURE_VERSION|DIS_DOWNLOAD_MODE|ENABLE_SECURITY_DOWNLOAD|DIS_PAD_JTAG|DIS_USB_JTAG|SOFT_DIS_JTAG|WR_DIS |RD_DIS " "$out" || true
    echo "(full summary: $out)"
}

field() { # $1 = summary file, $2 = eFuse name -> its value text
    sed -n "s/^$2 (BLOCK0) .*= \([^ ]*\).*/\1/p" "$1" | head -1
}

cmd=${1:-}; shift || true
case "$cmd" in
keygen)
    k="$PANICOR_SIGNING_KEY"
    if [ "${1:-}" = backup ]; then
        k="${PANICOR_SIGNING_KEY_BACKUP:?set PANICOR_SIGNING_KEY_BACKUP in the settings file}"
    fi
    [ -e "$k" ] && { echo "$k exists; not overwritten"; exit 1; }
    case "$k" in "$here"/*|"$(cd "$here/.." && pwd)"/*) echo "the key must not be inside the repository"; exit 1 ;; esac
    mkdir -p "$(dirname "$k")"
    (umask 077 && espsecure.py generate_signing_key --version 2 --scheme rsa3072 "$k")
    chmod 600 "$k"
    if [ "${1:-}" = backup ]; then
        echo "backup signing key: $k  -- move it OFFLINE (other medium, other place) after the first"
        echo "boot of the release board; it is only needed to sign the bootloader once and in an emergency"
    else
        echo "signing key: $k  -- back it up offline now"
    fi
    espsecure.py digest_sbv2_public_key --keyfile "$k" --output "$state/key-digest.bin" >/dev/null
    echo "public key digest: $(od -An -tx1 "$state/key-digest.bin" | tr -d ' \n')"
    ;;
build)
    m=$(mode_of "${1:-}")
    b=$(build_dir "$m")
    # Always from the committed defaults: an sdkconfig left from an earlier build would win over
    # them (it kept SECURE_VERSION 0 after the defaults were raised to 1).
    rm -f "$b/sdkconfig"
    (cd "$here" && idf.py -B "$b" -D SDKCONFIG="$b/sdkconfig" -D SDKCONFIG_DEFAULTS="$(defaults "$m")" build)
    grep -q '^CONFIG_SECURE_BOOT=y' "$b/sdkconfig" || { echo "not a Secure Boot build"; exit 1; }
    echo "secure version $(sed -n 's/^CONFIG_BOOTLOADER_APP_SECURE_VERSION=//p' "$b/sdkconfig")"
    ;;
sign)
    m=$(mode_of "${1:-}")
    b=$(build_dir "$m")
    [ -f "$PANICOR_SIGNING_KEY" ] || { echo "no signing key (secure.sh keygen)"; exit 1; }
    mkdir -p "$b/signed"
    # The bootloader carries a signature per trusted key: the first boot burns a digest for each
    # (DIGEST0 primary, DIGEST1 backup) and revokes the unused slots, so the backup key must sign
    # it now or never. Apps are signed with the primary key only.
    keys=("$PANICOR_SIGNING_KEY")
    if [ "$m" != dev ] && [ -n "${PANICOR_SIGNING_KEY_BACKUP:-}" ]; then
        [ -f "$PANICOR_SIGNING_KEY_BACKUP" ] || { echo "backup key $PANICOR_SIGNING_KEY_BACKUP missing (secure.sh keygen backup)"; exit 1; }
        keys+=("$PANICOR_SIGNING_KEY_BACKUP")
    fi
    espsecure.py sign_data --version 2 --keyfile "${keys[@]}" --output "$b/signed/bootloader.bin" "$b/bootloader/bootloader.bin"
    for k in "${keys[@]}"; do
        espsecure.py verify_signature --version 2 --keyfile "$k" "$b/signed/bootloader.bin" >/dev/null \
            || { echo "bootloader signature of $k does not verify"; exit 1; }
    done
    echo "bootloader signed with ${#keys[@]} key(s)"
    espsecure.py sign_data --version 2 --keyfile "$PANICOR_SIGNING_KEY" --output "$b/signed/panicor.bin" "$b/panicor.bin"
    espsecure.py verify_signature --version 2 --keyfile "$PANICOR_SIGNING_KEY" "$b/signed/panicor.bin"
    sha256sum "$b/signed/"*.bin
    ;;
efuse-check)
    efuse_summary "check-$(date +%Y%m%d-%H%M%S)"
    ;;
flash-first)
    m=$(mode_of "${1:-}")
    [ "$m" = release ] && { echo "a blank release board starts with 'release-stage' (eFuses checkable after the first boot)"; exit 2; }
    b=$(build_dir "$m")
    if [ "$m" = release-stage ]; then
        nsig=$(espsecure.py signature_info_v2 "$b/signed/bootloader.bin" 2>/dev/null | grep -c "^Signature block .* is valid" || true)
        if [ "$nsig" -lt 2 ] && [ "${PANICOR_NO_BACKUP_KEY:-}" != 1 ]; then
            echo "the bootloader is signed with $nsig key(s): the first boot revokes the unused digest slots, so a"
            echo "backup key can never be added later. Set PANICOR_SIGNING_KEY_BACKUP and sign again, or"
            echo "PANICOR_NO_BACKUP_KEY=1 to go on with one key."
            exit 1
        fi
    fi
    for f in signed/bootloader.bin signed/panicor.bin partition_table/partition-table.bin; do
        [ -f "$b/$f" ] || { echo "missing $b/$f (build, then sign)"; exit 1; }
    done
    echo "== eFuses now (read-only)"
    efuse_summary "before-first-$m"
    s="$state/efuse-before-first-$m.txt"
    [ "$(field "$s" SECURE_BOOT_EN)" = False ] || { echo "Secure Boot is already enabled on this chip: use 'update'"; exit 1; }
    [ "$(field "$s" SPI_BOOT_CRYPT_CNT)" = Disable ] || { echo "flash encryption is already on: use 'update'"; exit 1; }
    pt=$(sed -n 's/^CONFIG_PARTITION_TABLE_OFFSET=//p' "$b/sdkconfig")
    if [ "$m" = dev ]; then
        what="the first boot burns SECURE_BOOT_EN, the Secure Boot key digest of $PANICOR_SIGNING_KEY into the first free key block, a new flash encryption key (read-protected) into the next free key block, and SPI_BOOT_CRYPT_CNT=1 (development mode). JTAG, the other digest slots and the plaintext ROM download mode stay."
    else
        what="RELEASE (stage): the first boot burns SECURE_BOOT_EN, DIS_DIRECT_BOOT, one Secure Boot digest per bootloader signature ($nsig) into the first free key blocks, revokes the unused digest slots, burns a new flash encryption key (read-protected), SPI_BOOT_CRYPT_CNT=0b111 + its write protection + DIS_DOWNLOAD_MANUAL_ENCRYPT (release: no plaintext reflash ever), DIS_PAD_JTAG, DIS_USB_JTAG, SOFT_DIS_JTAG. The ROM download mode stays until the first 'update release'. From then on the dongle only takes signed updates over the panicor link."
    fi
    echo "Flash erase-flash + bootloader (0x0), partition table ($pt), app (ota_0) to the chip with serial $PANICOR_SERIAL."
    echo "The device must be re-enrolled afterwards (new NVS layout)."
    confirm_burn "$what"
    esptool.py --chip esp32h2 --port "$PANICOR_PORT" erase_flash
    esptool.py --chip esp32h2 --port "$PANICOR_PORT" --after hard_reset write_flash \
        0x0 "$b/signed/bootloader.bin" "$pt" "$b/partition_table/partition-table.bin" \
        0x20000 "$b/signed/panicor.bin"
    echo "first boot running (encrypting the flash in place; do not unplug) ..."
    sleep 20
    echo "== eFuses after the first boot (read-only)"
    efuse_summary "after-first-$m"
    diff <(grep -E "= " "$s") <(grep -E "= " "$state/efuse-after-first-$m.txt") || true
    ;;
update)
    m=$(mode_of "${1:-}")
    b=$(build_dir "$m")
    [ -f "$b/signed/panicor.bin" ] || { echo "missing $b/signed/panicor.bin (build, then sign)"; exit 1; }
    : "${PANICOR_DIR:?set PANICOR_DIR (panicor-provision --dir) in secure.env}" "${PANICOR_RECORD_DIR:?}"
    check_port
    if [ "$m" = release ]; then
        confirm_burn "a 'release' image burns DIS_DOWNLOAD_MODE at its start-up (if not burnt yet): no esptool or espefuse on this chip ever again, also not read-only. Run 'secure.sh efuse-check' before if you still need the eFuse summary."
    fi
    "${PANICOR_PROVISION:-$here/../host/target/release/panicor-provision}" update --dir "$PANICOR_DIR" \
        --record-dir "$PANICOR_RECORD_DIR" --port "$PANICOR_PORT" --image "$b/signed/panicor.bin"
    ;;
*)
    sed -n '2,13p' "$0"; exit 2 ;;
esac
