#!/usr/bin/env python3
"""Emulate JLC's assembly preview: place JLC's OWN footprints at our CPL poses and
check that every pad lands on the board's pad with the same number.

  cpl_check.py boards/<board>             (host; runs the KiCad image via bin/kicad)
    -> run/out/cpl_check.png, run/out/cpl_check.json, exit 1 on misplacement

Why: JLC does not use our footprints. It places each LCSC part using its
EasyEDA library footprint (origin + 0-degree orientation of that library) at
the CPL Mid X/Y + Rotation. Our pos/CPL is written against KiCad footprints,
whose anchor and zero orientation can differ (pin headers: anchor at pin 1,
row along Y). This is what made JLC's preview show the headers rotated and
shifted. So: fetch the EasyEDA footprint for every BOM line (cached in
cache/jlcfp/), place it exactly as JLC would, compare pad by pad.

Verdicts per part:
  OK          every JLC pad centre within --tol of the board pad with the same number
  SHIFTED     right orientation, constant offset  -> centroid/anchor problem
  ROTATED     a different rotation fits           -> suggests the ROT_FIX to apply
  PIN1        fits only with pads renumbered/mirrored -> polarity / pin-1 problem
  MISFIT      nothing fits (different package?)
  LANDPATTERN a warning, passes: at the CPL rotation every pad matches by number, centroid within --tol, and JLC's
              pad rows sit symmetrically further out / in with each JLC pad centre still on its board pad (a
              different land pattern, e.g. JLC's SOP-16 vs KiCad's SOIC-16). Needing another rotation for that
              is ROTATED.
  NO_JLC_FP   no EasyEDA footprint; WAIVED: erc.yaml `waive: [{id: "CPL:<ref>", why: ...}]`
The last line is CPL_OK [(N land-pattern warning(s): refs)] or CPL_FAIL: N part(s): VERDICT refs; ...
A bottom row's Rotation is turned back into KiCad's frame first (jlc_rotation: JLC's bottom angle is 180 - KiCad's),
so the rotations in the messages and the "add ... deg in ROT_FIX" turns are KiCad orientations on both sides.
EasyEDA downloads rate-limited with HTTP 403 / 429 are retried after 2, 4, 8, 16 s; a code that still fails is
fetched again next run.
"""
import argparse, csv, itertools, json, math, os, re, subprocess, sys, time

WB = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CACHE = os.path.join(WB, "cache", "jlcfp")
INDEX = os.path.join(WB, "cache", "jlcfp_index.json")


def jlc_rotation(rot, bottom):
    """KiCad orientation (deg) -> the CPL Rotation JLC needs, and back (the map is its own inverse). The top: the same
    angle. The bottom: 180 - angle. JLC's assembly preview of a ten-layer board (2026-12-12) with KiCad's angle in the
    CPL: every bottom part at 0 / 180 deg turned round, every one at 45 / 225 deg across its pads, 90 / 270 deg right;
    with 180 - angle every one sat right (gen_cpl.py writes it, cpl_check reads it back with the same function)."""
    r = float(rot) % 360
    return (180 - r) % 360 if bottom else r


# ---------------------------------------------------------------- host side
def bom_codes(board):
    codes = {}
    for r in csv.DictReader(open(os.path.join(board, "run", "out", "bom_jlc.csv"))):
        code = (r.get("LCSC Part #") or "").strip()
        for ref in r["Designator"].split(","):
            codes[ref.strip()] = code
    return codes


# EasyEDA rate-limits bursts with HTTP 403 (sometimes 429). easyeda2kicad 1.x (in the images: 1.0.1, urllib) logs
# "[ERROR] API request failed: HTTP Error 403: Forbidden" / "HTTP Error 429: Too Many Requests" and exits 1; the image's
# importer passes that on in its JSON report ("tool_stdout"). Older easyeda2kicad (0.x, requests) prints no status:
# such failures are not recognised and not retried.
RATE_LIMITED = re.compile(r"HTTP Error (?:403|429)\b|\b(?:403|429):? (?:Forbidden|Too Many Requests)\b|Too Many Requests")
BACKOFF = (2, 4, 8, 16)  # s before each retry: at most 5 attempts and 30 s of waiting per code


def fetch_retrying(code, attempt, delays=BACKOFF, sleep=time.sleep):
    """attempt(code) -> (footprint name or None, tool output). A rate-limited failure (HTTP 403 / 429) is retried
    after each of `delays` seconds; any other failure is not. -> the last attempt's (footprint or None, output)."""
    for i in range(len(delays) + 1):
        fp, out = attempt(code)
        m = None if fp else RATE_LIMITED.search(out or "")
        if not m or i == len(delays):
            return fp, out
        print(f"  EasyEDA footprint {code}: rate-limited ({m.group(0)}), retry {i + 1}/{len(delays)} in {delays[i]} s",
              file=sys.stderr)
        sleep(delays[i])


def fetch_pip(code):
    """one download with the easyeda2kicad package (no image here, e.g. a Mac or the site's job container; pip install
    easyeda2kicad; same footprints, same names as the image's importer)"""
    # the symbol too: its pin names (A / K) tell an LED's or a diode's pads apart (polarity_remap); without it they are
    # compared by number, and EasyEDA numbers them the other way round than KiCad (a false ROTATED)
    r = subprocess.run([sys.executable, "-m", "easyeda2kicad", "--symbol", "--footprint", "--overwrite", "--lcsc_id", code,
                        "--output",
                        os.path.join(CACHE, "project", "easyeda_libs", "jlcfp")], capture_output=True, text=True)
    m = re.search(r"Footprint name: (\S+)", r.stdout + r.stderr)
    return (m.group(1) if m else None), (r.stderr + r.stdout)


def fetch_docker(code, tools):
    """one download with the image's importer (one code at a time: it overwrites its state file)"""
    r = subprocess.run(
        ["docker", "run", "--rm", "-i", "-u", f"{os.getuid()}:{os.getgid()}", "-e", "HOME=/tmp",
         "-v", f"{CACHE}/project:/workspace/project", "-v", f"{CACHE}/run:/workspace/run",
         "-v", f"{tools}:/workspace/tools:ro", os.environ.get("PCB_KICAD_IMAGE", "pcb-agent-kicad:latest"),
         "python3", "/workspace/tools/easyeda_import.py", code, "--output-dir",
         "/workspace/project/easyeda_libs", "--library", "jlcfp", "--no-3d", "--no-preflight",
         "--write-state"], capture_output=True, text=True)
    st = os.path.join(CACHE, "run", "state", "easyeda_import.json")
    fp = None
    if r.returncode == 0 and os.path.exists(st):
        for p in json.load(open(st)).get("parts", []):
            if p.get("lcsc") == code and p.get("footprint"):
                fp = p["footprint"]["lib_id"].split(":")[-1]
    try:  # the importer prints a JSON report; easyeda2kicad's own output is in it
        out = json.loads(r.stdout).get("tool_stdout") or r.stdout
    except (ValueError, AttributeError):
        out = r.stdout
    return fp, r.stderr + out


def ensure_footprints(codes, index=INDEX, attempt=None, sleep=time.sleep):
    idx = json.load(open(index)) if os.path.exists(index) else {}
    # a code cached as null is a failed download: fetched again
    missing = sorted({c for c in codes.values() if c and not idx.get(c)})
    if not missing:
        return idx
    if attempt is None:
        os.makedirs(os.path.join(CACHE, "project", "easyeda_libs"), exist_ok=True)  # easyeda2kicad needs the parent
        os.makedirs(os.path.join(CACHE, "run", "state"), exist_ok=True)
        tools = os.environ.get("PCB_AGENT_TOOLS", os.path.join(os.path.dirname(os.path.abspath(__file__)), "vendor", "agent_tools"))
        # the image's importer only when the image is the KiCad backend on purpose (PCB_KICAD=image): a docker
        # command alone says nothing (Docker Desktop not running, no image pulled, a container without Docker)
        use_image = os.environ.get("PCB_KICAD") == "image" and os.path.isdir(tools)
        attempt = (lambda code: fetch_docker(code, tools)) if use_image else fetch_pip
    for code in missing:  # one at a time: the importer overwrites its state file
        fp, out = fetch_retrying(code, attempt, sleep=sleep)
        if fp:
            idx[code] = fp  # a failure stays uncached: fetched again next run
        print(f"  EasyEDA footprint {code}: {fp or 'FAILED ' + out.strip()[-200:]}", file=sys.stderr)
    json.dump(idx, open(index, "w"), indent=1)
    return idx


POLAR = {"A": "A", "ANODE": "A", "+": "A", "K": "K", "C": "K", "CATHODE": "K", "-": "K"}
KICAD_STOCK_PINS = {"LED": {"1": "K", "2": "A"}, "D": {"1": "K", "2": "A"}}  # Device:LED / Device:D


def sym_pin_names(sym_file, name):
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import verc
    if not os.path.exists(sym_file):
        return {}
    for n in verc.parse_sexpr(open(sym_file).read())[0]:
        if isinstance(n, list) and n[:2] == ["symbol", name]:
            pins = {}

            def walk(x):
                for c in x:
                    if isinstance(c, list) and c and c[0] == "pin":
                        f = {d[0]: d[1] for d in c if isinstance(d, list) and d and d[0] in ("name", "number")}
                        pins[f.get("number")] = f.get("name")
                    elif isinstance(c, list):
                        walk(c)
            walk(n)
            return pins
    return {}


def polarity_remap(board, codes):
    """For LEDs/diodes: {ref: {easyeda_pad: board_pad}} matched by anode/cathode,
    because EasyEDA and KiCad number these pads differently (KT-0603R: 1=A; Device:LED: 1=K)."""
    import graphlib
    g = graphlib.load(os.path.join(board, "run", "state", "circuit_graph.json"))
    out = {}
    for ref, c in graphlib.components(g).items():
        sym = c.get("lib_id", "").split(":")[-1]
        if sym not in KICAD_STOCK_PINS and not ref.startswith(("LED", "D")):
            continue
        bnames = KICAD_STOCK_PINS.get(sym) or sym_pin_names(
            os.path.join(board, "project", "easyeda_libs", "jlc_parts.kicad_sym"), sym)
        sym_file = os.path.join(CACHE, "project", "easyeda_libs", "jlcfp.kicad_sym")
        enames = sym_pin_names(sym_file, c.get("mpn") or c.get("value"))
        if not enames and codes.get(ref) and os.environ.get("PCB_KICAD") != "image":
            # a footprint cached before the symbols were fetched with it: the symbol now, once
            subprocess.run([sys.executable, "-m", "easyeda2kicad", "--symbol", "--overwrite", "--lcsc_id", codes[ref],
                            "--output", os.path.join(CACHE, "project", "easyeda_libs", "jlcfp")],
                           capture_output=True, text=True)
            enames = sym_pin_names(sym_file, c.get("mpn") or c.get("value"))
        bf = {POLAR.get(str(v).upper()): k for k, v in bnames.items() if POLAR.get(str(v).upper())}
        ef = {k: POLAR.get(str(v).upper()) for k, v in enames.items() if POLAR.get(str(v).upper())}
        m = {ep: bf[f] for ep, f in ef.items() if f in bf}
        if len(m) == 2:
            out[ref] = m
    return out


def board_fps(board):
    """{ref: footprint name} for parts whose board footprint already IS EasyEDA/JLC geometry."""
    import graphlib
    g = graphlib.load(os.path.join(board, "run", "state", "circuit_graph.json"))
    return {r: c["footprint"].split(":")[-1] for r, c in graphlib.components(g).items()
            if c.get("footprint", "").startswith("jlc_parts:")}


def host(a):
    board = os.path.abspath(a.board)
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import parts
    if not parts.online("easyeda.com"):
        f = parts.write_selfcheck(board)
        print(f"CPL_WARN: no network here - JLC's footprints not compared; check yourself: {os.path.relpath(f, board)}")
        return 0
    codes = bom_codes(board)
    idx = ensure_footprints(codes)
    remap = polarity_remap(board, codes)
    # per-board pad-number maps for parts whose EasyEDA numbering differs by convention only
    # (run/cpl_remap.json: {lcsc: {easyeda_pad: board_pad}})
    extra = os.path.join(board, "run", "cpl_remap.json")
    if os.path.exists(extra):
        by_code = json.load(open(extra))
        for ref, code in codes.items():
            if code in by_code:
                remap[ref] = by_code[code]
    json.dump({"codes": codes, "fps": idx, "board_fps": board_fps(board), "remap": remap},
              open(os.path.join(board, "run", "out", "cpl_parts.json"), "w"))
    if os.environ.get("PCB_KICAD") == "ws":  # the inside part runs on the Mac (bin/kicad): its inputs go there first
        rel = os.path.relpath(board, WB)
        subprocess.run([os.path.join(WB, "tools", "ws.sh"), "push"] +
                       [f"{rel}/run/out/{f}" for f in ("cpl_parts.json", "bom_jlc.csv", "cpl_jlc.csv")
                        if os.path.exists(os.path.join(board, "run", "out", f))] + ["cache/jlcfp"], check=True)
    r = subprocess.run([os.path.join(WB, "bin", "kicad"), board, "python3", "/workspace/wb/cpl_check.py",
                        "--inside", "--tol", str(a.tol)] + (["--all"] if a.all else []))
    return r.returncode


# ---------------------------------------------------------------- verdicts (pure: pad dicts, no KiCad)
# JLC pads: {number: (x, y)}; board pads: {number: (x, y, half_w, half_h, orientation deg)} - board mm, y down, the
# pad's size rectangle turned by its orientation as KiCad turns it (a 2-tuple board pad has no area).
FAILING = ("SHIFTED", "ROTATED", "PIN1", "MISFIT", "NO_JLC_FP")  # the order of the CPL_FAIL line
WARNING = "LANDPATTERN"


def fit(jp, bp):
    """JLC pads vs board pads with the same number -> (max error, (mean dx, mean dy, spread, n)), (None, None)
    without common numbers. Offsets are board - JLC."""
    common = [n for n in jp if n in bp]
    if not common:
        return None, None
    offs = [(bp[n][0] - jp[n][0], bp[n][1] - jp[n][1]) for n in common]
    err = max(math.hypot(dx, dy) for dx, dy in offs)
    mx = sum(o[0] for o in offs) / len(offs); my = sum(o[1] for o in offs) / len(offs)
    spread = max(math.hypot(dx - mx, dy - my) for dx, dy in offs)
    return err, (mx, my, spread, len(common))


def on_pad(pt, pad):
    """is the point on the board pad's copper (its size rectangle)?"""
    if len(pad) < 4:
        return False
    a = math.radians(pad[4] if len(pad) > 4 else 0.0)
    dx, dy = pt[0] - pad[0], pt[1] - pad[1]
    u = dx * math.cos(a) - dy * math.sin(a)  # into the pad's own axes (KiCad turns counter-clockwise, y down)
    v = dx * math.sin(a) + dy * math.cos(a)
    return abs(u) <= pad[2] + 1e-9 and abs(v) <= pad[3] + 1e-9


def land_pattern(jp, bp, tol):
    """A land-pattern difference, not a placement error: every pad matches by number, each JLC pad centre lies on the
    board pad with its number (the pads overlap), and the offsets form pad rows moved straight in or out from the part's
    centre - JLC's rows further out or in than ours, like SOP-16 at +-2.87 mm vs KiCad's SOIC-16 at +-2.475 mm, or a
    SOT-23's two rows (pins 1+2, pin 3) 0.3 mm further out each. Rows: pads offset alike; what all rows share (their
    mean, each row counted once - a 2 + 1 pin SOT-23 must not weigh one side double) is a shift and must stay within
    tol; the rest of each row must point along the line from the part's centre to that row (no shear, no row moved
    sideways), the row lying across it. -> {"rows": [(offset mm, "out"|"in"), ...] by size, "max": mm} or None."""
    if len(jp) < 2 or set(jp) != set(bp) or not all(on_pad(jp[n], bp[n]) for n in jp):
        return None
    offs = {n: (bp[n][0] - jp[n][0], bp[n][1] - jp[n][1]) for n in jp}
    rows = []  # [offset, [numbers]]: pads offset alike (within tol)
    for n, o in offs.items():
        row = next((r for r in rows if math.hypot(o[0] - r[0][0], o[1] - r[0][1]) <= tol), None)
        if row:
            row[1].append(n)
        else:
            rows.append([o, [n]])
    if len(rows) < 2:
        return None  # all pads offset alike: OK or SHIFTED, not a land pattern
    sx = sum(r[0][0] for r in rows) / len(rows); sy = sum(r[0][1] for r in rows) / len(rows)
    if math.hypot(sx, sy) > tol:
        return None  # the rows do not balance: the part would sit off-centre
    xs = [p[0] for p in jp.values()]; ys = [p[1] for p in jp.values()]
    cx, cy = (min(xs) + max(xs)) / 2, (min(ys) + max(ys)) / 2
    out = []
    for o, nums in rows:
        rx, ry = o[0] - sx, o[1] - sy
        d = math.hypot(rx, ry)
        if d <= tol:
            continue  # a row in place (a centre pad, an exposed pad)
        ux, uy = rx / d, ry / d
        proj = [(jp[k][0] - cx) * ux + (jp[k][1] - cy) * uy for k in nums]
        if max(proj) - min(proj) > tol:
            return None  # pads offset along their row (a shear or a turn), not a row moved in or out
        # the row's centre on the line from the part's centre along its offset (a row moved sideways is not)
        mx = sum(jp[k][0] for k in nums) / len(nums) - cx; my = sum(jp[k][1] for k in nums) / len(nums) - cy
        if abs(mx * uy - my * ux) > tol or abs(sum(proj) / len(proj)) <= tol:
            return None
        # board - JLC points back to the centre: JLC's row is further out
        out.append((round(d, 3), "out" if sum(proj) < 0 else "in"))
    if not out:
        return None
    out = sorted(set(out), reverse=True)
    return {"rows": out, "max": out[0][0]}


def land_pattern_note(lp, at):
    rows = ", ".join(f"{d:.3f} mm further {s}" for d, s in lp["rows"])
    return (f"land pattern differs at rotation {at:g}: JLC's pad rows {rows} than the board's (rows balanced, every JLC pad "
            f"centre on its board pad, pin 1 right)")


def _pad_key(num, idx):
    return num if idx == 0 else f"{num}#{idx}"


def pair_repeated(jl, bl):
    """Pair repeated pad numbers ({num: [pt, ...]} vs {num: [pad, ...]}) into one-to-one dicts ({key: pt}, {key: pad}).
    Board pads keep fixed keys ('n', 'n#1', ...) across rotations; for each number present on both sides, the
    min(len(js), len(bs)) JLC pads are paired to board pads by least summed distance (exact over permutations up to
    6 pads, greedy nearest pairs beyond), and each matched JLC pad takes its matched board pad's key (any surplus
    pads keep distinct 'n#i' keys)."""
    jp, bp = {}, {}
    for n in sorted(set(jl) | set(bl)):
        js, bs = list(jl.get(n, [])), list(bl.get(n, []))
        for bi, b in enumerate(bs):
            bp[_pad_key(n, bi)] = b
        if not js:
            continue
        if not bs:
            for ji, j in enumerate(js):
                jp[_pad_key(n, ji)] = j
            continue
        if len(js) == 1 and len(bs) == 1:
            jp[n] = js[0]
            continue
        k = min(len(js), len(bs))
        if max(len(js), len(bs)) <= 6:
            if len(js) <= len(bs):
                pm = min(itertools.permutations(range(len(bs)), k),
                         key=lambda p: sum(math.hypot(js[ji][0] - bs[bi][0], js[ji][1] - bs[bi][1])
                                           for ji, bi in enumerate(p)))
                pairs = list(enumerate(pm))
            else:
                pm = min(itertools.permutations(range(len(js)), k),
                         key=lambda p: sum(math.hypot(js[ji][0] - bs[bi][0], js[ji][1] - bs[bi][1])
                                           for bi, ji in enumerate(p)))
                pairs = [(ji, bi) for bi, ji in enumerate(pm)]
        else:
            edges = sorted((math.hypot(js[ji][0] - bs[bi][0], js[ji][1] - bs[bi][1]), ji, bi)
                           for ji in range(len(js)) for bi in range(len(bs)))
            used_j, used_b, pairs = set(), set(), []
            for _, ji, bi in edges:
                if ji not in used_j and bi not in used_b:
                    used_j.add(ji); used_b.add(bi); pairs.append((ji, bi))
                    if len(pairs) == k:
                        break
        matched_j = set()
        for ji, bi in pairs:
            jp[_pad_key(n, bi)] = js[ji]
            matched_j.add(ji)
        extra = len(bs)
        for ji, j in enumerate(js):
            if ji not in matched_j:
                jp[_pad_key(n, extra)] = j
                extra += 1
    return jp, bp


def classify_lists(jlc_lists, bp_lists, rot, tol):
    """Like classify(), accepting {num: [pt, ...]} / {num: [pad, ...]} so parts with repeated pad numbers pair every
    pad instead of keeping only the last pad in file order."""
    jlc, bp = {}, None
    for d in (0, 90, 180, 270):
        jp, bp_ = pair_repeated(jlc_lists[d], bp_lists)
        jlc[d] = jp
        if bp is None:
            bp = bp_
    return classify(jlc, bp, rot, tol)


def classify(jlc, bp, rot, tol):
    """The verdict for one part. jlc: {delta: JLC pads placed as JLC places them at CPL rotation + delta} for delta 0,
    90, 180, 270; bp: board pads; rot: the CPL rotation. -> {"verdict", "msg", "err"} (no err without common pads)."""
    jp = jlc[0]
    err, info = fit(jp, bp)
    if err is None:
        return {"verdict": "MISFIT", "msg": "no common pad numbers"}
    mx, my, spread, n = info
    e = round(err, 3)
    if err <= tol:
        return {"verdict": "OK", "err": e}
    if spread <= tol:
        return {"verdict": "SHIFTED", "err": e, "msg": f"orientation right, offset ({mx:+.2f}, {my:+.2f}) mm -> fix Mid X/Y "
                                                       f"(CPL Y is up: Mid Y {-my:+.2f})"}
    best = None
    for d in (90, 180, 270):
        e2, i2 = fit(jlc[d], bp)
        if e2 is not None and (best is None or e2 < best[0]):
            best = (e2, d, i2)
    if best and best[2][2] <= tol:
        return {"verdict": "ROTATED", "err": e,
                "msg": f"fits at rotation {(rot + best[1]) % 360:g} (add {best[1]:+g} deg in ROT_FIX)"
                       + (f" plus offset ({best[2][0]:+.2f}, {best[2][1]:+.2f}) mm" if best[0] > tol else "")}
    for d in (0, 90, 180, 270):
        lp = land_pattern(jlc[d], bp, tol)
        if lp:
            at = (rot + d) % 360
            if d == 0:  # a warning: JLC places it right, the leads land on our (different) pads
                return {"verdict": WARNING, "err": e, "row_offset": lp["max"], "msg": land_pattern_note(lp, at)}
            return {"verdict": "ROTATED", "err": e, "row_offset": lp["max"],
                    "msg": f"fits at rotation {at:g} (add {d:+g} deg in ROT_FIX); " + land_pattern_note(lp, at)}
    # geometry fits with some rotation but pad numbers don't: pin-1 / polarity
    for d in (0, 90, 180, 270):
        if all(min(math.hypot(px - b[0], py - b[1]) for b in bp.values()) <= tol for px, py, *_ in jlc[d].values()):
            return {"verdict": "PIN1", "err": e,
                    "msg": f"pads land on pads at {(rot + d) % 360:g} deg but NUMBERS differ -> "
                           f"pin 1 / polarity would be wrong; fix rotation or check pad numbering"}
    return {"verdict": "MISFIT", "err": e, "msg": "JLC footprint does not match board pads"}


def gate_line(results):
    """CPL_OK [(N land-pattern warning(s): refs)] or CPL_FAIL: N part(s): VERDICT refs; ... - bin/check records this
    line in check_summary.jsonl"""
    bad = [r for r in results if r["verdict"] not in ("OK", "WAIVED", WARNING)]
    warn = [r["ref"] for r in results if r["verdict"] == WARNING]
    note = f" ({len(warn)} land-pattern warning{'s' if len(warn) > 1 else ''}: {','.join(warn)})" if warn else ""
    if not bad:
        return "CPL_OK" + note
    order = list(FAILING) + sorted({r["verdict"] for r in bad} - set(FAILING))
    by = {v: [r["ref"] for r in bad if r["verdict"] == v] for v in order}
    return f"CPL_FAIL: {len(bad)} part(s): " + "; ".join(f"{v} {','.join(refs)}" for v, refs in by.items() if refs) + note


# ---------------------------------------------------------------- inside KiCad image
def inside(a):
    sys.path.insert(0, os.environ.get("PCB_WS", "/workspace") + "/wb")
    import pcbnew
    import pcbgeom as G
    import boardview

    b = G.load()
    meta = json.load(open(os.environ.get("PCB_WS", "/workspace") + "/run/out/cpl_parts.json"))
    lib = os.environ.get("PCB_WS", "/workspace") + "/cache/jlcfp/project/easyeda_libs/jlcfp.pretty"
    aux = b.GetDesignSettings().GetAuxOrigin()
    ax, ay = G.mm(aux.x), G.mm(aux.y)
    rows = list(csv.DictReader(open(os.environ.get("PCB_WS", "/workspace") + "/run/out/cpl_jlc.csv")))
    results, overlay = [], []
    scratch = pcbnew.BOARD()

    def jlc_pads(fpname, x, y, rot, bottom, libpath=lib, remap=None):
        """JLC's footprint placed as JLC places it -> ({delta: {num: (x, y)}} at CPL rotation + 0/90/180/270,
        the footprint, left at the CPL rotation for the overlay), (None, None) if the library lacks it"""
        fp = pcbnew.FootprintLoad(libpath, fpname)
        if fp is None:
            return None, None
        scratch.Add(fp)  # Flip() segfaults on a footprint without a parent board
        fp.SetPosition(pcbnew.VECTOR2I(pcbnew.FromMM(x), pcbnew.FromMM(y)))
        if bottom:
            # KiCad convention: flip left-right about the anchor, then orientation (rot: KiCad's, see jlc_rotation).
            # JLC's bottom-side preview is the same part seen through the board.
            fp.Flip(fp.GetPosition(), getattr(pcbnew, "FLIP_DIRECTION_LEFT_RIGHT", False))
        remap = remap or {}
        out = {}
        for d in (90, 180, 270, 0):  # the orientation is absolute (the flip stays); 0 last: the overlay draws it
            fp.SetOrientationDegrees((rot + d) % 360)
            pads = {}
            for p in fp.Pads():
                num = p.GetNumber()
                if num:
                    pads.setdefault(remap.get(num, num), []).append((G.mm(p.GetPosition().x), G.mm(p.GetPosition().y)))
            out[d] = pads
        return out, fp

    def board_pad(p, layer):
        """(x, y, half_w, half_h, orientation deg): the pad's size rectangle on that copper layer"""
        try:
            s = p.GetSize(layer)
        except TypeError:
            s = p.GetSize()
        return (G.mm(p.GetPosition().x), G.mm(p.GetPosition().y), G.mm(s.x) / 2, G.mm(s.y) / 2,
                p.GetOrientationDegrees())

    for r in rows:
        ref = r["Designator"]
        code = meta["codes"].get(ref)
        fpname = meta["fps"].get(code)
        libpath, src = lib, "EasyEDA (JLC library)"
        if not fpname and ref in meta["board_fps"]:
            fpname, libpath, src = meta["board_fps"][ref], os.environ.get("PCB_WS", "/workspace") + "/project/easyeda_libs/jlc_parts.pretty", \
                "board footprint (imported from EasyEDA = JLC geometry)"
        remap = meta["remap"].get(ref)
        bfp = b.FindFootprintByReference(ref)
        if not bfp:
            continue
        x = ax + float(r["Mid X"].rstrip("m"))
        y = ay - float(r["Mid Y"].rstrip("m"))
        bottom = r["Layer"].lower().startswith("b")
        rot = jlc_rotation(r["Rotation"], bottom)   # KiCad's orientation of what JLC does with the CPL's value
        cu = pcbnew.B_Cu if bottom else pcbnew.F_Cu
        bp = {}
        for p in bfp.Pads():
            num = p.GetNumber()
            if num:
                bp.setdefault(num, []).append(board_pad(p, cu))
        res = {"ref": ref, "lcsc": code, "jlc_fp": fpname, "rot": float(r["Rotation"]), "kicad_rot": rot, "fp_source": src,
               "polarity_by_function": bool(remap)}
        if not fpname:
            res.update(verdict="NO_JLC_FP", msg="EasyEDA footprint unavailable")
            results.append(res); continue
        jlc, fp = jlc_pads(fpname, x, y, rot, bottom, libpath, remap)
        if jlc is None:
            res.update(verdict="NO_JLC_FP", msg=f"footprint {fpname} not in {os.path.basename(libpath)}")
            results.append(res); continue
        res.update(classify_lists(jlc, bp, rot, a.tol))
        results.append(res)
        # overlay: JLC pad outlines + pin-1 marker (cyan: lands, amber: a land-pattern warning, magenta: a finding)
        col = {"OK": [0, 230, 255, 230], WARNING: [255, 190, 0, 240]}.get(res["verdict"], [255, 60, 200, 240])
        for p in fp.Pads():
            if p.GetNumber():
                for ol in G.item_polys(p, cu):
                    overlay.append({"type": "poly", "pts": ol, "color": col, "width": 2})
        if jlc[0].get("1"):
            overlay.append({"type": "circle", "c": list(jlc[0]["1"][0]), "r": 0.35,
                            "color": [255, 0, 255, 255], "width": 3})
        if res["verdict"] != "OK":
            overlay.append({"type": "text", "pts": [[x + 1, y - 1]], "text": f"{ref} {res['verdict']}",
                            "color": col[:3] + [255]})

    json.dump(results, open(os.environ.get("PCB_WS", "/workspace") + "/run/out/cpl_check.json", "w"), indent=1)
    # the board's erc.yaml `waive:` ids CPL:<ref> (a consigned part, no EasyEDA model, a manufacturer land pattern)
    erc = os.environ.get("PCB_WS", "/workspace") + "/erc.yaml"
    waived = set()
    if os.path.exists(erc):
        import yaml
        waived = {w["id"] for w in (yaml.safe_load(open(erc)) or {}).get("waive") or [] if "why" in w}
    for r in results:
        if r["verdict"] != "OK" and f"CPL:{r['ref']}" in waived:
            r["msg"] = f"WAIVED ({r['verdict']}): " + r.get("msg", "")
            r["verdict"] = "WAIVED"
    bad = [r for r in results if r["verdict"] not in ("OK", "WAIVED", WARNING)]
    for r in results:
        if a.all or r["verdict"] != "OK":
            print(f"{r['verdict']:11} {r['ref']:<6} {r['lcsc'] or '-':<10} {r.get('jlc_fp') or '-':<40} {r.get('msg', '')}")
    print(f"{len(results) - len(bad)}/{len(results)} parts land on their pads. render: run/out/cpl_check_{{top,bottom}}.png")
    print(gate_line(results))
    # the picture in its own process (KiCad 10 crashed in the render after the footprint comparisons, 2026-10-01):
    # a crash there costs the image, not the verdict
    ws = os.environ.get("PCB_WS", "/workspace")
    json.dump(overlay, open(ws + "/run/out/cpl_overlay.json", "w"))
    sides = sorted({"top" if r["Layer"].lower()[0] == "t" else "bottom" for r in rows}, reverse=True)
    for sd in sides:
        subprocess.run([sys.executable, ws + "/wb/boardview.py", "--side", sd, "--overlay", ws + "/run/out/cpl_overlay.json",
                        "--out", ws + f"/run/out/cpl_check_{sd}.png", "--no-zones"], capture_output=True)
    # one picture of both sides (what the share page shows)
    try:
        from PIL import Image
        imgs = [Image.open(ws + f"/run/out/cpl_check_{sd}.png") for sd in sides]
        out = Image.new("RGB", (max(i.width for i in imgs), sum(i.height for i in imgs) + 6 * (len(imgs) - 1)))
        yy = 0
        for i in imgs:
            out.paste(i, (0, yy)); yy += i.height + 6
        out.save(ws + "/run/out/cpl_check.png")
    except Exception as e:  # noqa: BLE001 - the picture is a convenience, the verdict above stands
        print(f"cpl_check: no combined picture ({e})")
    return 1 if bad else 0


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("board", nargs="?")
    ap.add_argument("--inside", action="store_true", help=argparse.SUPPRESS)
    ap.add_argument("--tol", type=float, default=0.15, help="mm, max pad-centre error")
    ap.add_argument("--all", action="store_true")
    a = ap.parse_args()
    return inside(a) if a.inside else host(a)


if __name__ == "__main__":
    sys.exit(main())
