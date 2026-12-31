#!/usr/bin/env python3
"""MCP server for pcb-workbench: boards, parts, nets, pictures, the gate, routing and releases as tools for agents.

  .venv/bin/python tools/pcbw_mcp.py          # stdio; registered for Claude Code in .mcp.json (docs/agents.md)

Runs on the machine with the checkout. Reading a board needs no KiCad (tools/boardq.py); KiCad steps go through
bin/kicad (Docker image, this machine's KiCad, or the remote set in .pcbw.env - tools/ws.sh); long work runs as jobs
(tools/jobs.py: one heavy job at a time, cancel stops it everywhere). Everything here is also a command line tool.
"""
import base64, glob, json, os, re, shlex, subprocess, sys, tempfile, time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import boardq  # noqa: E402
import drc_rules  # noqa: E402
import drc_summary  # noqa: E402
import jobs  # noqa: E402
from mcp.server.mcpserver import Image, MCPServer  # noqa: E402
from mcp.types import ToolAnnotations  # noqa: E402

WB = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
RO = ToolAnnotations(read_only_hint=True, destructive_hint=False, idempotent_hint=True, open_world_hint=False)
JOB = ToolAnnotations(read_only_hint=False, destructive_hint=False, idempotent_hint=False, open_world_hint=False)

server = MCPServer(
    name="pcb-workbench",
    instructions=(
        "PCB design workbench (KiCad boards built by scripts, JLCPCB as fab). Start with list_boards, then board_summary; "
        "read_doc('AGENT_GUIDE') for the workflow, read_doc('board:<b>/DEVELOPMENT') for how a board came about. "
        "Look before you change: find_parts / net_info / render_board answer most questions without KiCad. "
        "Long work (place_board, route_board, check_board, release_board, run_in_workspace) runs as a job: poll "
        "job_status (with wait_s), read job_log, cancel_job if it goes wrong. One heavy job at a time. Never edit "
        ".kicad_pcb / .kicad_sch by hand: change the generator or build script and rebuild."
        " Publishing (release_board with publish=True) is outward-facing: ask the user first."
    ),
)


def _board(board):
    b = board.strip().rstrip("/")
    for cand in (b, os.path.join("boards", b), os.path.join(WB, b), os.path.join(WB, "boards", b)):
        p = cand if os.path.isabs(cand) else os.path.join(WB, cand)
        if os.path.isfile(os.path.join(p, "project", "board.kicad_pcb")):
            return os.path.realpath(p)
    raise ValueError(f"no board {board!r} (list_boards shows them)")


def _rel(p):
    return os.path.relpath(p, WB)


def _run(cmd, timeout=600):
    r = subprocess.run(cmd, cwd=WB, capture_output=True, text=True, timeout=timeout)
    if r.returncode != 0:
        raise RuntimeError(f"{' '.join(cmd[:4])}... failed ({r.returncode}):\n{(r.stdout + r.stderr)[-2000:]}")
    return r.stdout


def _board_file(bd, which):
    """the .kicad_pcb to read: 'project' (the board), 'prerouting' (placed, unrouted), or a routing run tag ('t28')"""
    if which in ("", "project"):
        return os.path.join(bd, "project", "board.kicad_pcb")
    name = "board_prerouting.kicad_pcb" if which == "prerouting" else f"routed_{which}.kicad_pcb"
    rel = os.path.join(_rel(bd), "run", "state", name)
    subprocess.run([os.path.join(WB, "tools", "ws.sh"), "pull", rel], cwd=WB, capture_output=True)  # if it lives remote
    p = os.path.join(WB, rel)
    if not os.path.exists(p):
        raise ValueError(f"no {rel}")
    return p


def _gate(bd):
    p = os.path.join(bd, "run", "out", "check_summary.jsonl")
    if not os.path.exists(p):
        return None
    steps = [json.loads(l) for l in open(p) if l.strip()]
    return {"all_ok": all(s["ok"] for s in steps), "age_h": round((time.time() - os.path.getmtime(p)) / 3600, 1),
            "steps": [{"step": s["step"], "ok": s["ok"], "status": s["status"]} for s in steps]}


# ------------------------------------------------------------------------------------------------ reading
@server.tool(annotations=RO)
def list_boards() -> list[dict]:
    """Every board in the workbench: KiCad version, size of the design, last gate result, docs present."""
    out = []
    for p in sorted(glob.glob(os.path.join(WB, "boards", "*", "project", "board.kicad_pcb"))):
        bd = os.path.dirname(os.path.dirname(p))
        head = open(p).read(4000)
        m = re.search(r'\(generator_version "([^"]+)"', head)
        txt = open(p).read()
        g = _gate(bd)
        out.append({"board": os.path.basename(bd), "kicad": m.group(1) if m else "?", "parts": txt.count("\n\t(footprint "),
                    "gate": None if g is None else ("CHECK_OK" if g["all_ok"] else "failing"), "gate_age_h": g and g["age_h"],
                    "docs": [os.path.basename(d) for d in sorted(glob.glob(os.path.join(bd, "*.md")))]})
    return out


@server.tool(annotations=RO)
def board_summary(board: str) -> dict:
    """One board at a glance: size, layers, parts, nets, copper; the last gate result (bin/check) step by step; which
    order/share outputs are older than the board file (stale - tools/release.sh regenerates them); the README's status."""
    bd = _board(board)
    b = boardq.load(bd)
    pcb = os.path.join(bd, "project", "board.kicad_pcb")
    stale = {}
    for f in ("gerbers_jlcpcb.zip", "bom_jlc.csv", "cpl_jlc.csv", "schematic.pdf", "board.glb", "render_top.png"):
        q = os.path.join(bd, "run", "out", f)
        stale[f] = "missing" if not os.path.exists(q) else ("stale" if os.path.getmtime(q) < os.path.getmtime(pcb) else "ok")
    status = ""
    rd = os.path.join(bd, "README.md")
    if os.path.exists(rd):
        m = re.search(r"^## Status.*?\n(.*?)(?=\n## |\Z)", open(rd).read(), re.S | re.M)
        status = (m.group(1).strip() if m else "")[:1800]
    return {"board": os.path.basename(bd), **boardq.summary(b), "gate": _gate(bd), "outputs": stale, "readme_status": status}


@server.tool(annotations=RO)
def find_parts(board: str, pattern: str = "*", limit: int = 200) -> list[dict]:
    """Parts whose reference, value or footprint matches a glob ('U*', 'C1?', '*QFN*', '100n'): position (mm), rotation,
    side, and the net on every pad."""
    return boardq.parts(boardq.load(_board(board)), pattern)[:limit]


@server.tool(annotations=RO)
def list_nets(board: str, pattern: str = "*", limit: int = 400) -> list[dict]:
    """Nets matching a glob, with their pad count and routed track length (mm)."""
    return boardq.nets(boardq.load(_board(board)), pattern)[:limit]


@server.tool(annotations=RO)
def net_info(board: str, net: str, file: str = "project") -> dict:
    """One net: its pads (part, pin, position, layers), track length per layer, vias, plane layers.
    file: 'project' (the board), 'prerouting', or a routing run tag such as 't28'."""
    bd = _board(board)
    return boardq.net(boardq.load(_board_file(bd, file)), net)


@server.tool(annotations=RO, structured_output=False)
def render_board(board: str, x0: float | None = None, y0: float | None = None, x1: float | None = None,
                 y1: float | None = None, layers: list[str] | None = None, highlight_nets: list[str] | None = None,
                 px: int = 1200, file: str = "project") -> list:
    """A picture of the board's copper (no KiCad needed): the whole board with 1.5 mm around it, or the box x0,y0-x1,y1
    in mm (KiCad's frame, y down; board_summary gives the bbox). Drawn like the site's live preview: F.Cu red on top,
    inner layers dimmer, B.Cu blue at the bottom, tracks at their width with round ends and corners, arcs, pads in their
    shapes (through-hole pads gold), zones faint, vias as rings, anti-aliased; highlight_nets in yellow. layers limits
    what is drawn (e.g. ['F.Cu']).
    file: 'project', 'prerouting', or a routing run tag ('t28')."""
    bd = _board(board)
    b = boardq.load(_board_file(bd, file))
    box = (x0, y0, x1, y1) if None not in (x0, y0, x1, y1) else None
    with tempfile.NamedTemporaryFile(suffix=".png") as f:
        w, h = boardq.render(b, f.name, box, layers, highlight_nets or [], max(200, min(px, 3000)))
        data = open(f.name, "rb").read()
    x0_, y0_, x1_, y1_ = box or boardq.frame(boardq.bbox(b))
    return [f"{os.path.basename(bd)} {file}: box ({x0_:.2f}, {y0_:.2f}) - ({x1_:.2f}, {y1_:.2f}) mm, {w}x{h} px, "
            f"{w / (x1_ - x0_):.1f} px/mm", Image(data=data, format="png")]


@server.tool(annotations=RO, structured_output=False)
def render_3d(board: str, view: str = "iso") -> list:
    """KiCad's 3D render of the board with its parts' models: view 'iso', 'top' or 'bottom' (needs KiCad; ~10-30 s)."""
    if view not in ("iso", "top", "bottom"):
        raise ValueError("view: iso, top or bottom")
    bd = _board(board)
    _run([os.path.join(WB, "bin", "kicad"), bd, "bash", "/workspace/wb/render3d.sh", view, "mcp_render"], timeout=300)
    rel = os.path.join(_rel(bd), "run", "out", f"mcp_render_{view}.png")
    subprocess.run([os.path.join(WB, "tools", "ws.sh"), "pull", rel], cwd=WB, capture_output=True)
    return [f"{os.path.basename(bd)}: KiCad 3D render, {view}", Image(path=os.path.join(WB, rel))]


@server.tool(annotations=RO)
def drc(board: str, file: str = "project", limit: int = 40) -> dict:
    """KiCad's design-rule check: violations by type and severity, unconnected items, the open nets (net -> how many
    unconnected items), and the first `limit` violations / unconnected items with positions (mm).
    file 'project' runs KiCad on the board now (~10-60 s); a routing run tag ('t28') reads that run's report
    (run/state/drc_<tag>.json, written by the routing flow) without KiCad."""
    bd = _board(board)
    if file in ("", "project"):
        drc_rules.apply(os.path.join(bd, "project", "board.kicad_pro"), create=True)  # silk overlaps: errors, as in the gate
        _run([os.path.join(WB, "bin", "kicad"), bd, "kicad-cli", "pcb", "drc", "--format", "json", "--severity-all",
              "-o", "/workspace/run/out/drc_mcp.json", "/workspace/project/board.kicad_pcb"], timeout=600)
        rel = os.path.join(_rel(bd), "run", "out", "drc_mcp.json")
    else:
        if not re.fullmatch(r"[A-Za-z0-9_.-]+", file):
            raise ValueError("file: 'project' or a routing run tag")
        rel = os.path.join(_rel(bd), "run", "state", f"drc_{file}.json")
    subprocess.run([os.path.join(WB, "tools", "ws.sh"), "pull", rel], cwd=WB, capture_output=True)
    if not os.path.exists(os.path.join(WB, rel)):
        raise ValueError(f"no {rel} (the run has not reached its DRC step yet?)")
    d = json.load(open(os.path.join(WB, rel)))
    s = drc_summary.summarize(d, limit, ["unconnected"])
    s["first_violations"] = [drc_summary.item(v) for v in d.get("violations", [])[:limit]]
    s["first_unconnected"] = s.pop("items", {}).get("unconnected", [])
    s["report"] = rel
    return s


@server.tool(annotations=RO)
def length_check(board: str) -> dict:
    """Lengths, pair skew and impedance widths of the board (the gate's lencheck step; needs KiCad, ~10 s): every
    differential channel's P/N lengths and skew against its class limit (run/routes.yaml), tracks of a pair whose width
    is not the class width (= wrong impedance), and length matching against a reference (DDR against the reference design's copper)."""
    bd = _board(board)
    r = subprocess.run([os.path.join(WB, "bin", "kicad"), bd, "python3", "/workspace/wb/lencheck.py", "--json"],
                       cwd=WB, capture_output=True, text=True, timeout=600)
    out = r.stdout
    if r.returncode not in (0, 1) or "{" not in out:
        raise RuntimeError(f"lencheck failed ({r.returncode}):\n{(r.stdout + r.stderr)[-2000:]}")
    return json.loads(out[out.index("{"):out.rindex("}") + 1])


@server.tool(annotations=RO)
def gate_status(board: str) -> dict:
    """The last result of the pre-order gate (bin/check) for a board, step by step, and how old it is. Run check_board
    for a fresh one."""
    g = _gate(_board(board))
    return g or {"error": "no gate result yet - run check_board"}


# name -> where it is: docs/<file>, or knowhow/<file>; any other docs/<name>.md or <name>.md of the checkout is read
# by its name too
DOCS = {"AGENT_GUIDE": "AGENT_GUIDE.md", "pcbr": "pcbr.md",
        "release": "release.md", "router": "pcbr.md", "placement": "placement.md",
        "schematic": "schematic.md", "part-spec-format": "part-spec-format.md", "README": ("README.md",),
        "rules": ("knowhow/rules.md",)}


def _doc_path(name):
    where = DOCS[name]
    for rel in where if isinstance(where, tuple) else (f"docs/{where}", f"knowhow/{where}"):
        if os.path.exists(os.path.join(WB, rel)):
            return os.path.join(WB, rel)
    raise ValueError(f"{name}: not in this checkout")


@server.tool(annotations=RO)
def read_doc(name: str, offset: int = 0, length: int = 40000) -> str:
    """A workbench document: rules (how to design a board here, step by step - where the checkout has it),
    AGENT_GUIDE (workflow + lessons), pcbr (routing and diagnostics), release (order files), router (alias for pcbr),
    placement, schematic, part-spec-format, README; or a board's: 'board:<board>/<FILE>' e.g. 'board:usb-uart/DEVELOPMENT',
    'board:usb-uart/README'. Long files come in pieces: offset/length in characters."""
    if name.startswith("board:"):
        b, _, f = name[6:].partition("/")
        p = os.path.join(_board(b), (f or "README") + ("" if f.endswith(".md") else ".md"))
    elif name in DOCS:
        p = _doc_path(name)
    elif re.fullmatch(r"[A-Za-z0-9_-]+", name) and any(
            os.path.exists(p := os.path.join(WB, rel)) for rel in (f"docs/{name}.md", f"{name}.md")):
        pass
    else:
        raise ValueError(f"unknown doc {name!r}: {', '.join(DOCS)} or board:<b>/<FILE>")
    txt = open(p).read()
    part = txt[offset:offset + length]
    more = f"\n\n[... {len(txt) - offset - length} more characters: read_doc({name!r}, offset={offset + length})]" \
        if offset + length < len(txt) else ""
    return part + more


# ------------------------------------------------------------------------------------------------ jobs
def _job(cmd, label, board, heavy=True):
    try:
        m = jobs.start(cmd, label, board, heavy)
    except jobs.Busy as e:
        raise RuntimeError(str(e)) from None
    return {"job": m["id"], "label": m["label"], "hint": "job_status(job, wait_s=...) to follow it, job_log for the output"}


ROUTERS = {"pcbr": "pcbr/target/release/pcbr"}
ROUTE_DOC = (
    "Route a placed board as a job: tools/pcbr_flow.sh (export, spec, route, apply, refill, KiCad's DRC and clean-up) "
    "with pcbr, the workbench's router (read_doc('pcbr')). "
    "tag names the run ('t29'): outputs run/state/*_<tag>.* (routed_<tag>.kicad_pcb, drc_<tag>.json, pcbr_<tag>.log = "
    "the router's log). params override spec settings (pcbr.py spec --set: {'via_cost': 2}). "
    "stop_after '0' | '0b' | '0c' stops after pair plans, pair tracks or fan-outs respectively. "
    "eco_from: a routed board of this board (path in the board, e.g. 'project/board.kicad_pcb') - only what changed "
    "against it is routed again (moved parts' nets, eco_nets, pair channels), every other net keeps its copper. "
    "Follow with job_status, route_progress; look with render_board(file=tag); adopt a clean run with promote_run.")


@server.tool(annotations=JOB, description=ROUTE_DOC)
def route_board(board: str, tag: str, params: dict | None = None,
                stop_after: str | None = None,
                eco_from: str | None = None, eco_nets: list[str] | None = None, router: str = "pcbr") -> dict:
    bd = _board(board)
    if router not in ROUTERS:
        raise ValueError(f"router: {' or '.join(ROUTERS)}")
    if not re.fullmatch(r"[A-Za-z0-9_.-]+", tag):
        raise ValueError("tag: letters, digits, _ . -")
    if not os.path.exists(os.path.join(bd, "run", "state", "board_prerouting.kicad_pcb")):
        raise ValueError("no run/state/board_prerouting.kicad_pcb (the placed board): build it first, or route the "
                         "committed board from scratch with tools/pcbr_regress.py")
    eco = ""
    if eco_from:
        if not re.fullmatch(r"[A-Za-z0-9_./-]+", eco_from) or ".." in eco_from or not os.path.exists(os.path.join(bd, eco_from)):
            raise ValueError(f"eco_from: no {eco_from} in the board")
        nets = " ".join(eco_nets or [])
        if not re.fullmatch(r"[A-Za-z0-9_+~./ -]*", nets):
            raise ValueError("eco_nets: net names only")
        eco = f"PCBR_ECO_FROM={eco_from} " + (f"PCBR_ECO_NETS={shlex.quote(nets)} " if nets else "")
    sets = " ".join(shlex.quote(f"{k}={json.dumps(v) if not isinstance(v, str) else v}") for k, v in (params or {}).items())
    setarg = f" --set {sets}" if sets else ""
    prebuilt = os.environ.get("PCBR_BIN")
    binary = shlex.quote(prebuilt) if prebuilt else f'"$R/{ROUTERS[router]}"'
    inner = f'{eco}PCBR_BIN={binary} bash "$R/tools/pcbr_flow.sh" {tag}{setarg}'
    label = f"route {os.path.basename(bd)} {tag}"
    if stop_after:
        if stop_after not in ("0", "0b", "0c"):
            raise ValueError("stop_after: 0, 0b or 0c")
        inner = (f'cd "$PCB_WS" && "$KPY" wb/board_export.py run/state/board_prerouting.kicad_pcb run/state/model.json '
                 f'2>/dev/null | tail -1 && "$KPY" wb/pcbr.py spec . run/state/model.json run/state/spec_{tag}.json{setarg} '
                 f'&& PCBR_STOP_AFTER={stop_after} {binary} run/state/model.json '
                 f'run/state/spec_{tag}.json run/state/solution_{tag}.json 2> run/state/pcbr_{tag}.log && '
                 f'grep -E "phase|skew|negotiation end|PCBR" run/state/pcbr_{tag}.log | cut -c1-300')
        label += f" stop {stop_after}"
    rel = _rel(bd)
    extra = f" {rel}/{eco_from}" if eco_from else ""
    build = "" if prebuilt else f"cd $R/{router} && cargo build --release -q && "
    script = (f"tools/ws.sh push {'' if prebuilt else f'{router}/src {router}/Cargo.toml {router}/Cargo.lock '}tools "
              f"{rel}/run/routes.yaml {rel}/run/state/board_prerouting.kicad_pcb{extra} && "
              f"tools/ws.sh run {rel} {shlex.quote(build + inner)}")
    return _job(["bash", "-c", script], label, os.path.basename(bd))


@server.tool(annotations=RO)
def route_progress(board: str, tag: str, lines: int = 40) -> dict:
    """The router's own log of run <tag> (pcbr): pairs and skew, fan-outs, negotiation rounds, the result."""
    bd = _board(board)
    rel = os.path.join(_rel(bd), "run", "state", f"pcbr_{tag}.log")
    subprocess.run([os.path.join(WB, "tools", "ws.sh"), "pull", rel], cwd=WB, capture_output=True)
    p = os.path.join(WB, rel)
    if not os.path.exists(p):
        return {"error": f"no {rel} yet"}
    ls = open(p, errors="replace").read().splitlines()
    key = [l for l in ls if re.search(r"phase|skew|channel|pair |fan-outs|stitch|need routing|kept:|rescue|repair round|"
                                      r"end game|self-check|without|negotiation end|legalize|rip-up|PCBR_DONE|time limit", l)]
    iters = [l for l in ls if re.search(r"(?<!repair )\b(iter|round) +\d+:", l)]  # negotiation rounds (pcbr: iter)
    return {"key_lines": [l[:300] for l in key[-lines:]], "last_rounds": [l[:220] for l in iters[-3:]],
            "done": any("PCBR_DONE" in l for l in ls)}


@server.tool(annotations=JOB)
def place_board(board: str, seeds: str = "1,2,3,4,5,6", quick: int = 2, apply: bool = False,
                route_search: bool = False, parallel: int = 2) -> dict:
    """Place the board's parts automatically and route each placement, as a job (tools/autoplace.py,
    read_doc('placement')): derives the placement rules, anneals one placement per seed with pcbplace, ranks the
    placements by a quick pcbr route (quick: how many of the best then get the whole routing flow, plus the
    current placement), and reports run/out/autoplace.md with pictures of the winner. Parts the user or the build
    placed by hand (connectors, locked parts, run/user_placement.yaml) stay fixed. apply=True copies the winner's routed
    board to project/board.kicad_pcb (backup in run/state/place/). route_search: route inside the placer's search
    (slower, better on dense boards). Needs a built board (project/board.kicad_pcb with its parts)."""
    bd = _board(board)
    if not re.fullmatch(r"\d+(,\d+)*", seeds):
        raise ValueError("seeds: comma-separated numbers, e.g. '1,2,3'")
    args = f"--router pcbr --seeds {seeds} --quick {max(0, int(quick))} --parallel {max(1, int(parallel))}"
    args += (" --apply" if apply else "") + (" --route-search" if route_search else "")
    rel = _rel(bd)
    script = f"tools/ws.sh push {rel} tools specs && tools/ws.sh run {rel} {shlex.quote(f'cd $PCB_WS && $KPY wb/autoplace.py {args}')}"
    return _job(["bash", "-c", script], f"place {os.path.basename(bd)}" + (" apply" if apply else ""), os.path.basename(bd))


@server.tool(annotations=ToolAnnotations(read_only_hint=True, destructive_hint=False, idempotent_hint=True,
                                         open_world_hint=True))
def search_parts(query: str = "", codes: list[str] | None = None) -> str:
    """JLC / LCSC parts (tools/parts.py, no API key): query = a keyword or MPN searched in JLC's library, or codes =
    LCSC C-numbers looked up in both stock pools (JLC's assembly pool: what a PCBA order uses; LCSC's warehouse),
    with price breaks, package and datasheet URL. Answers are cached for 6 h; ask once per BOM line, not in loops."""
    cmd = [sys.executable, "tools/parts.py"]
    if codes:
        for c in codes:
            if not re.fullmatch(r"C\d+", c.strip().upper()):
                raise ValueError(f"codes: LCSC numbers such as C123456 ({c!r})")
        cmd += [c.strip().upper() for c in codes]
    elif query.strip():
        cmd += ["--search", query.strip()[:80]]
    else:
        raise ValueError("query or codes")
    return _run(cmd, timeout=180)[-30000:]


@server.tool(annotations=ToolAnnotations(read_only_hint=False, destructive_hint=False, idempotent_hint=True,
                                         open_world_hint=True))
def fetch_datasheet(part: str, board: str | None = None, grep: str | None = None, url: str | None = None) -> str:
    """A part's datasheet (tools/fetch_datasheet.py): by LCSC C-number or MPN (resolved through JLC's search), or from
    url (a vendor's direct PDF link). The PDF and its extracted text go to the cache; with board, also into the board's
    research/ (and the spec's `source:` line is printed: file + sha256 + url). grep: a regular expression searched in
    the text (with context) - the way to quote limits and rules into specs/parts/<mpn>.yaml."""
    if not re.fullmatch(r"[A-Za-z0-9_.+/#-]{2,80}", part.strip()):
        raise ValueError("part: an LCSC number or an MPN")
    cmd = [sys.executable, "tools/fetch_datasheet.py", part.strip()]
    if board:
        cmd += ["--board", _rel(_board(board))]
    if grep:
        cmd += ["--grep", grep[:200]]
    if url:
        if not re.fullmatch(r"https?://\S{4,500}", url):
            raise ValueError("url: an http(s) link")
        cmd += ["--url", url]
    return _run(cmd, timeout=300)[-30000:]


@server.tool(annotations=JOB)
def check_board(board: str, skip_stock: bool = False) -> dict:
    """The pre-order gate (bin/check: voltage-domain ERC, netlist audit, DRC, lengths/skew, power loops, placement rules,
    JLC placement emulation, JLC stock, part values against the ordered parts) as a job; ends with CHECK_OK or CHECK_FAIL. gate_status reads the result."""
    bd = _board(board)
    return _job(["bin/check", _rel(bd)] + (["--skip-stock"] if skip_stock else []), f"check {os.path.basename(bd)}",
                os.path.basename(bd))


@server.tool(annotations=ToolAnnotations(read_only_hint=False, destructive_hint=False, idempotent_hint=True,
                                         open_world_hint=True))
def jlc_3d_models(board: str, refs: list[str] | None = None, codes: dict[str, str] | None = None,
                  dry_run: bool = False) -> dict:
    """JLC's own 3D models (EasyEDA's, as JLC's assembly preview shows them) for parts that have no model, as a job
    (tools/jlc3d.py; ~5-10 s per part): downloads the model by LCSC code, places it on the board's footprint by
    matching JLC's footprint to it pad by pad, checks it with model_fit (FIT_FAIL is refused), copies it into the
    board (project/3d/jlc_<code>.step), writes `ref <REF>:` lines to run/models3d.yaml and sets it on the board.
    refs: those parts (default: every part still without a model after the stand-ins); codes: {ref: 'C123456'} where
    the netlist has no LCSC code; dry_run: report only. Output per part JLC3D_OK / JLC3D_WARN (set, with model_fit's
    numbers) / JLC3D_FAIL (why), then JLC3D_SUMMARY; close-ups in run/out/jlc3d_<REF>_{top,iso}.png - look at them.
    For parts the workbench's stand-ins (specs/models3d.yaml) do not cover; JLC's models are for prototypes (the
    licence for production use is to be cleared with JLC)."""
    bd = _board(board)
    for r in refs or []:
        if not re.fullmatch(r"[A-Za-z0-9_+-]+", r):
            raise ValueError(f"refs: part references only ({r!r})")
    cmd = [sys.executable, "tools/jlc3d.py", _rel(bd)] + list(refs or [])
    for r, c in (codes or {}).items():
        if not re.fullmatch(r"[A-Za-z0-9_+-]+", r) or not re.fullmatch(r"C\d+", c.strip().upper()):
            raise ValueError(f"codes: {{ref: 'C123456'}} ({r!r}: {c!r})")
        cmd += ["--code", f"{r}={c.strip().upper()}"]
    if dry_run:
        cmd.append("--dry-run")
    return _job(cmd, f"jlc 3d {os.path.basename(bd)}" + (f" {' '.join(refs)}" if refs else "") + (" dry" if dry_run else ""),
                os.path.basename(bd))


RELEASE_DOC = (
    "Regenerate every order output (BOM, pick & place, Gerbers + drill, schematic PDF, renders, 3D model) and run the "
    "gate (tools/release.sh, read_doc('release')) as a job."
    + (" It also builds the share page; publish=True publishes it under its link"
       if os.path.exists(os.path.join(WB, "tools", "share.py"))
       else " publish=True runs the checkout's publishing release steps (tools/release.d/)")
    + " - outward-facing: only after the user said so."
)


@server.tool(annotations=ToolAnnotations(read_only_hint=False, destructive_hint=False, idempotent_hint=False,
                                         open_world_hint=True), description=RELEASE_DOC)
def release_board(board: str,
                  publish: bool = False) -> dict:
    bd = _board(board)
    return _job(["tools/release.sh", _rel(bd)] + (["--publish"] if publish else []),
                f"release {os.path.basename(bd)}" + (" publish" if publish else ""), os.path.basename(bd))


@server.tool(annotations=ToolAnnotations(read_only_hint=False, destructive_hint=True, idempotent_hint=False,
                                         open_world_hint=False))
def run_in_workspace(board: str, command: str, heavy: bool = True) -> dict:
    """Run a shell command as a job in the board's KiCad workspace (tools/ws.sh: $PCB_WS = the board's project/run/
    tools/specs, $KPY = KiCad's python, $KCLI = kicad-cli, $R = the checkout) - e.g. the placement build
    '$KPY run/build_pcb.py' (from cd "$PCB_WS"). For scripted steps only: never edit board files by hand."""
    bd = _board(board)
    rel = _rel(bd)
    script = f"tools/ws.sh push {rel} tools specs && tools/ws.sh run {rel} {shlex.quote(command)}"
    return _job(["bash", "-c", script], f"run {os.path.basename(bd)}: {command[:60]}", os.path.basename(bd), heavy)


@server.tool(annotations=RO)
def job_status(job: str, wait_s: float = 0) -> dict:
    """A job's state (running / done / failed / cancelled / lost), exit code, runtime, the important lines (OK/FAIL
    markers, results) and the last lines. wait_s (<= 300) blocks until the job ends or the time is up."""
    return jobs.status(job, min(max(wait_s, 0), 300))


@server.tool(annotations=RO)
def job_log(job: str, lines: int = 80, grep: str | None = None) -> list[str]:
    """The last `lines` lines of a job's output, optionally only those matching the regex `grep`."""
    return jobs.log(job, lines, grep)


@server.tool(annotations=RO)
def list_jobs(limit: int = 20) -> list[dict]:
    """Recent jobs with their state."""
    return jobs.jobs(limit)


@server.tool(annotations=ToolAnnotations(read_only_hint=False, destructive_hint=True, idempotent_hint=True,
                                         open_world_hint=False))
def cancel_job(job: str) -> dict:
    """Stop a running job and everything it started (also on a remote machine). Its partial outputs stay."""
    return jobs.cancel(job)


@server.tool(annotations=ToolAnnotations(read_only_hint=False, destructive_hint=True, idempotent_hint=True,
                                         open_world_hint=False))
def promote_run(board: str, tag: str) -> dict:
    """Make routing run <tag> the board: copies run/state/routed_<tag>.kicad_pcb/.kicad_pro to project/ and sets the
    3D models (tools/models3d.py apply: the workbench's stand-ins + run/models3d.yaml). Do it only for a run whose DRC
    and checks are clean; commit afterwards."""
    bd = _board(board)
    rel = _rel(bd)
    cmd = (f'cd "$PCB_WS" && cp run/state/routed_{tag}.kicad_pcb project/board.kicad_pcb && '
           f'cp run/state/routed_{tag}.kicad_pro project/board.kicad_pro && '
           f'"$KPY" "$R/tools/models3d.py" apply project/board.kicad_pcb')
    _run([os.path.join(WB, "tools", "ws.sh"), "run", rel, cmd], timeout=300)
    subprocess.run([os.path.join(WB, "tools", "ws.sh"), "pull", f"{rel}/project"], cwd=WB, capture_output=True)
    return {"board": os.path.basename(bd), "promoted": tag, **boardq.summary(boardq.load(bd))}


def main():
    server.run("stdio")


if __name__ == "__main__":
    main()
