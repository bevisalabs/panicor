# Hardening (release builds)

> **Irreversible.** The first boot of a release image burns eFuses: Secure Boot key digest,
> flash encryption key, JTAG disable, download-mode restrictions. Enrolment burns the device
> key. A wrong key or a lost signing key means a device that can never be updated again.
> Practise on a spare module. Nothing in this repository runs these steps automatically.

> **Target: ESP32-H2** (`firmware/sdkconfig.defaults.release`, ESP-IDF 5.5.6). The release
> configuration builds; it has not been flashed to a device yet. Anything marked VERIFY is
> checked on the first sacrificial module.

## What protects what

| Threat | Protection |
|---|---|
| Dummy device that reports "quiet" | P-256 identity key (IK) in a read-protected eFuse block, usable only by the ECDSA peripheral; the host pins IK and the device's epoch key, and checks the chain (against the project CA if used); IK's name constraint confines what it can issue |
| Clone with the genuine identity | The key never leaves the die: firmware generates it, burns it with purpose `ECDSA_KEY` (read-protected, purpose write-protected), and wipes it from RAM. There is no separate chip to desolder |
| Someone else's host talks to the device | Device pins the host certificate fingerprint (mutual TLS 1.3) |
| Replay or suppression of telemetry | TLS 1.3 record protection (X25519 key exchange), strictly increasing `seq`, host timeout `timeout_ms` |
| Unplugging the dongle, cutting the link | Host triggers on EOF, I/O error, TLS close or timeout while armed |
| Reflashing malicious firmware that uses the eFuse key | Secure Boot v2 (only signed images run), flash encryption, JTAG off, secure download mode |
| Reading the provisioning data from flash | Flash encryption and NVS encryption |
| Re-provisioning a stolen dongle over USB | `COMMIT` is final: provisioning mode refuses after commit; there is no USB command to undo it |
| Erasing NVS (download mode) and re-provisioning the device with its public certificates | The TLS key is an epoch key EK created at COMMIT, only in NVS; the host pins it. After an erase the device has a new EK: every host refuses it ("reset since enrolment") until an admin re-enrols it (PLAN.md C14, TODO-SEC 1) |
| Using the dongle elsewhere between two sessions, hiding tamper events | Boot, session and tamper counters since COMMIT in STATUS, compared with the host's device record: a boot jump, an unknown session, a rollback or any tamper event refuses arming; `reconfirm` after a check. One-time eFuse tamper marker (BLOCK3, release builds) survives every erase |
| Opening the potted dongle to feed the SoC fake sensor data | BNO085 under the module (bus = one via per signal between the packages) and a tamper mesh on an inner layer around it (PCB `h2-module-bottom-bno`). The firmware drives a random pattern through the mesh at boot and every 200 ms; a cut or short latches SENSOR_FAULT (tamper) while armed and is stored permanently in NVS, so the device refuses all later sessions (STATUS "tampered") |
| Moving the machine without rotating it | Fifth threshold `mag_delta_cut` on the magnetic field vector against the baseline (protocol v3) |
| Killing or freezing `panicord` while armed (OOM killer, crash, SIGKILL, SIGSTOP) | `OOMScoreAdjust=-1000`; an armed marker in `/run/panicor` makes the restarted daemon trigger instead of arming with a new baseline; optional hardware watchdog (`system.watchdog`) fed by the monitor thread resets the machine if the process dies or freezes |
| Accidental key burn during enrolment | GENKEY needs the "burn confirmed" flag (`enroll --burn-ecdsa-key`); the device refuses without it, and an existing key is never replaced |

Remaining risks:

- **ECDSA peripheral as a signing oracle.** Code running on the H2 can have the peripheral sign
  without reading the key. Secure Boot prevents foreign code. Unlike the ATECC608B there is no
  external bus to attach to.
- **Fault injection and side channels on the SoC** (lab-grade) are out of scope. Published
  fault-injection attacks against Secure Boot on other ESP32 variants exist; whether the H2
  is affected is VERIFY.
- **ECDSA erratum on the H2.** ESP-IDF flags ECDSA *Secure Boot* on the H2 as not working
  for certain inputs, so Secure Boot uses RSA-3072. Whether the same erratum can make the
  peripheral produce a wrong TLS signature is VERIFY (H2 errata sheet, `PLAN.md` C0). A wrong
  signature only fails a handshake (arming fails, systemd retries); it cannot make a forged
  device pass.
- **Tamper mesh limits.** There is no battery: while unplugged nothing is checked, and the
  next boot only sees damage that is still there. A carefully bridged or repaired line passes
  (no resistance measurement: the ~2.4 Ω line is below what the ADC resolves), and every via
  in the region is a hole in the mesh. Opaque hard potting makes both much harder. The flag
  lives in NVS: erasing NVS clears it, but also removes the provisioning, so the host pin
  check fails.
- **Software keystore** (development only): the key is in flash. With flash and NVS encryption
  it is protected against flash readout, but not against code running on the chip.
- **Daemon death:** between a kill and the restart (`RestartSec=2s`) nothing watches the
  machine; without the hardware watchdog the trigger comes only with the restart. A watchdog
  reset is a reset, not the dm-crypt key wipe.
- **The host is the trust anchor.** `panicord` runs as root; `/etc/panicor/host.key` must be
  readable by root only. Keep `ca.key` offline after enrolling (panicor-provision prints this
  reminder).

## eFuse key blocks (ESP32-H2: KEY0–KEY5)

| Use | Blocks | Note |
|---|---|---|
| Secure Boot v2 digest (RSA-3072 signing key) | 1 (up to 3 for key rotation) | put it in **KEY5**: KEY5 (BLOCK9) cannot hold XTS-AES or ECDSA keys on the H2 (hardware quirk, `SOC_EFUSE_BLOCK9_KEY_PURPOSE_QUIRK`) |
| Flash encryption, XTS-AES-128 | 1 | generated on the chip at the first release boot |
| Device key, purpose `ECDSA_KEY` | 1 | burnt by the firmware at enrolment, never KEY5 |
| NVS encryption | 0 | keys in the `nvs_keys` partition, protected by flash encryption (`NVS_SEC_KEY_PROTECT_USING_FLASH_ENC`) |

That uses 3 of 6 blocks and leaves room for two more Secure Boot digests.

Other permanent effects on the H2:

- The ROM prints boot messages on USB-Serial-JTAG too. They only precede the firmware and
  the host resynchronises on the frame magic. `EFUSE_DIS_USB_SERIAL_JTAG_ROM_PRINT` would
  silence them (optional, irreversible, not part of the release config).
- Up to chip revision v1.2, burning an `ECDSA_KEY` also permanently forces hardware-TRNG
  nonces (`ECDSA_FORCE_USE_HARDWARE_K`), so there are no deterministic signatures. TLS is not
  affected.
- Revision 1.2 and newer disable P-192 ECDSA by default; P-256 is the curve used here.

## Development configuration (default)

No Secure Boot, no flash encryption, plaintext NVS, console on UART0 (GPIO23 RX, GPIO24 TX).
Flash through the board's USB (USB-Serial-JTAG) or UART.

The only irreversible step during development is the device key burn at the first
`enroll --burn-ecdsa-key`. It uses one key block and enables nothing else, so the module
stays fully reflashable. Later enrolments of the same module return the existing key, and
GENKEY never burns a second one. After `idf.py erase-flash`, the public key is recovered from
the eFuse key (`PLAN.md` C0b) before re-enrolment.

## Release configuration

`firmware/sdkconfig.defaults.release`, layered on top of the defaults:

| Option | Effect |
|---|---|
| `SECURE_BOOT_V2_ENABLED`, `SECURE_SIGNED_APPS_RSA_SCHEME` | RSA-3072 (PSS) signature check of bootloader and app. ESP-IDF 5.5 marks ECDSA-based Secure Boot on the H2 as insecure (`SECURE_BOOT_V2_ECDSA_INSECURE`: a hardware erratum, some inputs are not verified correctly) and offers it only as a forced insecure option, so RSA it is. This key only signs firmware images; the TLS device key stays P-256 |
| `SECURE_BOOT_BUILD_SIGNED_BINARIES=n` | images are signed offline; the signing key never needs to be on the build machine |
| `SECURE_BOOT_ENABLE_AGGRESSIVE_KEY_REVOKE` | a failed signature check with one key revokes it |
| `SECURE_FLASH_ENC_ENABLED`, `SECURE_FLASH_ENCRYPTION_MODE_RELEASE` | XTS-AES-128 flash encryption (the H2's only mode) with a key generated on the chip, never readable; release mode also disables plaintext reflashing |
| `SECURE_BOOT_ALLOW_JTAG` off (default) | the bootloader permanently disables JTAG on the first secure boot, including the JTAG part of USB-Serial-JTAG. The USB serial part stays, because it carries the panicor link (VERIFY that it remains usable) |
| `NVS_ENCRYPTION` with `NVS_SEC_KEY_PROTECT_USING_FLASH_ENC` | provisioning data (certificates, host pin, committed flag, public key) encrypted with keys in the `nvs_keys` partition |
| `SECURE_ENABLE_SECURE_ROM_DL_MODE` | ROM download mode only accepts a restricted command set (no flash or eFuse readout) |
| `PANICOR_KEYSTORE_EFUSE_ECDSA` (default on the H2) → `MBEDTLS_HARDWARE_ECDSA_SIGN` | TLS signs through the eFuse key; also in development builds |
| `ESP_SYSTEM_PANIC_SILENT_REBOOT`, log level WARN | less information on the UART pins |

After the release image is flashed and booted once, the firmware can no longer be replaced
with plaintext images. Updates would need signed images *and* pre-encrypted flashing, which
this project does not implement: treat a released dongle as final.

## Procedure (not executed by any script)

Each step that burns eFuses or locks something needs your explicit decision. Order:

1. **Signing key** (on an offline machine, keep a backup; the file name is gitignored):
   ```
   espsecure.py generate_signing_key --version 2 --scheme rsa3072 secure_boot_signing_key.pem
   ```
2. **Build** the release configuration:
   ```
   cd firmware
   idf.py -B build-release -D SDKCONFIG=build-release/sdkconfig \
          -D SDKCONFIG_DEFAULTS="sdkconfig.defaults;sdkconfig.defaults.release" build
   ```
3. **Sign** bootloader and app (offline machine):
   ```
   espsecure.py sign_data --version 2 --keyfile secure_boot_signing_key.pem \
       --output bootloader-signed.bin build-release/bootloader/bootloader.bin
   espsecure.py sign_data --version 2 --keyfile secure_boot_signing_key.pem \
       --output panicor-signed.bin build-release/panicor.bin
   ```
4. **Flash** (device in ROM download mode). Take the offsets from `build-release/flash_args`:
   ```
   esptool.py --chip esp32h2 write_flash 0x0 bootloader-signed.bin \
       <partition table offset> build-release/partition_table/partition-table.bin \
       <app offset> panicor-signed.bin
   ```
5. **First boot — irreversible.** The bootloader:
   - burns the Secure Boot key digest;
   - generates the flash encryption key and encrypts the flash in place;
   - disables JTAG;
   - enables secure download mode.

   Do not unplug during this boot.
6. **Enrol — irreversible.**
   ```
   panicor-provision enroll --dir /etc/panicor --port /dev/panicor --burn-ecdsa-key
   ```
   The firmware generates the P-256 key, burns it into a free key block (not KEY5) and keeps
   only the public key. `COMMIT` then makes provisioning final.
7. **Verify**:
   - `panicor-provision info` reports "Committed (provisioning locked)";
   - `espefuse.py summary` (in secure download mode) shows the burnt security eFuses and one
     read-protected `ECDSA_KEY` block.

## Host side

- Run `panicord --check` and fix its warnings: memory encryption (SME/TME), `init_on_free=1`,
  no unencrypted swap, suspend handling (`inhibit_suspend`).
- `dry_run = true` until you have watched a dry-run trigger (`panicord --dry-run`) and are sure
  the thresholds do not trigger spuriously. Set `dry_run = false` only after that.
- The trigger wipes the dm-crypt keys (`dm_crypt`) and then powers off with
  `reboot(LINUX_REBOOT_CMD_POWER_OFF)`, sysrq as fallback, bounded by `deadline_ms`.
- While armed, a stop during a system shutdown or reboot triggers instead of disarming
  (`HISTORY.md`, F1). Run `systemctl stop panicord` before a planned reboot.
