# PLAN

## Goal

Implement the complete panicor solution described in `CONCEPT.md`:

- an orderable PCB (KiCad project plus fabrication outputs) for the USB-A dongle,
- a concrete bill of materials (ESP32-H2, BNO085, power, USB, ESD; smallest practical
  package),
- ESP-IDF firmware (C, no Arduino),
- the Rust host daemon and provisioning tool,
- documentation of how the BNO085 is wired and configured (interface, pins, reports).

## Architecture

```mermaid
flowchart LR
  subgraph Dongle["USB-A dongle"]
    IMU["BNO085<br/>(SPI)"] --> MCU["ESP32-H2<br/>Secure Boot, flash enc.<br/>P-256 key in eFuse (ECDSA)"]
  end
  MCU -- "USB-Serial-JTAG<br/>TLS 1.3, X25519, mutual auth" --> D["panicord (Rust)<br/>root, mlockall"]
  D -- "threshold / timeout /<br/>auth failure" --> T["trigger:<br/>dm-crypt key wipe<br/>→ reboot(POWER_OFF)"]
  P["panicor-provision"] -. "CA, certs, pinning" .-> MCU
  P -. "config" .-> D
```

## Current task: ESP32-H2 with an eFuse ECDSA key replaces ESP32-S3 + ATECC608B; X25519-only key exchange

### Goal

- Remove the ATECC608B and move the dongle to the **ESP32-H2**.
- The device identity becomes a **P-256 key in the H2's ECDSA peripheral**: it lives in an
  eFuse key block, read-protected, generated on the chip, and only this die can use it.
- The die only boots signed firmware.
- **All keys stay P-256** (CA, host, device). The host keeps ring as its only crypto
  library, and P-256 is mandatory in every TPM 2.0, so the host key can move there later.
- TLS 1.3 key exchange becomes **X25519 only**.
- The USB link moves from TinyUSB (S3 USB-OTG) to the H2's fixed-function
  **USB-Serial-JTAG** (CDC-ACM).

Why:
- With Trust&Go, the ATECC608B signs for any MCU. A clone with a genuine identity only needs
  the SOIC-8 desoldered and moved to a dummy board.
- The S3 alternative (DS peripheral) is RSA-only.
- The H2 binds a P-256 key to the Secure Boot–protected die, and the protocol keeps its key
  format.

Design goal (whole device): **smallest practical package**. The PCB uses either the
ESP32-H2-MINI-1 module or the bare ESP32-H2FH4S (QFN, flash in the package). The choice is
made after C0.

```mermaid
flowchart LR
  subgraph Dongle["USB-A dongle"]
    IMU["BNO085<br/>(SPI)"] --> MCU["ESP32-H2<br/>Secure Boot v2, flash enc.<br/>ECDSA peripheral:<br/>P-256 device key in eFuse"]
  end
  MCU -- "USB-Serial-JTAG (CDC-ACM)<br/>TLS 1.3, X25519<br/>ecdsa_secp256r1_sha256 both ways" --> D["panicord (Rust, ring)<br/>P-256 host key<br/>(file, later TPM)"]
```

### Development setup and test strategy

- **Development hardware** (ordered 2026-11-25):
  - Ulegqin ESP32-H2 board with the ESP32-H2FH4S;
  - Ulegqin BNO085 breakout, wired over SPI (PS0/PS1 strapped for SPI);
  - also available: an ESP32-C6 board. It has no ECDSA peripheral, but it can test
    everything else on the same driver stack: USB-Serial-JTAG, the BNO085 over SPI, and TLS
    with the software key. No ESP32-C5 is available.
- **Board pinouts are unverified.** Both boards are third-party, and their pinouts are
  checked when they arrive (silkscreen, photo, or vendor pinout). `board.h` avoids the H2
  strapping pins (GPIO2, 3, 8, 9, 25), the USB pins (GPIO26/27) and the in-package flash pins
  (VERIFY against the H2 datasheet). The BNO085 breakout must expose the SPI pins (MOSI
  usually shares a pad with the address pin, MISO with SDA, SCK with SCL), plus CS, INT, RST
  and PS0/WAKE.
- **No QEMU.** Espressif's QEMU covers only ESP32, S3 and C3.
- Tests by layer:
  - linux target (`firmware/test/linux-device`): software P-256 key; link, session and
    provisioning against the real host tools.
  - devkit: ECDSA peripheral, eFuse burn, USB-Serial-JTAG, sensor.
- **Reusing a devkit after the burn.**
  - The eFuse key block keeps the key. `GENKEY` on a device that already has a key returns
    that key, like the ATECC's factory key did.
  - The H2 cannot export the public key from the eFuse key. It is computed at generation
    time and stored in NVS.
  - If the flash is erased, the firmware recovers the public key from two hardware signatures
    over known messages, using ECDSA public-key recovery (VERIFY effort in C0). That keeps
    the module usable for later enrolments.
  - Burning the key does not enable Secure Boot or flash encryption, so the module stays
    reflashable.

### Steps

- [x] C-1. Apply the F1 patch (`CLAUDE-SECURITY-20261121-223757/patches/F1.patch`), then run
      `cargo test --workspace` (all pass: panicord lib 10, simulated_device 19, enroll 1,
      proto 6+2, pki 2). `HISTORY.md` entry added.
- [ ] C0. **Go/no-go spike on the H2 devkit.**
  - [x] a. Read the ESP-IDF 5.5 sources (no hardware needed): can a key loaded from the eFuse
        ECDSA key serve as the own key of an mbedTLS TLS 1.3 **server**
        (`CertificateVerify`)? **Yes, according to the source; to be confirmed on the
        devkit.**
    - Call chain:
      1. `ssl_tls13_generic.c:1027` `mbedtls_pk_sign_ext`
      2. `pk_wrap.c:826-831` `ecdsa_sign_wrap`, the branch without PSA
      3. `mbedtls_ecdsa_write_signature`
      4. linker-wrapped by `ecdsa_alt.c:967`, which uses the hardware when `d` carries
         `ECDSA_KEY_MAGIC`.
    - Requirements:
      - `CONFIG_MBEDTLS_HARDWARE_ECDSA_SIGN=y` (adds the `--wrap` flags,
        `components/mbedtls/CMakeLists.txt:323`).
      - `MBEDTLS_USE_PSA_CRYPTO` must **stay undefined**. ESP-IDF's `esp_config.h` does not
        define it. With it, `pk_wrap.c` signs through `psa_sign_hash`, skips the wrap, and
        fails.
      - Build the key with **`esp_ecdsa_set_pk_context`** (`grp_id = SECP256R1`), not just
        `esp_ecdsa_privkey_load_pk_context`. TLS 1.3 matches the signature algorithm to the
        key by its curve (`mbedtls_ssl_tls13_check_sig_alg_cert_key_match`), and only
        `set_pk_context` loads the group.
    - The H2 cannot export the public key (`SOC_ECDSA_SUPPORT_EXPORT_PUBKEY` is absent).
      Signing does not need it; the public key comes from the device certificate.
  - [ ] b. Can the firmware generate the key on the chip? It would draw the scalar from the
        TRNG, compute the public key, burn the key with `ESP_EFUSE_KEY_PURPOSE_ECDSA_KEY`,
        read-protect it, and wipe it from RAM. Also try public-key recovery from signatures.
    - Source reading (`esp_efuse_api_key.c:270-345`):
      - `esp_efuse_write_key(blk, ESP_EFUSE_KEY_PURPOSE_ECDSA_KEY, key, 32)` from firmware
        read-protects the block, sets and write-protects the purpose, and commits in one
        batch.
      - The key must be written **little-endian** (byte-reverse the mbedTLS big-endian
        scalar).
      - **Not into BLOCK9/KEY5**: the H2 quirk rejects ECDSA there. Use
        `esp_efuse_find_unused_key_block` and skip KEY5.
      - On H2 revisions up to v1.2 the write also permanently forces hardware-TRNG `k`, so
        there are no deterministic signatures (no effect on TLS).
      - Compute the public key as Q = d·G in software before the burn, store it in NVS,
        then wipe `d`.
    - Still to do on the devkit: the actual burn and the public-key recovery test.
  - [ ] c. USB-Serial-JTAG as the link:
    - throughput at 50 Hz telemetry;
    - behaviour when the host closes and reopens the port;
    - **check that opening the port toggles neither DTR nor RTS**, which can reset the chip
      or put it into download mode (`serial.rs`).
  - [ ] d. eFuse key-block budget (6): Secure Boot digest (1), XTS-AES-128 flash encryption
        (1), ECDSA key (1).
  - [ ] e. BNO085 over SPI plus a TLS session on the 96 MHz single core: CPU load and
        latency.
  - C0c and C0e can also run on the ESP32-C6 board if the H2 board is late.
  - No-go fallbacks, in order:
    1. **ESP32-C6 + DS (on hand).** The device key is RSA-3072 in the DS peripheral (max 3072
       bits on the C6), encrypted under an eFuse HMAC key. CA and host keys stay P-256, and
       the host stays ring-only. Device signature `rsa_pss_rsae_sha256`, host signature
       `ecdsa_secp256r1_sha256`. `GENKEY` returns a 384-byte modulus. A development host
       HMAC key keeps the board reusable. Risk: RSA-PSS through DS for a TLS 1.3 server.
    2. ESP32-C5 (ECDSA peripheral, 240 MHz, public-key export; not on hand, would need
       ordering).
    3. ESP32-S3 + DS (RSA-3072 device key, see the git history of this file).
- [x] C1. **Protocol** (`docs/protocol.md`, `docs/test-vectors/gen.py`, both codecs,
      simulator). Done 2026-11-26:
  - protocol version 2;
  - TLS group `x25519` only; signature scheme `ecdsa_secp256r1_sha256`, unchanged;
  - `GENKEY` carries a flag byte (bit 0 = burn confirmed). On an irreversible backend without
    a key, an unconfirmed request is answered with the new status `5` (confirmation
    required). A device that has a key returns it and burns nothing;
  - INFO backend `3` = eFuse ECDSA;
  - new vectors `link_prov_req_genkey` and `link_prov_req_genkey_burn`.
  - The transport section (USB-Serial-JTAG) moves to C4, together with the transport change.
- [x] C2. **Host** (`panicor-link`, `panicor-provision`). Done 2026-11-26:
  - `kx_groups` is `[X25519]`; ring stays the only crypto library;
  - `enroll --burn-ecdsa-key`. Without it, `enroll` refuses a blank irreversible-backend
    device before writing anything (`BURN_REFUSED`), and the device enforces the same rule;
  - `Identity.key` is an `Arc<dyn SigningKey>` (`tls::file_signer` for key files).
    Certificate and key go in through `SingleCertAndKey`, with an explicit `keys_match`
    check. A TPM signer can replace the key file later without touching the TLS code.
  - Moved to C0c/C4, because they need the real H2 USB-Serial-JTAG behaviour:
    - `serial.rs` DTR/RTS handling. Linux raises DTR and RTS together on open; check on
      the devkit whether that is harmless;
    - the udev rule matching the serial number.
- [x] C3. **Simulator** (`panicor-sim`): X25519 only, the GENKEY flag, and
      `Store::blank_efuse()`, which emulates the eFuse backend (confirmation needed once,
      key reused afterwards). New tests `efuse_device_needs_burn_confirmation` and
      `efuse_device_enrolls_with_confirmation`.
- [ ] C4. **Firmware**: port to the `esp32h2` target.
  - `board.h`: H2 pin map for the devkit wiring (BNO085 SPI, INT, RST, WAKE, LED).
  - `sdkconfig.defaults` / `.release` for the H2:
    - Secure Boot v2 with ECDSA-P256;
    - flash encryption XTS-AES-128;
    - NVS encryption;
    - USB JTAG disabled, USB serial kept;
    - secure download mode.
  - `usb_link.c` moves from TinyUSB to the `usb_serial_jtag` driver; remove `esp_tinyusb`
    and the VID/PID Kconfig. Update the transport section of `docs/protocol.md`
    (USB-Serial-JTAG `303a:1001`, DTR behaviour), the udev rule (serial number) and
    `serial.rs` if C0c requires it.
  - New `keystore_ecdsa.c` behind `keystore.h`: generate and burn behind the confirmation
    flag, reuse an existing key, keep the public key in NVS (recovery per C0b), and provide
    `ks_tls_key` from the eFuse key.
  - `keystore_sw.c` stays for the linux target and development.
  - Delete `keystore_atecc.c`, `esp-cryptoauthlib` and the ATECC Kconfig and pins.
  - `rng.c`: H2 entropy source with the radio off (VERIFY in the H2 TRM).
- [x] C5. **Interop**: `run-interop.sh` on the linux-device target, 11/11 pass
      (2026-11-26, protocol v2, X25519 only, GENKEY flag). Run again after C4's transport
      change.
- [ ] C6. **Hardware**, after C0 says go:
  - SoC footprint: ESP32-H2-MINI-1 or bare ESP32-H2FH4S. The bare chip needs a 32 MHz
    crystal and RF pin handling (VERIFY); its QFN needs hot air, like the BNO085.
  - Remove U5 (ATECC608B) with its pull-ups and decoupling.
  - New pin map, keeping `board.h` in sync; regenerate `design.py` / `gen_*`, footprints,
    `fab.sh`; update `BOM.md` and `hardware/README.md`.
  - Shrink the outline per the size goal.
- [x] C7. **Docs** (2026-11-26):
  - `CONCEPT.md` §2/§3/§4/§7/§10/§11;
  - `docs/hardening.md`: H2 threat table, eFuse key-block budget (Secure Boot digest in KEY5,
    which cannot hold XTS-AES or ECDSA keys), planned release config, procedure including the
    enrolment burn;
  - `docs/sensor-wiring.md`: H2 devkit section with the GPIO constraints;
  - `README.md`: diagram and migration note; the goal and architecture of this file, plus
    notes on the old steps 13–23;
  - `HISTORY.md` entry.
  - Still to fill in later: the H2 GPIO numbers (C4, after the pinout check), the
    release-config VERIFY items (C4), and the board docs (`hardware/README.md`, `BOM.md`,
    C6).
- [ ] C8. **Tests**:
  - `cargo test --workspace`;
  - `make -C firmware/components/panicor_core/test`;
  - `run-interop.sh`;
  - devkit smoke test: enrol, arm in dry run, move it, unplug it.

### Breaking changes

- Devices enrolled so far no longer work: re-run `enroll`. The CA and host keys can stay;
  developer mode, so there is no compatibility layer.
- ESP32-S3 firmware target, TinyUSB and the ATECC608B are dropped. The S3 devkit wiring
  becomes obsolete.
- The udev rule changes (USB-Serial-JTAG identity instead of a custom VID/PID).
- The unrouted S3 PCB layout is redone for the H2.

### Decisions (2026-11-25)

1. Irreversible key burn only with an explicit enrolment flag (`enroll --burn-ecdsa-key`).
2. All keys P-256; the host stays ring-only, and the host key can move to a TPM later.
3. SoC: ESP32-H2 (ECDSA peripheral). Development hardware: Ulegqin ESP32-H2 board
   (ESP32-H2FH4S) and Ulegqin BNO085 breakout; an ESP32-C6 board is also available for the
   tests that do not need ECDSA.
4. F1 is applied before this change (C-1).
5. **Design goal for the whole device: smallest practical package** (MINI module or bare
   chip with flash in the package rather than WROOM-size modules). This applies to the SoC
   choice and the PCB outline.

### Open questions

1. **Board pinouts** of the Ulegqin H2 board and BNO085 breakout: check them when the
   boards arrive. The `board.h` pin map is provisional until then.
2. **PCB SoC package** (MINI-1 module or bare ESP32-H2FH4S): decided after C0. The bare chip
   is smallest but adds a crystal and RF handling.

## Steps

### Repository and tooling
- [x] 1. `git init`, `.gitignore` (keys, certs, local config, build outputs), `README.md`.
- [x] 2. Toolchains: rustup (user-level), ESP-IDF v5.x in `~/esp` (user-level), KiCad 9
      (`pacman`, needs the user's sudo).

### Shared protocol
- [x] 3. `docs/protocol.md`: frame format, message types, config exchange, timeouts.
- [x] 4. Rust crate `panicor-proto`: frame encode/decode with strict validation, unit tests.
      Matching C module in the firmware, shared test vectors so both sides are checked
      against the same bytes.

### Host software (Rust workspace in `host/`)
- [x] 5. Transport: serial (CDC-ACM) device opened raw, `Read + Write` adapter.
- [x] 6. TLS client with rustls, CA and device-fingerprint pinning, client cert.
- [x] 7. State machine `ARMING → ARMED → TRIGGERED`, heartbeat timeout, sequence check,
      config push and acknowledgement.
- [x] 8. Trigger action: pre-opened handles, dm-crypt key wipe stage, watchdog thread,
      `reboot(LINUX_REBOOT_CMD_POWER_OFF)` with sysrq fallback; dry-run is the default.
- [x] 9. Startup checks and warnings: memory encryption, `init_on_free`, suspend; optional
      logind inhibitor (`inhibit_suspend`).
- [x] 10. Config file (TOML) with a committed template and a gitignored local file; systemd
      unit.
- [x] 11. `panicor-provision`: create CA and host cert, provision the device over USB, write
      pinned fingerprints.
- [x] 12. Device simulator (software key, pseudo-terminal) for integration tests: handshake,
      timeout, sequence gap, replay, wrong device, threshold trigger — all in dry-run.

### Firmware (ESP-IDF project in `firmware/`)

Steps 13–19 were done for the ESP32-S3. The ESP32-H2 port is the current task, step C4.
- [x] 13. Board header with all pin assignments (shared between devkit wiring and PCB).
- [x] 14. BNO085 driver over SPI (SHTP protocol): reset, product ID, enable rotation vector,
      calibrated gyro and linear acceleration reports, interrupt-driven reads.
- [x] 15. Detection: baseline on arming, thresholds and debounce from `CONFIG`.
- [x] 16. USB CDC with TinyUSB, mbedTLS server over custom BIO.
- [x] 17. Key-store interface with backends: software (dev), ATECC608B (`esp-cryptoauthlib`).
      The DS peripheral was dropped: on the ESP32-S3 it supports RSA only, the protocol uses
      ECDSA P-256.
- [x] 18. Provisioning commands (only while unlocked): generate key, return public key/CSR,
      store device cert and pinned host fingerprint.
- [x] 19. Release configuration for Secure Boot v2, flash encryption and interface lockdown,
      documented in `docs/hardening.md`. Not executed; eFuse steps only with explicit
      confirmation.

### Hardware (KiCad project in `hardware/`)

Steps 20–23 were done for the ESP32-S3 board. The ESP32-H2 board is the current task, step C6.
- [x] 20. Part selection with exact part numbers, verified against datasheets, in
      `hardware/BOM.md` (with supplier part numbers).
- [x] 21. Schematic: USB-A plug, ESD, LDO, ESP32-S3-WROOM-1(U), BNO085 in SPI mode,
      ATECC608B, status LED, boot/reset/strapping test pads, tamper input pads.
- [ ] 22. Layout: USB-stick outline, 2-layer (4-layer if needed for the BNO085), ERC/DRC
      clean with `kicad-cli`. Done: generated placement, outline, GND pours, antenna keep-out,
      DRC 0 violations, schematic parity 0 issues. **Open: routing** (Freerouting via
      `hardware/gen/route.sh` needs the user's go-ahead, or interactive routing in KiCad).
- [ ] 23. Fabrication outputs: Gerbers, drill, BOM, pick-and-place, assembly drawing, in the
      format of the chosen manufacturer. Done: `hardware/gen/fab.sh` (JLCPCB settings); it
      only zips Gerbers once DRC is clean, i.e. after routing.
- [x] 24. `docs/sensor-wiring.md`: how the BNO085 is bound (SPI mode strapping via PS0/PS1,
      pins, interrupt, reset, wake, crystal, decoupling, mounting orientation and axis
      mapping) — also for the devkit + breakout setup.

### Testing
- [x] 25. `cargo test` for protocol, state machine, trigger sequencing (with a mocked
      power-off), and the simulator-based integration tests.
- [x] 26. Firmware: host-run unit tests for frame codec and detection logic (shared test
      vectors) in `firmware/components/panicor_core/test`. Interop test: the firmware's link,
      session and provisioning code built for the ESP-IDF linux target
      (`firmware/test/linux-device`) against the real `panicor-provision` and `panicord`.
      On-target smoke test with the devkit: pending hardware.
- [ ] 27. End-to-end test procedure with real hardware in dry-run, documented.

## Open questions

Answered (2026-11-15):

- Toolchains: rustup and ESP-IDF installed user-level by Claude; KiCad installed by the user
  (`sudo pacman -S kicad`).
- PCB: JLCPCB, bare board plus stencil; the user hand-assembles everything, including the
  BNO085 with hot air or a hotplate. Design for JLC 2-layer/4-layer standard capabilities.
- Testing: simulator-based integration tests and host-run firmware unit tests as in steps
  25–27.
- Host language: Rust confirmed.
