#!/usr/bin/env python3
"""Import exact LCSC/EasyEDA CAD into a project-local KiCad library.

This is the deterministic exact-CAD path for JLC-selected parts. It converts
LCSC IDs with easyeda2kicad, then reports the symbol, footprint, pin/pad sets,
and optional isolated footprint DRC result in one machine-readable bundle.
"""
from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

import sexpdata

from footprint_policy import footprint_drc_status
from footprint_policy import footprint_path
from footprint_policy import PROJECT_DIR
from kicad_sym import cmd_pins

RUN_DIR = Path("/workspace/run")
STATE_DIR = RUN_DIR / "state"
REPORTS_DIR = RUN_DIR / "reports"


def _str(value) -> str:
    if isinstance(value, sexpdata.Symbol):
        return value.value()
    return str(value)


def _walk(node, name: str):
    if not isinstance(node, list) or not node:
        return
    for child in node[1:]:
        if isinstance(child, list) and child and _str(child[0]) == name:
            yield child


def _properties(symbol_node) -> dict[str, str]:
    props: dict[str, str] = {}
    for prop in _walk(symbol_node, "property"):
        if len(prop) >= 3:
            props[_str(prop[1])] = _str(prop[2])
    return props


def _symbols_by_lcsc(symbol_file: Path) -> dict[str, dict]:
    if not symbol_file.exists():
        return {}
    root = sexpdata.loads(symbol_file.read_text())
    result: dict[str, dict] = {}
    for sym in _walk(root, "symbol"):
        if len(sym) < 2:
            continue
        name = _str(sym[1])
        props = _properties(sym)
        lcsc = props.get("LCSC Part")
        if not lcsc:
            continue
        result[lcsc] = {
            "symbol_name": name,
            "properties": props,
            "footprint": props.get("Footprint", ""),
        }
    return result


def _pad_numbers(fp_id: str) -> list[str]:
    lib_path, name = footprint_path(fp_id)
    mod_path = lib_path / f"{name}.kicad_mod"
    root = sexpdata.loads(mod_path.read_text())
    pads: list[str] = []
    for pad in _walk(root, "pad"):
        if len(pad) >= 2:
            pads.append(_str(pad[1]))
    return sorted({p for p in pads if p})


def _project_board() -> Path | None:
    boards = sorted(PROJECT_DIR.glob("*.kicad_pcb"))
    return boards[0] if boards else None


def _upsert_table_entry(table_path: Path, table_name: str, uri: str, descr: str) -> None:
    entry = f'  (lib (name "{table_name}")(type "KiCad")(uri "{uri}")(options "")(descr "{descr}"))'
    if table_path.exists():
        text = table_path.read_text()
        if f'(name "{table_name}")' in text:
            return
        stripped = text.rstrip()
        if stripped.endswith(")"):
            table_path.write_text(stripped[:-1].rstrip() + "\n" + entry + "\n)\n")
            return
    root = "fp_lib_table" if table_path.name == "fp-lib-table" else "sym_lib_table"
    table_path.write_text(f"({root}\n{entry}\n)\n")


def update_project_tables(output_dir: Path, library: str) -> None:
    try:
        rel_pretty = (output_dir / f"{library}.pretty").relative_to(PROJECT_DIR)
        rel_sym = (output_dir / f"{library}.kicad_sym").relative_to(PROJECT_DIR)
    except ValueError:
        return
    _upsert_table_entry(
        PROJECT_DIR / "fp-lib-table",
        library,
        "${KIPRJMOD}/" + rel_pretty.as_posix(),
        "EasyEDA/LCSC imported footprints",
    )
    _upsert_table_entry(
        PROJECT_DIR / "sym-lib-table",
        library,
        "${KIPRJMOD}/" + rel_sym.as_posix(),
        "EasyEDA/LCSC imported symbols",
    )


def sanitize_generated_footprints(output_dir: Path, library: str) -> list[dict]:
    """Normalize obvious mechanical tooling holes in generated EasyEDA footprints.

    easyeda2kicad can encode unnumbered tooling holes as plated through-hole pads
    whose copper pad is effectively the same size as the drill. KiCad correctly
    flags those as padstack/annular-ring violations. For an unnumbered pad with
    no copper ring, the manufacturable representation is NPTH, not a plated pad.
    """
    try:
        import pcbnew
    except Exception:  # noqa: BLE001
        return []

    pretty = output_dir / f"{library}.pretty"
    if not pretty.exists():
        return []

    changes: list[dict] = []
    for mod_path in sorted(pretty.glob("*.kicad_mod")):
        fp = pcbnew.FootprintLoad(str(pretty), mod_path.stem)
        if fp is None:
            continue
        changed_pads: list[dict] = []
        for pad in fp.Pads():
            number = str(pad.GetNumber() or "")
            if number or pad.GetAttribute() != pcbnew.PAD_ATTRIB_PTH or not pad.HasDrilledHole():
                continue
            size = pad.GetSize()
            drill = pad.GetDrillSize()
            ring_x = (size.x - drill.x) / 2
            ring_y = (size.y - drill.y) / 2
            if min(ring_x, ring_y) > pcbnew.FromMM(0.01):
                continue
            pad.SetAttribute(pcbnew.PAD_ATTRIB_NPTH)
            changed_pads.append({
                "at_mm": [round(pcbnew.ToMM(pad.GetPosition().x), 4), round(pcbnew.ToMM(pad.GetPosition().y), 4)],
                "size_mm": [round(pcbnew.ToMM(size.x), 4), round(pcbnew.ToMM(size.y), 4)],
                "drill_mm": [round(pcbnew.ToMM(drill.x), 4), round(pcbnew.ToMM(drill.y), 4)],
            })
        if changed_pads:
            pcbnew.FootprintSave(str(pretty), fp)
            changes.append({"footprint": f"{library}:{mod_path.stem}", "pads": changed_pads})
    return changes


def _matching_paren(text: str, start: int) -> int:
    depth = 0
    in_string = False
    escape = False
    for i in range(start, len(text)):
        ch = text[i]
        if in_string:
            if escape:
                escape = False
            elif ch == "\\":
                escape = True
            elif ch == '"':
                in_string = False
            continue
        if ch == '"':
            in_string = True
        elif ch == "(":
            depth += 1
        elif ch == ")":
            depth -= 1
            if depth == 0:
                return i + 1
    return len(text)


def sanitize_generated_symbols(output_dir: Path, library: str) -> list[dict]:
    """Normalize mechanical/passive exact-CAD symbols to passive pins for ERC.

    easyeda2kicad occasionally emits switch and simple passive pins as electrical
    inputs. These are not active signal drivers; the exact footprint remains
    unchanged while the symbol electrical type is corrected.
    """
    symbol_file = output_dir / f"{library}.kicad_sym"
    if not symbol_file.exists():
        return []
    text = symbol_file.read_text()
    pos = 0
    out: list[str] = []
    changes: list[dict] = []
    while True:
        start = text.find("(symbol ", pos)
        if start < 0:
            out.append(text[pos:])
            break
        end = _matching_paren(text, start)
        block = text[start:end]
        out.append(text[pos:start])
        footprint_match = re.search(r'\(property\s+"Footprint"\s+"([^"]+)"', block)
        footprint = footprint_match.group(1) if footprint_match else ""
        footprint_leaf = footprint.rsplit(":", 1)[-1]
        pin_count = len(re.findall(r"\(pin\s+", block))
        passive_like = bool(
            footprint and (
                re.search(r"(?:^|:)SW[-_]", footprint, flags=re.I)
                or (pin_count <= 2 and re.search(r"^(?:[CRL]\d|CAP|RES|IND|FERRITE)", footprint_leaf, flags=re.I))
            )
        )
        if passive_like:
            updated, count = re.subn(r"\(pin\s+(?:input|output|bidirectional|tri_state|unspecified)\b", "(pin passive", block)
            if count:
                block = updated
                name_match = re.match(r'\(symbol\s+"([^"]+)"', block)
                changes.append({"symbol": f"{library}:{name_match.group(1) if name_match else 'unknown'}", "footprint": footprint, "pins": count})
        out.append(block)
        pos = end
    if changes:
        symbol_file.write_text("".join(out))
    return changes


def run_easyeda2kicad(lcsc_ids: list[str], output_dir: Path, library: str, with_3d: bool, use_cache: bool) -> subprocess.CompletedProcess:
    output_dir.mkdir(parents=True, exist_ok=True)
    cmd = [
        sys.executable,
        "-m",
        "easyeda2kicad",
    ]
    if with_3d:
        cmd.append("--full")
    else:
        cmd.extend(["--symbol", "--footprint"])
    if use_cache:
        cmd.append("--use-cache")
    cmd.extend([
        "--overwrite",
        "--output",
        str(output_dir / f"{library}.kicad_sym"),
        "--lcsc_id",
        *lcsc_ids,
    ])
    return subprocess.run(cmd, cwd=output_dir, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)


def build_report(lcsc_ids: list[str], output_dir: Path, library: str, preflight: bool) -> dict:
    symbol_file = output_dir / f"{library}.kicad_sym"
    by_lcsc = _symbols_by_lcsc(symbol_file)
    board = _project_board() if preflight else None
    parts = []
    for lcsc in lcsc_ids:
        item = by_lcsc.get(lcsc)
        if not item:
            parts.append({"lcsc": lcsc, "status": "missing", "error": "no symbol generated for LCSC ID"})
            continue
        symbol_lib_id = f"{library}:{item['symbol_name']}"
        pins_info = cmd_pins(str(symbol_file) + f":{item['symbol_name']}")
        footprint = str(item.get("footprint") or "")
        pads: list[str] = []
        fp_status = {"status": "skipped"}
        status = "accepted"
        errors: list[str] = []
        try:
            pads = _pad_numbers(footprint)
        except Exception as exc:  # noqa: BLE001
            status = "rejected"
            errors.append(f"footprint unavailable: {exc}")
        pin_numbers = sorted({str(p.get("number") or "") for p in pins_info.get("pins", []) if p.get("number")}) if isinstance(pins_info, dict) else []
        if pads and pin_numbers and set(pin_numbers) != set(pads):
            status = "rejected"
            errors.append(f"symbol pins {pin_numbers} do not match footprint pads {pads}")
        if board and status == "accepted":
            fp_status = footprint_drc_status(board, footprint)
            if fp_status.get("status") not in {"pass", "warning"}:
                status = "rejected"
                errors.append(f"isolated footprint DRC status: {fp_status.get('status')}")
        parts.append({
            "lcsc": lcsc,
            "status": status,
            "symbol": {
                "lib_id": symbol_lib_id,
                "name": item["symbol_name"],
                "pins": pins_info.get("pins", []) if isinstance(pins_info, dict) else [],
            },
            "footprint": {
                "lib_id": footprint,
                "pads": pads,
                "preflight": fp_status,
            },
            "properties": item.get("properties", {}),
            "errors": errors,
        })
    return {
        "status": "pass" if all(p.get("status") == "accepted" for p in parts) else "fail",
        "source": "easyeda2kicad",
        "library": library,
        "output_dir": str(output_dir),
        "parts": parts,
    }


def write_reports(report: dict) -> None:
    STATE_DIR.mkdir(parents=True, exist_ok=True)
    REPORTS_DIR.mkdir(parents=True, exist_ok=True)
    existing_path = STATE_DIR / "easyeda_import.json"
    if existing_path.exists():
        try:
            existing = json.loads(existing_path.read_text())
            by_lcsc = {str(p.get("lcsc")): p for p in existing.get("parts", []) if p.get("lcsc")}
            for part in report.get("parts") or []:
                if part.get("lcsc"):
                    by_lcsc[str(part["lcsc"])] = part
            existing_sanitizations = existing.get("sanitizations") or []
            new_sanitizations = report.get("sanitizations") or []
            existing_symbol_sanitizations = existing.get("symbol_sanitizations") or []
            new_symbol_sanitizations = report.get("symbol_sanitizations") or []
            report["parts"] = list(by_lcsc.values())
            report["sanitizations"] = existing_sanitizations + [
                item for item in new_sanitizations
                if item not in existing_sanitizations
            ]
            report["symbol_sanitizations"] = existing_symbol_sanitizations + [
                item for item in new_symbol_sanitizations
                if item not in existing_symbol_sanitizations
            ]
            report["status"] = "pass" if all(p.get("status") == "accepted" for p in report["parts"]) else "fail"
        except Exception:  # noqa: BLE001
            pass
    existing_path.write_text(json.dumps(report, indent=2) + "\n")
    lines = [
        "# EasyEDA Import",
        "",
        f"- Status: {report.get('status')}",
        f"- Library: `{report.get('library')}`",
        "",
    ]
    for part in report.get("parts") or []:
        lines.extend([
            f"## {part.get('lcsc')}",
            f"- Status: {part.get('status')}",
            f"- Symbol: `{(part.get('symbol') or {}).get('lib_id')}`",
            f"- Footprint: `{(part.get('footprint') or {}).get('lib_id')}`",
        ])
        errors = part.get("errors") or []
        if errors:
            lines.append("- Errors: " + "; ".join(errors))
        lines.append("")
    sanitizations = report.get("sanitizations") or []
    if sanitizations:
        lines.extend(["## Footprint Normalization", ""])
        for item in sanitizations:
            lines.append(f"- `{item.get('footprint')}`: converted {len(item.get('pads') or [])} unnumbered no-ring PTH pad(s) to NPTH mechanical holes")
        lines.append("")
    symbol_sanitizations = report.get("symbol_sanitizations") or []
    if symbol_sanitizations:
        lines.extend(["## Symbol Normalization", ""])
        for item in symbol_sanitizations:
            lines.append(f"- `{item.get('symbol')}`: set {item.get('pins')} switch pin(s) to passive for ERC")
        lines.append("")
    (REPORTS_DIR / "easyeda_import.md").write_text("\n".join(lines).rstrip() + "\n")


def main() -> int:
    parser = argparse.ArgumentParser(description="Import exact EasyEDA/LCSC CAD into the current KiCad project")
    parser.add_argument("lcsc_ids", nargs="+", help="LCSC IDs such as C318884")
    parser.add_argument("--output-dir", default=str(PROJECT_DIR / "easyeda_libs"))
    parser.add_argument("--library", default="jlc_parts")
    parser.add_argument("--no-3d", action="store_true", help="skip converted 3D models")
    parser.add_argument("--use-cache", action="store_true", help="let easyeda2kicad cache API responses")
    parser.add_argument("--no-preflight", action="store_true", help="skip isolated footprint DRC")
    parser.add_argument("--write-state", action="store_true", help="write state/easyeda_import.json and report markdown")
    args = parser.parse_args()

    output_dir = Path(args.output_dir)
    proc = run_easyeda2kicad(args.lcsc_ids, output_dir, args.library, not args.no_3d, args.use_cache)
    report = {
        "status": "fail",
        "source": "easyeda2kicad",
        "library": args.library,
        "output_dir": str(output_dir),
        "tool_stdout": proc.stdout,
        "tool_returncode": proc.returncode,
        "parts": [],
    }
    if proc.returncode == 0:
        update_project_tables(output_dir, args.library)
        sanitizations = sanitize_generated_footprints(output_dir, args.library)
        symbol_sanitizations = sanitize_generated_symbols(output_dir, args.library)
        report = build_report(args.lcsc_ids, output_dir, args.library, not args.no_preflight)
        report["sanitizations"] = sanitizations
        report["symbol_sanitizations"] = symbol_sanitizations
        report["tool_stdout"] = proc.stdout
        report["tool_returncode"] = proc.returncode
    if args.write_state:
        write_reports(report)
    print(json.dumps(report, indent=2))
    return 0 if report.get("status") == "pass" else 1


if __name__ == "__main__":
    raise SystemExit(main())
