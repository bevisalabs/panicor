# ESP-TEE on the ESP32-C5: knowledge base

What we learned bringing up ESP-TEE for panicor (PLAN.md C46), on the second devkit
(ESP32-C5HF4 rev v1.0, D0:CF:13:E5:12:24: Secure Boot v2 RSA, flash encryption development
mode, hardening eFuses, device key in eFuse KEY0 = block 4). ESP-IDF release/v6.1 pinned at
`v6.1.1-382-g1c8a2feb`, TEE 1.1.x. Dates: 2026-12-04. "Seen" = observed on hardware;
everything else is from the ESP-IDF sources/docs of that state.

## 1. What ESP-TEE is

- A second firmware (the TEE, machine mode) next to the app (REE, user mode). Hardware
  isolation: PMP/PMA for the CPU, APM for bus masters and peripherals, MMU/cache for flash.
- The app reaches it only through numbered secure services (`esp_tee_service_call`).
  Services run one at a time (no multitasking in the TEE); REE and TEE interrupts may preempt
  a running service.
- Secure Boot verifies bootloader, TEE and app with the same signing key; the bootloader
  loads the TEE first (`Loaded TEE app … Starting TEE`), the TEE then starts the app.
- Offers: secure storage (P-256/P-384 ECDSA keys, AES-256-GCM, in its own encrypted NVS
  partition), attestation (EAT token, signed), TEE OTA with rollback, custom services.
- Docs: `docs/en/security/tee/` (tee.rst, tee-advanced.rst, tee-sec-storage.rst,
  tee-attestation.rst, tee-ota.rst); code: `components/esp_tee`, examples
  `examples/security/tee/{tee_basic,tee_secure_storage,tee_attestation,tee_secure_ota}`.

## 2. Build integration

- `CONFIG_SECURE_ENABLE_TEE=y`. A project that restricts `COMPONENTS` must list `esp_tee`
  (otherwise its Kconfig is invisible: "unknown kconfig symbol SECURE_ENABLE_TEE", the build
  silently has no TEE) and, for secure storage on the app side, `tee_sec_storage` from
  `$IDF_PATH/components/esp_tee/subproject/components/tee_sec_storage` (via
  `EXTRA_COMPONENT_DIRS`; else CMake: "tfpsacrypto links to idf::tee_sec_storage but the
  target was not found", because `MBEDTLS_TEE_SEC_STG_ECDSA_SIGN` defaults to y).
- Output: `build/esp_tee/esp_tee.bin` (192 KB for us), plus `tee_ota_data_initial.bin`
  and `ota_data_initial.bin` in `flash_args`. Sign `esp_tee.bin` like the app
  (`espsecure sign-data --version 2`).
- The TEE build has its own mbedTLS configuration
  (`components/mbedtls/esp_tee/esp_tee_mbedtls_config.h`): no ESP ECDSA opaque-key driver
  (`esp_ecdsa_opaque_key_t`, `PSA_KEY_LIFETIME_ESP_ECDSA_VOLATILE` undefined there).
- `esp_hal_security` compiles `ecdsa_hal.c` only for the app, not for the TEE; a TEE
  service that needs it compiles `$IDF_PATH/components/esp_hal_security/ecdsa_hal.c` into its
  own component.
- Memory: TEE IRAM default 32 KB, DRAM 20 KB, of which the TEE heap must keep >= 8 KB
  (linker: "cannot move location counter backwards", "TEE heap size is too small"). With our
  service: `SECURE_TEE_IRAM_SIZE=0x9000`, `SECURE_TEE_DRAM_SIZE=0x7000` (the app loses the
  difference).

## 3. Flash layout

- At least `tee_0` (app, subtype `tee_0`, >= 192 KB); for TEE updates `tee_1` and
  `tee_otadata` (data, subtype `tee_ota`, 8 KB); secure storage `secure_storage` (data, nvs,
  label fixed). The partition after the last TEE partition must start on an MMU page
  (64 KB), otherwise Secure Boot fails on the app.
- Ours (`firmware/partitions-tee.csv`, 4 MB): tee_0 0x20000 and tee_1 0x60000 (256 KB
  each), tee_otadata 0xA0000, secure_storage 0xA2000 (56 KB), nvs 0xB0000, nvs_keys,
  otadata, ota_0 0xC0000 and ota_1 0x250000 (1.56 MB each); bootloader 0x2000, partition
  table 0x10000, recovery bootloader 0x3F0000 (outside the table).
- **With flash encryption, erased sectors decrypt to garbage**: `tee_otadata` (and
  `otadata`) must be written encrypted from the blank images ESP-IDF builds; an erased
  `tee_otadata` stops the bootloader: "boot_tee: Both tee_otadata sectors are invalid!" →
  abort → RTC watchdog reset loop (seen).
- A board changes to this layout only by a full reflash (NVS moves: re-enrolment); the
  recovery bootloader slot needs the TEE-aware bootloader too (an old one would start the app
  without its TEE).
- `firmware/tools/secure.sh reflash dev`: erase (esptool needs `erase-flash --force` on a
  chip with security features: "Active security features detected, erasing flash is
  disabled") and write everything from `flash_args` encrypted (`write-flash --encrypt
  --force`), signed images where they exist, bootloader to primary and recovery slot. Needs
  the ROM download mode still open (development boards).

## 4. Flash protection

- Over SPI0 (cache/MMU) the app never reaches TEE partitions.
- Over SPI1 (physical addresses) the app can still read (ciphertext with flash encryption)
  and **write** TEE partitions by default: TEE images are protected by Secure Boot, but the
  secure storage and `tee_otadata` can be manipulated. `SECURE_TEE_EXT_FLASH_MEMPROT_SPI1=y`
  closes this: all app flash operations become TEE service calls (ESP-IDF docs: ~+30 % read
  time; our profile enables it).

## 5. Key Manager and the eFuse ECDSA key (the big C5 finding)

- On the C5 the Key Manager deploys the ECDSA key into the ECDSA peripheral
  (`SOC_KEY_MANAGER_ECDSA_KEY_DEPLOY`); "use eFuse key" is a Key Manager setting.
- Under ESP-TEE the Key Manager (and the HUK) stay TEE-owned
  (`HAL_CONFIG_KEY_MGR_TEE_OWNED = SECURE_ENABLE_TEE && !ESP_TEE_BUILD`); the TEE sets
  "use eFuse key" for ECDSA/XTS/HMAC/DS once at start (`esp_tee_secure_sys_cfg.c`).
- **The app cannot use an eFuse ECDSA key next to the TEE** (seen): ESP-IDF's PSA driver
  (`psa_crypto_driver_esp_ecdsa.c`) never gets a valid result and retries forever
  (`do { ecdsa_hal_export_pubkey(); } while (!result)`) → task watchdog.
- Inside the TEE the ECDSA HAL works with the eFuse key (seen): export of the public key and
  signing (TRNG nonce) through `ecdsa_hal_export_pubkey` / `ecdsa_hal_gen_signature` with
  `use_km_key = 0`, `efuse_key_blk = 4`; clocks on: ECDSA, ECC, Key Manager (no reset), MPI
  when `ecdsa_ll_is_mpi_required()` (ECDSA shares MPI's reset domain on the C5). Hardware is
  little-endian (reverse hash in, r/s/x/y out). Bound the retries (we use 8).
- So the eFuse device key is shielded from the app by the TEE: only a TEE service can use it.
  The default APM table leaves the ECDSA register block reachable for the app, but without
  the Key Manager setting it is useless there.

## 6. eFuse access inside the TEE

- **`esp_efuse_find_purpose()` does not return inside the TEE** (seen; step-by-step test:
  stage "find key block" never returned). ESP-IDF's own TEE code uses the eFuse API only for
  the secure storage release mode (`esp_efuse_get_key_purpose`), so this path is not
  exercised in development mode.
- Working alternative: read the purposes from `EFUSE_RD_REPEAT_DATA1_REG` (KEY_PURPOSE_0/1,
  bits 22/27) and `EFUSE_RD_REPEAT_DATA2_REG` (KEY_PURPOSE_2..5, bits 0/5/10/15), 5 bits each;
  block = `EFUSE_BLK_KEY0 + index` (KEY0 = block 4).
- In the app, the eFuse API keeps working next to the TEE (`esp_efuse_find_purpose` in
  `ks_init`, our eFuse report).

## 7. Custom secure services

- A component with a YAML table (`secure_services: - family: …, entries: - id, type:
  custom, function, args`), registered before `project()` via
  `idf_build_set_property(CUSTOM_SECURE_SERVICE_YAML …)`, `CUSTOM_SECURE_SERVICE_COMPONENT_DIR`,
  `CUSTOM_SECURE_SERVICE_COMPONENT` (see `tee_basic`, our `components/panicor_tee`).
  Ids above the default table (ESP-IDF 6.1 C5 uses up to 197; ours 210/211).
- The component's CMakeLists branches on `ESP_TEE_BUILD`: TEE sources (functions named
  `_ss_<function>`) vs. app wrappers. The generated `secure_service_num.h` defines
  `SS_<FUNCTION>`; argc of `esp_tee_service_call` = arguments + 1.
- Inside a service: check every app pointer with `esp_tee_buf_in_ree(p, len)` (TEE header
  `esp_tee_memory_utils.h`, `PRIV_REQUIRES main` = the TEE's main component) and copy inputs
  into TEE memory before checking and using them (the app may change them meanwhile).
- TEE code from custom components is placed in flash (IROM); TEE logging (`ESP_LOGx`) reaches
  the console from inside services (seen) — **and the USB-Serial-JTAG port**: TEE log lines
  land in whatever protocol runs over USB (our host saw "bad link magic 0x4520" = "E "). The
  app's own console can be confined to a UART, the TEE's cannot: `SECURE_TEE_DEBUG_MODE=n`
  (log level 0) for any build that talks over USB.
- `esp_tee_service_call`: takes an app-side FreeRTOS mutex when the scheduler runs and the
  caller can yield; otherwise (ISR, critical section, scheduler suspended) it enters the TEE
  directly. `esp_tee_service_call_with_noniram_intr_disabled`: no mutex, but scheduler and
  non-IRAM interrupts off (ESP-IDF's secure storage and OTA wrappers use it).

## 8. Secure storage (EK)

- Keys by string id (`esp_tee_sec_storage_gen_key`, `_get_pubkey` returns big-endian X||Y,
  `_ecdsa_sign`, `_clear_key`); `gen_key` refuses an existing id ("Key ID already exists"),
  so rotate with clear + gen. Signing runs in software in the TEE (PSA with the raw key).
- Flag `SEC_STORAGE_FLAG_TEE_ONLY`: the app cannot use the key at all. Our EK must be usable
  by TLS from the app, so it is not TEE-only; the app still never sees its private part.
- mbedTLS in the app signs with a TEE key through an opaque PSA key
  (`esp_ecdsa_opaque_key_t{.curve, .tee_key_id}`, lifetime
  `PSA_KEY_LIFETIME_ESP_ECDSA_VOLATILE`, `mbedtls_pk_wrap_psa`).
- Development mode: storage key built into the TEE image (insecure, logged as such). Release
  mode: AES keys derived via HMAC from an eFuse key with purpose `HMAC_UP`
  (`SECURE_TEE_SEC_STG_EFUSE_HMAC_KEY_ID`), which must be burnt before the first secure boot
  (RD_DIS is write-protected by it) — on our release boards in the key stage of `prepare`
  (KEY1, `sdkconfig.defaults.keystage` / `.tee-release`).
- Release mode without that key: `esp_tee_sec_storage_init` fails and the TEE **aborts at
  boot** (`esp_tee_init.c`), so the key must exist before such a TEE first starts. ESP-TEE
  does not burn it. Its APM closes the read registers of exactly that key block to the app
  (`LP_APM_EFUSE_REG_START/END` from the key ID), so even a key that is not read-protected
  (a board whose RD_DIS is already locked) stays TEE-only for software; JTAG and physical
  readout are the remaining paths there.
- `esp_efuse_write_key` read-protects HMAC_UP keys and write-protects their purpose.
- Switching a board between development and release storage loses what the storage holds
  (other encryption keys): erase `secure_storage` (full reflash) and re-enrol.
- Our certify policy (`panicor_tee`): IK signs only a TBSCertificate (P-256 key,
  ecdsa-with-SHA256; minimal DER walk `pc_tbs.c`, host-tested) whose subject key is IK
  itself or the TEE's current EK. A compromised app can neither get arbitrary IK signatures
  nor an IK certificate for a key it knows.

## 9. Interrupts: the livelock and its fix (solved 2026-12-04)

**Mechanism (seen and explained):**
- ESP-IDF "disables" an interrupt by routing its source to `ETS_INVALID_INUM` (CPU line 6)
  instead of clearing the source. Without the TEE that line is dead.
- Under ESP-TEE every app interrupt pending during a secure service arrives in the TEE's
  pass-through handler (`TEE_PASS_INUM` 30, `esp_tee_vectors_clic.S` `_tee_ns_intr_handler`),
  which hands the lowest *pending* CPU line to the app **without checking whether the line
  is enabled**. Line 6 is handed over too; the app has no handler, nothing clears the
  source, the same line is handed over again: a livelock. The service never runs on
  (counted on the chip: line 6 = mcause 22, 1,011,318 times in 5 s; tick line 5003).
- Trigger in panicor: `spi_hal_init` (ESP-IDF) **deliberately sets the SPI transfer-done
  interrupt** at bus initialisation ("won't fire yet because we initialized the SPI interrupt
  as disabled"). From `spi_bus_initialize` on, GPSPI2 is asserted on line 6, and every TEE
  call that takes long enough to see an interrupt hangs: our ECDSA service (~20 ms) and,
  with `SECURE_TEE_EXT_FLASH_MEMPROT_SPI1`, plain NVS flash reads.
- This explains every earlier observation: calls work before the sensor starts; "without
  its GPIO interrupt" only changed timing; level-triggered GPIO, IRAM dispatcher, the
  mutex/noniram call variants did not matter; PC at `_u2m_switch` (the return address the TEE
  gives handed-over interrupts); the TEE service's first log line never appears.

**Fix in panicor** (`components/bno08x/src/bno08x.c`): the sensor uses polling transfers
only, so after `spi_bus_add_device` the SPI peripheral's transfer-done interrupt enable is
cleared and the flag reset (`spi_ll_disable_int`, `spi_ll_clear_int_stat`); polling reads the
raw flag. Verified: enrolment through the TEE, TLS sessions, 30 s dry-run armed with the sensor
at 100 Hz and challenges every 5 s (round trip 39 ms), clean disarm.

**General rule under ESP-TEE:** no interrupt source may stay asserted while "disabled" by
routing (any driver that relies on that pattern livelocks TEE calls). Check new drivers.

**Upstream report (to file):** `_tee_ns_intr_handler` should skip lines that are not enabled
in the CLIC (at least `ETS_INVALID_INUM`); reproducer: allocate any interrupt with
`ESP_INTR_FLAG_INTRDISABLED`, assert its source, call a 20 ms custom service → never returns.
Also seen: `fd73878204` makes nested interrupt-management calls from an app ISR during a
service return -1 silently (e.g. `esp_intr_disable` from the SPI ISR); and
`panic_prepare_frame_from_ctx` reads M-mode CSRs from U-mode (task-watchdog register dump
faults with "Illegal instruction").

**Debug tools that worked:** a `--wrap=_global_interrupt_handler` counter per CPU line printed
from `esp_task_wdt_isr_user_handler` (task watchdog set to not panic), and
`--wrap=esp_intr_alloc{,_intrstatus}` logging source → line. `esp_intr_dump()` must not be
used under the TEE (reads TEE-owned registers, the chip resets). A board in a restart loop
is caught into ROM download mode with `firmware/tools/catch-download.py /dev/ttyACM0`, then
flashed with `esptool --before no-reset`.

## 9b. Flash-resident interrupt handlers crash during flash writes (open, 2026-12-04)

- Seen: after COMMIT (the firmware writes NVS) "Guru Meditation Error … Illegal instruction"
  at the first instruction of `usb_serial_jtag_isr_handler_default` (flash), Origin U-mode,
  then a TEE reset (`RTC_WDT_SYS`); reproducible in 3 of 3 rotation rounds with USB traffic.
- Mechanism: during a flash write the cache is off and ESP-IDF masks every interrupt whose
  handler lies in flash (`esp_intr_noniram_disable`). The TEE's handover
  (`_tee_ns_intr_handler`, `esp_tee_vectors_clic.S`) takes the lowest set bit of
  `INTMTX_SEC_STATUS_REG` and never checks the CLIC enable bit, priority or threshold: the
  masked USB interrupt is handed to the app, its handler is fetched from flash with the cache
  off → garbage → illegal instruction. The same defect as section 9 (disabled lines are
  handed over).
- Flash-resident handlers in panicor (allocation log, flags without `ESP_INTR_FLAG_IRAM`):
  USB-Serial-JTAG (ESP-IDF driver, hard-coded flags 0, carries the panicor link), GPIO (sensor
  INT), TG0 watchdog. Rule under ESP-TEE until Espressif fixes the handover: **every
  interrupt handler must be IRAM-safe**, or flash writes can crash the app.
- A proper fix belongs into the TEE (filter the handover by the CLIC enable/threshold, and
  keep the level-triggered pass-through interrupt from re-firing for filtered lines).
- **WORKAROUND in panicor (replace when fixed upstream, docs/research/espressif-issues.md):**
  `firmware/main/usj.c` — own USB-Serial-JTAG transport with an IRAM handler and DRAM rings
  (ESP-IDF's stream buffers are not IRAM-safe either: `xStreamBufferSendFromISR` calls
  `xStreamBufferSpacesAvailable`, which lies in flash — seen as the next crash); with real
  flow control (the hardware NAKs the host when the receive ring is full). The sensor's GPIO
  interrupt dispatcher in IRAM (`ESP_INTR_FLAG_IRAM`). Verified 2026-12-04: 3 epoch
  rotations without a crash (3 of 3 crashed before), a 462 KB firmware update over the link,
  35 s dry-run armed. Remaining flash-resident handlers: TG0 watchdog (only on a watchdog
  timeout), MSPI error interrupt (`MSPI_ISR_FLAGS`, ESP-IDF).

## 9c. Brownout under the TEE (solved 2026-12-04)

- The TEE owns the brownout detector: the app's `esp_brownout_init` is skipped
  (`esp_system/startup_funcs.c`), the TEE configures it (`esp_tee/.../common/brownout.c`)
  with the app's `CONFIG_ESP_BROWNOUT_DET_LVL`. Interrupt mode is forced by
  `SPI_FLASH_BROWNOUT_RESET_XMC` (the C5HF4's embedded flash is XMC); the TEE's handler
  resets the chip but **skips the XMC flash reset** ("TODO" in ESP-IDF) that the app-side
  handler sends to stop a running erase/program.
- **WORKAROUND in panicor** (replace when ESP-IDF implements the TODO): `panicor_tee`
  replaces the TEE's handler (`esp_tee_intr_register` on `ETS_LP_RTC_TIMER_INTR_SOURCE`, one
  handler per source) with its own IRAM handler: `bootloader_flash_reset_chip()`, reset
  reason hint `ESP_RST_BROWNOUT` (RTC_RESET_CAUSE_REG, layout of esp_system's
  reset_reason.c), `esp_rom_software_reset_system()`. Installed by service
  `panicor_tee_init`, which the app calls first in `app_main`.
- Tested (self-test, `CONFIG_PANICOR_TEE_SELFTEST`, now in `components/panicor_tee/Kconfig`
  because the TEE build only reads its own components' Kconfig files): the handler resets
  (`RTC_SW_HPSYS`), the app then reports reset reason 9 (brownout, also in the host log), the
  flash works afterwards. A real undervoltage cannot be produced on the devkit (level 2 =
  3.27 V does not trigger at its 3.3 V supply).
- The app's brownout sleep (C35) cannot run next to the TEE (`PANICOR_BROWNOUT_SLEEP` depends
  on `!SECURE_ENABLE_TEE`); it brought nothing on the C5 anyway (hardware-tests.md).
- Also seen: the first start after writing flash with esptool ends in one `RTC_WDT_SYS` reset
  (before "Starting TEE"); the next start is normal. Not investigated.

## 9d. Attestation (protocol v12, 2026-12-04)

- Token: ESP-TEE JSON {header, eat{auth_challenge, sw_claims{tee, app, bootloader}},
  public_key{compressed}, sign{r, s}}; the signature covers SHA-256 of the raw texts of
  `header`, `eat` and `public_key` as embedded (`esp_attestation.c`); `calc_digest` = SHA-256
  over the image up to its appended hash (= that appended hash when `digest_validated`).
  ESP-IDF 6.1's TEE version string: `1.1.0~v6.1.1`. Key `tee_att_key0`: TEE-only, created on
  first use, persistent.
- Nothing ties ESP-TEE's attestation key to a device: panicor's TEE certifies it with the
  eFuse device key (`panicor attestation <id16>`), and binds every certified key to its own
  name (every CommonName must start with the key's prefix): otherwise a compromised app could
  get the epoch key — which it may sign with — certified as "attestation" and sign fake
  tokens (found while designing; refused on the chip by the self-test).
- **TEE services that touch the TEE's flash** (secure storage writes/reads, the token's image
  hashing) must be called with `esp_tee_service_call_with_noniram_intr_disabled`: with the
  normal call a task switched in during the TEE's flash access runs flash code with the cache
  off (seen: the sensor task, "Illegal instruction" in `xQueueSemaphoreTake`). That variant
  bypasses the app-side mutex; the TEE rejects a re-entrant call with -1 (retried).
- Token generation takes long with the scheduler suspended: the sensor task missed its 200 ms
  timeout (SENSOR_FAULT) when the token was produced after CONFIG; the attestation therefore
  runs before CONFIG, while the sensor is off.
- ESP-TEE's secure storage logs "Key ID already exists" (an error line) every time the
  attestation key is looked up — invisible with TEE logging off (as required anyway).
- Verified on the devkit: certificate issued on first use, digests pinned at the first
  arming, checked at the next ones; a wrong expected app digest refuses arming.

## 9e. TEE updates over the link (PLAN.md C46 step 4, verified 2026-12-04)

- API (REE, `tee_ota_ops`, noniram service calls): `esp_tee_ota_begin()` erases the passive
  `tee_N` slot, `esp_tee_ota_write(rel_offset, data, size)`, `esp_tee_ota_end()` verifies the
  image (`esp_image_verify`: format, hash, with Secure Boot the signature), marks it NEW and
  calls `esp_tee_system_reset()` (no return on success). The component must be in
  `EXTRA_COMPONENT_DIRS` and `COMPONENTS` like `tee_sec_storage`.
- **Write alignment:** the TEE writes with `bootloader_flash_write`; with flash encryption
  address and size must be **32-byte aligned** and the source 4-byte aligned, otherwise
  `ESP_ERR_FLASH_OP_FAIL` (the reason is logged only by the TEE, invisible with TEE logging
  off). 240-byte chunks fail; panicor collects 1 KB blocks in an aligned buffer and pads the
  last one with 0xFF.
- Erasing the 256 KB slot is reported after ~18 ms (measured around the call). The erase works
  (a correctly signed image written over a previous, refused one in the same slot verifies), so
  the timing remains unexplained.
- The restart by ESP-TEE shows as `rst:0x10 (RTC_WDT_SYS)`; the app sees no brownout or
  panic. A refused image: `ESP_ERR_IMAGE_INVALID` returned to the app, the old TEE stays.
- Boot states: NEW → PENDING_VERIFY at the first boot, valid once the REE starts, else
  INVALID and the other slot boots. Not provoked on hardware.
- No TEE anti-rollback in v6.1 (master 35950be70c adds it). The TEE's `esp_app_desc` is its
  own; `secure_version` = `CONFIG_BOOTLOADER_APP_SECURE_VERSION` of the app's config, version
  string `ESP_TEE_VERSION_STR` ("1.1.0~v6.1.1", the same for every build). panicor's service
  215 returns it; a TEE without that service returns -1 for an ID above its table (the
  dispatcher checks `id >= MAX_SECURE_SERVICES_ID`; IDs inside the table without a service
  assert).
- Order: update the app first (it must work with the running TEE), then the TEE. App and TEE
  share the secure service table; new services only append IDs.
- Measured: 200 KB transfer 1.9 s, switch and boot into the new TEE ~1 s; the host's
  attestation then reports the new `calc_digest`.

## 9f. Release storage, the locked devkit and bootloader writes (2026-12-04)

- Second devkit: KEY3 = HMAC_UP burnt by espefuse (RD_DIS already locked: not
  read-protected; readable by espefuse until secure download mode closed that), TEE built
  with `SECURE_TEE_SEC_STG_EFUSE_HMAC_KEY_ID=3` in release mode: the TEE starts, secure
  storage, EK rotation, attestation key and a TEE update all work.
- The app (REE) can still burn BLOCK0 eFuses under ESP-TEE: fast wake off, DIS_USB_JTAG,
  DIS_PAD_JTAG, ENABLE_SECURITY_DOWNLOAD all ESP_OK from `secfuse.c`.
- **The TEE refuses app writes to the bootloader region** (0x2000 up to the partition table)
  and the partition table, whatever the app's own dangerous-write setting, unless
  `CONFIG_SPI_FLASH_DANGEROUS_WRITE_ALLOWED` (which would open it for good). The recovery
  bootloader slot (0x3F0000) is not protected. panicor's bootloader update therefore wrote
  the recovery copy and failed at the primary ("copy to PrimaryBTLDR failed"); the primary
  stayed intact. Solved by panicor's service 216 (PLAN.md C46 6b): the app writes the
  recovery slot, the TEE verifies that copy (`esp_image_verify` treats the eFuse recovery
  address as a bootloader and checks its Secure Boot v2 signature in the TEE build too) and
  copies it over the primary (`bootloader_flash_erase_range/write` are allowed inside the TEE;
  with flash encryption: decrypted read, encrypted write, since the tweak depends on the
  address). Anti-rollback bits read from `EFUSE.rd_repeat_data0`.
- ESP-IDF's size check lists `tee_0/1` as "app partitions too small" for panicor.bin: harmless
  (the app goes into `ota_N`).

## 10. Security assessment for panicor

- Gains: device key (IK) usable only through our TEE service with a certify-only policy;
  epoch key (EK) generated and kept in the TEE; with SPI1 protection the app cannot touch TEE
  flash; attestation possible.
- Unchanged: physical attacks (glitching, eFuse read-out); the TEE is as trusted as its
  code (Secure Boot signed, same key).
- Costs: ~256 KB flash per TEE slot, ~36 KB TEE RAM (with our service), slower start,
  flash operations via the TEE, a second image to build, sign and update.
- Limits: attestation PSA certification reference is a placeholder for the C5; TEE 1.1.x is
  young — the eFuse API and the interrupt behaviour above were found the hard way.
