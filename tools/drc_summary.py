#!/usr/bin/env python3
"""Summarise a kicad-cli DRC JSON report: counts per type/severity, the open nets (unconnected items by net), and the
items of the listed types.

  python3 tools/drc_summary.py <drc.json> [--show TYPE..] [--limit N] [--json]
"""
import argparse, collections, json, re

NET = re.compile(r"\[([^\]]+)\]")  # kicad-cli names an item's net in brackets: "Pad 3 [GND] of U1 on F.Cu"


def item(v):
    return {"type": v.get("type"), "severity": v.get("severity"), "description": v.get("description"),
            "items": [{"what": i.get("description"), "x": i.get("pos", {}).get("x"), "y": i.get("pos", {}).get("y")}
                      for i in v.get("items", [])]}


def summarize(d, limit=20, show=()):
    """the report as a dict: violations by "type (severity)", unconnected count, open nets (net -> unconnected items),
    and up to `limit` items of each type in `show` ('unconnected' for the unconnected items)"""
    vs, un = d.get("violations", []), d.get("unconnected_items", [])
    by = collections.Counter(f"{v['type']} ({v['severity']})" for v in vs)
    open_nets = collections.Counter()
    for v in un:
        nets = {m for i in v.get("items", []) for m in NET.findall(i.get("description", ""))}
        for n in nets or {"?"}:
            open_nets[n] += 1
    out = {"violations": len(vs), "by_type": dict(by.most_common()), "unconnected": len(un),
           "open_nets": dict(open_nets.most_common())}
    for t in show:
        src = un if t == "unconnected" else [v for v in vs if v["type"] == t]
        out.setdefault("items", {})[t] = [item(v) for v in src[:limit]]
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("drc"); ap.add_argument("--show", nargs="*", default=[]); ap.add_argument("--limit", type=int, default=20)
    ap.add_argument("--json", action="store_true", help="print the summary as JSON")
    a = ap.parse_args()
    s = summarize(json.load(open(a.drc)), a.limit, a.show)
    if a.json:
        print(json.dumps(s, indent=1))
        return
    print("violations:", s["violations"], s["by_type"])
    on = list(s["open_nets"].items())
    print("unconnected:", s["unconnected"], *([dict(on[:15])] if on else []), *([f"+{len(on) - 15} more nets"] if len(on) > 15 else []))
    for t, items in s.get("items", {}).items():
        for v in items:
            print(" ", v["type"], "|", v["description"], "|",
                  " / ".join(f'{i["what"]} @ {i["x"]:.3f},{i["y"]:.3f}' for i in v["items"]))


if __name__ == "__main__":
    main()
