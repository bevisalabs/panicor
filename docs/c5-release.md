# ESP32-C5 release board: the eFuse sequence

What a C5 release dongle burns, in which order, and who burns it (PLAN.md C41). Every step
is irreversible. ESP-IDF: the pinned state in `firmware/idf-version` (release/v6.1).
Sources: ESP-IDF `esp32c5` eFuse table and `*_secure_features.c`, the ESP32-C5 errata, the
security advisories AR2026-001 and AR2026-006, and the C5 devkit (`docs/hardware-tests.md`).

## Chip

- Revision **v1.2 or newer** (`ESP32C5_REV_MIN_102` in `sdkconfig.defaults.release.esp32c5`;
  select v1.3 there when the ordered chips are v1.3). `prepare` compares the image header with
  the chip before burning anything; the bootloader refuses an older chip as well.
- v1.0 has HUK-576 (the hardware unique key can fail at power-on). Not used by this design
  (no Key Manager), but v1.0 boards are development only.
- The C5HF4 (flash in the package) is Espressif's recommended hardware countermeasure for
  AR2026-001.

## Order

```mermaid
flowchart TD
  A[prepare: read-only checks<br/>chip, revision, blank] --> B[espefuse: SEC_DPA_LEVEL=3,<br/>XTS_DPA_CLK_ENABLE, ECC_FORCE_CONST_TIME]
  B --> C[key stage image: GENKEY burns the TEE<br/>storage key KEY1 and the device key KEY0,<br/>both read-protected]
  C --> D[release set, first boot:<br/>Secure Boot, flash encryption release,<br/>JTAG/download off, RD_DIS locked]
  D --> E[app start: ECC constant time checked,<br/>side-channel group write-protected]
  E --> F[firmware: recovery bootloader copied,<br/>its sector burnt]
  F --> G[next boot, firmware: bootloader<br/>anti-rollback enabled]
  G --> H[enroll]
```

| # | Who | eFuses | Why this order |
|---|---|---|---|
| 1 | `prepare`, espefuse | `SEC_DPA_LEVEL` = 3, `XTS_DPA_CLK_ENABLE`, `ECC_FORCE_CONST_TIME` | No ESP-IDF code burns the first two, and the release build cannot burn them itself: ESP-IDF's app start write-protects their group (WR_DIS bit 14) on the first secure boot; the option to skip that is only in the insecure menu |
| 2 | key stage image (plain, no Secure Boot) on GENKEY | first KEY1 = TEE storage key (256 bits from the hardware RNG), purpose `HMAC_UP`; then KEY0 = device key, purpose `ECDSA_KEY_P256`; both read- and write-protected (PLAN.md C46 step 5) | The first secure boot write-protects `RD_DIS` (WR_DIS bit 0): afterwards no key can be read-protected, so both keys must exist before. ESP-TEE derives its secure storage keys from KEY1 (`SECURE_TEE_SEC_STG_EFUSE_HMAC_KEY_ID` = `PANICOR_KEYSTAGE_TEE_KEY_BLOCK` = 1, checked by `secure.sh export`); without it the release TEE aborts at boot |
| 3 | bootloader, first boot of the release set (TEE layout: `tee_0` at 0x20000, app in `ota_0` at 0xC0000) | `SECURE_BOOT_EN`; digests of the host key and the backup key (KEY2, KEY3); the third digest slot revoked; flash encryption key (KEY4, XTS-AES-128, read-protected), `SPI_BOOT_CRYPT_CNT` 0b111 and its write protection; `DIS_DOWNLOAD_MANUAL_ENCRYPT`; `DIS_PAD_JTAG`, `DIS_USB_JTAG`, `SOFT_DIS_JTAG`; `DIS_DOWNLOAD_MODE`; `DIS_DIRECT_BOOT`; `SPI_DOWNLOAD_MSPI_DIS`; `XTS_DPA_PSEUDO_LEVEL` = 3 (HIGH, AR2026-001); WR_DIS bit 0 (`RD_DIS`) | ESP-IDF's release configuration (`sdkconfig.defaults.release` + `.esp32c5`) |
| 4 | ESP-IDF app start | `ECC_FORCE_CONST_TIME` (already set in 1), then WR_DIS bit 14 | Locks the side-channel group with the values from 1 |
| 5 | firmware (`secfuse.c`) | `RECOVERY_BOOTLOADER_FLASH_SECTOR` = 0x3F0 (0x3F0000) | Only after the running bootloader was copied there and read back |
| 6 | firmware, next boot | `BOOTLOADER_ANTI_ROLLBACK_EN`; later `BOOTLOADER_ANTI_ROLLBACK_SECURE_VERSION` raised to the running bootloader's version | Only with a recovery bootloader in place; never above the running bootloader (the ROM would refuse it) |
| 6a | firmware, first start (PLAN.md C45) | `SECURE_BOOT_DISABLE_FAST_WAKE`; `DIS_USB_SERIAL_JTAG_ROM_PRINT`, `UART_PRINT_CONTROL` = 3 (always off) | Fast wake: on a deep-sleep wake the ROM would only compare a digest kept in LP RAM, which code on the chip can set; disabled, every wake checks the signature. Only the bits: their group 18 must never be write-protected |
| 7 | `enroll` | none (the key exists; the C5 exports its public key) | |

Downgrades (PLAN.md C44): the dongle and the host refuse an app with a smaller build number
(`1.0.0+<build>.g<commit>`); the previous app image is erased after a confirmed update; the
ROM refuses any bootloader below `BOOTLOADER_ANTI_ROLLBACK_SECURE_VERSION` (raised to 1 by
bootloader 4) and starts the recovery copy, from which the firmware repairs the primary.

Later, by signed updates only: `SECURE_VERSION` (app anti-rollback, raised when a confirmed
image has a higher secure version) and the bootloader anti-rollback version (raise
`BOOTLOADER_SECURE_VERSION`, 0–4, with a bootloader that fixes a security problem; four steps
in total).

## Write-protection groups (C5, WR_DIS bits)

Burning a WR_DIS bit freezes every field in its group, also those still 0. Check this list
before any burn.

| Bit | Fields | Set by | Effect for us |
|---|---|---|---|
| 0 | RD_DIS | first secure boot | no read-protected key afterwards: device key first (step 2) |
| 1 | Key Manager fields | nobody | Key Manager unused (withdrawn by Espressif) |
| 2 | DIS_ICACHE, DIS_USB_JTAG, DIS_FORCE_DOWNLOAD, SPI_DOWNLOAD_MSPI_DIS, DIS_TWAI, JTAG_SEL_ENABLE, DIS_PAD_JTAG, DIS_DOWNLOAD_MANUAL_ENCRYPT, HYS_EN_PAD | first boot of a release build (DIS_ICACHE protection) | everything in it must be final at the first boot |
| 4 | SPI_BOOT_CRYPT_CNT | first boot (release) | flash encryption stays on |
| 5–7 | SECURE_BOOT_KEY_REVOKE0–2 | | |
| 8–13 | KEY_PURPOSE_0–5 | with each key | |
| 14 | SEC_DPA_LEVEL, XTS_DPA_PSEUDO_LEVEL, XTS_DPA_CLK_ENABLE, SECURE_BOOT_SHA384_EN, ECC_FORCE_CONST_TIME | ESP-IDF app start on the first secure boot | **burn the values before** (the devkit lost them: locked at 0) |
| 18 | FLASH_TPUW, DIS_DOWNLOAD_MODE, DIS_DIRECT_BOOT, DIS_USB_SERIAL_JTAG_ROM_PRINT, DIS_USB_SERIAL_JTAG_DOWNLOAD_MODE, ENABLE_SECURITY_DOWNLOAD, UART_PRINT_CONTROL, FORCE_SEND_RESUME, SECURE_VERSION, SECURE_BOOT_DISABLE_FAST_WAKE | nobody (ESP-IDF 6.1 does not) | must never be set: it would freeze the app's `SECURE_VERSION` |
| 23–28 | BLOCK_KEY0–5 | with each key | |

ESP-IDF's app start aborts on every boot if `ESP_CRYPTO_FORCE_ECC_CONSTANT_TIME_POINT_MUL` is on
and `ECC_FORCE_CONST_TIME` cannot be burnt (group 14 already locked with it at 0): such a board
never starts that image (seen on the devkit 2026-12-04; an update rolls back, a first image
would not). Step 1 burns it before, so the release flow never meets this.

Not write-protectable at all: `RECOVERY_BOOTLOADER_FLASH_SECTOR`,
`BOOTLOADER_ANTI_ROLLBACK_EN`, `BOOTLOADER_ANTI_ROLLBACK_SECURE_VERSION`. Code running on the
chip could still add bits (sector 0xFFF = recovery off; a higher version = the board refuses its
own bootloader). That needs code execution, which Secure Boot prevents; it stays a residual
denial-of-service risk.

## Not used, and why

| Feature | Status |
|---|---|
| ECDSA Secure Boot (P-256/P-384) | the ROM accepts invalid signatures on v1.0 and v1.2 (AR2026-006); RSA-3072 stays until a fixed revision |
| Key Manager, HUK-derived keys, XTS-AES-256 | withdrawn by Espressif for the C5 (ESP-IDF a7b29bfda9, "needs further design changes"); enable when a revision and ESP-IDF offer it again |
| (ESP-TEE) | used since PLAN.md C46: device key only through panicor's TEE service, epoch and attestation keys in the TEE's secure storage (release mode, KEY1); TEE images updated over the link |
| `HYS_EN_PAD` (eFuse input hysteresis for all pads) | not needed: the firmware enables hysteresis per input in software (switch, mesh, sensor interrupt; C45) |
| Power-glitch detector settings | no eFuse; the bootloader always enables the VDDPST glitch reset, thresholds undocumented |

## What the devkit taught (D0:CF:13:E5:D1:28)

- Device key after the first secure boot: impossible (RD_DIS). The devkit got its key first by
  hand; the release flow now does the same (key stage).
- Side-channel values locked at 0 by ESP-IDF's app start: they must be burnt before.
- Brownout levels count down: level 4 = 2.92 V, level 7 = 2.51 V (the earlier ESP32-H2 counted up).
- esptool refuses region erases on chips with Secure Boot unless `--force`.
