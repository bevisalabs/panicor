#!/usr/bin/env bash
# Build a binary bundle for Debian and Arch: host/dist/panicor-VERSION-x86_64.tar.gz with
# bin/, systemd/, config/ and install.sh. On the target: tar xf ...; sudo ./install.sh
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
(cd "$here" && cargo build --release --workspace)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$here/Cargo.toml" | head -1)
name="panicor-$version-$(uname -m)"
out="$here/dist/$name"
rm -rf "$out"
mkdir -p "$out/bin" "$out/systemd" "$out/config"
install -m 0755 "$here/target/release/panicord" "$here/target/release/panicor-provision" "$out/bin/"
install -m 0644 "$here/systemd/panicord.service" "$here/systemd/99-panicor.rules" "$out/systemd/"
install -m 0644 "$here/config/panicor.example.toml" "$out/config/"
install -m 0755 "$here/install.sh" "$out/"
tar -C "$here/dist" -czf "$here/dist/$name.tar.gz" "$name"
echo "$here/dist/$name.tar.gz"
