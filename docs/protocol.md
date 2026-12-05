# panicor wire protocol, version 12

All integers are little-endian. Both implementations (`host/crates/panicor-proto`,
`firmware/components/panicor_core`) are tested against the vectors in
`docs/test-vectors/`.

## 1. Link layer

The USB CDC-ACM byte stream carries link frames. On the ESP32-C5 this is the fixed-function
USB-Serial-JTAG (VID/PID `303a:1001`, serial number = MAC address); the host identifies the
dongle by that serial number (`host/systemd/99-panicor.rules`). At power-up the ROM may print
boot messages on the same port before the firmware runs; the host resynchronises on the frame
magic and sends HELLO.

| Offset | Size | Field |
|---|---|---|
| 0 | 2 | magic `0x50 0x4B` ("PK") |
| 2 | 1 | kind |
| 3 | 2 | payload length `n`, `0 ≤ n ≤ 1024` |
| 5 | n | payload |

There is no checksum: USB has its own CRC, the session payload is authenticated by TLS, and
provisioning is a trusted physical step.

| Kind | Name | Direction | Payload |
|---|---|---|---|
| `0x01` | HELLO | host → device | `version u8` (=11; =1 in mode 3), `mode u8` (1 session, 2 provision, 3 update) |
| `0x02` | HELLO_ACK | device → host | `version u8`, `mode u8`, `status u8` |
| `0x03` | TLS | both | opaque TLS bytes; any chunking |
| `0x04` | PROV_REQ | host → device | `cmd u8`, data |
| `0x05` | PROV_RSP | device → host | `cmd u8`, `status u8`, data |

HELLO_ACK status: `0` ok, `1` unsupported version, `2` unsupported mode, `3` not provisioned
(session refused), `4` locked (provisioning refused).

Rules:

- A HELLO always discards the device's current session or provisioning state. The device also
  discards it when the USB connection drops. USB-Serial-JTAG does not report DTR, so the device
  does not see the host closing the port; the next HELLO restarts. The host must not toggle
  DTR/RTS in a sequence that resets the chip (Linux raises both together on open).
- Unknown kind, oversize length or a frame kind that is not valid in the current mode is a
  protocol error. The device then drops the session and waits for the next HELLO, skipping
  bytes until it finds the magic. The host treats it as a trigger while armed and as an
  arming failure otherwise.
- TLS frames are only valid after a HELLO_ACK with mode session and status ok; PROV frames only
  after one with mode provision and status ok.

## 2. Session (TLS)

- TLS 1.3 only; the device is the server, the host the client. ECDSA P-256 with SHA-256 on
  both sides (`ecdsa_secp256r1_sha256`). Cipher suites are TLS_AES_128_GCM_SHA256 and
  TLS_CHACHA20_POLY1305_SHA256. Key exchange group: `x25519` only.
- Server certificate chain `[EK, IK]` (PLAN.md C14):

  ```mermaid
  flowchart TD
    CA["project CA (optional, offline), pathLen 1"] -. "issues at enrolment" .-> IK
    IK["IK certificate: CN=panicor device id16, CA:TRUE pathLen 0,<br/>nameConstraints id16.dev.panicor.invalid<br/>(from the project CA, or self-issued by the device)"]
    IK -- "issued by the device at every COMMIT" --> EK["EK certificate: CN=panicor epoch id16, serverAuth,<br/>SAN id16.dev.panicor.invalid (TLS key)"]
  ```

  - IK = identity key (eFuse), the device's permanent identity. EK = epoch key, created at
    COMMIT, private key only in (encrypted) NVS, or with ESP-TEE in the TEE's secure storage
    (PLAN.md C46): an NVS erase destroys it (or its certificate).
  - `id16` = first 8 bytes in hex of SHA-256 over the IK public key (65-byte point).
  - Key identifiers (RFC 5280, PLAN.md C28): every CA certificate and the EK carry a Subject
    Key Identifier; every issued certificate an Authority Key Identifier equal to its issuer's
    SKID. The device copies the stored IK certificate's SKID into the EK's AKID. The host's
    verification does not use them (pinning and signatures decide); they let strict
    validators (`openssl verify -x509_strict`) build the path. Chains from before C28 lack them
    until the device's next COMMIT and still verify.
  - The host pins IK (`device_identity` = SHA-256 of the IK public key) and EK (in the device
    record, learnt at enrolment), and verifies the chain with webpki: against the project
    CA if configured, otherwise with the pinned IK certificate as the trust anchor. Both
    apply the IK name constraint and pathLen.
- Client certificate: the host certificate, issued by the project CA or self-signed. The device
  checks that SHA-256 over it equals the pinned host fingerprint, and the chain to the CA if
  it was given one. Certificate validity dates are not checked on the device (no clock).
- Handshake timeout: 5 s on both sides by default.

### Application messages

Inside the TLS stream, each message is `type u8`, `len u8`, then exactly `len` body bytes.
Every type has one fixed length; anything else is a protocol error.

| Type | Name | Direction | Body length |
|---|---|---|---|
| `0x01` | TELEMETRY | device → host | 80 |
| `0x02` | STATUS | device → host | 168 |
| `0x03` | RESPONSE | device → host | 73 |
| `0x04` | UPDATE_ACK | device → host | 8 |
| `0x05` | UPDATE_STATE | device → host | 128 (update mode) |
| `0x06` | LOG | device → host | 136 (sessions only, protocol v8) |
| `0x07` | ATTEST_DATA | device → host | 208 (sessions only, protocol v12) |
| `0x10` | CONFIG | host → device | 68 |
| `0x11` | CHALLENGE | host → device | 32 |
| `0x12` | UPDATE_BEGIN | host → device | 40 |
| `0x17` | UPDATE_BEGIN_BOOTLOADER | host → device | 40 |
| `0x13` | UPDATE_DATA | host → device | 248 |
| `0x14` | UPDATE_END | host → device | 4 |
| `0x15` | UPDATE_QUERY | host → device | 4 (update mode) |
| `0x16` | UPDATE_CONFIRM | host → device | 4 (update mode) |
| `0x17` | UPDATE_BEGIN_BOOTLOADER | host → device | 40 (update mode) |
| `0x18` | ATTEST_REQUEST | host → device | 36 (sessions only, protocol v12) |
| `0x19` | UPDATE_BEGIN_TEE | host → device | 40 (update mode extension, PLAN.md C46) |

UPDATE_* messages are only valid in the update mode (HELLO mode 3, below); a session takes
CONFIG first.

#### LOG (`0x06`, 136 bytes, protocol v8, PLAN.md C31)

One line of the device's log (panicor's and ESP-IDF's), sent only inside an established
session, at most one per TELEMETRY, never in the update mode. The device keeps up to 32 lines
in RAM (nothing in flash); release builds have no console at all, so this is the only way out.

| Offset | Type | Field |
|---|---|---|
| 0 | u32 | `seq`: per boot from 0 (a gap: lines from before this session or lost) |
| 4 | u16 | `dropped`: lines lost to a full buffer just before this one |
| 6 | u8 | level: `E`, `W`, `I`, `D`, `V` or `?` |
| 7 | u8 | `len`: 1–128 |
| 8 | 128 | text, zero-padded after `len` |

The host shows the text (control characters removed) and never interprets it.

#### CONFIG (`0x10`, 68 bytes)

| Offset | Type | Field | Valid range |
|---|---|---|---|
| 0 | u16 | `frame_rate_hz` | 1–200 |
| 2 | u16 | `sensor_rate_hz` | 10–400, ≥ `frame_rate_hz` |
| 4 | u32 | `gyro_mrad_s` | 0 = off, else 1–35 000 |
| 8 | u32 | `accel_mm_s2` | 0 = off, else 1–160 000 |
| 12 | u32 | `tilt_mdeg` | 0 = off, else 1–180 000 |
| 16 | u32 | `orientation_mdeg` | 0 = off, else 1–180 000 |
| 20 | u16 | `debounce_samples` | 1–1000 |
| 22 | u16 | `baseline_samples` | 1–1000 |
| 24 | u32 | `sensor_timeout_ms` | 10–10 000 |
| 28 | u32 | `mag_delta_cut`, 0.01 µT | 0 = off, else 1–50 000 |
| 32 | 16 | `nonce`: random per session, see "Session chain" | any |
| 48 | u32 | `inputs` (protocol v9): bit 0 switch loop (normally-closed switches in series from the switch input to GND; open or cut = MOTION with reason 9). A device without the input answers "invalid config" | other bits 0 |
| 52 | 16 | `sensor_label` (protocol v10): all zero = none. Otherwise the device writes it into the motion sensor's user record (BNO085 FRS `0x74B4`) if that record is empty, resets the sensor and reads it back; an existing label is never overwritten | any |

At least one of the five thresholds must be non-zero.

#### STATUS (`0x02`, 168 bytes)

| Offset | Type | Field |
|---|---|---|
| 0 | u8 | `result`: 0 ok, 1 invalid config, 2 sensor not ready, 3 tampered |
| 1 | u8×3 | firmware version major, minor, patch |
| 4 | 68 | echo of the CONFIG body as the device applied it |
| 72 | u32 | `boot_count`: power-ups since COMMIT |
| 76 | u32 | `session_count`: sessions since COMMIT, including this one |
| 80 | u32 | `tamper_count`: tamper mesh events since COMMIT |
| 84 | u16 | `flags`: 0 eFuse tamper marker, 1 Secure Boot, 2 flash encryption (release), 3 JTAG disabled, 4 secure download mode, 5 identity key in eFuse, 6 updated image not yet confirmed. Bits 1-4 come from the eFuses only (`pc_security.c`, the same rules as the host's enrolment check): 1 `SECURE_BOOT_EN`; 2 every `SPI_BOOT_CRYPT_CNT` bit set, the counter write-protected and `DIS_DOWNLOAD_MANUAL_ENCRYPT`; 3 `DIS_PAD_JTAG`, `DIS_USB_JTAG` and an odd `SOFT_DIS_JTAG` count; 4 `DIS_DOWNLOAD_MODE` or `ENABLE_SECURITY_DOWNLOAD` |
| 86 | u16 | padding, 0 |
| 88 | 32 | `chain_before`: session chain before this session |
| 120 | u32×8 | `recent_boots`: `boot_count` of the previous 8 sessions, oldest first (0 = none) |
| 152 | 16 | `sensor_label` (protocol v10): the motion sensor's user record as read at this session's start (all zero: empty or not readable). The host pins it at enrolment; another value means another sensor or a reprogrammed one |

#### Session chain (PLAN.md C17)

A session is counted when its CONFIG arrives (a session without CONFIG has no effect on the
device). The device then updates, in one NVS write,

    chain = SHA-256(chain ‖ nonce ‖ boot_count as u32 LE)      (all zero at COMMIT)

and reports the chain and recent boot counts as they were *before* this session. The host
writes each nonce durably to its device record (`pending`) before it sends CONFIG.

The state is authenticated by the TLS session (EK signed the handshake). The host compares
it with its device record before arming and refuses:
- `tamper_count` other than the accepted one, or the eFuse marker without acceptance;
- counters lower than recorded (rollback);
- a session it did not start: the sessions since the last accepted one must be explained by an
  in-order subset of its own pending nonces, i.e. folding them (with `recent_boots`) into the
  recorded chain gives `chain_before`. A nonce this host never wrote (a copied host key)
  cannot be explained;
- a power-up outside this host: along that path and up to this session, `boot_count` may
  rise by at most 1 per session.

So a host that crashed after the device counted a session, but before its own record write
reached the disk, still arms; nothing an attacker can do without this host's disk matches.
More than 8 unconfirmed attempts are refused. An accepted state is written to the record
(fsync of file and directory, waiting at most 2 s before arming). `panicor-provision
reconfirm` accepts the current state after a check.

#### CHALLENGE (`0x11`, 32 bytes) and RESPONSE (`0x03`, 73 bytes)

The host checks during the whole session that the epoch key which authenticated the handshake
still answers (a device swapped in mid-session or logic that only relays session keys cannot
sign). CHALLENGE carries 32 random bytes. The device signs
`SHA-256("panicor-challenge-v1" ‖ challenge)` with the epoch key (ECDSA P-256) and answers
RESPONSE: `u8` signature length (1–72), the DER signature, zero padding to 72 bytes.

The host sends one challenge after the baseline, before arming, and then one every
`challenge_interval_ms` (default 5000) after the previous correct answer; at most one is
outstanding. The device signs in a task below the session priority, so TELEMETRY continues
meanwhile.

#### TELEMETRY (`0x01`, 80 bytes)

| Offset | Type | Field |
|---|---|---|
| 0 | u32 | `seq`, 0 for the first TELEMETRY of the session, then +1 |
| 4 | u32 | `uptime_ms`, device monotonic clock |
| 8 | u8 | `state`: 0 BASELINE, 1 QUIET, 2 MOTION, 3 SENSOR_FAULT |
| 9 | u8 | padding, 0 |
| 10 | u16 | `reasons`, latched bit set, see below |
| 12 | u16 | `samples`: sensor samples evaluated since the previous TELEMETRY |
| 14 | u16 | padding, 0 |
| 16 | u32 | `gyro_max_mrad_s` since the previous TELEMETRY |
| 20 | u32 | `accel_max_mm_s2` since the previous TELEMETRY |
| 24 | u32 | `tilt_max_mdeg` since the previous TELEMETRY |
| 28 | u32 | `orientation_max_mdeg` since the previous TELEMETRY |
| 32 | u32 | `mag_delta_max_cut` since the previous TELEMETRY, 0.01 µT |
| 36 | i32×3 | latest calibrated gyro, mrad/s (x, y, z) |
| 48 | i32×3 | latest linear acceleration, mm/s² |
| 60 | i32×3 | latest calibrated magnetic field, 0.01 µT |
| 72 | i16×4 | latest rotation vector, Q14 (i, j, k, real) |

`reasons` bits: 0 gyro, 1 accel, 2 tilt, 3 orientation, 4 sensor timeout, 5 sensor reset,
6 sensor error, 7 tamper, 8 magnetic, 9 switch loop (protocol v9).

#### ATTEST_REQUEST (`0x18`, 36 bytes) and ATTEST_DATA (`0x07`, 208 bytes), protocol v12

Attestation (PLAN.md C46): which bootloader, TEE and app the device runs, signed inside its
ESP-TEE. The host fetches the bundle

```
u16 cert_len ‖ attestation certificate (DER, cert_len bytes) ‖ token (ESP-TEE JSON, no NUL)
```

in chunks. ATTEST_REQUEST: `nonce` 32 (the challenge, the same for all chunks of one bundle),
`offset` u16, reserved u16 (0). ATTEST_DATA: `status` u8, `len` u8 (0..200), `total` u16
(bundle size, 0 unless OK), `offset` u16 (as requested), reserved u16 (0), `data` 200 bytes
(`len` used, the rest 0).

| status | meaning |
|---|---|
| 0 | OK |
| 1 | unsupported (firmware without ESP-TEE) |
| 2 | failed (no certificate or token) |
| 3 | offset beyond the bundle |

A new nonce makes the device build a new bundle (token generation hashes the bootloader, TEE
and app images in the TEE with the device's scheduler suspended). Valid after the handshake and
only before CONFIG: the session is not counted yet and the sensor is not running; each answer
restarts the 5 s wait for CONFIG.

Verification by the host:

- The certificate is issued by the device's identity key IK (the second certificate of the
  session chain, pinned by the TLS verification), ecdsa-with-SHA256, P-256 subject key, and
  its subject has exactly one CommonName, starting with `panicor attestation `. The device's
  TEE certifies ESP-TEE's TEE-only attestation key under that name only, and no other key
  under it (the epoch key, which the app may sign with, only as `panicor epoch `).
- The token's `public_key.compressed` is the certified key; `sign.r ‖ sign.s` is an ECDSA
  P-256 signature over SHA-256 of the raw JSON text of `header`, `eat` and `public_key`,
  concatenated exactly as they appear in the token; `header.sign_alg` is
  `ecdsa_secp256r1_sha256`; `eat.auth_challenge` is the nonce (hex).
- `eat.sw_claims.{bootloader,tee,app}.part_digest`: `digest_validated` and `sign_verified`
  are true, `calc_digest` (SHA-256 over the image up to its appended hash) equals the
  host's expectation. Expectations are pinned from the first good attestation after
  enrolment; this host's own app and bootloader updates replace them with the digest of the
  image they sent. A device that attested once must keep doing so (status 1 is refused).

#### Update mode (PLAN.md C29, C30b.6) — FROZEN since firmware 1.0

Updates run in their own mode so that **every firmware from 1.0 on can always be updated by
any host, whatever main protocol version either side has**. Everything in this section,
including the link framing and the TLS identities it relies on, never changes again; the
vectors `link_hello_update`, `link_hello_ack_update` and `msg_update_*` are golden (the Rust
and C tests hold them as fixed hex).

- HELLO `version` = **1** (update protocol), `mode` = **3**. The device accepts it whatever its
  main protocol version is; HELLO_ACK carries version 1. Refused only when not provisioned (3)
  or for another update protocol version (1).
- TLS 1.3 exactly as for a session: the host checks the device's EK chain and pins, the device
  the host certificate and pin. Only the pinned host can update.
- Inside, the host sends any number of UPDATE_QUERY / UPDATE_CONFIRM, or one UPDATE_BEGIN,
  UPDATE_BEGIN_BOOTLOADER or UPDATE_BEGIN_TEE, which ends the mode (image written, or
  refused). An update-mode session is not counted.
- Extensions (user decision, PLAN.md C46): new messages only, for TEE images; the messages
  above and their vectors stay unchanged. A device that does not know a new message drops the
  session (the host reports the error); nothing else changes for it.

| Type | Name | Direction | Body |
|---|---|---|---|
| `0x15` | UPDATE_QUERY | host → device | 4: `u32` 0 |
| `0x05` | UPDATE_STATE | device → host | 128 (below) |
| `0x16` | UPDATE_CONFIRM | host → device | 4: `u32` 0 |
| `0x12` | UPDATE_BEGIN | host → device | 40 |
| `0x13` | UPDATE_DATA | host → device | 248 |
| `0x14` | UPDATE_END | host → device | 4 |
| `0x04` | UPDATE_ACK | device → host | 8 |

UPDATE_STATE (`0x05`, 128 bytes, little endian):

| Offset | Type | Field |
|---|---|---|
| 0 | u32 | update protocol version (1) |
| 4 | char×32 | running app version (`esp_app_desc_t.version`), NUL-terminated, zero-padded |
| 36 | char×32 | project name |
| 68 | u32 | app secure version |
| 72 | u32 | set bits of the `SECURE_VERSION` eFuse |
| 76 | u32 | bootloader version |
| 80 | u8 | 1: the running image came from an update and is not yet confirmed |
| 81 | u8 | 1: the self-check at this boot passed (keystore, sensor) |
| 82 | u16 | STATUS `flags` |
| 84 | u32×3 | `boot_count`, `session_count`, `tamper_count` |
| 96 | 32 | current session chain |

UPDATE_BEGIN (`0x12`, 40 bytes):

| Offset | Type | Field |
|---|---|---|
| 0 | u32 | `size`: image bytes, 1 to the update slot size |
| 4 | u32 | `secure_version` from the image's app description (anti-rollback) |
| 8 | 32 | SHA-256 over the image |

UPDATE_BEGIN_BOOTLOADER (`0x17`, 40 bytes, PLAN.md C30c): the same fields, `secure_version`
being the bootloader version (`esp_bootloader_desc_t.version`, never below the running one).
The device refuses it (1) while the running app is still pending (the passive app slot is the
staging area), checks the image as a bootloader there (with Secure Boot: its signature
against the burnt digests and the bootloader anti-rollback eFuse), then copies it into the
recovery bootloader slot when the ROM uses one, then over the primary bootloader, reading each
back before it answers UPDATE_END (with ESP-TEE only the TEE may write the primary: the
device writes the recovery slot, the TEE checks that copy again and copies it over the
primary, PLAN.md C46 step 6b; without a recovery slot it refuses with 9); then it reboots. No UPDATE_CONFIRM: the host checks the
reported `bootloader_version` and boot +1 in UPDATE_STATE. Without a recovery bootloader a
power loss during the copy bricks the device. (Device behaviour only; the messages of the
update mode are unchanged.)

UPDATE_BEGIN_TEE (`0x19`, 40 bytes, extension, PLAN.md C46 step 4, vector
`msg_update_begin_tee`): the same fields, for an ESP-TEE image (`esp_tee.bin`, project
`esp_tee`); `secure_version` from its app description (the TEE is built with the app's
configuration: it carries the app's secure version). Then UPDATE_DATA / UPDATE_END /
UPDATE_ACK as for an app. The device:

- refuses (1) while the running app is pending or the passive app slot is still being erased,
  (9) without ESP-TEE, (3) below the running TEE's secure version (TEE service; a TEE from
  before that service: the running app's secure version as the floor);
- erases the passive TEE slot, writes it through ESP-TEE (`esp_tee_ota_*`: in 1 KB blocks,
  the last one padded to 32 bytes with 0xFF: encrypted writes need 32-byte alignment);
- at UPDATE_END checks the SHA-256 and the image's app description (secure version as
  announced), answers, closes TLS, then lets ESP-TEE verify the image (format, hash, with
  Secure Boot the signature) and switch the TEE slot; ESP-TEE restarts the chip. A refused
  image leaves the old TEE; the chip restarts all the same.
- A new TEE boots "pending verify" and becomes valid when the app starts; otherwise the
  bootloader goes back to the previous TEE (ESP-TEE). No TEE anti-rollback eFuse in this
  ESP-IDF: "never older" is the device's secure-version check plus the host's pinned digest.

The host confirms with UPDATE_STATE (exactly one boot more) and an attestation in a session
(no CONFIG, not counted): the reported TEE digest must be the sent image's (`calc_digest`:
SHA-256 up to the appended hash); the record then expects it. Update the app first: the app
must work with the running TEE (same service table; new TEE services only added).

UPDATE_DATA (`0x13`, 248 bytes): `offset u32` (bytes before this chunk), `len u16` (1–240),
`u16` 0, `data u8×240` (zero padding after `len`). Chunks are sent in order without gaps; the
host keeps at most 8 unacknowledged.

UPDATE_END (`0x14`, 4 bytes): `u32` 0.

UPDATE_ACK (`0x04`, 8 bytes): `stage u8` (1 begin, 2 data, 3 end, 4 confirm), `status u8`,
`u16` 0, `offset u32` (image bytes written so far; 0 for confirm). Status: 0 ok, 1 not allowed
now (confirm: no pending image), 2 too large, 3 older security version than the running image /
the eFuse (also at UPDATE_END for an image whose firmware build number is smaller than the
running one, PLAN.md C44: device behaviour, the messages are unchanged), 4 tampered, 5 wrong offset or length, 6 SHA-256 mismatch, 7 image rejected (format,
chip, signature), 8 flash error, 9 no update slot.

```mermaid
sequenceDiagram
  participant H as Host (panicor-provision update)
  participant D as Device
  H->>D: HELLO(version 1, mode 3 update)
  H-->D: TLS 1.3 handshake, mutual auth, pins checked
  H->>D: UPDATE_QUERY
  D->>H: UPDATE_STATE(version, project, secure versions, counters, chain)
  H->>D: UPDATE_BEGIN(size, secure_version, sha256)
  D->>H: UPDATE_ACK(begin, ok)
  loop at most 8 unacknowledged chunks
    H->>D: UPDATE_DATA(offset, chunk)
    D->>H: UPDATE_ACK(data, ok, offset)
  end
  H->>D: UPDATE_END
  Note over D: SHA-256, image check (signature with Secure Boot), boot slot set
  D->>H: UPDATE_ACK(end, ok)
  Note over D: TLS close, reboot into the new image ("pending verify", 60 s)
  H->>D: HELLO(version 1, mode 3 update), TLS
  H->>D: UPDATE_QUERY
  D->>H: UPDATE_STATE(pending 1, version = the image's)
  Note over H: checks: pending, exact version, boot +1, tamper and chain unchanged
  H->>D: UPDATE_CONFIRM
  D->>H: UPDATE_ACK(confirm, ok)
  Note over D: image valid (with anti-rollback: the secure version eFuse is raised)
```

Device rules: any status other than ok ends the mode; a tampered device refuses with 4; an
image not confirmed within 60 s (or reset before) is rolled back. A normal session with STATUS
ok also confirms a pending image. Host rules: it records the update's power-up (boot +1) and
reports the update confirmed only when the device ran the new image as pending with exactly
the image's version; otherwise the update rolled back.

### Session flow

```mermaid
sequenceDiagram
  participant H as Host (panicord)
  participant D as Device
  H->>D: HELLO(version 12, session)
  D->>H: HELLO_ACK(ok)
  H-->D: TLS 1.3 handshake, mutual auth, pins checked
  loop until the bundle is complete (protocol v12)
    H->>D: ATTEST_REQUEST(nonce, offset)
    D->>H: ATTEST_DATA(status, total, offset, chunk)
  end
  Note over H: certificate, token, nonce and firmware digests checked, else arming fails
  Note over H: nonce appended to the record's pending list, fsync
  H->>D: CONFIG(nonce)
  Note over D: session counted, chain updated (one NVS write)
  D->>H: STATUS(ok, echo, chain_before, recent_boots)
  Note over H: echo must equal CONFIG and the chain must be explained, else arming fails
  loop every 1/frame_rate_hz
    D->>H: TELEMETRY(seq n)
  end
  Note over D: first baseline_samples samples: state BASELINE
  H->>D: CHALLENGE(32 random bytes)
  D->>H: RESPONSE(EK signature)
  Note over H: correct signature: ARMED
  loop every challenge_interval_ms
    H->>D: CHALLENGE
    D->>H: RESPONSE
  end
```

Device rules:

- CONFIG (or UPDATE_BEGIN) must arrive within 5 s after the handshake and only once per
  session; before it only ATTEST_REQUEST (sessions), after CONFIG only CHALLENGE (one
  outstanding at a time), after UPDATE_BEGIN only UPDATE_DATA and UPDATE_END.
- On a MOTION or SENSOR_FAULT transition the device sends a TELEMETRY immediately, without
  waiting for the frame period. The state stays latched until the session ends.
- Detection: for each sensor sample, a threshold counts as exceeded when its metric is strictly
  greater than the threshold. If any enabled threshold is exceeded for `debounce_samples`
  consecutive samples, the state becomes MOTION.
  - gyro: norm of the calibrated angular rate
  - accel: norm of the linear acceleration (gravity removed)
  - tilt: angle between the current gravity vector and the baseline gravity vector
  - orientation: angle between the current rotation vector (magnetometer-referenced) and the
    baseline rotation vector, `2·acos(|q0·q|)`
  - magnetic: norm of the difference between the uncalibrated magnetic field vector and its
    baseline (the sensor's dynamic calibration would make the calibrated field drift; the
    constant hard-iron offset cancels in the difference). Catches moving the machine without
    rotating it: indoors the field changes over a few decimetres.
- Baseline: the mean of the first `baseline_samples` gravity vectors and uncalibrated magnetic
  field vectors, and the sign-aligned, normalised mean of the rotation vectors.
- No sensor report for `sensor_timeout_ms`, or an unexpected sensor reset, latches
  SENSOR_FAULT.
- Tamper mesh (boards with a mesh, `docs/hardening.md`): a failed mesh check latches
  SENSOR_FAULT with reason `tamper` and is stored permanently on the device. From then on
  every session gets STATUS result 3 (tampered) and the sensor is not started, so the host
  cannot arm.

Host rules while armed, each of which is a trigger:

- no valid TELEMETRY within `timeout_ms` of the previous one,
- `seq` not exactly previous + 1, `uptime_ms` going backwards,
- `state` MOTION or SENSOR_FAULT, or BASELINE after the host has armed,
- any TLS error, protocol error, EOF or I/O error on the serial device, a TLS close,
- a RESPONSE that is not a valid epoch key signature over the outstanding challenge, a
  RESPONSE without a challenge, or none within `challenge_timeout_ms` (default 2000).

## 3. Provisioning

Commands (PROV_REQ `cmd`):

| Cmd | Name | Request data | Response data |
|---|---|---|---|
| `0x01` | INFO | — | `fw u8×3`, `state u8` (0 empty, 1 key, 2 committed), `backend u8` (1 software, 3 eFuse ECDSA; 2 reserved, the ATECC608B of the dropped ESP32-S3 design), `serial u8×6`, security report (32 bytes, below) |
| `0x02` | GENKEY | `flags u8`: bit 0 burn confirmed, other bits 0 | public key, 65 bytes uncompressed SEC1 |
| `0x03` | SET_CERT | IK certificate DER (≤ 1000 bytes), only with a project CA | — |
| `0x04` | SET_CA | project CA certificate DER (≤ 1000 bytes), optional | — |
| `0x05` | SET_HOST_PIN | SHA-256 of host certificate DER (32 bytes) | — |
| `0x06` | COMMIT | — | — |

`0x07` (SET_PUBKEY) is gone since protocol v11 (PLAN.md C42): it handed an ESP32-H2 the public
key of its eFuse key after an NVS erase. The ESP32-C5 exports it from the ECDSA peripheral, so
GENKEY on a device with a burnt key always answers with its public key, also after an NVS
erase.

PROV_RSP status: `0` ok, `1` bad request, `2` wrong state, `3` internal error, `4` locked,
`5` confirmation required (`6`, public key unknown, gone since v11).

#### Security report (in INFO, protocol v7, PLAN.md C30b)

The security eFuses as the firmware reads them through the eFuse API, so a host can check a
freshly prepared dongle without esptool (its ROM download mode is off after the first boot).
Nothing in it is secret. All integers little endian.

| Offset | Type | Field |
|---|---|---|
| 0 | u16 | STATUS `flags` (as in STATUS) |
| 2 | u16 | eFuse bits: 0 `SECURE_BOOT_EN`, 1 `DIS_DIRECT_BOOT`, 2 `DIS_DOWNLOAD_MODE`, 3 `ENABLE_SECURITY_DOWNLOAD`, 4 `DIS_DOWNLOAD_MANUAL_ENCRYPT`, 5 `DIS_PAD_JTAG`, 6 `DIS_USB_JTAG`, 7 `SOFT_DIS_JTAG` (odd), 8–10 `SECURE_BOOT_KEY_REVOKE0..2`, 11 `SECURE_BOOT_AGGRESSIVE_REVOKE`, 12 write protection of `SPI_BOOT_CRYPT_CNT`, 13 reserved (0; `ECDSA_FORCE_USE_HARDWARE_K` of the ESP32-H2 until v10), 14 `DIS_USB_SERIAL_JTAG_ROM_PRINT` |
| 4 | u8 | set bits of `SPI_BOOT_CRYPT_CNT` (1 development, 3 release) |
| 5 | u8 | set bits of `SECURE_VERSION` |
| 6 | u8×6 | `KEY_PURPOSE_0..5` |
| 12 | u8 | `RD_DIS` (bit n: BLOCK4+n not readable by software) |
| 13 | u8 | 0 |
| 14 | u16 | secure version of the running app |
| 16 | u32×2 | `EFUSE_RD_RS_ERR0/1`: 4 bits per block from BLOCK1 (bits 0–2 corrected errors, bit 3 uncorrectable) |
| 24 | u32 | bootloader version (`esp_bootloader_desc_t.version`) |
| 28 | u32 | 0 |

Release state (host, `SecurityReport::release_gaps`): Secure Boot on, at least one digest,
every unused digest slot revoked, no aggressive revoke, flash encryption counter 3 and
write-protected, manual encryption off, pad/USB/soft JTAG off, ROM download mode off, the
flash encryption and ECDSA key blocks read-protected, no uncorrectable eFuse error. A host
whose CA has the role `release` enrols only such a dongle, and `panicord` arms it only while
its STATUS flags show secure boot, flash encryption release, JTAG off, download mode
restricted or off and the eFuse identity key.

- Once the device is committed, HELLO(provision) is answered with status `4` locked, so no
  command (not even INFO) is reachable; a committed device reveals nothing over USB before
  the TLS handshake. There is no way back over USB. Erasing NVS (download mode) makes the device provisionable
  again, but it then has a new epoch key: every host that enrolled it refuses it until an
  admin re-enrols it.
- GENKEY always carries the one flag byte; a missing byte or an unknown bit is a bad request.
- GENKEY with the software backend creates a new key and discards a stored certificate.
- With the eFuse ECDSA backend (ESP32-C5), creating the key burns it into an eFuse key block,
  which cannot be undone:
  - On a device without a key, GENKEY needs the "burn confirmed" bit; without it the device
    answers `5` and writes nothing. `panicor-provision enroll --burn-ecdsa-key` sets the bit;
    the host also refuses on its own before sending, based on INFO.
  - On a device that has a key, GENKEY returns that key and never burns another, with or
    without the bit. A reflashed development module is re-enrolled with the same key.
- COMMIT requires a key and the host pin, and either both SET_CERT and SET_CA or neither:
  - with a CA: the IK certificate's public key must be the device key, and the certificate
    must verify against the CA;
  - without: the device issues its IK certificate itself (self-signed, same profile).

  Then it starts a new epoch: new EK, EK certificate issued by IK, counters reset to 0.
- After COMMIT the enrolment tool runs one TLS session to learn EK (any EK correctly issued by
  the pinned IK) and the counters, and writes the device record.
