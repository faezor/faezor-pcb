#!/usr/bin/env python3
"""Deterministic KiCad footprint suitability checks.

The policy is intentionally generic: selected footprints are tested against the
current board rules on an isolated copy of the PCB. If a footprint has intrinsic
DRC violations before routing or placement interaction, the layout generator can
reject it with a clear report instead of hiding the problem in later DRC output.
"""
from __future__ import annotations

import json
import re
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Iterable

FOOTPRINT_ROOT = Path("/usr/share/kicad/footprints")
PROJECT_DIR = Path("/workspace/project")
MAX_ALTERNATIVE_TESTS = 25
MAX_ALTERNATIVES = 5
MECHANICAL_VARIANT_SUFFIXES = (
    "_HandSoldering",
    "_Handsoldering",
    "_CircularHoles",
)
BLOCKING_DRC_CODES = {
    "annular_width",
    "clearance",
    "copper_edge_clearance",
    "courtyards_overlap",
    "drill_out_of_range",
    "hole_clearance",
    "hole_to_hole",
    "item_on_disabled_layer",
    "malformed_courtyard",
    "padstack",
    "solder_mask_bridge",
}


def footprint_path(fp_id: str) -> tuple[Path, str]:
    if ":" not in fp_id:
        raise ValueError(f"footprint must be Lib:Name, got {fp_id!r}")
    lib, name = fp_id.split(":", 1)
    tried: list[Path] = []
    candidates = [
        FOOTPRINT_ROOT / f"{lib}.pretty",
        PROJECT_DIR / f"{lib}.pretty",
        PROJECT_DIR / "easyeda_libs" / f"{lib}.pretty",
    ]
    for lib_path in candidates:
        mod_path = lib_path / f"{name}.kicad_mod"
        tried.append(mod_path)
        if mod_path.exists():
            return lib_path, name
    for lib_path in PROJECT_DIR.glob(f"**/{lib}.pretty"):
        mod_path = lib_path / f"{name}.kicad_mod"
        tried.append(mod_path)
        if mod_path.exists():
            return lib_path, name
    tried_text = ", ".join(str(p) for p in tried[:8])
    raise FileNotFoundError(f"footprint not found: {fp_id} (tried {tried_text})")


def _to_mm(v: int) -> float:
    import pcbnew

    return float(pcbnew.ToMM(v))


def _mm(v: float) -> int:
    import pcbnew

    return pcbnew.FromMM(float(v))


def _board_center(board) -> tuple[float, float]:
    box = board.GetBoardEdgesBoundingBox()
    if box.GetWidth() > 0 and box.GetHeight() > 0:
        return (
            (_to_mm(box.GetLeft()) + _to_mm(box.GetRight())) / 2.0,
            (_to_mm(box.GetTop()) + _to_mm(box.GetBottom())) / 2.0,
        )
    return (25.0, 15.0)


def _clear_board_items(board) -> None:
    for track in list(board.GetTracks()):
        board.Remove(track)
    for zone in list(board.Zones()):
        board.Remove(zone)
    for fp in list(board.GetFootprints()):
        board.Remove(fp)


def _strip_top_level_items(board_text: str, remove: set[str]) -> str:
    """Remove selected top-level KiCad PCB objects while preserving setup/rules."""
    out: list[str] = []
    i = 0
    depth = 0
    n = len(board_text)
    while i < n:
        ch = board_text[i]
        if ch != "(":
            out.append(ch)
            if ch == ")" and depth > 0:
                depth -= 1
            i += 1
            continue

        j = i + 1
        while j < n and board_text[j].isspace():
            j += 1
        k = j
        while k < n and not board_text[k].isspace() and board_text[k] not in "()":
            k += 1
        symbol = board_text[j:k]
        if depth == 1 and symbol in remove:
            skip_depth = 0
            in_string = False
            escaped = False
            while i < n:
                c = board_text[i]
                if in_string:
                    if escaped:
                        escaped = False
                    elif c == "\\":
                        escaped = True
                    elif c == '"':
                        in_string = False
                else:
                    if c == '"':
                        in_string = True
                    elif c == "(":
                        skip_depth += 1
                    elif c == ")":
                        skip_depth -= 1
                        if skip_depth == 0:
                            i += 1
                            if i < n and board_text[i] == "\n":
                                i += 1
                            break
                i += 1
            continue

        out.append(ch)
        depth += 1
        i += 1
    return "".join(out)


def _copy_project_settings_for_temp_board(out_path: Path) -> None:
    """Give isolated DRC the project's KiCad rule settings.

    `kicad-cli pcb drc <board>` only sees a temporary board copy here. Without a
    matching project file next to that board, KiCad falls back to its built-in
    netclass and hole-clearance defaults, which are stricter than the project
    rules used for final board DRC.
    """
    project_files = sorted(PROJECT_DIR.glob("*.kicad_pro"))
    target = out_path.with_suffix(".kicad_pro")
    if not project_files:
        return
    text = project_files[0].read_text(errors="replace")
    try:
        data = json.loads(text)
        data.setdefault("meta", {})["filename"] = target.name
        target.write_text(json.dumps(data, indent=2) + "\n")
    except Exception:  # noqa: BLE001
        target.write_text(text)


def _pad_signature(fp_id: str) -> tuple[str, ...]:
    import pcbnew

    lib_path, name = footprint_path(fp_id)
    fp = pcbnew.FootprintLoad(str(lib_path), name)
    if fp is None:
        raise RuntimeError(f"could not load footprint {fp_id}")
    return tuple(sorted({str(p.GetNumber()) for p in fp.Pads()}))


def _place_one_footprint(board_path: Path, fp_id: str, out_path: Path) -> None:
    import pcbnew

    base_path = out_path.with_name(out_path.stem + ".base.kicad_pcb")
    base_path.write_text(_strip_top_level_items(
        board_path.read_text(errors="replace"),
        {"footprint", "segment", "via", "zone"},
    ))
    board = pcbnew.LoadBoard(str(base_path))
    lib_path, name = footprint_path(fp_id)
    fp = pcbnew.FootprintLoad(str(lib_path), name)
    if fp is None:
        raise RuntimeError(f"could not load footprint {fp_id}")
    cx, cy = _board_center(board)
    fp.SetReference("FP1")
    fp.SetValue(name)
    fp.SetPosition(pcbnew.VECTOR2I(_mm(cx), _mm(cy)))
    board.Add(fp)
    pcbnew.SaveBoard(str(out_path), board)
    _copy_project_settings_for_temp_board(out_path)


def _parse_drc_count(text: str) -> int | None:
    match = re.search(r"Found\s+(\d+)\s+DRC violations?", text)
    if match:
        return int(match.group(1))
    return None


def _drc_issue_summary(text: str, limit: int = 8) -> list[str]:
    issues: list[str] = []
    for line in text.splitlines():
        stripped = line.strip()
        if not stripped.startswith("["):
            continue
        if "unconnected_items" in stripped:
            continue
        issues.append(stripped)
        if len(issues) >= limit:
            break
    return issues


def _issue_code(line: str) -> str | None:
    match = re.match(r"\[([^\]]+)\]", line.strip())
    return match.group(1) if match else None


def _has_blocking_issues(issues: list[str]) -> bool:
    return any((_issue_code(issue) or "") in BLOCKING_DRC_CODES for issue in issues)


def _run_drc(board_file: Path, report_file: Path) -> tuple[int, str]:
    proc = subprocess.run(
        ["kicad-cli", "pcb", "drc", str(board_file), "--output", str(report_file)],
        text=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        timeout=30,
        check=False,
    )
    report = report_file.read_text(errors="replace") if report_file.exists() else ""
    return proc.returncode, proc.stdout + "\n" + report


def _test_footprint(board_path: Path, fp_id: str, work_dir: Path) -> dict:
    safe_name = re.sub(r"[^A-Za-z0-9_.-]+", "_", fp_id)
    test_board = work_dir / f"{safe_name}.kicad_pcb"
    report_file = work_dir / f"{safe_name}.drc.rpt"
    try:
        place = subprocess.run(
            ["python3", str(Path(__file__)), "_place-one", str(board_path), fp_id, str(test_board)],
            text=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            timeout=30,
            check=False,
        )
        if place.returncode != 0:
            raise RuntimeError(place.stdout.strip() or f"failed to isolate footprint {fp_id}")
        rc, text = _run_drc(test_board, report_file)
        count = _parse_drc_count(text)
        issues = _drc_issue_summary(text)
        valid = (count == 0) if count is not None else rc == 0
        blocking = _has_blocking_issues(issues)
        status = "pass" if valid else "fail" if blocking else "warning"
        return {
            "footprint": fp_id,
            "status": status,
            "drc_violations": 0 if valid and count is None else count,
            "issues": [] if valid else issues,
        }
    except FileNotFoundError as e:
        return {"footprint": fp_id, "status": "missing", "error": str(e)}
    except Exception as e:  # noqa: BLE001
        return {"footprint": fp_id, "status": "error", "error": str(e)}


def _tokens(name: str) -> set[str]:
    return {t.lower() for t in re.split(r"[^A-Za-z0-9]+", name) if t}


def _candidate_score(original: str, candidate: str) -> tuple[float, str]:
    orig_tokens = _tokens(original)
    cand_tokens = _tokens(candidate)
    overlap = len(orig_tokens & cand_tokens)
    union = max(1, len(orig_tokens | cand_tokens))
    return (overlap / union, candidate)


def _candidate_footprints(fp_id: str) -> Iterable[str]:
    lib, name = fp_id.split(":", 1)
    lib_path = FOOTPRINT_ROOT / f"{lib}.pretty"
    if not lib_path.exists():
        return []
    scored: list[tuple[float, str]] = []
    for path in lib_path.glob("*.kicad_mod"):
        cand_name = path.stem
        cand_id = f"{lib}:{cand_name}"
        if cand_id == fp_id:
            continue
        scored.append(_candidate_score(name, cand_name))
    return [
        f"{lib}:{name}"
        for _score, name in sorted(scored, key=lambda x: (-x[0], x[1]))[:MAX_ALTERNATIVE_TESTS]
    ]


def _strip_mechanical_variant_suffix(name: str) -> str:
    out = name
    changed = True
    while changed:
        changed = False
        for suffix in MECHANICAL_VARIANT_SUFFIXES:
            if out.endswith(suffix):
                out = out[: -len(suffix)]
                changed = True
    return out


def _is_conservative_mechanical_variant(original_fp: str, candidate_fp: str) -> bool:
    if ":" not in original_fp or ":" not in candidate_fp:
        return False
    orig_lib, orig_name = original_fp.split(":", 1)
    cand_lib, cand_name = candidate_fp.split(":", 1)
    if orig_lib != cand_lib:
        return False
    if cand_name == orig_name:
        return True
    return _strip_mechanical_variant_suffix(orig_name) == _strip_mechanical_variant_suffix(cand_name)


def conservative_candidate_footprints(fp_id: str) -> list[str]:
    if ":" not in fp_id:
        return []
    candidates = [
        cand for cand in _candidate_footprints(fp_id)
        if _is_conservative_mechanical_variant(fp_id, cand)
    ]
    return candidates[:MAX_ALTERNATIVE_TESTS]


def footprint_drc_status(board_path: Path, fp_id: str) -> dict:
    with tempfile.TemporaryDirectory(prefix="fp-policy-one-") as tmp:
        return _test_footprint(board_path, fp_id, Path(tmp))


def candidate_report(board_path: Path, fp_id: str) -> dict:
    try:
        wanted_pads = _pad_signature(fp_id)
    except Exception as e:  # noqa: BLE001
        return {
            "footprint": fp_id,
            "status": "error",
            "error": str(e),
            "candidates": [],
            "selected": None,
        }
    candidates: list[dict] = []
    with tempfile.TemporaryDirectory(prefix="fp-policy-candidates-") as tmp:
        work_dir = Path(tmp)
        for cand in conservative_candidate_footprints(fp_id):
            try:
                if _pad_signature(cand) != wanted_pads:
                    continue
            except Exception:
                continue
            result = _test_footprint(board_path, cand, work_dir)
            result["mechanical_relation"] = "same base footprint plus conservative suffix variant"
            candidates.append(result)
    selected = None
    for cand in candidates:
        if cand.get("status") in {"pass", "warning"}:
            selected = cand.get("footprint")
            break
    return {
        "footprint": fp_id,
        "status": "pass" if selected else "no_valid_candidate",
        "candidates": candidates,
        "selected": selected,
    }


def _compatible_alternatives(board_path: Path, fp_id: str, work_dir: Path) -> list[dict]:
    try:
        wanted_pads = _pad_signature(fp_id)
    except Exception:
        return []
    matches: list[dict] = []
    for candidate in conservative_candidate_footprints(fp_id):
        try:
            if _pad_signature(candidate) != wanted_pads:
                continue
        except Exception:
            continue
        result = _test_footprint(board_path, candidate, work_dir)
        if result.get("status") in {"pass", "warning"}:
            matches.append({
                "footprint": candidate,
                "reason": "same library, same base footprint, exact pad-number set; isolated DRC passes",
            })
            if len(matches) >= MAX_ALTERNATIVES:
                break
    return matches


def component_footprints(graph: dict) -> dict[str, list[str]]:
    by_fp: dict[str, list[str]] = {}
    for comp in graph.get("components", []) or []:
        ref = str(comp.get("ref") or "").strip()
        lib_id = str(comp.get("lib_id") or "")
        fp_id = str(comp.get("footprint") or "").strip()
        if not ref or lib_id.startswith("power:") or not fp_id:
            continue
        by_fp.setdefault(fp_id, []).append(ref)
    return by_fp


def check_graph_footprints(graph: dict, board_path: Path) -> dict:
    by_fp = component_footprints(graph)
    results: list[dict] = []
    with tempfile.TemporaryDirectory(prefix="fp-policy-") as tmp:
        work_dir = Path(tmp)
        for fp_id, refs in sorted(by_fp.items()):
            result = _test_footprint(board_path, fp_id, work_dir)
            result["refs"] = sorted(refs)
            if result.get("status") in {"fail", "error", "missing"}:
                result["compatible_alternatives"] = _compatible_alternatives(board_path, fp_id, work_dir)
            results.append(result)
    invalid = [r for r in results if r.get("status") in {"fail", "error", "missing"}]
    warnings = [r for r in results if r.get("status") == "warning"]
    return {
        "status": "pass" if not invalid else "fail",
        "total_unique_footprints": len(results),
        "invalid_count": len(invalid),
        "warning_count": len(warnings),
        "results": results,
    }


def write_footprint_policy_reports(report: dict, state_dir: Path, reports_dir: Path) -> None:
    state_dir.mkdir(parents=True, exist_ok=True)
    reports_dir.mkdir(parents=True, exist_ok=True)
    (state_dir / "footprint_preflight.json").write_text(json.dumps(report, indent=2))
    lines = [
        "# Footprint Preflight",
        "",
        f"- Status: {report.get('status')}",
        f"- Unique footprints checked: {report.get('total_unique_footprints', 0)}",
        f"- Invalid footprints: {report.get('invalid_count', 0)}",
        f"- Warning-only footprints: {report.get('warning_count', 0)}",
        "",
    ]
    for item in report.get("results", []):
        refs = ", ".join(item.get("refs") or [])
        lines.append(f"## {item.get('footprint')}")
        lines.append(f"- Refs: {refs or 'none'}")
        lines.append(f"- Status: {item.get('status')}")
        if item.get("drc_violations") is not None:
            lines.append(f"- DRC violations: {item.get('drc_violations')}")
        if item.get("error"):
            lines.append(f"- Error: {item.get('error')}")
        for issue in item.get("issues") or []:
            lines.append(f"- Issue: `{issue}`")
        alternatives = item.get("compatible_alternatives") or []
        if alternatives:
            lines.append("- Compatible alternatives found:")
            for alt in alternatives:
                lines.append(f"  - `{alt['footprint']}` ({alt['reason']})")
        lines.append("")
    (reports_dir / "footprint_preflight.md").write_text("\n".join(lines).rstrip() + "\n")


def blocking_issues(report: dict) -> list[str]:
    issues = []
    for item in report.get("results", []):
        if item.get("status") not in {"fail", "error", "missing"}:
            continue
        refs = ", ".join(item.get("refs") or [])
        fp = item.get("footprint")
        detail = item.get("error") or (
            f"{item.get('drc_violations')} isolated DRC violation(s)"
            if item.get("drc_violations") is not None
            else "isolated footprint DRC failed"
        )
        issues.append(f"{fp} used by {refs or 'unknown refs'}: {detail}")
    return issues


def warning_messages(report: dict) -> list[str]:
    messages = []
    for item in report.get("results", []):
        if item.get("status") != "warning":
            continue
        refs = ", ".join(item.get("refs") or [])
        fp = item.get("footprint")
        detail = (
            f"{item.get('drc_violations')} isolated non-blocking DRC warning(s)"
            if item.get("drc_violations") is not None
            else "isolated non-blocking DRC warning"
        )
        messages.append(f"{fp} used by {refs or 'unknown refs'}: {detail}")
    return messages


def main() -> int:
    if len(sys.argv) >= 2 and sys.argv[1] == "_place-one":
        if len(sys.argv) != 5:
            print("usage: footprint_policy.py _place-one <board> <footprint> <out>")
            return 2
        _place_one_footprint(Path(sys.argv[2]), sys.argv[3], Path(sys.argv[4]))
        print(json.dumps({"status": "ok", "board": sys.argv[4]}))
        return 0
    if len(sys.argv) >= 2 and sys.argv[1] == "check-graph":
        project_dir = Path("/workspace/project")
        run_dir = Path("/workspace/run")
        state_dir = run_dir / "state"
        reports_dir = run_dir / "reports"
        graph_path = state_dir / "circuit_graph.json"
        board_paths = sorted(project_dir.glob("*.kicad_pcb"))
        if not graph_path.exists():
            raise FileNotFoundError(f"missing graph file: {graph_path}")
        if not board_paths:
            raise FileNotFoundError(f"no .kicad_pcb file found in {project_dir}")
        graph = json.loads(graph_path.read_text())
        report = check_graph_footprints(graph, board_paths[0])
        write_footprint_policy_reports(report, state_dir, reports_dir)
        print(json.dumps(report))
        return 0 if report.get("status") == "pass" else 1
    print(
        "usage:\n"
        "  footprint_policy.py check-graph\n"
        "  footprint_policy.py _place-one <board> <footprint> <out>"
    )
    return 2


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except Exception as e:  # noqa: BLE001
        print(json.dumps({"status": "failed", "error": str(e)}))
        raise SystemExit(1)
