#!/usr/bin/env python3
"""Rank conservative KiCad footprint alternatives for selected graph footprints.

This tool is deliberately narrower than "find anything with the same pad count".
It only considers same-library footprints with the same base name after removing
known mechanical-variant suffixes such as `_HandSoldering` and `_CircularHoles`,
then requires an exact pad-number set and isolated DRC pass/warning.
"""
from __future__ import annotations

import argparse
import functools
import json
import math
import re
import sqlite3
import tempfile
from pathlib import Path
from copy import deepcopy

from footprint_policy import candidate_report, check_graph_footprints, component_footprints
from footprint_policy import write_footprint_policy_reports
from footprint_policy import FOOTPRINT_ROOT
from footprint_policy import _pad_signature, _test_footprint

PROJECT_DIR = Path("/workspace/project")
RUN_DIR = Path("/workspace/run")
STATE_DIR = RUN_DIR / "state"
REPORTS_DIR = RUN_DIR / "reports"
MAX_PREFLIGHTED_BROAD_CANDIDATES = 8
MAX_VALID_BROAD_CANDIDATES = 8
MAX_PAD_SIGNATURE_SCANS = 600
MAX_SELECTION_SCANS = 220
MAX_SELECTION_PREFLIGHTS = 5
JLC_DB = Path("/workspace/catalogues/jlcpcb/cache.sqlite3")
_PREFLIGHT_CACHE: dict[tuple[str, int, int, str], dict] = {}


def target_pcb(project_dir: Path) -> Path:
    paths = sorted(project_dir.glob("*.kicad_pcb"))
    if not paths:
        raise FileNotFoundError(f"no .kicad_pcb found in {project_dir}")
    return paths[0]


def cached_footprint_drc(board_path: Path, fp_id: str, work_dir: Path) -> dict:
    """Run isolated footprint DRC once per board rules file and footprint.

    `jlc.py batch` may evaluate the same passive footprint many times. The
    process-local cache keeps a single batch fast while still keying on the
    actual board file metadata so changed rules are not reused.
    """
    try:
        stat = board_path.stat()
        key = (str(board_path.resolve()), int(stat.st_mtime_ns), int(stat.st_size), fp_id)
    except OSError:
        key = (str(board_path), 0, 0, fp_id)
    if key not in _PREFLIGHT_CACHE:
        _PREFLIGHT_CACHE[key] = _test_footprint(board_path, fp_id, work_dir)
    return deepcopy(_PREFLIGHT_CACHE[key])


def load_graph(path: Path) -> dict:
    if not path.exists():
        raise FileNotFoundError(f"missing graph file: {path}")
    return json.loads(path.read_text())


def normalize_pin(pin) -> tuple[str, str]:
    if isinstance(pin, str) and "." in pin:
        ref, num = pin.split(".", 1)
        return ref.strip(), num.strip()
    if isinstance(pin, list) and len(pin) == 2:
        return str(pin[0]).strip(), str(pin[1]).strip()
    if isinstance(pin, dict):
        return str(pin.get("ref") or "").strip(), str(pin.get("pin") or "").strip()
    return "", ""


def component_by_ref(graph: dict) -> dict[str, dict]:
    return {
        str(c.get("ref") or "").strip(): c
        for c in graph.get("components", []) or []
        if str(c.get("ref") or "").strip()
    }


def lcsc_details(lcsc: str) -> dict:
    code = str(lcsc or "").strip().lstrip("Cc")
    if not code.isdigit() or not JLC_DB.exists():
        return {}
    try:
        conn = sqlite3.connect(f"file:{JLC_DB}?mode=ro&immutable=1", uri=True)
        conn.row_factory = sqlite3.Row
        row = conn.execute(
            "SELECT c.lcsc, c.mfr, m.name AS manufacturer, c.package, c.description, "
            "cat.category, cat.subcategory "
            "FROM components c "
            "LEFT JOIN categories cat ON c.category_id=cat.id "
            "LEFT JOIN manufacturers m ON c.manufacturer_id=m.id "
            "WHERE c.lcsc=?",
            (int(code),),
        ).fetchone()
        conn.close()
        if not row:
            return {}
        out = dict(row)
        out["lcsc"] = f"C{out['lcsc']}"
        return out
    except Exception:
        return {}


def enriched_component(comp: dict) -> dict:
    out = dict(comp or {})
    details = lcsc_details(str(out.get("lcsc") or ""))
    for key in ("mfr", "manufacturer", "package", "description", "category", "subcategory"):
        if details.get(key) and not out.get(key):
            out[key] = details[key]
    return out


def required_pins_for_refs(graph: dict, refs: list[str]) -> set[str]:
    wanted = set(refs)
    pins: set[str] = set()
    for net in graph.get("nets", []) or []:
        for pin in net.get("pins", []) or []:
            ref, num = normalize_pin(pin)
            if ref in wanted and num:
                pins.add(num)
    for pin in graph.get("no_connects", []) or []:
        ref, num = normalize_pin(pin)
        if ref in wanted and num:
            pins.add(num)
    return pins


def tokens(text: str) -> set[str]:
    out = set()
    for token in re.split(r"[^A-Za-z0-9]+", text.lower()):
        if len(token) < 2:
            continue
        if token in {"xx", "the", "and", "with", "type", "pin"}:
            continue
        out.add(token)
    return out


def footprint_tokens(fp_id: str) -> set[str]:
    return tokens(fp_id.replace(":", " "))


def component_tokens(comp: dict, fp_id: str) -> set[str]:
    fields = [
        comp.get("lib_id"),
        comp.get("value"),
        comp.get("manufacturer"),
        comp.get("mpn"),
        comp.get("package"),
        comp.get("description"),
        fp_id,
    ]
    return tokens(" ".join(str(f or "") for f in fields))


def _floatish(text: str) -> float | None:
    try:
        return float(text)
    except Exception:
        return None


def pitch_values(text: str) -> list[float]:
    values: list[float] = []
    for pattern in (
        r"(?<![A-Za-z0-9])P[=_-]?(\d+(?:\.\d+)?)\s*mm(?=$|[^A-Za-z0-9])",
        r"(?<![A-Za-z0-9.])(\d+(?:\.\d+)?)\s*mm(?=$|[^A-Za-z0-9])",
    ):
        for match in re.finditer(pattern, text or "", flags=re.IGNORECASE):
            value = _floatish(match.group(1))
            if value is None or value <= 0:
                continue
            if value not in values:
                values.append(value)
    return values


def pin_counts(text: str) -> set[int]:
    out: set[int] = set()
    for pattern in (
        r"(?<![A-Za-z0-9])1x0?(\d+)(?=$|[^A-Za-z0-9])",
        r"(?<![A-Za-z0-9])0?(\d+)P(?=$|[^A-Za-z0-9])",
        r"(?<![A-Za-z0-9])(\d+)-?pin(?=$|[^A-Za-z0-9])",
    ):
        for match in re.finditer(pattern, text or "", flags=re.IGNORECASE):
            value = int(match.group(1))
            if 1 <= value <= 80:
                out.add(value)
    return out


def mount_tokens(text: str) -> set[str]:
    lower = (text or "").lower()
    out: set[str] = set()
    if any(t in lower for t in ("smd", "smt", "surface mount")):
        out.add("smd")
    if any(t in lower for t in ("through hole", "tht", "pth", "插件")):
        out.add("tht")
    if "horizontal" in lower:
        out.add("horizontal")
    if "vertical" in lower:
        out.add("vertical")
    if "terminal" in lower or "screw" in lower:
        out.add("terminal")
    if "header" in lower:
        out.add("header")
    return out


def mechanical_text(comp: dict, fp_id: str) -> str:
    fields = [
        comp.get("package"),
        comp.get("description"),
        comp.get("mfr"),
        comp.get("mpn"),
        comp.get("value"),
        comp.get("lib_id"),
        fp_id,
    ]
    return " ".join(str(f or "") for f in fields)


def mechanical_constraints(comp: dict, fp_id: str, required_pins: set[str]) -> dict:
    part_text = " ".join(str(comp.get(k) or "") for k in (
        "package", "description", "mfr", "mpn", "value", "lib_id"
    ))
    footprint_text = fp_id
    pitches = pitch_values(part_text) or pitch_values(footprint_text)
    pins = pin_counts(part_text) or pin_counts(footprint_text)
    if required_pins and all(p.isdigit() for p in required_pins):
        pins.add(len(required_pins))
    return {
        "pitch_mm": pitches,
        "pin_counts": sorted(pins),
        "mount": sorted(mount_tokens(part_text) | mount_tokens(footprint_text)),
    }


def inferred_required_pins(comp: dict, required_pin_count: int | None = None) -> set[str]:
    text = mechanical_text(comp, "")
    counts = pin_counts(text)
    if required_pin_count:
        counts.add(int(required_pin_count))
    if not counts:
        return set()
    count = min(counts)
    return {str(i) for i in range(1, count + 1)}


def pitch_matches(required: list[float], candidate: list[float]) -> bool:
    if not required:
        return True
    if not candidate:
        return False
    return any(abs(a - b) <= 0.06 for a in required for b in candidate)


def _parse_pad_blocks(text: str) -> list[str]:
    blocks: list[str] = []
    start = 0
    while True:
        idx = text.find("(pad ", start)
        if idx < 0:
            break
        depth = 0
        in_string = False
        escaped = False
        end = idx
        while end < len(text):
            ch = text[end]
            if in_string:
                if escaped:
                    escaped = False
                elif ch == "\\":
                    escaped = True
                elif ch == '"':
                    in_string = False
            else:
                if ch == '"':
                    in_string = True
                elif ch == "(":
                    depth += 1
                elif ch == ")":
                    depth -= 1
                    if depth == 0:
                        end += 1
                        break
            end += 1
        blocks.append(text[idx:end])
        start = end
    return blocks


def _pad_pitch_from_coords(coords: list[tuple[float, float]]) -> float | None:
    distances: list[float] = []
    for i, a in enumerate(coords):
        for b in coords[i + 1:]:
            d = math.hypot(a[0] - b[0], a[1] - b[1])
            if d > 0.2:
                distances.append(d)
    if not distances:
        return None
    return round(min(distances), 2)


@functools.lru_cache(maxsize=20000)
def footprint_metadata(fp_id: str) -> dict:
    if ":" not in fp_id:
        return {"footprint": fp_id, "status": "invalid"}
    lib, name = fp_id.split(":", 1)
    path = FOOTPRINT_ROOT / f"{lib}.pretty" / f"{name}.kicad_mod"
    if not path.exists():
        return {"footprint": fp_id, "status": "missing"}
    text = path.read_text(errors="replace")
    pads: set[str] = set()
    pad_types: set[str] = set()
    coords: list[tuple[float, float]] = []
    for block in _parse_pad_blocks(text):
        head = re.match(r'\(pad\s+"?([^"\s)]+)"?\s+([A-Za-z0-9_]+)', block)
        if not head:
            continue
        pads.add(head.group(1))
        pad_types.add(head.group(2).lower())
        at = re.search(r"\(at\s+(-?\d+(?:\.\d+)?)\s+(-?\d+(?:\.\d+)?)", block)
        if at:
            coords.append((float(at.group(1)), float(at.group(2))))
    pitches = pitch_values(fp_id)
    coord_pitch = _pad_pitch_from_coords(coords)
    if coord_pitch and all(abs(coord_pitch - p) > 0.06 for p in pitches):
        pitches.append(coord_pitch)
    mount = mount_tokens(fp_id)
    if "thru_hole" in pad_types or "np_thru_hole" in pad_types:
        mount.add("tht")
    if "smd" in pad_types:
        mount.add("smd")
    counts = pin_counts(fp_id)
    if pads and not counts:
        counts.add(len(pads))
    return {
        "footprint": fp_id,
        "status": "indexed",
        "pads": sorted(pads),
        "pad_count": len(pads),
        "pin_counts": sorted(counts),
        "pitch_mm": sorted(pitches),
        "mount": sorted(mount),
        "tokens": sorted(footprint_tokens(fp_id)),
    }


def direct_package_footprint(comp: dict, symbol: str = "", default_footprint: str = "") -> dict | None:
    if default_footprint and ":" in default_footprint:
        meta = footprint_metadata(default_footprint)
        if meta.get("status") == "indexed":
            return {
                "footprint": default_footprint,
                "source": "symbol_default_footprint",
                "metadata": {k: meta.get(k) for k in ("pad_count", "pitch_mm", "mount")},
            }
    text = mechanical_text(comp, "").lower()
    package = str(comp.get("package") or "").lower()
    lib_id = symbol or str(comp.get("lib_id") or "")
    size = None
    for candidate in ("0201", "0402", "0603", "0805", "1206", "1210", "1812"):
        if re.search(rf"(?<!\d){candidate}(?!\d)", text):
            size = candidate
            break
    metric = {
        "0201": "0603Metric",
        "0402": "1005Metric",
        "0603": "1608Metric",
        "0805": "2012Metric",
        "1206": "3216Metric",
        "1210": "3225Metric",
        "1812": "4532Metric",
    }
    if size and lib_id.startswith("Device:R"):
        return {"footprint": f"Resistor_SMD:R_{size}_{metric[size]}", "source": "deterministic_package_map"}
    if size and lib_id.startswith("Device:C"):
        return {"footprint": f"Capacitor_SMD:C_{size}_{metric[size]}", "source": "deterministic_package_map"}
    if size and lib_id.startswith("Device:LED"):
        return {"footprint": f"LED_SMD:LED_{size}_{metric[size]}", "source": "deterministic_package_map"}
    counts = pin_counts(text)
    count = min(counts) if counts else None
    pitches = pitch_values(text)
    if count and "header" in text and any(abs(p - 2.54) <= 0.06 for p in pitches):
        return {
            "footprint": f"Connector_PinHeader_2.54mm:PinHeader_1x{count:02d}_P2.54mm_Vertical",
            "source": "deterministic_package_map",
        }
    if "sot-223" in package or "sot223" in text:
        return {"footprint": "Package_TO_SOT_SMD:SOT-223-3_TabPin2", "source": "deterministic_package_map"}
    if "sot-23-6" in package or "sot23-6" in text or "sot-23-6" in text:
        return {"footprint": "Package_TO_SOT_SMD:SOT-23-6", "source": "deterministic_package_map"}
    if "sot-23" in package or "sot23" in text:
        return {"footprint": "Package_TO_SOT_SMD:SOT-23", "source": "deterministic_package_map"}
    if "soic-8" in package or "sop-8" in package or "soic-8" in text or "sop-8" in text:
        return {"footprint": "Package_SO:SOIC-8_3.9x4.9mm_P1.27mm", "source": "deterministic_package_map"}
    return None


def mechanical_match(comp: dict, original_fp: str, candidate_fp: str, required_pins: set[str]) -> tuple[bool, list[str], dict]:
    constraints = mechanical_constraints(comp, original_fp, required_pins)
    cand_meta = footprint_metadata(candidate_fp)
    cand_pitches = cand_meta.get("pitch_mm") or pitch_values(candidate_fp)
    cand_pins = set(cand_meta.get("pin_counts") or pin_counts(candidate_fp))
    cand_mount = set(cand_meta.get("mount") or mount_tokens(candidate_fp))
    reasons: list[str] = []
    if not pitch_matches(constraints["pitch_mm"], cand_pitches):
        return False, [f"pitch mismatch: required {constraints['pitch_mm']}, candidate {cand_pitches}"], constraints
    if constraints["pin_counts"] and cand_pins and not (set(constraints["pin_counts"]) & cand_pins):
        return False, [f"pin-count mismatch: required {constraints['pin_counts']}, candidate {sorted(cand_pins)}"], constraints
    required_mount = set(constraints["mount"])
    hard_mount = required_mount & {"smd", "tht"}
    cand_hard_mount = cand_mount & {"smd", "tht"}
    if hard_mount and cand_hard_mount and not (hard_mount & cand_hard_mount):
        return False, [f"mount mismatch: required {sorted(hard_mount)}, candidate {sorted(cand_mount)}"], constraints
    for token in sorted(required_mount & cand_mount):
        reasons.append(f"matched {token}")
    if constraints["pitch_mm"]:
        reasons.append(f"matched pitch {constraints['pitch_mm']}")
    if constraints["pin_counts"]:
        reasons.append(f"matched pin count {constraints['pin_counts']}")
    return True, reasons, constraints


def exact_pad_replacement_required(comp: dict, fp_id: str) -> bool:
    text = mechanical_text(comp, fp_id).lower()
    return any(token in text for token in ("connector", "terminal", "screw", "header"))


def candidate_libraries(fp_id: str, comp: dict) -> list[Path]:
    libs: list[str] = []
    component_text = mechanical_text(comp, fp_id).lower()
    is_terminal = "terminal" in component_text or "screw" in component_text
    is_header = "header" in component_text and not is_terminal
    is_usb = "usb" in component_text or "type-c" in component_text or "usb_c" in component_text
    if is_usb:
        libs.append("Connector_USB")
    if is_terminal:
        libs.append("TerminalBlock")
    elif is_header:
        libs.append("Connector_PinHeader_2.54mm")
    if ":" in fp_id:
        libs.append(fp_id.split(":", 1)[0])
    lib_id = str(comp.get("lib_id") or "")
    ref = str(comp.get("ref") or "")
    if (lib_id.startswith(("Connector:", "Connector_Generic:")) or ref.startswith("J")) and not (is_terminal or is_header):
        libs.extend(["Connector", "Connector_PinHeader_2.54mm"])
    elif lib_id.startswith("Device:R"):
        libs.append("Resistor_SMD")
    elif lib_id.startswith("Device:C"):
        libs.append("Capacitor_SMD")
    elif lib_id.startswith("Device:L"):
        libs.append("Inductor_SMD")
    elif "D_" in lib_id or lib_id.endswith(":D"):
        libs.append("Diode_SMD")
    elif ref.startswith("U"):
        libs.extend(["Package_TO_SOT_SMD", "Package_SO"])
    seen = set()
    paths = []
    for lib in libs:
        if not lib or lib in seen:
            continue
        seen.add(lib)
        p = FOOTPRINT_ROOT / f"{lib}.pretty"
        if p.exists():
            paths.append(p)
        for sibling in sorted(FOOTPRINT_ROOT.glob(f"{lib}_*.pretty")):
            if sibling.exists() and sibling not in paths:
                paths.append(sibling)
    if (lib_id.startswith(("Connector:", "Connector_Generic:")) or ref.startswith("J")) and not (is_terminal or is_header):
        for p in sorted(FOOTPRINT_ROOT.glob("Connector*.pretty")):
            if p not in paths:
                paths.append(p)
    if is_terminal:
        for p in sorted(FOOTPRINT_ROOT.glob("TerminalBlock*.pretty")):
            if p not in paths:
                paths.append(p)
    if is_header:
        for p in sorted(FOOTPRINT_ROOT.glob("Connector_PinHeader_*.pretty")):
            if p not in paths:
                paths.append(p)
    return paths


def footprint_candidates_for_component(
    comp: dict,
    *,
    symbol: str = "",
    default_footprint: str = "",
    required_pin_count: int | None = None,
    required_pins: set[str] | None = None,
    board_path: Path | None = None,
    limit: int = 5,
) -> dict:
    """Return vetted installed footprints for one selected catalogue component.

    This is intended for part-selection time, before an LLM writes
    circuit_graph.json. It uses catalogue mechanical metadata plus symbol pin
    count to avoid invented footprints such as `TerminalBlock_1x02_P3.50mm`.
    """
    enriched = enriched_component({**(comp or {}), "lib_id": symbol or (comp or {}).get("lib_id") or ""})
    if default_footprint and not enriched.get("default_footprint"):
        enriched["default_footprint"] = default_footprint
    default_fp = str(enriched.get("default_footprint") or "")
    seed_fp = str(enriched.get("footprint") or default_fp or symbol or "")
    required_pins = set(required_pins or []) or inferred_required_pins(enriched, required_pin_count)
    direct = direct_package_footprint(enriched, symbol=symbol, default_footprint=default_fp)
    mech_text = mechanical_text(enriched, seed_fp).lower()
    if direct and not ("terminal" in mech_text or "screw" in mech_text):
        candidate = {
            "footprint": direct["footprint"],
            "status": "not_preflighted",
            "selection_scope": direct["source"],
            "metadata": direct.get("metadata", {}),
        }
        if board_path:
            with tempfile.TemporaryDirectory(prefix="fp-select-direct-") as tmp:
                candidate = cached_footprint_drc(board_path, direct["footprint"], Path(tmp))
            candidate.update({
                "selection_scope": direct["source"],
                "metadata": direct.get("metadata", {}),
            })
            if candidate.get("status") not in {"pass", "warning"}:
                return {
                    "status": "no_valid_candidate",
                    "selected": None,
                    "source": direct["source"],
                    "required_pins": sorted(required_pins),
                    "preflighted": True,
                    "candidates": [candidate],
                    "rejected_candidates": [candidate],
                }
        return {
            "status": "pass",
            "selected": direct["footprint"],
            "source": direct["source"],
            "required_pins": sorted(required_pins),
            "preflighted": bool(board_path),
            "candidates": [candidate],
        }
    if not required_pins:
        return {
            "status": "insufficient_constraints",
            "selected": None,
            "required_pins": [],
            "candidates": [],
        }

    scored: list[tuple[tuple[int, str], str, set[str], list[str], dict]] = []
    comp_tok = component_tokens(enriched, seed_fp)
    scanned = 0
    for lib_path in candidate_libraries(seed_fp, enriched):
        lib = lib_path.name.removesuffix(".pretty")
        for mod in lib_path.glob("*.kicad_mod"):
            cand = f"{lib}:{mod.stem}"
            cand_tok = footprint_tokens(cand)
            # Keep the first-stage search cheap: require at least one semantic
            # overlap unless the library family is already narrowly selected.
            if comp_tok and not (comp_tok & cand_tok) and "TerminalBlock" not in lib and "PinHeader" not in lib:
                continue
            scanned += 1
            if scanned > MAX_SELECTION_SCANS:
                break
            meta = footprint_metadata(cand)
            if meta.get("status") != "indexed":
                continue
            pads = set(meta.get("pads") or [])
            if not required_pins.issubset(pads):
                continue
            if exact_pad_replacement_required(enriched, seed_fp) and pads != required_pins:
                continue
            ok, reasons, constraints = mechanical_match(enriched, seed_fp, cand, required_pins)
            if not ok:
                continue
            scored.append((score_candidate(seed_fp, cand, enriched, pads, required_pins), cand, pads, reasons, constraints))
        if scanned > MAX_SELECTION_SCANS:
            break

    candidates: list[dict] = []
    rejected_candidates: list[dict] = []
    shortlist = sorted(scored, key=lambda x: x[0])[:MAX_SELECTION_PREFLIGHTS if board_path else limit]
    if board_path:
        with tempfile.TemporaryDirectory(prefix="fp-select-candidates-") as tmp:
            work_dir = Path(tmp)
            for _score, cand, pads, reasons, constraints in shortlist:
                result = cached_footprint_drc(board_path, cand, work_dir)
                if result.get("status") not in {"pass", "warning"}:
                    result.update({
                        "required_pins": sorted(required_pins),
                        "pad_count": len(pads),
                        "selection_scope": "catalogue_part_mechanical_match",
                        "mechanical_match": {
                            "status": "pass",
                            "reasons": reasons,
                            "constraints": constraints,
                        },
                    })
                    rejected_candidates.append(result)
                    continue
                result.update({
                    "required_pins": sorted(required_pins),
                    "pad_count": len(pads),
                    "selection_scope": "catalogue_part_mechanical_match",
                    "mechanical_match": {
                        "status": "pass",
                        "reasons": reasons,
                        "constraints": constraints,
                    },
                })
                candidates.append(result)
                if len(candidates) >= limit:
                    break
    else:
        for _score, cand, pads, reasons, constraints in shortlist[:limit]:
            candidates.append({
                "footprint": cand,
                "status": "not_preflighted",
                "required_pins": sorted(required_pins),
                "pad_count": len(pads),
                "selection_scope": "catalogue_part_mechanical_match",
                "mechanical_match": {
                    "status": "pass",
                    "reasons": reasons,
                    "constraints": constraints,
                },
            })

    return {
        "status": "pass" if candidates else "no_valid_candidate",
        "selected": candidates[0]["footprint"] if candidates else None,
        "required_pins": sorted(required_pins),
        "scanned_count": min(scanned, MAX_SELECTION_SCANS),
        "preflighted": bool(board_path),
        "candidates": candidates,
        "rejected_candidates": rejected_candidates[:limit] if board_path else [],
    }


def score_candidate(original_fp: str, candidate_fp: str, comp: dict, candidate_pads: set[str], required_pins: set[str]) -> tuple[int, str]:
    comp_tok = component_tokens(comp, original_fp)
    cand_tok = footprint_tokens(candidate_fp)
    score = 0
    score += 20 * len(comp_tok & cand_tok)
    if ":" in original_fp and candidate_fp.split(":", 1)[0] == original_fp.split(":", 1)[0]:
        score += 30
    if "handsoldering" in candidate_fp.lower() or "circularholes" in candidate_fp.lower():
        score += 8
    if candidate_pads == required_pins:
        score += 12
    else:
        score -= max(0, len(candidate_pads - required_pins))
    return (-score, candidate_fp)


def broad_candidate_report(graph: dict, board_path: Path, fp_id: str, refs: list[str]) -> dict:
    comps = component_by_ref(graph)
    comp = enriched_component(comps.get(refs[0], {}) if refs else {})
    required_pins = required_pins_for_refs(graph, refs)
    if not required_pins:
        try:
            required_pins = {p for p in _pad_signature(fp_id) if p}
        except Exception:
            required_pins = set()
    scored: list[tuple[tuple[int, str], str, set[str]]] = []
    comp_tok = component_tokens(comp, fp_id)
    scanned = 0
    for lib_path in candidate_libraries(fp_id, comp):
        lib = lib_path.name.removesuffix(".pretty")
        for mod in lib_path.glob("*.kicad_mod"):
            cand = f"{lib}:{mod.stem}"
            if cand == fp_id:
                continue
            cand_tok = footprint_tokens(cand)
            if comp_tok and not (comp_tok & cand_tok):
                continue
            scanned += 1
            if scanned > MAX_PAD_SIGNATURE_SCANS:
                break
            try:
                pads = {p for p in _pad_signature(cand) if p}
            except Exception:
                continue
            if not required_pins.issubset(pads):
                continue
            if exact_pad_replacement_required(comp, fp_id) and pads != required_pins:
                continue
            ok, reasons, constraints = mechanical_match(comp, fp_id, cand, required_pins)
            if not ok:
                continue
            scored.append((score_candidate(fp_id, cand, comp, pads, required_pins), cand, pads))
        if scanned > MAX_PAD_SIGNATURE_SCANS:
            break
    candidates: list[dict] = []
    with tempfile.TemporaryDirectory(prefix="fp-broad-candidates-") as tmp:
        work_dir = Path(tmp)
        for _score, cand, pads in sorted(scored, key=lambda x: x[0])[:MAX_PREFLIGHTED_BROAD_CANDIDATES]:
            result = _test_footprint(board_path, cand, work_dir)
            result["required_pins"] = sorted(required_pins)
            result["pad_count"] = len(pads)
            result["selection_scope"] = "broad_same_function_library_search"
            ok, reasons, constraints = mechanical_match(comp, fp_id, cand, required_pins)
            result["mechanical_match"] = {
                "status": "pass" if ok else "fail",
                "reasons": reasons,
                "constraints": constraints,
            }
            candidates.append(result)
    valid = [
        c for c in candidates
        if c.get("status") in {"pass", "warning"}
        and (c.get("mechanical_match") or {}).get("status") == "pass"
    ]
    return {
        "footprint": fp_id,
        "refs": refs,
        "required_pins": sorted(required_pins),
        "status": "pass" if valid else "no_valid_candidate",
        "selected": valid[0]["footprint"] if valid else None,
        "candidates": valid[:MAX_VALID_BROAD_CANDIDATES],
        "tested_count": len(candidates),
    }


def reports_for_graph(graph: dict, board_path: Path) -> dict:
    preflight = check_graph_footprints(graph, board_path)
    candidate_reports = []
    for item in preflight.get("results", []):
        if item.get("status") not in {"fail", "error", "missing"}:
            continue
        fp = str(item.get("footprint") or "")
        if not fp:
            continue
        report = candidate_report(board_path, fp)
        report["broad_candidate_report"] = broad_candidate_report(graph, board_path, fp, item.get("refs") or [])
        report["refs"] = item.get("refs") or []
        report["preflight_status"] = item.get("status")
        report["preflight_issues"] = item.get("issues") or []
        candidate_reports.append(report)
    all_resolved = all(
        r.get("selected") or (r.get("broad_candidate_report") or {}).get("selected")
        for r in candidate_reports
    )
    return {
        "status": "pass" if all_resolved else "fail" if candidate_reports else "pass",
        "preflight": preflight,
        "candidate_reports": candidate_reports,
    }


def write_reports(report: dict) -> None:
    STATE_DIR.mkdir(parents=True, exist_ok=True)
    REPORTS_DIR.mkdir(parents=True, exist_ok=True)
    (STATE_DIR / "footprint_candidates.json").write_text(json.dumps(report, indent=2))
    write_footprint_policy_reports(report["preflight"], STATE_DIR, REPORTS_DIR)
    lines = [
        "# Footprint Candidates",
        "",
        f"- Status: {report.get('status')}",
        f"- Blocking footprints: {len(report.get('candidate_reports') or [])}",
        "",
    ]
    for item in report.get("candidate_reports") or []:
        lines.append(f"## {item.get('footprint')}")
        lines.append(f"- Refs: {', '.join(item.get('refs') or []) or 'none'}")
        broad = item.get("broad_candidate_report") or {}
        selected = item.get("selected") or broad.get("selected")
        lines.append(f"- Selected: `{selected}`" if selected else "- Selected: none")
        for issue in item.get("preflight_issues") or []:
            lines.append(f"- Original issue: `{issue}`")
        candidates = item.get("candidates") or []
        if candidates:
            lines.append("- Conservative candidates:")
            for cand in candidates:
                lines.append(
                    f"  - `{cand.get('footprint')}`: {cand.get('status')}"
                    f" ({cand.get('drc_violations')} isolated DRC violation(s))"
                )
        broad_candidates = broad.get("candidates") or []
        lines.append(f"- Broad selected: `{broad.get('selected')}`" if broad.get("selected") else "- Broad selected: none")
        if broad_candidates:
            lines.append("- Broad preflighted candidates:")
            for cand in broad_candidates:
                lines.append(
                    f"  - `{cand.get('footprint')}`: {cand.get('status')}"
                    f" ({cand.get('drc_violations')} isolated DRC violation(s))"
                )
        lines.append("")
    (REPORTS_DIR / "footprint_candidates.md").write_text("\n".join(lines).rstrip() + "\n")


def main() -> int:
    parser = argparse.ArgumentParser()
    sub = parser.add_subparsers(dest="cmd", required=True)
    one = sub.add_parser("one", help="rank candidates for one footprint")
    one.add_argument("footprint")
    one.add_argument("--board", type=Path, default=None)
    graph_cmd = sub.add_parser("check-graph", help="rank candidates for blocking graph footprints")
    graph_cmd.add_argument("--graph", type=Path, default=STATE_DIR / "circuit_graph.json")
    graph_cmd.add_argument("--board", type=Path, default=None)
    args = parser.parse_args()

    board_path = args.board or target_pcb(PROJECT_DIR)
    if args.cmd == "one":
        report = candidate_report(board_path, args.footprint)
        print(json.dumps(report, indent=2))
        return 0 if report.get("selected") else 1

    graph = load_graph(args.graph)
    report = reports_for_graph(graph, board_path)
    write_reports(report)
    print(json.dumps(report, indent=2))
    return 0 if report.get("status") == "pass" else 1


if __name__ == "__main__":
    raise SystemExit(main())
