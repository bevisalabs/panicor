# Hardening (release builds)

> **Irreversible.** The first boot of a release image burns eFuses: Secure Boot key digest,
> flash encryption key, JTAG disable, download-mode restrictions. A wrong key or a lost
> signing key means a device that can never be updated again. Practise on a spare module.
> Nothing in this repository runs these steps automatically.

## What protects what

| Threat | Protection |
|---|---|
| Dummy device that reports "quiet" | Device key in the ATECC608B (not extractable), certificate signed by the project CA, host pins the device certificate fingerprint |
| Someone else's host talks to the device | Device pins the host certificate fingerprint (mutual TLS 1.3) |
| Replay or suppression of telemetry | TLS 1.3 record protection, strictly increasing `seq`, host timeout `timeout_ms` |
| Unplugging the dongle, cutting the link | Host triggers on EOF, I/O error, TLS close or timeout while armed |
| Reflashing the ESP32 with malicious firmware that reuses the ATECC key | Secure Boot v2 (only signed images run), flash encryption, JTAG off, secure download mode |
| Reading the provisioning data from flash | Flash encryption and NVS encryption |
| Re-provisioning a stolen dongle over USB | `COMMIT` is final: provisioning mode refuses after commit; there is no USB command to undo it |

Remaining risks:

- **ATECC608B as a signing oracle.** With physical access and code execution on the ESP32
  (which Secure Boot prevents), or by attaching to the I2C bus between ESP32 and ATECC608B, an
  attacker can have the chip sign handshakes without extracting the key. Potting the board
  makes bus access harder. The Trust&Go configuration has no I/O protection key for signing.
- **Software keystore (`sdkconfig.defaults.swkey`)**: the key is in flash. With flash and NVS
  encryption it is protected against flash readout, but not against code running on the
  chip. Devkit development only.
- **The host is the trust anchor.** `panicord` runs as root; `/etc/panicor/host.key` must be
  readable by root only. Keep `ca.key` offline after enrolling (panicor-provision prints
  this reminder).

## Development configuration (default)

`firmware/sdkconfig.defaults`: no Secure Boot, no flash encryption, plaintext NVS,
UART0 console on the test pads. Flash over the native USB port in ROM download mode (hold
TP2 "IO0" to GND while plugging in) or over UART0.

## Release configuration

`firmware/sdkconfig.defaults.release` (layered on top of the defaults):

| Option | Effect |
|---|---|
| `SECURE_BOOT_V2_ENABLED` | RSA-3072 PSS signature check of bootloader and app (the ESP32-S3 supports RSA only for Secure Boot v2) |
| `SECURE_BOOT_BUILD_SIGNED_BINARIES=n` | images are signed offline; the signing key never needs to be on the build machine |
| `SECURE_BOOT_ENABLE_AGGRESSIVE_KEY_REVOKE` | a failed signature check with one key revokes it |
| `SECURE_FLASH_ENC_ENABLED`, `..._MODE_RELEASE`, `..._AES256` | XTS-AES-256 flash encryption, key generated on the chip, never readable; release mode also disables JTAG and plaintext reflashing |
| `NVS_ENCRYPTION` with `NVS_SEC_KEY_PROTECT_USING_FLASH_ENC` | provisioning data (certificates, host pin, committed flag) encrypted with keys in the `nvs_keys` partition |
| `SECURE_ENABLE_SECURE_ROM_DL_MODE` | ROM download mode only accepts a restricted command set (no flash/eFuse readout) |
| `ESP_SYSTEM_PANIC_SILENT_REBOOT`, log level WARN | less information on the UART test pads |
| `PARTITION_TABLE_OFFSET=0x10000` | room for the larger bootloader |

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
4. **Flash** (device in ROM download mode). The offsets come from
   `build-release/flash_args`; check them there:
   ```
   esptool.py --chip esp32s3 write_flash 0x0 bootloader-signed.bin \
       0x10000 build-release/partition_table/partition-table.bin 0x20000 panicor-signed.bin
   ```
5. **First boot — irreversible.** The bootloader burns the Secure Boot key digest, generates
   the flash encryption key, encrypts the flash in place, disables JTAG and enables secure
   download mode. Do not unplug during this boot (about a minute).
6. **Provision** with `panicor-provision enroll`. The device key never leaves the ATECC608B;
   `COMMIT` makes provisioning final.
7. **Verify**: `panicor-provision info` reports "Committed (provisioning locked)";
   `espefuse.py summary` (in secure download mode) shows the burnt security eFuses.

## Host side

- Run `panicord --check` and fix its warnings: memory encryption (SME/TME), `init_on_free=1`,
  no unencrypted swap, suspend handling (`inhibit_suspend`).
- `dry_run = true` until you have watched a dry-run trigger (`panicord --dry-run`) and are sure
  the thresholds do not trigger spuriously. Set `dry_run = false` only after that.
- The trigger wipes the dm-crypt keys (`dm_crypt`) and then powers off with
  `reboot(LINUX_REBOOT_CMD_POWER_OFF)`, sysrq as fallback, bounded by `deadline_ms`.
