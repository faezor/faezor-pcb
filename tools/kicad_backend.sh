#!/bin/bash
# Which KiCad a board's KiCad steps use (bin/kicad, bin/check, tools/release.sh):
#   tools/kicad_backend.sh <board dir>     -> "ws"    tools/ws.sh: this machine's KiCad, or the configured remote
#                                          -> "image" the Docker image pcb-agent-kicad (KiCad 10.0.6; only on request)
# KiCad 10 everywhere (2026-10-09): ws unless PCB_KICAD=image asks for the image (the web site's job image is built on
# it).
B="$1"
if [ -n "$PCB_KICAD" ]; then echo "$PCB_KICAD"; exit 0; fi
echo ws
