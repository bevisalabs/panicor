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
  - Also on the devkit: does the H2 ECDSA erratum that rules out ECDSA Secure Boot affect TLS
    signing? Check the H2 errata sheet and run many handshakes and self-tests.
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
- [x] C4. **Firmware**: ported to `esp32h2` (2026-11-26). The ESP32-S3 target is dropped;
      `esp32c6` builds as the fallback.
  - `board.h` holds one H2 pin map for the PCB and the devkit:
    - BNO085: SCK GPIO12, MOSI GPIO5, MISO GPIO0, CS GPIO4, INT GPIO10, RST GPIO11,
      WAKE GPIO22, BOOTN GPIO1 (the order matches the BNO085 pads, which makes it routable;
      SPI through the GPIO matrix);
    - LED GPIO13, TAMPER GPIO14;
    - a separate C6 block.
  - `sdkconfig.defaults` targets the H2 with 4 MB flash, the console on UART0 only, and the
    radio off. `sdkconfig.defaults.release` (the H2 release build is confirmed to build)
    sets:
    - **Secure Boot v2 with RSA-3072.** ESP-IDF 5.5 marks ECDSA Secure Boot on the H2 as
      insecure (`SECURE_BOOT_V2_ECDSA_INSECURE`, hardware erratum);
    - XTS-AES-128 flash encryption in release mode;
    - NVS encryption;
    - secure download mode.
  - `usb_link.c` uses the `usb_serial_jtag` driver: an RX task feeds a stream buffer, and a
    hangup means a USB disconnect (no DTR). `esp_tinyusb` and the VID/PID config are gone.
  - New `keystore_ecdsa.c`:
    - generates the key, stores the public key in NVS, then burns the key
      (`esp_efuse_write_key`, never KEY5, little-endian);
    - runs a self-test signature against the stored public key, and recovers the public key
      from two hardware signatures when it is missing or does not match;
    - never replaces an existing key.

    Kconfig selects it by default where `SOC_ECDSA_SUPPORTED`, together with
    `MBEDTLS_HARDWARE_ECDSA_SIGN`.
  - `keystore_sw.c` stays (linux target, `sdkconfig.defaults.swkey`, C6).
  - `keystore_atecc.c`, `esp-cryptoauthlib` and the ATECC Kconfig/pins are deleted.
  - Host:
    - `enroll` prints the udev rule for the device, matching `303a:1001` plus the
      serial number (MAC, `AA:BB:..`);
    - `host/systemd/99-panicor.rules` is the template;
    - `docs/protocol.md` §1 covers USB-Serial-JTAG, the ROM boot output and the missing DTR.
  - Builds: H2 (eFuse key), H2 release, H2 software key and C6 all build without warnings in
    project code. Linux interop passes 12/12, panicor_core 752 checks, and cargo test plus
    clippy are clean.
  - VERIFY on the devkit (C0b/c):
    - the USB serial string format;
    - the DTR/RTS behaviour on open;
    - the eFuse burn and the public-key recovery;
    - the H2 ECDSA erratum: does it affect TLS signing, or only ROM Secure Boot
      verification?
- [x] C5. **Interop**: `run-interop.sh` on the linux-device target, 12/12 pass (2026-11-26,
      protocol v2, X25519 only, GENKEY flag, udev rule output).
- [x] C6. **Hardware**: redone for the ESP32-H2-MINI-1-H4S (2026-11-26).
  - Footprint `ESP32-H2-MINI-1`: KiCad's `ESP32-C6-MINI-1` renamed, after checking it
    against the H2 datasheet v1.6, Figure 11 (identical land pattern and pin numbering).
  - U5 (ATECC608B), C11, R5 and R6 are removed. New part R11: 10 kΩ pull-up on the IO8 strap.
    TP2 "BOOT" is now IO9.
  - Board: **42.4 × 15.2 mm** (was 50.5 × 20). The module antenna is at the tip with the
    keep-out; the BNO085 is next to module pins 12–24; the ESD chip is on the USB edge and
    the LDO on the other edge, both before the plug. Test pads are on the bottom, under the
    middle of the module.
  - **Routed with Freerouting** (approved 2026-11-26): 480 segments, 31 vias. GND is routed
    as tracks (the DSN has no pours) and poured afterwards. A 0.35 mm edge keep-out is in
    place, and SMD pads connect solidly to the pours.
  - ERC clean; the netlist matches `design.py`; DRC 0 violations, 0 unconnected, 0
    footprint/parity errors; `fab/panicor-gerber-jlcpcb.zip` produced.
  - Not done: the human review before fabrication (`hardware/README.md` checklist).
    Possible next size step: the bare ESP32-H2FH4S.
- [x] C7. **Docs** (2026-11-26):
  - `CONCEPT.md` §2/§3/§4/§7/§10/§11;
  - `docs/hardening.md`: H2 threat table, eFuse key-block budget (Secure Boot digest in KEY5,
    which cannot hold XTS-AES or ECDSA keys), planned release config, procedure including the
    enrolment burn;
  - `docs/sensor-wiring.md`: H2 devkit section with the GPIO constraints;
  - `README.md`: diagram and migration note; the goal and architecture of this file, plus
    notes on the old steps 13–23;
  - `HISTORY.md` entry.
  - Filled in with C4/C6 on 2026-11-26: H2 GPIO numbers, the release configuration
    (Secure Boot RSA-3072) and the board docs (`hardware/README.md`, `BOM.md`,
    `research.md` §0).
- [ ] C9. **Bare ESP32-H2FH4S instead of the MINI-1 module** (2 layers, tried 2026-11-26,
      branch `h2-bare-chip`):
  - Done there:
    - QFN32 footprint (KiCad = Espressif pads), 32 MHz crystal with 24 nH and load caps,
      decoupling per the ESP32-H2 reference schematic, ANT open (allowed by the design
      guidelines when the radio is never started), IO9 pull-up;
    - GPIOs re-mapped to the QFN pin order;
    - 37 × 15.2 mm.
  - Result: Freerouting leaves **12 connections open** (mostly GND, plus 3V3, USB, a few
    signals). DRC is otherwise clean. Not ready for fabrication.
  - Generator fixes found on the way (on that branch):
    - KiCad exports every net to the DSN with 0.2/0.2 mm instead of the net classes;
      `gen_pcb.py` now rewrites that to 0.15/0.127;
    - minimum track 0.1 mm (JLCPCB);
    - GND stitching vias.
  - Open decision: keep the MINI-1 board, switch the bare chip to 4 layers, or finish the
    2-layer bare chip by hand in KiCad.
- [ ] C10. **Harden the sensor link against tampering** (module board; review 2026-11-26).
      Threat: someone opens the potted dongle while it is not armed (unpowered or unplugged)
      and inserts something that feeds the ESP32 fake "quiet" BNO085 data. The BNO085 has no
      authentication, so only layout, potting and detection help. Moving the dongle while
      armed already triggers.
  - Findings on the routed module board (`b777ea1`):
    - All copper is on outer layers (2 layers).
    - SCK 3.9 mm and MOSI 3.7 mm run on the top only, with no vias.
    - MISO 9.1 and CS 8.9 mm have 2 vias each and part of their run on the bottom.
    - RST 11.1 mm (2 vias), WAKE 20.5 mm, BOOTN 23.3 mm (3 vias, mostly on the bottom).
    - Every via on these nets is a ready-made probe and injection point.
    - The pull-ups R8 (WAKE), R9 (CS), R10 (RST), R2 (BOOTN) sit on the top with 0402 pads:
      easy places to solder a wire.
    - 8 test pads; TX/RX/EN/TAMPER are not needed in a potted device.
  - Proposed changes:
    - [ ] a. **BNO085 on the bottom side, directly under the module's pins 12–24.** The bus
          becomes vias of about 1.6 mm, hidden between the two packages, with no trace on
          either surface. The board also gets shorter, because the sensor region on the top
          disappears.
    - [ ] b. Drop the BOOTN link to the MCU (pull-up only) and the TAMPER switch input; route
          RST and WAKE from module pins next to their BNO pads (no long runs).
    - [ ] c. Pull-ups: R9 (CS) is replaced by the ESP32's internal pull-up, set at boot
          before the SPI starts. R8/R10/R2 (needed before firmware runs) go under the BNO
          footprint on the bottom.
    - [ ] d. Test pads only IO9, 3V3, GND (not needed in the potted device), and **tented
          vias** (solder mask over every via, JLCPCB option).
    - [ ] e. **Tamper mesh** (active detection):
      - two meandering traces over the BNO and module region on both outer layers, driven
        and read by two freed GPIOs (IO1, IO14); one is a loop, the other is interleaved to
        GND, so both opens and shorts (bridging) are seen;
      - checked at every boot and continuously while running;
      - a break latches a tamper flag in encrypted NVS, so it survives power cycles. The
        device then reports SENSOR_FAULT, so a host triggers while armed and refuses to arm
        otherwise;
      - a repaired mesh does not clear the flag; only a reflash does, which Secure Boot and
        flash encryption prevent.
    - [ ] f. Firmware plausibility checks:
      - the BNO085 product ID and firmware version must match at each reset;
      - real sensor noise must be present (gyro/accel not perfectly constant);
      - the magnetometer magnitude must be in the geomagnetic range (about 25–65 µT).

      These make an emulator harder to build; the host sees the raw samples and can check
      the same.
    - [ ] g. Potting: hard, opaque epoxy (not silicone) over both sides with no voids; ideally
          poured after the mesh check in production test.
    - Optional, h: 4 layers with the bus on an inner layer between GND planes. Not needed if
      (a) hides the bus between the packages.
- [ ] C11. **Module board with the BNO085 on the bottom and a tamper mesh** (branch
      `h2-module-bottom-bno`, 2026-11-26). Implements C10 a, b, d (without tenting) and the
      PCB part of e.
  - [x] BNO085, its crystal and passives on the bottom under the module; LED, LDO, ESD on
        top after the module. Board 31.5 × 15.2 mm (was 42.4).
  - [x] 2 layers tried: 4–6 connections stayed open in 12 Freerouting runs, and a mesh needs
        an inner layer, so **4 layers**: In1 GND plane, In2 tamper mesh (and +3V3 plane
        right of the module).
  - [x] BOOTN link, TAMPER, UART/EN test pads dropped; test pads IO9, GND, 3V3.
        Pin map: MISO IO0, LED IO1, mesh IO13 (drive) / IO14 (read); `board.h` updated.
  - [x] Tamper mesh (`gen_pcb.py` add_mesh, generated after routing): one 0.15 mm line at
        0.3 mm pitch on In2, laid along a spanning tree of the free cells of a 0.6 mm grid,
        both ends at module pins 12/13; the rest of the region on In2 is a GND fill. Routed
        result: 385 mm line, 320 of 437 cells (115 mm²) under the module and the BNO085.
        Every via in the region is a hole in the mesh (51 vias on the board).
        An A + GND pair (open and short detection, `MESH_PAIR = True`) only reached 62 mm².
  - [x] Freerouting: In2 switched off with a rules file (`panicor.rules`, `-dr`); an
        `autoroute_settings` block in the DSN makes it drop the netlist, the "power" layer
        type is ignored, and a wire keep-out also blocks vias.
  - [x] Routed: DRC 0/0, SCK 2.8 mm, MOSI 2.6, INT 2.5, MISO 5.0 mm (1 via each); RST
        24.9 mm and WAKE 20.9 mm (Freerouting detours through the pull-ups, under the mesh).
  - [x] **Firmware mesh check** (C10 e), requested 2026-11-26. Goal: detect a cut or a
        short of the In2 mesh line, at boot and continuously, latch it permanently and make
        the host see it (refuse to arm, trigger while armed).
    1. [x] `panicor_core/pc_mesh.c` (portable, unit-tested): one check = 32 random bits; for
           each bit drive OUT (IO13), set the IN (IO14) pull to the opposite level, settle
           ~5 µs, read IN. Any mismatch = fail. An open line reads the pull, a short to GND
           or 3V3 reads a constant, a pattern from elsewhere does not match the random bits.
           IO is a callback struct, so tests run on the host (`make -C .../test`) with fakes
           for intact, open, short to GND, short to 3V3, stuck pattern.
    2. [x] `main/tamper.c` (ESP32): GPIO setup (OUT push-pull at the weakest drive strength,
           IN input with switchable pull), `tamper_check()`, an esp_timer every 200 ms. A
           failed check is repeated once right away (ESD glitch); two fails latch.
           Compiled only where `board.h` defines the mesh pins (`BOARD_HAS_MESH`; not the C6
           map) and `CONFIG_PANICOR_TAMPER_MESH` is set (default y, forced on in release).
    3. [x] Persistent flag: `store_set_tampered()` / `store_tampered()` in NVS (encrypted in
           release). Never cleared by firmware; only erasing NVS (re-provisioning) clears it.
           Checked at boot before the link starts.
    4. [x] Reporting:
           - session start while tampered: STATUS result 3 `TAMPERED` (new), the sensor is not
             started, so the host cannot arm;
           - during a session: SENSOR_FAULT with new `reasons` bit 7 `tamper` (latched like the
             other faults; the host fires while armed).
    5. [x] Protocol (additive, version stays 2): `docs/protocol.md`, `docs/test-vectors/gen.py`
           (STATUS tampered, TELEMETRY with bit 7), C and Rust codecs, `reason::describe`,
           STATUS text; panicor-sim gets a tamper switch; host test that arming fails on
           TAMPERED; linux-device `sensor_sim.c` gets the same hook; `run-interop.sh`.
    6. [x] Docs: hardening/threat notes, `sensor-wiring.md` (devkit: wire IO13 to IO14 or
           switch the option off), HISTORY.md entry (security feature).
    - Done 2026-11-26: unit tests 788 checks, `cargo test` and clippy clean, interop 14/14
      (new: mesh cut while armed -> trigger, tampered device refuses to arm), firmware builds
      H2, H2 release (option forced on), H2 swkey, C6 (no mesh: no-op). Not yet on hardware.
    - Not done: ADC resistance check (the line is about 2.4 Ω; the ESP32 ADC cannot resolve a
      bypass without an extra current source), monitoring while unpowered (no battery).
  - [x] RST/WAKE: solved by C12.
  - [ ] Tented vias in the fab order; review checklist.
- [x] C12. **No BNO085 reset line, short WAKE, pull-ups at the pads** (branch
      `h2-module-bottom-bno`, decided 2026-11-26: option A). Goal: no separate line that
      switches the real sensor off (NRST held low releases the bus for an emulator), and every
      BNO line short. Breaks: the devkit wiring (RST, WAKE pins) and the firmware can no longer
      hold the sensor in reset; a hung sensor needs re-plugging.
  1. [x] Hardware: BNO NRST on the EN net (ESP32 reset RC R1/C5): pulling it low also resets
         the ESP32. R10 and the IO11 link removed. WAKE moves to IO23 (module pin 30, next to
         BNO pad 6); UART0 RX is no longer the console input. Pull-ups R8 (WAKE), R9 (CS),
         R2 (BOOTN), R3/R4 (ENV) next to their pads; the pull-up row at the board edge goes.
  2. [x] Firmware: `bno08x` without RST: software reset (SHTP channel 1, command 1) at
         session start, sleep (command 3) between sessions; expect reset cause "internal"
         after the software reset (VERIFY on the devkit), log it. `board.h`: RST = NC,
         WAKE = IO23; console UART RX off (Kconfig).
  3. [x] Route again, mesh, lengths; docs (`sensor-wiring.md` devkit tables, README, BOM).
  4. [x] Tests: unit, interop, all firmware builds.
  - Result (2026-11-26): DRC 0/0; SCK 2.6, MOSI 2.9, INT 3.0, MISO 5.2, WAKE 6.7, CS 7.5 mm,
    one via each; crystal pre-routed (XI 4.5, XO 3.8 mm; Y1 rotated 180°, it crossed
    before); mesh 352/437 cells. Open: the reset cause after the command reset and the
    sleep/wake behaviour on the devkit (C0/C8).
- [x] C13. **TODO-SEC.md items 4 and 5** (requested 2026-11-26).
  - Item 4, magnetic threshold (translation without rotation):
    1. [x] Protocol v3 (breaking, version byte 3): CONFIG 32 bytes with `mag_delta_cut` u32
           at offset 28 (0.01 µT, 0 = off, else 1–50 000); STATUS 36 bytes; TELEMETRY 80
           bytes, aligned: 8 state u8, 9 pad, 10 `reasons` u16 (bit 8 = magnetic), 12
           samples u16, 14 pad, 16–31 the four maxima, 32 `mag_delta_max` u32, 36 gyro,
           48 accel, 60 mag, 72 rotation. Docs, test vectors, C and Rust codecs, simulator.
    2. [x] Firmware: enable the uncalibrated magnetic field report (0x0F, constant hard-iron
           offset cancels in the difference; the calibrated one drifts with the BNO's
           dynamic calibration); baseline = mean of the baseline samples; metric =
           |m - baseline| in µT; exceeded for `debounce_samples` -> MOTION, reason magnetic.
           Unit tests in `test_core.c`.
    3. [x] Host config `[detection] mag_delta_cut` (default 1000 = 10 µT), log/CSV column.
           Done 2026-11-26: unit tests 1610 checks, cargo test/clippy clean, interop 14/14,
           firmware H2/C6. VERIFY on the devkit: report 0x0F layout (16 bytes, Q4) and the
           real noise of the field delta.
  - Item 5, daemon dies quietly:
    4. [x] Unit: `OOMScoreAdjust=-1000`, `RuntimeDirectory=panicor` with
           `RuntimeDirectoryPreserve=yes`.
    5. [x] Armed marker `/run/panicor/armed`, written when armed, removed on a clean
           disarm. A start that finds it fires `Reason::DaemonDied` (new trigger reason)
           instead of arming. Test with the simulator (marker present -> triggered, no arm).
    6. [x] Hardware watchdog (`[system] watchdog = "/dev/watchdog0"`, optional): opened when
           armed, timeout set, fed by the monitor thread, magic close on a clean disarm.
           Configured but not openable (e.g. held by systemd's RuntimeWatchdogSec) =
           arming fails. A fake for tests behind a trait.
    7. [x] Docs (`protocol.md`, README/config example, `hardening.md`), HISTORY.md,
           TODO-SEC.md status; all tests, interop, firmware builds.
  - Done 2026-11-26: cargo test (25 simulator tests, 3 new) and clippy clean; interop 16/16
    (new: SIGKILL while armed -> restart triggers). Known flake: in about 1 of 3 interop
    runs the enrolment right after a device restart (step 9) times out after PROV cmd 4;
    reruns pass. Not yet on a real watchdog device.
- [x] C14. **Device identity, trust epoch and verifiable state** (TODO-SEC.md item 1,
      decided 2026-11-26). Goal: a reset of the device is allowed, but it destroys the trust,
      which only an admin can re-establish; the identity stays unique per die; tamper state
      and counters reach the host cryptographically bound to the device.
  - Decisions: epoch key EK (lives from COMMIT to the next reset, private key only in
    encrypted NVS) instead of a random epoch number; **EK is the TLS key**; the identity key
    IK (eFuse) signs only the EK certificate at COMMIT; a boot-count jump **refuses**
    arming; exact reset counter `enrol_count` on the host; one-time eFuse tamper marker
    (BLOCK3). Not done: further delegation (see 9).
  - Certificate chain (X.509, verifiable with standard tools):

    | Certificate | Issued by | When | Profile |
    |---|---|---|---|
    | Project CA | itself | once, offline | CA, pathLen 1 |
    | IK certificate ("device") | project CA | enrolment | CA:TRUE, **pathLen 0**, keyUsage keyCertSign + digitalSignature, nameConstraints permitted DNS `<ik16>.dev.panicor.invalid` (ik16 = first 16 hex of the IK key hash) |
    | EK certificate ("epoch") | IK, **on the device** | every COMMIT | CA:FALSE, keyUsage digitalSignature, EKU serverAuth, SAN `<ik16>.dev.panicor.invalid`, random serial, validity 2026-01-01 to 9999-12-31 (no clock on the device), extension `panicor-birth` (private OID): host-pin hash, CA hash, fw version, BLOCK3 tamper marker |

    The name constraint confines what a single IK can issue to its own name, even if its
    firmware were compromised. The host verifies the chain (webpki: pathLen,
    nameConstraints, EKU) and pins **IK key hash = identity** and **EK key hash = epoch**.
  - Steps:
    1. [x] Enrolment (`panicor-provision`): issue the IK certificate with the profile
           above (the CA gets pathLen 1); the existing CA must be re-created (breaking).
    2. [x] Firmware, COMMIT: generate EK (mbedTLS, software P-256, TRNG); write the EK
           certificate with `mbedtls_x509write_crt`, signed by IK through the hardware
           ECDSA (VERIFY that the pk wrapper signs certificates); store EK private key, EK
           certificate and counters (boot, session, tamper = 0) in NVS before `committed`.
           The eFuse peripheral signs only here: TLS no longer uses it (H2 ECDSA erratum).
    3. [x] Firmware, session: TLS server certificate chain [EK, IK], key EK. Counters:
           `boot_count` += 1 at startup (before the link), `session_count` += 1 after a
           successful handshake, written to NVS before the device sends STATE.
    4. [x] Protocol v4 (breaking):
           - session: STATE (device -> host, the first message after the handshake, before
             CONFIG): boot, session, tamper counters, security eFuses (Secure Boot, flash
             encryption, JTAG, download mode), fw version, BLOCK3 marker. Authenticated
             by the TLS session, whose handshake EK signed;
           - provisioning (no TLS): ATTEST(nonce) -> EK + IK certificates and
             sign_EK("panicor-attest-v1", nonce, STATE body).
           Docs, test vectors, both codecs, simulator.
    5. [x] Host (`panicor-link`, `panicord`): chain verifier (webpki + IK pin + EK pin);
           config `device_identity` (IK hash) and `device_epoch` (EK hash) replace
           `device_fingerprint`; state record `/var/lib/panicor/<ik16>.rec`
           (StateDirectory=panicor: last boot/session/tamper, enrol_count, log). Checks
           before CONFIG, each failure refuses arming with a clear message:
           - EK not the pinned one (new epoch from the same IK): "device was reset since
             enrolment: re-enrol";
           - boot_count > last + 1: "the device was powered up outside this host";
             boot_count < last or session_count != last + 1: "counter rollback or unknown
             session";
           - tamper_count > accepted, or BLOCK3 marker newly set: "tampered".
           The record is updated when STATE is accepted.
    6. [x] Tamper marker: the first tamper event writes BLOCK3 once ("TMPR" + EK hash +
           cause) and write-protects it (`CONFIG_PANICOR_TAMPER_EFUSE_MARKER`: y in
           release, n in dev builds so devkits are not marked by a missing jumper).
    7. [x] Admin tooling: `enroll` refuses a device with the BLOCK3 marker unless
           `--accept-tampered`; it increments enrol_count. `panicor-provision reconfirm`
           (root on the host, no CA key) accepts the current counters after a refused boot
           jump or session gap, logging who/when (USB re-enumeration or a brownout can
           cause +2).
    8. [x] Tests: unit (certificate profile on the linux-device target: mbedTLS-issued
           chain verified by rustls); simulator: reset (new EK), boot jump, session gap,
           tamper, EK certificate outside the name constraint, IK certificate without CA
           flag or with pathLen > 0; interop with re-provisioning. Docs (protocol,
           hardening, README), HISTORY.md, TODO-SEC item 1.
  - Implemented 2026-11-26, with these refinements:
    - the project CA is optional (requested): without it the host has a self-signed
      certificate (`init --no-ca`), the device self-issues its IK certificate, and the host
      verifies with the pinned IK as the trust anchor;
    - STATE travels in STATUS (52 bytes), not in a separate message; enrolment learns EK in a
      first TLS session, so no ATTEST command was needed;
    - the birth extension was dropped: the EK pin already binds the epoch to the host;
    - `panicord` reads the epoch pin from the device record (`/var/lib/panicor/<id16>.rec`),
      the config holds only `device_identity`, so a re-enrolment touches only the record.
    - Tests: cargo test (33 simulator, 6 enrolment tests) and clippy clean, unit 1610 checks,
      interop 19/19 (CA-issued and self-issued IK certificates through mbedTLS), firmware
      H2/release/swkey/C6. Hardware: `docs/hardware-tests.md` section 4.
    9. [ ] Not planned (evaluated 2026-11-26): one more delegation level (IK pathLen 1,
           EK as sub-CA, per-boot key BK only in RAM with boot_count inside its
           certificate). Gains: the boot counter inside the TLS chain, a RAM-only TLS key.
           But whoever can read NVS gets EK and can mint BKs, so the security gain is
           small, while it costs key generation and signing per boot, a longer chain and
           a delegation level nobody uses (least privilege). Can be added later through a
           re-enrolment.
  - Breaks: every enrolled device must be re-enrolled with a new CA; panicord config
    format changes (`device_identity`, `device_epoch`); protocol v4.
- [ ] C15. **More simulation** (requested 2026-11-26).
  1. [x] Linux test device with persistent state: `PANICOR_SIM_FLASH` maps a fixed flash file
         (created by `sim_flash.py`, which can also erase the NVS partition like ROM download
         mode); `PANICOR_SIM_EFUSE_KEY` keeps the identity key in a separate file with eFuse
         semantics (GENKEY needs the burn confirmation, never replaced, survives an NVS
         erase). Interop: power cycle accepted, boot jump refused, reconfirm, NVS erase +
         re-provisioning refused ("reset"), admin re-enrolment, tamper flag across restarts,
         eFuse tamper marker needs `--accept-tampered`. Done 2026-11-26: interop 32/32 (13 new).
  2. [x] BNO085 driver against an emulated sensor: the protocol part of `bno08x.c` moves to a
         portable core (`bno08x_core.c`, transport callbacks); the ESP32 port keeps GPIO,
         SPI and the interrupt. Host unit tests with a fake SHTP hub (virtual time, delayed
         reset, report stream, sleep, WAKE/PS0 strap check): stale power-up messages,
         software reset, reset cause, sleep/wake, hardware reset variant, dead sensor.
         Done 2026-11-26: 26 checks; mutation-checked (without the drain or without restoring
         WAKE the tests fail). The fake also showed why WAKE must stay high while a reset
         is pending: a command sent with WAKE low during the reboot violates the PS0 strap.
- [x] C16. **Host trigger in VMs, watchdog, Debian + Arch** (requested 2026-11-26). Test
      machines: Debian 13 and Arch images with LUKS (outside the repo;
      credentials only in the gitignored `host/vmtest/vm.env`).
  1. [x] `host/vmtest/`: QEMU without libvirt. Every VM runs on a qcow2 overlay over the
         untouched original image plus fresh OVMF variables; `reset` deletes both (clean
         state for every experiment). Serial console and QMP on Unix sockets; `vmctl.py`
         (Python, no dependencies) for console I/O with expect, screenshots and key input.
  2. [x] Serial console in both guests: kernel `console=ttyS0,115200` (LUKS passphrase prompt
         on serial too) and a getty on ttyS0, set up once through the graphical console and
         kept as a prepared overlay ("base") that `reset` returns to.
  3. [x] Watchdog: q35 iTCO watchdog (action reset), `iTCO_wdt` in the guest, panicord
         `system.watchdog = "/dev/watchdog0"`; test: SIGSTOP while armed resets the VM,
         a clean disarm does not.
  4. [x] Dongle: the linux-device firmware on the host, its pty attached to the guest as a
         USB serial device (`/dev/ttyUSB0`, qemu-xhci + usb-serial; a second COM port was
         read as console input by OVMF/GRUB after a reset); enrol and arm from inside the
         guest.
  5. [x] `host/install.sh` for Debian and Arch (binaries, unit, config template, udev rule
         template, record/state dirs, distro checks, `sync` at the end), tested in both VMs.
         Real trigger in the VM: dm-crypt key wipe and power-off, measured.
         Result 2026-11-26 (`vmtest.sh NAME --real`, one VM at a time): Debian 13 and Arch
         11/11 each: install, udev rule /dev/panicor, enrol, check, systemd arming with
         watchdog, motion, watchdog reset 14-15 s after SIGSTOP and re-arming afterwards,
         clean disarm, SIGKILL -> armed-marker trigger, real trigger with power-off
         104-166 ms after the motion. With both VMs at once, one enrolment timed out
         (host load); not investigated further.
- [x] C17. **Crash-safe host state, nonce chain, EK challenge** (decided 2026-11-26: A + C +
      continuous EK challenge; security must not be weakened; power-ups elsewhere must stay
      detectable). Found in C16: the device record was not durable (btrfs: lost on a
      watchdog reset 14 s after arming) and the next arming was refused for good.
  1. [x] A, bounded sync: record written to a temporary file, fsync(file), rename,
         fsync(directory); writes serialised; after STATUS the write waits at most 2 s
         (`store_bounded`, then a warning, the write goes on).
  2. [x] C, nonce chain (protocol v5): after the handshake and before CONFIG the host appends
         a random 128-bit nonce to `pending` in the record and stores it durably. CONFIG
         carries it (48 bytes). The device counts the session when CONFIG arrives and updates
         count, `chain = SHA-256(chain ‖ nonce ‖ boot_count)` and the boot counts of the last
         8 sessions in one NVS blob (zero at COMMIT). STATUS (132 bytes) reports chain and
         recent boots before this session. The host accepts only if an in-order subset of its
         own pending nonces folds its recorded chain into `chain_before`, and along that path
         the boot count rises by at most 1 per session (power-ups elsewhere stay visible
         across lost writes). More than 8 pending: refused until `reconfirm`.
  3. [x] EK challenge: one before ARMED, then every `link.challenge_interval_ms` (default
         5000); RESPONSE = DER ECDSA signature by the epoch key over
         SHA-256("panicor-challenge-v1" ‖ challenge), verified against the EK of the TLS
         session; wrong, unexpected or missing within `link.challenge_timeout_ms` (default
         2000) triggers (reason 13). Firmware signs in its own task (priority 3, below the
         link task) so telemetry keeps flowing.
  4. [x] Docs, vectors, both codecs, simulator, interop, VM tests (with the real udev rule
         /dev/panicor in the guests), HISTORY.md, hardware test items (docs/hardware-tests.md
         1.5 #7-8, 1.6).
         Done: protocol.md v5, vectors, Rust and C codecs, simulator (quirks for
         ignored/foreign-key/stopped answers), record unit tests (lost writes, foreign
         session, power-up across a lost write), 6 new integration tests, interop with
         challenges every 600 ms (mutation-checked: a wrong firmware signature fails arming),
         HISTORY.md. Found on the way: the linux-device pty send treated EINTR (FreeRTOS POSIX
         port signals) as a hangup (flaky interop), fixed.
- [x] C18. **New dm-crypt devices while armed; power-off under disk load** (requested
      2026-11-26, done 2026-11-27 except the real-hardware runs in step 6).
  1. [x] Rescan while armed (`trigger.rescan_ms`, default 1000) into a fixed slot table
         (`wipe.rs`); only covered, no trigger (decided 2026-11-27); once more at the wipe.
  2. [x] Trigger sequence (`trigger.rs`): three threads prepared at arming. Experiments
         changed the first design (sync, then wipe after at most 500 ms): under write load
         that sync delayed the wipe by 1-30 s (the suspend the wipe needs waits for every
         write already sent to the disk), a parallel sync by up to 16 s; wiping at once took
         11-140 ms (median, max 412 ms). Now: wipe at once; sysrq `o` as soon as the wipe is
         done, at the latest `power_off_ms` (800); the power-off system call `retry_ms` (700)
         later; `sync()` after the wipe. `sync_ms > 0` keeps the sync-first variant (bounded).
         sysrq `b` dropped (a reset is no power loss); the hardware watchdog stays the third
         stage (owner 2026-11-27), validated to fire only after both routes.
  3. [x] Power-off routes checked at set-up (`poweroff.rs`, `--check`, arming fails without
         any route); step markers to /dev/kmsg (`DeviceAllow=/dev/kmsg w`).
  4. [x] Demo mode (`trigger.mode = "demo"`): VM test keeps a 64 MB file written right
         before the trigger (protect mode loses it, as expected).
  5. [x] Tests: trigger unit tests (order, early continuation, hanging sync/wipe, demo,
         rescan; mutation-checked), wipe slot tests, VM `vmtest.sh --load`, `--stoptest`,
         `wipe-exp.sh`, `poweroff-exp.sh`. Final run 2026-11-27, Debian 13 and Arch 34/34
         each: wipe done 39-55 ms after the motion under every load, power-off issued
         42-62 ms, kernel "Power down" 73-120 ms; no filesystem errors, record re-arms.
         Clean stop 10x real per distro: no power-off.
         Found: a clean `systemctl stop` triggered in 3 of 10 stops (systemd's SIGTERM to the
         cgroup killed the shutdown query); fixed (`KillMode=mixed`, retry), HISTORY.md.
  6. [ ] Power-off experiments: VMs done (sysrq and syscall equal, 100-300 ms to power loss,
         12/12 each, lockdown does not matter). Real hardware: `host/hwtest/` prepared,
         docs/hardware-tests.md 1.7, to be run by the owner.
  7. [x] Docs (hardening.md, example config, hardware-tests.md), HISTORY.md.
- [x] C19. **What stays in RAM after reboot, power-off and trigger** (requested 2026-11-27):
      measurement only, no behaviour change. `host/vmtest/ramdump-exp.sh`: per scenario read
      the root volume key and load a plaintext marker, then reboot (dump at the next LUKS
      prompt), orderly power-off and panicord's trigger (dump of the stopped VM, QEMU
      `-no-shutdown`); search the dumps for the key halves and the marker. Debian and Arch.
      Limits: no RAM decay and no firmware memory training in QEMU.
      Done 2026-11-27 (results in docs/hardening.md): root key still in RAM at the power cut
      of an orderly power-off (Debian 2/2) and after a reboot (Debian 1/2); Arch: not found
      (1 run each, unexplained); after panicord's trigger never (3/3). Plaintext from the page
      cache survived every scenario, also the reboot. Neither VM has an exitrd.
- [x] C20. **Coordinated reboot and power-off: `panicorctl`** (decided 2026-11-27: variant B,
      root only). Goal: a planned reboot/power-off while armed stops every service (Docker,
      sessions, databases) in systemd's order, writes all data, and ends with the key wipe;
      unannounced shutdowns keep triggering (F1).
  1. [x] `panicorctl reboot|poweroff` (new binary, crate panicord): connects to panicord's
         Unix socket `/run/panicor/ctl` (mode 0600, root), the daemon checks the peer with
         SO_PEERCRED (uid 0) and stores the announcement (kind, expiry 10 s); then
         `systemctl reboot|poweroff -i` (past panicord's own inhibitor). panicord not
         running or not armed: plain `systemctl reboot|poweroff`.
  2. [x] panicord on SIGTERM during a shutdown: with a valid announcement of the same kind
         it stays armed and keeps watching until it is stopped; it is ordered to stop last
         (`DefaultDependencies=no`, `Before=basic.target`, `Conflicts=shutdown.target`,
         `After=local-fs.target`), so motion during the shutdown still triggers at once.
         Without an announcement: trigger as today.
  3. [x] Shutdown hook `/usr/lib/systemd/system-shutdown/panicor` (static part of panicorctl,
         `panicorctl shutdown-hook ACTION`): runs after systemd unmounted everything / made
         root read-only and killed all processes: drop page cache, key wipe of every dm-crypt
         device, UEFI MOR set before a reboot, then the reboot/power-off syscall itself (so
         systemd's final sync cannot hang on the suspended disk). `halt` and `kexec` become a
         power-off. Runs on every systemd shutdown, also unannounced and with panicord down.
  4. [x] Packages (C22) instead of `install.sh` (removed); `--check` reports the hook,
         Ctrl-Alt-Del, `kernel.sysrq` and `init_on_free=1`.
  5. [x] Tests: unit (announcement auth/expiry, peer check with a non-root peer), simulated,
         VM: `panicorctl reboot` and `poweroff` while armed with a Docker container (or a
         plain writer service) running: no trigger, the service was stopped, data written
         right before is intact after the boot, no fsck errors; motion during the shutdown
         triggers; `systemctl reboot` without announcement still triggers;
         `ramdump-exp.sh` scenario "panicorctl reboot": key gone, plaintext gone with
         `init_on_free=1`.
  Results 2026-11-27 (`vmtest.sh NAME --coord`, final build): Debian 13 and Arch 43/43.
  Power cut 1.0-1.1 s after the hook's key wipe. RAM (`ramdump-exp.sh`, PKG=1): with the hook
  the root key is gone after `systemctl reboot` and `poweroff` on both; the plaintext marker is
  gone too only with `init_on_free=1` (0 of ~2000 copies; without it ~2000 remain).
  Found and fixed on the way: logind refuses even root's `systemctl reboot -i` while panicord's
  inhibitor is active (shutdown now through PID 1, `systemctl start reboot.target
  --job-mode=replace-irreversibly`); systemd 262 passes the hook neither argument nor
  variable (read from PID 1's command line); systemd's final sync blocks on the suspended root
  volume and systemd 262 kills leftover processes (the hook powers off / reboots itself after
  1 s); efivarfs is read-only in the hook (MOR set by panicorctl before the shutdown; OVMF has
  no MOR variable, so not testable in the VMs).
- [x] C21. **Catching the other shutdown paths** (decided 2026-11-27: power button and
      Ctrl-Alt-Del go to panicorctl).
  1. [x] While armed panicord holds a logind block inhibitor for `shutdown`, why = "armed:
         use panicorctl reboot|poweroff": a root `systemctl reboot` is refused with that text,
         desktop/login-screen Restart and Shut down are refused. No polkit rule needed: logind
         refuses the user's request through the inhibitor (tested with busctl as user).
  2. [x] Power button: panicord holds the `handle-power-key` inhibitor while armed and reads
         the "Power Button" input device itself (evdev, read-only, found at arming,
         `DeviceAllow=char-input r`); a press runs the `panicorctl poweroff` path. Not armed:
         logind handles it as usual.
  3. [x] Ctrl-Alt-Del: `/etc/systemd/system/ctrl-alt-del.target` points to a unit running
         `panicorctl reboot` (armed or not).
  4. [x] `--check`: `kernel.sysrq` without bit 128 (Alt+SysRq+B is not catchable), the
         Ctrl-Alt-Del redirection, the polkit rule.
  5. [x] Tests: VM: `systemctl reboot` refused with the message, desktop path via `busctl call
         ...login1 Reboot` refused, Ctrl-Alt-Del (QMP send-key) -> coordinated reboot,
         power button (QMP `system_powerdown`) -> coordinated power-off.
  Decided 2026-11-27: Ctrl-Alt-Del while armed = coordinated power-off, not armed = reboot;
  the coordinated shutdown is capped (`system.shutdown_cap_s`, default 120): still running
  after that, panicord triggers (wipe + power-off). systemd's `CtrlAltDelBurstAction` (7 presses
  in 2 s = forced reboot) set to `none`.
- [x] C22. **Install packages for Debian and Arch** (requested 2026-11-27): `.deb` (built
      with ar/tar, no dpkg needed on the build host) and an Arch package (PKGBUILD,
      makepkg), both from the release binaries: `/usr/bin/{panicord,panicor-provision,
      panicorctl}`, the unit, the shutdown hook, the Ctrl-Alt-Del target, the systemd
      system.conf drop-in, `/etc/panicor/panicor.toml.example`, the udev rule template, docs.
      Maintainer scripts: daemon-reload; on removal stop + disable panicord. Removal leaves
      the admin's key material and device records (`/etc/panicor/*.key`, `/var/lib/panicor`)
      and says so; Debian `purge` removes the records but never key files. VM test: clean
      install, the use cases of C20/C21, removal (no package file left, Ctrl-Alt-Del and the
      hook back to default), reinstall.
- [x] C23. **Everything again under kernel lockdown** (requested 2026-11-27): `LOCKDOWN=
      confidentiality` (strictest mode) for `vmtest.sh` (kernel parameter set after the package
      install, reboot, verified in `/sys/kernel/security/lockdown`) and `ramdump-exp.sh`. Runs:
      `--load` (real trigger with sysrq o under write load), `--coord`, RAM with the hook and
      `init_on_free=1` (trigger, hookreboot, hookpoweroff). Debian and Arch.
      Done 2026-11-27, `lockdown=confidentiality` verified active: `--load` 35/35 on both
      (wipe done 37-185 ms, power-off issued 46-267 ms after the motion), `--coord` 44/44 on
      both (power cut 1.1 s after the hook), RAM: root key gone after trigger, hook reboot and
      hook power-off; plaintext gone after the hook shutdowns (init_on_free=1), still in RAM
      after the trigger (it powers off at once, the page cache is never freed). Lockdown
      restricts nothing panicor uses (sysrq, dm ioctls, drop_caches, power-off syscall).
- [x] C24. **Empty the page cache in the trigger?** (requested 2026-11-27: how long, how
      effective). Measurement only: `vmtest/dropcache-exp.sh` (time of drop_caches per cached
      amount, default and init_on_free=1), `ramdump-exp.sh` scenarios trigger / trigdropwait
      (empty after the wipe, then power off) / trigdroppar (empty while powering off), with a
      clean (on disk) and a dirty (not yet written) marker file. Decision afterwards.
      Measured 2026-11-27 (VMs, 2 GB RAM): drop_caches takes 25-210 ms for 0.1-1.3 GB of
      cache with the kernel default, 60-640 ms with init_on_free=1 (zeroing: ~0.3 s/GB on Arch,
      ~0.5 s/GB on Debian). Effect after the trigger, init_on_free=1: clean file data 2000 ->
      11-19 copies (waiting or in parallel: the same in the VM, the drop finished before the
      power was gone); dirty data (written, not yet on disk) unchanged, ~2000; without
      init_on_free no effect at all (freed pages keep their content).
- [x] C25. **`panicorctl control` and `panicorctl status`: overview and adopting the
      configuration** (requested 2026-11-27, modelled on `kira control` in tpm2-trust). Rust,
      no new crates: a small terminal UI on termios + ANSI (std + libc), like kira's
      go-tui-slim (sections / steps / detail panel).
  1. [x] Facts (read live, not from a cache), one model for both commands:
         - header: version, host, panicord state (not running / arming / armed / dry run),
           Secure Boot, lockdown, "reboot needed for: ..." (kernel parameter changed but not
           active yet);
         - Device: dongle present (`/dev/panicor` / configured path), identity, epoch, record
           counters (boot/session/tamper, enrol count, pending nonces), tamper marker;
         - Configuration: `/etc/panicor/panicor.toml` present and valid (line-exact errors),
           dry_run, thresholds, trigger timings, watchdog, record/state dirs;
         - Trigger: covered dm-crypt devices now, power-off routes (sysrq, syscall, ACPI/PSCI);
         - Hardening: every `--check` finding (memory encryption, init_on_free, MOR, swap,
           suspend, watchdog, shutdown hook, Ctrl-Alt-Del, kernel.sysrq) plus a new one:
           a LUKS volume that unlocks through the TPM without PIN (the thief just boots again);
         - Service: unit enabled/active, armed, last trigger reason from the journal.
         Each line ok / warn / bad with the risk in words; a recommended next step.
  2. [x] `panicorctl status [--json]`: read-only, works without a TTY (also as non-root, then
         with what it can read).
  3. [x] `panicorctl control` (root): full screen on a TTY (sections left, steps and detail
         right; arrows/jk, Enter, `/` search, `r` look again, `?`, q), numbered line menus with
         `--lines` / small or dumb terminals, analysis + recommendation without a TTY. Every
         step shows the command it equals and runs below the screen with its own prompts.
  4. [x] Steps (adopting): `panicor-provision init`, `enroll` (eFuse burn only after typing
         `burn`), `reconfirm`, udev rule from the enrol output, create panicor.toml from the
         template, edit values (dry_run, thresholds, trigger, watchdog, inhibit_suspend,
         shutdown_cap_s: each validated with the daemon's own `Config::parse` before writing),
         enable/start/stop panicord, `--check`, coordinated reboot/power-off; system steps:
         `init_on_free=1` on the kernel command line (Debian: GRUB + update-grub; Arch UKI:
         /etc/kernel/cmdline + mkinitcpio -P), `kernel.sysrq` without bit 128
         (`/etc/sysctl.d/99-panicor.conf`, applied at once), mask suspend if wanted.
         Every file change shows the line as it is and as it will read, asks yes/no, writes
         atomically (temporary file, fsync, rename, mode kept) and re-checks the file did not
         change meanwhile; comments and layout of panicor.toml stay untouched.
  5. [x] Tests: unit (facts against a fake filesystem root, toml line editing, validation,
         key decoder, frame rendering into a buffer), VM (`status --json` on both distros;
         `control --lines` driven through stdin: adopt init_on_free and kernel.sysrq, reboot,
         `status` shows them active; edit a threshold, daemon accepts it).
  Decided 2026-11-27: `kernel.sysrq = 16` recommended (sync only, as Arch does it; 0 = off
  and 48 = sync + remount read-only as alternatives); the bit table goes into
  docs/hardening.md and into control. Every millisecond/second value is editable in control
  (link, sensor, trigger, system), validated together with the daemon's own check.
  Done 2026-11-27: `panicord/src/control/` (facts, settings, edit, estimate, steps, term, ui),
  44 unit tests; VM (`vmtest.sh NAME --control`): Debian and Arch 21/21: status --json, init and
  enrolment through control (eFuse burn after typing burn, snippet into panicor.toml, udev
  rule), kernel.sysrq = 16 active at once and after the boot, init_on_free=1 written and active
  after the reboot ("reboot needed" in between), an out-of-range value refused, power_off_ms
  and watchdog written and accepted by panicord, the page-cache calibration (182-283 ms/GB in
  the VMs), start through control, armed. mkinitcpio on Arch exits 1 on warnings although the
  image is built: shown as a note, not a failure. The full-screen mode is covered by frame and
  key tests (not driven in the VMs: the serial console has no size).
- [x] C26. **Bounded page-cache emptying in the trigger** (decided 2026-11-27):
      `trigger.drop_cache = "auto" | "on" | "off"` (auto: only with `init_on_free=1` on the
      kernel command line, otherwise freed pages keep their content). After the key wipe the
      wipe thread empties the page cache (`drop_caches` 1); the power-off waits for wipe and
      emptying, at the latest `power_off_ms`. control shows the estimate for this hardware:
      page cache and unwritten ("Dirty") amount from /proc/meminfo, the rate from a
      calibration step (one real emptying, stored in /var/lib/panicor/dropcache.rate) or,
      until then, estimated from a memory-zeroing benchmark; how much of the current cache
      `power_off_ms` covers and which value would cover all of it. Tests: unit (order and
      bound with a slow probe), VM (RAM dump after the trigger: clean marker gone).
      Done 2026-11-27: RAM dump after the production trigger with init_on_free=1: root key gone,
      file data already on disk 2000 -> 15-21 copies, data not yet written stays (~2000).
- [x] C27a. **Triggering frame in the telemetry CSV** (requested 2026-11-28, found on the H2
      devkit): the armed loop wrote a frame only after the state check, so the Motion /
      SensorFault frame that fired was missing. Test `telemetry_csv_ends_with_the_triggering_frame`.
- [x] C27. **Detection tuning in `panicorctl control`: live line per threshold, adopt
      thresholds** (requested 2026-11-28 after the first devkit session). Goal: see the
      detection values live next to their thresholds, and take over thresholds derived from
      what was measured, without the CSV detour.
  1. [x] New section "Detection" with a step "Tune thresholds" (root, TTY). It runs a dry-run
         session in-process with the daemon's own arming code (`daemon::run`, dry run forced,
         telemetry into the UI, never the power-off route). Needs exclusive access to the
         dongle: if panicord runs, the step offers to stop it and starts it again afterwards.
  2. [x] Live screen (layout C), one row per check (gyro, accel, tilt, orientation, magnetic):
         current value, peak, % of threshold as a bar, threshold; below a braille chart of the
         selected check over the last 20 s with the threshold line and phase marks; status line with state, frame rate, gaps,
         time. A dry-run trigger is shown ("would trigger: gyro, accel") and the session
         re-arms by itself (new baseline), so moving the machine to test does not end the screen.
  3. [x] Calibration phases (keys): `r` rest, `d` allowed disturbance (door, typing, fan),
         `t` must trigger (gentle lift, slow slide), marked on the chart. A dry-run trigger in
         "allowed" counts as a false alarm, a must-trigger phase without a trigger as a gap.
         Proposal per check: only rest -> rest peak x margin (3, `--margin`), at least a floor;
         with allowed peaks -> allowed peak x 1.5; with must-trigger peaks too -> geometric mean
         of both, overlap reported per check (the user decides). Short allowed spikes: hint to
         raise `debounce_samples` instead.
         Adopt: `a` shows old -> new per check, select, Enter writes through the existing
         edit path (`Config::parse` validation, atomic write, comments kept); `+`/`-` change
         the selected threshold by hand. Thresholds go to the device in CONFIG at session
         start, so after a write the session re-arms with them at once; panicord (if it was
         running) gets a restart offer.
  4. [x] Without a TTY / `--lines`: `panicorctl tune [--seconds N] [--margin M]` prints one
         line per second and the proposal at the end, `--adopt` writes it after yes/no.
  5. [x] Tests: unit (proposal from a peak set, floors, rendering of a line into a buffer),
         simulator (tune session against panicor-sim: re-arm after a Motion frame, adopt
         writes the proposed values and the next session sends them in CONFIG); devkit by hand.
         Done 2026-11-28: `control/tune.rs` (recorder, proposal, braille chart, driver),
         section "Detection" in control, `panicorctl tune` (no root needed: dry run only, own
         state directory /run/panicor-tune or $XDG_RUNTIME_DIR/panicor-tune). A dry-run trigger
         now ends the session with a TLS close (the device stops at once, re-arming works).
         Open: the full screen on the devkit by hand.
- [x] C28. **Key identifiers in the certificate chain (RFC 5280)** (requested 2026-11-29 after
      `openssl verify -x509_strict` rejected the devkit chain). Goal: every certificate a CA
      issues carries an Authority Key Identifier equal to its issuer's Subject Key Identifier,
      every CA certificate and the EK a Subject Key Identifier; the chain passes strict
      RFC 5280 validators. No change to trust or pinning (webpki does not use them).
  1. [x] panicor-pki: AKID on IK and CA-issued host certificates (`use_authority_key_identifier_extension`;
         same key-id method as the CA's SKID); the simulator's software EK gets AKID + SKID too.
  2. [x] Firmware `epoch.c`: EK gets SKID (from its key) and AKID = the SKID of the stored IK
         certificate (copied, so it matches however the IK was issued; no AKID if the IK has none);
         the self-issued IK (no project CA) gets a SKID.
  3. [x] Tests: unit (AKID equals the issuer's SKID, DER scan), `openssl verify -x509_strict`
         in the interop test against the firmware's linux build (skipped without openssl);
         `docs/protocol.md` certificate profile.
  4. [x] Devkit (the H2 with the burnt key): erase NVS, re-enrol without `--burn-ecdsa-key`
         (existing eFuse key: also hardware tests 3.2 public-key recovery and 4.5 re-enrol),
         dump the chain, `openssl verify -x509_strict`. Existing enrolments keep their chain
         until their next COMMIT; both forms verify.
         Done 2026-11-29 on the H2 devkit: same identity after the NVS erase (public key
         recovered), enrol count 2, `openssl verify -x509_strict` OK, sessions arm. Found on
         the way: `usb_link_send` could never send a full link frame (5 + 1024 bytes > the
         1024-byte USB-Serial-JTAG ring, all-or-nothing writes): the larger certificate record
         broke the TLS handshake on hardware; writes are now chunked (512 bytes).
- [x] C29. **Signed firmware updates, anti-rollback, release script, then Secure Boot and
      flash encryption on the H2 devkit in development mode** (requested 2026-11-29). Goal: a
      dongle with Secure Boot v2 and flash encryption can still be updated, only with images
      signed by the project key, never back to an older security version; the irreversible
      steps run from a script that checks the eFuses before and after and asks per step. Test
      it on the burnt H2 devkit in *development* mode (decided 2026-11-29); release mode later.
      Breaks: the partition table (factory -> two OTA slots): devices need erase-flash and a
      re-enrolment once (the eFuse key is reused); protocol version 5 -> 6.
  1. [x] Partitions: `nvs` 0x6000, `nvs_keys` 0x1000 (encrypted), `otadata` 0x2000, `ota_0` and
         `ota_1` 0x1C0000 each (the app is ~0.45 MB; 4 MB flash). No factory slot.
  2. [x] Protocol v6 (`docs/protocol.md`, test vectors, C and Rust codecs, simulator): update
         only inside an authenticated session (pinned host, TLS), instead of CONFIG:
         UPDATE_BEGIN(size u32, sha256, secure_version u32) -> device: refused if armed,
         tampered, image too large or secure_version below its own; UPDATE_DATA(offset, ≤ 960
         bytes); UPDATE_END -> device: SHA-256 equal, `esp_ota_end` (with Secure Boot: the
         image's signature is checked against the burnt digest, `SECURE_SIGNED_ON_UPDATE`),
         set the boot slot, answer, reboot. Each step answered with UPDATE_ACK(status).
  3. [x] Firmware: `update.c` behind an interface (`esp_ota_*` on the chip; a file-backed stub
         in the linux interop build). New image boots in "pending verify"
         (`BOOTLOADER_APP_ROLLBACK_ENABLE`): it marks itself valid after its self-check (keystore,
         sensor, link up) and the first authenticated session, otherwise the bootloader returns
         to the previous slot at the next reset.
  4. [x] Anti-rollback (TODO-SEC 7): `BOOTLOADER_APP_ANTI_ROLLBACK`, `secure_version` in the
         image (`BOOTLOADER_APP_SECURE_VERSION`, 16 eFuse bits on the H2 = 16 raises over the
         device's life); the device refuses older images in UPDATE_BEGIN already, the
         bootloader burns the new version when the image is marked valid (irreversible per raise).
  5. [x] Host: `panicor-provision update --dir DIR --port TTY --image FILE [--record-dir]`
         (panicord stopped): reads secure_version and size from the image header, shows old ->
         new version, asks yes/no, runs the session, waits for the reboot, checks INFO and a
         session with the new firmware, and accepts the update's boot in the device record
         (an update is an announced power-up, no reconfirm needed).
  6. [x] `firmware/tools/secure.sh` (bash, ESP-IDF tools only): `keygen` (RSA-3072 signing key
         outside the repo, path from `firmware/secure.env`, gitignored, template
         `secure.env.example`), `build dev|release`, `sign`, `flash-first` (initial flash of a
         signed bootloader + app + partition table), `efuse-check` (read-only summary, compared
         with what the step will burn; after espefuse the chip is reset into the app). Every
         irreversible step lists the eFuses it burns and needs the typed word `burn`.
  7. [x] Configurations: `sdkconfig.defaults.secure-dev` (Secure Boot v2 RSA-3072, flash
         encryption development mode, NVS encryption, anti-rollback, ROM download mode kept for
         signed/encrypted flashing, JTAG kept, tamper eFuse marker **off**) and the existing
         release file updated for OTA + anti-rollback (tamper marker on there).
  8. [x] Tests: unit (update state machine, image header parsing), simulator (update accepted,
         wrong hash / too large / older version / while armed refused), interop (update over the
         pty into the stub slot), host test of the record handling across the update boot.
  9. [x] H2 devkit, in this order, each burn confirmed separately:
         a. [x] erase-flash, OTA layout, re-enrol (no burn): OTA update with an unsigned dev image
            (2026-11-29: 465 KB in 14 s, confirmed, record boot +1; an unconfirmed image was
            rolled back at the next reset). Found and fixed: task watchdog during a steady
            chunk stream (one tick per 4 KB), USB receive dropped bytes under backpressure;
         b. [x] signing key, first boot of a `secure-dev` image — **burnt** 2026-11-29: Secure
            Boot digest (KEY1), flash encryption key (KEY2), `SPI_BOOT_CRYPT_CNT` 1,
            `DIS_DIRECT_BOOT` (docs/hardware-tests.md);
         c. [x] signed update over the link works, an unsigned or foreign-key image is refused;
         d. [x] secure_version 0 -> 1 — **burnt** 2026-11-29; a version-0 image is then refused
            by the device (bootloader-side refusal not tested).
         Results into `docs/hardware-tests.md` sections 3 and 5.
- [ ] C30. **Release lockdown of the H2** (requested 2026-11-29). Goal: close the paths by which
      someone with USB access and time alone with the dongle can run their own code with the
      device key: their own Secure Boot digest in a free key block, code loaded into RAM over
      ROM download mode, JTAG, manually encrypted flash writes, switching flash encryption off.
      After it, firmware arrives only as a signed update over the session; the only thing that
      remains is hardware attacks (fault injection), the job of the tamper mesh and eFuse marker.
      Decided 2026-11-29: the current devkit (Secure Boot + flash encryption development) stays
      in development mode; release is done on another, blank H2 devkit on its first boot (path
      B). Moving a development board to release (path A, steps 4-5) only if needed later. The
      release board must stay updatable forever: no aggressive revoke, a backup signing key
      (question 1), secure-version raises only for security fixes (16 in total).
      Facts from ESP-IDF 5.5.6 (read 2026-11-29):
      - the bootloader burns the secure features (secure download mode, JTAG, aggressive revoke,
        `DIS_DIRECT_BOOT`) only when it *enables* Secure Boot, so not again on board A;
      - the app at start-up does **not** switch flash encryption from development to release: it
        only logs "Device is not secure". `esp_flash_encryption_set_release_mode()` exists
        (`CRYPT_CNT` -> 0b111, `DIS_DOWNLOAD_MANUAL_ENCRYPT`, `WR_DIS_CRYPT_CNT`, secure download
        mode) but nothing calls it;
      - the app at start-up revokes unused digest slots and write-protects the key purposes,
        unless `SECURE_BOOT_ALLOW_UNUSED_DIGEST_SLOTS`; so a signed update with the release config
        burns that on board A without a separate step. It has to be listed and confirmed like a
        manual burn.
  1. [x] Release configuration (2026-11-29): no aggressive revoke, `SECURE_DISABLE_ROM_DL_MODE`,
         JTAG off (default), secure version 1, tamper eFuse marker on except on devkits
         (`sdkconfig.defaults.devkit` now comes last: a loose GPIO13-14 wire would otherwise mark
         a devkit for good). (superseded by C30b) `sdkconfig.defaults.release-stage` kept the download mode for the
         first boot only, so its burns can be read back; the first `update release` burns
         `DIS_DOWNLOAD_MODE` at app start-up. `secure.sh`: modes `release-stage`/`release`,
         `PANICOR_ENV` (one settings file per board), `keygen backup`, bootloader signed with
         both keys, flash-first refuses a one-key release bootloader unless
         `PANICOR_NO_BACKUP_KEY=1`, `update release` asks before the download-mode burn. Both
         release builds verified (config diff = download mode only, two bootloader signatures);
         nothing flashed yet. `docs/hardening.md` "Release procedure for a blank board".
  2. [x] Backup signing key support (question 1 still to decide): second RSA-3072 key, kept
         offline; the bootloader carries its signature, so the first boot burns it as
         `SECURE_BOOT_DIGEST1` before revoking the unused slot.
  3. [x] Firmware: `secinfo_flags()` checked against the release eFuses (flags 2-4 really set after
         the lockdown; JTAG flag = hard and soft disable). Host: `panicord` warns at every arm
         when the release flags are missing (decided 2026-11-29: a warning, not a refusal).
         Done 2026-11-30 (C33): the flags come from one portable function
         (`panicor_core/src/pc_security.c`, host-tested) with the enrolment check's rules
         (flash encryption: full write-protected counter + no manual encryption; JTAG: both
         hard disables + soft disable); the Linux build uses it too. The host derives the same
         flags from the INFO eFuse bits (`SecurityReport::derived_flags`) and refuses to enrol
         on a release CA when the reported flags disagree (after enrolment the host sees only
         the flags). Arming: release CA refuses, dev CA warns (`daemon.rs`). Hardware: all
         release flags set on the locked devkit.
  4. [ ] `secure.sh lockdown` for board A: read-only eFuse summary, the exact list of fields to
         burn, typed `burn`, then in this order:
         a. while manual encryption is still allowed: write the signed release bootloader
            (`--encrypt`, it cannot be updated later) and a signed release app;
         b. (step 2) backup digest into KEY3;
         c. revoke the unused digest slot(s), write-protect the key purposes;
         d. JTAG: `DIS_PAD_JTAG`, `DIS_USB_JTAG`, `SOFT_DIS_JTAG` (or the HMAC variant, question 3);
         e. flash encryption release: `SPI_BOOT_CRYPT_CNT` 0b111, `DIS_DOWNLOAD_MANUAL_ENCRYPT`,
            `WR_DIS_CRYPT_CNT`;
         f. last: `ENABLE_SECURITY_DOWNLOAD` (question 4); after it espefuse may only partly work,
            so the summary afterwards comes from the device's STATUS flags.
  5. [ ] Board A, each burn confirmed separately: run step 4; then a signed update works, an
         unsigned/foreign one is refused, the dry run arms, STATUS shows secure boot, flash
         encryption (release), JTAG disabled, secure download; `esptool load_ram`, flash read and
         a plaintext write are refused; JTAG does not connect (OpenOCD, needs the libusb udev
         rule). Bootloader-side anti-rollback: an old signed image in the other slot is refused at
         boot.
  6. [ ] Board B: `secure.sh flash-first release` on a blank devkit, first boot burns everything
         (signing-key digest, XTS key, release, secure download, JTAG, revocations) - one
         confirmation for the whole list; then the tests of step 5 and enrolment with the
         `panicor-hw` PKI.
  7. [ ] CA split (decided 2026-11-29): a board that can be debugged must never be trusted by a
         production host. The existing CA in `~/.local/share/panicor-hw` becomes the
         **development CA** (this devkit stays enrolled there, no re-enrolment). Production CAs
         are created per host and named after it: `panicor-provision init` takes `--ca-name`
         (default: the hostname), CN `panicor CA <name>`, and writes the role (`dev` |
         `release`) next to the CA.
         [x] the name: `init --ca-name` (default hostname), `ca.name` next to the CA (absent:
         "panicor CA", the CAs from before), asked in `panicorctl control` (Device -> Create the
         host identity, default the hostname); tests: named CA enrols and arms, mutation-checked.
         [ ] the role: enrolment into a `release` CA requires the release flags in
         STATUS (secure boot, flash encryption release, JTAG disabled, download mode restricted);
         a `dev` CA enrols anything and its host config says so (`panicord` warns at every arm).
  8. [ ] Docs: `docs/hardening.md` (board states, order, what cannot be undone, recovery = signed
         update only), `docs/hardware-tests.md`, HISTORY, TODO-SEC.
      Open questions:
      1. A backup signing-key digest in KEY3 (recommended), or only the one key and both unused
         slots revoked?
      2. Logs in release: moved to C31 (logs only to the host).
      3. **Answered 2026-11-29: JTAG hard off on the release variant** (development boards keep it,
         they are only trusted by the development CA). (Was: or soft-disabled with an HMAC key in KEY3/4
         (`esp_hmac_jtag_enable`): our signed firmware can then open JTAG until the next reset when
         given a token from the HMAC key. That is a debug door: whoever has the token gets the
         device key's use.)
      4. **Answered 2026-11-29: download mode off completely** (`DIS_DOWNLOAD_MODE`), after a
         `release-stage` first boot that keeps it for checking (superseded by C30b: one first boot).

- [ ] C30b. **Revised release flow (requested 2026-11-29, waits for confirmation)**: replaces the
      two-step first boot of C30 and adds the device preparation to `panicorctl control`.
      Stations: a *preparation host* (development machine or any host with `esptool`, no
      ESP-IDF) flashes the project's signed release image set into a blank H2 and lets the first
      boot burn everything; the *target host* (one dongle per host; development hosts may have
      several) only runs `panicorctl control` and enrols over USB: GENKEY (device key burnt by
      the firmware), certificate from the host's own CA, COMMIT. No ESP tools on target hosts.
  1. [x] One first boot: flash `release` directly (bootloader + partition table + app); the
         bootloader burns Secure Boot, digests, revocations, flash encryption release, JTAG off
         and `DIS_DOWNLOAD_MODE` in that one boot. `release-stage` removed again (2026-11-29);
         `secure.sh flash-first` is for development boards only, `secure.sh export release DIR`
         writes the unsigned image set (`flash.txt`, `SHA256SUMS`).
  2. [x] The read-back moves into the firmware: PROV `INFO` (protocol v7, with C31) reports a
         security summary read with the eFuse API before enrolment: `SECURE_BOOT_EN`, digest
         purposes and revocations, `SPI_BOOT_CRYPT_CNT`, `DIS_DOWNLOAD_MANUAL_ENCRYPT`, JTAG
         bits, `DIS_DOWNLOAD_MODE`, read/write protection of the key blocks, RS error counts per
         block, secure version, bootloader and app version. Nothing secret. Done: protocol v7,
         `secinfo_report()` (32 bytes), `SecurityReport` with `release_gaps()`, `info` prints it.
  3. [x] `panicorctl control`, section Device, new step "Prepare a fresh dongle" (only when
         `esptool` is installed): finds a chip in ROM download mode, reads its eFuses read-only,
         refuses anything not blank, shows the full burn list, typed `burn`, flashes the signed
         image set, waits for the first boot, shows the INFO security summary; then the
         existing steps "Create the host identity" (CA named after the host, role `release`)
         and "Enrol". Done: `panicor-provision signing-key` (host key + backup, digests
         recorded) and `prepare`; control steps "Create the firmware signing keys" and "Prepare
         a fresh dongle" (blocked without esptool or keys).
  4. [x] CA role: `ca.role` next to the CA, `release` by default, `dev` only with `init --role dev`
         (this machine's existing CA gets `dev`). Enrolment into a `release` CA requires the
         release state in INFO; `panicord` with a `release` CA refuses to arm and exits with an
         error when STATUS lacks it (secure boot, flash encryption release, JTAG disabled,
         download mode disabled, identity key in eFuse). A `dev` CA arms anything and warns.
  5. [~] Tests: simulator (release device enrols/arms; development device refused by a release
         CA and by panicord; dev CA warns), interop, then the release board (separate H2).
         Done 2026-11-29: simulator (`a_release_ca_enrols_and_arms_only_locked_down_dongles`,
         mutation-checked; `a_dev_ca_arms_a_development_board`), `prepare` with stand-in tools
         and with the real espsecure (signing, two bootloader signatures), interop 43/43 (the C
         security report decoded for a development and a release chip, release CA refuses a
         development board). Open: the release board.
  6. [x] **Updates always installable from firmware 1.0 on, whatever the protocol version**
         (requirement 2026-11-29). Today the update runs inside a session of the current
         protocol version, and the new image is confirmed by a normal session (CONFIG ->
         STATUS): a host and a device of different versions can neither update nor confirm.
         Change: a separate *update mode*, frozen at 1.0 and never changed afterwards:
         - HELLO `mode 3` (update) with `version` = update protocol version 1, accepted by every
           firmware >= 1.0 independent of the main protocol version (HELLO_ACK the same way);
         - TLS 1.3 with the device's EK chain and the host certificate as today (the parts the
           update needs are frozen too: cipher suite, chain checks);
         - inside: `UPDATE_QUERY` -> `UPDATE_STATE` (app version string, secure version, update
           pending, boot/session/tamper count, session chain, bootloader version), the existing
           `UPDATE_BEGIN/DATA/END/ACK`, and `UPDATE_CONFIRM` (the host confirms a pending image
           after checking the state; the device's own self-check must have passed);
         - not counted as a session; the host checks boot +1, tamper and chain as now;
         - bootloader updates (C30c) use the same mode.
         The firmware version becomes 1.0.0 with this. Golden test vectors for update mode
         that must never change (a test fails if they do), and an interop test where the update
         path is driven with a different main protocol version on each side.
         Done 2026-11-29: C core `pc_hello_check`, UPDATE_QUERY/CONFIRM/STATE, golden tests in C
         and Rust; firmware `session_run_update`; host `connect_update`, update and confirm in
         update mode (UPDATE_BEGIN no longer accepted in a session); simulator test with a
         dongle of another main protocol version (normal session refused, update + confirm
         work); interop 43/43; H2 devkit: updates installed and confirmed through the update
         mode. The cross-version case runs in the simulator and the C unit test (the Linux
         firmware build has one fixed main version). Found on the way: false USB disconnects
         (HISTORY.md). The firmware version becomes 1.0.0 after C30c (bootloader update in
         the same frozen mode).
      **Answered 2026-11-29: a Secure Boot signing key per host** (1b), created by `control` next
      to the CA, plus an offline backup key of that host; the bootloader carries both
      signatures (DIGEST0 host, DIGEST1 backup, slot 2 revoked). The project ships images that
      the host signs before flashing or updating. Consequence: a dongle is updatable by its own
      host only; preparation and enrolment happen on (or with the key of) that host.
      Open: bootloader update (C30c).
- [x] C30c. **Bootloader update (decided 2026-11-29: yes, triggered from `panicorctl control`,
      the risk of a power loss during the copy accepted).** Done 2026-11-29: UPDATE_BEGIN_BOOTLOADER
      (0x17) in the frozen update mode; the device stages it in the passive app slot (only with a
      confirmed app), `esp_ota_end` checks it as a bootloader incl. the Secure Boot signature,
      version >= the running one, copy over offset 0 with read-back (a second attempt on a
      mismatch); host: `update-bootloader` (signs with host + backup key, needs as many
      signatures as trusted keys, never below the recorded version), record
      `bootloader_version`, control step "Update the dongle's bootloader (risky)", `secure.sh
      update-bootloader dev`. Tests: simulator (install, record, older refused by host and by
      device, too few signatures, pending firmware), interop 46/46, golden vector, H2 devkit
      (installed and booted; foreign-signed refused). Firmware version 1.0.0 from here on. The H2 has no recovery bootloader and
      no bootloader anti-rollback in ROM (ESP-IDF 5.5.6 `soc_caps.h`; only ESP32-C5/P4): an
      update writes a staging partition, checks the signature, then copies over offset 0 - a
      power loss during that copy (about 0.5 s) bricks a release board for good. If wanted:
      signed bootloader in the update session, the app refuses an older bootloader version
      (`esp_bootloader_get_description`), the host reports the running bootloader version and
      can require a minimum. `control` only signs and sends a bootloader whose version is not
      below the one this host deployed to the dongle (recorded in the device record).
- [ ] C30d. **More anti-rollback steps and less downgrade material (proposal, not decided).**
  1. [-] ~~Own 256-step counter in KEY4, checked by our bootloader~~ - **not possible**
         (checked 2026-11-29): on the H2 every block except BLOCK0 is Reed-Solomon coded and can
         be written only once (`esp32h2/esp_efuse_utility.c`: "Bits are not empty. Write
         operation is forbidden"). Bit-by-bit counters exist only in BLOCK0, which is where the
         16-bit `SECURE_VERSION` is. With that, the custom bootloader loses its main gain:
         **stay with the ESP-IDF bootloader** (updatable to newer ESP-IDF versions via C30c).
         Raise `SECURE_VERSION` only for flaws a physical attacker could exploit with an older
         image; everything else through the host-side minimum version (3).
  2. [ ] After a confirmed update, erase the inactive OTA slot: no older signed image left on
         the chip that a flash-level attacker could select. `otadata` is plaintext in
         `partitions.csv` (check whether ESP-IDF allows it encrypted); with the slot erased a
         switch only leads to "no valid image".
  3. [ ] Host: minimum firmware and bootloader version per dongle in the device record;
         `panicord` refuses to arm below it (policy only: the versions are self-reported).

- [ ] C32. **Port to ESP-IDF 6.1.1** (requested 2026-11-29; before the ESP32-C5 move, TODO.md).
      Goal: the firmware (chip and Linux build) on ESP-IDF v6.1.1 (latest, 2026-11-16), with
      the devkit already in use updated over the frozen update mode, nothing in its NVS or
      eFuses lost. v6.1.1 is installed next to 5.5.6 (`~/esp/esp-idf-v6.1.1`, targets h2, c5, c6);
      5.5.6 stays until the port is verified.
      Impact from the migration guides (6.0, 6.1; read 2026-11-29):
      - **mbedTLS 4, PSA Crypto first**: legacy hash APIs gone (`mbedtls_sha256` -> PSA),
        `psa_crypto_init()` before any crypto, X.509 write and SSL APIs take the PSA RNG (new
        prototypes), `esp_ecdsa_set_pk_context()` and friends removed: the eFuse ECDSA key
        becomes a PSA opaque key (`esp_ecdsa_opaque_key_t`, `psa_import_key`). Touches
        keystore_ecdsa.c, epoch.c (EK issuance, SKID/AKID), session.c (TLS server, chain), challenge.c
        (EK signatures), provision.c (certificate checks), update_ota.c (SHA-256).
      - NVS: HMAC-based NVS encryption becomes the default with flash encryption on the H2;
        keep `CONFIG_NVS_SEC_KEY_PROTECT_USING_FLASH_ENC=y` (the devkit's keys are in nvs_keys).
      - Build: warnings are errors by default, orphan sections are link errors, GCC 15,
        Picolibc instead of Newlib, `driver` no longer pulls esp_driver_* in, driver headers no
        longer include FreeRTOS, FreeRTOS compatibility functions removed.
      - Not in the guides, to check in the v6.1.1 source: whether a 6.1 app boots under the
        devkit's 5.5.6 bootloader (Secure Boot v2 + flash encryption) - if not, the bootloader
        update (C30c) comes first, signed with the project key; esptool v5 command names in
        secure.sh/prepare; the Linux target.
      **Rule (user, 2026-11-29): wherever ESP-IDF 6 has a built-in feature, use it; no
      compatibility modes** (no legacy mbedTLS options, no Picolibc-Newlib compatibility, no
      FreeRTOS compatibility functions, no sdkconfig.rename fallbacks).
  1. [x] Inventory (2026-11-29): `set(COMPONENTS main)` in firmware/CMakeLists.txt (only what main
         needs; ESP-IDF 6.1.1's unused esp-tls does not compile for the H2 with TLS 1.3, upstream
         bug; 5.5.6 builds unchanged, app 516 -> 448 KB). Then only the crypto files fail:
         `mbedtls/sha256.h` gone (challenge.c, epoch.c, session.c, update_ota.c),
         `ecdsa/ecdsa_alt.h` gone (keystore_ecdsa.c). Everything else (USB link, NVS store,
         sensor, tamper, provisioning framing, update mode) compiles as it is. Unknown symbol:
         `MBEDTLS_POLY1305_C` (sdkconfig.defaults).
         Per file: challenge.c (pk_sign with the EK, SHA-256), epoch.c (EK generation,
         certificate issuance with x509write, SKID/AKID, IK certificate parsing), session.c (TLS
         1.3 server, chain, SHA-256), keystore_ecdsa.c (eFuse key via esp_ecdsa_set_pk_context:
         removed; public key recovery from two signatures with mbedtls_mpi/ecp point math),
         keystore_sw.c (software key, pk parse/write), provision.c (certificate checks),
         update_ota.c (SHA-256).
         ESP-IDF 6.1.1 has the eFuse key as a PSA opaque key (`esp_ecdsa_opaque_key_t`
         {curve, efuse_block}, lifetime `PSA_KEY_LIFETIME_ESP_ECDSA_VOLATILE`, `psa_sign_hash`),
         and `psa_export_public_key` for it **only where the hardware can
         (`SOC_ECDSA_SUPPORT_EXPORT_PUBKEY`: ESP32-C5 yes, ESP32-H2 no)**.
      **Decided 2026-11-29: option B** for the H2's lost public key (the host hands it back, the
      device checks it with a signature); marked TO BE REPLACED on the ESP32-C5
      (`psa_export_public_key`, `SOC_ECDSA_SUPPORT_EXPORT_PUBKEY`). The ESP32-C6 does not help
      here: it has no ECDSA peripheral.
  2. [x] Bootloader/app compatibility across 5.5 -> 6.1, tried on the devkit (2026-11-30): the 6.1.1
         bootloader boots the 5.5.6 app, and the 5.5.6 app installs the 6.1.1 app over the frozen
         update mode, which the 6.1.1 bootloader boots; order bootloader first, then app. (image format, app
         descriptor, MMU page size, Secure Boot verification).
  3. [x] Port the crypto to PSA (2026-11-29): `pcrypto.c` (SHA-256, P-256 verify, raw->DER),
         `rng_fill`; keystore_ecdsa.c: eFuse key as PSA opaque key (`esp_ecdsa_opaque_key_t`),
         burn with psa_generate_key/export, self-test by a signature, option B
         (`ks_adopt_public_key`, PROV SET_PUBKEY 0x07, status 6); keystore_sw.c / keystore_sim.c:
         PSA keys from the stored scalar; epoch.c: EK by psa_generate_key, stored in the same
         DER as before (the devkit keeps its epoch); certificates written by mbedTLS with a
         throwaway issuer key, the TBS signed by IK through ks_sign_hash and reassembled (the H2's
         opaque key cannot back mbedTLS's pk issuer: pk_wrap_psa exports the public key) and
         verified before storing; challenge.c, session.c, update_ota.c: PSA hashing,
         mbedtls_pk_sign / TLS without RNG callbacks. Config: `MBEDTLS_X509_CREATE_C` (off by
         default in 6.1), POLY1305 option gone (CHACHAPOLY_C); Linux target: `idf.py --preview`,
         `MBEDTLS_CUSTOM_MEM_ALLOC` (C library allocator). Host: record `ik_public`,
         `enroll --ik-public`, the records' keys offered automatically. Tests on 6.1.1: chip
         build clean (no warnings), C core 1658, host 149, interop 47/47 on the 6.1.1 Linux
         firmware (incl. openssl -x509_strict on the new IK signatures, option B with refusal of
         a foreign key).
  3a. [ ] (was part of 3) The wire format and stored formats unchanged: proven by the golden
         vectors and interop; on the devkit by the update without re-enrolment (step 5).: SHA-256, RNG, EK
         issuance, TLS server, eFuse key as opaque key. The wire format stays byte-for-byte (the
         golden vectors and interop prove it).
  4. [x] The rest of the build errors; `secure.sh`, `prepare` for esptool v5 (2026-11-30):
         hyphenated commands (`sign-data`, `verify-signature`, `write-flash`, `--after
         hard-reset`, a repeated `--keyfile`); `secure.sh` loads ESP-IDF 6.1.1 also when another
         ESP-IDF is loaded, builds into an empty directory (a CMake cache from 5.5.6 had built the
         "6.1.1" bootloader and app with 5.5.6) and checks that both binaries carry the expected
         ESP-IDF version. Bootloader version 2 = ESP-IDF 6.1.1.
         Found: `esp_bootloader_get_description()` returns, in an app, the app's own compiled-in
         copy, not the bootloader in flash; UPDATE_STATE, the INFO report and the device's "never
         older" check now read the bootloader at offset 0 (`esp_ota_get_bootloader_description`).
         New: `panicor-provision state` (read-only UPDATE_QUERY).
  5. [x] Tests: C core, interop (Linux build on 6.1.1), then the devkit: app update over the update
         mode from the 5.5.6 firmware (bootloader first if step 2 says so); dry run arms; the old
         NVS (identity, epoch, chain) still accepted by the host without re-enrolment.
         Done 2026-11-30: C core 1658, host 149, interop 47/47 on the 6.1.1 Linux firmware; devkit:
         6.1.1 bootloader (version 2) and 6.1.1 app installed over the link, confirmed, the
         existing enrolment (identity, epoch key in NVS, chain) accepted without re-enrolment,
         self-check ok, dry run armed with epoch-key challenges answered and disarmed cleanly.
      Decided 2026-11-30 (user: "update everything"): switched at once; the firmware no longer
      builds with ESP-IDF 5.5.6 (PSA-only code).

- [x] C30e. **Lock down the H2 devkit (variant A, key rotation)** (done 2026-11-30, all steps;
      results in docs/hardware-tests.md) (requested 2026-11-30: do the
      release experiment on this devkit and keep it as it is afterwards; new boards will be
      ESP32-C5). Host for it: `~/.panicor` (CA named after this machine, role release, its own
      signing key, backup key in `~/.panicor/backup/`). Each burn group is confirmed on its own.
  1. [x] Read-only: eFuses, the IK public key from the certificate chain (option B after the
         NVS erase), `~/.panicor` init + signing keys (no burn).
  2. [x] **Burn group 1**: KEY3 = SECURE_BOOT_DIGEST1 (host key), KEY4 = SECURE_BOOT_DIGEST2
         (backup key), via espefuse (download mode still open).
  3. [x] Over the link: bootloader (version 2, the same 6.1.1 binary) signed with the dev, host and backup key; app signed
         with the host key; both checked (signature blocks, reported version).
  4. [x] **Burn group 2**: SECURE_BOOT_KEY_REVOKE0 (the development key is dead from then on).
  5. [x] NVS erase (esptool, download mode): the device is unprovisioned, the IK stays in eFuse.
  6. [x] **Burn group 3**: SPI_BOOT_CRYPT_CNT -> 0b111 and its write protection,
         DIS_DOWNLOAD_MANUAL_ENCRYPT, DIS_PAD_JTAG, DIS_USB_JTAG, SOFT_DIS_JTAG; last
         DIS_DOWNLOAD_MODE. Not DIS_USB_SERIAL_JTAG (the link).
  7. [x] Release app (release config, devkit: no tamper marker) over the link; enrol with the
         `~/.panicor` release CA (`--ik-public`); INFO security report "release state yes";
         panicord with the release CA arms (dry run); a dev-key-signed image is refused.

- [ ] C31. **Logs only to the host on release boards** (requested 2026-11-29, not started; waits
      for confirmation). Today: ESP-IDF console on UART0 (devkit GPIO24 TX; on the PCB a pin of
      the module), info level in development, warning in release; the ROM and the bootloader
      also print on USB-Serial-JTAG before the firmware (the host skips it). Goal: development
      boards log as today, level adjustable; release boards print nothing anywhere and hand
      their log only to the authenticated host.
  1. [ ] Release: `ESP_CONSOLE_NONE`, bootloader log none, panic silent (as now). ROM prints off:
         `BOOT_ROM_LOG_ALWAYS_OFF` (burns `UART_PRINT_CONTROL`) and
         `DIS_USB_SERIAL_JTAG_ROM_PRINT` - two more irreversible bits, listed in the first-boot
         burn list.
  2. [x] Firmware: `esp_log_set_vprintf` into a RAM ring buffer (also ESP-IDF's own messages),
         level from Kconfig; nothing written to flash. Reset reason and the last panic reason
         (RTC memory) kept for the next session.
  3. [x] Protocol v8 (was planned as v7): device -> host `LOG` message inside the TLS session (after STATUS, then
         when there is something new, rate-limited behind telemetry); the host writes it to its
         journal with the device id. Development builds keep the console in addition.
  4. [x] Tests: unit (ring buffer, truncation), simulator + interop (LOG reaches the journal,
         never before the handshake), devkit: a release board prints nothing on UART/USB.
      Done 2026-11-30: `hostlog.c` (ring of 32 lines, abnormal reset reason at boot), LOG 0x06
      in sessions, one per telemetry frame; release: `ESP_CONSOLE_NONE`, warnings; panicord logs
      them as "device: ..."; Session log sink (provisioning drops them). Tests: C core (vector),
      simulator test, interop 49/49 (the Linux firmware's own lines in panicord's log). H2 (locked
      down): v8 firmware installed from a v8 host over the frozen update mode while a normal
      v7/v8 session was refused (first real cross-version update), the device's warnings arrive
      in panicord's log, nothing on any console.
      Step 1 still open: the ROM's boot messages (eFuses `UART_PRINT_CONTROL`,
      `DIS_USB_SERIAL_JTAG_ROM_PRINT`) and the bootloader's log level (needs a bootloader
      update) - irreversible, to be confirmed separately.
      Open question kept: raising a release board's log level for one session (not done; the
      build level is fixed).

- [ ] C33. **Cleanup after a full review** (requested 2026-11-30: deadlocks/hangs in the
  configuration paths, unclean code, whole firmware; H2 stays until further notice). Three
  read-only reviews (firmware, panicord/control, link/proto/provision/sim); every finding is
  checked against the code before it is fixed, with a test where the path can be simulated.
  - Host, panicord/control:
    - [x] D1. `Trigger::fire`: a second caller (main loop after the monitor fired) returned at
      once; `run` could close the watchdog, clear the marker and exit before the power-off.
      Now every caller waits; first reason stored before `fired`.
    - [x] D2. `control --lines` without a tty: the tune step's line reader blocked on the
      stdin lock the menu holds (same class as the tuning-screen hang).
    - [x] D3. Tuning while panicord holds the dongle: stop the unit unless inactive/failed,
      the configured `state_dir` in `panicorctl tune`.
    - [x] D4. `panic = "abort"`: terminal and "start panicord again" not restored on a panic.
    - [x] D5. WARNING `edit::write_atomic` as root: fixed temp name, follows symlinks, file
      becomes root-owned.
    - [x] D6. Facts gather runs children without timeout while the terminal is raw.
    - [x] D7. Orderly stop: `session.close()` can block before the armed marker is cleared.
      Done with L4: a tty write blocks at most 2 s, below the unit's TimeoutStopSec=5s.
    - [x] D8. Dry-run/tuning sessions took a logind shutdown inhibitor.
    - [x] D9. Log capture without a guard; smaller items (power key partial failure, Ctrl+C
      in the proposal view, `--lines` on a tty, redraw without clear-to-end, typos).
  - Link, protocol, provisioning, simulator:
    - [x] L1. WARNING `Record::store`/`log` as root followed a planted `.rec.tmp`/`.log`
      symlink and then chowned the target to the user (local privilege escalation). Now
      exclusive create with O_NOFOLLOW, the owner set before writing, lstat for the owner.
    - [x] L2. `Framed::hello` never ends while the device streams frames (deadline only
      checked on a recv timeout).
    - [x] L3. `Session::recv` swallows LOG without checking the deadline (a LOG flood hides a
      TELEMETRY stall).
    - [x] L4. Tty writes without a deadline.
    - [x] L5. A late HELLO_ACK (second HELLO answered) fails the following TLS session.
    - [x] L6. Simulator: TIOCNXCL never cleared while serving; exits on any link error.
    - [x] L7. Enrolment: committed device without a record when the first session fails;
      simulator sleep in production code.
    - [x] L8. A lost UPDATE_CONFIRM ack makes the retry report "rolled back" for a confirmed
      update. Accepted only after this host sent the confirmation (`confirm_sent`): otherwise
      the same picture is a rollback to an image of the same version (interop found it).
    - [x] L9. `send_update` does not refuse while an update is pending.
    - [x] L10. Decoders accept non-zero padding (STATUS, TELEMETRY, RESPONSE); LOG accepted
      in update mode.
    - [x] L11. Overflow on device-supplied counters (debug builds), simulator image slice.
    - [x] L12. `prepare`: children without timeout; signing key world-readable until chmod.
    - [x] L13. `set_pubkey` candidates: an I/O error is "not adopted"; error matching by
      strings.
    - [x] L14. Dead code and leftovers (version 5 comments, ATECC backend name, test hooks,
      duplicated update-session code, hand-parsed records, slot size twice).
    - [x] L15. Lenient record parse (booleans, duplicate keys); no lock between writers.
  - Firmware:
    - [x] F1. Tamper latch (NVS, eFuse, logging, sensor lock) runs in the esp_timer task.
    - [x] F2. A tamper event while the sensor is configured is lost.
    - [x] F3. Sensor command timeout shorter than the worst-case START; late completion
      answers the next command; `s_cfg` written without the lock; `standby()` under the lock.
    - [x] F4. Self-issued identity: a failed COMMIT leaves the device stuck in WRONG_STATE.
    - [x] F5. `CONFIG_MBEDTLS_THREADING_C` not pinned (signer and link task share PSA);
      stale build directories from ESP-IDF 5.5.6.
    - [x] F6. App update accepted while the running image is still pending verify; failed
      rollback ignored. Host side done with L9 (no update over a pending one). Decided by the
      user 2026-11-30: the firmware keeps accepting it (the pending image is simply replaced,
      frozen update mode unchanged); the failed rollback is logged. **Open point:** the
      correctness of an update has to be ensured another way (see "Open questions" below).
    - [x] F7. `usb_link_reset`: `xStreamBufferReset` fails while the RX task is blocked.
    - [x] F8. The boot self-check proves nothing (keystore, sensor).
    - [x] F9. A failed boot counter increment goes unnoticed.
    - [x] F10. UPDATE_* messages inside a session are dropped silently (comment says "ends").
    - [x] F11. Dead code and stale comments (empty keystore component, ATECC backend id,
      TinyUSB, NRST, unused parameters).
    - [x] F12. `firmware/main/sensor.c` built for the host (`make -C
      firmware/components/panicor_core/test`, `test_sensor`): FreeRTOS on pthreads and a
      scripted fake bno08x driver (`test/sensor_host/`). Covers the boot stop, motion latch,
      sensor reset / read error / stale reports, a failed configure, F3 (a late START
      completion does not answer the next STOP) and F2 (tamper during configure latches at
      start, later starts refused). Both fixes verified by reverting them (the test fails).
  - [ ] C33 devkit: signed release update of the locked devkit to the C33 firmware
    (`secure.sh build/sign/update release`), then the hardware checks (dry runs only).
  - [x] Hardware tests of the C33 firmware on the locked devkit (docs/hardware-tests.md).
  - [x] ESP-IDF 5.5.6 build folders removed; `run-interop.sh` defaults to `build-idf6`.
  - [ ] Tamper test on the locked devkit: **not run** (2026-11-30). A mesh event stores
    `tampered` in NVS for good; the device then refuses sessions and updates, and NVS can
    only be erased with esptool, which the locked devkit no longer allows: the devkit would
    be unusable. Waits for the user's decision (see the answer of 2026-11-30).
  - Open questions (C33):
    - Q1. Update correctness (F6 follow-up): how is a correct update ensured beyond signature,
      secure version and the confirm-after-session rule? Candidates: the host refuses to
      confirm unless a full armed dry-run session with telemetry passed; an image hash
      reported in INFO and compared with the signed image; a staged update test in CI
      (linux-device) before signing. Left open by the user (2026-11-30).
    - Q2. Battery variant (docs/battery-variant.md): after the PCB redesign for the ESP32-C5
      (user, 2026-11-30). Open point.
    - Q3. Physical attacks (docs/physical-attacks.md): which countermeasures to implement.
- [ ] C34. **Physical attack follow-ups** (requested 2026-11-30, answers to
  docs/physical-attacks.md; numbers = rows there). Decisions of the user 2026-11-30 below.
  - Goal: host-side plausibility checks on the telemetry, a failed arming that triggers (and
    a "red mode" for the boot), suspend/DMA/hotplug checks visible in control, USB topology
    and link timing pinned at enrolment with a picture in control, an optional switch loop
    on one GPIO, a BNO085 fingerprint spike.
  - Steps:
    1. [x] Q13 failed arming: evidence failures trigger (TLS/identity, record checks, device
       refusals, motion or a fault in the baseline, a link error after the TLS handshake);
       "no dongle", no answer and configuration errors only refuse. Red mode
       (`system.red_mode`, switchable in control): every failed arming of the service
       triggers. Recovery hint: kernel parameter `systemd.mask=panicord.service`. Tuning and
       dry runs never fire for real.
    2. [x] #9 host-side check of the per-frame maxima against the host's thresholds
       (sustained over several frames: a zeroed threshold on the dongle no longer hides
       motion).
    3. [x] #4 magnetometer plausibility (on): |B| within `detection.mag_min_ut..mag_max_ut`
       (default 15..150 uT) at the end of the baseline and while armed.
    4. [x] #11 frozen sensor: magnetometer or linear acceleration values unchanged for
       `detection.frozen_ms` (0 = off until trained). Environment measurement in the tuning
       (rest phase): longest unchanged runs and the |B| range of the real location, a
       proposal with tolerance.
    5. [x] #2 control: suspend state (setting, logind HandleLidSwitch /
       LidSwitchIgnoreInhibited: a lid close ignores inhibitors by default), block it.
    6. [x] #6 checks in --check and control: IOMMU / Thunderbolt DMA protection, Thunderbolt
       security level, SysRq; optional hotplug trigger (`trigger.on_hotplug`: a new USB,
       Thunderbolt or PCI device while armed).
    7. [x] #8 USB topology (sysfs port path, hubs) and challenge round trip pinned in the
       record at enrolment; compared at arming (`link.topology = off|warn|refuse`, default
       warn); device clock against the host clock while armed (`link.max_lag_ms`); a picture
       of the chain in control. #8/#12 hints in control (enrol in presence, directly in the
       port).
    8. [x] #3 BNO085 fingerprint spike: read FRS 0x4B4B (serial) and 0x74B4 (user record) on
       the devkit (driver FRS read, logged once); if useful: write our own ID into the user
       record at enrolment (a label, not a secret: anyone with SPI access can read/write it).
    9. [x] #5 switch loop: NC switches in series from IO22 to GND, pull-up: high = open =
       motion (reason bit 9 SWITCH), enabled by a CONFIG flag (protocol v9); PCB pads or
       connector after the user's choice.
  - Notes:
    - #1 (power cut + cold boot): by design the motion detection is the guard; memory
      encryption (SME/TME) is the recommended addition. Not caught: a desktop's plug or PSU
      switch pulled without moving the chassis.
    - #7 for the ESP32-C5: enable the glitch detector before the eFuse write protection;
      list every write-protection group before burning.
    - #10 automated test with a rotation plate (slow rotation, gyro auto-calibration).
    - Tamper test on the locked devkit: later (user, 2026-11-30).
  - Results 2026-11-30: devkit on 39d7b51 (protocol v9), docs/hardware-tests.md rows 9-12.
    #3: the devkit's BNO085 has an empty serial record and an empty user record (no factory
    ID). #8: interop "foreign host" / "twin host" now trigger (an authentication failure is
    evidence).
  - Follow-up 2026-11-30 (user: connector; no IO22 on the board; label at first enrolment):
    10. [x] Switch loop on IO11 (MINI-1 pin 21, `CONFIG_PANICOR_SWITCH_GPIO`, devkit: none,
        its IO11 is the BNO NRST wire); J2 JST SH 2-pin (SM02B-SRSS-TB) + R12 1 kOhm in
        design.py, footprint from the KiCad library.
    11. [ ] J2 placement, routing, fab.sh: the connector does not fit the 31.5 mm stick (plug
        pads and holes at x > 73); needs a longer board, KiCad (not installed here) and the
        Freerouting go-ahead. gen_pcb.py has a provisional position.
    12. [x] Sensor label (protocol v10): CONFIG `sensor_label`, STATUS `sensor_label`; the
        device writes it once into the BNO085's empty user record (FRS 0x74B4) and reports it
        at every start; enrolment writes a random one, panicord pins one for older records,
        reconfirm accepts a changed one; another value = refusal (evidence: triggers).
  - Postponed by the user (2026-11-30): J2 placement/routing (step 11), the frozen-sensor
    default (measure at the real location), the devkit switch-loop test (a free GPIO), the
    tamper test.

- [ ] C35. **Move panicor to a separate test machine for the real trigger** (requested
  2026-11-30). The locked devkit can never be enrolled again (NVS erase needs esptool, its
  download mode is off): it trusts only the `~/.panicor` host identity, so that identity and
  the device record move with it, and from then on the test machine is the dongle's only host
  (two hosts with their own records would refuse each other's sessions).
  - Steps:
    1. [x] `host/hwtest/make-kit.sh`: packages (.deb + Arch), the host identity without
       `ca.key` and the Secure Boot keys, the device record, a panicor.toml for /etc/panicor
       (dry run), the udev rule for this dongle's serial, the hwtest tools and the runbook, as
       one tar (0600, it holds `host.key`); `--retire` parks the local record afterwards.
    2. [x] `host/hwtest/install-kit.sh` for the test machine: package, files with root-only
       modes, udev rule, `panicord --check`; `ROOT=` for a trial into a directory.
    3. [x] `docs/test-machine.md`: prerequisites (LUKS test install, a second machine for
       listen.py), transfer, dry run, tuning at the real place, `dry_run = false`, the test
       list (hardware-tests 1.5, 1.7, C34 checks), recovery, firmware updates from there.
    4. [x] Trial: kit built, installed into a directory with `ROOT=`, config valid.
       (2026-11-30: 4.9 MB, both packages, modes root-only, a second install refuses to
       overwrite, `panicord --check` accepts the config, the udev serial matches the dongle.)
    5. [x] On the test machine: install, dry run, setup, real triggers (motion, pull, link
       loss, kill -9, coordinated reboot), lid, power button, power cut after arming
       (hardware-tests.md "Test machine"). The RAM check after a trigger needs a cold-boot rig
       (VM measurements cover it). Finding: closing the lid triggers (lid magnets).
    6. [x] Fixes from the tests: RestartSec=100ms with back-off (kill -9 left 5 s unprotected);
       the tty close no longer hangs on a deaf dongle.
    7. [x] **Deaf dongle after a warm host reboot**: cause found 2026-11-30 (hardware-tests.md
       "Test machine" row 15): a brownout during the host's reboot, at the power-on reset
       GPIO9 (BOOT strap) reads low, the ROM picks USB download mode, which the eFuse
       disables, and restarts in a loop with the latched strap (only a power-on samples it
       again). The earlier trials (USB block reset from the app, reverted) could not help.
       Reproduced with the FTDI's GND connected (row 17): the laptop dips VBUS at every warm
       reboot. A 10 kOhm GPIO9 pull-up on the devkit had no effect (row 18): the chip resets
       during the dip at too low a voltage while EN stays high (the EN capacitor stays
       charged). Fix (the usual one, Espressif's design guidelines recommend a reset IC for
       dipping supplies): voltage supervisor U5 (APX803S-29, 2.93 V, open-drain, ~240 ms) on
       EN in design.py, R1/C5 kept; R13 removed again. Schematic regenerated; layout, ERC/DRC
       with KiCad and the devkit retrofit (a supervisor bodged onto 3V3/GND/EN) open.
       Software fix (row 19): the brownout interrupt puts the chip into deep sleep instead of
       restarting (PANICOR_BROWNOUT_SLEEP, detector at 2.94 V): 4/4 warm reboots passed, on
       in release builds. Without the GPIO9 resistor: 3/3 (row 20); release image 639344a: pass
       (row 22). Done in software. The supervisor U5 was taken out of the design again (user,
       2026-11-30: no need for now); a candidate if deeper or longer dips show up.
    8. [x] **Test machine reboot hung in the shutdown hook** (row 16, twice): it stopped between
       "page cache dropped" and "keys wiped": the hook's own code pages, evicted by the cache
       drop, were read back from the suspended root. Fixed: mlockall() first (HISTORY.md);
       3 reboots without a hang on the test machine (row 21).
  - Open: which distribution the test machine runs; SSH access for running the tests from
    here (optional).

- [x] C36. **Suspend and the power button while armed** (requested 2026-11-30 after the
  test-machine lid and power-button tests). Goal: an armed machine never sleeps with the keys in
  RAM, and holding the power button wipes the keys before the hardware cuts the power.
  - Steps:
    1. [x] `system.inhibit_suspend = true` by default.
    2. [x] The package installs `LidSwitchIgnoreInhibited=no` (logind drop-in in
       /usr/lib/systemd/logind.conf.d; it only acts while a block is held, i.e. while armed).
    3. [x] A suspend that starts while armed despite the block (`systemctl suspend -i`)
       triggers: a systemd-sleep hook (`panicorctl sleep-hook pre`) asks panicord over the
       control socket (`suspend`) and waits; panicord fires (reason "suspend while armed").
    4. [x] Power button: released within 1 s = coordinated power-off (as now); still held after
       1 s = trigger (reason "power button held"), before the controller cuts the power (~4 s).
    5. [x] Tests (press tracker, ctl suspend in the simulated-device tests), docs, runbook.
    6. [x] On the test machine (hardware-tests.md rows 28-32): the ThinkPad's ACPI power
       button reports press and release 15 us apart, so a hold is invisible to the OS; the
       held-button trigger only helps on buttons with a real release. Decided by the user: the
       power button stays a coordinated power-off; panicord stays armed through it (verified:
       motion during a 90 s shutdown powered off at once). Residual: holding the button until
       the controller's cut (~4 s) during a slow shutdown leaves the keys in RAM. Suspend
       while armed: `systemctl suspend -i` is refused by systemd 262 (polkit); starting
       systemd-suspend.service directly is caught by the sleep hook, the trigger runs 12 ms
       before the suspend entry (rows 31-32).

- [x] C37. **The power button always triggers while armed; the dongle's USB identity**
  (requested 2026-11-30). The ThinkPad's ACPI button hides a hold (C36), so a long press could
  cut the power during a coordinated shutdown with the keys in RAM. Decided by the user: every
  press while armed triggers; the coordinated power-off is only `panicorctl poweroff/reboot`
  (root, e.g. over an authenticated SSH session).
  - Steps:
    1. [x] powerkey: trigger on the press (value 1); the short/held tracker goes again.
    2. [x] Docs (README, hardening.md, test-machine.md), tests.
    3. [x] Evaluate: can the dongle present itself as "panicor" (VID 0x0906, PID 0x3010, user
       2026-11-30) with its firmware version instead of Espressif's "USB JTAG/serial debug
       unit"? Not on the ESP32-H2 or C5: the USB Serial/JTAG controller is fixed-function
       hardware (ESP-IDF docs), descriptors in silicon, no USB OTG on either chip. Options: a
       USB-UART bridge with programmable descriptors (e.g. CP2102N, FT230X) and the link over
       UART; a chip with USB OTG and an ECDSA peripheral (ESP32-P4: too large); host side
       only: udev properties (ID_VENDOR/ID_MODEL "panicor", the by-id name). Not pursued for now.
    4. [x] Ctrl-Alt-Del while armed triggers too (user 2026-11-30: a keyboard is physical
       access); `ctrl-alt-del.target` → `panicorctl ctrl-alt-del` → control socket
       `ctrl-alt-del` (like the sleep hook's `suspend`), reason 23; not armed: reboot.
    5. [x] On the test machine (hardware-tests.md rows 33-35): Ctrl-Alt-Del armed → trigger,
       not armed → reboot; the power button triggers (row 36; a firm press moves the dongle
       and the motion trigger fires first, rows 34).
  - USB identity: none of the options for now (user 2026-11-30).

- [x] C38. **panicorctl as the guided application: wizard, Standard/Expert, standard locations**
  (requested 2026-11-30). Concept: [docs/control-concept.md](docs/control-concept.md) — goals,
  standard locations, the 12 wizard steps, Standard/Expert, dashboard sections, the setting
  presentation (effect / protects / costs / recommendation), the remaining commands, rules,
  phases. Supersedes the first proposal (paths only).
  - Steps (the concept's section 9):
    1. [x] Defaults and standard locations: `device = /dev/panicor`, PKI paths in /etc/panicor
       (CA only if ca.crt exists), empty `device_identity` = the only record;
       panicor-provision `--dir` /etc/panicor, `--port` /dev/panicor or the only Espressif
       port; the unit without `--config`. (Its code is already a library; the binary goes in
       phase 4.)
    2. [x] Setting model: every key of panicor.toml (also device, PKI, dm_crypt, mlock, paths)
       with title, section, level, effect, protects, costs, safer direction, recommendation
       per machine (`control/machine.rs`: DMI chassis, battery, watchdog, init_on_free);
       cards in their sections (new section Physical access); Standard/Expert (x, remembered
       in /etc/panicor/control.toml; changed Expert values stay visible, marked); a change
       that lowers protection needs a typed yes.
    3. [x] Wizard (`control/wizard.rs`): the twelve steps, progress read from the system
       (decision step done = its Standard values written in panicor.toml), Enter = the
       recommendation, s/b/q, several values written in one confirmed change, a weaker
       choice than recommended needs yes; machine profile correctable (`control/prefs.rs`,
       control.toml); `panicorctl` without arguments = control (read-only without root), an
       incomplete setup opens the wizard first; Overview step "Setup wizard (n open)"; a new
       panicor.toml holds only `dry_run = true`.
    4. [x] Device operations in panicorctl, in-process: the provisioning commands moved into
       the library (`panicor-provision/src/cli.rs`, output and questions on the given
       streams); panicorctl calls them (identity, enrol + udev rule, reconfirm, firmware
       update and the dongle's state with panicord stopped meanwhile, Expert: signing keys,
       prepare, bootloader). Enrolment no longer copies values into panicor.toml (defaults).
       Expert steps are never the recommendation. The panicor-provision binary stays until
       phase 6: the VM test, run-interop.sh, secure.sh and the runbook still call it.
    5. [x] Events (`control/events.rs`, from panicord's journal: armings, triggers, would-be
       triggers of a dry run, failed armings, refusals, disarms; the dry run's time and its
       would-be triggers, shown in Events and before Protect for real). Maintenance
       (`control/maint.rs`): kit export (identity without ca.key/signing keys, records,
       panicor.toml in dry run with standard paths, udev rule, SHA256SUMS; tar 0600; optionally
       park the records here) and import (member list checked: only kit names, no links, no
       `..`; checksums; a different host.key or record only with `replace`; an existing
       panicor.toml kept, the kit's as panicor.toml.kit), removal (package removed, identity and
       records kept). host/hwtest/make-kit.sh and install-kit.sh go with the docs (phase 7).
    6. [x] `panicorctl setup --answers FILE` (`control/setup.rs`): level, profile, identity,
       enrolment (+ udev rule unless `udev_rule = false`), the recommendation of every wizard
       decision (`recommendations = true`), explicit values (a weaker one than recommended is
       reported as WARNING), init_on_free, enable, protect; irreversible only with
       `confirm_irreversible = true`; unknown keys refused. The VM test sets up with it (Arch
       --coord 42/42). Decided differently from the concept: panicor-provision leaves the
       package but stays in the repository as a developer and test tool — run-interop.sh tests
       the provisioning protocol with its variants (wrong CA, re-enrolment, update rollback,
       bootloader) and secure.sh updates development boards; replacing that would mean
       rewriting the interop test in Rust. Found on the way: the identity lookup in control
       now goes through the system root (`Env::identity`); `detection.frozen_ms` is no longer
       recommended blindly (2000 ms triggered on the quiet simulated sensor): off until the
       tuning measured the place.
    7. [x] Docs: README (install, First use = `sudo panicorctl` with the wizard, the
       dashboard, `setup --answers`), hardening.md (release procedure in panicorctl, Expert),
       test-machine.md (kit export/import in Maintenance, reconfirm and firmware update in
       panicorctl); host/hwtest/make-kit.sh and install-kit.sh removed. VM tests (setup with
       --answers): Arch and Debian --coord 42/42 each. Installed on the test machine
       (2026-12-01): identity and the enrolled dongle recognised as done, no re-enrolment
       offered.
  - Decided (concept section 10): name `panicorctl`, `setup --answers`, dry run recommended
    (5 min), removal keeps identity and records.

- [x] C39. **Full-screen wizard as designed; panicorctl in its own crate** (requested
  2026-12-01; seven pages)
  - Goal: the setup wizard as full-screen pages in the overview's frame (header, progress rail,
    grouped rows with dot leaders and the recommendation mark, a details box for the row under
    the cursor, key footer), values changed in place, everything written once on the review
    page; the detection page as drawn (three phase cards, proposal old → new with margins).
    No TUI library: the existing `control/term.rs` (std + libc).
  - Steps:
    1. [x] `panicorctl` (and the control module) in its own crate `host/crates/panicorctl`:
       the daemon no longer links the provisioning library and its certificate crates
       (panicord: 25 external crates instead of 33).
    2. [x] Page model: page → sections → rows (kind: info, choice, toggle, number, action),
       pending values per page, drawn by one renderer; line mode (`--lines`) keeps working.
    3. [x] The seven pages: This machine, Identity and dongle, Detection, Protection rules,
       Hardening, Review and dry run, Protect for real.
    4. [x] Detection page: the three tuning phases as cards with timers and sparklines, the
       proposal as old → new with its margin, close calls marked.
    5. [ ] Tests (page model without a terminal: every page fits 60–120 columns, pending until
       the review, yes/protect typed, in-place edits checked; apply never runs system commands
       outside the live system), docs (README), test machine.
       Implemented: `control/frame.rs` (styled spans, dot leaders, rail, details box, footer),
       `control/wizui.rs` (pages, pending values, apply/protect), the tuning screen in the
       same frame (`tune::render`).
    6. [x] The Overview (`control/ui.rs`, the start screen once setup is complete) in the same
       frame: header (host, level, profile, armed/dry run), rail = the sections with their
       state marks, content = the section's steps as rows with dot leaders and state, details
       box for the row under the cursor, key footer; the line mode stays.
    7. [x] Build identity visible: the header shows version + git commit (`build.rs` reads it
       from git; `PANICOR_COMMIT` overrides it), so an installed build can be told apart from an older 0.1.0.
  - Then: the same TUI design for kira's control: done 2026-12-01 in go-tui-slim `feat/panicor-design` (panel frame) and kira `feat/control-design` (kira PLAN.md).

- [x] C40. **Firmware on the ESP32-C5 devkit** (requested 2026-12-03; plan, then flash: first
  without eFuses, then with the eFuse device key)
  - Goal: the firmware builds for `esp32c5` and runs on the new devkit with the BNO085
    breakout; first with the software key (nothing burnt, erase-flash undoes everything),
    then with the device key burnt into an eFuse key block by `enroll --burn-ecdsa-key`. On
    the C5 the public key comes from the ECDSA peripheral itself (`psa_export_public_key`,
    `SOC_ECDSA_SUPPORT_EXPORT_PUBKEY`), not from NVS.
  - Board (checked read-only 2026-12-03): ESP32-C5HF4 rev v1.0, 4 MB embedded flash, 48 MHz
    crystal (C5 devkit 1), all eFuses factory-fresh (KEY0-5 unused, Secure
    Boot / flash encryption off). Pins on the board: 5V, GND, 3V3, IO1-IO10, RX (IO12),
    TX (IO11), IO15.
  - Wiring (sensor-wiring.md, new C5 devkit section): SCK IO6, MOSI IO1, MISO IO8, CS IO10,
    INT IO9, NRST IO15, PS0/WAKE RX (IO12), PS1 3V3, mesh = wire IO4-IO5, console TX (IO11).
    Free on purpose: IO2, IO3, IO7 (strapping; IO2 also selects the crystal), IO13/IO14 (USB).
  - Steps:
    1. [x] `board.h`: C5 block (pins above, mesh IO4/IO5, NRST GPIO always present, no LED,
       no switch loop). Kconfig: `PANICOR_DEVKIT_BNO_RST_GPIO` / `PANICOR_SWITCH_GPIO` also
       for the C5 (range up to 28).
    2. [x] `sdkconfig.defaults.devkit-c5` (was .c5): target esp32c5, NRST GPIO 15, no switch loop, no eFuse
       tamper marker (devkit). Radios stay off (no Wi-Fi/BT/802.15.4 init).
    3. [x] `keystore_ecdsa.c`: on chips with `SOC_ECDSA_SUPPORT_EXPORT_PUBKEY` the public key
       is exported from the eFuse key (no NVS copy, `ks_adopt_public_key` refuses: the host
       never needs SET_PUBKEY there); the BLOCK9 exclusion only where
       `SOC_EFUSE_BLOCK9_KEY_PURPOSE_QUIRK` is set. The H2 path (option B) stays unchanged
       for the locked H2 devkit; protocol unchanged.
    4. [x] Build both targets (H2 build must stay byte-for-byte the same in behaviour; the
       linux-device interop build unchanged), fix what the C5 compile shows (secinfo eFuse
       fields, usb_link LL calls).
    5. [x] Phase 1, no eFuses: build with `sdkconfig.defaults.swkey`, `esptool erase-flash` +
       flash, check the console (UART TX via the FTDI), `panicor-provision info`
       (Software, empty), a session with the sensor (SHTP reset, reports), enrol with the dev
       CA `~/.local/share/panicor-hw` into a separate record dir, dry-run arm, move it.
    6. [x] Phase 2, eFuses (decided 2026-12-03: device key + Secure Boot v2 + flash
       encryption in development mode, as the H2 devkit before its lockdown):
       `secure.sh` for the C5 (chip from the env file, board defaults per chip, one env file
       per board via `PANICOR_ENV`), RSA-3072 dev signing key of `~/.local/share/panicor-hw`.
       Order (ESP-IDF 6.1.1 `esp32c5/*_secure_features.c`): the first secure boot burns
       WR_DIS_RD_DIS, after which no read-protected key block can be added, so the device
       key comes first (as on the H2). The WR_DIS group of DIS_ICACHE (JTAG, DIS_USB_JTAG,
       DIS_DOWNLOAD_MANUAL_ENCRYPT, ...) stays writable: SECURE_BOOT_ALLOW_JTAG selects
       SECURE_FLASH_SKIP_WRITE_PROTECTION_CACHE, so a later release lockdown stays possible.
       The C5 has no power-glitch eFuse.
       a. plain eFuse-backend build, erase-flash + flash, enrol with `--burn-ecdsa-key` (KEY0,
          purpose ECDSA_KEY, read-protected); the exported public key matches the certificate.
       b. eFuse-backend Secure Boot build signed, `secure.sh flash-first dev`: the first boot
          burns SECURE_BOOT_EN, the key digest, the flash encryption key, SPI_BOOT_CRYPT_CNT=1,
          DIS_DIRECT_BOOT, SPI_DOWNLOAD_MSPI_DIS, WR_DIS_RD_DIS.
       c. enrol again (erase-flash cleared NVS; the key is read back from the hardware),
          sessions after a reset, a signed update over the link.
    7. [x] Docs: sensor-wiring.md (C5 devkit), hardware-tests.md (C5 results), TODO.md (option
       B on the C5 done; dropping SET_PUBKEY from the protocol waits until the H2 is retired).
  - Not in this step: release lockdown (TODO.md: decide the glitch detector first), the C5
    recovery bootloader, the PCB respin, the LP-core mesh check.
  - Decided 2026-12-03: wired as above incl. the IO4-IO5 mesh wire; phase 2 = key + Secure
    Boot + flash encryption (dev); enrol with the dev CA `~/.local/share/panicor-hw`.
  - Done 2026-12-03 (results: docs/hardware-tests.md). C5 and H2 on equal terms (user,
    2026-12-03; default C5): `sdkconfig.defaults` names the C5 as the target, the devkit files
    `devkit-c5` / `devkit-h2` name their board (`PANICOR_BOARD`, the build stops on a
    mismatch), `secure.sh` needs `PANICOR_CHIP` and keeps builds per chip
    (`build-secure-<mode>-<c5|h2>`), the bootloader offset comes from the build. Open (TODO.md):
    anti-DPA / constant-time eFuses before a C5 release board's first secure boot; release flow
    (`prepare`, panicorctl) for the C5.

- [ ] C41. **Highest possible security on the C5 (and the H2), no eFuse burning yet** (requested
  2026-12-04; research: ESP-IDF master/release branches, C5 errata, advisories AR2026-001/-006)
  - Goal: everything that raises security without burning eFuses now; a reviewed eFuse
    sequence for C5 release boards; features that need a newer chip revision are built in too
    (own dongles will be ordered with the latest revision), switched by the minimum chip
    revision of the build.
  - Findings (2026-12-04): Key Manager/HUK (and with it XTS-AES-256) withdrawn by Espressif on
    the C5 (a7b29bfda9, "needs further design changes"), HUK-576 on v1.0 (fixed v1.2); ECDSA
    Secure Boot accepts invalid signatures in the ROM (AR2026-006, v1.0 and v1.2): RSA-3072
    stays; the runtime ECDSA (PSA driver) has the workaround in 6.1.1; XTS-AES pseudo rounds at
    LOW are bypassed by CPA (AR2026-001): HIGH + XTS clock randomisation; the DPA/constant-time
    eFuses share WR_DIS bit 14, which ESP-IDF's app start sets on Secure Boot builds.
  - Steps:
    1. [x] a. ESP-IDF release/v6.1 head (C5 crypto fixes after 6.1.1: ECDSA/MPI lock, public
       key coordinate and scalar range checks, key revocation via PSA) as a second install
       `~/esp/esp-idf-v6.1` (6.1.1 stays for reproducing the locked H2's builds); build both
       chips, `make` core tests, run-interop.sh, sessions on the C5; bootloader version 3 if
       the bootloader changes (`BOOTLOADER_PROJECT_VER`); secure.sh/IDF_EXPORT default.
       Done 2026-12-04, unified (user: "no mixtures on code states"): one pinned ESP-IDF state
       `v6.1.1-382-g1c8a2feb` (release/v6.1 1c8a2feb, 2026-11-29) in `firmware/idf-version`;
       `idf-pin.cmake` stops device and interop builds with any other ESP-IDF; secure.sh
       defaults to `~/esp/esp-idf-v6.1`; bootloader version 3. Fixed on the way: the interop
       build (esp_brownout.h only with PANICOR_BROWNOUT_SLEEP, broken since C35; tf-psa-crypto
       link order on the linux target). Results: core tests pass, run-interop.sh 52/52, H2 and
       C5 builds, C5 runs app + bootloader 3 (update over the link), arming 1.36-1.37 s,
       50 frames/s. Open: the locked H2 devkit still runs the ESP-IDF 6.1.1 app and bootloader 2.
    2. [x] b. Anti-DPA in software at HIGH (`ESP_CRYPTO_DPA_PROTECTION_LEVEL_HIGH`, C5 and H2,
       no eFuse); measure the cost (TLS handshake, arming time, 100 Hz telemetry).
       Measured on the C5 (ESP-IDF 6.1.1, 3 dry-run armings each): LOW authenticated 0.28 s,
       armed 1.34 s, 50 frames/s; HIGH 0.28 s, 1.36-1.37 s, 50 frames/s (+25 ms).
    3. [x] c. Everything ready so the next C5 that is burnt gets the higher security (user,
       2026-12-04: "prepare everything"; nothing burnt on the devkit):
       1. [x] Side-channel eFuses at the first secure boot (C5, secure-dev and release):
          the bootloader burns XTS pseudo rounds HIGH (`SECURE_FLASH_PSEUDO_ROUND_FUNC`,
          strength HIGH); ESP-IDF's app start burns ECC_FORCE_CONST_TIME
          (`ESP_CRYPTO_FORCE_ECC_CONSTANT_TIME_POINT_MUL`) and does NOT set WR_DIS bit 14
          (`SECURE_BOOT_SKIP_WRITE_PROTECTION_SCA`); the firmware (new `secfuse.c`, decision
          in panicor_core with host tests) then burns SEC_DPA_LEVEL 3 and XTS_DPA_CLK_ENABLE
          (no ESP-IDF code burns them, AR2026-001) and only then sets WR_DIS bit 14. Only with
          Secure Boot on; a group already write-protected (this devkit) is left alone.
       2. [x] Recovery bootloader (C5): `BOOTLOADER_RECOVERY_ENABLE`, region 0x3F0000 (64 KB,
          outside the partition table, encrypted like the primary). First secure boot: copy
          the running primary bootloader there, read back, then burn
          RECOVERY_BOOTLOADER_FLASH_SECTOR. Bootloader update: recovery first, then primary,
          each read back: a power loss during either copy leaves one valid bootloader.
       3. [x] Bootloader anti-rollback (C5): `BOOTLOADER_ANTI_ROLLBACK_ENABLE`,
          `BOOTLOADER_SECURE_VERSION` 0 (raise for security fixes, 4 steps in eFuse). The
          firmware burns BOOTLOADER_ANTI_ROLLBACK_EN once the recovery copy exists, raises the
          eFuse version only to the version of the bootloader that is running, and refuses a
          bootloader update below the eFuse version (the ROM would not boot it).
       4. [x] Release flow for the C5: `panicor-provision prepare` / panicorctl accept a blank
          ESP32-C5 (chip id and minimum revision from the image header against the chip,
          bootloader offset 0x2000), as for the H2.
          FOUND 2026-12-04 (both chips): the first secure boot burns WR_DIS_RD_DIS, so the
          `enroll --burn-ecdsa-key` after `prepare` cannot read-protect a new key: a fresh
          release board could never get its device key (the locked H2 had its key before).
          New order in `prepare`: blank check -> C5: SEC_DPA_LEVEL 3, XTS_DPA_CLK_ENABLE,
          ECC_FORCE_CONST_TIME by espefuse (the release build cannot skip ESP-IDF's
          write protection of that group: the option is in the insecure menu) -> key stage
          (plain eFuse-backend image, GENKEY with burn, public key stored for the H2's
          `--ik-public`) -> signed release set, first boot -> security report; `enroll` as
          usual. `secure.sh export release` also exports the key-stage set.
       5. [x] `docs/c5-release.md`: the whole eFuse sequence of a C5 release board in order,
          with every WR_DIS group, what burns it (bootloader, ESP-IDF app start, our
          firmware, host) and what the devkit taught us.
       Verification: builds, core tests, interop; on hardware only on the next board that is
       burnt (or on this devkit if the user allows the recovery/anti-rollback eFuses here).
       Done 2026-12-04 (f7a8507): side-channel burns by `prepare` (release; ESP-IDF's skip
       option exists only in the insecure menu) and by the firmware (development builds);
       recovery and anti-rollback in the firmware; `prepare` for both chips with the key stage;
       tests: core 1700 checks, host 219, interop 52/52 (no change in the linux build's paths),
       `prepare` against the real devkit refused v1.0 before burning. On hardware 2026-12-04
       (C5 devkit 2, hardware-tests.md): key stage, firmware eFuse burns
       in the right order, recovery copy and sector, anti-rollback, bootloader update through
       the recovery slot — all pass. Open: the ROM loading the recovery bootloader for real;
       a C5 release first boot via `prepare` (needs chip v1.2+).
    4. [x] d. Built for the newest chip revision: C5 release images require revision v1.2
       (`ESP32C5_REV_MIN_102`: HUK-576 fixed; v1.3 when the ordered chips are v1.3); the
       release flow refuses an older chip before burning. Key Manager / XTS-AES-256 and ECDSA
       Secure Boot are not offered by ESP-IDF for any revision yet (withdrawn / AR2026-006):
       documented with the switch points, enabled when Espressif releases them.
    5. [ ] e. ESP-TEE evaluation (later): on the C5 the eFuse ECDSA key stays reachable from the
       normal app, attestation not certified for the C5; needs an HMAC eFuse block.
  - This devkit (C5 devkit 1) cannot get the eFuse anti-DPA/constant-time settings
    (locked off) and has no usable Key Manager (chip v1.0): a release-grade test needs a fresh
    C5, ideally the newest revision.

- [x] C42. **Drop the ESP32-H2** (requested 2026-12-04: "do not care any longer"; development
  mode covers hardware and protocol, AGENTS.md)
  - Goal: one chip, the ESP32-C5, in firmware, build tools, host and docs; the H2-only protocol
    parts (option B) removed with a protocol version bump. The frozen update mode is untouched.
  - Reasons: no public-key export (option B: SET_PUBKEY, status 6, `--ik-public`, NVS copy of
    the public key, prepare's key file), no recovery bootloader and no bootloader anti-rollback
    in ROM, the brownout ROM loop, surprising eFuse write-protection groups, two code paths
    everywhere.
  - What breaks (accepted): the locked H2 devkit gets no new firmware and does not talk to
    hosts with protocol v11 (it stays on v10); the H2 PCB design in `hardware/gen` is obsolete
    until the C5 PCB (separate step, C43).
  - Steps:
    1. [x] Protocol v11: SET_PUBKEY (0x07) and status 6 removed; INFO eFuse bit 13
       (ECDSA_FORCE_USE_HARDWARE_K, H2 only) reserved; docs/protocol.md, test vectors, both
       codecs, the simulator (no "H2-like" device), interop.
    2. [x] Firmware: C5 only (board.h, Kconfig, keystore without option B, provision.c,
       secinfo/secfuse/update_ota without H2 branches); the `.esp32c5` defaults merged into
       their base files, `devkit-h2` removed; the linux interop build uses the C5 map.
    3. [x] Build tools: secure.sh without PANICOR_CHIP (build dirs `build-secure-<mode>`),
       secure.env = the C5 devkit; led-on test without the H2.
    4. [x] Host: prepare C5 only (no key file), enroll without `--ik-public`, panicorctl texts;
       records keep `ik_public` (the device's public key, for audits).
    5. [x] Docs: README, sensor-wiring (C5 devkit only; PCB pin table marked as the old H2
       board), hardening, CONCEPT, battery-variant, physical-attacks, TODO/TODO-SEC; history
       in hardware-tests.md stays.
    6. [x] Tests: core, host, interop, builds.
  - Then C43: the PCB for the ESP32-C5 (module choice, pin map, `design.py`, layout).

- [x] C43. **PCB for the ESP32-C5** (requested 2026-12-04, done by a subagent in its own worktree,
  merged 1d766da): ESP32-C5-MINI-1-N4 (orderable; radio unused, so ground and the tamper mesh
  run under the antenna), 29.5 x 16.0 mm, 4 layers, routed with Freerouting 2.6.0, ERC/DRC
  clean, mesh 90.7 % of the module region (85 % under the BNO085). Pin map in
  `hardware/README.md` and `firmware/main/board.h` (PCB default, devkit via
  `CONFIG_PANICOR_BOARD_DEVKIT`). Bare ESP32-C5HF4 evaluated (`hardware/bare-chip-evaluation.md`,
  ~22 mm, not built). Open: human review (checklist in hardware/README.md), plug vs 1.6 mm board.
  Decided 2026-12-04 (user): stay with the ESP32-C5-MINI-1-N4 (order it, chip v1.2+); fallback
  WROOM-1U-N4; never an `R` variant (external flash, IO15 taken); table in hardware/README.md.
  - Done 2026-12-04 (ce96c41, 3bc3254, eddee2b + docs): protocol v11 (only the three HELLO
    vectors changed; update mode byte-identical); firmware, tools, host and docs C5 only, also
    without the unverified ESP32-C6 fallback; the H2's settings and eFuse history moved to
    `~/.local/share/panicor-hw/h2-history`. Tests: core 1700 checks, host 219, interop 52/52,
    all builds without warnings. The PCB (C43) runs as a separate task in its own worktree.

- [x] C44. **No accidental or evil downgrade** (requested 2026-12-04 after the recovery
  bootloader test on the second devkit passed: ROM "PRIMARY - FAIL", recovery loaded and
  verified, system ran, primary repaired by a normal bootloader update)
  - Today: app updates refuse a lower *secure version* only (an older build with the same
    secure version is accepted); the old image stays in the other OTA slot after a confirmed
    update; bootloader updates refuse a lower bootloader version and a lower anti-rollback
    version, but `BOOTLOADER_SECURE_VERSION` is 0 everywhere, so the ROM still boots every
    older signed bootloader; development boards keep ROM download mode (anyone with USB can
    write old signed images there; release boards have it off).
  - Steps:
    1. [x] App version order: a monotonic firmware build number in the image (app description
       version, set from `version.h` + build counter); the device refuses an update that is not
       newer than the running image, the host refuses one older than what it installed (device
       record), as for the bootloader. The frozen update mode is unchanged (the check reads the
       staged image).
    2. [x] After a confirmed update, erase the inactive OTA slot (C30d.2): no older signed app
       left on the chip; a forced slot switch only finds "no valid image".
    3. [x] Bootloader anti-rollback in use: `BOOTLOADER_SECURE_VERSION` 1 with the next
       bootloader (ESP-IDF's 4 steps: raise only for bootloader security fixes); the firmware
       raises the eFuse once that bootloader runs, so the ROM refuses every earlier bootloader,
       primary and recovery alike.
    4. [x] Self-heal: when the dongle runs from the recovery bootloader (primary broken), it
       reports it (log, INFO bootloader version from the running slot) and rewrites the primary
       from the verified recovery copy.
    5. [x] Host minimum versions per dongle (C30d.3): `panicord` refuses to arm below them.
    6. [x] Tests on the second devkit (burns ONE bootloader anti-rollback bit, 3 left): install
       bootloader v4 with secure version 1 (recovery + primary), eFuse raised to 1; an update
       with the old bootloader refused by the dongle; the old bootloader written into the
       primary over USB (download mode) -> the ROM refuses it and boots the recovery; an older
       app image refused; after a confirmed update the other slot is empty. Docs: hardening.md,
       c5-release.md.
  - Done 2026-12-04 (9e474ba, 616cc9c, 645ec88; hardware-tests.md): build numbers
    "1.0.0+<commits>.g<hash>" checked by dongle and host (record `firmware_build`); previous
    image erased after confirmation; bootloader 4 with anti-rollback version 1, eFuse raised to
    1 on the second devkit (3 steps left); the ROM refused a validly signed older bootloader and
    started the recovery copy; self-heal rewrites such a primary. Step 5 reduced: the host
    refuses older builds when updating; panicord cannot check the build at arming (STATUS
    carries only major.minor.patch, no STATUS change for now). Remaining downgrade paths:
    development boards keep ROM download mode (anyone with USB can write old signed images; the
    ROM still refuses bootloaders below the eFuse); app images with the same secure version are
    refused only by our update path, not by the bootloader — raise `SECURE_VERSION` for app
    security fixes.

- [ ] C45. **Remaining hardening; a locked-down development profile; ready for chip v1.2**
  (requested 2026-12-04)
  - Goal: everything that can still be hardened is implemented: release boards get it all,
    development boards get it too except what development needs (reflashing over USB,
    diagnosis) — and that remains possible only in a controlled way. Builds and tests are
    ready for chip revision v1.2 (the ordered modules).
  - Steps:
    1. [x] Secure Boot fast wake: check whether the ROM skips the full Secure Boot check on a
       deep-sleep wake (we sleep on brownouts); if so burn `SECURE_BOOT_DISABLE_FAST_WAKE`
       (only that bit: its write-protection group 18 also holds `SECURE_VERSION`, which must
       stay writable) — release and development.
    2. [x] ROM messages off on release boards (C31): `DIS_USB_SERIAL_JTAG_ROM_PRINT`,
       `UART_PRINT_CONTROL` — in `prepare` or the first boot; development keeps them.
    3. [ ] Development profile "locked": secure download mode (`ENABLE_SECURITY_DOWNLOAD`)
       instead of the open ROM download mode — check first that encrypted development flashing
       and our test steps still work with it; JTAG off for good; flash encryption stays in development mode; ROM messages stay on.
    4. [x] Memory protection: check that PMP / IDRAM split and the other ESP-IDF protections
       are on in all builds; evaluate `HYS_EN_PAD` (pad input hysteresis, glitch robustness).
    5. [ ] Chip v1.2: a development configuration with the minimum revision v1.2 (same images
       as the release), the revision-dependent ESP-IDF workarounds checked; when v1.2 boards
       arrive: the C41/C44 test sequence (key stage, hardening eFuses, recovery bootloader,
       downgrade attempts) on one, the full release flow (`prepare`) on a second.
    6. [x] Docs: c5-release.md (sequence, write-protection groups), hardening.md.
  - Every step that burns eFuses: listed first, tested on the second devkit
    (C5 devkit 2) where possible, only with the user's go.
  - Then: ESP-TEE (C46).
  - Implemented 2026-12-04 (pc_harden + secfuse, unit-tested, nothing burnt yet):
    1. the C5 ROM has fast wake (`ESP_ROM_SUPPORT_SECURE_BOOT_FAST_WAKEUP`); ESP-IDF never
       burns the bit; `PANICOR_HARDEN_NO_FAST_WAKE` (default y; off in harden-devkit until the
       user's go). 2. `PANICOR_HARDEN_ROM_PRINT_OFF` in the release defaults. 3. profile
       `sdkconfig.defaults.locked` (`PANICOR_HARDEN_SECURE_DOWNLOAD`, `_JTAG_OFF`); ESP-IDF
       burns these only at the first secure boot, so the firmware does it for boards secured
       before. Found: secure download mode also blocks encrypted writes (`esptool --encrypt`),
       so a locked board is updated only over the link. JTAG: off for good, no
       re-enabling (user, 2026-12-04; an HMAC unlock token is a fixed secret outside the chip,
       a CA signature around it adds nothing, and its key block is needed by the TEE).
       Corrected the same day: a JTAG key block stays free (KEY5), and a CA signature does
       help when the token is stored on the dongle. Unlock variants (passphrase, CA
       signature, both) recorded in docs/jtag-unlock.md, not decided.
       4. PMP/IDRAM split, memory protection, hardware stack guard and stack protector
       on in every build; input hysteresis per pin in software (no `HYS_EN_PAD` eFuse).
       5. `sdkconfig.defaults.rev12` builds; tests wait for v1.2 boards.
  - Decided 2026-12-04 (user): the second devkit gets the full locked profile (fast wake off,
    USB JTAG off, secure download mode), but only after the update path handles TEE images
    (C46 step 4): a locked board can be updated only over the link, so that path must be
    final first. Until then nothing of C45 is burnt.

- [ ] C46. **ESP-TEE: keys and attestation in the trusted execution environment** (requested
  2026-12-04, after C45)
  - Goal: a software attack on the running app (a bug in TLS, USB link or protocol code)
    cannot take any key away: the epoch key (EK) and optionally the identity key live in the
    TEE's secure storage and are used only through it; attestation tokens let the host check
    which firmware runs. Physical attacks (Secure Boot glitching, eFuse readout) are out of
    scope as before.
  - Facts (ESP-IDF 6.1 docs/code, 2026-12-04): TEE 1.1.x; secure storage (P-256/P-384, AES)
    encrypted with keys from an HMAC_UP eFuse block (release) or a built-in key (development);
    mbedTLS signs through it (`MBEDTLS_TEE_SEC_STG_ECDSA_SIGN`); attestation tokens (EAT);
    TEE updates with rollback; partitions `tee_0` (>= 192 KB), `secure_storage` (64 KB), for
    updates `tee_1` + `tee_otadata`; ~52 KB RAM. On the C5 the default APM configuration leaves
    the ECDSA peripheral (our eFuse IK) reachable from the app; the attestation PSA
    certification ID is a placeholder for the C5.
  - Decided 2026-12-04 (user): the frozen update mode may be extended for TEE images. Rule
    kept as far as possible: new messages or stages only, the existing update messages and
    their golden vectors unchanged (older dongles and hosts keep working).
  - Steps:
    1. [x] Partition layout with the TEE (app slots shrink from 1.75 MB; the app is ~530 KB),
       TEE memory sizes; build with `SECURE_ENABLE_TEE`, secure storage in development mode.
       Done 2026-12-04 (build only): `partitions-tee.csv` (tee_0/tee_1 256 KB each at
       0x20000, tee_otadata, secure_storage 56 KB, nvs/nvs_keys/otadata, ota_0/ota_1 1.56 MB
       at 0xC0000/0x250000; recovery bootloader stays at 0x3F0000), profile
       `sdkconfig.defaults.tee`; the project lists `esp_tee` and `tee_sec_storage`. Sizes:
       TEE 192 KB, app 512 KB, bootloader 48 KB. Not on hardware yet: changing the layout
       needs a full reflash (NVS moves → re-enrolment) and a TEE-aware bootloader in the
       recovery slot too (an old recovery bootloader would start the app without its TEE).
       On hardware 2026-12-04 (second devkit, `secure.sh reflash dev`, nothing burnt): the
       bootloader loads and starts the TEE, secure storage runs in development mode, the app
       starts. With flash encryption the blank OTA data of app and TEE must be written
       encrypted (an erased sector decrypts to garbage: "Both tee_otadata sectors are
       invalid"). Enrolment fails: exporting the eFuse device key's public key through the
       ECDSA peripheral never yields a result from the app (REE) under the TEE, and ESP-IDF's
       driver retries forever (task watchdog). So the app cannot use the eFuse key next to
       the TEE: step 2 must route the device key (export, sign) through a TEE service — which
       is the shielding wanted anyway. Until then the devkit is not enrolled (reflash the
       non-TEE build to get it back).
    2. [ ] (in progress 2026-12-04) EK in the TEE: generated per epoch in secure storage, TLS signs through it; the
       epoch-key challenge answered through it. IK: stays in the eFuse ECDSA block, used only
       through a custom TEE service (public key export, sign) — the app cannot drive the
       ECDSA peripheral with it under the TEE (seen on hardware).
       Done so far: component `panicor_tee` (services 210 IK public key, 211 IK certify:
       only a P-256/ecdsa-with-SHA256 TBSCertificate whose subject key is IK or the TEE's EK;
       DER walk `pc_tbs.c` host-tested), `keystore_tee.c`, `ks_sign_hash` replaced by
       `ks_certify` in all backends, EK in the TEE's secure storage (`epoch.c`), SPI1 flash
       isolation, TEE logging off. On the devkit: the IK service works (public key, GENKEY);
       the hang of TEE calls is solved (ESP-IDF's SPI driver leaves its source asserted on the
       "invalid" CPU line, which the TEE still hands to the app: livelock; fix in the BNO085
       driver, details docs/ESP32-C5-TEE-KB.md). On the devkit 2026-12-04: enrolment through
       the TEE (GENKEY, EK in secure storage, IK certificate), TLS 1.3 sessions, 30 s dry-run
       armed with challenges. Builds without the TEE unchanged (interop 52/52).
       Certify policy on the chip (2026-12-04, `CONFIG_PANICOR_TEE_SELFTEST`): foreign P-256
       key → NOT_ALLOWED; SHA-384 / P-384 / junk / bad lengths / pointers into TEE memory →
       INVALID_ARG; stored epoch and identity certificates certified and verified: 0 failures.
       Epoch rotation (NVS erased, TEE key kept, re-enrol): the new epoch key is generated and
       certified (self-test passes after it), but every round ended in a crash right after
       COMMIT: the TEE hands a masked flash-resident interrupt (USB-Serial-JTAG driver) to the
       app during the NVS write (KB 9b). Workaround (user decision 2026-12-04, to be
       replaced when ESP-IDF fixes it — upstream drafts docs/research/espressif-issues.md):
       own IRAM-safe USB transport `usj.c`, GPIO dispatcher in IRAM. Verified: 3 rotations
       (3 new epoch keys, self-test 0 failures, no crash), firmware update over the link,
       35 s dry-run armed. Open: TEE-side brownout handling (KB 9c).
    2b. [x] Brownout under the TEE (requested 2026-12-04; done the same day, KB 9c: own TEE
       handler with the XMC flash reset, tested via self-test, reset reason 9). Facts: the TEE owns the brownout
       detector (the app's esp_brownout_init is skipped); interrupt mode is forced by
       SPI_FLASH_BROWNOUT_RESET_XMC (our C5 has XMC flash); the TEE's handler resets the chip
       but does not send the XMC flash reset that stops a running erase/program (ESP-IDF
       "TODO"), so a brownout during an update, NVS write or the scrub erase leaves the flash
       mid-operation; the app's brownout sleep (C35) cannot run next to the TEE (and brought
       nothing on the C5, hardware-tests.md). Steps: (1) WORKAROUND own TEE brownout handler
       in `panicor_tee` (IRAM): XMC flash reset, reset-reason hint "brownout" for the app,
       system reset; installed by a new service `panicor_tee_init` the app calls first at
       start-up; (2) `PANICOR_BROWNOUT_SLEEP` not selectable with the TEE; (3) test with a
       debug build whose threshold lies above the supply (level 2 = 3.27 V): the next start
       must report the brownout reset reason; (4) report the TODO upstream (issues draft).
    7. [ ] When ESP-IDF fixes the ESP-TEE interrupt handover: remove the WORKAROUNDs
       (`firmware/main/usj.c` → ESP-IDF's usb_serial_jtag driver; SPI transfer-done disable in
       bno08x.c may stay), re-run the rotation/update/arming tests.
    3. [x] Attestation (decided 2026-12-04: the device key certifies the TEE attestation
       key; the host checks a token at every arming, fail closed). Done 2026-12-04: protocol
       v12 (ATTEST_REQUEST 0x18 / ATTEST_DATA 0x07, before CONFIG — after CONFIG the token
       generation starved the sensor), TEE name binding of certified keys (closes "epoch key
       certified as attestation"), host verification (span-exact JSON reader, no new crate),
       record `attests` + expected digests, own updates set them; simulator and tests (229
       host tests, interop 52/52); on the devkit: three armings (pin, check, check) and a
       refusal with a wrong expected app digest.
       Facts: ESP-TEE token = JSON (~1.5 KB) {header, eat{auth_challenge, …, sw_claims{tee,
       app, bootloader: calc_digest, digest_validated, sign_verified, secure_ver, ver}},
       public_key{compressed}, sign{r,s}}; signature = ECDSA P-256 over SHA-256(header JSON ‖
       eat JSON ‖ public_key JSON) as embedded; key `tee_att_key0` (TEE-only, created on first
       use, persistent). ESP-IDF's REE wrapper uses the mutex-less call variant.
       Steps:
       a. TEE: service `panicor_tee_att_pubkey` (creates the key if missing, exports the
          public key); certify policy also accepts the attestation key as subject.
       b. Firmware: attestation certificate "CN=panicor attestation <id16>" issued by IK at
          COMMIT (and lazily when missing), stored in NVS; token via the TEE service with the
          normal (mutex) call.
       c. Protocol v12: ATTEST_REQUEST (0x18, host→device: nonce 32, offset u16, 34 bytes),
          ATTEST_DATA (0x07, device→host: status u8, total u16, offset u16, len u8, data 200;
          206 bytes) carrying the bundle `u16 cert_len ‖ attestation certificate ‖ token`;
          status "unsupported" for devices without TEE. Allowed after STATUS, before the first
          CHALLENGE. docs/protocol.md, gen.py vectors, C and Rust codecs, simulator.
       d. Host: a minimal span-exact JSON reader (no new crate), verification (certificate
          issued by the pinned IK, token public key = certified key, signature, nonce,
          digest_validated/sign_verified true, digests = expected); device record gains
          `attests` and the expected digests of bootloader, TEE and app, pinned at enrolment
          and replaced by the host's own updates (digest taken from the image it sends).
          panicord: attest before the first CHALLENGE; mismatch or failure → arming fails.
          A device recorded as attesting must keep attesting (no downgrade to "unsupported").
       e. Tests: host unit tests (JSON reader, verification with recorded tokens, negative
          cases), simulator support, interop (linux device: unsupported path), hardware:
          enrol, arm with attestation, tampered expectations refuse arming.
       Estimate (my effort): about 3–4 h plus hardware tests; a human review on top.
    4. [x] TEE updates: an extension of the update mode (new stage/messages, existing vectors
       unchanged), signed TEE images, rollback, never older (as C44).
       Facts (ESP-IDF 6.1): esp_tee_ota_begin/write/end; `end` verifies the image
       (esp_image_verify: hash, with Secure Boot the signature), switches the TEE slot and
       restarts at once (no answer possible); a new TEE is NEW → PENDING_VERIFY → valid when the
       app starts, else INVALID and the old TEE runs; no TEE anti-rollback in this ESP-IDF;
       the TEE image version string is ESP-IDF's ("1.1.0~v6.1.1", the same for all our builds).
       Design: UPDATE_BEGIN_TEE (0x19, update mode, like UPDATE_BEGIN_BOOTLOADER: size,
       secure version, SHA-256), then UPDATE_DATA/END/ACK; the dongle refuses a lower secure
       version than the running TEE (TEE service) and checks the image's own (app descriptor)
       and the SHA-256, acknowledges END, then esp_tee_ota_end. The host confirms with an
       attestation (uncounted session): the TEE digest must be the sent image's, the record
       then expects it. "Never older" = never a lower secure version (raise
       BOOTLOADER_APP_SECURE_VERSION for security fixes, as for the app).
       Done 2026-12-04: codecs + vector `msg_update_begin_tee` (frozen vectors byte-identical),
       `update_tee.c` (1 KB aligned blocks: encrypted TEE writes need 32-byte alignment), TEE
       service 215 (running TEE secure version; fallback for older TEEs: the app's),
       `panicor-provision update-tee` / `secure.sh update-tee`, `attest::fetch` shared with
       panicord, simulator + tests. C5 devkit 2: older secure version refused
       (both with and without service 215), an image with a broken signature refused by ESP-TEE
       at the switch (old TEE stays, the host notices), the signed TEE installed into tee_1 and
       attested, then arming with the new pinned TEE. Not provoked: the TEE boot rollback.
    5. [x] Release: the HMAC_UP key block (generated on the chip in the key stage, never on the
       host), `prepare` and c5-release.md; tests on the second devkit (development mode first,
       nothing burnt), then on a v1.2 board.
       Facts (ESP-IDF 6.1): release-mode secure storage derives its keys with the HMAC
       peripheral from KEY<SECURE_TEE_SEC_STG_EFUSE_HMAC_KEY_ID> (purpose HMAC_UP); the TEE
       aborts at boot when that key is missing, so it must exist before such a TEE first
       starts; ESP-TEE's APM closes that block's read registers to the app; the first boot
       encrypts app slots with an image and the (TEE) OTA data in place.
       a. Key stage: on GENKEY also an HMAC_UP key from the hardware RNG into KEY1
          (`PANICOR_KEYSTAGE_TEE_KEY_BLOCK`, read- and write-protected by
          esp_efuse_write_key), before the device key goes into KEY0; a repeated GENKEY keeps
          both.
       b. Release image set = TEE build: `sdkconfig.defaults.tee-release` (secure storage
          release mode, key block 1); `secure.sh export` with the TEE layout (tee_0, app in
          ota_0) and the key stage with the key block; the two key block numbers checked
          against each other.
       c. `prepare`: signs esp_tee.bin too, TEE layout check, burn list with the storage key.
       d. Docs: c5-release.md (order, blocks), hardening.md, KB.
       Hardware: no board here can run the key stage (both devkits are no longer blank); the
       release key stage is tested on the first v1.2 board.
       Done 2026-12-04 (a–d): `PANICOR_KEYSTAGE_TEE_KEY_BLOCK` (keystore_ecdsa.c),
       `sdkconfig.defaults.keystage`, `.tee-release`, `.tee-key3`; `secure.sh build release`
       = TEE build (0 warnings), `export` from the build's flash_args (refuses a non-empty
       directory), block numbers checked; `prepare` signs and requires esp_tee.bin; release
       gaps: TEE storage key missing or readable; simulator with the release block layout;
       c5-release.md, KB section 8. Open: the key stage on a v1.2 board (C45 step 5).
    6. [ ] Then (C45 decision): burn the locked profile on the second devkit, test updates
       of app, bootloader and TEE over the link on the locked board.
       Plan: (1) KEY3 = HMAC_UP by espefuse while the ROM download mode is open (RD_DIS is
       write-protected since its first secure boot: the key cannot be read-protected; the
       APM keeps it from the app, JTAG goes off in (3)); (2) `secure.sh reflash dev` with the
       TEE build in release storage mode (`sdkconfig.defaults.tee-key3`), re-enrol, test
       (arming, rotation, TEE update); (3) only then the locked build over the link: the
       firmware burns fast wake off, USB/pad JTAG off, secure download mode; (4) updates of
       app, bootloader and TEE over the link, arming. After (3) esptool can no longer rescue
       the board.
       Done 2026-12-04 (user go "A and B"): (1) KEY3 = HMAC_UP (host RNG, key file shredded,
       not read-protected, block and purpose write-protected); (2) reflash with the TEE in
       release storage mode: the TEE starts, re-enrolment, arming with attestation, 3 epoch
       rotations, a TEE update into tee_1, arming again; (3) the locked app over the link
       burnt fast wake off, USB and pad JTAG off, secure download mode (all ESP_OK under the
       TEE; STATUS flags secure-boot,secure-download); (4) on the locked board: app update
       and TEE update over the link, arming with attestation. FAILED: the bootloader update —
       the TEE refuses every app write to the primary bootloader region
       (`esp_tee_flash_check_prange_write_protected` without
       SPI_FLASH_DANGEROUS_WRITE_ALLOWED); the recovery copy was written, the primary stayed
       intact. Bootloader updates under the TEE need step 6b. The JTAG-disabled STATUS flag
       stays off: it also asks for SOFT_DIS_JTAG, which the locked profile does not burn.
    6b. [x] Bootloader updates under the TEE: a panicor TEE service copies the staged,
       verified bootloader over the primary (the TEE may write there; the app never), instead of
       allowing dangerous writes for the app.
       Done 2026-12-05 (user decision; an A/B switch via the anti-rollback eFuse rejected: one-way,
       3 steps left, no second writable slot afterwards): service 216
       `panicor_tee_bootloader_promote` (no arguments) checks the recovery copy (esp_image_verify
       with the Secure Boot signature, anti-rollback eFuse, not older than a valid primary),
       erases the primary and copies it (decrypted read, encrypted write, read back), checks the
       primary; the app writes the recovery slot as before, then calls it, then compares the
       primary's hash; the repair (C44 heal) uses it too. Locked devkit: app, TEE (with 216)
       and bootloader updates over the link, arming with attestation (the TEE's measurement of
       the primary = the new image). Not tested on hardware: a refused recovery copy (the app's
       update path never writes an unverified one).

- [ ] C47. **Optional: accept any number of dongle power-ups between sessions** (requested
  2026-12-05). Goal: the user can connect the dongle however often it was started in between
  (cause on the test machine: a cold start of the machine counts two dongle boots, the host
  refuses "powered up outside this host", which triggers). WARNING: this switches off the
  detection of a dongle powered up elsewhere (offline attacks needing power: fault injection,
  probing) for that host; the session chain (foreign sessions), the tamper counter, rollback and
  attestation stay.
  - Steps:
    1. [x] `panicor-link` record check with a policy (`PowerUps::One` as now, `PowerUps::Any`):
       with Any the boot count may rise by any amount (never fall); the result says when
       power-ups were tolerated (last, now) so the host can report them.
    2. [x] panicord: `[link] power_ups = "one" | "any"` (default "one"); with "any" each
       tolerated jump is a warning in the journal and the device record log; the start-up
       checks list "power-up check off" as a warning.
    3. [x] Tests (record unit tests, simulated device: refused with "one", accepted and warned
       with "any"), config template and docs (hardening.md, control concept).
    4. [ ] Test machine: package, `power_ups = "any"`, reconfirm, cold start of the machine,
       arming without refusal.
    5. [x] (user 2026-12-05) The power-up trigger is optional: default `power_ups = "any"`,
       "one" turns the refusal (and so the trigger) on. Boots are still counted: the dongle
       counts every power-up, the record keeps the count and logs each tolerated jump (for
       later checks). The start-up check reports the default as information, not a warning.
  - Decided (user): allowed with a release CA too, always with the warning. Updates keep their strict "exactly one boot" confirmation (interactive, `reconfirm` exists).

- [ ] C48. **Security scan 2026-12-05: resolve every MEDIUM finding** (requested 2026-12-06;
  report CLAUDE-SECURITY-20261205-151704, gitignored). One commit per finding, tests with each.
  - Steps:
    1. [x] F3+F4 `fsutil.rs` (host): the directory is opened with O_DIRECTORY|O_NOFOLLOW, owner
       from fstat of that fd, temp file and rename relative to it (openat/renameat); a symlink
       in place of the file is replaced with the new mode, never its 0777.
    2. [x] F8 `maint.rs`: the retire directory is created with create_dir (not _all), checked
       with symlink_metadata, random name; moves relative to it.
    3. [x] F1+F5 `wipe.rs`: slots of vanished devices are freed at each rescan; a selected device
       that gets no slot fails arming (loud, logged) instead of being dropped; one pre-spawned
       wipe thread per slot, all woken at the trigger, so one stalled device blocks no other.
    4. [x] F6 `powerkey.rs`: watch every input device whose key capabilities include KEY_POWER
       (bit 116), not by name; a warning and a start-up check when none is found.
    5. [x] F7 SysRq (user: clear while armed): panicord clears bits 4, 64, 128 of
       /proc/sys/kernel/sysrq when it arms for real and restores the old value at a clean
       disarm; the package ships a sysctl drop-in kernel.sysrq = 16.
    6. [x] F2 (user: firmware + host checks): the firmware pins the BNO085's product ID and
       software version (with the label, at enrolment) and refuses another; the host turns
       detection.frozen_ms on by default (600 ms); the mesh over the sensor stays hardware.
       Done 2026-12-06: host part; firmware check_identity (sensor.c, NVS blob "sensid"),
       host-tested with the sensor shim. Needs an app update of the devkit to take effect.
    7. [x] F9 TEE (firmware): the TEE verifies IK's signature with IK's public key before
       returning it, exports the public key twice and compares, and runs the IK operation with
       all interrupts masked; then TEE update of the locked devkit over the link.
       Done 2026-12-07 (builds: locked devkit TEE, release, 0 warnings). On hardware
       2026-12-08: the locked devkit at the test machine updated over the link (app
       1.0.0+210.g8d895d4, TEE), both attested; sensor identity pinned at the first start; armed
       for real with the epoch-key challenges answered (device key certified through the new TEE).
  - Effort (mine): about 6-8 h including tests, plus the TEE update on the test machine.

- [x] C49. **The trigger's reason survives the power-off** (requested 2026-12-07: the test
  machine powered off after arming at every start, and no reason was left: journald and the
  record log are on the encrypted root, which the wipe suspends). A thread prepared at arming
  writes reason and time into a UEFI variable (`PanicorLastTrigger-…`, note.rs) in parallel with
  the wipe (nothing waits for it); the next start of the service logs it (journal, record log
  "TRIGGER (at unix time …)") and deletes it. Machines without UEFI keep no note.
  Test machine: package, `dry_run = true`, panicord enabled, a power cycle with the dongle.

- [ ] F1. **Future (noted 2026-11-27, not started): dead man's switch and signed remote
      trigger over a standard REST API.** Concept: CONCEPT.md section 12. Dead man's switch
      (check-in within an interval while armed, warning, grace period, then coordinated
      power-off or trigger); signed network messages for trigger / poweroff / reboot / pause
      (owner keys, the host keeps public keys, expiry and a durable counter against replay);
      one REST API (HTTPS, JSON, `/v1`, request signatures per RFC 9421 or JWS) for all
      external communication, served by the host or polled from an owner-run relay; a
      separate unprivileged process speaks HTTP and hands verified actions to panicord over
      the control socket. Decided 2026-11-28: a network outage does not pause the dead man's
      switch (a missing check-in is missed, whatever the reason); owner keys are certificates
      of an owner CA, any valid one is accepted, no individual revocation (replacing a key =
      replacing the CA); the relay is a cache and may learn everything (it cannot forge);
      the timer runs only while armed; planned absences through a signed announcement that
      expires by itself; quorum of owner signatures optional, default 1.
- [ ] C8. **Tests**:
  - `cargo test --workspace`;
  - `make -C firmware/components/panicor_core/test`;
  - `run-interop.sh`;
  - devkit smoke test: enrol, arm in dry run, move it, unplug it.

### Breaking changes

- Devices enrolled so far no longer work: re-run `enroll`. The CA and host keys can stay;
  developer mode, so there is no compatibility layer.
- The ESP32-S3 firmware target, TinyUSB and the ATECC608B are dropped. The S3 devkit wiring is
  obsolete. `firmware/sdkconfig` and the build directories have to be regenerated
  (`idf.py set-target esp32h2`).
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
   choice and the PCB outline. This revision uses the ESP32-H2-MINI-1-H4S; the bare chip is
   the next step.
6. (2026-11-26) ESP32-S3 support is dropped entirely; the ESP32-C6 is the only fallback
   target (software key now, DS/RSA-3072 backend only if the H2 fails C0).
7. (2026-11-26) Secure Boot signing key: RSA-3072, because of the H2 ECDSA Secure Boot
   erratum. The TLS keys stay P-256.

### Open questions

1. **Board pinouts** of the Ulegqin H2 board and BNO085 breakout: check that the board
   breaks out GPIO0, 1, 4, 5, 10, 11, 12, 13 and 22 (`board.h`) when it arrives.
2. **PCB review** in KiCad before ordering (`hardware/README.md` checklist).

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

Answered (C27, 2026-11-28): graph layout C (rows + one large braille chart of the selected
check, threshold line, phase marks); a calibration mode with phases rest / allowed / must
trigger; proposal rules as in C27 step 3.

Answered (C29, 2026-11-29): plan confirmed; the eFuse tamper marker is enabled later by a
signed update; the host must never be powered off by tests (all runs dry, as the user).

Open (C29, 2026-11-29):

- Where the Secure Boot signing key lives on this machine for the devkit test (proposed:
  `~/.local/share/panicor-hw/secure_boot_signing_key.pem`, outside the repo, 0600; you keep a
  backup: losing it means no more updates for every dongle burnt with its digest).
- When a new image counts as good (proposed: self-check at boot plus the first authenticated
  session within 60 s of the update; otherwise the next reset rolls back).
- Update while armed: never (proposed); the host disarms first, which leaves the machine
  unprotected during the update (~30 s).

---

# PLAN: the Strix workflow (`fix/strix-workflow`)

Status: **workflow added**; waiting for the owner's `STRIX_LLM`/`LLM_API_KEY`, the merge into
`dev` (a manual run needs the file on the default branch) and a run.

## Goal

The Strix AI penetration test as in tpm2-trust/assh, the same file (Strix's official GitHub
Actions setup, made explicit).

## Steps

- [x] 1. `.github/workflows/strix-security-scan.yml`, aSSH's file unchanged (no submodules):
      manual runs (standard by default) always; PRs only from a branch ending in `pentest`,
      scoped to their diff against the base; manual runs the whole tree; exit 0/1/2 decide the
      job; the console uploaded; provider refusals counted.
- [ ] 2. The owner sets the secrets `STRIX_LLM` and `LLM_API_KEY`.
- [ ] 3. PR into `dev`, merged with a merge commit; a manual run.

---

# PLAN: hotplug sees a device swapped into a known port (`fix/hotplug-identity`)

Status: **done**: `cargo test --workspace` 196 passed; clippy clean for `hotplug.rs`.

## Goal

Strix (bevisalabs/panicor run 46517621468, vuln-0001, LOW): `hotplug::Watch` (C34 #6,
`trigger.on_hotplug`) compares only the **names** in `/sys/bus/{usb,thunderbolt,pci}/devices`
at arming with the current ones. Unplugging a device that was there at arming (keyboard,
mouse, dock, stick) and plugging another into the same port gives the same name (`usb:1-2`,
`pci:0000:05:00.0`): no trigger, and the new device can be a keystroke injector or a DMA
device.

## Steps

- [x] 1. `Watch` keeps, per device name, the device's identity at arming:
      - the sysfs node itself: the inode of the device's directory (kernfs makes a new node,
        with a new inode number, each time a device is added - cyclic ids, not reused soon),
        so any removal and re-adding under the same name is a different device, also an
        identical model;
      - what the device says, read from its directory: USB `busnum`, `devnum` (a new number
        on every enumeration), `idVendor`, `idProduct`, `serial`; Thunderbolt `unique_id`,
        `vendor`, `device`; PCI `vendor`, `device`, `subsystem_vendor`, `subsystem_device`,
        `class`. Missing files count as empty.
- [x] 2. `new_devices` returns a name that is new **or whose identity changed**, with what
      changed (for the log line): "usb:1-2 (replaced: 046d:c52b -> 05ac:024f)". A removal alone
      is still no trigger.
- [x] 3. Tests (a fake sysfs under a temp dir, as the existing test): a device removed and
      another added under the same name with other attributes triggers; one whose `devnum`
      alone changed triggers (re-enumerated); a removal alone does not; unchanged devices do
      not; a device of an unknown bus layout with no attributes falls back to the inode.
- [x] 4. Docs: `panicor.example.toml`'s comment, `docs/test-machine.md` row 7 (a swap in a
      known port triggers too: unplugging and plugging back the same mouse powers off).
- [x] 5. `cargo test` (host workspace), `cargo clippy`; PR into `dev`.

## What breaks

With `on_hotplug = true`, unplugging any device that was there at arming and plugging it (or
anything) back in triggers - before, only a name not seen at arming did. Nothing to redo.

## Open questions

- None beyond the behaviour above: a re-plugged known device is treated as a new one, since
  panicor cannot tell the same device from a copy of it.

---

# PLAN: Dependabot for the GitHub repository

Status: **config merged into `dev` together with `feat/c5-port`** (2027-01-01); the repository
settings are on.

## Goal

Dependabot enabled on bevisalabs/panicor: alerts, security updates and version updates.

## Steps

- [x] 1. `.github/dependabot.yml`: Cargo (`/host`) and GitHub Actions, weekly, minor and patch
      Cargo updates in one PR, 7 days of cooldown for new releases.
- [x] 2. Merge it into `dev` (the default branch, the only one GitHub reads it from), together
      with `feat/c5-port` (PR #5), so that Dependabot works on the current code.
- [x] 3. Repository settings: Dependabot alerts and security updates on.
- [ ] 4. Check: the first "Dependabot Updates" run is green. GitHub Actions: green. Cargo: PRs
      #6 and #7 tested and merged, but the run fails on `serde`: it and `serde_core` must move together
      (exact version requirement) and Dependabot updates `serde` alone.

---

# PLAN: interop noise, serde, host tests on pull requests (`fix/interop-noise-ci`)

Status: **done** (2027-01-02, PR #8).

## Goal

Found while testing Dependabot's first updates: two interop checks fail on `dev`, Dependabot's
Cargo run fails on `serde`, and nothing tests a pull request.

## Steps

- [x] 1. `sensor_sim.c` (linux device): noise on the magnetometer and the linear acceleration.
      Its constant values tripped the host's frozen check (on by default since C48 F2), so
      "armed and stable" and "motion -> trigger" failed. New `PANICOR_SIM_FREEZE` and an interop
      scenario for the frozen check itself.
- [x] 2. `serde`, `serde_core`, `serde_derive` 1.0.230 together in `Cargo.lock`.
- [x] 3. `.github/workflows/host-tests.yml`: `cargo test --locked` on every pull request, read-only
      token, checkout pinned to a commit.
- [x] 4. Tests: `cargo test --workspace` (244 passed), `run-interop.sh` (53 passed, 3 runs in a
      row), the workflow green on the PR.
      Seen once each, only with both suites running at the same time: one host test did not arm
      within its 10 s, and the linux device froze after a handshake (its own timeouts did not
      fire either: the FreeRTOS simulation, not the session code). Run the suites one by one.
- [x] 5. Found by the first CI runs: `the_reason_is_noted_for_the_next_start` could delete the note
      before it was written (test only), and a trigger fired while its threads were still starting
      could lose the power-off thread (`trigger.rs`, HISTORY.md 2027-01-02).
- [x] 6. PR into `dev` (#8), reviewed by the owner.

---

# PLAN: inviting README, structured docs, open points (`docs/readme`)

Status: **done** (2027-01-02, PR #9; the install guide corrected afterwards).

## Goal

A README that invites people who do not know panicor, with pictures of the board; the technical
detail in an indexed `docs/`; the open points found on the way fixed.

## Steps

- [x] 1. README with banner and board pictures (`hardware/gen/render.py`), `docs/README.md` (index),
      `docs/getting-started.md`, `usage.md`, `architecture.md`, `development.md`.
- [x] 2. Private data out of the tracked files: dongle serials, device identities, host names, a
      model number, home folders, a private link. The serials of C5 devkit 1 and 2 are in the
      gitignored `firmware/secure.env` and `secure.env.c5b`. The git history stays (owner).
- [x] 3. `panicorctl setup --answers`: a key in the wrong place is refused (`protect = true` after
      `[hardening]` was ignored and the machine stayed in dry run); the example is corrected.
- [x] 4. `rust-version` 1.88, which the locked `rcgen` and `time` need; the eFuse key blocks in
      `docs/hardening.md` as burnt today (KEY1 is the TEE storage key, as in `c5-release.md`).
- [x] 5. PR into `dev`, reviewed by the owner.
- [x] 6. The install steps of `getting-started.md` run in fresh Debian 13 and Arch containers: the
      guide did not name all build tools (`xz-utils`, `fakeroot`); package lists added.

---

# PLAN: rustls' deprecated ring provider (`fix/rustls-provider`)

Status: **done** (requested 2027-01-02).

## Goal

No deprecation warning from `tls.rs`, without a second crypto library (aws-lc-rs).

## Steps

- [x] 1. `panicor-link/src/provider.rs`: panicor's own `CryptoProvider` from rustls' ring parts, limited
      to docs/protocol.md; `zeroize` (already part of rustls) wipes the key bytes as before.
- [x] 2. Tests: what the provider offers, P-384 and Ed25519 keys refused, random bytes; the host
      tests 5 times (247 passed each), `run-interop.sh` (53 passed); the algorithms of the existing
      certificates checked.
- [x] 3. Arming with the real dongle: 2027-01-02, dry run, then for real, attestation ok.

## Open

- Host tests time out now and then ("daemon did not arm", "timeout"), also before this change.
  Not caused by disk load (tried); the cause is not known.

---

# PLAN: `panicorctl disarm` and `panicorctl arm` (`feat/ctl-disarm`)

Status: **done** (2027-01-02, PR #12).

## Goal

Disarming on purpose is a command of panicorctl and visible in its Overview, instead of
`systemctl stop panicord` or a step at the end of the Service section.

## Steps

- [x] 1. `panicorctl disarm` (root): a clean stop of the service, checked ("NOT disarmed" if
      anything still runs), then says until when: the next reboot if panicor arms at boot, otherwise
      until it is armed again. `--permanent` also switches arming at boot off.
- [x] 2. `panicorctl arm` (root): waits until armed (at most 15 s), otherwise an error with
      panicord's reason. `--permanent` also arms after every boot.
- [x] 3. The application: Arm or Disarm is the first step of the Overview; Disarm asks first. Labels
      (owner): arming and disarming, never starting or stopping panicord: "Disarm until the next
      reboot", "Disarm permanently (also after a reboot)", "Arm: protect this machine now", "Arm now
      and after every boot", "Disarm and arm again (reads the configuration)".
- [x] 4. The state is ARMED, ARMED (dry run: only logs) or DISARMED, since when, and what the next
      boot does. Found on the way: without root, `status` called an armed machine "not armed"; it
      now says that only root can see it.
- [x] 5. Journal: who disarmed or armed (`journalctl -t panicorctl`).
- [x] 6. Tests: `arming.rs` and the labels (unit tests), `vmtest.sh --control` with real systemd;
      `usage.md`, `getting-started.md`.
- [x] 7. Test machine: arm and disarm in dry run, then armed for real (not moved while disarmed).

panicord and the protocol do not change.

## Decided (owner, 2027-01-02)

- A disarm lasts until the next reboot by default, not for a set time: arming while the machine is
  being carried counts as motion and would power it off.
- No extra passphrase: root can stop the service anyway.

---

# PLAN: README designed with Claude Design (`docs/readme-design`)

Status: **done** (requested and approved for merge 2027-01-02).

- [x] 1. Look taken from the board: solder-mask green, silkscreen white, one gold trace. Three
      pictures (hero, timeline with the times measured in `hardware-tests.md` row 8, the board from
      both sides), sources in `docs/images/src`, built by `build.sh`; board renderings by
      `hardware/gen/render.py`.
- [x] 2. README shorter: what it does, whether it fits, trying it, the two everyday commands.
