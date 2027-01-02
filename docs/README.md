# panicor documentation

Start with the [README](../README.md) if you are new to panicor. Many documents refer to steps
such as "C38"; those are entries in [PLAN.md](../PLAN.md).

## Using it

| Document | Content |
|---|---|
| [getting-started.md](getting-started.md) | install, first setup, everyday use, help, limits |
| [usage.md](usage.md) | installed files, setup wizard, `panicorctl`, unattended setup, trigger reasons |
| [panicor.example.toml](../host/config/panicor.example.toml) | the configuration values explained, with their defaults |
| [test-machine.md](test-machine.md) | trying the real trigger on a spare machine, moving panicor to another machine, recovery |

## Hardware

| Document | Content |
|---|---|
| [sensor-wiring.md](sensor-wiring.md) | wiring the BNO085 sensor, on a development board and on the PCB |
| [hardware/README.md](../hardware/README.md) | the PCB: layout, pin map, checks before ordering, assembly |
| [hardware/BOM.md](../hardware/BOM.md) | parts list |
| [hardware/research.md](../hardware/research.md) | datasheet facts behind the board (partly about earlier chips) |
| [hardware/bare-chip-evaluation.md](../hardware/bare-chip-evaluation.md) | study: a smaller board with the bare chip |
| [sensor-options.md](sensor-options.md) | study: other motion sensors |
| [battery-variant.md](battery-variant.md) | study: a dongle with a battery |

## Firmware and release

| Document | Content |
|---|---|
| [hardening.md](hardening.md) | Secure Boot, flash encryption, release procedure (irreversible steps), host settings, measurements |
| [c5-release.md](c5-release.md) | every eFuse a release dongle burns, and in which order |
| [ESP32-C5-TEE-KB.md](ESP32-C5-TEE-KB.md) | what we learned about ESP-TEE on the ESP32-C5 |
| [jtag-unlock.md](jtag-unlock.md) | ideas for unlocking JTAG on returned boards (not decided) |
| [research/espressif-issues.md](research/espressif-issues.md) | drafts of bug reports to Espressif |
| [research/espressif-mcp-evaluation.md](research/espressif-mcp-evaluation.md) | evaluation of Espressif's MCP servers |

## Security

| Document | Content |
|---|---|
| [CONCEPT.md](../CONCEPT.md) | the original design brief: security goal, threat model, design decisions |
| [physical-attacks.md](physical-attacks.md) | review of physical attacks, as of 2026-11-30 |
| [TODO-SEC.md](../TODO-SEC.md) | known attack paths and their status |
| [HISTORY.md](../HISTORY.md) | security-related changes and the reasons for them |

What protects against what, and the remaining risks: [hardening.md](hardening.md#what-protects-what).

## Development

| Document | Content |
|---|---|
| [architecture.md](architecture.md) | components, trust between them, repository layout |
| [development.md](development.md) | building and testing host, firmware and packages |
| [protocol.md](protocol.md) | the wire protocol between dongle and host |
| [test-vectors/](test-vectors/) | the byte sequences both implementations are tested against |
| [control-concept.md](control-concept.md) | the design of `panicorctl`: wizard steps, Standard and Expert, rules |
| [hardware-tests.md](hardware-tests.md) | test plan and results on real hardware |
| [PLAN.md](../PLAN.md), [TODO.md](../TODO.md) | implementation plan with status, open points |
