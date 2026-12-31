#!/usr/bin/env python3
"""Value gate: every resistor, capacitor and inductor of the netlist is the value its symbol says.

A netlist names such a part twice: by its value (what the circuit needs: "0.05" ohm) and by its order number and
manufacturer part number (what the assembler places: LCSC C25340). No other step compares the two: three 0.5 ohm
current-sense resistors were built under the value 0.05 - the order number of the neighbouring decade (2026-12).

The real value of each part is read up to two ways:
  part number   decoded from the manufacturer part number, for the series in MPN_RULES (works offline)
  order number  JLC's / LCSC's own Resistance / Capacitance / Inductance of the LCSC number (tools/parts.py; needs the
                network - a sandboxed workbench has none: there only the part numbers are read)

  valuecheck.py boards/<board> [--offline] [--fresh] [-q]

VALUE_FAIL  a reading differs from the symbol's value (more than 0.6 %), or the two readings differ from each other
VALUE_WARN  nothing differs, but some lines could be read neither way (listed: compare them by hand)
VALUE_OK    every line was read at least one way and agrees
Waive a part in the board's erc.yaml: waive: [{id: "VALUE:R34", why: "..."}].
"""
import argparse, os, re, sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

TOL = 0.006                                   # E192 neighbours are 1.2 % apart
KIND = {"R": "R", "RN": "R", "C": "C", "L": "L"}     # reference prefix -> what the value is
UNIT = {"R": "ohm", "C": "F", "L": "H"}
ATTR = {"R": "Resistance", "C": "Capacitance", "L": "Inductance"}
SI = {"p": 1e-12, "n": 1e-9, "u": 1e-6, "µ": 1e-6, "μ": 1e-6, "m": 1e-3, "": 1.0, "R": 1.0,
      "k": 1e3, "K": 1e3, "M": 1e6, "G": 1e9}
SKIP = object()                               # a value that is not a resistance / capacitance / inductance


def _first(text):
    """the value itself: "120 1%" -> "120", "100nF/50V" -> "100nF", "600R@100MHz" -> "600R" """
    return re.split(r"[\s/@,;(]", (text or "").strip(), maxsplit=1)[0]


def parse_value(kind, text):
    """A symbol's value in ohm / farad / henry; None when it cannot be read; SKIP when it is not such a value
    (a ferrite bead's impedance under an L reference)."""
    raw = (text or "").strip()
    t = _first(raw)
    if not t:
        return None
    if kind == "R":
        t = re.sub(r"(Ω|Ω|[Oo]hms?)$", "", t)
        m = re.fullmatch(r"(\d+(?:\.\d+)?)([mkKMGR]?)R?", t)          # 10k 4.7k 1M 100R 0 0R 0.05 100mR
        if m:
            return float(m.group(1)) * SI[m.group(2)]
        m = re.fullmatch(r"(\d+)([RkKMGm])(\d+)", t)                   # 4k7 1R5 0R05
        if m:
            return float(m.group(1) + "." + m.group(3)) * SI[m.group(2)]
        m = re.fullmatch(r"R(\d+)", t)                                 # R050
        if m:
            return float("0." + m.group(1))
        return None
    if kind == "L" and ("@" in raw or re.fullmatch(r"\d+(?:\.\d+)?[kK]?(R|Ω|Ω|[Oo]hm)", t)):
        return SKIP                                                    # 600R@100MHz: a bead
    unit = "F" if kind == "C" else "H"
    m = re.fullmatch(r"(\d+(?:\.\d+)?)([pnuµμmPNU])" + unit + r"?(.*)", t)
    if not m:
        return None
    num, pre, rest = m.groups()
    pre = pre.lower() if pre in "PNU" else pre
    if "." not in num and re.fullmatch(r"\d", rest):                   # 4n7 2u2; "100n50" = 100 nF, 50 V
        num += "." + rest
    return float(num) * SI[pre]


def parse_real(kind, text):
    """JLC's / LCSC's attribute ("500mΩ", "49.9kΩ", "100nF", "4.7uH") in ohm / farad / henry, or None"""
    t = (text or "").strip().replace(" ", "")
    unit = {"R": "(?:Ω|Ω|[Oo]hm|R)", "C": "F", "L": "H"}[kind]
    m = re.match(r"(\d+(?:\.\d+)?)([pnuµμmkKMG]?)" + unit, t)
    return float(m.group(1)) * SI[m.group(2)] if m else None


def _eia(code, unit):
    """3 characters: two digits and the number of zeros (104), 8 / 9 as the last digit = x 0.01 / 0.1, or R as the
    decimal point (4R7, R47)"""
    if "R" in code:
        return float(code.replace("R", ".") if not code.startswith("R") else "0." + code[1:]) * unit
    e = int(code[2])
    return int(code[:2]) * {8: 0.01, 9: 0.1}.get(e, 10 ** e) * unit


def _rkm(code):
    """49K9 0R05 10K 100R 0R 1M: the letter is the decimal point and the multiplier"""
    m = re.fullmatch(r"(\d*)([RKM])(\d*)", code)
    return float((m.group(1) or "0") + "." + (m.group(3) or "0")) * {"R": 1.0, "K": 1e3, "M": 1e6}[m.group(2)]


def _uniroyal(code):
    """three digits and the multiplier: a digit = that many zeros, J K L M N = x 0.1 0.01 0.001 0.0001 0.00001
    (1003 = 100 k, 220J = 22 ohm, 100K = 1 ohm, 500L = 0.5 ohm, 500M = 0.05 ohm)"""
    k = code[3]
    return int(code[:3]) * (10 ** int(k) if k.isdigit() else {"J": 1e-1, "K": 1e-2, "L": 1e-3, "M": 1e-4, "N": 1e-5}[k])


_C3 = r"(\d{3}|\dR\d|R\d{2})"
_DIEL = r"(?:NPO|NP0|C0G|COG|X7R|X5R|X7S|X6S|X7T|Y5V)"
# (series, what the value is, pattern with the value code as group 1, code -> value). Only series whose code was
# compared with JLC's own values on real boards (tests/test_valuecheck.py); any other part number is read by its
# order number only.
MPN_RULES = [
    ("UNI-ROYAL chip resistor", "R", r"\d{4}W[0-9A-Z][A-Z](\d{3}[0-9JKLMN])T[0-9A-Z]E", _uniroyal),
    ("UNI-ROYAL power chip resistor", "R", r"[A-Z]{2}\d{3}W[A-Z](\d{3}[0-9JKLMN])T[0-9A-Z]E", _uniroyal),
    ("Yageo chip resistor", "R", r"(?:RC|AC|RT|RL|PE|PA|PT|AF)\d{4}[A-Z]{2}[-A-Z0-9][0-9A-Z]{2}(\d*[RKM]\d*)L", _rkm),
    ("Samsung MLCC", "C", r"CL\d{2}[A-Z]" + _C3 + r"[A-Z][0-9A-Z]{5,7}", lambda c: _eia(c, 1e-12)),
    ("Yageo MLCC", "C", r"(?:CC|AC|CQ)\d{4}[A-Z]{2}" + _DIEL + r"[0-9A-Z][A-Z]{2}" + _C3, lambda c: _eia(c, 1e-12)),
    ("FH MLCC", "C", r"\d{4}(?:CG|[BXFE])" + _C3 + r"[A-Z]\d{3}[A-Z]T", lambda c: _eia(c, 1e-12)),
    ("Murata MLCC", "C", r"G[RCJ][MTJ]\d{2}[0-9A-Z][0-9A-Z]{2}\d[A-Z]" + _C3 + r"[A-Z][0-9A-Z]{3,6}", lambda c: _eia(c, 1e-12)),
    ("CCTC MLCC", "C", r"TCC\d{4}" + _DIEL + _C3 + r"[A-Z]\d{3}[A-Z]T", lambda c: _eia(c, 1e-12)),
    ("KEMET polymer / tantalum", "C", r"T\d{3}[A-Z]" + _C3 + r"[A-Z]\d{3}[0-9A-Z]{2,8}", lambda c: _eia(c, 1e-12)),
    ("Sunlord SWPA inductor", "L", r"SWPA\d{4}S" + _C3 + r"[A-Z]T", lambda c: _eia(c, 1e-6)),
]


def decode_mpn(mpn):
    """(what, value, series) read from a manufacturer part number, or None for a series this file does not know"""
    s = (mpn or "").strip().upper()
    for series, kind, pat, fn in MPN_RULES:
        m = re.fullmatch(pat, s)
        if m:
            try:
                return kind, fn(m.group(1)), series
            except (ValueError, KeyError, IndexError):
                return None
    return None


def same(a, b):
    return abs(a - b) <= TOL * max(abs(a), abs(b))


def fmt(kind, v):
    if v is None:
        return "?"
    if v == 0:
        return "0 " + UNIT[kind]
    for f, p in ((1e9, "G"), (1e6, "M"), (1e3, "k"), (1.0, ""), (1e-3, "m"), (1e-6, "u"), (1e-9, "n"), (1e-12, "p")):
        if abs(v) >= f * 0.9995:
            return ("%.4g %s%s" % (v / f, p, UNIT[kind]))
    return "%.3g %s" % (v, UNIT[kind])


def kind_of(ref):
    return KIND.get(re.match(r"[A-Za-z]*", ref).group(0).upper())


def check(components, lookup=None, waived=()):
    """One row per BOM line of resistors, capacitors and inductors: {refs, kind, value, lcsc, mpn, want, by_mpn,
    by_order, order_mpn, status (ok / FAIL / unread / waived), why}. lookup(code) -> tools/parts.py lookup record
    (None: offline, the order numbers are not read)."""
    groups = {}
    for c in components:
        ref = c.get("ref", "")
        kind = kind_of(ref) if ref and not ref.startswith("#") else None
        if not kind or c.get("dnp"):
            continue
        key = (kind, (c.get("value") or "").strip(), (c.get("lcsc") or "").strip().upper(), (c.get("mpn") or "").strip())
        groups.setdefault(key, []).append(ref)
    nat = lambda r: [int(t) if t.isdigit() else t for t in re.split(r"(\d+)", r)]  # noqa: E731
    rows = []
    for (kind, value, lcsc, mpn), refs in sorted(groups.items(), key=lambda kv: nat(sorted(kv[1], key=nat)[0])):
        refs = sorted(refs, key=nat)
        row = {"refs": refs, "kind": kind, "value": value, "lcsc": lcsc, "mpn": mpn, "want": None, "by_mpn": None,
               "by_order": None, "order_mpn": None, "status": "ok", "why": ""}
        rows.append(row)
        want = parse_value(kind, value)
        if want is SKIP:
            row.update(status="skip", why="not a %s value" % {"R": "resistance", "C": "capacitance", "L": "inductance"}[kind])
            continue
        row["want"] = want
        d = decode_mpn(mpn)
        if d and d[0] == kind:
            row["by_mpn"] = d[1]
        rec = lookup(lcsc) if (lookup and re.fullmatch(r"C\d+", lcsc)) else None
        if rec:
            row["by_order"] = parse_real(kind, (rec.get("attrs") or {}).get(ATTR[kind]))
            row["order_mpn"] = rec.get("mpn")
        why = []
        if want is None:
            why.append("the value %r is not a number with a unit" % value)
        else:
            if row["by_mpn"] is not None and not same(want, row["by_mpn"]):
                why.append("part number %s is %s" % (mpn, fmt(kind, row["by_mpn"])))
            if row["by_order"] is not None and not same(want, row["by_order"]):
                why.append("order number %s is %s" % (lcsc, fmt(kind, row["by_order"])))
        if row["by_mpn"] is not None and row["by_order"] is not None and not same(row["by_mpn"], row["by_order"]):
            why.append("part number %s (%s) and order number %s (%s) are different parts"
                       % (mpn, fmt(kind, row["by_mpn"]), lcsc, fmt(kind, row["by_order"])))
        if why and want is not None:
            row.update(status="FAIL", why="; ".join(why))
        elif want is None or (row["by_mpn"] is None and row["by_order"] is None):
            row.update(status="unread", why="; ".join(why) or (
                "no part number or order number" if not (mpn or lcsc) else "neither its part number nor its order number could be read"))
        if row["status"] == "FAIL" and all("VALUE:" + r in waived for r in refs):
            row["status"] = "waived"
    return rows


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("board")
    ap.add_argument("--offline", action="store_true", help="read the part numbers only (no JLC / LCSC lookups)")
    ap.add_argument("--fresh", action="store_true", help="bypass the lookup cache")
    ap.add_argument("-q", "--quiet", action="store_true", help="print only the lines that are not ok")
    a = ap.parse_args()
    import graphlib
    gp = os.path.join(a.board, "run/state/circuit_graph.json")
    if not os.path.exists(gp):
        print("VALUE_WARN: no netlist (run/state/circuit_graph.json) - nothing compared")
        return 0
    g = graphlib.load(gp)
    waived = set()
    erc = os.path.join(a.board, "erc.yaml")
    if os.path.exists(erc):
        import yaml
        waived = {w["id"] for w in (yaml.safe_load(open(erc)) or {}).get("waive") or [] if "why" in w}
    lookup, net = None, "offline"
    if not a.offline:
        import parts
        if parts.online():
            ttl = 0 if a.fresh else parts.TTL
            codes = sorted({(c.get("lcsc") or "").strip().upper() for c in g["components"]
                            if kind_of(c.get("ref", "") or "#") and not c.get("dnp")} - {""})
            from concurrent.futures import ThreadPoolExecutor
            with ThreadPoolExecutor(parts.WORKERS) as ex:
                recs = dict(zip(codes, ex.map(lambda c: parts.lookup(c, ttl), codes)))
            lookup, net = recs.get, "online"
    rows = check(g["components"], lookup, waived)
    line = "{:<7} {:<22} {:<11} {:<11} {:<24} {:>11} {:>11}  {}"
    if not a.quiet:
        print(line.format("", "refs", "value", "LCSC", "part number", "by part no.", "by order no", ""))
    for r in rows:
        if a.quiet and r["status"] in ("ok", "skip"):
            continue
        refs = ",".join(r["refs"][:3]) + (" +%d" % (len(r["refs"]) - 3) if len(r["refs"]) > 3 else "")
        print(line.format(r["status"], refs, r["value"][:11], r["lcsc"] or "-", (r["mpn"] or "-")[:24],
                          fmt(r["kind"], r["by_mpn"]) if r["by_mpn"] is not None else "-",
                          fmt(r["kind"], r["by_order"]) if r["by_order"] is not None else "-", r["why"]))
    n = lambda s: sum(1 for r in rows if r["status"] == s)  # noqa: E731
    read = "%d of %d lines read (%d by part number, %d by order number, %s)" % (
        n("ok") + n("FAIL") + n("waived"), len(rows) - n("skip"), sum(1 for r in rows if r["by_mpn"] is not None),
        sum(1 for r in rows if r["by_order"] is not None), net)
    fails = [r for r in rows if r["status"] == "FAIL"]
    if fails:
        print("VALUE_FAIL: %d line(s) are not the value their symbol says; %s" % (len(fails), read))
        for r in fails:
            print("  %s (%s): %s" % (",".join(r["refs"]), r["value"], r["why"]))
        return 1
    unread = [r for r in rows if r["status"] == "unread"]
    if unread:
        print("VALUE_WARN: %d line(s) not compared (%s) - compare them by hand; %s" % (
            len(unread), ", ".join(r["refs"][0] + (" +%d" % (len(r["refs"]) - 1) if len(r["refs"]) > 1 else "") for r in unread[:12])
            + (" ..." if len(unread) > 12 else ""), read))
        return 0
    print("VALUE_OK: %s%s" % (read, ", %d waived" % n("waived") if n("waived") else ""))
    return 0


if __name__ == "__main__":
    sys.exit(main())
