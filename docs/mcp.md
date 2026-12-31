# The MCP server

faezor's MCP endpoint is `http://127.0.0.1:8470/mcp` (Streamable HTTP; JSON answers, no sessions, no
sign-in). Besides the tools it serves the design guide as **resources** (`faezor://knowhow/rules`, `AGENT_GUIDE`,
`placement`, `pcbr`, `schematic`, `part-spec-format`, `release`, `router`; also through the tool `read_doc`) and
the playbooks as **prompts** (`new-board`, `route-board`, `diagnose-open-net`, `release-board`).

Every tool that takes `board` works on one project (its id from `list_projects`). Jobs started by `place_board`, `route_board`, `check_board`, `release_board`, `run_in_workspace` and
`jlc_3d_models` are followed by the server: when a job that changes the board ends, the board is saved as a new version.

Questions to you come from your agent itself, in your conversation; the server has no tools for them.

This list is the server's own `tools/list` (descriptions shortened to their first sentence).

## Projects and versions

| Tool | What it does |
|---|---|
| `list_projects` | The projects on this installation: id (the board folder boards/<id>), title, design stage, versions. |
| `create_project` | A new project: an empty board folder boards/<id> with README.md (the request) and project.json (the title), and its first version. |
| `project_status` | One project at a glance: its stage, its outputs (renders, order files, checks), its versions, and its jobs. |
| `save_version` | Save the board's files as a new version, with a one-line message of what changed. |
| `list_versions` | The board's versions, oldest first: number, time, message, DRC and gate numbers. |
| `restore_version` | Make the board's files those of an earlier version again, saved as a new version (nothing is lost). |

## Shell and files (in the workbench)

| Tool | What it does |
|---|---|
| `bash` | Run a bash command in the workbench (/opt/pcbw: tools/, bin/, specs/, knowhow/; the project's board is boards/<board>). |
| `read_file` | Read a text file with line numbers. |
| `write_file` | Create or overwrite a file in the project's board folder (boards/<board>/...) or /tmp; parent folders are created. |
| `edit_file` | Replace text in a file of the project's board folder: old_string must occur exactly once unless replace_all is true. |
| `glob` | List files matching a glob pattern (** for any depth), newest first, at most 500. |
| `grep` | Search file contents with a regular expression (grep -E); returns file:line:text, at most 300 lines. |
| `view_image` | Look at an image file (png, jpg, webp, gif; at most 5 MB), e.g. |

## The board (the workbench's tools)

| Tool | What it does |
|---|---|
| `list_boards` | Every board in the workbench: KiCad version, size of the design, last gate result, docs present. |
| `board_summary` | One board at a glance: size, layers, parts, nets, copper; the last gate result (bin/check) step by step; which     order/share outputs are older than the board file (stale - tools/release.sh regenerates them); the README's status. |
| `find_parts` | Parts whose reference, value or footprint matches a glob ('U*', 'C1?', '*QFN*', '100n'): position (mm), rotation,     side, and the net on every pad. |
| `list_nets` | Nets matching a glob, with their pad count and routed track length (mm). |
| `net_info` | One net: its pads (part, pin, position, layers), track length per layer, vias, plane layers. |
| `render_board` | A picture of the board's copper (no KiCad needed): the whole board with 1.5 mm around it, or the box x0,y0-x1,y1     in mm (KiCad's frame, y down; board_summary gives the bbox). |
| `render_3d` | KiCad's 3D render of the board with its parts' models: view 'iso', 'top' or 'bottom' (needs KiCad; ~10-30 s). |
| `drc` | KiCad's design-rule check: violations by type and severity, unconnected items, the open nets (net -> how many     unconnected items), and the first `limit` violations / unconnected items with positions (mm). |
| `length_check` | Lengths, pair skew and impedance widths of the board (the gate's lencheck step; needs KiCad, ~10 s): every     differential channel's P/N lengths and skew against its class limit (run/routes.yaml), every pair's length that does not run beside its mate or runs on a layer its class does not list (class keys `max_uncoupled`, `max_off_layer`), every pair's usual centre distance where it runs side by side against its class's width + gap (class key `gap_tol`), tracks of a pair whose width     is not the class width (= wrong impedance), and length matching against a reference (DDR against the reference design's copper). |
| `gate_status` | The last result of the pre-order gate (bin/check) for a board, step by step, and how old it is. |
| `read_doc` | A workbench document: rules (how to design a board here, step by step - where the checkout has it),     AGENT_GUIDE (workflow + lessons), pcbr (the router: build, run, flow, diagnosis     switches), release (order files), router (alias for pcbr),     placement, schematic, part-spec-format, README; or a board's: 'board:<board>/<FILE>' e.g. |
| `route_board` | Route a placed board as a job: tools/pcbr_flow.sh (export, spec, route, apply, refill, KiCad's DRC and clean-up) with pcbr, the workbench's router (read_doc('pcbr')). |
| `route_progress` | The router's own log of run <tag> (pcbr): pairs and skew, fan-outs, negotiation rounds, the result. |
| `place_board` | Place the board's parts automatically and route each placement, as a job (tools/autoplace.py,     read_doc('placement')): derives the placement rules, anneals one placement per seed with pcbplace, ranks the     placements by a quick pcbr route (quick: how many of the best then get the whole routing flow, plus the     current placement), and reports run/out/autoplace.md with pictures of the winner. |
| `search_parts` | JLC / LCSC parts (tools/parts.py, no API key): query = a keyword or MPN searched in JLC's library, or codes =     LCSC C-numbers looked up in both stock pools (JLC's assembly pool: what a PCBA order uses; LCSC's warehouse),     with price breaks, package and datasheet URL. |
| `fetch_datasheet` | A part's datasheet (tools/fetch_datasheet.py): by LCSC C-number or MPN (resolved through JLC's search), or from     url (a vendor's direct PDF link). |
| `check_board` | The pre-order gate (bin/check: voltage-domain ERC, netlist audit, DRC, lengths/skew, power loops, placement rules, JLC's spacing between parts,     JLC placement emulation, JLC stock, part values against the ordered parts) as a job; ends with CHECK_OK or CHECK_FAIL. |
| `jlc_3d_models` | JLC's own 3D models (EasyEDA's, as JLC's assembly preview shows them) for parts that have no model, as a job     (tools/jlc3d.py; ~5-10 s per part): downloads the model by LCSC code, places it on the board's footprint by     matching JLC's footprint to it pad by pad, checks it with model_fit (FIT_FAIL is refused), copies it into the     board (project/3d/jlc_<code>.step), writes `ref <REF>:` lines to run/models3d.yaml and sets it on the board. |
| `release_board` | Regenerate every order output (BOM, pick & place, Gerbers + drill, schematic PDF, renders, 3D model) and run the gate (tools/release.sh, read_doc('release')) as a job. |
| `run_in_workspace` | Run a shell command as a job in the board's KiCad workspace (tools/ws.sh: $PCB_WS = the board's project/run/     tools/specs, $KPY = KiCad's python, $KCLI = kicad-cli, $R = the checkout) - e.g. |
| `job_status` | A job's state (running / done / failed / cancelled / lost), exit code, runtime, the important lines (OK/FAIL     markers, results) and the last lines. |
| `job_log` | The last `lines` lines of a job's output, optionally only those matching the regex `grep`. |
| `list_jobs` | Recent jobs with their state. |
| `cancel_job` | Stop a running job and everything it started (also on a remote machine). |
| `promote_run` | Make routing run <tag> the board: copies run/state/routed_<tag>.kicad_pcb/.kicad_pro to project/ and sets the     3D models (tools/models3d.py apply: the workbench's stand-ins + run/models3d.yaml). |
