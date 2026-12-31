#!/usr/bin/env python3
"""The scrub check: no file in the tree may carry an attribution line, an internal host or name, a private board or a
secret, and no file may have a forbidden name. Runs in CI and before every commit.

  python3 scripts/scrub.py [tree] [--manifest <patterns.yaml>]

The patterns come from --manifest (a file with these keys, or with them under `scrub`) when given, else from
scripts/scrub.yaml. Prints every hit as
path:line: pattern, then SCRUB_OK / SCRUB_FAIL.
"""
import argparse, fnmatch, os, re, sys

import yaml

SKIP_DIRS = {".git", "target", "node_modules", "__pycache__"}
MAX_TEXT = 8 * 1024 * 1024


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("tree", nargs="?", default=os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    ap.add_argument("--manifest")
    a = ap.parse_args()
    src = a.manifest or os.path.join(a.tree, "scripts", "scrub.yaml")
    conf = yaml.safe_load(open(src))
    conf = conf.get("scrub", conf)
    # a pattern is a regular expression, or {pattern, except: [globs of paths where it may appear]}
    pats = []
    for p in conf["patterns"]:
        if isinstance(p, dict):
            pats.append((p["pattern"], re.compile(p["pattern"], re.I), p.get("except", [])))
        else:
            pats.append((p, re.compile(p, re.I), []))
    names = set(conf.get("names", []))
    me = os.path.realpath(__file__)
    hits = 0
    for dirpath, dirs, files in os.walk(a.tree):
        dirs[:] = [d for d in dirs if d not in SKIP_DIRS]
        for d in dirs:
            if d in names:
                print(f"{os.path.relpath(os.path.join(dirpath, d), a.tree)}/: forbidden name")
                hits += 1
        for f in files:
            p = os.path.join(dirpath, f)
            rel = os.path.relpath(p, a.tree)
            if f in names:
                print(f"{rel}: forbidden name")
                hits += 1
            # the check's own pattern lists name what they forbid
            if os.path.realpath(p) == me or rel in ("scripts/scrub.yaml",):
                continue
            if os.path.getsize(p) > MAX_TEXT:
                continue
            try:
                text = open(p, encoding="utf-8").read()
            except (UnicodeDecodeError, OSError):
                continue
            for i, line in enumerate(text.split("\n"), 1):
                for raw, rx, allowed in pats:
                    if any(fnmatch.fnmatch(rel, g) for g in allowed):
                        continue
                    if rx.search(line):
                        print(f"{rel}:{i}: {raw}: {line.strip()[:160]}")
                        hits += 1
    print("SCRUB_OK" if hits == 0 else f"SCRUB_FAIL: {hits} hits")
    sys.exit(1 if hits else 0)


if __name__ == "__main__":
    main()
