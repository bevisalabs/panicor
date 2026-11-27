#!/usr/bin/env python3
"""Search a guest RAM dump for disk key material and a plaintext marker (ramdump-exp.sh).

Usage: ramsearch.py DUMP KEYHEX MARKER [MARKER...]
The XTS volume key is two AES-256 keys. For each half it counts the raw key (32 bytes; also
the first two round keys of its schedule) and the rest of its expanded encryption schedule
(round keys 2..14, 208 bytes: what AES implementations keep), then the marker text.
"""
import mmap
import sys

SBOX = [0] * 256


def _sbox():
    p = q = 1
    while True:
        p = p ^ ((p << 1) & 0xFF) ^ (0x1B if p & 0x80 else 0)
        q ^= q << 1
        q ^= q << 2
        q ^= q << 4
        q &= 0xFF
        if q & 0x80:
            q ^= 0x09
        x = q ^ (((q << 1) | (q >> 7)) & 0xFF) ^ (((q << 2) | (q >> 6)) & 0xFF) ^ (((q << 3) | (q >> 5)) & 0xFF) ^ (((q << 4) | (q >> 4)) & 0xFF)
        SBOX[p] = x ^ 0x63
        if p == 1:
            break
    SBOX[0] = 0x63


def expand256(key):
    """AES-256 key expansion: 240 bytes (15 round keys)."""
    w = [list(key[i:i + 4]) for i in range(0, 32, 4)]
    rcon = 1
    for i in range(8, 60):
        t = list(w[i - 1])
        if i % 8 == 0:
            t = [SBOX[b] for b in t[1:] + t[:1]]
            t[0] ^= rcon
            rcon = (rcon << 1) ^ (0x11B if rcon & 0x80 else 0)
        elif i % 8 == 4:
            t = [SBOX[b] for b in t]
        w.append([a ^ b for a, b in zip(w[i - 8], t)])
    return bytes(b for word in w for b in word)


def count(m, needle):
    n, i = 0, m.find(needle)
    while i != -1:
        n += 1
        i = m.find(needle, i + 1)
    return n


_sbox()
# FIPS-197 C.3: last round key for the AES-256 key 00 01 .. 1f
assert expand256(bytes(range(32)))[-16:].hex() == "24fc79ccbf0979e9371ac23c6d68de36"
dump, keyhex, markers = sys.argv[1], sys.argv[2], [m.encode() for m in sys.argv[3:]]
key = bytes.fromhex(keyhex)
halves = [key[i:i + 32] for i in range(0, len(key), 32)]
with open(dump, "rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as m:
    raw = [count(m, h) for h in halves]
    sched = [count(m, expand256(h)[32:]) for h in halves]
    found = ", ".join(f"marker{i + 1} {count(m, mk)}" for i, mk in enumerate(markers))
    print(f"raw key halves {raw}, expanded schedules {sched}, {found}")
