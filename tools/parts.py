#!/usr/bin/env python3
"""JLC / LCSC part lookups without an API key.

Uses the same unauthenticated JSON endpoints that jlcpcb.com's parts library
and lcsc.com's product pages call. Undocumented: they can change or rate-limit
at any time, so every response is cached on disk (default 6 h) and callers
should query once per BOM line, not in loops.

Two DIFFERENT stock pools:
  jlc   - JLC assembly pool (what a PCBA order consumes). Authoritative for PCBA.
  lcsc  - LCSC warehouse (what "Global Sourcing"/pre-order draws on).

CLI:
  parts.py C730123                  # both pools, prices, datasheet URL
  parts.py C84681 C47773 C7519,C2286  # several codes in one call, fetched concurrently, printed in order
  parts.py --search TCAN1044        # keyword/MPN search in JLC's library
"""
import argparse, hashlib, json, os, sys, time, urllib.request
from concurrent.futures import ThreadPoolExecutor

WORKERS = int(os.environ.get("PCB_PARTS_WORKERS", 6))  # concurrent lookups (each still pauses after a live request)

UA = "Mozilla/5.0 (X11; Linux) pcb-workbench"
CACHE = os.environ.get("PCB_WB_CACHE", os.path.expanduser("~/.cache/pcb-workbench"))
TTL = float(os.environ.get("PCB_WB_TTL", 6 * 3600))

JLC_URL = ("https://jlcpcb.com/api/overseas-pcb-order/v1/shoppingCart/"
           "smtGood/selectSmtComponentList")
LCSC_URL = "https://wmsc.lcsc.com/ftps/wm/product/detail?productCode={}"


def online(host="jlcpcb.com", timeout=3.0):
    """JLC / LCSC reachable from here (a sandboxed workbench has no network)"""
    import socket
    try:
        socket.create_connection((host, 443), timeout=timeout).close()
        return True
    except OSError:
        return False


def write_selfcheck(board, boards=3):
    """run/out/jlc_selfcheck.md: what the JLC checks would have looked up, for the agent to check from its own machine
    (this server does not query JLC for sandboxed agents: one shared address would be rate-limited) -> its path"""
    import csv
    bom = os.path.join(board, "run", "out", "bom_jlc.csv")
    rows = list(csv.DictReader(open(bom))) if os.path.exists(bom) else []
    full = os.path.join(board, "run", "out", "bom_full.csv")
    value = {r.get("Designator", ""): r.get("Value", "") for r in csv.DictReader(open(full))} if os.path.exists(full) else {}
    out = os.path.join(board, "run", "out", "jlc_selfcheck.md")
    L = ["# JLC checks to do yourself", "",
         "This workbench has no network, and the server does not query JLC for you (one shared address would be "
         "rate-limited). Check these from your own machine with your own web access, and tell the user what you found.",
         "", f"1. **Stock** for {boards} boards: open each part's page (`https://jlcpcb.com/partdetail/<LCSC>`, or "
         "`https://www.lcsc.com/product-detail/<LCSC>.html`) and compare its stock with `need` (keep about 3x need: "
         "stock moves). A part with too little: JLC's pre-order / global sourcing, or a stocked replacement in the "
         "netlist (gen/build.py), then release again.",
         "2. **Placement (CPL)**: JLC compares each part with its own footprint when the order is placed. Tell the user "
         "to check the parts preview there (pin 1 and rotation) after uploading `gerbers_jlcpcb.zip`, `bom_jlc.csv` and "
         "`cpl_jlc.csv`; name the parts with unusual footprints (modules, connectors, L-shaped QFN pins).",
         "3. **Values**: for every resistor, capacitor and inductor compare the resistance / capacitance / inductance "
         "on the part's page with the `value` column. The gate (`tools/valuecheck.py`, run/out/value_check.txt) has read "
         "the manufacturer part numbers it knows; the order numbers it cannot look up from here. A part of another "
         "value under the right symbol passes every other check.", "",
         "| LCSC | part | value | refs | need |", "|---|---|---|---|---|"]
    for r in rows:
        code = (r.get("LCSC Part #") or "").strip()
        refs = r.get("Designator", "")
        part = r.get("Comment") or r.get("MPN") or ""
        L.append(f"| {code or '(none)'} | {part} | {value.get(refs, '')} | {refs} | "
                 f"{len([x for x in refs.split(',') if x.strip()]) * boards} |")
    open(out, "w").write("\n".join(L) + "\n")
    return out


def _http(url, body=None, timeout=30):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(url, data=data, headers={
        "User-Agent": UA, "Content-Type": "application/json",
        "Accept": "application/json"})
    with urllib.request.urlopen(req, timeout=timeout) as r:
        return json.loads(r.read())


def _cached(key, fn, ttl=TTL):
    os.makedirs(CACHE, exist_ok=True)
    path = os.path.join(CACHE, hashlib.sha1(key.encode()).hexdigest() + ".json")
    if ttl > 0 and os.path.exists(path) and time.time() - os.path.getmtime(path) < ttl:
        return json.load(open(path))
    val = fn()
    tmp = f"{path}.{os.getpid()}.{id(val)}.tmp"  # atomic: concurrent lookups never read a half-written file
    json.dump(val, open(tmp, "w"))
    os.replace(tmp, path)
    time.sleep(0.3)  # be polite between live requests
    return val


def jlc_search(keyword, page_size=10, ttl=TTL):
    """Raw JLC library search results (list of dicts)."""
    def fetch():
        d = _http(JLC_URL, {"keyword": keyword, "currentPage": 1, "pageSize": page_size})
        return (d.get("data") or {}).get("componentPageInfo", {}).get("list") or []
    return _cached(f"jlc:{keyword}:{page_size}", fetch, ttl)


def lcsc_detail(code, ttl=TTL):
    def fetch():
        return _http(LCSC_URL.format(code)).get("result")
    return _cached(f"lcsc:{code}", fetch, ttl)


def lookup(code, ttl=TTL):
    """Normalised record for one LCSC C-number, from both pools."""
    code = code.strip().upper()
    rec = {"code": code, "mpn": None, "jlc_stock": None, "jlc_type": None,
           "jlc_prices": [], "lcsc_stock": None, "lcsc_prices": [],
           "package": None, "datasheet": None, "describe": None, "attrs": {}}
    try:
        hits = [h for h in jlc_search(code, 5, ttl) if h.get("componentCode") == code]
        if hits:
            h = hits[0]
            rec.update(mpn=h.get("componentModelEn"), jlc_stock=h.get("stockCount"),
                       jlc_type={"base": "basic", "expand": "extended"}.get(
                           h.get("componentLibraryType"), h.get("componentLibraryType")),
                       package=h.get("componentSpecificationEn"),
                       describe=h.get("describe"),
                       attrs={x.get("attribute_name_en"): x.get("attribute_value_name")
                              for x in h.get("attributes") or [] if x.get("attribute_name_en")},
                       jlc_prices=[(p["startNumber"], p["productPrice"])
                                   for p in h.get("componentPrices") or []])
            if h.get("preferredComponentFlag"):
                rec["jlc_type"] = "preferred"
        else:
            rec["jlc_stock"] = 0
            rec["jlc_type"] = "not-in-library"
    except Exception as e:  # network / format change: report, don't crash the gate
        rec["jlc_error"] = str(e)
    try:
        d = lcsc_detail(code, ttl)
        if d:
            rec["lcsc_stock"] = d.get("stockNumber")
            rec["mpn"] = rec["mpn"] or d.get("productModel")
            rec["package"] = rec["package"] or d.get("encapStandard")
            rec["datasheet"] = d.get("pdfUrl")  # real PDF; JLC's dataManualUrl is an HTML page
            for x in d.get("paramVOList") or []:  # parametric values (Resistance, Capacitance, ...); JLC's own first
                if x.get("paramNameEn"):
                    rec["attrs"].setdefault(x["paramNameEn"], x.get("paramValueEn"))
            rec["lcsc_prices"] = [(p["ladder"], p["usdPrice"])
                                  for p in d.get("productPriceList") or []]
    except Exception as e:
        rec["lcsc_error"] = str(e)
    return rec


def unit_price(prices, qty):
    best = None
    for start, price in prices:
        if qty >= start:
            best = price
    return best if best is not None else (prices[0][1] if prices else None)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("codes", nargs="*")
    ap.add_argument("--search", help="keyword / MPN search in JLC's library")
    ap.add_argument("--fresh", action="store_true", help="bypass cache")
    ap.add_argument("--json", action="store_true")
    a = ap.parse_args()
    ttl = 0 if a.fresh else TTL
    if a.search:
        for h in jlc_search(a.search, 20, ttl):
            # the value JLC lists for it: a part number alone does not show the decade (500L = 0.5 ohm, 500M = 0.05)
            val = next((x.get("attribute_value_name") for x in h.get("attributes") or []
                        if x.get("attribute_name_en") in ("Resistance", "Capacitance", "Inductance")), None)
            print(f'{h["componentCode"]:>10}  stock {h.get("stockCount", 0):>7}  '
                  f'{h.get("componentLibraryType", ""):6}  {h.get("componentModelEn", "")}  '
                  f'[{h.get("componentSpecificationEn", "")}]' + (f'  {val}' if val else '')
                  + (f'  | {h["describe"][:90]}' if h.get("describe") else ''))
    codes = [c for arg in a.codes for c in arg.replace(",", " ").split() if c]
    with ThreadPoolExecutor(max_workers=max(1, min(WORKERS, len(codes) or 1))) as ex:
        recs = list(ex.map(lambda c: lookup(c, ttl), codes))
    for r in recs:
        if a.json:
            print(json.dumps(r, indent=1))
            continue
        print(f'{r["code"]}  {r["mpn"]}  [{r["package"]}]')
        if r.get("attrs"):  # what the part is, in JLC's / LCSC's own words (value, tolerance, rating)
            print("  values   : " + ", ".join(f"{k} {v}" for k, v in list(r["attrs"].items())[:8]))
        print(f'  JLC pool : {r["jlc_stock"]} ({r["jlc_type"]})  prices {r["jlc_prices"][:4]}')
        print(f'  LCSC     : {r["lcsc_stock"]}  prices {r["lcsc_prices"][:4]}')
        print(f'  datasheet: {r["datasheet"]}')
        for k in ("jlc_error", "lcsc_error"):
            if k in r:
                print(f"  {k}: {r[k]}")


if __name__ == "__main__":
    sys.exit(main())
