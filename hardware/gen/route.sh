#!/usr/bin/env bash
# Autoroute hardware/panicor.dsn with Freerouting and import the result into the board.
#
#   FREEROUTING_JAR=/path/to/freerouting.jar hardware/gen/route.sh
#
# Freerouting (https://github.com/freerouting/freerouting) is a third-party Java program;
# review its result in KiCad before fabrication. Alternative: route interactively in KiCad
# (pcbnew, "X" = route track) starting from the generated placement.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
hw="$(cd "$here/.." && pwd)"
jar="${FREEROUTING_JAR:-$HOME/.local/share/freerouting/freerouting.jar}"
[ -f "$jar" ] || { echo "Freerouting jar not found: $jar"; exit 2; }

python3 "$here/gen_pcb.py"                      # fresh placement + panicor.dsn
java -jar "$jar" -de "$hw/panicor.dsn" -dr "$hw/panicor.rules" -do "$hw/panicor.ses" -mp 100 --gui.enabled=false
python3 "$here/gen_pcb.py" --ses "$hw/panicor.ses"
echo "routed board written; run hardware/gen/fab.sh next"
