#!/usr/bin/env python3
"""Second machine: receive the test machine's kernel log (netconsole, UDP) or read its serial
console, timestamp every line, and report per power-off run (PLAN.md C18):

  go -> "reboot: Power down"   kernel shutdown (drivers), the part that can hang
  go -> last line              the console goes silent

Usage:
  listen.py udp [PORT]          netconsole target (default port 6666)
  listen.py serial /dev/ttyUSB0 serial console (115200 8N1, set with stty beforehand)
Writes every line with its timestamp to listen-<date>.log as well. Ctrl-C ends.
"""
import socket
import sys
import time

MARK_GO = ("hwtest: go", "panicor: TRIGGER")
MARK_DOWN = "reboot: Power down"


def lines_udp(port):
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.bind(("0.0.0.0", port))
    s.settimeout(0.5)
    buf = b""
    while True:
        try:
            data, _ = s.recvfrom(65536)
        except socket.timeout:
            yield None
            continue
        buf += data
        *ls, buf = buf.split(b"\n")
        for l in ls:
            yield l.decode("utf-8", "replace").rstrip()


def lines_serial(path):
    with open(path, "rb", buffering=0) as f:
        buf = b""
        while True:
            data = f.read(4096)
            if not data:
                yield None
                continue
            buf += data
            *ls, buf = buf.split(b"\n")
            for l in ls:
                yield l.decode("utf-8", "replace").rstrip()


def main():
    if len(sys.argv) < 2 or sys.argv[1] not in ("udp", "serial"):
        raise SystemExit(__doc__)
    src = lines_udp(int(sys.argv[2]) if len(sys.argv) > 2 else 6666) if sys.argv[1] == "udp" else lines_serial(sys.argv[2])
    log = open(time.strftime("listen-%Y%m%d-%H%M%S.log"), "w")
    go = down = last = None
    for line in src:
        now = time.monotonic()
        if line is None:
            # silence for 3 s after a go: the run is over
            if go is not None and last is not None and now - last > 3:
                ms = lambda t: f"{(t - go) * 1000:.0f} ms" if t else "never"
                print(f"RESULT go->Power down {ms(down)}, go->last line {ms(last)}", flush=True)
                log.write(f"RESULT go->Power down {ms(down)}, go->last line {ms(last)}\n")
                log.flush()
                go = down = None
            continue
        last = now
        log.write(f"{time.time():.6f} {line}\n")
        log.flush()  # every line on disk at once: a Ctrl-C or a crash must not lose the run
        log.flush()
        if any(m in line for m in MARK_GO):
            go, down = now, None
            print(f"go: {line}", flush=True)
        elif MARK_DOWN in line and go is not None:
            down = now


if __name__ == "__main__":
    main()
