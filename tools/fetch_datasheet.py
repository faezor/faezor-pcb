#!/usr/bin/env python3
"""Fetch a datasheet PDF by LCSC C-number (or JLC keyword/MPN) and extract text.

LCSC's product-detail `pdfUrl` (datasheet.lcsc.com/...) serves the real PDF.
JLC's `dataManualUrl` returns an HTML viewer page - not used.

  fetch_datasheet.py C730123            -> datasheets/C730123.pdf + .txt
  fetch_datasheet.py TCAN1044VDRQ1      -> resolves via JLC search first
  fetch_datasheet.py C730123 --grep FT_ # search the extracted text
  fetch_datasheet.py C730123 --board boards/<b>
                                        -> also boards/<b>/research/<MPN>.pdf, and the spec's `source:` line
                                           (file in the board + sha256 + url): the board keeps its datasheets
  fetch_datasheet.py --fill boards/<b>  every PDF the board's specs cite (source:, docs:) that is not there: a
                                        `file` into the board, a url-only source into the cache
                                        datasheets/sha256/ - from a PDF on this machine with that sha256
                                        (datasheets/, cache/), else downloaded from its url; the sha256 is checked
  fetch_datasheet.py --fill specs/parts/X.yaml   the same for one spec
  fetch_datasheet.py --add <file.pdf>.. a PDF downloaded by hand (a vendor login) into the cache by its sha256

PDFs never go into git (vendors' copyright): research/**/*.pdf is ignored; tools/datasheets.py has the layout.

When LCSC's copy is missing or old: the vendor's own direct PDF link (--url), or a distributor's mirror of it (some
vendor sites block scripted downloads).
"""
import argparse, hashlib, json, os, re, shutil, subprocess, sys, urllib.request
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import parts
import datasheets as DS

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DEST = os.environ.get("PCB_WB_DATASHEETS", os.path.join(ROOT, "datasheets"))


def resolve(q):
    if re.fullmatch(r"[Cc]\d+", q):
        return q.upper()
    hits = parts.jlc_search(q, 5)
    if not hits:
        sys.exit(f"no JLC part matches {q!r}")
    exact = [h for h in hits if (h.get("componentModelEn") or "").upper() == q.upper()]
    h = (exact or hits)[0]
    print(f"{q} -> {h['componentCode']} ({h.get('componentModelEn')})", file=sys.stderr)
    return h["componentCode"]


def fetch(code, url=None):
    """the PDF (cached in datasheets/<code>.pdf) and its text; (pdf, txt, url) - url None when it was cached"""
    os.makedirs(DEST, exist_ok=True)
    pdf = os.path.join(DEST, f"{code}.pdf")
    upath = os.path.join(DEST, f"{code}.url")
    if os.path.exists(pdf) and not url and os.path.exists(upath):
        url = open(upath).read().strip() or None
    if not os.path.exists(pdf):
        url = url or parts.lookup(code)["datasheet"]
        if not url:
            sys.exit(f"{code}: LCSC lists no datasheet")
        req = urllib.request.Request(url, headers={"User-Agent": parts.UA})
        data = urllib.request.urlopen(req, timeout=60).read()
        if not data.startswith(b"%PDF"):
            sys.exit(f"{code}: {url} did not return a PDF ({data[:60]!r})")
        open(pdf, "wb").write(data)
        open(upath, "w").write(url + "\n")
    txt = pdf[:-4] + ".txt"
    if not os.path.exists(txt):
        subprocess.run(["pdftotext", "-layout", pdf, txt], check=True)
    return pdf, txt, url


def into_board(pdf, board, name, url=None):
    """copy the PDF into the board's research/ (the board keeps it; specs cite it there); the spec's source line"""
    safe = re.sub(r"[^A-Za-z0-9._-]+", "_", name).strip("._") or "datasheet"
    rel = f"research/{safe}.pdf"
    dest = os.path.join(board, rel)
    os.makedirs(os.path.dirname(dest), exist_ok=True)
    shutil.copyfile(pdf, dest)
    sha = hashlib.sha256(open(dest, "rb").read()).hexdigest()
    src = f"source: {{file: {rel}, sha256: {sha}" + (f", url: {json.dumps(url)}" if url else "") + "}"
    return dest, src


def local_pdfs():
    """PDFs already on this machine that could be a spec's (the datasheet caches, the vendor downloads in cache/)"""
    # PCB_WB_PDF_SEARCH: more folders to look in (colon-separated), e.g. another checkout's caches
    roots = [DEST, os.path.join(ROOT, "cache")] + [p for p in os.environ.get("PCB_WB_PDF_SEARCH", "").split(":") if p]
    skip = {"boardq", "autoplace", "bench", "pcbjam", "text", "kicad9_fp", "jlcfp", "3d_downloads", "venv", "occ-venv",
            "rs-target", "target", ".git"}
    for r in roots:
        for dp, dns, fns in os.walk(r):
            dns[:] = [d for d in dns if d not in skip]
            for f in fns:
                if f.lower().endswith(".pdf"):
                    yield os.path.join(dp, f)


_by_sha = None


def find_local(sha):
    global _by_sha
    if _by_sha is None:
        _by_sha = {}
        for pth in local_pdfs():
            try:
                _by_sha.setdefault(DS.sha256_file(pth), pth)
            except OSError:
                pass
    return _by_sha.get(sha)


def fill_entry(entry, board, what):
    """one source / docs entry: its PDF where the spec says (board file, or the cache); a line saying what was done"""
    if not isinstance(entry, dict) or not DS.SHA.match(str(entry.get("sha256") or "")):
        return f"FILL_SKIP {what}: no sha256 (not a PDF source)"
    sha = entry["sha256"]
    path, problem = DS.resolve(entry, board)
    if path:
        return f"FILL_OK {what}: {os.path.relpath(path, ROOT) if path.startswith(ROOT) else path}"
    dest = DS.board_file(board, entry["file"]) if entry.get("file") else DS.cache_path(sha)
    if not dest:
        return f"FILL_FAIL {what}: {problem}"
    src = find_local(sha)
    how = f"from {os.path.relpath(src, ROOT) if src and src.startswith(ROOT) else src}" if src else ""
    if not src:
        if not entry.get("url"):
            return f"FILL_FAIL {what}: not on this machine and no url"
        try:
            data = DS.fetch_url(entry["url"])
        except Exception as e:
            return f"FILL_FAIL {what}: {entry['url']}: {e}"
        got = hashlib.sha256(data).hexdigest()
        if got != sha:
            return f"FILL_FAIL {what}: {entry['url']} gives another PDF (sha256 {got[:12]}..., the spec wants {sha[:12]}...)"
        tmp = f"{dest}.{os.getpid()}.tmp"
        os.makedirs(os.path.dirname(dest), exist_ok=True)
        open(tmp, "wb").write(data)
        os.replace(tmp, dest)
        how = f"downloaded {entry['url']}"
    else:
        os.makedirs(os.path.dirname(dest), exist_ok=True)
        shutil.copyfile(src, dest)
    return f"FILL_OK {what}: {os.path.relpath(dest, ROOT) if dest.startswith(ROOT) else dest} ({how})"


def fill(target):
    """--fill: a board (every spec its parts use) or one spec file"""
    import yaml
    import verc
    if target.endswith((".yaml", ".yml")):
        specs = [(yaml.safe_load(open(target)) or {}, os.path.dirname(os.path.dirname(os.path.abspath(target))))]
        specs[0][0]["_file"] = target
    else:
        g = json.load(open(os.path.join(target, "run", "state", "circuit_graph.json")))
        _all, index = verc.load_specs(verc.spec_dirs(target))
        seen, specs = set(), []
        for c in g["components"]:
            s = verc.spec_for(c, index)
            if s and s["_file"] not in seen:
                seen.add(s["_file"])
                specs.append((s, target))
    bad = 0
    for s, board in specs:
        entries = [("source", s.get("source"))] + [(k, v) for k, v in (s.get("docs") or {}).items()]
        for k, e in entries:
            if not isinstance(e, dict):
                continue
            line = fill_entry(e, board, f"{s['_file']} {k}")
            bad += line.startswith("FILL_FAIL")
            print(line)
    return 1 if bad else 0


def main():
    if "--fill" in sys.argv or "--add" in sys.argv:
        ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
        ap.add_argument("--fill", help="a board directory or a spec file")
        ap.add_argument("--add", nargs="+", help="PDFs into the cache by sha256")
        a = ap.parse_args()
        if a.add:
            for f in a.add:
                if not DS.is_pdf(f):
                    sys.exit(f"{f}: not a PDF")
                dest = DS.put(f)
                print(f"ADDED {f}: sha256 {os.path.basename(dest)[:-4]} -> {os.path.relpath(dest, ROOT)}")
            return 0
        return fill(a.fill)
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("part", help="C-number or MPN/keyword")
    ap.add_argument("--url", help="download from this URL instead (e.g. TI symlink)")
    ap.add_argument("--grep", help="regex to search in the extracted text")
    ap.add_argument("-C", type=int, default=1, help="context lines for --grep")
    ap.add_argument("--board", help="also copy it into this board's research/ and print the spec's source line")
    ap.add_argument("--name", help="file name in research/ (default: the MPN, else the C-number)")
    a = ap.parse_args()
    code = a.part if a.url and not re.fullmatch(r"[Cc]\d+", a.part) else resolve(a.part)
    pdf, txt, url = fetch(code, a.url)
    print(pdf)
    if a.board:
        name = a.name or (a.part if not re.fullmatch(r"[Cc]\d+", a.part) else None)
        if not name:
            try:
                name = parts.lookup(code).get("mpn") or code
            except Exception:
                name = code
        dest, src = into_board(pdf, a.board, name, url or a.url)
        print(dest)
        print(src)
    if a.grep:
        lines = open(txt, errors="replace").read().splitlines()
        rx = re.compile(a.grep, re.I)
        for i, l in enumerate(lines):
            if rx.search(l):
                lo, hi = max(0, i - a.C), min(len(lines), i + a.C + 1)
                print(f"--- line {i + 1}")
                print("\n".join(lines[lo:hi]))


if __name__ == "__main__":
    sys.exit(main())
