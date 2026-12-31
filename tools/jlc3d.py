#!/usr/bin/env python3
"""JLC's own 3D models (EasyEDA, the ones JLC's assembly preview shows) for parts that have none: fetched per LCSC
code, placed on the board's footprint by matching JLC's footprint to it pad by pad, checked with model_fit.py, then
written to the board's run/models3d.yaml and set on the board (models3d.py apply).

  tools/jlc3d.py boards/<b> [REF ...] [--code REF=C123456 ...] [--dry-run] [--no-apply] [--refetch]
      no REF: every part still without a model after the workbench's stand-ins (specs/models3d.yaml) and the board's
      run/models3d.yaml (what models3d.py check would name); REF ...: those parts, also ones that have a model
      --code     the LCSC code of a part (default: the footprint's LCSC field, the netlist's lcsc, the BOM)
      --dry-run  fetch, fit and report, write nothing      --no-apply  write run/models3d.yaml, leave the board
      --refetch  ask EasyEDA again (a code's answer is cached in cache/jlc3d/<code>/, also "has no 3D model")
  -> one line per part, then a summary:
      JLC3D_OK   Q2 C20512 SOT-523 STEP FIT_OK off 0.000 over 0.000 bottom +0.000; JLC footprint at 90 deg ...
      JLC3D_WARN U3 C140347 SOT-223-5 STEP FIT_WARN <model_fit's numbers>       (set; look at the render)
      JLC3D_FAIL U6 C3606641 <why>                                             (nothing set for it)
      JLC3D_SUMMARY: <n> part(s): <k> set (<w> with a fit warning), <f> failed ...   exit 1 if any failed

How the model is placed (no guessed transform):
  1. EasyEDA places its model by the model's bounding box: centred on the SVGNODE's c_origin (relative to the
     footprint origin), its bottom at the SVGNODE's z, turned by c_rotation (what easyeda2kicad's WRL does). The
     STEP and the OBJ mesh of a model share one frame, so the same placement holds for the STEP.
  2. JLC's footprint (from the same EasyEDA data) is matched to the board's footprint by pad number - the match
     cpl_check.py makes (cpl_check.fit, its land-pattern rule, the LED / diode polarity remap and run/cpl_remap.json):
     the rotation (0 / 90 / 180 / 270) and offset that put JLC's pads on ours. Pads with the same number (MP) count
     by their centre; every JLC pad must land on a board pad, or the part is refused.
  3. Both make one KiCad model setting (offset mm, rotate degrees) on the board's footprint: run/models3d.yaml
     `ref <REF>: ${KIPRJMOD}/3d/jlc_<code>.step offset=... rotate=...  # evidence`.
  4. model_fit.measure checks it on the footprint alone: FIT_OK is set, FIT_WARN is set and reported with its
     numbers, FIT_FAIL is refused (a STEP that fails is tried once more as the mesh, WRL, and the line says so).
The model file goes into the board (project/3d/jlc_<code>.step, or .wrl where EasyEDA has no STEP), so the board stays
self-contained and the release's GLB finds it.

Licence: JLC / EasyEDA publish these models for use with their service; shipping them inside board files was approved
by the owner for prototypes only - ask JLC before production use (docs/release.md).

Where it runs: the board's KiCad steps go through bin/kicad (this machine's KiCad, the remote in .pcbw.env, the job
container); the download runs in a Python with easyeda2kicad (this one, the checkout's .venv, or the Docker image).
EasyEDA rate-limits bursts (HTTP 403 / 429): retried after 2, 4, 8, 16 s (cpl_check.fetch_retrying).
"""
import argparse, csv, json, math, os, re, shutil, subprocess, sys, time

TOOLS = os.path.dirname(os.path.abspath(__file__))
WB = os.path.dirname(TOOLS)
sys.path.insert(0, TOOLS)
CACHE = os.path.join(WB, "cache", "jlc3d")
CANVAS = 0.254  # mm per EasyEDA canvas unit
LICENCE = "JLC model: prototype use only, ask JLC before production"


# ---------------------------------------------------------------- download (a Python with easyeda2kicad)
def fetch_one(code, dest):
    """One part from EasyEDA into dest/: info.json (the model's placement in its footprint, the symbol's pin names),
    jlc.pretty/<footprint>.kicad_mod, model.step and/or model.obj. -> (info or None, log text); None: try again
    (network / rate limit), info with "error": EasyEDA's answer (no such part, no 3D model)."""
    import io, logging
    from easyeda2kicad.easyeda.easyeda_api import EasyedaApi
    from easyeda2kicad.easyeda.easyeda_importer import EasyedaFootprintImporter, EasyedaSymbolImporter
    from easyeda2kicad.kicad.export_kicad_footprint import ExporterFootprintKicad
    buf = io.StringIO()
    h = logging.StreamHandler(buf)
    h.setFormatter(logging.Formatter("[%(levelname)s] %(message)s"))
    root = logging.getLogger()
    root.addHandler(h)
    root.setLevel(logging.INFO)
    try:
        api = EasyedaApi()
        cad = api.get_cad_data_of_component(lcsc_id=code)
        if not cad:
            log = buf.getvalue()
            if re.search(r"(?i)api request failed|urlopen|timed out|ssl|invalid json", log):  # try again later
                return None, log
            return {"code": code, "error": "EasyEDA has no data for this LCSC code"}, log
        fp = EasyedaFootprintImporter(easyeda_cp_cad_data=cad).get_footprint()
        m = fp.model_3d
        base = {"code": code, "footprint": fp.info.name, "fetched": time.strftime("%Y-%m-%d")}
        if m is None:
            return dict(base, error="EasyEDA has no 3D model for this part"), buf.getvalue()
        obj = api.get_raw_3d_model_obj(uuid=m.uuid)
        step = api.get_step_3d_model(uuid=m.uuid)
        if not obj:
            log = buf.getvalue()
            if RATE_LIMITED().search(log) or re.search(r"(?i)timed out|urlopen", log):
                return None, log
            return dict(base, error=f"EasyEDA's 3D model {m.uuid} could not be downloaded"), log
        ds = cad["packageDetail"]["dataStr"]
        hx, hy = float(ds["head"].get("x") or 0), float(ds["head"].get("y") or 0)
        cv = (ds.get("canvas") or "").split("~")
        cox, coy = (float(cv[16]), float(cv[17])) if len(cv) > 17 and cv[16] and cv[17] else (hx, hy)
        # easyeda2kicad's translation is relative to the canvas origin; the pads are relative to head x / y
        t = (m.translation.x + (cox - hx) * CANVAS, m.translation.y - (coy - hy) * CANVAS, m.translation.z)
        pins = {}
        try:
            for p in EasyedaSymbolImporter(easyeda_cp_cad_data=cad).get_symbol().pins:
                pins[p.settings.spice_pin_number.replace(" ", "")] = p.name.text.replace(" ", "")
        except Exception as e:  # noqa: BLE001 - the pin names only serve the LED / diode polarity remap
            print(f"  {code}: symbol pins not read ({e})", file=sys.stderr)
        os.makedirs(os.path.join(dest, "jlc.pretty"), exist_ok=True)
        for f in os.listdir(os.path.join(dest, "jlc.pretty")):
            os.remove(os.path.join(dest, "jlc.pretty", f))
        ExporterFootprintKicad(footprint=fp).export(
            footprint_full_path=os.path.join(dest, "jlc.pretty", fp.info.name + ".kicad_mod"), model_3d_path="")
        open(os.path.join(dest, "model.obj"), "w").write(obj)
        wrl = wrl_from_obj(obj, m.name, m.uuid)
        if wrl:
            open(os.path.join(dest, "model.wrl"), "w").write(wrl)
        if step:
            open(os.path.join(dest, "model.step"), "wb").write(step)
        elif os.path.exists(os.path.join(dest, "model.step")):
            os.remove(os.path.join(dest, "model.step"))
        info = dict(base, model=m.name, uuid=m.uuid, translation=list(t), rotation=[float(m.rotation.x),
                    float(m.rotation.y), float(m.rotation.z)], canvas_origin=[cox, coy], head=[hx, hy],
                    step=bool(step), wrl=bool(wrl), step_bytes=len(step or b""), obj_bytes=len(obj), pins=pins,
                    package=cad.get("packageDetail", {}).get("title"))
        return info, buf.getvalue()
    finally:
        root.removeHandler(h)


def wrl_from_obj(raw, name, uuid):
    """the model's mesh as VRML in its own frame (the OBJ's, = the STEP's; VRML units 0.1 inch as KiCad reads them):
    easyeda2kicad's converter with the translation set so that its bounding-box centring cancels"""
    from easyeda2kicad.easyeda.parameters_easyeda import Ee3dModel, Ee3dModelBase
    from easyeda2kicad.kicad.export_kicad_3d_model import _get_obj_bbox, generate_wrl_model
    (x0, x1), (y0, y1), (z0, _z1) = _get_obj_bbox(raw)
    m = Ee3dModel(name=name, uuid=uuid, translation=Ee3dModelBase((x0 + x1) / 2, (y0 + y1) / 2, z0),
                  rotation=Ee3dModelBase(0, 0, 0))
    m.raw_obj = raw
    return generate_wrl_model(m).raw_wrl


def RATE_LIMITED():
    import cpl_check
    return cpl_check.RATE_LIMITED


def fetch_into(cache, codes, refetch=False):
    """download every code not cached yet (one at a time, retrying rate-limited ones) -> {code: info or None}"""
    import cpl_check
    out = {}
    for code in codes:
        dest = os.path.join(cache, code)
        ip = os.path.join(dest, "info.json")
        if os.path.exists(ip) and not refetch:
            out[code] = json.load(open(ip))
            continue
        os.makedirs(dest, exist_ok=True)
        info, log = cpl_check.fetch_retrying(code, lambda c: fetch_one(c, dest))
        if info is None:
            print(f"  EasyEDA 3D model {code}: FAILED {log.strip()[-300:]}", file=sys.stderr)
            out[code] = None  # not cached: asked again next time
            continue
        json.dump(info, open(ip + ".tmp", "w"), indent=1)
        os.replace(ip + ".tmp", ip)
        out[code] = info
        print(f"  EasyEDA 3D model {code}: {info.get('error') or info['model'] + (' (STEP)' if info['step'] else ' (mesh only)')}",
              file=sys.stderr)
    return out


def has_easyeda(py):
    return subprocess.run([py, "-c", "import easyeda2kicad"], capture_output=True).returncode == 0


def fetch(codes, refetch=False):
    """fetch_into(cache/jlc3d) in a Python that has easyeda2kicad: this one, the checkout's .venv, else the KiCad
    Docker image (it has easyeda2kicad); none of them: fail loudly"""
    if not codes:
        return {}
    os.makedirs(CACHE, exist_ok=True)
    try:
        import easyeda2kicad  # noqa: F401
        return fetch_into(CACHE, codes, refetch)
    except ImportError:
        pass
    args = ["--fetch-into", "CACHE"] + (["--refetch"] if refetch else []) + list(codes)
    venv = os.path.join(WB, ".venv", "bin", "python")
    if os.path.exists(venv) and has_easyeda(venv):
        r = subprocess.run([venv, os.path.abspath(__file__)] + [CACHE if a == "CACHE" else a for a in args])
    elif os.environ.get("PCB_KICAD") == "image" and shutil.which("docker"):
        r = subprocess.run(["docker", "run", "--rm", "-i", "-u", f"{os.getuid()}:{os.getgid()}", "-e", "HOME=/tmp",
                            "-v", f"{CACHE}:/cache", "-v", f"{TOOLS}:/wb:ro",
                            os.environ.get("PCB_KICAD_IMAGE", "pcb-agent-kicad:latest"), "python3", "/wb/jlc3d.py"]
                           + ["/cache" if a == "CACHE" else a for a in args])
    else:
        raise SystemExit("JLC3D_FAIL: no Python with easyeda2kicad here (pip install easyeda2kicad; or PCB_KICAD=image "
                         "with Docker and the pcb-agent-kicad image)")
    if r.returncode:
        raise SystemExit(f"JLC3D_FAIL: the EasyEDA download failed ({r.returncode})")
    return {c: (json.load(open(os.path.join(CACHE, c, "info.json")))
                if os.path.exists(os.path.join(CACHE, c, "info.json")) else None) for c in codes}


# ---------------------------------------------------------------- host side: codes, phases
def board_codes(board):
    """{ref: LCSC code} from the netlist (run/state/circuit_graph.json) and the BOM (run/out/bom_jlc.csv)"""
    codes = {}
    bom = os.path.join(board, "run", "out", "bom_jlc.csv")
    if os.path.exists(bom):
        for r in csv.DictReader(open(bom)):
            code = (r.get("LCSC Part #") or r.get("LCSC") or "").strip()
            for ref in (r.get("Designator") or "").split(","):
                if ref.strip() and code:
                    codes[ref.strip()] = code
    g = os.path.join(board, "run", "state", "circuit_graph.json")
    if os.path.exists(g):
        import graphlib
        for ref, c in graphlib.components(graphlib.load(g)).items():
            if (c.get("lcsc") or "").strip():
                codes[ref] = c["lcsc"].strip()
    return codes


def remaps(board, refs_codes, infos):
    """{ref: {easyeda pad: board pad}}: LEDs / diodes matched by anode / cathode (cpl_check's rule: EasyEDA and
    KiCad number them differently), and run/cpl_remap.json ({lcsc: {easyeda pad: board pad}})"""
    import cpl_check
    out = {}
    g = os.path.join(board, "run", "state", "circuit_graph.json")
    if os.path.exists(g):
        import graphlib
        comps = graphlib.components(graphlib.load(g))
        for ref, code in refs_codes.items():
            c, info = comps.get(ref), infos.get(code) or {}
            if not c or not info.get("pins"):
                continue
            sym = c.get("lib_id", "").split(":")[-1]
            if sym not in cpl_check.KICAD_STOCK_PINS and not ref.startswith(("LED", "D")):
                continue
            bnames = cpl_check.KICAD_STOCK_PINS.get(sym) or {}
            if not bnames:
                for f in os.listdir(os.path.join(board, "project")):
                    if f.endswith(".kicad_sym"):
                        bnames = cpl_check.sym_pin_names(os.path.join(board, "project", f), sym) or bnames
            pol = cpl_check.POLAR
            bf = {pol.get(str(v).upper()): k for k, v in bnames.items() if pol.get(str(v).upper())}
            ef = {k: pol.get(str(v).upper()) for k, v in info["pins"].items() if pol.get(str(v).upper())}
            m = {ep: bf[f] for ep, f in ef.items() if f in bf}
            if len(m) == 2:
                out[ref] = m
    extra = os.path.join(board, "run", "cpl_remap.json")
    if os.path.exists(extra):
        by_code = json.load(open(extra))
        for ref, code in refs_codes.items():
            if code in by_code:
                out[ref] = by_code[code]
    return out


def kicad(board, args, capture=False):
    cmd = [os.path.join(WB, "bin", "kicad"), board, "python3", "/workspace/wb/jlc3d.py"] + args
    return subprocess.run(cmd, capture_output=capture, text=True)


def remote():
    """the KiCad steps run on another machine (tools/ws.sh with PCB_REMOTE): files go there and back"""
    if (os.environ.get("PCB_KICAD") or "ws") != "ws":
        return False
    if "PCB_REMOTE" in os.environ:
        return bool(os.environ["PCB_REMOTE"])
    env = os.path.join(WB, ".pcbw.env")
    return os.path.exists(env) and any(re.match(r"\s*PCB_REMOTE=\S", ln) for ln in open(env))


def ws(*args):
    subprocess.run([os.path.join(WB, "tools", "ws.sh")] + list(args), check=True, capture_output=True)


def host(a):
    board = os.path.realpath(a.board)
    if not os.path.isfile(os.path.join(board, "project", "board.kicad_pcb")):
        raise SystemExit(f"JLC3D_FAIL: no board at {a.board} (project/board.kicad_pcb)")
    rel = os.path.relpath(board, WB)
    far = remote()
    if far:
        ws("push", f"{rel}/project", f"{rel}/run")
    # phase 1 (KiCad): which parts, and the LCSC field of their footprints
    r = kicad(board, ["--inside", "list"] + a.refs, capture=True)
    js = [ln for ln in r.stdout.splitlines() if ln.startswith("JLC3D_LIST ")]
    if r.returncode or not js:
        sys.stdout.write(r.stdout[-3000:] + r.stderr[-3000:])
        raise SystemExit("JLC3D_FAIL: could not read the board's parts")
    parts = json.loads(js[-1][len("JLC3D_LIST "):])
    if not parts:
        print("JLC3D_SUMMARY: every part with a body has a 3D model - nothing to do")
        return 0
    codes = board_codes(board)
    given = {kv.partition("=")[0].strip(): kv.partition("=")[2].strip() for kv in a.code}
    plan = []
    for p in parts:  # --code, then the footprint's LCSC field, then the netlist / BOM
        code = given.get(p["ref"]) or p.get("lcsc") or codes.get(p["ref"]) or ""
        plan.append(dict(p, code=code.strip().upper()))
    want = sorted({p["code"] for p in plan if re.fullmatch(r"C\d+", p["code"])})
    infos = fetch(want, a.refetch)
    rm = remaps(board, {p["ref"]: p["code"] for p in plan}, infos)
    for p in plan:
        p["remap"] = rm.get(p["ref"])
    state = os.path.join(board, "run", "state")
    os.makedirs(state, exist_ok=True)
    json.dump({"parts": plan, "dry_run": a.dry_run, "apply": not a.no_apply}, open(os.path.join(state, "jlc3d_plan.json"), "w"),
              indent=1)
    if far:
        ws("push", f"{rel}/run/state/jlc3d_plan.json", *[f"cache/jlc3d/{c}" for c in want
                                                          if os.path.isdir(os.path.join(CACHE, c))])
    # phase 2 (KiCad): place, check, write, set
    r = kicad(board, ["--inside", "fit"])
    if far:
        for p in (f"{rel}/project", f"{rel}/run/models3d.yaml", f"{rel}/run/out"):
            try:
                ws("pull", p)
            except subprocess.CalledProcessError:
                pass
    return r.returncode


# ---------------------------------------------------------------- inside KiCad: geometry
def rot_matrix(rx, ry, rz):
    """KiCad's model rotation (degrees, the (rotate (xyz ...)) values) as a matrix in the 3D frame (x right, y up,
    z up out of the board): KiCad applies Rz(-z) Ry(-y) Rx(-x)"""
    import numpy as np

    def R(axis, deg):
        c, s = math.cos(math.radians(deg)), math.sin(math.radians(deg))
        return {"x": np.array([[1, 0, 0], [0, c, -s], [0, s, c]]), "y": np.array([[c, 0, s], [0, 1, 0], [-s, 0, c]]),
                "z": np.array([[c, -s, 0], [s, c, 0], [0, 0, 1]])}[axis]
    return R("z", -rz) @ R("y", -ry) @ R("x", -rx)


def obj_vertices(path):
    import numpy as np
    v = [ln.split()[1:4] for ln in open(path) if ln.startswith("v ")]
    return np.array(v, float)


def model_in_jlc_footprint(info, verts):
    """KiCad model settings (offset mm, rotate deg) of EasyEDA's model on JLC's own footprint: turned by c_rotation
    (KiCad's rotate = 360 - EasyEDA's, easyeda2kicad's rule), then its bounding box centred on c_origin with its
    bottom at z. verts: the model's vertices (OBJ = STEP frame, mm, y up)."""
    import numpy as np
    rot = tuple((360.0 - float(r)) % 360.0 for r in info["rotation"])
    V = verts @ rot_matrix(*rot).T
    c = np.array([(V[:, 0].min() + V[:, 0].max()) / 2, (V[:, 1].min() + V[:, 1].max()) / 2, V[:, 2].min()])
    off = np.array(info["translation"], float) - c
    return off, rot


def to_board_footprint(off_j, rot_j, delta, m):
    """the model settings carried over when JLC's footprint sits on the board's footprint at orientation delta
    (degrees, KiCad's sense) and offset m (mm, footprint frame, y down): KiCad turns a footprint's model by
    Rz(delta) in the 3D frame (y up) and moves it by (m.x, -m.y)"""
    import numpy as np
    c, s = math.cos(math.radians(delta)), math.sin(math.radians(delta))
    off = np.array([c * off_j[0] - s * off_j[1] + m[0], s * off_j[0] + c * off_j[1] - m[1], off_j[2]])
    rot = (rot_j[0], rot_j[1], (rot_j[2] - delta) % 360.0)
    return off, rot


def centres(pads):
    """{number: (x, y)}: the centre of the pads with each number (two MP pads count as one, at their middle)"""
    g = {}
    for n, x, y, *_ in pads:
        g.setdefault(n, []).append((x, y))
    return {n: (sum(p[0] for p in v) / len(v), sum(p[1] for p in v) / len(v)) for n, v in g.items()}


def inside(pt, poly):
    """is the point inside the polygon [(x, y), ...] (its copper; ray casting)?"""
    x, y, hit = pt[0], pt[1], False
    for i in range(len(poly)):
        (x1, y1), (x2, y2) = poly[i - 1], poly[i]
        if (y1 > y) != (y2 > y) and x < x1 + (y - y1) * (x2 - x1) / (y2 - y1):
            hit = not hit
    return hit


def match_footprints(jlc, board, tol):
    """JLC's footprint on the board's: jlc {delta: [(num, x, y)]} = its pads at orientation delta (0/90/180/270,
    origin 0, numbers remapped); board [(num, x, y, copper polygon [(x, y)...])] (orientation 0, origin 0).
    The offset: cpl_check.fit over the pad numbers both have (centres of same-numbered pads). Accepted when every
    JLC pad centre then lies on the copper of a board pad with its number (any pad where the board has no such
    number: JLC's MP pads are numbered) - OK if the pads also agree within tol, LANDPATTERN if not (JLC's pad rows
    further out / in, KiCad's SOT-89-5 pin 2 is one custom pad over lead and tab).
    -> {"verdict": OK | LANDPATTERN | PIN1 | MISFIT, "delta", "m": (dx, dy), "err", "spread", "near", "msg"}"""
    import cpl_check
    bc = centres(board)
    by_num = {}
    for b in board:
        by_num.setdefault(b[0], []).append(b)
    best = None
    for d in (0, 90, 180, 270):
        jc = centres(jlc[d])
        err, info = cpl_check.fit(jc, bc)
        if err is None or info[3] < min(2, len(bc)):
            continue
        mx, my, spread, n = info
        moved = [(num, x + mx, y + my) for num, x, y in jlc[d]]
        landed = sum(any(inside((x, y), b[3]) for b in by_num.get(num, board)) for num, x, y in moved)
        near = max(min(math.hypot(x - b[1], y - b[2]) for b in by_num.get(num, board)) for num, x, y in moved)
        cand = {"delta": d, "m": (mx, my), "err": round(err, 3), "spread": round(spread, 3), "n": n,
                "landed": landed, "pads": len(moved), "near": round(near, 3)}
        if best is None or (-landed, spread) < (-best["landed"], best["spread"]):
            best = cand
    if best is None:
        return {"verdict": "MISFIT", "msg": "no pad numbers in common with JLC's footprint"}
    where = f"JLC's footprint at {best['delta']} deg, offset ({best['m'][0]:+.3f}, {best['m'][1]:+.3f}) mm"
    if best["landed"] == best["pads"]:
        if best["spread"] <= tol:
            return dict(best, verdict="OK", msg=f"{where}, every JLC pad on its pad (pad offsets within "
                                                f"{best['spread']:.3f} mm)")
        return dict(best, verdict="LANDPATTERN", msg=f"{where}, every JLC pad on its pad, pad offsets up to "
                    f"{best['spread']:.3f} mm (another land pattern)")
    # the geometry fits at some turn while the numbers do not: pin 1 would be wrong
    for d in (0, 90, 180, 270):
        jc = [(x, y) for _n, x, y in jlc[d]]
        cx = sum(b[1] for b in board) / len(board) - sum(p[0] for p in jc) / len(jc)
        cy = sum(b[2] for b in board) / len(board) - sum(p[1] for p in jc) / len(jc)
        if jc and all(any(inside((x + cx, y + cy), b[3]) for b in board) for x, y in jc):
            return dict(best, verdict="PIN1", msg=f"JLC's pads land on ours at {d} deg but their NUMBERS differ - pin 1 "
                        "would be wrong (run/cpl_remap.json maps JLC's pad numbers to the board's)")
    return dict(best, verdict="MISFIT", msg=f"JLC's footprint does not fit the board's pads (best at {best['delta']} "
                f"deg: {best['pads'] - best['landed']} of {best['pads']} JLC pads on no pad of theirs, up to "
                f"{best['near']:.2f} mm from its centre) - another package?")


# ---------------------------------------------------------------- inside KiCad: the phases
def ws_paths():
    w = os.environ.get("PCB_WS", "/workspace")
    return w, os.path.join(w, "project", "board.kicad_pcb"), os.path.join(w, "run")


def inside_list(refs):
    import models3d
    _w, pcb, _r = ws_paths()
    fps = models3d.footprints(open(pcb).read())
    lcsc, own = {}, {}
    for _s, _e, block, ref, _f, _n, _m in fps:
        m = re.search(r'\(property "(?:LCSC|LCSC Part|LCSC Part #|JLCPCB Part #)" "([^"]*)"', block)
        if m and m.group(1).strip():
            lcsc[ref] = m.group(1).strip()
        own[ref] = [x[0] for x in models3d.model_settings(block)]
    proj, mdir = os.path.dirname(pcb), models3d.model_dir()
    plan = models3d.plan(pcb)
    missing = [r for r in refs if r not in {p[0] for p in plan}]
    if missing:
        raise SystemExit(f"JLC3D_FAIL: no part {', '.join(missing)} on the board")
    out = []
    for ref, fpid, ent, _src in plan:
        if refs and ref not in refs:
            continue
        if not refs:  # every part still without a model, as models3d check would see it after apply
            if models3d.no_body(fpid):
                continue
            paths_ = [ent["path"]] if ent is not None else own.get(ref, [])
            if any(models3d.resolve(x, proj, mdir) for x in paths_):
                continue
        out.append({"ref": ref, "footprint": fpid, "lcsc": lcsc.get(ref, "")})
    print("JLC3D_LIST " + json.dumps(out))
    return 0


def fmt(v):
    from set_models import _num
    return ",".join(_num(float(x)) for x in v)


def write_map(path, entries):
    """run/models3d.yaml with `ref <REF>:` lines replaced / added (everything else kept)"""
    lines = open(path).read().splitlines() if os.path.exists(path) else [
        "# This board's 3D models (tools/models3d.py apply; release.sh runs it before the renders and the GLB).",
        "# `<footprint name>: <model>` or `ref <REF>: <model> offset=x,y,z rotate=x,y,z  # evidence`.",
    ]
    if not any("tools/jlc3d.py" in ln for ln in lines):
        lines += ["# `ref` lines with ${KIPRJMOD}/3d/jlc_*: JLC's own models (EasyEDA), placed and checked by "
                  "tools/jlc3d.py.",
                  "# Licence: prototype use approved by the owner - ask JLC before using them in production."]
    for ref, line in entries:
        key = f"ref {ref}:"
        idx = [i for i, ln in enumerate(lines) if ln.split("#")[0].strip().startswith(key)]
        if idx:
            lines[idx[0]] = line
            for i in reversed(idx[1:]):
                del lines[i]
        else:
            lines.append(line)
    tmp = path + ".tmp"
    open(tmp, "w").write("\n".join(lines) + "\n")
    os.replace(tmp, path)


def inside_fit():
    import pcbnew
    import model_fit
    import models3d
    w, pcb, run = ws_paths()
    plan = json.load(open(os.path.join(run, "state", "jlc3d_plan.json")))
    proj = os.path.dirname(pcb)
    cache = os.path.join(w, "cache", "jlc3d")
    tol = 0.15
    board = pcbnew.LoadBoard(pcb)
    results, entries = [], []
    for p in plan["parts"]:
        ref, code, fpid = p["ref"], p["code"], p["footprint"]
        res = {"ref": ref, "code": code, "footprint": fpid}
        results.append(res)

        def fail(why):
            res.update(status="FAIL", why=why)
            print(f"JLC3D_FAIL {ref} {code or '-'} {fpid.split(':')[-1]}: {why}", flush=True)
        if not re.fullmatch(r"C\d+", code or ""):
            fail("no LCSC code (the part's lcsc in the netlist, or --code REF=C123456)")
            continue
        ip = os.path.join(cache, code, "info.json")
        if not os.path.exists(ip):
            fail("EasyEDA could not be reached (rate limit or network) - run it again later")
            continue
        info = json.load(open(ip))
        if info.get("error"):
            fail(info["error"] + f" (asked {info.get('fetched', '?')}; --refetch asks again)")
            continue
        # the board's footprint as its library has it, JLC's footprint at each turn
        bfp = model_fit.board_fp(board, ref)
        bpads = []
        for q in bfp.Pads():
            if not q.GetNumber() or q.GetAttribute() == pcbnew.PAD_ATTRIB_NPTH:
                continue
            layer = pcbnew.F_Cu if q.IsOnLayer(pcbnew.F_Cu) else pcbnew.B_Cu
            o = q.GetEffectivePolygon(layer, pcbnew.ERROR_INSIDE).Outline(0)
            poly = [(pcbnew.ToMM(o.CPoint(i).x), pcbnew.ToMM(o.CPoint(i).y)) for i in range(o.PointCount())]
            bpads.append((q.GetNumber(), pcbnew.ToMM(q.GetPosition().x), pcbnew.ToMM(q.GetPosition().y), poly))
        lib = os.path.join(cache, code, "jlc.pretty")
        jfp = pcbnew.FootprintLoad(lib, info["footprint"])
        if jfp is None or not bpads:
            fail(f"JLC's footprint {info['footprint']} could not be loaded" if jfp is None else "the board's footprint has no pads")
            continue
        scratch = pcbnew.BOARD()
        scratch.Add(jfp)
        jfp.SetPosition(pcbnew.VECTOR2I(0, 0))
        remap = p.get("remap") or {}
        jlc = {}
        for d in (0, 90, 180, 270):
            jfp.SetOrientationDegrees(d)
            jlc[d] = [(remap.get(q.GetNumber(), q.GetNumber()), pcbnew.ToMM(q.GetPosition().x),
                       pcbnew.ToMM(q.GetPosition().y)) for q in jfp.Pads()
                      if q.GetNumber() and q.GetAttribute() != pcbnew.PAD_ATTRIB_NPTH]
        mt = match_footprints(jlc, bpads, tol)
        res["match"] = {k: mt[k] for k in ("verdict", "delta", "m", "err", "spread", "near", "msg") if k in mt}
        if mt["verdict"] not in ("OK", "LANDPATTERN"):
            fail(f"{mt['verdict']}: {mt['msg']}")
            continue
        # the model: on JLC's footprint, then carried onto ours
        off_j, rot_j = model_in_jlc_footprint(info, obj_vertices(os.path.join(cache, code, "model.obj")))
        off, rot = to_board_footprint(off_j, rot_j, mt["delta"], mt["m"])
        tries = [(k, os.path.join(cache, code, f)) for k, f, have in (("STEP", "model.step", info.get("step")),
                                                                      ("WRL", "model.wrl", info.get("wrl"))) if have]
        chosen, notes = None, []
        for kind, src in tries:
            fit = model_fit.measure(pcbnew.FOOTPRINT(bfp), src, tuple(off), rot,
                                    render=os.path.join(run, "out", f"jlc3d_{ref}"))
            if fit["verdict"] != "FIT_FAIL":
                chosen = (kind, src, fit)
                break
            notes.append(f"{kind} {fit['verdict']}: {fit['summary']}")
        res["tries"] = notes
        if chosen is None:
            fail("refused, the model does not fit: " + " | ".join(notes))
            continue
        kind, src, fit = chosen
        ext = ".step" if kind == "STEP" else ".wrl"
        rel = f"3d/jlc_{code}{ext}"
        path = "${KIPRJMOD}/" + rel
        numbers = (f"{fit['verdict']} off {fit['off']:.3f} over {fit['over']:.3f} bottom {fit['bottom']:+.3f}"
                   + (f", {len(fit['empty'])} pad(s) without a terminal" if fit["empty"] else "")
                   + (f", {fit['stray']} stray terminal(s)" if fit["stray"] else ""))
        why = (f"JLC3D {code} {info['model']} ({kind}); JLC footprint at {mt['delta']} deg "
               f"({mt['m'][0]:+.2f},{mt['m'][1]:+.2f}) mm, pad offsets <= {mt['spread']:.2f} mm"
               + (" (land pattern)" if mt["verdict"] == "LANDPATTERN" else "") + f"; {numbers}; "
               f"{time.strftime('%Y-%m-%d')}; {LICENCE}")
        line = f"ref {ref}: {path} offset={fmt(off)} rotate={fmt(rot)}  # {why}"
        res.update(status="WARN" if fit["verdict"] == "FIT_WARN" else "OK", model=path, kind=kind,
                   offset=[round(float(v), 4) for v in off], rotate=list(rot), fit={k: fit[k] for k in
                   ("verdict", "summary", "off", "over", "bottom", "empty", "stray", "height", "terminals")})
        if not plan.get("dry_run"):
            os.makedirs(os.path.join(proj, "3d"), exist_ok=True)
            dst = os.path.join(proj, rel)
            if not os.path.exists(dst) or open(dst, "rb").read() != open(src, "rb").read():
                shutil.copyfile(src, dst)
            for other in (".step", ".wrl"):  # one file per code: a STEP beside a WRL of the same name would
                stale = os.path.join(proj, f"3d/jlc_{code}{other}")  # replace it in kicad-cli --subst-models
                if other != ext and os.path.exists(stale):
                    os.remove(stale)
            entries.append((ref, line))
        tag = "JLC3D_OK" if res["status"] == "OK" else "JLC3D_WARN"
        extra = f" ({'; '.join(notes)})" if notes else ""
        res["renders"] = [os.path.relpath(x, w) for x in fit.get("renders", [])]
        print(f"{tag} {ref} {code} {fpid.split(':')[-1]} {kind} {numbers}; {mt['msg']}{extra}"
              + ("" if fit["verdict"] == "FIT_OK" else f" | {fit['summary']}")
              + (f"; look: run/out/jlc3d_{ref}_{{top,iso}}.png" if fit.get("renders") else ""), flush=True)
    if entries:
        write_map(os.path.join(run, "models3d.yaml"), entries)
        if plan.get("apply", True):
            models3d.apply(pcb)
    os.makedirs(os.path.join(run, "out"), exist_ok=True)
    json.dump(results, open(os.path.join(run, "out", "jlc3d.json"), "w"), indent=1)
    ok = [r["ref"] for r in results if r.get("status") == "OK"]
    warn = [r["ref"] for r in results if r.get("status") == "WARN"]
    bad = [r["ref"] for r in results if r.get("status") == "FAIL"]
    what = "would be set" if plan.get("dry_run") else "set"
    print(f"JLC3D_SUMMARY: {len(results)} part(s): {len(ok) + len(warn)} {what}"
          + (f" ({', '.join(ok + warn)}" + (f"; {len(warn)} with a fit warning: {', '.join(warn)}" if warn else "") + ")"
             if ok or warn else "")
          + (f", {len(bad)} failed ({', '.join(bad)})" if bad else "")
          + ("; JLC's models are for prototypes - ask JLC before production" if ok or warn else ""))
    return 1 if bad else 0


def main():
    if len(sys.argv) > 1 and sys.argv[1] == "--fetch-into":  # the download, in a Python with easyeda2kicad
        args = sys.argv[3:]
        refetch = "--refetch" in args
        fetch_into(sys.argv[2], [c for c in args if c != "--refetch"], refetch)
        return 0  # a code that failed has no info.json: the fit phase reports it
    if len(sys.argv) > 2 and sys.argv[1] == "--inside":
        return inside_list(sys.argv[3:]) if sys.argv[2] == "list" else inside_fit()
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("board")
    ap.add_argument("refs", nargs="*")
    ap.add_argument("--code", action="append", default=[], help="REF=C123456: the part's LCSC code")
    ap.add_argument("--dry-run", action="store_true")
    ap.add_argument("--no-apply", action="store_true")
    ap.add_argument("--refetch", action="store_true")
    return host(ap.parse_args())


if __name__ == "__main__":
    sys.exit(main())
