# Router: engine, KPIs, and the neural-network experiment

> Historical benchmark notes. Use [pcbr](pcbr.md) for all routing.

## Engine (`router-rs/`, `pcbroute`)

`tools/router.py` rasterises the board at 0.05 mm into per-layer net-label grids
(copper inflated by half a cell, pad targets exact) and hands them to the Rust
binary, which:

1. builds per-net obstacle masks with an exact Euclidean distance transform
   (clearance + half width + raster margin), with **neck-down**: within 1 mm of the
   net's own pads the narrower `neck_width` applies, so fine-pitch pads (0.5 mm LGA)
   are reachable;
2. runs `trials` independent **PathFinder negotiations** in parallel (one thread each, admitted by memory -
   `src/mem.rs`; extra trials on free cores):
   random net order and jittered via / bend costs per trial; A* over
   (layer, cell, incoming direction) with bend costs (45° cheap, 90° dear, acute
   forbidden), via costs, present-congestion and history penalties;
3. pulls every converged result tight to the fewest octilinear segments that stay
   clear, scores it (length + via and bend penalties), keeps the best.

`bin/kicad <board> python3 /workspace/wb/router.py --all --exclude GND` routes a
whole board; `routes.yaml` entries route or replay selected nets.

## KPIs

Two harnesses, both append to `bench/` so every change is judged by numbers:

| harness | what | command |
|---|---|---|
| real boards | strip copper from a copy of each board, re-route with each engine, measure on the board with KiCad DRC | `tools/route_bench.py [--engines rs freerouting] [--tag NAME]` → `bench/latest.md` |
| engine | 24 fixed synthetic boards (22 mm, 25–45 parts), core engine only, seconds per change | `tools/nn/evalset.py cache/nn/kpi24 --params '{...}' --tag NAME` → `bench/engine.jsonl` |

KPIs: completion (routed connections / required), DRC violations, total length,
vias, bends, detour (length / octilinear MST of the pads), bends per 10 mm,
acute joints, runtime.

### Current standing (2026-09-23)

| case | engine | completion | DRC | length mm | vias | bends | runtime |
|---|---|---|---|---|---|---|---|
| board-f: MISO/CS/SCLK crossing | Freerouting | **33 %** | 0 | – | – | – | 85 s |
| | pcbroute | 100 % | 0 | 74.9 | 8 | 12 | 18 s |
| board-f whole board | Freerouting | 100 % | 0 | 188.7 | 13 | 54 | 17 s |
| | pcbroute | 100 % | 0 | **142.4** | 12 | **17** | 19 s |
| board-e whole board | Freerouting | 100 % | 0 | 229.9 | 11 | 51 | 12 s |
| | pcbroute | 100 % | 0 | **175.5** | 15 | **15** | 20 s |
| radar node whole board | Freerouting | 99.1 % | 0 | 784.4 | 47 | 298 | 41 s |
| | pcbroute | **100 %** | 0 | **526.6** | 62 | **102** | 104 s |

pcbroute: 25–33 % shorter, 60–70 % fewer bends, full completion everywhere;
it uses more vias on the radar board and is slower there.

### Engine changes, measured on the synthetic KPI set

| change | solved | score | s/board |
|---|---|---|---|
| baseline | 100 % | 165.9 | 12.2 |
| stale heap entries skipped (were re-expanded: −32 % expansions) | 100 % | 165.9 | 11.8 |
| bucket queue instead of binary heap (bounded ring + overflow heap) | 100 % | 166.5 | **6.0** |
| A* heuristic weight 1.2 / 1.5 / 2.0 | 100 % | 170.9 / 183.4 / 201.2 | 3.9 / 4.1 / 5.6 → rejected, quality first |
| 36 trials instead of 4 | 100 % | 164.3 (−1.3 %) | 24.9 |

The first bucket-queue version was OOM-killed on one board: PathFinder's present-cost
factor grows 1.5× per round, so the queue index exploded. Found because the KPI
`solved` dropped to 0.958.

## Does a neural network help? (no, not today)

The one place a network could plausibly help this router is a **congestion
prior**: predict where negotiation will fight and seed the history map with it,
so nets avoid those regions from the first round (fewer rip-up iterations,
possibly better results). Before training anything, the upper bound was measured
with an **oracle**: each board seeded with its *actual* final history map from a
previous run.

| prior | solved | score | mean iterations | s/board |
|---|---|---|---|---|
| none | 100 % | 166.5 | 8.2 | 6.0 |
| oracle × 0.25 | 100 % | 166.2 | 9.0 | 6.5 |
| oracle × 1.0 | 100 % | 166.2 | 7.9 | 6.5 |

A *perfect* congestion prediction changes nothing measurable, so no learned one
can. The other candidate, predicting a good net order / cost setting instead of
random trials, is bounded by the trial spread: the average trial is only 1.5 %
worse than the best of 4, and 36 trials gain 1.3 %. A predictor could at best
save a few seconds of trials.

Conclusion: no network, no C++/Rust inference kernel for now. If a future KPI
shows headroom a learned model could capture (e.g. placement quality,
whole-board congestion on much denser boards), the plan is the nxguide
`terrain_mlp` approach: fixed-size arrays, compile-time layer widths, fixed
summation order, same code for training and inference, auto-vectorised loops,
here in Rust next to the search. The experiment is re-runnable:

```
python3 tools/nn/synth.py cache/nn/kpi24 --n 24 --seed 101 --size 22 --parts 25 45
python3 tools/nn/evalset.py cache/nn/kpi24 --tag base              # writes hist.f32 per board
cp -r cache/nn/work/base cache/nn/oracle
python3 tools/nn/evalset.py cache/nn/kpi24 --prior-dir cache/nn/oracle --params '{"hist0_scale": 1.0}'
```

(`.venv/` holds CPU PyTorch for when a model is actually worth training.)

## Next KPI-driven work

- radar: 62 vs 47 vias and 104 s. Via cost / layer-assignment sweep on `radar-full`.
- power nets: route at their netclass widths (`widths:` in routes.yaml) and add a
  KPI for current capacity.
- a "hugging" KPI (parallel run length at minimum clearance) for visual quality.
