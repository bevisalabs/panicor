# JTAG unlocking: ideas (not decided)

Status (2026-12-04): **JTAG is off for good** on locked development boards
(`sdkconfig.defaults.locked`: `DIS_USB_JTAG`, `DIS_PAD_JTAG`) and on release boards (the
bootloader's first secure boot). The variants below are recorded for a later decision, e.g.
for failure analysis of returned boards. None is implemented.

## What the chip offers (ESP32-C5)

- `DIS_USB_JTAG`, `DIS_PAD_JTAG`: permanent.
- `SOFT_DIS_JTAG` (3 bits, odd count = disabled) disables pad JTAG "softly": the HMAC
  peripheral re-enables it until the next reset when the firmware hands it the right token
  (`esp_hmac_jtag_enable`). The token is HMAC-SHA256 over 32 zero bytes with a key in an eFuse
  block of purpose `HMAC_DOWN_JTAG`. USB JTAG cannot be re-enabled this way.
- The chip cannot compute the token itself (that key purpose only works downstream, into the
  JTAG unlock), so the key must be generated off the chip and the token computed there.
- A read-protected key can only be burnt before the first secure boot (it write-protects
  `RD_DIS`): only new boards, in the key stage of `prepare`. **Both current devkits can never
  get it**: for them only "pad JTAG off for good" or "left on" exist.
- Key blocks: device key, two Secure Boot digests and flash encryption use 4 of 6; the TEE
  secure storage (PLAN.md C46) takes a fifth; KEY5 stays free for a JTAG key.

## Variants

| Variant | Secret that opens JTAG | Remarks |
|---|---|---|
| A. Off for good (current) | none | strongest; no failure analysis over JTAG |
| B. Token kept by the host | the per-board token | a fixed secret outside the chip; sent over the authenticated link; whoever holds it and a session opens JTAG |
| C. Token stored encrypted on the dongle, opened by a passphrase from the host (user idea) | the passphrase | token in the TEE secure storage (or encrypted NVS), encrypted with a key derived from the passphrase (Argon2/PBKDF2, high cost); host and key stage delete key and token afterwards. Security = the passphrase: if the ciphertext leaks (TEE or flash encryption broken), offline brute force; so a generated high-entropy passphrase, one per board |
| D. Token on the dongle, released after a CA signature | the CA key | the dongle sends a fresh nonce, the CA signs "unlock JTAG for device X, nonce N"; the firmware checks it and hands the stored token to the HMAC peripheral. No replay; but one CA key opens every board |
| E. C + D combined | passphrase **and** CA key | strongest unlock variant: two independent secrets, per-board passphrase limits a leak to one board |

## Common properties

- An opened JTAG is full control of the chip until the next reset: RAM, the eFuse device key
  (signing as the dongle), the TEE. It is a deliberate backdoor, as safe as its secrets.
- The unlock must go through the authenticated session (protocol message, version bump) and
  be logged by the host; the dongle should report "JTAG opened since boot" in STATUS.
- An unlocked board must never be trusted again for its identity without re-enrolment
  decisions by the owner (it may have been read out).

Recommendation (2026-12-04): A for release boards; if failure analysis on returned boards is
wanted, E as a key-stage option for new boards.
