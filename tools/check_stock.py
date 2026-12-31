#!/usr/bin/env python3
"""Stock gate for a JLC BOM (bom_jlc.csv: Comment,Designator,Footprint,LCSC Part #).

Fails (exit 1) when any line has less than --margin x the parts needed in
JLC's assembly pool. LCSC warehouse stock is shown for context only - a PCBA
order cannot consume it directly.

  check_stock.py boards/<board>/run/out/bom_jlc.csv --boards 3
"""
import argparse, csv, os, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import parts


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("bom")
    ap.add_argument("--boards", type=int, default=3, help="boards to assemble")
    ap.add_argument("--margin", type=float, default=3.0,
                    help="require stock >= margin * needed (stock moves)")
    ap.add_argument("--fresh", action="store_true", help="bypass cache")
    ap.add_argument("--quiet", action="store_true", help="print failures only")
    a = ap.parse_args()
    ttl = 0 if a.fresh else parts.TTL
    if not parts.online():
        board = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(a.bom))))
        f = parts.write_selfcheck(board, a.boards)
        print(f"STOCK_WARN: no network here - stock not checked; check it yourself: {os.path.relpath(f, board)}")
        return 0

    rows = list(csv.DictReader(open(a.bom)))
    # the board's erc.yaml `waive:` ids STOCK:<ref> (a consigned part: no LCSC number by design)
    waived = set()
    erc = os.path.join(os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(a.bom)))), "erc.yaml")
    if os.path.exists(erc):
        import yaml
        waived = {w["id"] for w in (yaml.safe_load(open(erc)) or {}).get("waive") or [] if "why" in w}
    fails, total = [], 0.0
    fmt = "{:<6} {:>10} {:<24} {:>4} {:>8} {:>8} {:>9} {:>8}  {}"
    if not a.quiet:
        print(fmt.format("", "LCSC", "MPN", "need", "JLC", "LCSC", "type", "$/pc", "refs"))
    for r in rows:
        code = (r.get("LCSC Part #") or "").strip()
        refs = r["Designator"]
        need = len(refs.split(",")) * a.boards
        if not code and all(f"STOCK:{x.strip()}" in waived for x in refs.split(",")):
            print(fmt.format("WAIVED", "-", r["Comment"][:24], need, "-", "-", "-", "-", refs))
            continue
        if not code:
            fails.append((refs, "no LCSC part number"))
            print(fmt.format("FAIL", "-", r["Comment"][:24], need, "-", "-", "-", "-", refs))
            continue
        rec = parts.lookup(code, ttl)
        js = rec["jlc_stock"] or 0
        ok = js >= a.margin * need
        status = "ok" if ok else ("LOW" if js >= need else "FAIL")
        if not ok:
            fails.append((refs, f"{code} JLC stock {js} < {a.margin:g}x{need}"))
        if "jlc_error" in rec:
            status = "ERR"
            fails.append((refs, f"{code} lookup error: {rec['jlc_error']}"))
        price = parts.unit_price(rec["jlc_prices"], need)
        if price:
            total += price * need
        if not a.quiet or status != "ok":
            print(fmt.format(status, code, (rec["mpn"] or r["Comment"])[:24], need, js,
                             rec["lcsc_stock"] if rec["lcsc_stock"] is not None else "?",
                             rec["jlc_type"] or "?", f"{price:.3f}" if price else "?", refs))
    print(f"\nparts cost ~${total:.2f} for {a.boards} boards (JLC pool prices, excl. "
          f"extended-part setup fees and assembly)")
    if fails:
        print(f"STOCK_FAIL: {len(fails)} line(s)")
        for refs, why in fails:
            print(f"  {refs}: {why}")
        return 1
    print("STOCK_OK")
    return 0


if __name__ == "__main__":
    sys.exit(main())
