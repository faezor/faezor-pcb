#!/bin/bash
# run/field_check.sh <board.kicad_pcb>: bin/check's step "supply paths by the board's field solve" (erc.yaml field_check).
# The solver is not part of this example. run/field_check.json is its result: drop, narrowest place and heat of every
# supply path, solved on the board file with the sha256 in it. This script only passes that very file; a changed board
# fails here until its paths are solved again.
set -euo pipefail
B="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
python3 - "$1" "$B/run/field_check.json" "$B/run/out/field_check.json" <<'PY'
import hashlib, json, os, shutil, sys
board, result, out = sys.argv[1:]
r = json.load(open(result))
have = hashlib.sha256(open(board, "rb").read()).hexdigest()
if have != r["board_sha256"]:
    if os.path.exists(out):
        os.remove(out)
    sys.exit("FIELD_CHECK_FAIL: run/field_check.json was solved on another board file - solve the supply paths again")
bad = [p["net"] for p in r["paths"] if not p["ok"]]
if bad:
    sys.exit("FIELD_CHECK_FAIL: " + ", ".join(bad))
os.makedirs(os.path.dirname(out), exist_ok=True)
shutil.copyfile(result, out)
print(f"FIELD_CHECK_OK: {len(r['paths'])} supply paths, solved on this board file (run/field_check.json)")
PY
