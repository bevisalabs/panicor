#!/usr/bin/env bash
# Interop test: firmware link/session/provisioning code (ESP-IDF linux target) against the
# real host tools. Needs: host/target/release built (cargo build --release --examples in host/) and
# this project built (idf.py --preview -B build-idf6 build here, the ESP-IDF of firmware/idf-version).
#
# Scenarios: blank INFO, enroll, locked re-provisioning, arm + motion trigger, arm + sensor
# stall trigger, arm + frozen sensor trigger, arm + SIGTERM disarm, foreign host identity,
# arm + device kill trigger, daemon SIGKILL while armed + restart triggers, tamper mesh cut while armed + refused
# re-arming, enrolment and arming without a project CA, persistent device (power cycles,
# boot jump, reconfirm, NVS erase + re-provisioning, re-enrolment, eFuse tamper marker).
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../../.." && pwd)"
bin="$root/host/target/release"
dev_elf="${PANICOR_DEVICE_ELF:-$here/build-idf6/panicor-linux-device.elf}"
build=$(dirname "$dev_elf")
work="$build/interop"

[ -x "$bin/panicord" ] && [ -x "$bin/panicor-provision" ] || { echo "build host/ first"; exit 2; }
[ -x "$dev_elf" ] || { echo "build $here first (idf.py --preview -B build-idf6 build)"; exit 2; }

rm -rf "$work"
mkdir -p "$work"
export PANICOR_PTY_LINK="$work/tty"
export PANICOR_SIM_MOTION="$work/motion"
export PANICOR_SIM_STALL="$work/stall"
export PANICOR_SIM_FREEZE="$work/freeze"
export PANICOR_SIM_TAMPER="$work/tamper"
export PANICOR_SIM_TAMPER_MARKER="$work/tamper-marker"
export PANICOR_SIM_UPDATE_OUT="$work/fw-written.bin"
export PANICOR_SIM_BOOTLOADER_OUT="$work/bootloader-out.bin"

dev_pid=""
start_device() {
    rm -f "$PANICOR_PTY_LINK"
    "$dev_elf" >>"$work/device.log" 2>&1 &
    dev_pid=$!
    for _ in $(seq 100); do [ -e "$PANICOR_PTY_LINK" ] && return 0; sleep 0.05; done
    echo "device did not start"; exit 1
}
stop_device() { [ -n "$dev_pid" ] && kill "$dev_pid" 2>/dev/null && wait "$dev_pid" 2>/dev/null || true; dev_pid=""; }
trap stop_device EXIT

pass=0
fail=0
ok() { echo "PASS: $1"; pass=$((pass + 1)); }
bad() { echo "FAIL: $1"; fail=$((fail + 1)); }

write_config() { # $1 = output, $2 = pki dir
    {
        echo "dry_run = true"
        # the snippet's [system] part (record_dir) is merged into the section below
        sed "s#$work/pki/#$2/#g; /^\[system\]/d; /^record_dir = /d" "$work/snippet.toml"
        cat <<EOF

[link]
# the strict power-up check (PLAN.md C47: optional, default "any"), tested by "boot jump"
power_ups = "one"
timeout_ms = 300
handshake_timeout_ms = 5000
# epoch key challenges often, so every armed scenario answers several (PLAN.md C17)
challenge_interval_ms = 600
challenge_timeout_ms = 500

[detection]
frame_rate_hz = 50
sensor_rate_hz = 100
gyro_mrad_s = 150
accel_mm_s2 = 400
tilt_mdeg = 3000
orientation_mdeg = 10000
debounce_samples = 3
baseline_samples = 50
sensor_timeout_ms = 200

[trigger]
dm_crypt = "none"
sync_ms = 0
power_off_ms = 200

[system]
inhibit_suspend = false
mlock = false
state_dir = "$work/run"
record_dir = "$work/records"
EOF
    } >"$1"
}

# Run panicord in the background, wait for ARMED (or exit). Sets daemon_pid.
arm() { # $1 = config, $2 = log
    "$bin/panicord" --config "$1" >"$2" 2>&1 &
    daemon_pid=$!
    for _ in $(seq 200); do
        grep -q "ARMED" "$2" && return 0
        kill -0 "$daemon_pid" 2>/dev/null || return 1
        sleep 0.05
    done
    return 1
}
wait_exit() { # $1 = pid, $2 = timeout s; sets rc to the exit code (or "timeout")
    local end=$((SECONDS + $2))
    while kill -0 "$1" 2>/dev/null; do
        if [ $SECONDS -ge $end ]; then kill -9 "$1"; wait "$1" 2>/dev/null || true; rc=timeout; return; fi
        sleep 0.05
    done
    rc=0
    wait "$1" || rc=$?
}

"$here/../../tools/check-log-side-effects.sh" >/dev/null && ok "no side effects inside log macros" || bad "side effect inside a log macro"
start_device

# 1. Blank device
"$bin/panicor-provision" info --port "$PANICOR_PTY_LINK" >"$work/info0.txt" 2>&1 || true
grep -q "state    Empty" "$work/info0.txt" && grep -q "backend  Software" "$work/info0.txt" \
    && ok "blank device reports Empty / Software" || { bad "blank info"; cat "$work/info0.txt"; }

# 1b. Security report and CA role (PLAN.md C30b): the report as the firmware encodes it, a
#     release CA refuses a development board, and enrols nothing before it is locked down.
grep -q "release state   no" "$work/info0.txt" && grep -q "KEY0            USER" "$work/info0.txt" \
    && ok "INFO security report decoded (development board)" || { bad "security report"; cat "$work/info0.txt"; }
"$bin/panicor-provision" init --dir "$work/pki-rel" --ca-name interop >/dev/null
grep -qx release "$work/pki-rel/ca.role" && grep -qx "panicor CA interop" "$work/pki-rel/ca.name" \
    && ok "init: release CA by default, named" || bad "init role/name"
if "$bin/panicor-provision" enroll --dir "$work/pki-rel" --record-dir "$work/rec-rel" --port "$PANICOR_PTY_LINK" >"$work/enroll-rel.txt" 2>&1; then
    bad "release CA enrolled a development board"
else
    grep -q "release CA" "$work/enroll-rel.txt" && grep -q "ROM download mode disabled" "$work/enroll-rel.txt" \
        && ok "release CA refuses a development board" || { bad "release CA refusal"; cat "$work/enroll-rel.txt"; }
fi
stop_device
export PANICOR_SIM_RELEASE=1
start_device
unset PANICOR_SIM_RELEASE   # read at every call; the device process keeps its copy
"$bin/panicor-provision" info --port "$PANICOR_PTY_LINK" >"$work/info-rel.txt" 2>&1 || true
grep -q "release state   yes" "$work/info-rel.txt" && grep -q "KEY0            ECDSA_KEY_P256, read-protected" "$work/info-rel.txt" \
    && ok "INFO security report decoded (release state)" || { bad "release report"; cat "$work/info-rel.txt"; }
stop_device
start_device

# 2. Enroll
"$bin/panicor-provision" init --dir "$work/pki" --role dev >/dev/null
if "$bin/panicor-provision" enroll --dir "$work/pki" --record-dir "$work/records" --port "$PANICOR_PTY_LINK" >"$work/enroll.txt" 2>&1; then
    ok "enroll"
else
    bad "enroll"; cat "$work/enroll.txt"; exit 1
fi
sed -n '/^# panicord configuration snippet/,/^# udev rule/p' "$work/enroll.txt" | sed '1d;$d' >"$work/snippet.toml"
grep -q 'ATTRS{idProduct}=="1001", ATTRS{serial}==' "$work/enroll.txt" && ok "enroll prints the udev rule" || bad "udev rule missing"
"$bin/panicor-provision" info --port "$PANICOR_PTY_LINK" >"$work/info1.txt" 2>&1 || true
grep -q "state    Committed" "$work/info1.txt" && ok "device committed (provisioning locked)" || { bad "committed"; cat "$work/info1.txt"; }

# 3. Re-provisioning is refused
if "$bin/panicor-provision" enroll --dir "$work/pki" --record-dir "$work/records" --port "$PANICOR_PTY_LINK" >"$work/enroll2.txt" 2>&1; then
    bad "second enroll succeeded"
else
    ok "second enroll refused ($(tail -1 "$work/enroll2.txt"))"
fi

write_config "$work/panicor.toml" "$work/pki"

# 3b. The chain the firmware issued passes a strict RFC 5280 validator (key identifiers, C28)
strict_chain() { # $1 = config, $2 = trust anchor ("ik" = the device's own IK), $3 = label
    local d="$work/chain-$3"
    if ! command -v openssl >/dev/null || [ ! -x "$bin/examples/dump_chain" ]; then
        echo "SKIP: strict chain ($3): needs openssl and host/target/release/examples/dump_chain"; return
    fi
    "$bin/examples/dump_chain" "$1" "$d" >"$d.log" 2>&1 || { bad "chain dump ($3)"; cat "$d.log"; return; }
    for i in 0 1; do openssl x509 -inform der -in "$d/chain-$i.der" -out "$d/chain-$i.pem"; done
    local ca="$2"; [ "$ca" = ik ] && ca="$d/chain-1.pem"
    if openssl verify -x509_strict -CAfile "$ca" -untrusted "$d/chain-1.pem" "$d/chain-0.pem" >"$d.verify" 2>&1; then
        ok "openssl -x509_strict accepts the chain ($3)"
    else
        bad "strict chain ($3)"; cat "$d.verify"
    fi
}
strict_chain "$work/panicor.toml" "$work/pki/ca.crt" "project CA"

# 4. Arm, then motion -> trigger (exit 3)
rm -f "$PANICOR_SIM_MOTION" "$PANICOR_SIM_STALL" "$PANICOR_SIM_FREEZE"
if arm "$work/panicor.toml" "$work/d-motion.log"; then
    sleep 2.5
    if kill -0 "$daemon_pid" 2>/dev/null; then ok "armed and stable for 2.5 s (epoch key challenges answered)"; else bad "daemon died while armed"; tail -5 "$work/d-motion.log"; fi
    # PLAN.md C31: the firmware's own log lines arrive over the session
    grep -q "device: I (.*) session: session" "$work/d-motion.log" && ok "device log lines reach the host log (LOG, protocol v8)" \
        || { bad "no device log lines in the host log"; grep -c "device:" "$work/d-motion.log"; }
    t0=$(date +%s%N)
    touch "$PANICOR_SIM_MOTION"
    wait_exit "$daemon_pid" 5
    ms=$((($(date +%s%N) - t0) / 1000000))
    rm -f "$PANICOR_SIM_MOTION"
    [ "$rc" = 3 ] && grep -q "motion" "$work/d-motion.log" && ok "motion -> trigger in ${ms} ms" \
        || { bad "motion trigger (rc=$rc)"; tail -5 "$work/d-motion.log"; }
else
    bad "arming failed"; cat "$work/d-motion.log"
fi

# 5. Sensor stall -> device reports SENSOR_FAULT -> trigger
if arm "$work/panicor.toml" "$work/d-stall.log"; then
    touch "$PANICOR_SIM_STALL"
    wait_exit "$daemon_pid" 5
    rm -f "$PANICOR_SIM_STALL"
    [ "$rc" = 3 ] && grep -q "sensor fault" "$work/d-stall.log" && ok "sensor stall -> trigger" \
        || { bad "stall trigger (rc=$rc)"; tail -5 "$work/d-stall.log"; }
else
    bad "arming failed (stall)"; cat "$work/d-stall.log"
fi

# 5b. Sensor values that no longer change -> the host triggers (detection.frozen_ms)
if arm "$work/panicor.toml" "$work/d-freeze.log"; then
    touch "$PANICOR_SIM_FREEZE"
    wait_exit "$daemon_pid" 5
    rm -f "$PANICOR_SIM_FREEZE"
    [ "$rc" = 3 ] && grep -q "TRIGGER: sensor values frozen" "$work/d-freeze.log" && ok "frozen sensor -> trigger" \
        || { bad "frozen sensor trigger (rc=$rc)"; tail -5 "$work/d-freeze.log"; }
else
    bad "arming failed (freeze)"; cat "$work/d-freeze.log"
fi

# 6. SIGTERM disarms (exit 0)
if arm "$work/panicor.toml" "$work/d-term.log"; then
    kill -TERM "$daemon_pid"
    wait_exit "$daemon_pid" 5
    [ "$rc" = 0 ] && ok "SIGTERM disarms" || { bad "SIGTERM (rc=$rc)"; tail -5 "$work/d-term.log"; }
else
    bad "arming failed (term)"; cat "$work/d-term.log"
fi

# 7. A host identity from another CA is rejected by the device
"$bin/panicor-provision" init --dir "$work/pki-other" --role dev >/dev/null
write_config "$work/other.toml" "$work/pki-other"
# keep the real device fingerprint and CA so only the host certificate is foreign
sed -i "s#^ca_cert = .*#ca_cert = \"$work/pki/ca.crt\"#" "$work/other.toml"
if arm "$work/other.toml" "$work/d-other.log"; then
    bad "foreign host identity armed"
    kill "$daemon_pid"
else
    wait_exit "$daemon_pid" 10
    # refused by the device; a failed authentication is evidence: the service triggers (C34, dry run: rc 3)
    [ "$rc" = 3 ] && grep -q "session failed" "$work/device.log" && grep -q "arming failed: .*triggering" "$work/d-other.log" \
        && ok "foreign host identity refused by the device, arming failure triggers" || { bad "foreign host (rc=$rc)"; tail -5 "$work/d-other.log"; }
fi

# 7b. Same CA, but not the pinned host certificate -> refused by the device's pin check
mkdir -p "$work/pki-twin"
cp "$work/pki/ca.crt" "$work/pki-twin/ca.crt"
openssl ecparam -name prime256v1 -genkey -noout -out "$work/pki-twin/host.key" 2>/dev/null
openssl req -new -key "$work/pki-twin/host.key" -subj "/CN=twin" -out "$work/pki-twin/host.csr" 2>/dev/null
printf 'basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=clientAuth\nsubjectAltName=DNS:host.panicor.invalid\n' >"$work/pki-twin/ext.cnf"
openssl x509 -req -in "$work/pki-twin/host.csr" -CA "$work/pki/ca.crt" -CAkey "$work/pki/ca.key" \
    -CAcreateserial -days 30 -sha256 -extfile "$work/pki-twin/ext.cnf" -out "$work/pki-twin/host.crt" 2>/dev/null
openssl pkcs8 -topk8 -nocrypt -in "$work/pki-twin/host.key" -out "$work/pki-twin/host.key.p8"
mv "$work/pki-twin/host.key.p8" "$work/pki-twin/host.key"
write_config "$work/twin.toml" "$work/pki-twin"
before=$(grep -ac "session failed" "$work/device.log" || true)
if arm "$work/twin.toml" "$work/d-twin.log"; then
    bad "unpinned host certificate armed"
    kill "$daemon_pid"
else
    wait_exit "$daemon_pid" 10
    after=$(grep -ac "session failed" "$work/device.log" || true)
    [ "$rc" = 3 ] && [ "$after" -gt "$before" ] && ok "same-CA host certificate without pin refused by the device, arming failure triggers" \
        || { bad "twin host (rc=$rc)"; tail -5 "$work/d-twin.log"; }
fi

# 7c. Daemon killed while armed (SIGKILL, like the OOM killer) -> the next start triggers
#     instead of arming again
if arm "$work/panicor.toml" "$work/d-sigkill.log"; then
    kill -KILL "$daemon_pid"
    wait "$daemon_pid" 2>/dev/null || true
    [ -e "$work/run/armed" ] && ok "armed marker left behind by the killed daemon" || bad "no armed marker after SIGKILL"
    "$bin/panicord" --config "$work/panicor.toml" >"$work/d-after-kill.log" 2>&1 &
    daemon_pid=$!
    wait_exit "$daemon_pid" 10
    [ "$rc" = 3 ] && grep -q "previous panicord ended while armed" "$work/d-after-kill.log" \
        && ! grep -q "ARMED" "$work/d-after-kill.log" && ok "restart after SIGKILL triggers instead of arming" \
        || { bad "restart after SIGKILL (rc=$rc)"; tail -5 "$work/d-after-kill.log"; }
    sleep 0.3   # the device notices the dropped session
else
    bad "arming failed (sigkill)"; cat "$work/d-sigkill.log"
fi

# 8. Device disappears while armed -> trigger
if arm "$work/panicor.toml" "$work/d-kill.log"; then
    stop_device
    wait_exit "$daemon_pid" 5
    [ "$rc" = 3 ] && ok "device gone -> trigger" || { bad "device gone (rc=$rc)"; tail -5 "$work/d-kill.log"; }
else
    bad "arming failed (kill)"; cat "$work/d-kill.log"
fi

# 9a. Without a project CA: self-signed host certificate, the device issues its own identity
#     certificate; enrol, arm, disarm (PLAN.md C14). Fresh device (emulated flash is new).
start_device
"$bin/panicor-provision" init --dir "$work/pki-n" --no-ca >/dev/null
if "$bin/panicor-provision" enroll --dir "$work/pki-n" --record-dir "$work/records" --port "$PANICOR_PTY_LINK" \
    >"$work/enroll-n.txt" 2>&1; then
    grep -q "self-issued identity certificate" "$work/enroll-n.txt" && ok "enroll without project CA" \
        || bad "enroll without CA: no self-issued certificate"
else
    bad "enroll without CA"; cat "$work/enroll-n.txt"
fi
sed -n '/^# panicord configuration snippet/,/^# udev rule/p' "$work/enroll-n.txt" | sed '1d;$d' >"$work/snippet.toml"
write_config "$work/no-ca.toml" "$work/pki-n"
strict_chain "$work/no-ca.toml" ik "self-issued IK"
if arm "$work/no-ca.toml" "$work/d-no-ca.log"; then
    kill -TERM "$daemon_pid"
    wait_exit "$daemon_pid" 5
    [ "$rc" = 0 ] && ok "arm and disarm without project CA" || { bad "no-CA disarm (rc=$rc)"; tail -5 "$work/d-no-ca.log"; }
else
    bad "arming failed (no CA)"; cat "$work/d-no-ca.log"
fi
# The device restarts with fresh (emulated) flash: a new identity, so this host refuses it.
stop_device
start_device
if arm "$work/no-ca.toml" "$work/d-no-ca-new.log"; then
    bad "a device with a new identity armed"
    kill "$daemon_pid"
else
    wait_exit "$daemon_pid" 10
    grep -q "not provisioned\|identity" "$work/d-no-ca-new.log" && ok "unknown device refused" \
        || { bad "new identity (rc=$rc)"; tail -5 "$work/d-no-ca-new.log"; }
fi
stop_device

# 10. Persistent device (PLAN.md C15): flash file (NVS survives restarts) and an eFuse-like
#     identity key file (survives an NVS erase). Power cycles, boot jump, reconfirm, tamper
#     flag across a restart, NVS erase + re-provisioning, admin re-enrolment, eFuse marker.
export PANICOR_SIM_FLASH="$work/flash.bin" PANICOR_SIM_EFUSE_KEY="$work/efuse-key.bin"
rm -f "$PANICOR_SIM_FLASH" "$PANICOR_SIM_EFUSE_KEY"
python3 -I "$here/sim_flash.py" create "$PANICOR_SIM_FLASH" "$build/partition_table/partition-table.bin"
restart_device() { stop_device; start_device; }
enroll_p() { # $1 = log, $2.. = extra arguments
    local log=$1; shift
    "$bin/panicor-provision" enroll --dir "$work/pki-p" --record-dir "$work/records" \
        --port "$PANICOR_PTY_LINK" "$@" >"$log" 2>&1
}
arm_disarm() { # $1 = log; returns 0 if armed and disarmed cleanly
    arm "$work/p.toml" "$1" || return 1
    kill -TERM "$daemon_pid"
    wait_exit "$daemon_pid" 5
    [ "$rc" = 0 ]
}
refused() { # $1 = log, $2 = expected text; returns 0 if arming failed with that text
    if arm "$work/p.toml" "$1"; then kill "$daemon_pid"; return 1; fi
    wait_exit "$daemon_pid" 10
    grep -q "$2" "$1"
}
start_device
"$bin/panicor-provision" init --dir "$work/pki-p" --role dev >/dev/null
enroll_p "$work/enroll-p0.txt" && bad "eFuse-like device enrolled without --burn-ecdsa-key" \
    || { grep -q "burn-ecdsa-key" "$work/enroll-p0.txt" && ok "eFuse-like key needs --burn-ecdsa-key"; }
enroll_p "$work/enroll-p.txt" --burn-ecdsa-key && ok "enroll with --burn-ecdsa-key" || { bad "enroll (persistent)"; cat "$work/enroll-p.txt"; }
sed -n '/^# panicord configuration snippet/,/^# udev rule/p' "$work/enroll-p.txt" | sed '1d;$d' >"$work/snippet.toml"
identity=$(sed -n 's/^device_identity = "\(.*\)"/\1/p' "$work/snippet.toml")
write_config "$work/p.toml" "$work/pki-p"
arm_disarm "$work/d-p1.log" && ok "persistent device arms" || { bad "persistent arm"; tail -3 "$work/d-p1.log"; }
restart_device
arm_disarm "$work/d-p2.log" && ok "power cycle accepted (boot +1)" || { bad "power cycle"; tail -3 "$work/d-p2.log"; }
restart_device
restart_device
refused "$work/d-p3.log" "powered up outside this host" && ok "two power-ups outside the host refused" \
    || { bad "boot jump"; tail -3 "$work/d-p3.log"; }
sleep 0.3
"$bin/panicor-provision" reconfirm --dir "$work/pki-p" --record-dir "$work/records" --identity "$identity" \
    --port "$PANICOR_PTY_LINK" >"$work/reconfirm.txt" 2>&1 && ok "reconfirm" || { bad "reconfirm"; cat "$work/reconfirm.txt"; }
arm_disarm "$work/d-p4.log" && ok "arms after reconfirm" || { bad "arm after reconfirm"; tail -3 "$work/d-p4.log"; }

# 10a. The motion sensor's label (PLAN.md C34 #3): enrolment wrote it; a swapped sensor (an
#      empty user record) is refused, and reconfirm accepts the new one.
[ -s "$PANICOR_SIM_FLASH.sensor-label" ] && grep -q "^sensor_label = " "$work"/records/*.rec \
    && ok "enrolment wrote and pinned the sensor label" || bad "sensor label at enrolment"
mv "$PANICOR_SIM_FLASH.sensor-label" "$work/label.saved"
restart_device
refused "$work/d-label.log" "motion sensor was replaced" && ok "another sensor (empty label) refused" \
    || { bad "sensor swap"; tail -3 "$work/d-label.log"; }
mv "$work/label.saved" "$PANICOR_SIM_FLASH.sensor-label"
arm_disarm "$work/d-label2.log" && ok "the original sensor arms again" || { bad "label restored"; tail -3 "$work/d-label2.log"; }

# 10b. Firmware update (PLAN.md C29) through the firmware's own session code: the image goes
#      over an authenticated session, the device "reboots" (the process exits), comes back as
#      a pending image and is confirmed by the session that follows; the record accepts exactly
#      that power-up. Then an older secure version is refused.
python3 -I - "$work/fw-v1.bin" 1 <<'PY'
import struct, sys
path, secver = sys.argv[1], int(sys.argv[2])
img = bytearray(20000)
img[0] = 0xE9
img[32:40] = struct.pack("<II", 0xABCD5432, secver)
img[48:53] = b"9.9.9"
img[80:87] = b"panicor"
for i in range(112, len(img)):
    img[i] = (i * 13) & 0xFF
open(path, "wb").write(img)
PY
rm -f "$PANICOR_SIM_UPDATE_OUT"
"$bin/panicor-provision" update --dir "$work/pki-p" --record-dir "$work/records" --identity "$identity" --port "$PANICOR_PTY_LINK" \
    --image "$work/fw-v1.bin" --yes >"$work/update.txt" 2>&1 &
upd_pid=$!
wait_exit "$dev_pid" 20   # the device exits on its "reboot"
dev_pid=""
cmp -s "$work/fw-v1.bin" "$PANICOR_SIM_UPDATE_OUT" && ok "update: image written byte for byte" || bad "update: image differs"
export PANICOR_SIM_PENDING=1 PANICOR_SIM_SECURE_VERSION=1 PANICOR_SIM_VERSION=9.9.9
start_device
unset PANICOR_SIM_PENDING   # read at start-up only
wait_exit "$upd_pid" 40
[ "$rc" = 0 ] && grep -q "confirmed by the device" "$work/update.txt" && grep -q "updated image confirmed" "$work/device.log" \
    && ok "update: rebooted, confirmed, record accepts its boot" || { bad "update (rc=$rc)"; cat "$work/update.txt"; tail -5 "$work/device.log"; }
arm_disarm "$work/d-upd.log" && ok "arms after the update" || { bad "arm after update"; tail -3 "$work/d-upd.log"; }
python3 -I - "$work/fw-v0.bin" 0 <<'PY'
import struct, sys
img = bytearray(4000); img[0] = 0xE9
img[32:40] = struct.pack("<II", 0xABCD5432, int(sys.argv[2])); img[80:87] = b"panicor"
open(sys.argv[1], "wb").write(img)
PY
"$bin/panicor-provision" update --dir "$work/pki-p" --record-dir "$work/records" --identity "$identity" --port "$PANICOR_PTY_LINK" \
    --image "$work/fw-v0.bin" --yes >"$work/update0.txt" 2>&1 && bad "older secure version accepted" \
    || { grep -q "older security version" "$work/update0.txt" && ok "update: older secure version refused" \
         || { bad "rollback refusal"; cat "$work/update0.txt"; }; }
# An update that rolls back before its confirming session: the previous image answers with boot
# +1 as expected, but without the "update pending" flag; the host must not report it confirmed.
"$bin/panicor-provision" update --dir "$work/pki-p" --record-dir "$work/records" --identity "$identity" --port "$PANICOR_PTY_LINK" \
    --image "$work/fw-v1.bin" --yes >"$work/update-rb.txt" 2>&1 &
upd_pid=$!
wait_exit "$dev_pid" 20
dev_pid=""
start_device   # no PANICOR_SIM_PENDING: the previous image is running
wait_exit "$upd_pid" 40
[ "$rc" != 0 ] && grep -q "rolled back" "$work/update-rb.txt" && ! grep -q "confirmed by the device" "$work/update-rb.txt" \
    && ok "update: a rolled-back update is not reported as confirmed" || { bad "rolled-back update (rc=$rc)"; cat "$work/update-rb.txt"; }
# 10c. Bootloader update (PLAN.md C30c) through the firmware's update mode: written, the
#      device "reboots" and reports the new version, the record keeps it; an older one refused.
python3 -I - "$work/bl-v2.bin" 2 "$work/bl-v1.bin" 1 <<'PY'
import struct, sys
for path, ver in ((sys.argv[1], int(sys.argv[2])), (sys.argv[3], int(sys.argv[4]))):
    img = bytearray(8192)
    img[0] = 0xE9
    img[32] = 0x50
    img[36:40] = struct.pack("<I", ver)
    img[4096:4098] = b"\xe7\x02"                # one Secure Boot v2 signature block
    open(path, "wb").write(img)
PY
"$bin/panicor-provision" update-bootloader --dir "$work/pki-p" --record-dir "$work/records" --identity "$identity" \
    --port "$PANICOR_PTY_LINK" --image "$work/bl-v2.bin" --signed --yes >"$work/bl.txt" 2>&1 &
bl_pid=$!
wait_exit "$dev_pid" 20
dev_pid=""
cmp -s "$work/bl-v2.bin" "$PANICOR_SIM_BOOTLOADER_OUT" && ok "bootloader: written byte for byte" || bad "bootloader image differs"
export PANICOR_SIM_BOOTLOADER_VERSION=2
start_device
wait_exit "$bl_pid" 40
[ "$rc" = 0 ] && grep -q "bootloader 2 running" "$work/bl.txt" && grep -q "^bootloader_version = 2" "$work/records/"*.rec \
    && ok "bootloader: installed, reported, recorded" || { bad "bootloader update (rc=$rc)"; cat "$work/bl.txt"; }
"$bin/panicor-provision" update-bootloader --dir "$work/pki-p" --record-dir "$work/records" --identity "$identity" \
    --port "$PANICOR_PTY_LINK" --image "$work/bl-v1.bin" --signed --yes >"$work/bl1.txt" 2>&1 \
    && bad "older bootloader accepted" \
    || { grep -q "older than the 2" "$work/bl1.txt" && ok "bootloader: older version refused" || { bad "older bootloader refusal"; cat "$work/bl1.txt"; }; }
unset PANICOR_SIM_SECURE_VERSION
if arm "$work/p.toml" "$work/d-p5.log"; then
    touch "$PANICOR_SIM_TAMPER"
    wait_exit "$daemon_pid" 5
    rm -f "$PANICOR_SIM_TAMPER"
    restart_device
    refused "$work/d-p6.log" "tampering" && ok "tamper flag survives a restart" || { bad "tamper after restart"; tail -3 "$work/d-p6.log"; }
else
    bad "arming failed (persistent tamper)"
fi
# NVS erased (download mode) and re-provisioned by someone else: same identity, new epoch.
stop_device
python3 -I "$here/sim_flash.py" erase-nvs "$PANICOR_SIM_FLASH"
start_device
# ESP32-C5: the erased device reads its public key back from the eFuse key, so someone else can
# provision it again (same identity); the original host notices the new epoch.
"$bin/panicor-provision" enroll --dir "$work/pki-p" --record-dir "$work/rec-other" --port "$PANICOR_PTY_LINK" \
    >"$work/enroll-other.txt" 2>&1 && grep -q "$(echo "$identity" | cut -c1-16)" "$work/enroll-other.txt" \
    && ok "erased device: public key read back, same identity" || { bad "re-provisioning by someone else"; cat "$work/enroll-other.txt"; }
refused "$work/d-p7.log" "reset since enrolment" && ok "erased and re-provisioned device refused (new epoch)" \
    || { bad "reset not detected"; tail -3 "$work/d-p7.log"; }
# The admin erases and re-enrols it.
stop_device
python3 -I "$here/sim_flash.py" erase-nvs "$PANICOR_SIM_FLASH"
start_device
enroll_p "$work/enroll-p2.txt" && grep -q "re-enrolled" "$work/enroll-p2.txt" && grep -q "enrol count 2" "$work/enroll-p2.txt" \
    && ok "re-enrolment of the same identity (enrol count 2)" || { bad "re-enrolment"; cat "$work/enroll-p2.txt"; }
arm_disarm "$work/d-p8.log" && ok "arms after re-enrolment" || { bad "arm after re-enrolment"; tail -3 "$work/d-p8.log"; }
# eFuse tamper marker: enrolment needs --accept-tampered.
touch "$PANICOR_SIM_TAMPER_MARKER"
stop_device
python3 -I "$here/sim_flash.py" erase-nvs "$PANICOR_SIM_FLASH"
start_device
enroll_p "$work/enroll-p3.txt" && bad "marked device enrolled without --accept-tampered" \
    || { grep -q "accept-tampered" "$work/enroll-p3.txt" && ok "eFuse tamper marker needs --accept-tampered"; }
stop_device
python3 -I "$here/sim_flash.py" erase-nvs "$PANICOR_SIM_FLASH"
start_device
enroll_p "$work/enroll-p4.txt" --accept-tampered && arm_disarm "$work/d-p9.log" \
    && ok "marked device arms after --accept-tampered" || { bad "accept-tampered"; cat "$work/enroll-p4.txt"; }
rm -f "$PANICOR_SIM_TAMPER_MARKER"
stop_device
unset PANICOR_SIM_FLASH PANICOR_SIM_EFUSE_KEY

# 9. Tamper mesh cut while armed -> SENSOR_FAULT (tamper) -> trigger; the flag is permanent,
#    so the next arm is refused. Last, because it disables the device for good.
#    The emulated flash is fresh after a restart, so the device is enrolled again first.
start_device
"$bin/panicor-provision" init --dir "$work/pki-t" --role dev >/dev/null
"$bin/panicor-provision" enroll --dir "$work/pki-t" --record-dir "$work/records" --port "$PANICOR_PTY_LINK" >"$work/enroll-t.txt" 2>&1 \
    || { bad "enroll (tamper)"; cat "$work/enroll-t.txt"; }
sed -n '/^# panicord configuration snippet/,/^# udev rule/p' "$work/enroll-t.txt" | sed '1d;$d' >"$work/snippet.toml"
write_config "$work/tamper.toml" "$work/pki-t"
if arm "$work/tamper.toml" "$work/d-tamper.log"; then
    touch "$PANICOR_SIM_TAMPER"
    wait_exit "$daemon_pid" 5
    [ "$rc" = 3 ] && grep -q "sensor fault: tamper" "$work/d-tamper.log" && ok "mesh cut -> trigger" \
        || { bad "tamper trigger (rc=$rc)"; tail -5 "$work/d-tamper.log"; }
else
    bad "arming failed (tamper)"; cat "$work/d-tamper.log"
fi
rm -f "$PANICOR_SIM_TAMPER"
if arm "$work/tamper.toml" "$work/d-tampered.log"; then
    bad "tampered device armed"
    kill "$daemon_pid"
else
    wait_exit "$daemon_pid" 10
    grep -q "tampering" "$work/d-tampered.log" && ok "tampered device refuses to arm" \
        || { bad "tampered re-arm (rc=$rc)"; tail -5 "$work/d-tampered.log"; }
fi

echo "$pass passed, $fail failed (logs in $work)"
[ "$fail" = 0 ]
