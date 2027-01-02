# Development

Building and testing panicor. The project's working rules are in [AGENTS.md](../AGENTS.md), the
parts and the repository layout in [architecture.md](architecture.md).

> **Never test the real trigger on your development machine.** It powers off without syncing. The
> automated tests use a simulated dongle and dry runs; for the real trigger use the
> [VM tests](#vm-tests) or a [test machine](test-machine.md).

## Host

Needs Rust 1.88 or newer (required by locked dependencies) and a C compiler.

```
cd host
cargo build --release
cargo test --release
```

Keep the path of the checkout short (up to about 60 characters): the tests create Unix sockets
below `host/target/tmp`, and Linux limits a socket path to 107 characters.

## Packages

```
host/dist.sh          # both packages, in host/dist/
```

This builds the release binaries, then `panicor_VERSION-1_amd64.deb` (Debian 13 or newer) and
`panicor-VERSION-1-x86_64.pkg.tar.zst` (Arch). Each can be built alone with
`host/pkg/build-deb.sh` (needs `ar` and `tar`, no `dpkg`) or `host/pkg/build-arch.sh` (needs
`makepkg`). Both contain the file tree of `host/pkg/stage.sh`, which
[usage.md](usage.md#what-the-package-installs) describes.

## Firmware

The firmware is built with exactly one ESP-IDF state: the `release/v6.1` commit in
`firmware/idf-version`, expected at `~/esp/esp-idf-v6.1`. A build with another ESP-IDF stops.

```
git clone -b release/v6.1 https://github.com/espressif/esp-idf.git ~/esp/esp-idf-v6.1
cd ~/esp/esp-idf-v6.1
git checkout 1c8a2feb                 # the commit after "-g" in firmware/idf-version
git submodule update --init --recursive
./install.sh esp32c5
. ./export.sh                         # in every new shell
```

### Development board

[sensor-wiring.md](sensor-wiring.md#devkit-setup-esp32-c5) has the wiring and the build command
for a development board with the **software key**, which burns nothing into the chip. Wire the
board completely before the first start, including the wire between IO4 and IO5: without it the
firmware records tampering and refuses every session.

Then flash it (the port can differ):
```
cd firmware
idf.py -B build-devkit -p /dev/ttyACM0 flash
```
Such a board needs a host without a release CA: [usage.md](usage.md#development-boards).

### Default build

```
cd firmware
idf.py -B build -D SDKCONFIG=build/sdkconfig build
```
This is the development configuration for the PCB, with the device key in eFuse. Enrolling a
dongle with this firmware burns the key, **which cannot be undone**
([what that means](hardening.md#development-configuration-default)).

### Secure Boot builds

```
firmware/tools/secure.sh build dev|release
```
Settings, the other commands and the release procedure:
[hardening.md](hardening.md#secure-configurations-and-firmwaretoolssecuresh).

### Unit tests

The protocol, detection and sensor code is tested on the host, with the address and
undefined-behaviour sanitizers. No ESP-IDF is needed:
```
make -C firmware/components/panicor_core/test
```

## Interop test

Runs the firmware's link, TLS and provisioning code, built for ESP-IDF's linux target, against the
real host tools over a pseudo-terminal. Run it after changes to the protocol or to TLS.

```
(cd host && cargo build --release --bins --examples)
cd firmware/test/linux-device
idf.py --preview -B build-idf6 build
./run-interop.sh
```
The script looks for the build in `build-idf6`; `PANICOR_DEVICE_ELF` names another one.

## VM tests

`host/vmtest/vmtest.sh debian|arch` installs the package in a virtual machine (QEMU) with an
encrypted disk, attaches the linux build of the dongle and tests arming, the watchdog and the
daemon's death. Further modes, such as `--real` for the real trigger and `--coord` for coordinated
shutdowns, are listed at the top of the script. Copy `host/vmtest/vm.env.example` to `vm.env` and
fill it in first; the interop build above is needed too.

The `*-exp.sh` scripts next to it produced the measurements in
[hardening.md](hardening.md#what-stays-in-ram-after-a-reboot-a-power-off-and-the-trigger-planmd-c19).

## Real hardware

- [hardware-tests.md](hardware-tests.md): test plan and results for the dongle
- [test-machine.md](test-machine.md): the real trigger on a spare machine

## Changing the protocol or the board

- **Protocol:** change [protocol.md](protocol.md), `docs/test-vectors/gen.py`, both codecs
  (`host/crates/panicor-proto`, `firmware/components/panicor_core`) and the simulator
  (`host/crates/panicor-sim`) together. The [update mode](protocol.md#update-mode-planmd-c29-c30b6--frozen-since-firmware-10)
  is frozen.
- **Board:** the KiCad files are generated. Edit `hardware/gen/` and regenerate
  ([hardware/README.md](../hardware/README.md#build-the-board-files)); `firmware/main/board.h` must
  match `hardware/gen/design.py`.
