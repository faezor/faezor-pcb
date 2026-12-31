#!/usr/bin/env python3
"""Search Component Search Engine (SamacSys/Mouser) and fetch a part's datasheet, KiCad footprint/symbol and STEP model.

ms.componentsearchengine.com is behind HTTP Basic Auth and its search runs as JavaScript/JSONP. This tool drives a real
headless Chromium (Playwright) with a desktop-laptop fingerprint: the search API rejects a Referer whose searchString
differs from the query, and several manufacturer hosts (Molex) drop plain HTTP clients but serve Chromium normally.

Modes:
  search   the cheap mode: one page load, returns the parts; downloads nothing
  get      a selected part's artifacts: datasheet PDF, KiCad footprint + symbol, 3D STEP

Credentials: CSE_USER / CSE_PASS from the environment, or KEY=value lines in .pcbw.env at the checkout root.
Browser, once per checkout (after pip install -r requirements.txt):
  .venv/bin/playwright install chromium

Examples:
  tools/cse.py search "molex 5041873870"
  tools/cse.py search "STM32F103" --json
  tools/cse.py get "STM32F103C8T6" --out /tmp/stm32     # exact MPN match
  tools/cse.py get "STM32F103" --pick 1                 # the 1-based index from search
  tools/cse.py get --part-id 21302528 --keep-zip
  tools/cse.py get "5041873870" --no-3d

Artifacts land in cache/cse/<MPN>/ by default (cache/ is git-ignored):
  <MPN>.pdf        the datasheet, via CSE's link2.php redirect (the vendor hosts the PDF)
  KiCad/...        .kicad_mod footprint, .kicad_sym symbol, plus the legacy .lib/.dcm/.mod files
  3D/<MPN>.stp     STEP model
  LIB_<MPN>.zip    only with --keep-zip: every CAD format the site offers
"""
import argparse
import html
import json
import os
import re
import shutil
import sys
import zipfile
from pathlib import Path
from urllib.parse import parse_qsl, quote, urlencode, urlsplit, urlunsplit

from playwright.sync_api import Error as PlaywrightError
from playwright.sync_api import TimeoutError as PlaywrightTimeoutError
from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parent.parent
BASE = "https://ms.componentsearchengine.com"
SEARCH_PAGE = f"{BASE}/ga/search.html"
PART_PAGE = f"{BASE}/ga/part.php?partID={{}}"
MODEL_PAGE = f"{BASE}/ga/model.php?partID={{}}"
LINK2 = f"{BASE}/ga/link2.php?a={{}}&t=15"
DEFAULT_OUT = ROOT / "cache" / "cse"

# A search needs only the document, scripts and the JSONP call; ads, images, fonts and the cookie
# widget make a headless run slower and add nothing.
BLOCK_TYPES = {"image", "font", "media", "stylesheet"}
BLOCK_HOSTS = ("ads.supplyframe.com", "analytics.supplyframe.com", "web.cmp.usercentrics.eu")


class CseError(RuntimeError):
    pass


def squash(text, n=300):
    return re.sub(r"\s+", " ", text or "").strip()[:n]


def safe_name(name):
    return re.sub(r"[^A-Za-z0-9._-]+", "_", name or "part").strip("._") or "part"


def load_env_file(path):
    vals = {}
    try:
        lines = path.read_text(encoding="utf-8").splitlines()
    except OSError:
        return vals
    for line in lines:
        line = line.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        key, val = line.split("=", 1)
        key = key.removeprefix("export ").strip()
        vals[key] = val.strip().strip("'\"")
    return vals


def credentials():
    vals = load_env_file(ROOT / ".pcbw.env")
    user = os.environ.get("CSE_USER") or vals.get("CSE_USER")
    password = os.environ.get("CSE_PASS") or vals.get("CSE_PASS")
    if not user or not password:
        raise CseError("set CSE_USER and CSE_PASS (environment, or .pcbw.env at the checkout root)")
    return user, password


def parse_jsonp(text):
    start, end = text.find("{"), text.rfind("}")
    if start < 0 or end <= start:
        raise CseError(f"unexpected search response: {squash(text, 200)!r}")
    return json.loads(text[start:end + 1])


def block_assets(route):
    req = route.request
    if req.resource_type in BLOCK_TYPES or any(host in req.url for host in BLOCK_HOSTS):
        route.abort()
    else:
        route.continue_()


def open_browser(p, timeout):
    launch = {
        "headless": True,
        "args": ["--no-sandbox", "--disable-blink-features=AutomationControlled"],
    }
    chrome = os.environ.get("CSE_CHROME")
    if chrome:
        launch["executable_path"] = chrome
    try:
        browser = p.chromium.launch(**launch)
    except PlaywrightError as e:
        raise CseError(
            "could not start Chromium; run `.venv/bin/playwright install chromium` "
            f"(or set CSE_CHROME): {e}"
        ) from e
    major = browser.version.split(".")[0]
    ua = ("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 "
          f"(KHTML, like Gecko) Chrome/{major}.0.0.0 Safari/537.36")
    user, password = credentials()
    context = browser.new_context(
        http_credentials={"username": user, "password": password},
        user_agent=ua,
        viewport={"width": 1440, "height": 900},
        screen={"width": 1440, "height": 900},
        device_scale_factor=1,
        is_mobile=False,
        has_touch=False,
        locale="en-GB",
        timezone_id="Europe/London",
        color_scheme="light",
        accept_downloads=True,
    )
    context.set_default_timeout(timeout * 1000)
    context.set_default_navigation_timeout(timeout * 1000)
    return browser, context


def search_parts(context, query, offset=0, country="GB", language="en", timeout=60):
    """One search page load; read the site's own JSONP response (the API checks the Referer's searchString)."""
    page = context.new_page()
    page.route("**/*", block_assets)
    try:
        # encodeURIComponent-style %20, not urlencode's '+': the site compares the Referer's raw searchString
        # against the API query and refuses '+' as an inconsistency.
        params = f"searchString={quote(query)}&country={quote(country)}&language={quote(language)}&source=1"
        if offset:
            params += f"&offset={offset}"
        url = f"{SEARCH_PAGE}?{params}"
        data = None
        try:
            with page.expect_response(
                lambda r: "alligatorHandler.php" in r.url,
                timeout=timeout * 1000,
            ) as response:
                page.goto(url, wait_until="domcontentloaded", timeout=timeout * 1000)
            data = parse_jsonp(response.value.text())
        except PlaywrightTimeoutError:
            pass
        if data is None:
            # Some queries do not fire the page's own search. Ask from the loaded page (same Referer).
            token = page.evaluate("localStorage.getItem('SamacSys.Token') || ''") or ""
            api = (
                f"{BASE}/ga/alligatorHandler.php?detail=0&callback=JSONPCallback"
                f"&searchString={quote(query)}&offset={offset}&fun=bc9792c47731a&filter="
                f"&country={quote(country)}&language={quote(language)}&source=1&tok={quote(token)}"
            )
            try:
                text = page.evaluate("async (u) => (await fetch(u)).text()", api)
            except PlaywrightError as e:
                raise CseError(f"search request failed ({url}): {e}") from e
            data = parse_jsonp(text)
    finally:
        page.close()
    if data.get("status") != "Success":
        status = data.get("status") or "unknown error"
        if "out of searches" in status.lower():
            raise CseError(
                f"CSE: {status}.\n"
                "  The account hit the site's search rate limit; wait and retry, or use "
                "`get --part-id <ID>` (no search). A saved `search --json` list also avoids searching again."
            )
        raise CseError(f"CSE search refused: {status}")
    return data.get("parts") or []


def part_row(index, part):
    return {
        "index": index,
        "part_id": part.get("PartID"),
        "mpn": part.get("PartNo"),
        "manufacturer": part.get("Manuf"),
        "description": part.get("Desc"),
        "datasheet_url": part.get("Datasheet") or None,
        "ecad_model": bool(part.get("ECAD_M")),
        "quality": part.get("Quality"),
        "has_3d": part.get("Has3D"),
    }


def norm_mpn(value):
    return re.sub(r"\s+", "", value or "").upper()


def pick_part(parts, query, pick=None, mpn=None):
    if not parts:
        raise CseError(f"no parts match {query!r}")
    if pick is not None:
        if not 1 <= pick <= len(parts):
            raise CseError(f"--pick {pick} is outside 1..{len(parts)}")
        return parts[pick - 1]
    wanted = mpn or query
    hits = [p for p in parts if norm_mpn(p.get("PartNo")) == norm_mpn(wanted)]
    if len(hits) == 1:
        return hits[0]
    if len(parts) == 1 and not mpn:
        return parts[0]
    listing = "\n".join(
        f"  {i:>2}  {p.get('PartNo', '?'):<30} {p.get('Manuf', '')}"
        for i, p in enumerate(parts[:20], 1)
    )
    raise CseError(
        f"{len(parts)} parts match {query!r}; select one with --pick N or --mpn MPN:\n{listing}"
    )


def part_from_id(context, part_id, timeout):
    """Metadata for `get --part-id`: title for a normal part, hidden request-form fields for a build/request part."""
    page = context.new_page()
    page.route("**/*", block_assets)
    try:
        page.goto(PART_PAGE.format(part_id), wait_until="domcontentloaded", timeout=timeout * 1000)
        page.wait_for_timeout(500)
        title = html.unescape(page.title().strip())
        mpn = manuf = None
        if "Build / Request" not in title:
            match = re.match(r"(.+?)\s+-\s+(.+?)\s+-\s+", title)
            if match:
                mpn, manuf = match.group(1).strip(), match.group(2).strip()
        if not mpn:
            if page.locator("#partNumber").count():
                mpn = page.input_value("#partNumber").strip() or None
                manuf = page.input_value("input[name=manufacturer]").strip() or manuf
        if not mpn:
            raise CseError(f"part {part_id}: could not read the part number from {page.url} (title {title!r})")
        datasheet = page.evaluate(
            "() => { const a = document.querySelector('a#Datasheets'); return a ? a.href : null; }"
        )
        return {
            "PartID": part_id,
            "PartNo": mpn,
            "Manuf": manuf or "",
            "Datasheet": datasheet or "",
            # A build/request page has no ECAD model; a normal part page does (the ZIP decides about KiCad/3D).
            "ECAD_M": "" if "Build / Request" in title else "unknown",
            "Has3D": None,
            "Quality": None,
            "Desc": "",
        }
    finally:
        page.close()


def nav_download(page, url, timeout_ms):
    """Navigate to a URL that answers with a download; (download, navigation error).

    A successful navigation that produces no download (an inline PDF, an HTML error page) returns (None, None);
    a network/navigation failure returns (None, message)."""
    try:
        with page.expect_download(timeout=timeout_ms) as info:
            try:
                page.goto(url, wait_until="domcontentloaded", timeout=timeout_ms)
            except PlaywrightError as e:
                if "Download is starting" not in str(e):
                    return None, squash(str(e), 160)
            try:
                return info.value, None
            except PlaywrightTimeoutError:
                return None, None
    except PlaywrightTimeoutError:
        return None, None


def save_download(download, dest):
    dest.parent.mkdir(parents=True, exist_ok=True)
    download.save_as(str(dest))
    failure = download.failure()
    if failure:
        raise CseError(f"download failed: {failure}")
    return dest


def is_pdf(path):
    try:
        with open(path, "rb") as f:
            return f.read(5) == b"%PDF-"
    except OSError:
        return False


def url_without_param(url, name):
    parts = urlsplit(url)
    query = [(k, v) for k, v in parse_qsl(parts.query, keep_blank_values=True) if k != name]
    return urlunsplit((parts.scheme, parts.netloc, parts.path, urlencode(query), parts.fragment))


def url_with_param(url, name, value):
    parts = urlsplit(url)
    query = [(k, v) for k, v in parse_qsl(parts.query, keep_blank_values=True) if k != name]
    query.append((name, value))
    return urlunsplit((parts.scheme, parts.netloc, parts.path, urlencode(query), parts.fragment))


def fetch_datasheet(page, part, out, timeout):
    target = (part.get("Datasheet") or "").strip()
    if not target:
        return {"status": "unavailable", "reason": "the site lists no datasheet for this part"}
    # The part page already gives a link2.php URL; search results give the vendor URL, which we wrap the same way.
    url = target if "link2.php" in target else LINK2.format(quote(target, safe=""))
    page.set_extra_http_headers({"Referer": PART_PAGE.format(part.get("PartID"))})
    download, nav_error = nav_download(page, url, min(timeout, 20) * 1000)
    if download is None:
        # A PDF Chrome opens in its viewer (?inline) does not fire a download; ask for the same file as an attachment.
        trials = []
        final = page.url
        if not nav_error and final.startswith("http") and "link2.php" not in final:
            stripped = url_without_param(final, "inline")
            if stripped != final:
                trials.append(stripped)
            trials.append(url_with_param(final, "download", "1"))
        for trial in trials:
            download, nav_error = nav_download(page, trial, min(timeout, 20) * 1000)
            if download is not None:
                break
    if download is None:
        text = ""
        if not nav_error:
            try:
                text = page.inner_text("body", timeout=3000)
            except PlaywrightError:
                pass
        reason = nav_error or squash(text, 200) or page.url
        raise CseError(
            f"datasheet download did not start for {part.get('PartNo')}: {reason}\n"
            f"  target: {target}"
        )
    dest = out / f"{safe_name(part.get('PartNo'))}.pdf"
    save_download(download, dest)
    if not is_pdf(dest):
        dest.unlink(missing_ok=True)
        raise CseError(
            f"datasheet for {part.get('PartNo')} was not a PDF "
            f"(downloaded {download.suggested_filename!r} from {target})"
        )
    # the vendor's own URL (what a part spec cites as its source), not CSE's redirect
    return {"status": "ok", "path": str(dest), "bytes": dest.stat().st_size, "filename": download.suggested_filename,
            "url": download.url, "listed": target}


def extract_zip_segment(zip_path, outdir, segment):
    """Extract <part>/<segment>/... into outdir, preserving the files' names (the footprint name matters)."""
    found = []
    root = outdir.resolve()
    with zipfile.ZipFile(zip_path) as archive:
        for member in archive.infolist():
            if member.is_dir():
                continue
            chunks = member.filename.split("/")
            try:
                index = next(i for i, chunk in enumerate(chunks) if chunk.lower() == segment.lower())
            except StopIteration:
                continue
            rel = chunks[index + 1:]
            if not rel:
                continue
            dest = outdir.joinpath(*rel)
            if dest.resolve() != root and root not in dest.resolve().parents:
                continue  # a zip slip entry
            dest.parent.mkdir(parents=True, exist_ok=True)
            with archive.open(member) as src, open(dest, "wb") as dst:
                shutil.copyfileobj(src, dst)
            found.append(dest)
    return found


def fetch_model(page, part, out, timeout, want_model, want_3d, keep_zip):
    if part.get("ECAD_M") == "":
        return {"status": "unavailable", "reason": "the site offers only a build/request form for this part"}
    url = MODEL_PAGE.format(part.get("PartID"))
    page.set_extra_http_headers({"Referer": PART_PAGE.format(part.get("PartID"))})
    download, nav_error = nav_download(page, url, min(timeout, 40) * 1000)
    if download is None:
        text = ""
        if not nav_error:
            try:
                text = page.inner_text("body", timeout=3000)
            except PlaywrightError:
                pass
        if "Data entry for this part ID is not yet complete" in text or "Build / Request" in text:
            return {"status": "unavailable", "reason": "no ECAD model for this part"}
        reason = nav_error or squash(text, 200) or page.url
        raise CseError(f"model download did not start for {part.get('PartNo')}: {reason}")
    zip_name = safe_name(Path(download.suggested_filename or f"LIB_{part.get('PartNo')}.zip").name)
    zip_dest = out / zip_name
    save_download(download, zip_dest)
    if not zipfile.is_zipfile(zip_dest):
        zip_dest.unlink(missing_ok=True)
        raise CseError(f"model for {part.get('PartNo')} was not a ZIP ({download.suggested_filename})")

    with zipfile.ZipFile(zip_dest) as archive:
        formats = sorted({
            member.filename.split("/")[1]
            for member in archive.infolist()
            if len(member.filename.split("/")) >= 3 and not member.is_dir()
        })

    result = {"status": "ok", "zip": None, "formats": formats, "footprint": [], "symbol": [], "step": []}
    try:
        if want_model:
            kicad = extract_zip_segment(zip_dest, out / "KiCad", "KiCad")
            result["footprint"] = [str(p) for p in kicad if p.suffix.lower() == ".kicad_mod"]
            result["symbol"] = [str(p) for p in kicad if p.suffix.lower() == ".kicad_sym"]
            result["kicad_files"] = [str(p) for p in kicad]
            if not result["footprint"] and not result["symbol"]:
                raise CseError(
                    f"model ZIP for {part.get('PartNo')} has no KiCad files; formats: {', '.join(formats)}"
                    + ("" if keep_zip else " (use --keep-zip to keep the archive)")
                )
        if want_3d:
            threed = extract_zip_segment(zip_dest, out / "3D", "3D")
            result["step"] = [str(p) for p in threed if p.suffix.lower() in {".stp", ".step", ".wrl"}]
            if not result["step"]:
                result["step_missing"] = "the model ZIP has no 3D file (.stp/.step/.wrl)"
        if keep_zip:
            result["zip"] = str(zip_dest)
        else:
            zip_dest.unlink(missing_ok=True)
    except Exception:
        if keep_zip:
            result["zip"] = str(zip_dest)
        else:
            zip_dest.unlink(missing_ok=True)
        raise
    return result


def cmd_search(args):
    with sync_playwright() as p:
        browser, context = open_browser(p, args.timeout)
        try:
            parts = search_parts(context, args.query, args.offset, args.country, args.language, args.timeout)
        finally:
            browser.close()
    limit = args.limit if args.limit > 0 else len(parts)
    shown = parts[:limit]
    if args.json:
        print(json.dumps({
            "query": args.query,
            "offset": args.offset,
            "count": len(parts),
            "parts": [part_row(i, part) for i, part in enumerate(shown, 1)],
        }, indent=2))
        return 0
    print(f"{'#':>2}  {'part_id':<9}  {'MPN':<28}  {'Manufacturer':<18}  {'Model':<5}  {'3D':<2}  Description")
    for i, part in enumerate(shown, 1):
        model = f"C{part.get('Quality')}" if part.get("ECAD_M") else "-"
        desc = squash(part.get("Desc"), 90)
        print(f"{i:>2}  {str(part.get('PartID', '')):<9}  {part.get('PartNo', '')[:28]:<28}  "
              f"{part.get('Manuf', '')[:18]:<18}  {model:<5}  {str(part.get('Has3D') or '-'):<2}  {desc}")
    if len(parts) > len(shown):
        print(f"... {len(parts) - len(shown)} more (raise --limit or use --offset)")
    return 0


def cmd_get(args):
    if bool(args.part_id) == bool(args.query):
        raise CseError("give either a search string or --part-id")
    if args.pick and not args.query:
        raise CseError("--pick selects from a search string; with --part-id use --out to choose a directory")

    with sync_playwright() as p:
        browser, context = open_browser(p, args.timeout)
        try:
            if args.part_id:
                part = part_from_id(context, args.part_id, args.timeout)
            else:
                parts = search_parts(context, args.query, 0, args.country, args.language, args.timeout)
                part = pick_part(parts, args.query, args.pick, args.mpn)
                # The search JSON omits Datasheet for some parts (e.g. JAE MX23A12NF1) while their part page
                # still has the DATASHEET link; take it from there before deciding the datasheet is unavailable.
                if not args.no_datasheet and not part.get("Datasheet") and part.get("PartID"):
                    try:
                        details = part_from_id(context, part["PartID"], args.timeout)
                    except CseError:
                        pass
                    else:
                        part["Datasheet"] = details.get("Datasheet") or ""

            out = Path(args.out) if args.out else DEFAULT_OUT / safe_name(part.get("PartNo"))
            out.mkdir(parents=True, exist_ok=True)

            page = context.new_page()
            page.route("**/*", block_assets)
            errors, warnings = [], []
            datasheet = None
            model = None
            try:
                if not args.no_datasheet:
                    try:
                        datasheet = fetch_datasheet(page, part, out, args.timeout)
                    except CseError as e:
                        errors.append(str(e))
                if not args.no_model or not args.no_3d:
                    try:
                        model = fetch_model(
                            page, part, out, args.timeout,
                            want_model=not args.no_model, want_3d=not args.no_3d,
                            keep_zip=args.keep_zip,
                        )
                    except CseError as e:
                        errors.append(str(e))
            finally:
                page.close()

            if datasheet and datasheet.get("status") == "unavailable":
                warnings.append(f"datasheet: {datasheet['reason']}")
            if model and model.get("status") == "unavailable":
                warnings.append(f"model: {model['reason']}")
            if model and model.get("step_missing"):
                warnings.append(f"3D: {model['step_missing']}")

            result = {
                "part": part_row(args.pick or 1, part),
                "output_dir": str(out),
                "datasheet": datasheet,
                "model": model,
                "warnings": warnings,
                "errors": errors,
            }
            if args.json:
                print(json.dumps(result, indent=2))
            else:
                print(f"{part.get('PartNo')}  {part.get('Manuf', '')}")
                if datasheet and datasheet.get("status") == "ok":
                    print(f"  DATASHEET  {datasheet['path']}  ({datasheet['bytes']:,} B)")
                if model and model.get("status") == "ok":
                    for path in model.get("footprint", []):
                        print(f"  FOOTPRINT  {path}")
                    for path in model.get("symbol", []):
                        print(f"  SYMBOL     {path}")
                    for path in model.get("step", []):
                        print(f"  3D         {path}")
                    if model.get("zip"):
                        print(f"  ZIP        {model['zip']}")
                    if not model.get("footprint") and not model.get("symbol") and not model.get("step"):
                        print("  model ZIP has no KiCad/3D files")
                for warning in warnings:
                    print(f"  warning: {warning}")
                for error in errors:
                    print(f"  ERROR: {error}", file=sys.stderr)
            return 1 if errors else 0
        finally:
            browser.close()


def build_parser():
    common = argparse.ArgumentParser(add_help=False)
    common.add_argument("--timeout", type=int, default=60, help="seconds per page/navigation (default 60)")
    common.add_argument("--json", action="store_true", help="machine-readable output")

    parser = argparse.ArgumentParser(
        prog="cse.py",
        description="Search Component Search Engine and fetch datasheet, KiCad footprint/symbol and STEP model.",
    )
    sub = parser.add_subparsers(dest="command", required=True)

    search = sub.add_parser("search", parents=[common], help="list matching parts (cheap: no artifacts)")
    search.add_argument("query", help="search string")
    search.add_argument("--limit", type=int, default=0, help="maximum rows (default: all returned)")
    search.add_argument("--offset", type=int, default=0, help="result offset for the next page")
    search.add_argument("--country", default="GB")
    search.add_argument("--language", default="en")
    search.set_defaults(func=cmd_search)

    get = sub.add_parser("get", parents=[common], help="download one part's datasheet/footprint/3D model")
    get.add_argument("query", nargs="?", help="search string (exact MPN, or select with --pick/--mpn)")
    get.add_argument("--part-id", type=int, help="a part_id from `search --json` (skips the search)")
    get.add_argument("--pick", type=int, help="1-based result index from a search")
    get.add_argument("--mpn", help="exact part number to select from the search results")
    get.add_argument("--out", help="output directory (default: cache/cse/<MPN>)")
    get.add_argument("--no-datasheet", action="store_true")
    get.add_argument("--no-model", action="store_true", help="skip the KiCad footprint/symbol")
    get.add_argument("--no-3d", action="store_true", help="skip the STEP model")
    get.add_argument("--keep-zip", action="store_true", help="keep the whole LIB_<MPN>.zip (all CAD formats)")
    get.add_argument("--country", default="GB")
    get.add_argument("--language", default="en")
    get.set_defaults(func=cmd_get)
    return parser


def main(argv=None):
    args = build_parser().parse_args(argv)
    try:
        return args.func(args)
    except CseError as e:
        print(f"cse.py: {e}", file=sys.stderr)
        return 1
    except PlaywrightError as e:
        print(f"cse.py: browser error: {e}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
