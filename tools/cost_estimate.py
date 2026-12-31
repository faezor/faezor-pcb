#!/usr/bin/env python3
"""What an order of assembled boards costs at JLCPCB, roughly - from whatever the board has so far.

  python3 tools/cost_estimate.py boards/<b>                # writes run/out/cost_estimate.json, prints a summary
  python3 tools/cost_estimate.py boards/<b> --qty 5 10 50  # other quantities
  python3 tools/cost_estimate.py boards/<b> --offline      # cached prices only (no live lookups)

The estimate gets more exact as the board moves on (`basis`):

  requirements  project.json "cost_estimate" only: the agent's own range per board before any part is chosen
                ({"per_board_low": 15, "per_board_high": 30, "board_mm": [50, 40], "layers": 4, "note": "..."})
  schematic     + the parts of run/state/circuit_graph.json at JLC's assembly-pool prices for the order quantity,
                extended-part fees, an assembly estimate from the netlist's pin count; the bare board from
                project.json's planned board_mm / layers when there is no board file yet
  placement     + the board file (project/board.kicad_pcb): its size, copper layers, parts on the bottom (standard
                assembly), SMD and through-hole joints counted pad by pad
  release       the BOM of the order files (run/out/bom_jlc.csv) instead of the netlist

Fees: specs/jlc_fees.yaml (one table, dated). Parts without an LCSC number or a price are listed as `missing` and
left out of the sums (never counted as 0 silently); shipping, customs and tax are never included. Prints COST_OK, or
COST_WARN when parts are missing from the sums - never a failure: an estimate is not a gate.
"""
import argparse, csv, datetime, json, os, re, sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
FEES = os.path.join(ROOT, "specs", "jlc_fees.yaml")
SKIP_FP = re.compile(r"(TestPoint|MountingHole|Fiducial)", re.I)
BASIS_LABEL = {
    "requirements": "rough, from the requirements",
    "schematic": "from the schematic's parts",
    "placement": "from the parts and the board",
    "release": "from the order files",
}


def load_fees(path=FEES):
    import yaml
    return yaml.safe_load(open(path))


def _nat(r):
    return [int(t) if t.isdigit() else t for t in re.split(r"(\d+)", r)]


def project_hint(board):
    """project.json's "cost_estimate" (the agent's rough numbers), or {}"""
    try:
        o = json.load(open(os.path.join(board, "project.json")))
    except (OSError, ValueError):
        return {}
    h = o.get("cost_estimate") if isinstance(o, dict) else None
    return h if isinstance(h, dict) else {}


def graph_lines(board):
    """BOM lines from the netlist (as tools/gen_bom.py groups them): [{code, mpn, refs}], pins per ref"""
    path = os.path.join(board, "run", "state", "circuit_graph.json")
    if not os.path.exists(path):
        return None, {}
    g = json.load(open(path))
    groups = {}
    keep = set()
    for c in g.get("components") or []:
        if c["ref"].startswith("#") or c.get("dnp") or SKIP_FP.search(c.get("footprint", "")):
            continue
        keep.add(c["ref"])
        key = (c.get("lcsc") or "", c.get("mpn") or c.get("value") or "", c.get("footprint", "").split(":")[-1])
        groups.setdefault(key, []).append(c["ref"])
    pins = {}
    for n in g.get("nets") or []:
        for p in n.get("pins") or []:
            ref = p.split(".", 1)[0]
            if ref in keep:
                pins[ref] = pins.get(ref, 0) + 1
    lines = [{"code": k[0].strip().upper(), "mpn": k[1], "refs": sorted(v, key=_nat)} for k, v in groups.items()]
    return lines, pins


def csv_lines(board):
    path = os.path.join(board, "run", "out", "bom_jlc.csv")
    if not os.path.exists(path):
        return None
    out = []
    for r in csv.DictReader(open(path)):
        refs = [x.strip() for x in (r.get("Designator") or "").split(",") if x.strip()]
        if refs:
            out.append({"code": (r.get("LCSC Part #") or "").strip().upper(), "mpn": r.get("Comment") or "",
                        "refs": refs})
    return out


def board_facts(board):
    """size, copper layers, bottom parts and joints of project/board.kicad_pcb, or None without a board outline"""
    path = os.path.join(board, "project", "board.kicad_pcb")
    if not os.path.exists(path) or os.path.getsize(path) < 1000:
        return None
    import boardq
    b = boardq.load(board)
    s = boardq.summary(b)
    w, h = s["size_mm"]
    if not b.get("edges") or w <= 0 or h <= 0:
        return None
    smd, th = {}, {}
    for p in b["pads"]:
        if not p.get("copper", True):
            continue
        d = th if p.get("th") else smd
        d[p["ref"]] = d.get(p["ref"], 0) + 1
    return {"size_mm": [w, h], "layers": len(s["copper_layers"]), "parts_bottom": s["parts_bottom"],
            "smd_pads": smd, "th_pads": th, "from": "board file"}


def pcb_price(fees, layers, size_mm, qty):
    table = fees["pcb"]
    # the board's layer count, or the next larger one in the table (a 3-layer board is made as a 4-layer one)
    keys = sorted(table, key=int)
    f = table[next((k for k in keys if int(k) >= layers), keys[-1])]
    w, h = size_mm
    if f.get("small") is not None and max(w, h) <= f["small_mm"] and qty <= f["small_qty"]:
        return float(f["small"])
    return round(max(f["min_order"], f["setup"] + f["per_cm2"] * (w * h / 100.0) * qty), 2)


def assembly_price(fees, qty, smd_joints, th_joints, both_sides):
    a = fees["assembly"]["standard" if both_sides else "economic"]
    return round(a["setup"] + a["stencil"] + (a["per_joint"] * smd_joints + a["per_th_joint"] * th_joints) * qty, 2)


def estimate(board, fees=None, quantities=None, lookup=None, facts=None, now=None):
    """the estimate as a dict (run/out/cost_estimate.json). `lookup(code) -> tools/parts.py record` and `facts` (board
    facts, False = none) are for tests"""
    fees = fees or load_fees()
    quantities = sorted({int(q) for q in (quantities or fees["quantities"]) if int(q) > 0})
    if lookup is None:
        import parts
        lookup = parts.lookup
    hint = project_hint(board)
    lines = csv_lines(board)
    released = lines is not None and os.path.exists(os.path.join(board, "run", "out", "gerbers_jlcpcb.zip"))
    glines, pins = graph_lines(board)
    if lines is None:
        lines = glines
    facts = board_facts(board) if facts is None else (facts or None)
    if lines is None:
        basis = "requirements"
    elif released:
        basis = "release"
    elif facts:
        basis = "placement"
    else:
        basis = "schematic"
    out = {
        "currency": fees.get("currency", "USD"),
        "basis": basis,
        "basis_label": BASIS_LABEL[basis],
        "checked_at": (now or datetime.datetime.now(datetime.timezone.utc)).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "fees": {"updated": str(fees.get("updated", "")), "source": fees.get("source", "")},
        "excluded": list(fees.get("excluded") or []),
        "default_qty": int(fees.get("default_qty") or quantities[0]),
        "board": None,
        "rough": None,
        "quantities": [],
        "lines": [],
        "missing": [],
    }
    if hint.get("per_board_low") is not None or hint.get("per_board_high") is not None:
        lo = float(hint.get("per_board_low") or hint.get("per_board_high"))
        hi = float(hint.get("per_board_high") or lo)
        out["rough"] = {"per_board_low": round(min(lo, hi), 2), "per_board_high": round(max(lo, hi), 2),
                        "note": str(hint.get("note", ""))[:300]}
    planned = None
    if isinstance(hint.get("board_mm"), list) and len(hint["board_mm"]) == 2 and hint.get("layers"):
        planned = {"size_mm": [float(hint["board_mm"][0]), float(hint["board_mm"][1])], "layers": int(hint["layers"]),
                   "parts_bottom": 0, "from": "planned size (project.json)"}
    geo = facts or planned
    if geo:
        out["board"] = {k: geo[k] for k in ("size_mm", "layers", "parts_bottom", "from")}
    if lines is None:
        return out

    recs = {}
    for ln in lines:
        if ln["code"] and ln["code"] not in recs:
            try:
                recs[ln["code"]] = lookup(ln["code"])
            except Exception as e:  # noqa: BLE001 - a lookup that fails is a missing price, not a crash
                recs[ln["code"]] = {"jlc_error": str(e), "jlc_prices": []}
    ext = sorted({c for c, r in recs.items() if r.get("jlc_type") == "extended"})
    # joints: the board's pads per part once it exists, else the netlist's connected pins (all counted as SMD)
    refs = [r for ln in lines for r in ln["refs"]]
    if facts:
        smd = sum(facts["smd_pads"].get(r, 0) for r in refs)
        th = sum(facts["th_pads"].get(r, 0) for r in refs)
    else:
        smd, th = sum(pins.get(r, 0) for r in refs), 0
    both = bool(geo and geo.get("parts_bottom"))
    import parts as P

    for ln in lines:
        n = len(ln["refs"])
        rec = recs.get(ln["code"]) if ln["code"] else None
        why = None
        if not ln["code"]:
            why = "no LCSC part number"
        elif rec.get("jlc_error"):
            why = f"price lookup failed: {rec['jlc_error'][:120]}"
        elif not rec.get("jlc_prices"):
            why = "no JLC price (not in JLC's library)" if rec.get("jlc_type") == "not-in-library" else "no JLC price"
        row = {"code": ln["code"], "mpn": (rec or {}).get("mpn") or ln["mpn"], "refs": ln["refs"], "per_board": n,
               "type": (rec or {}).get("jlc_type"), "unit": {}}
        if why:
            out["missing"].append({"code": ln["code"], "mpn": row["mpn"], "refs": ln["refs"], "why": why})
        else:
            for q in quantities:
                row["unit"][str(q)] = P.unit_price(rec["jlc_prices"], n * q)
        out["lines"].append(row)

    for q in quantities:
        parts_cost = sum((r["unit"].get(str(q)) or 0) * r["per_board"] * q for r in out["lines"])
        ext_fee = fees["assembly"]["extended_part_fee"] * len(ext)
        pcb = pcb_price(fees, geo["layers"], geo["size_mm"], q) if geo else None
        asm = assembly_price(fees, q, smd, th, both)
        total = parts_cost + ext_fee + asm + (pcb or 0)
        out["quantities"].append({
            "qty": q, "parts": round(parts_cost, 2), "extended_fees": round(ext_fee, 2), "pcb": pcb,
            "assembly": asm, "total": round(total, 2), "per_board": round(total / q, 2),
            "complete": pcb is not None and not out["missing"],
        })
    q0 = str(out["default_qty"] if out["default_qty"] in quantities else quantities[0])
    out["lines"].sort(key=lambda r: -((r["unit"].get(q0) or 0) * r["per_board"]))
    out["assembly"] = {"kind": "standard" if both else "economic", "smd_joints": smd, "th_joints": th,
                       "extended_parts": ext, "joints_from": "board file" if facts else "netlist pins"}
    return out


def summary_line(e):
    if not e["quantities"]:
        r = e.get("rough")
        if r:
            return f"~${r['per_board_low']:.0f}-{r['per_board_high']:.0f}/board ({e['basis_label']})"
        return "no parts and no rough estimate yet"
    q = next((x for x in e["quantities"] if x["qty"] == e["default_qty"]), e["quantities"][0])
    pcb = f"PCB {q['pcb']:.2f}" if q["pcb"] is not None else "PCB not known yet"
    return (f"~${q['per_board']:.2f}/board, ${q['total']:.2f} for {q['qty']} ({e['basis_label']}: parts "
            f"{q['parts']:.2f} + extended-part fees {q['extended_fees']:.2f} + {pcb} + assembly {q['assembly']:.2f})")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("board")
    ap.add_argument("--qty", type=int, nargs="+", help="order quantities (default: specs/jlc_fees.yaml)")
    ap.add_argument("--out", help="default run/out/cost_estimate.json")
    ap.add_argument("--offline", action="store_true", help="cached prices only: a part never looked up is missing")
    ap.add_argument("-q", "--quiet", action="store_true")
    a = ap.parse_args()
    lookup = None
    if a.offline:
        import parts

        def no_network(*_a, **_k):
            raise RuntimeError("not in the price cache (--offline)")
        parts._http = no_network
        lookup = lambda code: parts.lookup(code, ttl=10 ** 12)  # noqa: E731
    e = estimate(a.board, quantities=a.qty, lookup=lookup)
    path = a.out or os.path.join(a.board, "run", "out", "cost_estimate.json")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    tmp = f"{path}.{os.getpid()}.tmp"
    with open(tmp, "w") as f:
        json.dump(e, f, indent=1)
    os.replace(tmp, path)  # the site reads it while runs write it
    if not a.quiet:
        for q in e["quantities"]:
            print(f"qty {q['qty']:>4}: parts {q['parts']:8.2f}  ext fees {q['extended_fees']:6.2f}  PCB "
                  f"{q['pcb'] if q['pcb'] is not None else '?':>8}  assembly {q['assembly']:7.2f}  total "
                  f"{q['total']:9.2f}  per board {q['per_board']:7.2f} {e['currency']}")
        for m in e["missing"]:
            print(f"  missing: {','.join(m['refs'])} ({m['mpn'] or m['code'] or '?'}): {m['why']}")
    tag = "COST_WARN" if e["missing"] else "COST_OK"
    extra = f"; {len(e['missing'])} line(s) without a price left out" if e["missing"] else ""
    print(f"{tag}: {summary_line(e)}{extra}; excludes {', '.join(e['excluded'])}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
