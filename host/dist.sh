#!/usr/bin/env bash
# Build the install packages (PLAN.md C22): host/dist/panicor_VERSION-1_amd64.deb (Debian 13+)
# and host/dist/panicor-VERSION-1-x86_64.pkg.tar.zst (Arch). Prints both paths.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
bash "$here/pkg/build-deb.sh"
bash "$here/pkg/build-arch.sh"
