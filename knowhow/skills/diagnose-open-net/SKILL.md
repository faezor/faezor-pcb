---
name: diagnose-open-net
description: Find out why a net (or a group of nets) stays unrouted or unconnected after a routing run (pcbr) or in KiCad's DRC, and turn that into a fix upstream (spec, routing order, placement) instead of a parameter tweak or a hand edit. Use when a routing run leaves open nets, DRC reports unconnected items, or a pair misses its skew.
---

# Diagnose an open net

Rule: find **what walls the net in** before changing anything. Tuning router parameters until a net happens to
connect does not survive the next placement change; hand-routing is not allowed at all.

1. **Which nets, where.** `drc(board, file=<tag>)` -> `open_nets` (net -> unconnected items) and
   `first_unconnected` (the two items that should meet, with positions). CLI:
   `python3 tools/drc_summary.py boards/<b>/run/state/drc_<tag>.json --show unconnected`.
   Read `route_progress(board, tag)` for `PCBR_DONE`, conflicts and nets with no path.
   Use `PCBR_WHY=1` and `tools/pcbr_why.py` for a detailed report.
2. **The net itself.** `net_info(board, net, file=<tag>)`: pads (part, pin, position, layers), track length per
   layer, vias, plane layers. Is it a plane net (`planes:` in routes.yaml - then it is a missing stitch), a pair
   member, a fan-out net, an ordinary net?
3. **Look at it.** `render_board(board, file=<tag>, x0, y0, x1, y1, highlight_nets=[net], px=1600)` around the
   unconnected items (a box of a few mm); then per layer (`layers=['F.Cu']`, ...) and the same box on
   `file='prerouting'` to see what was there before routing.
4. **Name the wall.** Typical ones on board-a:
   - a via or another net's fan-out right in front of the pad's escape (fix: `fanout:` order, `keep`, or the build's
     stitching vias);
   - a part or keep-out on top of the pins (fix: placement in `run/build_pcb.py`);
   - pairs routed first fence the net in (fix: `early_nets` / `early_neighbours` so it routes with the pairs);
   - a plane island without a via into its plane (fix: the stitch pass; pcbr: `PCBR_DEBUG_ISLANDS=<net>`);
   - a grid too coarse for the pad pitch. Check the resolution in the spec.
5. **Fix upstream, verify quickly.** Change `run/routes.yaml` or `run/build_pcb.py` (rebuild the prerouting board
   if placement changed), then a full run (`route_board`; small boards take a minute or two).
   Write down what walled it in and the fix in the board's `ROUTING_HANDOFF.md` - the next board needs it.

Skew misses: `length_check(board)` (after promotion), the flow's `PAIR_FAIL` lines, or the `skew:` / `channel` lines in
`route_progress`; a channel that cannot meet its skew usually lacks room for length bumps on its route - look at it the
same way. A pair member open after the main pass is routed again with its partner in the stitch passes
(`pcbr_<tag>s2.log`: `channel ...`); a `PAIR_FAIL ..., open: <net>` means that found no way either - diagnose the pair.
