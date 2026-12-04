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
  (RD_DIS is write-protected by it) — on our release boards in the key stage of `prepare`.
- Our certify policy (`panicor_tee`): IK signs only a TBSCertificate (P-256 key,
  ecdsa-with-SHA256; minimal DER walk `pc_tbs.c`, host-tested) whose subject key is IK
  itself or the TEE's current EK. A compromised app can neither get arbitrary IK signatures
  nor an IK certificate for a key it knows.

## 9. Interrupts and hangs (open, being debugged)

- Seen: TEE calls work at start-up; once the BNO085 sensor driver runs, longer TEE calls
  (ECDSA export ~20 ms, and with SPI1 protection even NVS flash reads) hang inside the TEE
  ("task_wdt: CPU 0: link/main" in `_u2m_switch`), the service is never entered.
- Bisected: sensor off → fine; sensor on without its GPIO interrupt → fine. The trigger is
  the sensor's GPIO interrupt (edge interrupt on the BNO085 INT pin; the handler gives a
  semaphore and may wake the sensor task, priority 6) while a TEE call runs. Independent of
  SPI1 protection and of the call variant (`esp_tee_service_call` with its mutex, or
  `…_with_noniram_intr_disabled`, scheduler suspended: both hung), so not a task switch in
  the middle of a TEE call.
- GPIO ISR dispatcher in IRAM (`gpio_install_isr_service(ESP_INTR_FLAG_IRAM)`): one run with
  TEE logging on worked (GENKEY through the TEE), the clean build (TEE logging off) hung again
  at GENKEY. Not a fix; kept (harmless). Open.
- Upstream: the ESP-TEE interrupt fixes on master ("clear the PLIC clear bit again after
  acknowledging an edge interrupt", 01736948b3; "Correctly read the U-mode interrupt level
  from uintstatus.uil", 99b0026357) are already in our release/v6.1 pin (checked with
  `git apply --check -R`); release/v6.1 has nothing newer (2026-12-04). So this is not a
  known, fixed bug.
- Next ideas: the INT line's interrupt as level-triggered, or masked around TEE calls (does
  not cover TLS signing while armed, when the sensor must run); a minimal reproducer (GPIO
  edge interrupt + long TEE service) for an Espressif report.
- Side effects seen while debugging: the task watchdog's register dump itself panics under
  the TEE ("Illegal instruction" in `panic_prepare_frame_from_ctx`); a TEE/REE panic resets
  the RTC domain, so `RTC_NOINIT` variables do not survive it (useless for tracing).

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
