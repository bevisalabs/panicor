# panicor wire protocol, version 3

All integers are little-endian. Both implementations (`host/crates/panicor-proto`,
`firmware/components/panicor_core`) are tested against the vectors in
`docs/test-vectors/`.

## 1. Link layer

The USB CDC-ACM byte stream carries link frames. On the ESP32-H2 this is the fixed-function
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
| `0x01` | HELLO | host → device | `version u8` (=3), `mode u8` (1 session, 2 provision) |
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
- Server certificate: issued by the project CA, SAN `device.panicor.invalid`. The host checks
  the chain to the CA **and** that SHA-256 over the leaf certificate DER equals the pinned
  device fingerprint.
- Client certificate: issued by the same CA. The device checks the chain **and** the pinned
  host fingerprint. Certificate validity dates are not checked on the device (no clock).
- Handshake timeout: 5 s on both sides by default.

### Application messages

Inside the TLS stream, each message is `type u8`, `len u8`, then exactly `len` body bytes.
Every type has one fixed length; anything else is a protocol error.

| Type | Name | Direction | Body length |
|---|---|---|---|
| `0x01` | TELEMETRY | device → host | 80 |
| `0x02` | STATUS | device → host | 36 |
| `0x10` | CONFIG | host → device | 32 |

#### CONFIG (`0x10`, 32 bytes)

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

At least one of the five thresholds must be non-zero.

#### STATUS (`0x02`, 36 bytes)

| Offset | Type | Field |
|---|---|---|
| 0 | u8 | `result`: 0 ok, 1 invalid config, 2 sensor not ready, 3 tampered |
| 1 | u8×3 | firmware version major, minor, patch |
| 4 | 32 | echo of the CONFIG body as the device applied it |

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
6 sensor error, 7 tamper, 8 magnetic.

### Session flow

```mermaid
sequenceDiagram
  participant H as Host (panicord)
  participant D as Device
  H->>D: HELLO(version 3, session)
  D->>H: HELLO_ACK(ok)
  H-->D: TLS 1.3 handshake, mutual auth, pins checked
  H->>D: CONFIG
  D->>H: STATUS(ok, echo)
  Note over H: echo must equal CONFIG, else arming fails
  loop every 1/frame_rate_hz
    D->>H: TELEMETRY(seq n)
  end
  Note over D: first baseline_samples samples: state BASELINE
  Note over H: first QUIET frame after BASELINE: ARMED
```

Device rules:

- CONFIG must arrive within 5 s after the handshake and only once per session.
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
- any TLS error, protocol error, EOF or I/O error on the serial device, a TLS close.

## 3. Provisioning

Commands (PROV_REQ `cmd`):

| Cmd | Name | Request data | Response data |
|---|---|---|---|
| `0x01` | INFO | — | `fw u8×3`, `state u8` (0 empty, 1 key, 2 committed), `backend u8` (1 software, 2 ATECC608B, 3 eFuse ECDSA), `serial u8×6` |
| `0x02` | GENKEY | `flags u8`: bit 0 burn confirmed, other bits 0 | public key, 65 bytes uncompressed SEC1 |
| `0x03` | SET_CERT | device certificate DER (≤ 1000 bytes) | — |
| `0x04` | SET_CA | CA certificate DER (≤ 1000 bytes) | — |
| `0x05` | SET_HOST_PIN | SHA-256 of host certificate DER (32 bytes) | — |
| `0x06` | COMMIT | — | — |

PROV_RSP status: `0` ok, `1` bad request, `2` wrong state, `3` internal error, `4` locked,
`5` confirmation required.

- Once the device is committed, HELLO(provision) is answered with status `4` locked, so no
  command (not even INFO) is reachable; a committed device reveals nothing over USB before
  the TLS handshake. There is no way back over USB; re-provisioning needs a reflash (impossible in production with Secure Boot and
  flash encryption).
- GENKEY always carries the one flag byte; a missing byte or an unknown bit is a bad request.
- GENKEY with the software backend creates a new key and discards a stored certificate.
- With the ATECC608B Trust&Go backend, the key in slot 0 was generated inside the chip at the
  factory and cannot be replaced, so GENKEY returns that public key.
- With the eFuse ECDSA backend (ESP32-H2), creating the key burns it into an eFuse key block,
  which cannot be undone:
  - On a device without a key, GENKEY needs the "burn confirmed" bit; without it the device
    answers `5` and writes nothing. `panicor-provision enroll --burn-ecdsa-key` sets the bit;
    the host also refuses on its own before sending, based on INFO.
  - On a device that has a key, GENKEY returns that key and never burns another, with or
    without the bit. A reflashed development module is re-enrolled with the same key.
- COMMIT requires a key, certificate, CA and host pin, and checks that the certificate's public
  key matches the device key.
