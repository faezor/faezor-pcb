---
name: route-board
description: Route a placed pcb-workbench board with pcbr (the whole-board router) to 0 open nets and 0 DRC violations with pair skew and impedance widths in limits - full runs as background jobs, diagnosis of what stays open, promotion of a clean run. Use when asked to route a board, re-route after a placement change, or check a routing run.
---

# Route a board with pcbr

Read docs/pcbr.md or read_doc('pcbr') for the routing settings and diagnostics.
Input: `boards/<b>/run/state/board_prerouting.kicad_pcb` (placed, planes filled) and `boards/<b>/run/routes.yaml`.
`planes` lists only nets with a plane layer of their own that is not in `layers` (4+ layers); on 2 layers GND is never
a plane: `planes: []`, `yield_nets: [GND]`, GND poured on both layers (`examples/usb-uart/run/routes.yaml`). A plane
net whose zones lie only on routing layers fails the spec step (`SPEC_FAIL PLANE_ON_ROUTING_LAYER <net>`, the job
ends before routing): fix routes.yaml as that line says and start the run again.
One heavy job at a time (the job runner refuses a second); stop a job with `cancel_job` / `tools/jobs.py cancel <id>`,
never by process name.

## 1. Full run

Call `route_board(board, tag='t1')` or run `tools/ws.sh run boards/<b> 'bash "$R/tools/pcbr_flow.sh" t1'`.
Follow with `job_status(job, wait_s=120)` and `route_progress(board, 't1')`.
Check pair skew, negotiation conflicts and the final `PCBR_DONE` line.
The log is `run/state/pcbr_<tag>.log`. Look at the input with
`render_board(board, file='prerouting', x0.., highlight_nets=[...])`.
The flow ends with `PCBR_FLOW_OK t1` and KiCad's DRC: `drc(board, file='t1')` (open nets by name, violations),
`length_check` after promotion, `render_board(board, file='t1')`. A board with `diffpairs` gets `PAIRS_OK` or
`PAIR_FAIL <channel> ... skew ..` / `PAIRS_FAIL` just before it: a failing channel is not a clean run (a pair member
the main pass left open is routed again as a pair by the stitch passes; if that fails it stays open or over its skew).

After a small change (a part moved, a net added) re-route only what changed: `route_board(board, 't2',
eco_from='project/board.kicad_pcb', eco_nets=[...])` - every net the change does not touch keeps its copper.
A board routed for the first time from a committed placement: `python3 tools/pcbr_regress.py <b> --router pcbr
--tag t1` routes it with its tracks taken off and compares KiCad's DRC with the committed board's; settings the board's
routes.yaml does not give are derived from the board (`SPEC_OK` prints them).

## 2. When something stays open

Use the `diagnose-open-net` skill and `tools/pcbr_why.py` on a log recorded with `PCBR_WHY=1`.
Adjust routing constraints or placement, rebuild the input if needed, and run again.
Never edit the routed board by hand.

## 3. Promote a clean run

Clean = `drc(board, file=tag)`: 0 violations, 0 unconnected. Then `promote_run(board, tag)` (copies the run into
`project/`, sets the 3D models), `length_check(board)` (every channel `ok`), `check_board(board)` -> `CHECK_OK`.
Commit and push; record the run (tag, router, numbers, what changed) in the board's `ROUTING_HANDOFF.md` /
`DEVELOPMENT.md`. Report in plain words: nets routed, DRC, skew, where it ran, what is still open and why.
