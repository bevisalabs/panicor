#!/usr/bin/env bash
# The installed file tree of the panicor package, shared by the Debian and the Arch package
# (PLAN.md C22). Usage: stage.sh DIR  (builds the release binaries first)
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
host="$(cd "$here/.." && pwd)"
root="${1:?usage: stage.sh DIR}"
export PATH="$HOME/.cargo/bin:$PATH"
(cd "$host" && cargo build -q --release --workspace)
# panicor-provision is a developer and test tool (run-interop.sh, secure.sh), not packaged:
# panicorctl runs the provisioning in-process (PLAN.md C38 phase 6)
rm -rf "$root"
d() { install -d -m "$1" "$root/$2"; }
f() { install -D -m "$1" "$2" "$root/$3"; }
f 0755 "$host/target/release/panicord" usr/bin/panicord
f 0755 "$host/target/release/panicorctl" usr/bin/panicorctl
f 0644 "$host/systemd/panicord.service" usr/lib/systemd/system/panicord.service
f 0644 "$host/systemd/panicor-ctrl-alt-del.service" usr/lib/systemd/system/panicor-ctrl-alt-del.service
f 0755 "$host/systemd/panicor-shutdown-hook" usr/lib/systemd/system-shutdown/panicor
f 0644 "$host/systemd/system.conf.d-panicor.conf" usr/lib/systemd/system.conf.d/panicor.conf
f 0644 "$host/systemd/logind.conf.d-panicor.conf" usr/lib/systemd/logind.conf.d/50-panicor.conf
f 0755 "$host/systemd/panicor-sleep-hook" usr/lib/systemd/system-sleep/panicor
f 0644 "$host/systemd/sysctl.d-panicor.conf" usr/lib/sysctl.d/50-panicor.conf
# overrides systemd's ctrl-alt-del.target; deliberately not a conffile: removing the package
# must give Ctrl-Alt-Del back to systemd
f 0644 "$host/systemd/ctrl-alt-del.target" etc/systemd/system/ctrl-alt-del.target
d 0700 etc/panicor
f 0600 "$host/config/panicor.example.toml" etc/panicor/panicor.toml.example
f 0644 "$host/systemd/99-panicor.rules" usr/share/panicor/99-panicor.rules.example
f 0644 "$host/../README.md" usr/share/doc/panicor/README.md
f 0644 "$host/../LICENSE" usr/share/licenses/panicor/LICENSE
f 0644 "$host/pkg/copyright" usr/share/doc/panicor/copyright
# under docs/ as in the repository, so the README's links to them work
f 0644 "$host/../docs/getting-started.md" usr/share/doc/panicor/docs/getting-started.md
f 0644 "$host/../docs/usage.md" usr/share/doc/panicor/docs/usage.md
f 0644 "$host/../docs/hardening.md" usr/share/doc/panicor/docs/hardening.md
