# panicor control: concept (PLAN.md C38)

Status: implemented (PLAN.md C38, C39; the wizard groups the twelve steps of section 4 into seven
full-screen pages). This is the design document; how to use the program: [usage.md](usage.md). It
replaced the setup by hand (copying `panicor.toml.example`, `panicor-provision --dir … --port …`,
`panicord --config …`) with one guided application.

## 1. Goals

- **One entry point.** `panicorctl` (root) guides through the first setup as a wizard and is
  afterwards the place for every change, check and maintenance task.
- **Nothing has to be typed.** Every setting has a default; the wizard can be finished by
  accepting the recommendations. Every value can be changed later.
- **Every choice explains itself:** what it does, what it protects against, what it costs
  (usability, data loss, irreversibility), and what panicor recommends **for this machine**
  (laptop or desktop, encrypted root, watchdog present, …), with the reason.
- **Two levels.** *Standard* shows what an owner decides; *Expert* additionally shows every
  timing, path, key and the risky device operations. The level changes what is shown, never
  the defaults.
- **Dedicated commands only where needed:** for systemd, for scripts and remote use, and for
  automation without a terminal (section 7).
- **Standard locations, no paths on the command line** (section 3). Options remain as
  overrides for development and tests only.

## 2. Entry and modes

```
panicorctl            # control: the wizard on first use, the dashboard afterwards
```

```mermaid
flowchart TD
  S[panicorctl] --> R{root?}
  R -- no --> RO[read-only overview<br/>= panicorctl status, hint: run as root]
  R -- yes --> F{setup complete?}
  F -- no --> W[Wizard<br/>resumes at the first open step]
  F -- yes --> D[Dashboard<br/>Overview first: what needs attention]
  W -- finished --> D
  D -- "Setup again / single wizard step" --> W
```

- **Setup complete** = identity present, a dongle enrolled, `panicor.toml` present and valid,
  the service enabled. The wizard's progress is derived from the system each time (no separate
  state file), so an interrupted wizard simply resumes, and changes made by hand are respected.
  A decision step is done when its Standard values are written explicitly in `panicor.toml`
  (accepting a recommendation writes it; skipping leaves the key out, the default applies and
  the step stays open). A new `panicor.toml` therefore holds only `dry_run = true`.
- **Terminal:** full screen on a TTY; on anything else (`--lines`, SSH without a TTY, a log)
  the same content line by line with numbered choices. Both render the same model.
- **Level:** chosen in the wizard's first step, switchable anytime (key **x**); remembered in
  `/etc/panicor/control.toml` (UI preferences only, never security settings).
- **While armed:** everything stays readable. A change that needs panicord to reload shows
  what happens ("panicord restarts: disarmed for about 2 s, arms again") and asks first.

## 3. Standard locations

| What | Where | Created by |
|---|---|---|
| Configuration | `/etc/panicor/panicor.toml` (0600) | wizard step *Configuration*, from the defaults |
| Host identity, CA | `/etc/panicor/` (`host.key` 0600; `ca.key` to be moved offline) | wizard step *Identity* |
| Firmware signing keys (expert) | `/etc/panicor/signing/`, backup key on another medium | *Device → Prepare* |
| Device records | `/var/lib/panicor/` | enrolment, panicord |
| Runtime (armed marker, socket) | `/run/panicor/` | systemd |
| Dongle | `/dev/panicor` (udev rule, installed by the wizard) | wizard step *Dongle* |
| UI preferences | `/etc/panicor/control.toml` | control |

Configuration defaults (so the file may be short):
`device = "/dev/panicor"`, the PKI paths above, `device_identity` empty = the only record in
`record_dir` (several records: an error naming them). The daemon never creates its own
configuration: a missing file is an error pointing to `panicorctl`.

## 4. The wizard

Each step: a short explanation, the detected facts, the recommended choice preselected, the
effects of the alternatives. **Enter** accepts, **s** skips (defaults apply, the step stays
open on the Overview), **b** back. Irreversible actions need the word `yes` typed.

```mermaid
flowchart TD
  A[1 Welcome and system check] --> B[2 Level: Standard / Expert]
  B --> C[3 Machine profile]
  C --> D[4 Identity]
  D --> E[5 Dongle: detect, prepare, enrol]
  E --> F[6 Placement and USB path]
  F --> G[7 Detection: measure and tune]
  G --> H[8 Trigger]
  H --> I[9 Physical access and hardening]
  I --> J[10 Policies]
  J --> K[11 Dry run]
  K --> L[12 Protect for real]
```

| # | Step | What it does | Default / recommendation |
|---|---|---|---|
| 1 | Welcome, system check | Root, systemd, package files, kernel features (lockdown, IOMMU, memory encryption, swap, init_on_free, MOR), dm-crypt devices found, power-off routes. Red items explained, with the step that fixes them | — |
| 2 | Level | Standard or Expert (section 5) | Standard |
| 3 | Machine profile | Laptop / desktop / server, detected from the DMI chassis type; sets the recommendations of later steps (lid, battery, power button, hotplug) | detected |
| 4 | Identity | Creates the host identity and the project CA; explains that `ca.key` is the root of trust and should leave the machine; *Expert:* CA role (release / development), no CA (pinning only), names | release CA; prompt to move `ca.key` to a medium |
| 5 | Dongle | Finds the dongle (by USB identity, also before the udev rule exists), installs the udev rule (`/dev/panicor`), reads its state: *blank* → Prepare (expert, irreversible lock-down, needs the signing keys), *provisionable* → Enrol (eFuse key burn when needed: irreversible, typed `yes`), *enrolled here* → done, *enrolled elsewhere* → explanation (moving, section 6) | enrol; the burn is explained before |
| 6 | Placement, USB path | Picture of the USB path; recommends a port directly on the machine (no hub, no extender); pins the path and the link round trip; `topology` | warn (standard), refuse recommended when the port is fixed |
| 7 | Detection | The tuning (today's *Tune thresholds*): rest ≥ 1 min at the final place (environment, `frozen_ms`, field range), allowed disturbances, movements that must trigger; proposes thresholds with margins; shows how close each disturbance came. *Standard:* one sensitivity slider over the proposal (less sensitive ↔ more sensitive), *Expert:* every threshold | the proposal |
| 8 | Trigger | Which disk keys (all dm-crypt devices, also ones opened later), page cache measurement (`drop_cache`), power-off routes measured; *Expert:* mode, sync/power-off/retry timings, rescan | all, protect, measured |
| 9 | Physical access, hardening | One screen per item with effect and cost: suspend block + lid, power button = trigger, Ctrl-Alt-Del = trigger, SysRq, init_on_free (reboot), watchdog, IOMMU/Thunderbolt findings (information) | everything recommended on |
| 10 | Policies | Hotplug trigger (cost: any USB device powers off), red mode (cost: no boot without the dongle), switch loop (if wired), presence hint (the device belongs to a person present) | off / off / detected |
| 11 | Dry run | Enables the service in dry run; explains what to do now (use the machine normally, carry it, close the lid); the Overview shows every would-be trigger with its reason and value | recommended (not enforced): at least 5 minutes of normal use without a false trigger |
| 12 | Protect for real | Summary of the active protection and what now powers the machine off; the coordinated power-off is `panicorctl poweroff` / `reboot`; typed `yes` | after a clean dry run |

## 5. Standard and Expert

| Area | Standard | Expert, in addition |
|---|---|---|
| Identity | create, move `ca.key` offline | CA role, no-CA pinning, names, CA rotation |
| Dongle | enrol, reconfirm, firmware update, picture of the USB path | prepare (lock-down), signing keys, bootloader update, raw device state (counters, epochs), eFuse key burn details |
| Link | — | `timeout_ms`, `handshake_timeout_ms`, `challenge_interval_ms`, `challenge_timeout_ms`, `max_lag_ms`, `topology` |
| Detection | tuning, sensitivity, switch loop | every threshold, `debounce_samples`, `baseline_samples`, rates, `sensor_timeout_ms`, magnetic range, `frozen_ms` |
| Trigger | which disks, page cache measurement | `mode`, `sync_ms`, `power_off_ms`, `retry_ms`, `rescan_ms`, `drop_cache` |
| System | dry run/protect, suspend block, lid, watchdog on/off, red mode, hotplug | watchdog device and timeout, `shutdown_cap_s`, `mlock`, paths (`state_dir`, `record_dir`, `device`) |
| Maintenance | service start/stop, coordinated reboot/power-off, event history, move to another machine, remove | test kit, reference pages (SysRq bits, what stays in RAM), raw configuration view |

Expert-only values keep their defaults in Standard; a value changed in Expert mode is still
shown in Standard as "changed (expert)" so nothing is hidden silently.

## 6. The dashboard (after the setup)

Sections, left to right; *Overview* first.

| Section | Content |
|---|---|
| Overview | Arm or Disarm, the state (ARMED / ARMED (dry run) / DISARMED), the dongle, last arming, what needs attention (red/yellow items with the step that fixes them), the last events |
| Device | Dongle state, firmware version, USB path picture, link timing; enrol, reconfirm, firmware update; *Expert:* prepare, bootloader update, signing keys |
| Detection | Live graph, tuning, sensitivity, all thresholds (Expert) |
| Trigger | Disks covered, timings, page cache and power-off measurements |
| Physical access | Power button, Ctrl-Alt-Del, suspend, lid, hotplug, switch loop |
| Hardening | Kernel and firmware findings, watchdog, SysRq, init_on_free, MOR, IOMMU, Thunderbolt |
| Service | Start/stop/restart, enable at boot, coordinated reboot/power-off, red mode, dry run ↔ protect |
| Events | History of triggers (also dry run), refusals, reconfirms, updates; from the journal and the device record |
| Maintenance | Move to another machine (replaced `make-kit.sh`), retire a dongle, remove panicor (what stays, what goes), backup of identity and records |
| Reference | SysRq bits, what stays in RAM, the threat model per setting |

**Every setting** is shown the same way:

```
  Lid closes while armed                       [respects the suspend block]   recommended ✓
  ─────────────────────────────────────────────────────────────────────────────────────────
  Effect      Closing the lid does not suspend the machine while panicor is armed.
  Protects    A sleeping machine keeps the disk keys in RAM (cold-boot, DMA).
  Costs       The lid closes, the machine keeps running (battery).
  Why here    Laptop detected (chassis type 10).
  Default     respects the block      Applies   at once (logind reload), no disarm
  [Enter] change   [d] default   [?] more
```

Fields: effect, protects against, costs, why recommended here, default, current value, when
it applies (at once / panicord restart / reboot), irreversible yes/no, level. Validation is
the daemon's own `Config::parse`; the file keeps comments and unknown keys; every write keeps
the previous file as `panicor.toml.bak`.

## 7. Commands

Kept, because something other than a person at a terminal needs them:

| Command | Why it must be a command |
|---|---|
| `panicorctl` | the application |
| `panicorctl reboot` / `poweroff` | the only coordinated shutdown while armed: used over SSH and by scripts |
| `panicorctl status [--json]` | read-only state for monitoring and scripts, works without root |
| `panicorctl setup --answers FILE` | unattended setup (test kits, VM tests, fleets): the wizard's answers as TOML, the same steps and checks, no prompts; irreversible steps only with an explicit `confirm_irreversible = true` in the file |
| `panicord` | the daemon, started by systemd (`--config`, `--dry-run`, `--telemetry` stay as development options) |
| `panicorctl ctrl-alt-del`, `shutdown-hook`, `sleep-hook` | called by systemd; not listed in the help |

Removed as commands, now steps in `panicorctl`:

| Today | Becomes |
|---|---|
| `panicor-provision init` | wizard *Identity* |
| `panicor-provision enroll`, `reconfirm`, `state`, `info` | *Device* |
| `panicor-provision update`, `update-bootloader`, `prepare`, `signing-key` | *Device* (update: Standard; the rest: Expert) |
| `panicorctl tune` | *Detection* |
| `panicord --check` | *Overview* / wizard step 1 (stays as a daemon option for systemd's `ExecStartPre` if wanted) |
| copying `panicor.toml.example` | wizard *Configuration* (defaults) |
| `host/hwtest/make-kit.sh`, `install-kit.sh` | *Maintenance → Move to another machine* (kit export / import) |

The `panicor-provision` binary leaves the package; its code is a library `panicorctl` runs in-process.
The binary stays in the repository as a developer and test tool (the firmware interop test,
`firmware/tools/secure.sh` for development boards).

## 8. Rules

- **Irreversible** (eFuse burn, lock-down, bootloader update, retiring a dongle): explained
  before, typed `yes`, never part of a default path in Standard.
- **Security is never lowered silently.** Every change that weakens protection (dry run on,
  a check off, a threshold less sensitive than the tuning proposed, hotplug off on a machine
  with free ports, `topology = off`) is marked as such and needs a confirmation.
- **Changes while armed:** shown with their consequence (restart = short disarm); the coordinated
  path is used where a reboot is needed.
- **No secret leaves the machine** except on an explicit export (kit, backup) with a warning
  about what it contains.
- **Everything the application does is logged** (journal, `panicorctl` identifier).

## 9. Implementation phases

1. Defaults and standard locations (config defaults, single-record lookup, `/dev/panicor`
   fallback detection); `panicor-provision` code becomes a library.
2. The setting model (effect, protects, costs, recommendation rule, level, applies-when) for
   every key; the dashboard renders it; level switch.
3. The wizard over the existing steps; machine profile detection; resume logic.
4. Device operations moved in (enrol, reconfirm, update; Expert: prepare, bootloader, keys).
5. Events section, Maintenance (kit export/import replaces the hwtest scripts, removal).
6. `setup --answers`; VM tests and the test kit switch to it.
7. Docs: README *First use* becomes "run `panicorctl`".

Tests: the UI model is tested without a terminal (as today's `ui.rs` tests): wizard order,
resume after each step, defaults written, Standard hides Expert values, weakening changes need
the confirmation; `setup --answers` in the simulated-device tests and both VMs.

## 10. Decisions (2026-11-30)

1. The application keeps the name `panicorctl`.
2. `panicorctl setup --answers FILE` is the one command for automation.
3. The dry run before *Protect for real* is recommended, not enforced: at least 5 minutes.
4. *Maintenance → Remove* keeps the identity and the device records (as the package removal
   does today); the screen says where they are.
