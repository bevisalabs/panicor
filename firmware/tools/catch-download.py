#!/usr/bin/env python3
"""Rescue tool (docs/ESP32-C5-TEE-KB.md): catch a restarting ESP32-C5 on its USB-Serial-JTAG port and reset it into ROM download mode
(esptool's USB-JTAG reset sequence). A disconnect once the sequence started counts as done
(the chip re-enumerates when it resets).

Usage (ESP-IDF's Python, the raw /dev/ttyACMx node: the by-id link appears too late):
    python firmware/tools/catch-download.py /dev/ttyACM0 [seconds]
then flash with esptool --before no-reset (the chip waits in ROM download mode).
Development boards only (needs the ROM download mode)."""
import os, sys, time, serial
port = sys.argv[1]
deadline = time.time() + float(sys.argv[2] if len(sys.argv) > 2 else 60)
while time.time() < deadline:
    if not os.path.exists(port):
        time.sleep(0.002)
        continue
    try:
        s = serial.Serial(port, 115200, timeout=0.1)
    except Exception:
        time.sleep(0.005)
        continue
    try:
        s.rts = False; s.dtr = False; time.sleep(0.05)
        s.dtr = True; s.rts = False; time.sleep(0.05)
        s.rts = True; s.dtr = False; s.rts = True; time.sleep(0.05)
        s.dtr = False; s.rts = False
    except Exception:
        pass
    try:
        s.close()
    except Exception:
        pass
    print("reset sequence sent"); sys.exit(0)
print("timeout"); sys.exit(1)
