# Architecture

```
 your agent ──MCP (Streamable HTTP http://127.0.0.1:8470/mcp, or stdio: faezor-mcp)──┐
                                                                                     ▼
  the container (or your Linux machine)
  ├─ server/ (Deno)        the MCP endpoint and each project's version history
  │    ├─ own tools        projects, versions, bash and files in the workbench (src/box.ts)
  │    └─ the workbench's  tools/pcbw_mcp.py over stdio (src/pcbw.ts): board summaries, pictures, DRC, place, route,
  │       MCP tools        the gate, the release, parts, datasheets, jobs
  ├─ tools/, bin/check     Python on KiCad 10's pcbnew: the checks, the placement and routing flows, the outputs
  ├─ pcbr/, placer/    pcbr and pcbplace (Rust)
  ├─ web/src               the server modules shared with faezor.ai (versions, outputs, files)
  ├─ boards/<id>/          one folder per project: a plain KiCad project plus its generators, specs and outputs
  └─ /data                 per project: project.json, repo.git (the versions); caches
```

## A board folder

```
README.md, DEVELOPMENT.md   the requirements, the decisions, how the board came about
project.json                its title and summary
erc.yaml                    rails, levels, connector loads, waivers with reasons
specs/<mpn>.yaml            a part spec per part, each citing its datasheet (page + verbatim quote)
research/                   the datasheets (PDFs; not for sharing - they are the vendors')
gen/build.py                the netlist as code -> run/state/circuit_graph.json -> symbols, footprints, schematic
run/build_pcb.py            the placement, outline, planes
run/routes.yaml             the routing spec (layers, classes, pairs, planes)
run/annotations.yaml        the schematic's blocks and notes
project/                    the KiCad project (generated; never edited by hand)
run/out/                    the outputs: Gerbers, BOM, CPL, schematic PDF, renders, 3D model, check reports
```

Every board file is generated from a script or a spec, so a board can always be rebuilt and every fix is a change to
its source. The agent never edits `.kicad_pcb` / `.kicad_sch` by hand (the workbench's guard refuses it).

## The flow

requirements → parts and datasheets → part specs → netlist (`gen/build.py`) → schematic → placement
(`run/build_pcb.py`, or `place_board`: pcbplace anneals, quick pcbr routes rank) → placement checks → routing
(`route_board`: pcbr, then KiCad's refill, DRC and clean-up) → the gate (`check_board`: voltage domains, power and
thermal budgets, datasheet rules, netlist = schematic = board, DRC, lengths and skew, power loops, placement rules,
JLC's spacing between parts, JLC's pick-and-place emulation, stock, 3D models) → order files (`release_board`).

## Versions

The server keeps each board's history in a git repository next to the board folder (`/data/projects/<id>/repo.git`,
never inside it): a version when a job that changes the board ends, when the agent calls `save_version`, and on a
restore (`restore_version`). `list_versions` lists them with their DRC and gate numbers.

## Security model

One local user. The server listens on 127.0.0.1, answers only to its own host name and refuses cross-origin browser
requests; the agent's shell runs inside the container. Anyone who can reach the server can do anything with it - on a
server it belongs behind a reverse proxy with sign-in ([hosting.md](hosting.md)).
