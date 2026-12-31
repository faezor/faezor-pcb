#!/usr/bin/env python3
"""Functional safety ("ASIL D parts"): a board's parts against what their own documents say about ISO 26262 and AEC-Q.

  safetycheck.py boards/<b>                  report to stdout and run/out/safety_report.md; exit 1 on errors
  safetycheck.py boards/<b> --active         exit 0 when the board asks for this check (erc.yaml), else 1 (bin/check)
  safetycheck.py --spec <spec.yaml> [boards/<b>]   one spec's `safety:` block (its quotes against its PDF)

The mode is a line in the board's erc.yaml:   functional_safety: asil_d
faezor.ai writes it from the board's "ASIL D parts" setting (and keeps it in step before and after every run); in
the repo, write it yourself. Without it (or `functional_safety: none`) bin/check skips this step. Any other value is an
error (SAFETY_MODE) - a typo must not switch the check off.

What it checks - only what the parts' own documents say, quoted (docs/part-spec-format.md, "Functional safety"). It
knows no chip families: the designer declares each part's role in its spec's `safety:` block (or per board in erc.yaml
`safety_roles: {U3: safety}`) and quotes the vendor's statements; tools/speccheck.py checks every quote against the PDF.
  SAFETY_ASIL:<ref>    the microcontroller (role mcu) or an IC that carries a safety function (role safety) has no
                       quoted claim that it suits ASIL D: `safety.asil.cite` - a quote that is in the PDF and says
                       "ASIL D" (or "ASIL-D", "ASIL B(D)", "up to ASIL D")
  SAFETY_AECQ:<ref>    an IC (AEC-Q100; Q103 / Q104 too) or a discrete semiconductor (AEC-Q101 / Q102) has no quoted
                       AEC-Q qualification (`safety.aec_q.cite`); for crystals and oscillators (Q200 / Q100) a warning
  SAFETY_NO_MCU:board  no part has role mcu (a board without a microcontroller: waive it with the reason)
  SAFETY_ROLE:<ref>    a role other than mcu / safety / other
  SAFETY_DIAG:<ref>    (warning) the MCU's lockstep cores or equivalent diagnostics are not quoted (`safety.diagnostics`)
  SAFETY_DOCS:<ref>    (info) safety documents the designer could not get (`safety.missing`: an NDA safety manual, the
                       FMEDA) - README.md must say so
These are waivable in erc.yaml with a reason, like the part rules (`waive: [{id: "SAFETY_AECQ:J1", why: "..."}]`).
SAFETY_MODE (erc.yaml names an unknown mode) is not.

Not checked here, and stated in the report: whether the roles are complete (which ICs carry a safety function is the
designer's call, written in README.md), the generic passives' AEC-Q200 grade (they have no spec; the BOM names them),
connectors, the safety architecture. Nothing here certifies anything: hazard analysis, FMEDA, safety software and the
ISO 26262 process are the system designer's work. Reports never quote the documents (they may be under NDA).
"""
import argparse, os, re, sys

import yaml

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import datasheets as DS  # noqa: E402
import speccheck as SC  # noqa: E402
import verc  # noqa: E402

ERR, WARN, INFO = SC.ERR, SC.WARN, SC.INFO
MODES = {"asil_d": "ASIL D"}
OFF = {"", "none", "off", "false", "no"}
ROLES = ("mcu", "safety", "other")
# a vendor's ASIL D statement, in the normalised text (datasheets.norm: case folded, dashes unified): "ASIL D",
# "ASIL-D", "ASILD", "ASIL B(D)" (a part for its role in an ASIL D system), "up to ASIL D", "ASIL B and D"
ASIL_D = re.compile(r"\basil\b.{0,24}?\bd\b|\basild\b")
AECQ = re.compile(r"\baec\W{0,2}q\W{0,2}(\d{3})\b")
# the AEC-Q documents per kind of part: Q100 ICs, Q101 discrete semiconductors, Q102 optoelectronics, Q103 MEMS
# sensors, Q104 multichip modules, Q200 passive components (crystals among them; an oscillator is an IC)
AECQ_FOR = {"ic": {"100", "103", "104"}, "discrete": {"101", "102"}, "timing": {"100", "200"}}
AECQ_NAME = {"ic": "AEC-Q100", "discrete": "AEC-Q101", "timing": "AEC-Q200 (crystal) or AEC-Q100 (oscillator)"}


def norm_mode(v):
    """erc.yaml's functional_safety value -> 'asil_d', None (off) or the raw text of an unknown value"""
    if v is None or v is False:
        return None
    s = str(v).strip().lower()
    if s in OFF:
        return None
    k = re.sub(r"[^a-z0-9]", "", s)
    return "asil_d" if k == "asild" else str(v)


def board_mode(board):
    """the board's mode from its erc.yaml: (mode or None, problem or None)"""
    p = os.path.join(board, "erc.yaml")
    if not os.path.exists(p):
        return None, None
    try:
        with open(p) as f:
            cfg = yaml.safe_load(f) or {}
    except yaml.YAMLError as e:
        return None, f"erc.yaml is not valid YAML ({e})"
    if not isinstance(cfg, dict) or "functional_safety" not in cfg:
        return None, None
    m = norm_mode(cfg.get("functional_safety"))
    if m is None or m in MODES:
        return m, None
    return m, (f"erc.yaml: functional_safety: {m!r} is not a mode this check knows ({', '.join(MODES)}; none = off)")


def part_class(c, s):
    """'ic', 'discrete', 'timing' (crystal / oscillator) or 'other' (connectors, switches, fuses, ...) for a part that
    needs a datasheet"""
    kind = str((s or {}).get("kind") or "").lower()
    p = SC.prefix(c["ref"])
    lib = str(c.get("lib_id") or "")
    if kind in ("crystal", "oscillator") or p in ("Y", "XTAL", "OSC"):
        return "timing"
    if kind in ("diode", "led", "transistor", "mosfet", "tvs") or p in ("Q", "D", "LED", "TVS", "ZD", "DZ"):
        return "discrete"
    if re.search(r"(^|:)(led|d_|diode|q_|[np]mos|transistor)", lib, re.I) and p not in ("U", "IC"):
        return "discrete"
    if kind in ("ic", "ldo", "buck") or p in ("U", "IC"):
        return "ic"
    return "other"


def cite_list(block):
    if not isinstance(block, dict):
        return []
    return [c for _l, c in SC.cites_of(block)]


class SafetyCheck:
    def __init__(self, board, only=None):
        self.board = board
        self.mode, self.mode_problem = board_mode(board)
        self.c = SC.Check(board, only)
        # the datasheet gate decides which quotes are valid (its own findings are the datasheets step's, not ours)
        self.c.gate()
        self.findings = []
        self.rows = []
        roles = self.c.cfg.get("safety_roles") or {}
        self.role_over = {str(k): str(v).lower() for k, v in roles.items()} if isinstance(roles, dict) else {}

    def add(self, sev, code, ref, msg):
        """a finding; waivers as for the part rules (speccheck: CODE:REF), SAFETY_MODE never"""
        fid = f"{code}:{ref}"
        w = self.c.waived.get(fid)
        if w and code != "SAFETY_MODE":
            msg += f"  [waived: {w}]"
            sev = INFO
        self.findings.append({"sev": sev, "code": code, "ref": ref, "msg": msg, "id": fid})

    def claim(self, s, key, pattern):
        """(the page of the first valid cite of safety.<key> whose quote matches `pattern`, why not)"""
        sb = s.get("safety") or {}
        block = sb.get(key) if isinstance(sb, dict) else None
        cites = cite_list(block)
        if not cites:
            return None, "not quoted", None
        bad = self.c.valid.get(s["_file"])
        if bad is None:
            return None, "its datasheet is not usable (see the datasheets step)", None
        prefix = f"safety.{key}."
        broken = [b for b in bad if b.startswith(prefix)]
        found = None
        for i, (label, c) in enumerate(SC.cites_of(block)):
            where = f"safety.{key}.{label}"
            if where in broken or not isinstance(c, dict) or not isinstance(c.get("quote"), str):
                continue
            m = pattern.search(DS.norm(c["quote"])) if pattern is not None else True
            if m:
                return c.get("page"), None, m
            found = found or c
        if broken and not found:
            return None, "its quote is not in the PDF (see the datasheets step)", None
        return None, "the quote does not say so", None

    def run(self):
        c = self.c
        if self.mode_problem:
            self.findings.append({"sev": ERR, "code": "SAFETY_MODE", "ref": "board", "msg": self.mode_problem,
                                  "id": "SAFETY_MODE:board"})
            return self
        if self.mode is None:
            self.add(INFO, "SAFETY_OFF", "board", "erc.yaml has no functional_safety line: nothing to check")
            return self
        mcus, passives, unspecced = [], 0, []
        for ref in sorted(c.comps, key=verc.natkey):
            if c.only and ref != c.only:
                continue
            comp = c.comps[ref]
            g = SC.generic_kind(comp)
            s = c.spec.get(ref)
            if g:
                passives += g == "passive"
                continue
            if not s:
                unspecced.append(ref)
                continue
            sb = s.get("safety") if isinstance(s.get("safety"), dict) else {}
            role = self.role_over.get(ref) or str(sb.get("role") or "other").lower()
            cls = part_class(comp, s)
            mpn = s.get("mpn") or comp.get("mpn") or comp.get("value") or ""
            if role not in ROLES:
                self.add(ERR, "SAFETY_ROLE", ref, f"{ref} ({mpn}): role {role!r} - one of {', '.join(ROLES)} "
                         f"({s['_file']} safety.role, or erc.yaml safety_roles)")
                role = "other"
            if role == "mcu":
                mcus.append(ref)
            asil_pg, asil_why = "-", None
            if role in ("mcu", "safety"):
                pg, why, _m = self.claim(s, "asil", ASIL_D)
                if why:
                    what = "the microcontroller" if role == "mcu" else "an IC with a safety function" + (
                        f" ({sb.get('function')})" if sb.get("function") else "")
                    self.add(ERR, "SAFETY_ASIL", ref, f"{ref} ({mpn}) is {what}, but its documents' ASIL D claim is "
                             f"{why}: quote the vendor's statement that it suits ASIL D, or its role in an ASIL D "
                             f"system (safety.asil.cite in {s['_file']}), or choose a part that has one")
                    asil_pg, asil_why = "missing", why
                else:
                    asil_pg = f"p. {pg}" if pg is not None else "quoted"
                    self.add(INFO, "SAFETY_ASIL", ref, f"{ref} ({mpn}): ASIL D claim quoted ({asil_pg})")
                if role == "mcu":
                    dpg, dwhy, _m = self.claim(s, "diagnostics", None)
                    if dwhy:
                        self.add(WARN, "SAFETY_DIAG", ref, f"{ref} ({mpn}): its lockstep cores or equivalent "
                                 f"diagnostics are {dwhy} (safety.diagnostics.cite) - the architecture needs them")
            aec_pg = "-"
            if cls in AECQ_FOR:
                pg, why, m = self.claim(s, "aec_q", AECQ)
                if not why and m and m.group(1) not in AECQ_FOR[cls]:
                    why = f"the quote names AEC-Q{m.group(1)}, this part needs {AECQ_NAME[cls]}"
                if why:
                    sev = WARN if cls == "timing" else ERR
                    self.add(sev, "SAFETY_AECQ", ref, f"{ref} ({mpn}): its {AECQ_NAME[cls]} qualification is {why} "
                             f"(safety.aec_q.cite in {s['_file']}) - choose a qualified part or quote it")
                    aec_pg = "missing"
                else:
                    aec_pg = f"AEC-Q{m.group(1)}, " + (f"p. {pg}" if pg is not None else "quoted")
            missing = sb.get("missing") or []
            if isinstance(missing, str):
                missing = [missing]
            if missing:
                self.add(INFO, "SAFETY_DOCS", ref, f"{ref} ({mpn}): not available - {', '.join(map(str, missing))}; "
                         "README.md says so")
            status = "ok"
            if asil_why or aec_pg == "missing":
                status = "missing"
            self.rows.append((ref, mpn, role, asil_pg, aec_pg, status))
        if not c.only and not mcus:
            self.add(ERR, "SAFETY_NO_MCU", "board", "no part has role mcu: an ASIL D design needs a microcontroller "
                     "the vendor documents for ASIL D (lockstep cores or equivalent diagnostics); declare it in its "
                     "spec (safety: {role: mcu}) - a board without one: waive SAFETY_NO_MCU:board with the reason")
        if unspecced:
            self.add(INFO, "SAFETY_NO_SPEC", "board", f"{', '.join(unspecced)}: no spec, so nothing to check here "
                     "(the datasheets step fails for them)")
        if passives:
            self.add(INFO, "SAFETY_PASSIVES", "board", f"{passives} generic passive(s): their AEC-Q200 grade is the "
                     "BOM's part numbers - not checked here; README.md names the ones that are not AEC-Q200")
        return self

    def errors(self):
        return [f for f in self.findings if f["sev"] == ERR]

    def report(self):
        errs = self.errors()
        warns = [f for f in self.findings if f["sev"] == WARN]
        L = [f"# Functional safety ({MODES.get(self.mode, self.mode or 'off')} parts) - {self.c.name}\n",
             f"{len(errs)} error(s), {len(warns)} warning(s). The parts' own documents, quoted in their specs: an ASIL D "
             "claim for the microcontroller and every IC with a safety function, an AEC-Q qualification for every IC "
             "and discrete semiconductor. The documents are not quoted here.\n",
             "Not checked here: whether every IC that carries a safety function is declared as one (README.md "
             "names them), the generic passives' AEC-Q200 grade, connectors, the safety architecture. This is a "
             "basis for certification, not a certification: hazard analysis, FMEDA, safety software and the ISO "
             "26262 process are the system designer's work.\n"]
        if self.findings:
            L.append("## Findings\n\n| sev | id | detail |\n|---|---|---|")
            order = {ERR: 0, WARN: 1, INFO: 2}
            for f in sorted(self.findings, key=lambda f: (order[f["sev"]], verc.natkey(f["ref"]))):
                L.append(f"| {f['sev']} | {f['id']} | {f['msg'].replace('|', '/')} |")
            L.append("")
        if self.rows:
            L.append("## Parts\n\n| ref | part | role | ASIL D claim | AEC-Q | status |\n|---|---|---|---|---|---|")
            for row in self.rows:
                L.append("| " + " | ".join(str(v).replace("|", "/") for v in row) + " |")
        return "\n".join(L) + "\n"


def check_spec(path, board):
    """a spec's safety block on its own: its quotes against its PDF, and what they say"""
    c, n = SC.check_spec(path, board)
    with open(path) as f:
        s = yaml.safe_load(f) or {}
    s["_file"] = os.path.relpath(path, SC.ROOT)
    bad = {f["pin"] for f in c.findings if f["code"] == "QUOTE" and f.get("pin")}
    gate_bad = any(f["code"] in SC.GATE - {"QUOTE"} for f in c.findings)
    sc = SafetyCheck.__new__(SafetyCheck)
    sc.c = c
    c.valid = {s["_file"]: None if gate_bad else bad}
    sc.findings = []
    sb = s.get("safety") if isinstance(s.get("safety"), dict) else None
    ref = s.get("mpn", "?")
    if not sb:
        sc.add(ERR, "SAFETY_SPEC", ref, f"{s['_file']}: no safety: block (docs/part-spec-format.md)")
        return c, sc, n
    role = str(sb.get("role") or "other").lower()
    if role not in ROLES:
        sc.add(ERR, "SAFETY_ROLE", ref, f"role {role!r} - one of {', '.join(ROLES)}")
    for key, pat, need in (("asil", ASIL_D, role in ("mcu", "safety")), ("aec_q", AECQ, True),
                           ("diagnostics", None, role == "mcu")):
        pg, why, m = sc.claim(s, key, pat)
        if why:
            if need or sb.get(key) is not None:
                sc.add(ERR if key != "diagnostics" else WARN, f"SAFETY_{key.upper()}", ref, f"safety.{key}: {why}")
        else:
            got = f" (AEC-Q{m.group(1)})" if key == "aec_q" else ""
            sc.add(INFO, f"SAFETY_{key.upper()}", ref, f"safety.{key}: quoted{got}, p. {pg}")
    return c, sc, n


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("board", nargs="?", help="board directory (erc.yaml, run/state/circuit_graph.json)")
    ap.add_argument("--active", action="store_true", help="exit 0 when the board's erc.yaml asks for this check")
    ap.add_argument("--part", help="only this reference")
    ap.add_argument("--spec", help="only this spec's safety block (its quotes against its PDF)")
    ap.add_argument("--md", help="the report (default run/out/safety_report.md)")
    ap.add_argument("-q", "--quiet", action="store_true", help="no INFO lines")
    a = ap.parse_args()
    if a.spec:
        c, sc, n = check_spec(a.spec, a.board)
        for f in c.findings + sc.findings:
            print(f"{f['sev']:5} {f['id']:<28} {f['msg']}")
        errs = c.errors() + sc.errors()
        print(f"{n} quote(s) checked")
        print(f"SAFETYCHECK_{'FAIL' if errs else 'OK'}: {len(errs)} error(s)")
        return 1 if errs else 0
    if not a.board:
        ap.error("a board directory (or --spec)")
    if a.active:
        mode, problem = board_mode(a.board)
        return 0 if (mode or problem) else 1
    mode, problem = board_mode(a.board)
    if problem:
        print(f"ERROR SAFETY_MODE:board               {problem}")
        print("SAFETYCHECK_FAIL: 1 error(s)")
        return 1
    if not os.path.exists(os.path.join(a.board, "run", "state", "circuit_graph.json")):
        print("SAFETYCHECK_FAIL: the board has no netlist (run/state/circuit_graph.json): nothing can be checked")
        return 1
    sc = SafetyCheck(a.board, a.part).run()
    md = a.md or os.path.join(a.board, "run", "out", "safety_report.md")
    os.makedirs(os.path.dirname(md), exist_ok=True)
    with open(md, "w") as f:
        f.write(sc.report())
    order = {ERR: 0, WARN: 1, INFO: 2}
    for f in sorted(sc.findings, key=lambda f: (order[f["sev"]], verc.natkey(f["ref"]))):
        if f["sev"] == INFO and a.quiet:
            continue
        print(f"{f['sev']:5} {f['id']:<28} {f['msg']}")
    errs = sc.errors()
    warns = [f for f in sc.findings if f["sev"] == WARN]
    print(f"report: {md}")
    label = MODES.get(sc.mode, "off")
    if errs:
        print(f"SAFETYCHECK_FAIL: {len(errs)} error(s), {len(warns)} warning(s) ({label} parts)")
        return 1
    if warns:
        print(f"SAFETYCHECK_WARN: {len(warns)} warning(s), {len(sc.rows)} part(s) checked ({label} parts)")
        return 0
    print(f"SAFETYCHECK_OK: {len(sc.rows)} part(s) checked ({label} parts)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
