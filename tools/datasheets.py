#!/usr/bin/env python3
"""Datasheet PDFs behind the part specs: where a spec's PDF is, whether it is the file the spec was written from
(sha256), and its text for checking the spec's quotes (pdftotext per page, normalised, cached by sha256).

PDFs never go into git (the vendors' copyright). Two places hold them:
  * a board's own research/ - `source: {file: research/x.pdf, sha256: ...}`. faezor.ai keeps only the board
    folder, so a site board always cites its PDFs there (uploads land in research/uploads/).
  * the workbench's git-ignored cache - `source: {url: ..., sha256: ...}` without `file`: the PDF is
    datasheets/sha256/<sha256>.pdf, filled by `tools/fetch_datasheet.py --fill <board|spec>` (downloads the url and
    checks the sha256) or `tools/fetch_datasheet.py --add <file.pdf>` (a file someone downloaded by hand, e.g. behind a
    vendor login). The workbench's own boards and examples cite their datasheets this way.
PCB_WB_DATASHEETS moves the cache (default: <workbench>/datasheets).

Quote check (tools/speccheck.py): a quote counts as found when it occurs in the text of a page after both are
normalised - Unicode NFKC (ligatures, full-width forms), dashes and quotes unified, micro and ohm signs spelled out,
soft hyphens and zero-width characters dropped, a word broken over a line end joined, whitespace collapsed, case
folded - in either of pdftotext's two readings of the page (-layout, and the reading order without it); failing that,
in a loose form that keeps only letters, digits and . , % + < > = / : (for quotes across a hyphenated line break or a
table's column gaps).
"""
import hashlib, json, os, re, shutil, subprocess, unicodedata, urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CACHE = os.environ.get("PCB_WB_DATASHEETS") or os.path.join(ROOT, "datasheets")
UA = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0 Safari/537.36"
TEXT_VERSION = 1
SHA = re.compile(r"^[0-9a-f]{64}$")


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def is_pdf(path):
    try:
        with open(path, "rb") as f:
            return b"%PDF-" in f.read(1024)
    except OSError:
        return False


def cache_path(sha):
    return os.path.join(CACHE, "sha256", f"{sha}.pdf")


def board_file(board, rel):
    """a path in the board (no .., no absolute path, no link out of the board); None when it is not one"""
    if not board or not rel or os.path.isabs(rel) or ".." in rel.replace("\\", "/").split("/"):
        return None
    full = os.path.join(board, rel)
    real, root = os.path.realpath(full), os.path.realpath(board)
    return full if real == root or real.startswith(root + os.sep) else None


def resolve(src, board):
    """a source / document entry -> (pdf path or None, problem or None). `file` is looked up in the board only (a
    missing file is a problem even when the cache has its sha256); without `file` the cache by sha256."""
    if not isinstance(src, dict):
        return None, "names no PDF (a text, not {file|url, sha256})"
    sha = str(src.get("sha256") or "").lower()
    if not SHA.match(sha):
        return None, "has no sha256 of its PDF"
    rel = src.get("file")
    if rel:
        path = board_file(board, str(rel))
        if not path:
            return None, f"file {rel} is not a path in the board"
        if not os.path.isfile(path):
            return None, f"{rel} is missing"
        if not is_pdf(path):
            return None, f"{rel} is not a PDF"
        got = sha256_file(path)
        if got != sha:
            return None, f"{rel} is not the PDF the spec was written from (sha256 {got[:12]}... != {sha[:12]}...)"
        return path, None
    if not src.get("url"):
        return None, "names neither a file in the board nor a url"
    path = cache_path(sha)
    if not os.path.isfile(path):
        return None, (f"is not in the datasheet cache ({os.path.relpath(path, ROOT)}): python3 tools/fetch_datasheet.py "
                      "--fill <board>, or --add <file.pdf> for a PDF downloaded by hand")
    got = sha256_file(path)
    if got != sha:
        return None, f"the cached PDF {os.path.relpath(path, ROOT)} has another sha256 ({got[:12]}...): fetch it again"
    return path, None


def fetch_url(url, timeout=90):
    """the bytes behind url; must be a PDF (vendors answer blocked scripts with HTML)"""
    req = urllib.request.Request(url, headers={"User-Agent": UA, "Accept": "application/pdf,*/*"})
    data = urllib.request.urlopen(req, timeout=timeout).read()
    if b"%PDF-" not in data[:1024]:
        raise ValueError(f"{url} did not return a PDF ({data[:60]!r})")
    return data


def put(src_path, sha=None):
    """a PDF into the cache under its sha256 (checked when given); its path there"""
    got = sha256_file(src_path)
    if sha and got != sha:
        raise ValueError(f"{src_path}: sha256 {got} != {sha}")
    dest = cache_path(got)
    os.makedirs(os.path.dirname(dest), exist_ok=True)
    if not os.path.exists(dest):
        tmp = f"{dest}.{os.getpid()}.tmp"
        shutil.copyfile(src_path, tmp)
        os.replace(tmp, dest)
    return dest


# ---------------------------------------------------------------- text
_DASH = dict.fromkeys(map(ord, "‐‑‒–—―−⁃﹘﹣－"), "-")
_QUOT = {ord("“"): '"', ord("”"): '"', ord("„"): '"', ord("″"): '"', ord("‘"): "'",
         ord("’"): "'", ord("‚"): "'", ord("′"): "'", ord("´"): "'", ord("`"): "'"}
_ZW = re.compile("[­​-‏⁠﻿]")


def norm(s):
    """the text as quotes are compared with it (see the module's docstring)"""
    s = unicodedata.normalize("NFKC", s or "")
    s = _ZW.sub("", s).translate(_DASH).translate(_QUOT)
    s = s.replace("μ", "u").replace("µ", "u").replace("Ω", " ohm ").replace("Ω", " ohm ")
    s = re.sub(r"(\w)-[ \t]*\n\s*(\w)", r"\1\2", s)   # a word broken over a line end
    return re.sub(r"\s+", " ", s).strip().casefold()


def loose(s):
    return re.sub(r"[^0-9a-z.,%+<>=/:]", "", norm(s))


def _pdftotext(path, layout):
    args = ["pdftotext", "-enc", "UTF-8"] + (["-layout"] if layout else []) + [path, "-"]
    r = subprocess.run(args, capture_output=True, text=True, errors="replace", timeout=300)
    if r.returncode != 0:
        raise RuntimeError(f"pdftotext {os.path.basename(path)}: {r.stderr.strip()[:200]}")
    return r.stdout.split("\f")


def pages(path, sha=None):
    """the PDF's pages, normalised: [{"l": layout reading, "r": reading order}], cached as datasheets/text/<sha>.json"""
    sha = sha or sha256_file(path)
    cp = os.path.join(CACHE, "text", f"{sha}.json")
    try:
        with open(cp) as f:
            d = json.load(f)
        if d.get("v") == TEXT_VERSION:
            return d["pages"]
    except (OSError, ValueError):
        pass
    lay, raw = _pdftotext(path, True), _pdftotext(path, False)
    n = max(len(lay), len(raw))
    out = [{"l": norm(lay[i] if i < len(lay) else ""), "r": norm(raw[i] if i < len(raw) else "")} for i in range(n)]
    while out and not out[-1]["l"] and not out[-1]["r"]:
        out.pop()   # the empty piece after the last form feed
    try:
        os.makedirs(os.path.dirname(cp), exist_ok=True)
        tmp = f"{cp}.{os.getpid()}.tmp"
        with open(tmp, "w") as f:
            json.dump({"v": TEXT_VERSION, "pages": out}, f)
        os.replace(tmp, cp)
    except OSError:
        pass   # a read-only cache: the text is made again next time
    return out


def find_quote(pgs, quote):
    """the pages (1-based) whose text holds the quote: strict first, else loose; a quote over a page break counts for
    the page it starts on"""
    q = norm(quote)
    if not q:
        return []
    hits = [i + 1 for i, p in enumerate(pgs) if q in p["l"] or q in p["r"]]
    if hits:
        return hits
    ql = re.sub(r"[^0-9a-z.,%+<>=/:]", "", q)
    if not ql:
        return []
    lp = [(re.sub(r"[^0-9a-z.,%+<>=/:]", "", p["l"]), re.sub(r"[^0-9a-z.,%+<>=/:]", "", p["r"])) for p in pgs]
    hits = [i + 1 for i, (a, b) in enumerate(lp) if ql in a or ql in b]
    if hits:
        return hits
    for i in range(len(lp) - 1):   # across a page break
        for k in (0, 1):
            joined = lp[i][k] + lp[i + 1][k]
            if ql in joined:
                return [i + 1]
    return []
