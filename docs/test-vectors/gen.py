#!/usr/bin/env python3
"""Generate docs/test-vectors/vectors.txt.

This is a third, independent encoding of docs/protocol.md. The Rust crate panicor-proto and
the C component panicor_core both decode and re-encode these vectors in their tests.

Usage: python3 -I docs/test-vectors/gen.py > docs/test-vectors/vectors.txt
"""
import struct

MAGIC = b"PK"


def link(kind, payload):
    return MAGIC + struct.pack("<BH", kind, len(payload)) + payload


def msg(t, body):
    return struct.pack("<BB", t, len(body)) + body


CONFIG = struct.pack(
    "<HHIIIIHHII",
    50,      # frame_rate_hz
    100,     # sensor_rate_hz
    150,     # gyro_mrad_s
    400,     # accel_mm_s2
    3000,    # tilt_mdeg
    10000,   # orientation_mdeg
    3,       # debounce_samples
    50,      # baseline_samples
    200,     # sensor_timeout_ms
    1000,    # mag_delta_cut (0.01 uT)
) + bytes(range(0xA0, 0xB0)) + struct.pack("<I", 1) + bytes(range(0xC0, 0xD0))
# session nonce, inputs (switch loop, v9), sensor label to write (v10)
assert len(CONFIG) == 68
LABEL = bytes(range(0xD0, 0xE0))  # the sensor's user record as read (STATUS, v10)

STATE = struct.pack("<IIIHxx", 7, 42, 0, 0x003E)  # boot, session, tamper, flags
CHAIN = bytes(range(0x40, 0x60))  # chain before this session
RECENT = struct.pack("<8I", 0, 0, 5, 6, 6, 6, 7, 7)  # boot counts of the last sessions
STATUS = struct.pack("<B3B", 0, 1, 2, 3) + CONFIG + STATE + CHAIN + RECENT + LABEL
assert len(STATUS) == 168
STATUS_TAMPERED = (struct.pack("<B3B", 3, 1, 2, 3) + CONFIG + struct.pack("<IIIHxx", 7, 43, 1, 0x003F)
                   + bytes(32) + bytes(32) + bytes(16))

CHALLENGE = bytes(range(0x00, 0x20))
SIG = bytes([0x30, 0x44, 0x02, 0x20]) + bytes([0x11] * 32) + bytes([0x02, 0x20]) + bytes([0x22] * 32)
RESPONSE = bytes([len(SIG)]) + SIG + bytes(72 - len(SIG))
assert len(RESPONSE) == 73


def telemetry(seq, uptime, state, reasons, samples, maxima, gyro, accel, mag, rot):
    """maxima = gyro, accel, tilt, orientation, mag_delta"""
    b = (
        struct.pack("<IIBxHHxx", seq, uptime, state, reasons, samples)
        + struct.pack("<5I", *maxima)
        + struct.pack("<3i", *gyro)
        + struct.pack("<3i", *accel)
        + struct.pack("<3i", *mag)
        + struct.pack("<4h", *rot)
    )
    assert len(b) == 80
    return b


TELEMETRY = telemetry(0x01020304, 123456, 1, 0, 2, (12, 34, 560, 7800, 90),
                      (-5, 6, -7), (100, -200, 300), (2500, -1250, 4000), (0, 0, 16383, -1))
TELEMETRY_MOTION = telemetry(77, 9000, 2, 0x05, 1, (900, 20, 4100, 0, 0),
                             (0, 0, 900), (0, 0, 0), (0, 0, 0), (1, 2, 3, 16380))
TELEMETRY_TAMPER = telemetry(78, 9020, 3, 0x80, 2, (3, 10, 50, 80, 0),
                             (1, -2, 3), (4, -5, 6), (2500, -300, 4100), (0, 0, 0, 16384))
TELEMETRY_MAGNETIC = telemetry(79, 9040, 2, 0x0100, 2, (3, 10, 50, 80, 1234),
                               (1, -2, 3), (4, -5, 6), (2600, -300, 4100), (0, 0, 0, 16384))

VERSION = 12

# Firmware update (C29)
UPD_SHA = bytes(range(0xA0, 0xC0))
UPDATE_BEGIN = struct.pack("<II", 458752, 1) + UPD_SHA
UPD_CHUNK = bytes(range(0x30, 0x30 + 37))
UPDATE_DATA = struct.pack("<IHH", 240 * 3, len(UPD_CHUNK), 0) + UPD_CHUNK + bytes(240 - len(UPD_CHUNK))
UPDATE_END = struct.pack("<I", 0)
UPDATE_ACK = struct.pack("<BBHI", 2, 0, 0, 240 * 3 + len(UPD_CHUNK))
UPDATE_ACK_REFUSED = struct.pack("<BBHI", 1, 3, 0, 0)

# Update mode (C30b.6): FROZEN since firmware 1.0. These vectors, and the update messages
# above, must never change: the Rust and C tests also hold them as fixed hex (golden).
UPDATE_PROTOCOL = 1
UPDATE_QUERY = bytes(4)
UPDATE_CONFIRM = bytes(4)
UPDATE_STATE = (
    struct.pack("<I", UPDATE_PROTOCOL)
    + b"1.0.0".ljust(32, b"\0")
    + b"panicor".ljust(32, b"\0")
    + struct.pack("<III", 2, 1, 1)                 # app / eFuse secure version, bootloader
    + struct.pack("<BBH", 1, 1, 0x003E)             # pending, self-check ok, STATUS flags
    + struct.pack("<III", 8, 43, 0)                 # boot, session, tamper count
    + bytes(range(0x60, 0x80))                      # session chain
)
UPDATE_ACK_CONFIRM = struct.pack("<BBHI", 4, 0, 0, 0)

# LOG (protocol v8, C31): seq u32, dropped u16, level u8, len u8, text[128] zero-padded
LOG_TEXT = b"W (1234) session: session failed: -0x7280"
LOG = struct.pack("<IHBB", 17, 2, ord("W"), len(LOG_TEXT)) + LOG_TEXT.ljust(128, b"\0")
UPDATE_BEGIN_BOOTLOADER = struct.pack("<II", 45056, 2) + UPD_SHA  # size, bootloader version
# Update mode extension (C46): a TEE image follows; size, secure version, SHA-256
UPDATE_BEGIN_TEE = struct.pack("<II", 196608, 1) + UPD_SHA

# Attestation (protocol v12, C46). ATTEST_REQUEST: nonce[32], offset u16, reserved u16.
# ATTEST_DATA: status u8, len u8, total u16, offset u16, reserved u16, data[200] zero-padded.
ATTEST_NONCE = bytes(range(0xA0, 0xC0))
ATTEST_REQUEST = ATTEST_NONCE + struct.pack("<HH", 400, 0)
ATTEST_CHUNK = bytes((i * 7) & 0xFF for i in range(200))
ATTEST_DATA = struct.pack("<BBHHH", 0, 200, 1234, 400, 0) + ATTEST_CHUNK
ATTEST_DATA_LAST = struct.pack("<BBHHH", 0, 34, 1234, 1200, 0) + ATTEST_CHUNK[:34].ljust(200, b"\0")
ATTEST_DATA_UNSUPPORTED = struct.pack("<BBHHH", 1, 0, 0, 0, 0) + bytes(200)

VECTORS = [
    ("link_hello_session", link(0x01, bytes([VERSION, 1]))),
    ("link_hello_provision", link(0x01, bytes([VERSION, 2]))),
    ("link_hello_ack_ok", link(0x02, bytes([VERSION, 1, 0]))),
    ("link_tls_3", link(0x03, bytes([0x16, 0x03, 0x03]))),
    ("link_prov_req_info", link(0x04, bytes([0x01]))),
    ("link_prov_req_genkey", link(0x04, bytes([0x02, 0x00]))),
    ("link_prov_req_genkey_burn", link(0x04, bytes([0x02, 0x01]))),
    ("msg_config", msg(0x10, CONFIG)),
    ("msg_status", msg(0x02, STATUS)),
    ("msg_status_tampered", msg(0x02, STATUS_TAMPERED)),
    ("msg_challenge", msg(0x11, CHALLENGE)),
    ("msg_response", msg(0x03, RESPONSE)),
    ("msg_telemetry", msg(0x01, TELEMETRY)),
    ("msg_telemetry_motion", msg(0x01, TELEMETRY_MOTION)),
    ("msg_telemetry_tamper", msg(0x01, TELEMETRY_TAMPER)),
    ("msg_telemetry_magnetic", msg(0x01, TELEMETRY_MAGNETIC)),
    ("msg_update_begin", msg(0x12, UPDATE_BEGIN)),
    ("msg_update_data", msg(0x13, UPDATE_DATA)),
    ("msg_update_end", msg(0x14, UPDATE_END)),
    ("msg_update_ack", msg(0x04, UPDATE_ACK)),
    ("msg_update_ack_refused", msg(0x04, UPDATE_ACK_REFUSED)),
    ("link_hello_update", link(0x01, bytes([UPDATE_PROTOCOL, 3]))),
    ("link_hello_ack_update", link(0x02, bytes([UPDATE_PROTOCOL, 3, 0]))),
    ("msg_update_query", msg(0x15, UPDATE_QUERY)),
    ("msg_update_confirm", msg(0x16, UPDATE_CONFIRM)),
    ("msg_update_state", msg(0x05, UPDATE_STATE)),
    ("msg_update_ack_confirm", msg(0x04, UPDATE_ACK_CONFIRM)),
    ("msg_update_begin_bootloader", msg(0x17, UPDATE_BEGIN_BOOTLOADER)),
    ("msg_log", msg(0x06, LOG)),
    ("msg_update_begin_tee", msg(0x19, UPDATE_BEGIN_TEE)),
    ("msg_attest_request", msg(0x18, ATTEST_REQUEST)),
    ("msg_attest_data", msg(0x07, ATTEST_DATA)),
    ("msg_attest_data_last", msg(0x07, ATTEST_DATA_LAST)),
    ("msg_attest_data_unsupported", msg(0x07, ATTEST_DATA_UNSUPPORTED)),
]

print("# Generated by gen.py. Format: name = hex")
for name, data in VECTORS:
    print(f"{name} = {data.hex()}")
