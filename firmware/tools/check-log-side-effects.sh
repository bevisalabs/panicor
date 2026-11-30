#!/usr/bin/env bash
# Fails if a logging macro's arguments call something with an effect. Below the configured log
# level ESP_LOGx is compiled out together with its arguments: a release build (warnings only)
# would silently skip the call (2026-11-30: the boot counter, HISTORY.md).
set -euo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
pattern='ESP_(LOG|EARLY_LOG|DRAM_LOG)[EWIDV]\(.*\b(store_[a-z_]*(inc|set|reset|erase)[a-z_]*|ks_(generate|adopt)[a-z_]*|esp_efuse_(write|set)[a-z_]*|nvs_(set|commit|erase)[a-z_]*|update_(begin|write|finish|reboot|session_ok)[a-z_]*|psa_(generate|import|destroy|sign)[a-z_]*|esp_ota_(write|end|set)[a-z_]*)\('
if grep -rnE "$pattern" "$here/main" "$here/components" "$here/test/linux-device/main" --include=*.c; then
    echo "side effect inside a log macro (above): move the call out of the ESP_LOG arguments" >&2
    exit 1
fi
echo "log macros: no side effects"
