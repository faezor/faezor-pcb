#!/usr/bin/env python3
"""Datasheet gate and part rules: a board's parts against their datasheets.

  speccheck.py boards/<b>                  report to stdout and run/out/speccheck_report.md; exit 1 on errors
  speccheck.py boards/<b> --part U1        one part (its gate and rules)
  speccheck.py --spec <spec.yaml> [boards/<b>]   one spec's own checks (its PDF, its quotes), e.g. while writing it

The gate (an ERROR each, never waived - get the datasheet instead):
  NO_SPEC             a part that is not a generic passive has no spec (board specs/ first, then specs/parts/)
  NO_DATASHEET        its spec names no PDF: `source:` must be {file: research/x.pdf, sha256} (the PDF in the board)
                      or {url, sha256} (the workbench's datasheet cache, tools/datasheets.py)
  DATASHEET_MISSING   the PDF is not there, or not a PDF
  DATASHEET_SHA       the PDF is not the file the spec was written from (another sha256)
  QUOTE               a cited quote is not in the PDF's text (pdftotext; tools/datasheets.py says how it compares):
                      the limit or rule it backs is invalid
Generic passives need no datasheet: resistors, capacitors, inductors and ferrite beads (by value and package), plain
pin headers and terminal blocks, mechanical parts (mounting holes, fiducials, test points, net ties, solder jumpers,
logos). Diodes and LEDs, transistors, protection parts, crystals, switches, other connectors, modules and ICs do.

Warnings: UNVERIFIED (a value or rule marked `unverified`: a guess, not read in the datasheet), UNCITED (a spec with
limits and no citation at all), QUOTE_PAGE (a quote found on another page than cited), QUOTE_SHORT.

Rules: the spec's `rules:` list, written by the designer from the part's datasheet for this board - the checker knows
no chip families, only these generic types (docs/part-spec-format.md has every field):
  strap       STRAP:<ref>.<pin>       the level a pin needs at reset: a tie or a pull on its net (or the chip's own pull),
                                      and nothing on the net that drives it during reset
  pull        PULL:<ref>.<pin>        a pull-up / pull-down the datasheet requires, its value range, its rail
  decoupling  DECOUPLING:<ref>.<pin>  capacitors per supply pin group: count and values, within d mm in the layout
  reach       REACH:<ref>.<pin>       a netlist path (through series R / L / ferrite / jumper) from pins to a connector
                                      (a programming or debug interface) or to named parts
  keepout     KEEPOUT:<ref>.<id>      no copper in an area given in the footprint's frame, on given layers; optionally the
                                      area must lie at the board edge (an antenna)
Rule findings are waivable in erc.yaml (`waive: [{id: "STRAP:U1.GPIO0", why: "..."}]`, or `CODE:REF` for all pins).
A rule marked `unverified` reports what it finds as warnings. Messages name the datasheet page; reports never quote
the datasheet (it may be under NDA, and run/out is what share pages serve).
"""
import argparse, fnmatch, glob, math, os, re, sys
from collections import defaultdict

import yaml

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import datasheets as DS  # noqa: E402
import verc  # noqa: E402

ROOT = DS.ROOT
ERR, WARN, INFO = "ERROR", "WARN", "INFO"
GATE = {"NO_SPEC", "NO_DATASHEET", "DATASHEET_MISSING", "DATASHEET_SHA", "QUOTE"}
RULE_TYPES = ("strap", "pull", "decoupling", "reach", "keepout")
MIN_QUOTE = 8   # characters: shorter quotes prove nothing


# ---------------------------------------------------------------- parts
def prefix(ref):
    m = re.match(r"[A-Za-z_#]+", ref)
    return m.group(0).upper() if m else ""


MECH_PREFIX = {"H", "MH", "HOLE", "FID", "FD", "TP", "LOGO", "G", "NT", "MK_LOGO", "REF"}
MECH_FP = re.compile(r"mountinghole|fiducial|testpoint|test_point|nettie|net_tie|solderjumper|logo|symbol:", re.I)
HEADER_FP = re.compile(r"pinheader|pin_header|pinsocket|pin_socket|terminalblock|terminal_block|screwterminal", re.I)
PASSIVE_PREFIX = {"R", "RN", "C", "L", "FB"}
NOT_PASSIVE_SYM = re.compile(r"thermistor|ntc|ptc|varistor|fuse|pot|trim|led|diode|crystal|resonator", re.I)
CONN_PREFIX = {"J", "P", "CN", "CON", "X", "USB"}


def generic_kind(c):
    """'passive' / 'header' / 'mechanical' for parts that need no datasheet, else None"""
    ref, fp = c["ref"], str(c.get("footprint") or "")
    sym = str(c.get("lib_id") or "").split(":")[-1]
    p = prefix(ref)
    if p in MECH_PREFIX or MECH_FP.search(fp) or (p == "JP" and re.search(r"jumper", fp, re.I)):
        return "mechanical"
    if HEADER_FP.search(fp) and not re.search(r"usb|rj45|sim|sd|card", fp, re.I):
        return "header"
    if p in PASSIVE_PREFIX and not NOT_PASSIVE_SYM.search(sym) and not re.search(r"fuse|varistor", fp, re.I):
        return "passive"
    return None


def is_connector(c):
    return prefix(c["ref"]) in CONN_PREFIX or bool(re.search(r"connector|pinheader|pinsocket|terminal", str(
        c.get("footprint") or ""), re.I))


# ---------------------------------------------------------------- spec walking
def walk(o, where=""):
    """every (path, dict) in a spec, depth first"""
    if isinstance(o, dict):
        yield where, o
        for k, v in o.items():
            yield from walk(v, f"{where}.{k}" if where else str(k))
    elif isinstance(o, list):
        for i, v in enumerate(o):
            yield from walk(v, f"{where}[{i}]")


def cites_of(d):
    """[(label, cite)] of a dict's `cite`: one {page, quote}, a list of them, or (the spec's own) a map of named ones
    ({pins: {...}, abs_max: {...}})"""
    c = d.get("cite")
    if c is None:
        return []
    if isinstance(c, list):
        return [(f"cite[{i}]", x) for i, x in enumerate(c)]
    if isinstance(c, dict) and "quote" not in c and "page" not in c and "doc" not in c:
        out = []
        for k, v in c.items():
            out += [(f"cite.{k}" + (f"[{i}]" if isinstance(v, list) else ""), x)
                    for i, x in enumerate(v if isinstance(v, list) else [v])]
        return out
    return [("cite", c)]


def rule_name(i, r):
    if not isinstance(r, dict):
        return f"rules[{i}]"
    t = r.get("type", "?")
    key = r.get("id") or r.get("pin") or (r.get("pins") or [None])[0] or i
    return f"{t} {key}"


LIMIT_KEYS = {"min", "max", "abs_max", "i_max", "i_typ", "vout", "iout_max", "dropout", "theta_ja", "tj_max", "tsd",
              "dcr", "i_rated", "vf_min", "cl_pf", "vref", "iq", "efficiency", "vin_min", "vin_max", "cap"}


def has_limits(s):
    if any(k in s for k in LIMIT_KEYS):
        return True
    return any(isinstance(ps, dict) and any(k in ps for k in LIMIT_KEYS) for ps in (s.get("pins") or {}).values())


# ---------------------------------------------------------------- the checker
class Check:
    def __init__(self, board, only=None):
        self.dir = os.path.abspath(board)
        self.name = os.path.basename(self.dir)
        with open(os.path.join(board, "run", "state", "circuit_graph.json")) as f:
            self.g = verc.json.load(f)
        cfg_path = os.path.join(board, "erc.yaml")
        self.cfg = {}
        if os.path.exists(cfg_path):
            with open(cfg_path) as f:
                self.cfg = yaml.safe_load(f) or {}
        self.waived = {}
        self.findings = []
        for w in self.cfg.get("waive") or []:
            if isinstance(w, dict) and w.get("id"):
                why = str(w.get("why") or "").strip()
                if not why:
                    self.add(WARN, "WAIVER", "-", f"the waiver {w['id']} in erc.yaml has no reason (why:) and is ignored")
                    continue
                self.waived[str(w["id"])] = why
        self.specs, self.index = verc.load_specs(verc.spec_dirs(board))
        self.comps = {c["ref"]: c for c in self.g["components"] if not c["ref"].startswith("#")}
        self.only = only
        self.pin_net, self.net_pins = {}, defaultdict(list)
        for n in self.g["nets"]:
            for p in n["pins"]:
                ref, pin = p.split(".", 1)
                if ref.startswith("#"):
                    continue
                self.pin_net[(ref, pin)] = n["name"]
                self.net_pins[n["name"]].append((ref, pin))
        self.spec = {r: verc.spec_for(c, self.index) for r, c in self.comps.items()}
        self.docs = {}      # spec file -> {doc key: (path, problem)}
        self.texts = {}     # pdf path -> pages
        self.rows = []      # parts table of the report
        self.rules_run = 0
        self._layout = None
        self._electric()

    # -------------------------------------------------------------- findings
    def add(self, sev, code, ref, msg, pin=None, rule_unverified=False):
        fid = f"{code}:{ref}" + (f".{pin}" if pin else "")
        if rule_unverified and sev == ERR:
            sev, msg = WARN, msg + " [the rule is marked unverified]"
        if code not in GATE and (fid in self.waived or f"{code}:{ref}" in self.waived):
            msg += f"  [waived: {self.waived.get(fid) or self.waived.get(f'{code}:{ref}')}]"
            sev = INFO
        elif code in GATE and (fid in self.waived or f"{code}:{ref}" in self.waived):
            msg += "  [a waiver in erc.yaml cannot cover a missing or wrong datasheet: it is ignored]"
        self.findings.append({"sev": sev, "code": code, "ref": ref, "pin": pin, "msg": msg, "id": fid})

    # -------------------------------------------------------------- nets, rails
    def _electric(self):
        """ground and supply nets: verc's power solve (its rails), names where it knows nothing"""
        self.gnd, self.high = set(), set()
        try:
            v = verc.Board(self.dir, graph=self.g, cfg=self.cfg)
            v.specs, v.index = self.specs, self.index
            v.spec = dict(self.spec)
            v.kind = {r: verc.passive_kind(r, v.spec[r]) for r in v.comps}
            v.gnd = v.ground_nets()
            v.build_links()
            v.solve_power()
            self.gnd = set(v.gnd)
            for r in v.rails:
                if r["lo"] >= 0.8:
                    self.high |= set(r["nets"])
        except Exception as e:  # a board verc cannot solve: names only (verc reports its own problems)
            self.add(INFO, "RAILS", "-", f"no power solve ({type(e).__name__}: {e}); rails from net names")
        for n in self.net_pins:
            if re.fullmatch(r"[ADPS]?GND[A-Z0-9_]*|VSS[A-Z0-9_]*|0V|GND_\w+", n, re.I):
                self.gnd.add(n)
            elif n not in self.gnd and re.fullmatch(
                    r"\+?\d+V\d*\w*|\+\w+|V(CC|DD|BUS|BAT|SYS|IN|IO|3V3|5V)\w*|\d+V\d+\w*", n, re.I):
                self.high.add(n)
        self.high -= self.gnd

    def two(self, ref):
        p = {pin: n for (r, pin), n in self.pin_net.items() if r == ref}
        return p.get("1"), p.get("2")

    def ckind(self, ref):
        c = self.comps[ref]
        k = generic_kind(c)
        p = prefix(ref)
        if k == "passive":
            return {"R": "resistor", "RN": "resistor", "C": "capacitor", "L": "inductor", "FB": "bead"}[p]
        if p in ("JP", "SJ") or (k == "mechanical" and re.search(r"jumper|nettie", str(c.get("footprint")), re.I)):
            return "jumper"
        if p in ("D", "LED") or re.search(r"diode|led", str(c.get("lib_id")), re.I):
            return "diode"
        if p in ("SW", "S", "BTN", "K") and not re.search(r"relay", str(c.get("lib_id")), re.I):
            return "switch"
        return k or "part"

    def rvalue(self, ref):
        return verc.parse_value(self.comps[ref].get("value"))

    # -------------------------------------------------------------- documents
    def documents(self, s):
        """{key: (path, problem)} of a spec's source and extra docs (cached per spec file)"""
        f = s["_file"]
        if f in self.docs:
            return self.docs[f]
        out = {"source": DS.resolve(s.get("source"), self.dir)}
        for k, d in (s.get("docs") or {}).items():
            out[str(k)] = DS.resolve(d, self.dir)
        self.docs[f] = out
        return out

    def pages(self, path):
        if path not in self.texts:
            self.texts[path] = DS.pages(path)
        return self.texts[path]

    def verify_cites(self, ref, s):
        """every cite in the spec checked against its document's text; the paths whose cite failed (rules there are
        invalid)"""
        docs = self.documents(s)
        bad = set()
        n_cites = 0
        for path, d in walk({k: v for k, v in s.items() if not k.startswith("_")}):
            for label, c in cites_of(d):
                n_cites += 1
                where = f"{path}.{label}" if path else label
                if not isinstance(c, dict) or not isinstance(c.get("quote"), str):
                    self.add(ERR, "QUOTE", ref, f"{where}: a cite must be {{page, quote}} (spec {s['_file']})", where)
                    bad.add(where)
                    continue
                key = str(c.get("doc") or "source")
                pdf, problem = docs.get(key, (None, f"names no document '{key}' (docs:)"))
                page = c.get("page")
                if not pdf:
                    bad.add(where)   # the document's own finding says why
                    if key not in docs:
                        self.add(ERR, "QUOTE", ref, f"{where}: the cite {problem}", where)
                    continue
                q = DS.norm(c["quote"])
                if len(q) < MIN_QUOTE:
                    self.add(WARN, "QUOTE_SHORT", ref, f"{where}: the quote cited for p. {page} is too short to "
                             "prove anything - quote the row or sentence", where)
                pgs = self.pages(pdf)
                if not any(p["l"] or p["r"] for p in pgs):
                    self.add(ERR, "QUOTE", ref, f"{where}: {os.path.basename(pdf)} has no text layer (a scan?): "
                             "no quote can be checked - get a text PDF", where)
                    bad.add(where)
                    continue
                hits = DS.find_quote(pgs, c["quote"])
                if not hits:
                    self.add(ERR, "QUOTE", ref, f"{where}: the quote cited for p. {page} is not in the text of "
                             f"{os.path.basename(pdf)} - what it backs is invalid until the quote is copied from the "
                             "PDF (pdftotext -layout)", where)
                    bad.add(where)
                elif page is not None and int(page) not in hits:
                    self.add(WARN, "QUOTE_PAGE", ref, f"{where}: the quote cited for p. {page} is on p. "
                             f"{', '.join(map(str, hits[:5]))}", where)
        return bad, n_cites

    # -------------------------------------------------------------- the gate
    def gate(self):
        by_spec = defaultdict(list)
        missing = defaultdict(list)
        for ref, c in sorted(self.comps.items(), key=lambda kv: verc.natkey(kv[0])):
            if self.only and ref != self.only:
                continue
            s = self.spec[ref]
            g = generic_kind(c)
            if s:
                by_spec[s["_file"]].append(ref)
            elif not g:
                missing[(c.get("mpn") or c.get("value") or "?", c.get("lib_id") or "")].append(ref)
            else:
                self.rows.append((ref, c.get("mpn") or c.get("value") or "", "-", "-", f"generic ({g})"))
        for (mpn, lib), refs in missing.items():
            self.add(ERR, "NO_SPEC", refs[0], f"{', '.join(refs)} ({mpn}, {lib}): no spec, so nothing on this board "
                     "is checked against its datasheet. Get the datasheet (tools/fetch_datasheet.py --board) and write "
                     f"boards/{self.name}/specs/<mpn>.yaml from it (docs/part-spec-format.md)")
            self.rows.append((", ".join(refs), mpn, "-", "-", "NO SPEC"))
        self.valid = {}   # spec file -> paths whose cites failed (None: the spec's PDF is not usable)
        for f, refs in by_spec.items():
            s = self.spec[refs[0]]
            ref = refs[0]
            generic = all(generic_kind(self.comps[r]) for r in refs)
            src = s.get("source")
            label = ", ".join(refs)
            if generic and not isinstance(src, dict):
                self.rows.append((label, s.get("mpn", ""), s["_file"], "-", "generic (spec without datasheet)"))
                self.valid[f] = set()
                continue
            docs = self.documents(s)
            path, problem = docs["source"]
            code = gate_code(src, problem)
            if problem:
                hint = (" - put the PDF into research/ (tools/fetch_datasheet.py <part> --board) and write source: "
                        "{file: research/<name>.pdf, sha256: <sha256sum>, url: ...}") if code == "NO_DATASHEET" else ""
                self.add(ERR, code, ref, f"{label} ({s.get('mpn')}): the spec {s['_file']} - its datasheet {problem}"
                         f"{hint}")
            for k, (p2, pr2) in docs.items():
                if k != "source" and pr2:
                    c2 = gate_code((s.get("docs") or {}).get(k), pr2)
                    self.add(ERR, c2, ref, f"{label} ({s.get('mpn')}): document '{k}' of {s['_file']} {pr2}", k)
            bad, n_cites = self.verify_cites(ref, s)
            self.valid[f] = None if problem else bad
            unv = []
            for where, d in walk({k: v for k, v in s.items() if not k.startswith("_")}):
                if d.get("unverified") not in (None, False):
                    unv.append(where or "the spec")
            for where, d in walk({k: v for k, v in s.items() if not k.startswith("_")}):
                for k, v in d.items():
                    texts = [v] if isinstance(v, str) else [x for x in v if isinstance(x, str)] if isinstance(v, list) else []
                    if k != "unverified" and any(re.search(r"\bunverified\b", t, re.I) for t in texts):
                        unv.append(f"{where}.{k}" if where else k)
            if unv:
                self.add(WARN, "UNVERIFIED", ref, f"{s['_file']}: {len(unv)} value(s) marked unverified (guesses, not "
                         f"read in the datasheet): {', '.join(unv[:6])}{' ...' if len(unv) > 6 else ''}")
            if not n_cites and has_limits(s):
                self.add(WARN, "UNCITED", ref, f"{s['_file']}: limits without a single citation - cite the tables "
                         "(cite: {page, quote}) they come from")
            pdf = os.path.relpath(path, self.dir) if path and path.startswith(self.dir) else (
                f"cache {os.path.basename(path)[:12]}..." if path else "-")
            status = "ok" if not problem else code
            self.rows.append((label, s.get("mpn", ""), s["_file"], pdf, status))

    # -------------------------------------------------------------- rules
    def rules(self):
        for ref in sorted(self.comps, key=verc.natkey):
            if self.only and ref != self.only:
                continue
            s = self.spec[ref]
            if not s or not s.get("rules"):
                continue
            bad = self.valid.get(s["_file"])
            if bad is None:
                self.add(INFO, "RULES_SKIPPED", ref, f"{len(s['rules'])} rule(s) of {s['_file']} not checked: its "
                         "datasheet is not usable (see above)")
                continue
            if not isinstance(s["rules"], list):
                self.add(ERR, "RULE", ref, f"{s['_file']}: rules must be a list")
                continue
            for i, r in enumerate(s["rules"]):
                where = f"rules[{i}]"
                name = rule_name(i, r)
                if not isinstance(r, dict) or r.get("type") not in RULE_TYPES:
                    self.add(ERR, "RULE", ref, f"{s['_file']} {where}: type must be one of {', '.join(RULE_TYPES)}")
                    continue
                unv = r.get("unverified") not in (None, False)
                if not cites_of(r) and not unv:
                    self.add(ERR, "RULE", ref, f"{s['_file']} {where} ({name}): no cite {{page, quote}} and not "
                             "marked unverified - a rule comes from the datasheet or is a marked guess")
                    continue
                if any(b == where or b.startswith(where + ".") for b in bad):
                    continue   # its quote is not in the datasheet: QUOTE says so; the rule is invalid
                where_pages = defaultdict(list)   # document -> pages, in the order cited
                for _l, c in cites_of(r):
                    if isinstance(c, dict) and c.get("page") is not None:
                        where_pages[str(c.get("doc") or "datasheet")].append(str(c["page"]))
                page = "; ".join(f"{d} p. {', '.join(p)}" for d, p in where_pages.items())
                ctx = {"ref": ref, "spec": s, "rule": r, "page": page or "a guess",
                       "unv": unv, "why": str(r.get("why") or "").strip()}
                try:
                    getattr(self, f"rule_{r['type']}")(ctx)
                    self.rules_run += 1
                except RuleError as e:
                    self.add(ERR, "RULE", ref, f"{s['_file']} {where} ({name}): {e}")

    def pins_named(self, ref, s, names):
        """spec pin names or numbers -> pin numbers of the part (every pin of that name)"""
        pins = s.get("pins") or {}
        out = []
        for want in names if isinstance(names, list) else [names]:
            w = str(want)
            hit = [no for no, ps in pins.items() if isinstance(ps, dict) and str(ps.get("name", "")).upper() == w.upper()]
            if not hit and (w in pins or (ref, w) in self.pin_net):
                hit = [w]
            if not hit:
                raise RuleError(f"pin {w} is neither a pin name nor a pin number of the spec")
            out += [h for h in hit if h not in out]
        return out

    def pin_label(self, ref, s, pin):
        nm = ((s.get("pins") or {}).get(pin) or {}).get("name")
        return f"{ref}.{pin}" + (f" ({nm})" if nm and nm != pin else "")

    def fid_pin(self, s, pin):
        nm = ((s.get("pins") or {}).get(pin) or {}).get("name")
        return str(nm or pin)

    def pulls_on(self, net):
        """resistors from `net` to ground (down) / a supply rail (up) / anything else (series): [(ref, kind, other, ohm)]"""
        out = []
        for r, pin in self.net_pins.get(net, []):
            if self.ckind(r) != "resistor":
                continue
            a, b = self.two(r)
            if not (a and b) or a == b:
                continue
            other = b if a == net else a
            kind = "down" if other in self.gnd else "up" if other in self.high else "series"
            out.append((r, kind, other, self.rvalue(r)))
        return out

    def drivers(self, ref, net, depth=0, via="", seen=None):
        """what may drive `net` besides the part itself: [(label, severity, why)] - other ICs' outputs and IOs, parts
        without a spec of the pin, connector pins (outside the board); through one series resistor or diode"""
        seen = seen if seen is not None else {net}
        out = []
        for r, pin in self.net_pins.get(net, []):
            if r == ref:
                continue
            k = self.ckind(r)
            if k in ("capacitor", "inductor", "bead"):
                continue
            if k == "switch":
                continue   # a button drives the level only while pressed
            if k in ("resistor", "diode", "jumper"):
                if depth == 0:
                    a, b = self.two(r)
                    other = b if a == net else a
                    if other and other not in seen and other not in self.gnd and other not in self.high:
                        seen.add(other)
                        out += self.drivers(ref, other, depth + 1, f" through {r}", seen)
                continue
            c = self.comps[r]
            label = f"{r}.{pin}{via}"
            if is_connector(c) and generic_kind(c) in ("header", None):
                out.append((label, WARN, "a connector pin: whatever is plugged in there must not drive it during reset"))
                continue
            ps = ((self.spec.get(r) or {}).get("pins") or {}).get(pin)
            typ = (ps or {}).get("type")
            if typ in ("input", "analog", "nc", "ground", "supply"):
                continue
            if typ in ("output", "io", "bus", "supply_out"):
                hiz = str((ps or {}).get("reset", "")).lower() in ("hi-z", "hiz", "input", "high-z", "z")
                if hiz:
                    continue
                sev = ERR if typ == "output" and not via else WARN
                out.append((label, sev, f"an {typ} pin of {r}"))
                continue
            out.append((label, WARN, f"{r} has no spec of this pin - what it does at reset is unknown"))
        return out

    def rule_strap(self, x):
        ref, s, r = x["ref"], x["spec"], x["rule"]
        level = str(r.get("level", "")).lower()
        if level not in ("high", "low", "defined"):
            raise RuleError("level must be high, low or defined")
        internal = str(r.get("internal") or "none").lower()
        if internal not in ("none", "pull-up", "pull-down", "up", "down"):
            raise RuleError("internal must be pull-up, pull-down or none")
        allow = [str(a) for a in (r.get("allow") or [])]
        for pin in self.pins_named(ref, s, r.get("pin")):
            fid, lab = self.fid_pin(s, pin), self.pin_label(ref, s, pin)
            need = f"{lab} must be {level if level != 'defined' else 'at a defined level'} at reset" + (
                f" ({x['why']})" if x["why"] else "") + f" - {x['page']}"
            net = self.pin_net.get((ref, pin))
            got, how = None, ""
            if not net:
                how = "unconnected"
            elif net in self.gnd:
                got, how = "low", f"tied to {net}"
            elif net in self.high:
                got, how = "high", f"tied to {net}"
            else:
                pl = self.pulls_on(net)
                ups = [p for p in pl if p[1] == "up"]
                downs = [p for p in pl if p[1] == "down"]
                if ups and downs:
                    self.add(WARN, "STRAP", ref, f"{need}: pulled both ways ({', '.join(p[0] for p in ups)} up, "
                             f"{', '.join(p[0] for p in downs)} down) - the level depends on the ratio", fid, x["unv"])
                    got = "?"
                elif ups:
                    got, how = "high", f"pulled up by {', '.join(p[0] for p in ups)}"
                elif downs:
                    got, how = "low", f"pulled down by {', '.join(p[0] for p in downs)}"
            if got is None:
                if internal in ("pull-up", "up"):
                    got, how = "high", (how + ", " if how else "") + "the chip's own pull-up (no external pull)"
                elif internal in ("pull-down", "down"):
                    got, how = "low", (how + ", " if how else "") + "the chip's own pull-down (no external pull)"
            if got is None:
                self.add(ERR, "STRAP", ref, f"{need}: it floats ({how or 'no pull, no tie'}) - add a "
                         f"{'pull-up' if level == 'high' else 'pull-down' if level == 'low' else 'pull'}", fid, x["unv"])
            elif got != "?" and level != "defined" and got != level:
                self.add(ERR, "STRAP", ref, f"{need}, but it is {got}: {how}", fid, x["unv"])
            else:
                self.add(INFO, "STRAP", ref, f"{need}: {got} ({how})", fid)
            if net and r.get("max_cap") is not None and net not in self.gnd and net not in self.high:
                cmax = verc.parse_value(r.get("max_cap"))
                for c, cv, via in self.caps_near(net):
                    if cmax is not None and cv and cv > cmax * 1.001:
                        self.add(ERR, "STRAP", ref, f"{need}: {c} ({self.comps[c].get('value')}){via} holds the net "
                                 f"while it charges - at most {fmt_farad(cmax)} here", fid, x["unv"])
            if net and net not in self.gnd and net not in self.high:
                for label, sev, why in self.drivers(ref, net):
                    if any(label.startswith(a) or label.split(".")[0] == a for a in allow):
                        self.add(INFO, "STRAP", ref, f"{lab}: {label} on the net is allowed by the rule", fid)
                        continue
                    self.add(sev, "STRAP", ref, f"{need}: {label} may drive the net during reset ({why})", fid,
                             x["unv"])

    def caps_near(self, net):
        """capacitors to GND or a rail on the net, and behind one series resistor or diode: [(ref, F, via)]"""
        out = []
        for r, _pin in self.net_pins.get(net, []):
            k = self.ckind(r)
            a, b = self.two(r)
            other = b if a == net else a
            if k == "capacitor" and (other in self.gnd or other in self.high):
                out.append((r, verc.parse_value(self.comps[r].get("value")) or 0.0, ""))
            elif k in ("resistor", "diode") and other and other not in self.gnd and other not in self.high:
                for c, _p in self.net_pins.get(other, []):
                    if self.ckind(c) == "capacitor":
                        ca, cb = self.two(c)
                        if (cb if ca == other else ca) in self.gnd | self.high:
                            out.append((c, verc.parse_value(self.comps[c].get("value")) or 0.0, f" behind {r}"))
        return out

    def rule_pull(self, x):
        ref, s, r = x["ref"], x["spec"], x["rule"]
        to = str(r.get("to", "")).lower()
        if to not in ("up", "down"):
            raise RuleError("to must be up or down")
        lo = verc.parse_value(r.get("min")) if r.get("min") is not None else None
        hi = verc.parse_value(r.get("max")) if r.get("max") is not None else None
        rail_net = None
        if r.get("rail"):
            rp = self.pins_named(ref, s, r.get("rail"))
            rail_net = self.pin_net.get((ref, rp[0]))
        for pin in self.pins_named(ref, s, r.get("pin")):
            fid, lab = self.fid_pin(s, pin), self.pin_label(ref, s, pin)
            need = f"{lab} needs a pull-{to}{f' of {fmt_ohm(lo)}..{fmt_ohm(hi)}' if lo or hi else ''}" + (
                f" to {r.get('rail')}" if r.get("rail") else "") + (f" ({x['why']})" if x["why"] else "") + \
                f" - {x['page']}"
            net = self.pin_net.get((ref, pin))
            if not net:
                self.add(ERR, "PULL", ref, f"{need}: the pin is not connected", fid, x["unv"])
                continue
            if (to == "down" and net in self.gnd) or (to == "up" and net in self.high and (not rail_net or net == rail_net)):
                self.add(INFO, "PULL", ref, f"{need}: tied to {net} directly", fid)
                continue
            pl = [p for p in self.pulls_on(net) if p[1] == to and (to == "down" or not rail_net or p[2] == rail_net)]
            if not pl:
                wrong = [p for p in self.pulls_on(net) if p[1] == to]
                extra = f" ({', '.join(f'{p[0]} goes to {p[2]}' for p in wrong)})" if wrong else ""
                self.add(ERR, "PULL", ref, f"{need}: there is none{extra}", fid, x["unv"])
                continue
            vals = [p[3] for p in pl if p[3]]
            eff = 1 / sum(1 / v for v in vals) if vals and all(vals) else None
            names = ", ".join(f"{p[0]} {self.comps[p[0]].get('value')}" for p in pl)
            if eff is None:
                self.add(WARN, "PULL", ref, f"{need}: {names} - no value to check", fid, x["unv"])
            elif (lo and eff < lo * 0.999) or (hi and eff > hi * 1.001):
                self.add(ERR, "PULL", ref, f"{need}: {names} = {fmt_ohm(eff)}", fid, x["unv"])
            else:
                self.add(INFO, "PULL", ref, f"{need}: {names}", fid)
            if [p for p in self.pulls_on(net) if p[1] == ("down" if to == "up" else "up")]:
                self.add(WARN, "PULL", ref, f"{need}: there is a pull the other way too", fid, x["unv"])

    def rule_decoupling(self, x):
        ref, s, r = x["ref"], x["spec"], x["rule"]
        pins = self.pins_named(ref, s, r.get("pins") or r.get("pin"))
        caps = r.get("caps")
        if not isinstance(caps, list) or not caps:
            raise RuleError("caps must be a list like [{value: 100n, count: 1}]")
        within = r.get("within")
        nets = sorted({self.pin_net[(ref, p)] for p in pins if (ref, p) in self.pin_net})
        fid = self.fid_pin(s, pins[0])
        group = ", ".join(sorted({self.fid_pin(s, p) for p in pins}))
        what = f"{ref} {group}" + (f" ({x['why']})" if x["why"] else "")
        if not nets:
            self.add(ERR, "DECOUPLING", ref, f"{what}: the pins are not connected - {x['page']}", fid, x["unv"])
            return
        cand = []
        for n in nets:
            for c, _pin in self.net_pins.get(n, []):
                if self.ckind(c) != "capacitor" or c in [q[0] for q in cand]:
                    continue
                a, b = self.two(c)
                if {a, b} & self.gnd and {a, b} & set(nets):
                    cand.append((c, verc.parse_value(self.comps[c].get("value")) or 0.0))
        lay = self.layout() if within is not None else None
        dist = {}
        if lay:
            pads = [p for p in lay["pads"] if p["ref"] == ref and p["pad"] in pins]
            for c, _v in cand:
                cp = [p for p in lay["pads"] if p["ref"] == c and p["net"] in nets]
                if pads and cp:
                    dist[c] = min(math.dist((a["x"], a["y"]), (b["x"], b["y"])) for a in pads for b in cp)
        used = set()
        for want in caps:
            if not isinstance(want, dict) or ("value" not in want and "min" not in want):
                raise RuleError("each caps entry needs value (or min) and count")
            n = int(want.get("count", 1))
            v = verc.parse_value(want.get("value")) if want.get("value") is not None else None
            vmin = verc.parse_value(want.get("min")) if want.get("min") is not None else None
            tol = float(want.get("tol", 0.2))
            ok = [c for c, cv in cand if c not in used and cv and (
                (v and abs(cv - v) <= tol * v) or (vmin and cv >= vmin * 0.999))]
            ok.sort(key=lambda c: dist.get(c, 1e9))
            take = ok[:n]
            used |= set(take)
            label = f"{n} x {fmt_farad(v) if v else '>= ' + fmt_farad(vmin)}"
            if len(take) < n:
                have = ", ".join(f"{c} {self.comps[c].get('value')}" for c, _v in cand) or "none"
                self.add(ERR, "DECOUPLING", ref, f"{what} needs {label} to GND - {x['page']}; it has {len(take)} "
                         f"(capacitors on {', '.join(nets)}: {have})", fid, x["unv"])
            if within is not None and lay is None:
                continue
            for c in take:
                d = dist.get(c)
                if within is not None and d is not None and d > float(within) + 1e-6:
                    self.add(ERR, "DECOUPLING", ref, f"{what}: {c} ({self.comps[c].get('value')}) is {d:.1f} mm from "
                             f"the pin; the datasheet wants it within {float(within):g} mm ({x['page']})", fid,
                             x["unv"])
        if not any(f["code"] == "DECOUPLING" and f["ref"] == ref and f["pin"] == fid and f["sev"] != INFO
                   for f in self.findings):
            self.add(INFO, "DECOUPLING", ref, f"{what}: {', '.join(sorted(used)) or '-'}" + (
                "" if within is None else " (no layout yet: distances not checked)" if lay is None else
                f" within {float(within):g} mm"), fid)

    def reach_targets(self, r):
        to = r.get("to", "connector")
        if to == "connector":
            return lambda ref: is_connector(self.comps[ref]) or prefix(ref) == "TP"
        pats = [str(p) for p in (to if isinstance(to, list) else [to])]
        return lambda ref: any(fnmatch.fnmatchcase(ref, p) for p in pats)

    def rule_reach(self, x):
        ref, s, r = x["ref"], x["spec"], x["rule"]
        target = self.reach_targets(r)
        reached = {}
        for pin in self.pins_named(ref, s, r.get("pins") or r.get("pin")):
            net = self.pin_net.get((ref, pin))
            found, seen, todo = set(), {net}, [net] if net else []
            while todo:
                n = todo.pop()
                for c, cpin in self.net_pins.get(n, []):
                    if c == ref:
                        continue
                    if target(c):
                        found.add(f"{c}.{cpin}")
                        continue
                    if self.ckind(c) in ("resistor", "inductor", "bead", "jumper"):
                        a, b = self.two(c)
                        o = b if a == n else a
                        if o and o not in seen and o not in self.gnd and o not in self.high:
                            seen.add(o)
                            todo.append(o)
            reached[pin] = found
            fid, lab = self.fid_pin(s, pin), self.pin_label(ref, s, pin)
            to = r.get("to", "connector")
            what = f"{lab} must reach {'a connector' if to == 'connector' else ', '.join(map(str, to)) if isinstance(to, list) else to}" + (
                f" ({x['why']})" if x["why"] else "") + f" - {x['page']}"
            if not found:
                self.add(ERR, "REACH", ref, f"{what}: no path through series parts" + ("" if net else
                                                                                      " (the pin is not connected)"),
                         fid, x["unv"])
            else:
                self.add(INFO, "REACH", ref, f"{what}: {', '.join(sorted(found))}", fid)
        if r.get("same") and reached and all(reached.values()):
            common = set.intersection(*({t.split(".")[0] for t in v} for v in reached.values()))
            if not common:
                pins = list(reached)
                self.add(ERR, "REACH", ref, f"{ref} {', '.join(self.fid_pin(s, p) for p in pins)} must reach one "
                         f"connector together - {x['page']}; they reach "
                         f"{'; '.join(f'{self.fid_pin(s, p)}: ' + ', '.join(sorted(v)) for p, v in reached.items())}",
                         self.fid_pin(s, pins[0]), x["unv"])

    def layout(self):
        """the board file parsed (tools/boardq.py), or None before there is one"""
        if self._layout is None:
            pcb = os.path.join(self.dir, "project", "board.kicad_pcb")
            if not os.path.exists(pcb):
                cands = sorted(glob.glob(os.path.join(self.dir, "project", "*.kicad_pcb")))
                pcb = cands[0] if cands else None
            if not pcb:
                self._layout = False
            else:
                import boardq
                self._layout = boardq.load(pcb)
        return self._layout or None

    def rule_keepout(self, x):
        ref, s, r = x["ref"], x["spec"], x["rule"]
        area = r.get("area")
        if not (isinstance(area, list) and len(area) == 4 and all(isinstance(v, (int, float)) for v in area)):
            raise RuleError("area must be [x0, y0, x1, y1] in mm, in the footprint's own frame")
        x0, y0, x1, y1 = min(area[0], area[2]), min(area[1], area[3]), max(area[0], area[2]), max(area[1], area[3])
        layers = r.get("layers", "all")
        kid = str(r.get("id") or "keepout")
        what = f"{ref}'s {kid} area" + (f" ({x['why']})" if x["why"] else "")
        lay = self.layout()
        if not lay:
            self.add(INFO, "KEEPOUT", ref, f"{what}: no layout yet", kid)
            return
        part = next((p for p in lay["parts"] if p["ref"] == ref), None)
        if not part:
            self.add(ERR, "KEEPOUT", ref, f"{what}: {ref} is not on the board file", kid, x["unv"])
            return
        fx, fy, frot, back = part["x"], part["y"], part["rot"], part["side"] == "bottom"

        def to_fp(px, py):   # board -> footprint frame (as in its library: top side, unrotated)
            dx, dy = px - fx, py - fy
            a = math.radians(-frot)
            c, sn = math.cos(a), math.sin(a)
            qx, qy = dx * c + dy * sn, -dx * sn + dy * c
            return (-qx if back else qx), qy

        def to_board(qx, qy):
            qx = -qx if back else qx
            a = math.radians(frot)
            c, sn = math.cos(a), math.sin(a)
            return fx + qx * c + qy * sn, fy - qx * sn + qy * c

        all_cu = lay["layers"]
        want = set(all_cu) if layers == "all" or layers == ["all"] else {str(v) for v in (
            layers if isinstance(layers, list) else [layers])}
        unknown = want - set(all_cu)
        if unknown:
            raise RuleError(f"layers {', '.join(sorted(unknown))} are not copper layers of this board "
                            f"({', '.join(all_cu)})")

        def in_rect(q, m=0.0):
            return x0 - m <= q[0] <= x1 + m and y0 - m <= q[1] <= y1 + m

        def seg_hits(a, b, half):
            qa, qb = to_fp(*a), to_fp(*b)
            if in_rect(qa, half) or in_rect(qb, half):
                return True
            return seg_rect_dist(qa, qb, (x0, y0, x1, y1)) <= half

        hits = defaultdict(set)
        for net, L, ax, ay, bx, by, w in lay["tracks"]:
            if L in want and seg_hits((ax, ay), (bx, by), w / 2):
                hits["tracks"].add(net or "no net")
        for net, L, p0, pm, p1, w, _len in lay["arcs"]:
            if L in want and (seg_hits(p0, pm, w / 2) or seg_hits(pm, p1, w / 2)):
                hits["tracks"].add(net or "no net")
        for net, vx, vy, size, _d in lay["vias"]:
            if in_rect(to_fp(vx, vy), size / 2):
                hits["vias"].add(net or "no net")
        for p in lay["pads"]:
            if p["ref"] == ref:
                continue
            pl = set()
            for L in p["layers"]:
                pl |= set(all_cu) if L == "*.Cu" else {L} if L.endswith(".Cu") else set()
            if not (pl & want):
                continue
            pts = [to_fp(*q) for q in p["poly"]]
            if any(in_rect(q) for q in pts) or poly_rect_overlap(pts, (x0, y0, x1, y1)):
                hits["pads"].add(f"{p['ref']}.{p['pad']}")
        for net, L, arr in lay["zones"]:
            if L not in want or len(arr) < 3:
                continue
            pts = [to_fp(float(a), float(b)) for a, b in arr]
            if poly_rect_overlap(pts, (x0, y0, x1, y1)):
                hits["zone fills"].add(f"{net or 'no net'} on {L}")
        if hits:
            desc = "; ".join(f"{k}: {', '.join(sorted(v)[:6])}{' ...' if len(v) > 6 else ''}" for k, v in hits.items())
            self.add(ERR, "KEEPOUT", ref, f"{what} must be free of copper on {'every layer' if want == set(all_cu) else ', '.join(sorted(want))} - {x['page']}; it has {desc}", kid, x["unv"])
        if r.get("edge"):
            tol = float(r.get("edge_tol", 0.5))
            corners = [to_board(*q) for q in ((x0, y0), (x1, y0), (x1, y1), (x0, y1))]
            segs = lay["outline"]
            if not segs:
                self.add(WARN, "KEEPOUT", ref, f"{what}: the board has no outline to check the edge against", kid)
            else:
                outside = any(not inside(q, segs) for q in corners)
                gap = min(seg_seg_dist((sx0, sy0), (sx1, sy1), corners[i], corners[(i + 1) % 4])
                          for sx0, sy0, sx1, sy1 in segs for i in range(4))
                if str(r.get("edge")).lower() == "outside":
                    if not outside:
                        self.add(ERR, "KEEPOUT", ref, f"{what} must reach past the board edge - {x['page']}; it lies "
                                 f"inside the board ({gap:.1f} mm from its edge)", kid, x["unv"])
                elif not outside and gap > tol:
                    self.add(ERR, "KEEPOUT", ref, f"{what} must lie at the board edge - {x['page']}; it is "
                             f"{gap:.1f} mm inside the outline", kid, x["unv"])
        if not any(f["code"] == "KEEPOUT" and f["ref"] == ref and f["pin"] == kid and f["sev"] != INFO
                   for f in self.findings):
            self.add(INFO, "KEEPOUT", ref, f"{what}: free of copper" + (" and at the board edge" if r.get("edge")
                                                                         else ""), kid)

    # -------------------------------------------------------------- run, report
    def run(self):
        self.gate()
        self.rules()
        return self

    def errors(self):
        return [f for f in self.findings if f["sev"] == ERR]

    def report(self):
        errs = self.errors()
        warns = [f for f in self.findings if f["sev"] == WARN]
        L = [f"# Datasheets and part rules - {self.name}\n",
             f"{len(errs)} error(s), {len(warns)} warning(s), {self.rules_run} rule(s) checked. Every part that is not "
             "a generic passive needs a spec that cites its datasheet (docs/part-spec-format.md). The datasheets are "
             "not quoted here.\n"]
        if self.findings:
            L.append("## Findings\n\n| sev | id | detail |\n|---|---|---|")
            order = {ERR: 0, WARN: 1, INFO: 2}
            for f in sorted(self.findings, key=lambda f: (order[f["sev"]], verc.natkey(f["ref"]))):
                L.append(f"| {f['sev']} | {f['id']} | {f['msg'].replace('|', '/')} |")
            L.append("")
        L.append("## Parts\n\n| refs | part | spec | datasheet | status |\n|---|---|---|---|---|")
        for row in self.rows:
            L.append("| " + " | ".join(str(v).replace("|", "/") for v in row) + " |")
        return "\n".join(L) + "\n"


class RuleError(Exception):
    pass


def gate_code(src, problem):
    """the finding for a document's problem (tools/datasheets.py resolve)"""
    if not problem:
        return None
    if not isinstance(src, dict) or "has no sha256" in problem or problem.startswith("names"):
        return "NO_DATASHEET"
    if "is not the PDF the spec was written from" in problem or "has another sha256" in problem:
        return "DATASHEET_SHA"
    return "DATASHEET_MISSING"


def fmt_ohm(v):
    if v is None:
        return "?"
    for d, u in ((1e6, "M"), (1e3, "k")):
        if v >= d:
            return f"{v / d:g} {u}ohm"
    return f"{v:g} ohm"


def fmt_farad(v):
    if v is None:
        return "?"
    for d, u in ((1e-3, "mF"), (1e-6, "uF"), (1e-9, "nF"), (1e-12, "pF")):
        if v >= d * 0.999:
            return f"{v / d:g} {u}"
    return f"{v:g} F"


# ---------------------------------------------------------------- geometry (mm)
def seg_pt_dist(a, b, p):
    ax, ay = a
    bx, by = b
    dx, dy = bx - ax, by - ay
    L2 = dx * dx + dy * dy
    t = 0.0 if L2 == 0 else max(0.0, min(1.0, ((p[0] - ax) * dx + (p[1] - ay) * dy) / L2))
    return math.hypot(ax + t * dx - p[0], ay + t * dy - p[1])


def _cross(a, b, c, d):
    def o(p, q, r):
        return (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])
    d1, d2, d3, d4 = o(a, b, c), o(a, b, d), o(c, d, a), o(c, d, b)
    return (d1 > 0) != (d2 > 0) and (d3 > 0) != (d4 > 0)


def seg_seg_dist(a, b, c, d):
    if _cross(a, b, c, d):
        return 0.0
    return min(seg_pt_dist(a, b, c), seg_pt_dist(a, b, d), seg_pt_dist(c, d, a), seg_pt_dist(c, d, b))


def seg_rect_dist(a, b, rect):
    x0, y0, x1, y1 = rect
    if x0 <= a[0] <= x1 and y0 <= a[1] <= y1:
        return 0.0
    edges = [((x0, y0), (x1, y0)), ((x1, y0), (x1, y1)), ((x1, y1), (x0, y1)), ((x0, y1), (x0, y0))]
    return min(seg_seg_dist(a, b, e0, e1) for e0, e1 in edges)


def point_in_poly(p, pts):
    x, y = p
    inside_ = False
    n = len(pts)
    for i in range(n):
        (ax, ay), (bx, by) = pts[i], pts[(i + 1) % n]
        if (ay > y) != (by > y) and x < (bx - ax) * (y - ay) / ((by - ay) or 1e-12) + ax:
            inside_ = not inside_
    return inside_


def poly_rect_overlap(pts, rect):
    """a polygon (zone fill, pad outline) and an axis-parallel rectangle share area: a vertex inside the other, or
    crossing edges"""
    x0, y0, x1, y1 = rect
    if any(x0 <= q[0] <= x1 and y0 <= q[1] <= y1 for q in pts):
        return True
    corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
    if len(pts) >= 3 and any(point_in_poly(c, pts) for c in corners):
        return True
    edges = [(corners[i], corners[(i + 1) % 4]) for i in range(4)]
    n = len(pts)
    return any(_cross(pts[i], pts[(i + 1) % n], e0, e1) for i in range(n) for e0, e1 in edges)


def inside(p, segs):
    """p inside the board outline (its Edge.Cuts segments; an even-odd ray count over all of them)"""
    x, y = p
    n = 0
    for ax, ay, bx, by in segs:
        if (ay > y) != (by > y) and x < (bx - ax) * (y - ay) / ((by - ay) or 1e-12) + ax:
            n += 1
    return n % 2 == 1


# ---------------------------------------------------------------- one spec without a board
def check_spec(path, board):
    """a spec's own checks (its PDF, its quotes) - for writing a spec before the netlist exists"""
    with open(path) as f:
        s = yaml.safe_load(f) or {}
    s["_file"] = os.path.relpath(path, ROOT)
    c = Check.__new__(Check)
    c.dir, c.name, c.findings, c.waived, c.docs, c.texts, c.rows = os.path.abspath(board or os.path.dirname(
        os.path.dirname(os.path.abspath(path)))), "", [], {}, {}, {}, []
    _path, problem = c.documents(s)["source"]
    if problem:
        c.add(ERR, gate_code(s.get("source"), problem), s.get("mpn", "?"), f"{s['_file']}: its datasheet {problem}")
    bad, n = c.verify_cites(s.get("mpn", "?"), s)
    return c, n


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("board", nargs="?", help="board directory (run/state/circuit_graph.json)")
    ap.add_argument("--part", help="only this reference")
    ap.add_argument("--spec", help="only this spec's own checks (its PDF, its quotes)")
    ap.add_argument("--md", help="the report (default run/out/speccheck_report.md)")
    ap.add_argument("-q", "--quiet", action="store_true", help="no INFO lines")
    a = ap.parse_args()
    if a.spec:
        c, n = check_spec(a.spec, a.board)
        for f in c.findings:
            print(f"{f['sev']:5} {f['id']:<28} {f['msg']}")
        errs = c.errors()
        print(f"{n} quote(s) checked")
        print(f"SPECCHECK_{'FAIL' if errs else 'OK'}: {len(errs)} error(s)")
        return 1 if errs else 0
    if not a.board:
        ap.error("a board directory (or --spec)")
    if not os.path.exists(os.path.join(a.board, "run", "state", "circuit_graph.json")):
        print("SPECCHECK_FAIL: the board has no netlist (run/state/circuit_graph.json): nothing can be checked "
              "against its datasheets")
        return 1
    c = Check(a.board, a.part).run()
    md = a.md or os.path.join(a.board, "run", "out", "speccheck_report.md")
    os.makedirs(os.path.dirname(md), exist_ok=True)
    with open(md, "w") as f:
        f.write(c.report())
    order = {ERR: 0, WARN: 1, INFO: 2}
    for f in sorted(c.findings, key=lambda f: (order[f["sev"]], verc.natkey(f["ref"]))):
        if f["sev"] == INFO and a.quiet:
            continue
        print(f"{f['sev']:5} {f['id']:<28} {f['msg']}")
    errs = c.errors()
    warns = [f for f in c.findings if f["sev"] == WARN]
    print(f"report: {md}")
    if errs:
        print(f"SPECCHECK_FAIL: {len(errs)} error(s), {len(warns)} warning(s)")
        return 1
    if warns:
        print(f"SPECCHECK_WARN: {len(warns)} warning(s), {c.rules_run} rule(s) checked")
        return 0
    print(f"SPECCHECK_OK: {c.rules_run} rule(s) checked")
    return 0


if __name__ == "__main__":
    sys.exit(main())
