# HISTORY

Security-motivated changes. Each entry states what was removed or changed and why.

## 2026-11-25 — A stop during a system shutdown no longer disarms (F1, CWE-863)

**Before:** while ARMED, any SIGTERM/SIGINT disarmed `panicord`
(`daemon.rs`: `if deps.stop.load(..) { .. return Ok(Outcome::Stopped) }`). systemd sends that
same SIGTERM on every reboot or poweroff, including ones that need no credentials
(Ctrl-Alt-Del on a VT, the logind reboot key, a greeter Restart). Such a reboot therefore
skipped the dm-crypt key wipe and the immediate power off, and the warm reboot left the keys
in RAM for a cold-boot read.

**Now:** a stop while ARMED asks PID 1 for its state (`systemctl is-system-running`, 2 s
limit, new `shutdown.rs`):
- `stopping`: fire the trigger with `Reason::Shutdown`;
- the state cannot be determined: also fire (fail closed);
- otherwise: disarm as before.

On hosts without systemd as init, the old behaviour is kept. The baseline phase is
unchanged.

**Consequence:** while armed, a planned reboot or poweroff (even by root) wipes the keys and
cuts power without sync. Run `systemctl stop panicord` first.

Found by a Claude Security scan (report `CLAUDE-SECURITY-20261121-223757/`, panel vote 2/3).
The patch was verified by an independent review and an adversarial review of the diff.
