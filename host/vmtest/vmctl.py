#!/usr/bin/env python3
"""Control a test VM started with vm.sh, from the command line (PLAN.md C16).

  vmctl.py NAME shot FILE.png            screenshot of the graphical console (QMP screendump)
  vmctl.py NAME keys TEXT                type TEXT on the graphical console ("\\n" = Enter)
  vmctl.py NAME key KEY[+KEY..]          one key combination, e.g. ctrl+alt+f2, ret, esc
  vmctl.py NAME send TEXT                write TEXT to the serial console ("\\n" = Enter)
  vmctl.py NAME expect REGEX [SECONDS]   wait until the serial output matches REGEX
  vmctl.py NAME unlock [SECONDS]         answer the LUKS passphrase prompt on the serial console
  vmctl.py NAME login [SECONDS]          log in on the serial console (getty)
  vmctl.py NAME run COMMAND [SECONDS]    run COMMAND in the serial shell, print its output,
                                         exit with its exit code
  vmctl.py NAME sudo COMMAND [SECONDS]   the same as root (sudo -S with VM_PASSWORD)
  vmctl.py NAME qmp JSON                 raw QMP command, e.g. '{"execute":"system_reset"}'

Credentials come from vm.env (VM_USER, VM_PASSWORD, VM_LUKS_PASSPHRASE).
"""
import json
import os
import re
import socket
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))


def env():
    vals = {}
    with open(os.path.join(HERE, "vm.env")) as f:
        for line in f:
            line = line.strip()
            if line and not line.startswith("#") and "=" in line:
                k, v = line.split("=", 1)
                v = v.split(" #", 1)[0].strip()
                if len(v) >= 2 and v[0] == v[-1] and v[0] in "'\"":
                    v = v[1:-1]
                vals[k.strip()] = v
    return vals


ENV = env()


def workdir(name):
    return os.path.join(ENV["VM_WORK"], name)


# --- QMP ---------------------------------------------------------------------------------

class Qmp:
    def __init__(self, name):
        self.s = socket.socket(socket.AF_UNIX)
        self.s.connect(os.path.join(workdir(name), "qmp.sock"))
        self.f = self.s.makefile("rw")
        self._read()  # greeting
        self.cmd("qmp_capabilities")

    def _read(self):
        while True:
            msg = json.loads(self.f.readline())
            if "event" not in msg:
                return msg

    def cmd(self, execute, **args):
        self.f.write(json.dumps({"execute": execute, "arguments": args} if args else {"execute": execute}) + "\n")
        self.f.flush()
        r = self._read()
        if "error" in r:
            raise SystemExit(f"QMP {execute}: {r['error']}")
        return r.get("return")


SHIFTED = {
    "!": "1", "@": "2", "#": "3", "$": "4", "%": "5", "^": "6", "&": "7", "*": "8", "(": "9", ")": "0",
    "_": "minus", "+": "equal", "{": "bracket_left", "}": "bracket_right", "|": "backslash",
    ":": "semicolon", '"': "apostrophe", "~": "grave_accent", "<": "comma", ">": "dot", "?": "slash",
}
PLAIN = {
    " ": "spc", "-": "minus", "=": "equal", "[": "bracket_left", "]": "bracket_right", "\\": "backslash",
    ";": "semicolon", "'": "apostrophe", "`": "grave_accent", ",": "comma", ".": "dot", "/": "slash",
    "\n": "ret", "\t": "tab",
}


def qcodes(ch):
    if ch.isascii() and ch.isalpha():
        return ["shift", ch.lower()] if ch.isupper() else [ch]
    if ch.isdigit():
        return [ch]
    if ch in PLAIN:
        return [PLAIN[ch]]
    if ch in SHIFTED:
        return ["shift", SHIFTED[ch]]
    raise SystemExit(f"cannot type {ch!r}")


def send_keys(q, codes):
    q.cmd("send-key", keys=[{"type": "qcode", "data": c} for c in codes])
    time.sleep(0.04)


# --- serial console ----------------------------------------------------------------------

# terminal control sequences: CSI (colours, cursor, bracketed paste) and OSC (e.g. the
# systemd prompt context markers), which would break the expect patterns
ANSI = re.compile(r"\x1b\[[0-9;?=]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[=>]")


class Serial:
    def __init__(self, name):
        self.s = socket.socket(socket.AF_UNIX)
        self.s.connect(os.path.join(workdir(name), "serial.sock"))
        self.s.settimeout(0.2)
        self.buf = ""

    def send(self, text):
        self.s.sendall(text.encode())

    def expect(self, pattern, timeout):
        rx = re.compile(pattern)
        end = time.time() + timeout
        while time.time() < end:
            m = rx.search(self.buf)
            if m:
                out, self.buf = self.buf[: m.end()], self.buf[m.end():]
                return out
            try:
                data = self.s.recv(4096)
                if not data:
                    break
                self.buf = ANSI.sub("", self.buf + data.decode(errors="replace").replace("\r", ""))
            except socket.timeout:
                pass
        raise SystemExit(f"timeout waiting for {pattern!r}; last output:\n{self.buf[-800:]}")


def unescape(t):
    return t.encode().decode("unicode_escape")


def run(name, command, timeout):
    s = Serial(name)
    marker = f"__panicor_{int(time.time() * 1000)}__"
    # sudo needs the password on stdin; the rest of the command must not read stdin.
    s.send(f"{command}; echo {marker}rc=$?\n")
    out = s.expect(re.escape(marker) + r"rc=(\d+)", timeout)
    m = re.search(re.escape(marker) + r"rc=(\d+)", out)
    body = out[: m.start()]
    # drop the echoed command line
    lines = body.split("\n", 1)
    print(lines[1] if len(lines) > 1 else "", end="")
    return int(m.group(1))


def main():
    if len(sys.argv) < 3:
        raise SystemExit(__doc__)
    name, op, args = sys.argv[1], sys.argv[2], sys.argv[3:]
    if op == "shot":
        Qmp(name).cmd("screendump", filename=os.path.abspath(args[0]), format="png")
    elif op == "keys":
        q = Qmp(name)
        for ch in unescape(args[0]):
            send_keys(q, qcodes(ch))
    elif op == "key":
        send_keys(Qmp(name), args[0].split("+"))
    elif op == "send":
        Serial(name).send(unescape(args[0]))
    elif op == "expect":
        print(Serial(name).expect(args[0], float(args[1]) if len(args) > 1 else 30))
    elif op == "unlock":
        s = Serial(name)
        s.expect(r"([Pp]assphrase|unlock disk)[^\n]*:", float(args[0]) if args else 120)
        s.send(ENV["VM_LUKS_PASSPHRASE"] + "\n")
    elif op == "login":
        s = Serial(name)
        s.send("\n")
        s.expect(r"login: ", float(args[0]) if args else 120)
        s.send(ENV["VM_USER"] + "\n")
        s.expect(r"Password: ", 30)
        s.send(ENV["VM_PASSWORD"] + "\n")
        s.expect(r"[$#] $", 30)
        # plain output for the expect logic: no colours, no bracketed paste, no history
        s.send("export TERM=dumb LC_ALL=C.UTF-8 HISTFILE=/dev/null PROMPT_COMMAND= PS1='$ '; bind 'set enable-bracketed-paste off' 2>/dev/null\n")
        s.expect(r"[$#] $", 10)
    elif op == "run":
        sys.exit(run(name, args[0], float(args[1]) if len(args) > 1 else 120))
    elif op == "sudo":
        # leading space: kept out of the shell history where HISTCONTROL ignores it
        pw = ENV["VM_PASSWORD"].replace("'", "'\\''")
        cmd = args[0].replace("'", "'\\''")
        sys.exit(run(name, f" printf '%s\\n' '{pw}' | sudo -S -p '' sh -c '{cmd}'", float(args[1]) if len(args) > 1 else 300))
    elif op == "qmp":
        req = json.loads(args[0])
        print(json.dumps(Qmp(name).cmd(req["execute"], **req.get("arguments", {})), indent=1))
    else:
        raise SystemExit(__doc__)


if __name__ == "__main__":
    main()
