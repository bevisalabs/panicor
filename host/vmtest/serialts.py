#!/usr/bin/env python3
"""Follow a serial log file and prefix every new line with the host time in ns.

Usage: serialts.py LOGFILE > OUT   (runs until killed)

QEMU writes the guest's serial console to LOGFILE as it arrives, so the timestamps are the
moments the host saw each line (used to time the trigger steps against the power loss).
"""
import sys
import time

path = sys.argv[1]
with open(path, "rb") as f:
    f.seek(0, 2)
    buf = b""
    while True:
        chunk = f.read(65536)
        if not chunk:
            time.sleep(0.001)
            continue
        now = time.time_ns()
        buf += chunk
        *lines, buf = buf.split(b"\n")
        for line in lines:
            sys.stdout.write(f"{now} {line.decode('utf-8', 'replace').rstrip()}\n")
        sys.stdout.flush()
