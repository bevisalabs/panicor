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
#   secure.sh flash-first dev        erase + flash the signed images; the first boot burns
#   secure.sh reflash dev            a board secured before (development flash encryption,
#                                    ROM download open): erase + write the signed images
#                                    encrypted, also a new flash layout (TEE); burns nothing
#   secure.sh update MODE            signed app over the authenticated link (panicor-provision)
#   secure.sh update-bootloader dev  the signed bootloader over the link (RISK: power loss
#                                    during the device's copy bricks it; a dev board can be
#                                    reflashed over USB, a release board not)
#   secure.sh update-tee MODE        the signed TEE image (esp_tee.bin) over the link; ESP-TEE
#                                    verifies it at the switch, the host confirms by attestation
#   secure.sh export release DIR     the unsigned release image set + flash.txt and the key
#                                    stage (DIR/keystage) for `panicor-provision prepare`
#                                    (each host signs with its own keys)
#
# MODE: dev (development devkit, project signing key) or release. Release boards are prepared
# by the host that owns them (panicor-provision prepare / panicorctl control), not here.
# PANICOR_ENV selects another settings file (one per board), default firmware/secure.env.
set -euo pipefail

here=$(cd "$(dirname "$0")/.." && pwd)
env_file="${PANICOR_ENV:-$here/secure.env}"
[ -f "$env_file" ] || { echo "missing $env_file (copy secure.env.example and fill it in)"; exit 2; }
# shellcheck source=/dev/null
. "$env_file"
: "${PANICOR_SIGNING_KEY:?}" "${PANICOR_PORT:?}" "${PANICOR_SERIAL:?}" "${PANICOR_BOARD:=devkit}"
# The chip: the ESP32-C5 (the only one since PLAN.md C42).
chip=esp32c5
idf_export="${IDF_EXPORT:-$HOME/esp/esp-idf-v6.1/export.sh}"
# shellcheck source=/dev/null
# The ESP-IDF of $idf_export, also when another one is loaded in the calling shell.
if [ "${IDF_PATH:-}" != "$(dirname "$idf_export")" ]; then
    . "$idf_export" >/dev/null
fi
state="$here/build-secure-state"
mkdir -p "$state"

mode_of() {
    case "${1:-}" in dev|release) echo "$1" ;; *) echo "mode must be dev or release" >&2; exit 2 ;; esac
}
build_dir() { echo "$here/build-secure-$1"; }
defaults() {
    local d="sdkconfig.defaults"
    case "$1" in
    dev) d="$d;sdkconfig.defaults.secure-dev" ;;
    # release boards run ESP-TEE with its secure storage in release mode (PLAN.md C46 step 5)
    release) d="$d;sdkconfig.defaults.release;sdkconfig.defaults.tee;sdkconfig.defaults.tee-release" ;;
    esac
    # board last: it overrides the mode (devkits: no eFuse tamper marker)
    [ "$PANICOR_BOARD" = devkit ] && d="$d;sdkconfig.defaults.devkit-c5"
    # diagnosis builds, e.g. PANICOR_EXTRA_DEFAULTS=sdkconfig.defaults.usbdiag (last: wins)
    [ -n "${PANICOR_EXTRA_DEFAULTS:-}" ] && d="$d;$PANICOR_EXTRA_DEFAULTS"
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

# After a chip reset the USB-Serial-JTAG port re-enumerates: wait until it is back (and stable).
wait_port() {
    sleep 1
    for _ in $(seq 30); do
        [ -e "$PANICOR_PORT" ] && { sleep 1; [ -e "$PANICOR_PORT" ] && return 0; }
        sleep 1
    done
    echo "$PANICOR_PORT did not come back"; exit 1
}

# Read-only summary into $state/efuse-<tag>.txt; espefuse leaves the chip in the ROM download
# mode, so it is started into the app afterwards.
efuse_summary() { # $1 = tag
    check_port
    local out="$state/efuse-$1.txt"
    espefuse --port "$PANICOR_PORT" summary >"$out" 2>&1 || { cat "$out"; exit 1; }
    esptool --port "$PANICOR_PORT" --after hard-reset run >/dev/null 2>&1 || true
    wait_port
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
    (umask 077 && espsecure generate-signing-key --version 2 --scheme rsa3072 "$k")
    chmod 600 "$k"
    if [ "${1:-}" = backup ]; then
        echo "backup signing key: $k  -- move it OFFLINE (other medium, other place) after the first"
        echo "boot of the release board; it is only needed to sign the bootloader once and in an emergency"
    else
        echo "signing key: $k  -- back it up offline now"
    fi
    espsecure digest-sbv2-public-key --keyfile "$k" --output "$state/key-digest.bin" >/dev/null
    echo "public key digest: $(od -An -tx1 "$state/key-digest.bin" | tr -d ' \n')"
    ;;
build)
    m=$(mode_of "${1:-}")
    b=$(build_dir "$m")
    # Always from scratch: an sdkconfig left from an earlier build would win over the committed
    # defaults (it kept SECURE_VERSION 0 after they were raised to 1), and a CMake cache from
    # another ESP-IDF keeps building with that one (the bootloader sub-project too).
    rm -rf "$b"
    "$here/tools/check-log-side-effects.sh"
    (cd "$here" && idf.py -B "$b" -D IDF_TARGET="$chip" -D SDKCONFIG="$b/sdkconfig" -D SDKCONFIG_DEFAULTS="$(defaults "$m")" build)
    grep -q '^CONFIG_SECURE_BOOT=y' "$b/sdkconfig" || { echo "not a Secure Boot build"; exit 1; }
    want=$(git -C "$IDF_PATH" describe --tags 2>/dev/null || cat "$IDF_PATH/version.txt")
    for f in "$b/bootloader/bootloader.bin" "$b/panicor.bin"; do
        [ "$(strings -n 6 "$f" | grep -cx "$want")" -gt 0 ] || { echo "$f was not built with ESP-IDF $want"; exit 1; }
    done
    echo "ESP-IDF $want, bootloader version $(sed -n 's/^CONFIG_BOOTLOADER_PROJECT_VER=//p' "$b/sdkconfig")"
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
    keyargs=()
    for k in "${keys[@]}"; do keyargs+=(--keyfile "$k"); done
    espsecure sign-data --version 2 "${keyargs[@]}" --output "$b/signed/bootloader.bin" "$b/bootloader/bootloader.bin"
    for k in "${keys[@]}"; do
        espsecure verify-signature --version 2 --keyfile "$k" "$b/signed/bootloader.bin" >/dev/null \
            || { echo "bootloader signature of $k does not verify"; exit 1; }
    done
    echo "bootloader signed with ${#keys[@]} key(s)"
    espsecure sign-data --version 2 --keyfile "$PANICOR_SIGNING_KEY" --output "$b/signed/panicor.bin" "$b/panicor.bin"
    espsecure verify-signature --version 2 --keyfile "$PANICOR_SIGNING_KEY" "$b/signed/panicor.bin"
    # ESP-TEE (PLAN.md C46): the TEE image is checked by the bootloader with the same key.
    if [ -f "$b/esp_tee/esp_tee.bin" ]; then
        espsecure sign-data --version 2 --keyfile "$PANICOR_SIGNING_KEY" --output "$b/signed/esp_tee.bin" "$b/esp_tee/esp_tee.bin"
        espsecure verify-signature --version 2 --keyfile "$PANICOR_SIGNING_KEY" "$b/signed/esp_tee.bin"
    else
        rm -f "$b/signed/esp_tee.bin"
    fi
    sha256sum "$b/signed/"*.bin
    ;;
efuse-check)
    efuse_summary "check-$(date +%Y%m%d-%H%M%S)"
    ;;
flash-first)
    m=$(mode_of "${1:-}")
    [ "$m" = dev ] || { echo "release boards are prepared by their host: panicor-provision prepare (secure.sh export release DIR)"; exit 2; }
    b=$(build_dir "$m")
    for f in signed/bootloader.bin signed/panicor.bin partition_table/partition-table.bin; do
        [ -f "$b/$f" ] || { echo "missing $b/$f (build, then sign)"; exit 1; }
    done
    echo "== eFuses now (read-only)"
    efuse_summary "before-first-$m"
    s="$state/efuse-before-first-$m.txt"
    [ "$(field "$s" SECURE_BOOT_EN)" = False ] || { echo "Secure Boot is already enabled on this chip: use 'update'"; exit 1; }
    [ "$(field "$s" SPI_BOOT_CRYPT_CNT)" = Disable ] || { echo "flash encryption is already on: use 'update'"; exit 1; }
    pt=$(sed -n 's/^CONFIG_PARTITION_TABLE_OFFSET=//p' "$b/sdkconfig")
    bl=$(sed -n 's/^CONFIG_BOOTLOADER_OFFSET_IN_FLASH=//p' "$b/sdkconfig") # 0x2000
    what="the first boot burns SECURE_BOOT_EN, the Secure Boot key digest of $PANICOR_SIGNING_KEY into the first free key block, a new flash encryption key (read-protected) into the next free key block, and SPI_BOOT_CRYPT_CNT=1 (development mode). JTAG, the other digest slots and the plaintext ROM download mode stay."
    echo "Flash erase-flash + bootloader ($bl), partition table ($pt), app (ota_0) to the chip with serial $PANICOR_SERIAL."
    echo "The device must be re-enrolled afterwards (new NVS layout)."
    confirm_burn "$what"
    esptool --chip "$chip" --port "$PANICOR_PORT" erase-flash
    esptool --chip "$chip" --port "$PANICOR_PORT" --after hard-reset write-flash \
        "$bl" "$b/signed/bootloader.bin" "$pt" "$b/partition_table/partition-table.bin" \
        0x20000 "$b/signed/panicor.bin"
    echo "first boot running (encrypting the flash in place; do not unplug) ..."
    sleep 20
    echo "== eFuses after the first boot (read-only)"
    efuse_summary "after-first-$m"
    diff <(grep -E "= " "$s") <(grep -E "= " "$state/efuse-after-first-$m.txt") || true
    ;;
reflash)
    m=$(mode_of "${1:-}")
    [ "$m" = dev ] || { echo "only development boards (release boards have no ROM download mode)"; exit 2; }
    b=$(build_dir "$m")
    for f in signed/bootloader.bin signed/panicor.bin partition_table/partition-table.bin; do
        [ -f "$b/$f" ] || { echo "missing $b/$f (build, then sign)"; exit 1; }
    done
    echo "== eFuses now (read-only)"
    efuse_summary "before-reflash"
    s="$state/efuse-before-reflash.txt"
    [ "$(field "$s" SECURE_BOOT_EN)" = True ] || { echo "Secure Boot is not on: use flash-first"; exit 1; }
    grep -qE '^SPI_BOOT_CRYPT_CNT \(BLOCK0\).*\(0b001\)' "$s" \
        || { echo "flash encryption is not in development mode (SPI_BOOT_CRYPT_CNT must be 0b001)"; exit 1; }
    [ "$(field "$s" DIS_DOWNLOAD_MODE)" = False ] && [ "$(field "$s" ENABLE_SECURITY_DOWNLOAD)" = False ] \
        || { echo "ROM download mode is closed or secure: no encrypted writes"; exit 1; }
    # Everything ESP-IDF would flash (flash_args: partition table, blank OTA data of app and
    # TEE, TEE, app), signed images where they exist, written encrypted: with flash encryption
    # an erased sector reads back as garbage, so even the blank OTA data must be written. The
    # bootloader goes to the primary and the recovery slot.
    bl=$(sed -n 's/^CONFIG_BOOTLOADER_OFFSET_IN_FLASH=//p' "$b/sdkconfig")
    imgs=("$bl" "$b/signed/bootloader.bin")
    while read -r off f; do
        case "$f" in
        panicor.bin) f="$b/signed/panicor.bin" ;;
        esp_tee/esp_tee.bin) f="$b/signed/esp_tee.bin" ;;
        *) f="$b/$f" ;;
        esac
        [ -f "$f" ] || { echo "missing $f (build, then sign)"; exit 1; }
        imgs+=("$off" "$f")
    done < <(grep -E '^0x[0-9a-fA-F]+ ' "$b/flash_args")
    rec=$(sed -n 's/^CONFIG_BOOTLOADER_RECOVERY_OFFSET=//p' "$b/sdkconfig")
    [ -n "$rec" ] && imgs+=("$rec" "$b/signed/bootloader.bin")
    echo "Erase the whole flash of $PANICOR_SERIAL, then write encrypted:"
    for ((i = 0; i < ${#imgs[@]}; i += 2)); do echo "  ${imgs[i]}  ${imgs[i+1]#"$b"/}"; done
    echo "No eFuse is burnt. All data on the dongle is lost: re-enrol it afterwards."
    read -r -p "Type 'reflash' to go on: " a
    [ "$a" = reflash ] || { echo "stopped"; exit 1; }
    # --force: esptool refuses to erase a chip with security features; here the ROM download
    # mode stays open, so a failed write can be repeated.
    esptool --chip "$chip" --port "$PANICOR_PORT" erase-flash --force
    esptool --chip "$chip" --port "$PANICOR_PORT" --after hard-reset write-flash --encrypt --force "${imgs[@]}"
    ;;
update)
    m=$(mode_of "${1:-}")
    b=$(build_dir "$m")
    [ -f "$b/signed/panicor.bin" ] || { echo "missing $b/signed/panicor.bin (build, then sign)"; exit 1; }
    : "${PANICOR_DIR:?set PANICOR_DIR (panicor-provision --dir) in secure.env}" "${PANICOR_RECORD_DIR:?}"
    check_port
    "${PANICOR_PROVISION:-$here/../host/target/release/panicor-provision}" update --dir "$PANICOR_DIR" \
        --record-dir "$PANICOR_RECORD_DIR" --port "$PANICOR_PORT" --image "$b/signed/panicor.bin"
    ;;
update-bootloader)
    m=$(mode_of "${1:-}")
    [ "$m" = dev ] || { echo "release boards: panicorctl control (their host signs with its own keys)"; exit 2; }
    b=$(build_dir "$m")
    [ -f "$b/signed/bootloader.bin" ] || { echo "missing $b/signed/bootloader.bin (build, then sign)"; exit 1; }
    : "${PANICOR_DIR:?set PANICOR_DIR (panicor-provision --dir) in secure.env}" "${PANICOR_RECORD_DIR:?}"
    check_port
    "${PANICOR_PROVISION:-$here/../host/target/release/panicor-provision}" update-bootloader --dir "$PANICOR_DIR" \
        --record-dir "$PANICOR_RECORD_DIR" --port "$PANICOR_PORT" --image "$b/signed/bootloader.bin" --signed
    ;;
update-tee)
    m=$(mode_of "${1:-}")
    b=$(build_dir "$m")
    [ -f "$b/signed/esp_tee.bin" ] || { echo "missing $b/signed/esp_tee.bin (TEE build, then sign)"; exit 1; }
    : "${PANICOR_DIR:?set PANICOR_DIR (panicor-provision --dir) in secure.env}" "${PANICOR_RECORD_DIR:?}"
    check_port
    "${PANICOR_PROVISION:-$here/../host/target/release/panicor-provision}" update-tee --dir "$PANICOR_DIR" \
        --record-dir "$PANICOR_RECORD_DIR" --port "$PANICOR_PORT" --image "$b/signed/esp_tee.bin"
    ;;
export)
    m=$(mode_of "${1:-}")
    [ "$m" = release ] || { echo "export is for the release image set"; exit 2; }
    out="${2:?usage: secure.sh export release DIR}"
    b=$(build_dir "$m")
    for f in bootloader/bootloader.bin partition_table/partition-table.bin panicor.bin esp_tee/esp_tee.bin flash_args; do
        [ -f "$b/$f" ] || { echo "missing $b/$f (secure.sh build release)"; exit 1; }
    done
    grep -q '^CONFIG_SECURE_TEE_SEC_STG_MODE_RELEASE=y' "$b/sdkconfig" || { echo "release build without TEE secure storage in release mode"; exit 1; }
    tee_key=$(sed -n 's/^CONFIG_SECURE_TEE_SEC_STG_EFUSE_HMAC_KEY_ID=//p' "$b/sdkconfig")
    bl=$(sed -n 's/^CONFIG_BOOTLOADER_OFFSET_IN_FLASH=//p' "$b/sdkconfig")
    [ ! -e "$out" ] || [ -z "$(ls -A "$out")" ] || { echo "$out is not empty: export into a new directory"; exit 1; }
    mkdir -p "$out"
    # The TEE layout (partitions-tee.csv) from the build's own flash_args, plus the bootloader
    # (a Secure Boot build leaves it out there).
    printf '# panicor release image set (unsigned; panicor-provision prepare signs it with the host keys)\n%s bootloader.bin\n' "$bl" >"$out/flash.txt"
    cp "$b/bootloader/bootloader.bin" "$out/"
    grep -E '^0x[0-9a-f]+ ' "$b/flash_args" | while read -r off f; do
        cp "$b/$f" "$out/$(basename "$f")"
        echo "$off $(basename "$f")" >>"$out/flash.txt"
    done
    (cd "$out" && sha256sum ./*.bin >SHA256SUMS)
    echo "image set in $out:"; cat "$out/flash.txt"
    # The key stage (PLAN.md C41 c.4): a plain build (no Secure Boot, eFuse key backend) that
    # `prepare` runs once before the release set, so the device key is burnt while RD_DIS is
    # still writable (the first secure boot write-protects it).
    kb="$here/build-keystage"
    rm -rf "$kb"
    kd="sdkconfig.defaults;sdkconfig.defaults.keystage"
    [ "$PANICOR_BOARD" = devkit ] && kd="$kd;sdkconfig.defaults.devkit-c5"
    (cd "$here" && idf.py -B "$kb" -D IDF_TARGET="$chip" -D SDKCONFIG="$kb/sdkconfig" -D SDKCONFIG_DEFAULTS="$kd" build)
    ! grep -q '^CONFIG_SECURE_BOOT=y' "$kb/sdkconfig" || { echo "key stage must not enable Secure Boot"; exit 1; }
    grep -q '^CONFIG_PANICOR_KEYSTORE_EFUSE_ECDSA=y' "$kb/sdkconfig" || { echo "key stage needs the eFuse key backend"; exit 1; }
    ks_key=$(sed -n 's/^CONFIG_PANICOR_KEYSTAGE_TEE_KEY_BLOCK=//p' "$kb/sdkconfig")
    [ "$ks_key" = "$tee_key" ] || { echo "key stage burns the TEE storage key into KEY$ks_key, the TEE expects KEY$tee_key"; exit 1; }
    ko="$out/keystage"
    mkdir -p "$ko"
    printf '# panicor key stage (plain, unsigned): burns the TEE storage key (KEY%s) and the device key on GENKEY, then the release set follows\n' "$ks_key" >"$ko/flash.txt"
    grep -E '^0x[0-9a-f]+ ' "$kb/flash_args" | while read -r off f; do
        cp "$kb/$f" "$ko/$(basename "$f")"
        echo "$off $(basename "$f")" >>"$ko/flash.txt"
    done
    (cd "$ko" && sha256sum ./*.bin >SHA256SUMS)
    echo "key stage in $ko:"; cat "$ko/flash.txt"
    ;;
*)
    sed -n '2,13p' "$0"; exit 2 ;;
esac
