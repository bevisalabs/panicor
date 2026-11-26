#!/usr/bin/env python3
"""Persistent emulated flash for the linux-device build (PANICOR_SIM_FLASH).

  sim_flash.py create    FLASH PARTITION_TABLE_BIN   erased flash with the partition table
  sim_flash.py erase-nvs FLASH                       erase the "nvs" partition (like a
                                                     ROM download mode erase)

The partition table lives at 0x8000 (CONFIG_PARTITION_TABLE_OFFSET): 32-byte entries,
magic 0x50AA, type, subtype, offset, size, 16-byte name, flags.
"""
import struct
import sys

TABLE_OFFSET = 0x8000
SECTOR = 0x1000


def entries(table):
    for i in range(0, len(table) - 31, 32):
        magic, ptype, subtype, offset, size, name, _flags = struct.unpack_from("<HBBII16sI", table, i)
        if magic != 0x50AA:
            break
        yield name.rstrip(b"\0").decode(), offset, size


def create(path, table_path):
    table = open(table_path, "rb").read()
    end = max(offset + size for _, offset, size in entries(table))
    size = (end + SECTOR - 1) // SECTOR * SECTOR
    flash = bytearray(b"\xff" * size)
    flash[TABLE_OFFSET:TABLE_OFFSET + len(table)] = table
    with open(path, "wb") as f:
        f.write(flash)


def erase_nvs(path):
    with open(path, "r+b") as f:
        flash = bytearray(f.read())
        found = [e for e in entries(bytes(flash[TABLE_OFFSET:TABLE_OFFSET + 0xC00])) if e[0] == "nvs"]
        if not found:
            sys.exit("no nvs partition in the flash image")
        _, offset, size = found[0]
        flash[offset:offset + size] = b"\xff" * size
        f.seek(0)
        f.write(flash)


def main():
    if len(sys.argv) == 4 and sys.argv[1] == "create":
        create(sys.argv[2], sys.argv[3])
    elif len(sys.argv) == 3 and sys.argv[1] == "erase-nvs":
        erase_nvs(sys.argv[2])
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
