# Vendored PCB-agent tools

Copied on 2026-10-07 from the retired faezor.ai app (`~/kicad/deno-app/agent-tools`, backup in
`~/backups/faezor.ai-2026-10-07`) so the workbench no longer depends on that folder. Used by:

- `graph_to_schematic.py`: `run/state/circuit_graph.json` -> `project/*.kicad_sch` (KiCad 9 boards).
- `easyeda_import.py`: EasyEDA footprints for `tools/cpl_check.py`.

They expect the image layout (`/workspace/project`, `/workspace/run`, `/workspace/tools`): `bin/kicad` mounts this
folder at `/workspace/tools`; the web agent's container links `/workspace` to its single board. `PCB_AGENT_TOOLS`
overrides the folder.
