#!/usr/bin/env python3
"""Generate a KiCad schematic from a normalized circuit graph.

Input:  /workspace/run/state/circuit_graph.json
Output: /workspace/project/<existing>.kicad_sch

This keeps schematic file writing deterministic and tool-owned. LLM agents
should decide the circuit graph, part choices, and connection intent; this tool
handles KiCad coordinate/pin plumbing through kicad-sch-api.
"""
from __future__ import annotations

import json
import os
import re
import sys
import uuid
from pathlib import Path

from footprint_policy import blocking_issues as footprint_blocking_issues
from footprint_policy import candidate_report, check_graph_footprints, warning_messages as footprint_warning_messages
from footprint_policy import footprint_path as resolve_footprint_path
from footprint_policy import write_footprint_policy_reports
from footprint_candidates import broad_candidate_report
from layout_intent import LayoutIntentError, validate_layout_intent_files

PROJECT_DIR = Path("/workspace/project")
RUN_DIR = Path("/workspace/run")
STATE_DIR = RUN_DIR / "state"
REPORTS_DIR = RUN_DIR / "reports"
FOOTPRINT_CANDIDATES_JSON = STATE_DIR / "footprint_candidates.json"
FOOTPRINT_CANDIDATES_MD = REPORTS_DIR / "footprint_candidates.md"

GRID = 1.27
FOOTPRINT_ROOT = Path("/usr/share/kicad/footprints")
SYMBOL_ROOT = Path("/usr/share/kicad/symbols")
POWER_NET_PATTERN = r"^(?:GND|VCC|VDD|VBUS|VBAT|VIN|VOUT|\+?\d+(?:\.\d+)?V|\+?\d+V\d*)"
GLOBAL_OUTPUT_LABELS: list[tuple[str, tuple[float, float], str]] = []


def configure_project_symbol_search_path() -> None:
    """Expose project-local symbol libraries to kicad-sch-api."""
    dirs = [PROJECT_DIR / "easyeda_libs", PROJECT_DIR, SYMBOL_ROOT]
    existing = [Path(p) for p in os.environ.get("KICAD_SYMBOL_DIR", "").split(os.pathsep) if p]
    merged: list[str] = []
    seen: set[str] = set()
    for directory in [*dirs, *existing]:
        if not directory.exists() or not any(directory.glob("*.kicad_sym")):
            continue
        text = str(directory)
        if text in seen:
            continue
        seen.add(text)
        merged.append(text)
    if merged:
        os.environ["KICAD_SYMBOL_DIR"] = os.pathsep.join(merged)


def load_graph(path: Path) -> dict:
    if not path.exists():
        raise FileNotFoundError(f"missing graph file: {path}")
    graph = json.loads(path.read_text())
    if not isinstance(graph, dict):
        raise ValueError("circuit graph must be a JSON object")
    if not isinstance(graph.get("components"), list) or not graph["components"]:
        raise ValueError("circuit graph requires non-empty components[]")
    if not isinstance(graph.get("nets"), list):
        raise ValueError("circuit graph requires nets[]")
    return graph


def target_schematic(graph: dict) -> Path:
    if graph.get("schematic"):
        p = PROJECT_DIR / str(graph["schematic"])
        if p.suffix != ".kicad_sch":
            raise ValueError("schematic target must end with .kicad_sch")
        return p
    paths = sorted(PROJECT_DIR.glob("*.kicad_sch"))
    if not paths:
        raise FileNotFoundError("no .kicad_sch file found in /workspace/project")
    return paths[0]


def target_pcb() -> Path | None:
    paths = sorted(PROJECT_DIR.glob("*.kicad_pcb"))
    return paths[0] if paths else None


def auto_position(index: int) -> tuple[float, float]:
    col = index % 5
    row = index // 5
    return (round(35.56 + col * 50.8, 2), round(35.56 + row * 38.1, 2))


def role_for_component(comp: dict) -> str:
    ref = str(comp.get("ref") or "")
    text = " ".join(str(comp.get(k) or "") for k in ("lib_id", "footprint", "value"))
    if str(comp.get("lib_id") or "").startswith("power:"):
        return "power"
    if re.match(r"^(J|P|X|CN|CONN)\d+", ref, flags=re.I) or "Connector" in text or "TerminalBlock" in text:
        return "connector"
    if re.match(r"^(SW|S|JP|JMP)\d+", ref, flags=re.I) or re.search(r"\b(switch|button|jumper|dip|selector)\b", text, flags=re.I):
        return "control"
    if re.match(r"^(R|C|L|D|FB|F|TVS|NTC|PTC|RV)\d+", ref, flags=re.I):
        return "passive"
    if re.match(r"^(U|IC|Q|M|MOD)\d+", ref, flags=re.I):
        return "active"
    return "part"


def load_layout_draft() -> dict:
    path = STATE_DIR / "layout_intent_draft.json"
    if not path.exists():
        return {}
    try:
        data = json.loads(path.read_text())
    except Exception:
        return {}
    return data if isinstance(data, dict) else {}


def assign_readable_positions(graph: dict) -> list[str]:
    """Lay out the schematic by functional clusters before symbol creation.

    PCB placement is handled later by layout_to_pcb.py. This only affects the
    generated schematic/PDF, keeping external access on the sides and grouping
    passives near their owning functional block.
    """
    warnings: list[str] = []
    components = [comp for comp in graph.get("components") or [] if isinstance(comp, dict)]
    by_ref = {str(comp.get("ref") or ""): comp for comp in components if comp.get("ref")}
    physical = [comp for comp in components if not str(comp.get("lib_id") or "").startswith("power:")]
    draft = load_layout_draft()
    clusters = [c for c in draft.get("clusters") or [] if isinstance(c, dict)]
    assigned: set[str] = set()

    edge_x = {"left": 35.56, "right": 238.76, "top": 111.76, "bottom": 111.76, "none": 111.76, "center": 111.76}
    edge_y = {"left": 45.72, "right": 45.72, "top": 30.48, "bottom": 152.4, "none": 78.74, "center": 78.74}
    edge_counts = {key: 0 for key in edge_x}
    center_count = 0

    def place_cluster(cluster: dict) -> None:
        nonlocal center_count
        members = [str(ref) for ref in cluster.get("members") or [] if str(ref) in by_ref]
        if not members:
            return
        anchor = str(cluster.get("anchor") or members[0])
        if anchor not in by_ref:
            anchor = members[0]
        edge = str(cluster.get("edge_preference") or "none").lower()
        if edge not in edge_x:
            edge = "none"
        if edge in {"left", "right"}:
            idx = edge_counts[edge]
            edge_counts[edge] += 1
            base = (edge_x[edge], edge_y[edge] + idx * 53.34)
        elif edge in {"top", "bottom"}:
            idx = edge_counts[edge]
            edge_counts[edge] += 1
            base = (edge_x[edge] + idx * 53.34, edge_y[edge])
        else:
            idx = center_count
            center_count += 1
            base = (111.76 + (idx % 2) * 58.42, 63.5 + (idx // 2) * 50.8)
        by_ref[anchor]["position"] = [round(base[0], 2), round(base[1], 2)]
        assigned.add(anchor)
        others = [ref for ref in members if ref != anchor]
        others.sort(key=lambda ref: (role_for_component(by_ref[ref]) != "passive", ref))
        for i, ref in enumerate(others):
            row = i // 4
            col = i % 4
            direction = -1 if edge == "right" else 1
            x = base[0] + direction * (35.56 + col * 25.4)
            y = base[1] + 15.24 + row * 17.78
            by_ref[ref]["position"] = [round(x, 2), round(y, 2)]
            assigned.add(ref)

    for cluster in clusters:
        place_cluster(cluster)

    leftovers = [comp for comp in physical if str(comp.get("ref") or "") not in assigned]
    leftovers.sort(key=lambda comp: (role_for_component(comp), str(comp.get("ref") or "")))
    for i, comp in enumerate(leftovers):
        x, y = auto_position(i + len(assigned))
        comp["position"] = [x, y]
        warnings.append(f"assigned deterministic schematic position for unclustered component {comp.get('ref')}")

    power = [comp for comp in components if str(comp.get("lib_id") or "").startswith("power:")]
    for i, comp in enumerate(power):
        comp["position"] = [round(40.64 + (i % 8) * 25.4, 2), round(190.5 + (i // 8) * 15.24, 2)]
    return warnings


def component_position(component: dict, index: int) -> tuple[float, float]:
    pos = component.get("position")
    if pos is None:
        return auto_position(index)
    if not (isinstance(pos, list) and len(pos) == 2):
        raise ValueError(f"{component.get('ref')} position must be [x, y]")
    return (float(pos[0]), float(pos[1]))


def component_lookup(graph: dict) -> dict[str, dict]:
    return {str(c.get("ref") or "").strip(): c for c in graph.get("components", [])}


def used_symbol_libraries(graph: dict) -> list[str]:
    libs: set[str] = set()
    for comp in graph.get("components", []):
        lib_id = str(comp.get("lib_id") or "").strip()
        if not lib_id or ".kicad_sym" in lib_id or ":" not in lib_id:
            continue
        lib_name, _sym_name = lib_id.split(":", 1)
        if (SYMBOL_ROOT / f"{lib_name}.kicad_sym").exists():
            libs.add(lib_name)
    return sorted(libs)


def sym_lib_row(lib_name: str) -> str:
    return (
        f'  (lib (name "{lib_name}")(type "KiCad")'
        f'(uri "${{KICAD9_SYMBOL_DIR}}/{lib_name}.kicad_sym")'
        f'(options "")(descr "{lib_name} symbols"))'
    )


def ensure_project_symbol_libraries(graph: dict) -> list[str]:
    """Keep the project sym-lib-table aligned with generated stock symbols."""
    libs = used_symbol_libraries(graph)
    if not libs:
        return []

    table = PROJECT_DIR / "sym-lib-table"
    existing = table.read_text() if table.exists() else "(sym_lib_table\n)\n"
    present = set()
    for line in existing.splitlines():
        marker = '(name "'
        if marker not in line:
            continue
        present.add(line.split(marker, 1)[1].split('"', 1)[0])

    missing = [lib for lib in libs if lib not in present]
    if not missing:
        return []

    rows = "\n".join(sym_lib_row(lib) for lib in missing)
    stripped = existing.rstrip()
    if stripped.endswith(")"):
        updated = stripped[:-1].rstrip() + "\n" + rows + "\n)\n"
    else:
        updated = "(sym_lib_table\n" + rows + "\n)\n"
    table.write_text(updated)
    return [f"added project symbol library entry: {lib}" for lib in missing]


def next_flag_ref(components: list[dict]) -> str:
    used = {str(c.get("ref") or "") for c in components}
    i = 1
    while f"#FLG{i:02d}" in used:
        i += 1
    return f"#FLG{i:02d}"


def resolve_local_symbol_lib_id(lib_id: str) -> str:
    if ".kicad_sym" not in lib_id or lib_id.startswith("/"):
        return lib_id
    if ":" not in lib_id:
        return str(PROJECT_DIR / lib_id)
    file_part, sym_name = lib_id.rsplit(":", 1)
    return f"{PROJECT_DIR / file_part}:{sym_name}"


def symbol_pin_types(lib_id: str) -> dict[str, str]:
    try:
        from kicad_sym import cmd_pins
    except Exception:
        return {}
    info = cmd_pins(resolve_local_symbol_lib_id(lib_id))
    if not isinstance(info, dict) or info.get("error"):
        return {}
    return {
        str(pin.get("number") or ""): str(pin.get("electrical") or "")
        for pin in info.get("pins", [])
        if pin.get("number")
    }


def prune_redundant_power_flags(graph: dict) -> list[str]:
    """Remove PWR_FLAGs from nets already driven by a real power-output pin."""
    warnings: list[str] = []
    by_ref = component_lookup(graph)
    pin_type_cache: dict[str, dict[str, str]] = {}
    removed_refs: set[str] = set()

    for net in graph.get("nets", []):
        raw_pins = list(net.get("pins") or [])
        pins = [normalize_pin(p) for p in raw_pins]
        flag_refs = {
            ref for ref, _pin in pins
            if by_ref.get(ref, {}).get("lib_id") == "power:PWR_FLAG"
        }
        if not flag_refs:
            continue

        driven_by: list[str] = []
        for ref, pin in pins:
            comp = by_ref.get(ref)
            if not comp or comp.get("lib_id") == "power:PWR_FLAG":
                continue
            lib_id = str(comp.get("lib_id") or "")
            if lib_id not in pin_type_cache:
                pin_type_cache[lib_id] = symbol_pin_types(lib_id)
            if pin_type_cache[lib_id].get(pin) == "power_out":
                driven_by.append(f"{ref}.{pin}")

        if not driven_by:
            continue

        net["pins"] = [
            raw for raw in raw_pins
            if normalize_pin(raw)[0] not in flag_refs
        ]
        removed_refs.update(flag_refs)
        refs = ", ".join(sorted(flag_refs))
        warnings.append(
            f"removed redundant PWR_FLAG {refs} from driven net "
            f"{net.get('name') or '<unnamed>'} ({', '.join(driven_by)} already drives it)"
        )

    if removed_refs:
        still_used = {
            ref
            for net in graph.get("nets", [])
            for ref, _pin in [normalize_pin(p) for p in (net.get("pins") or [])]
        }
        still_used.update(
            ref for ref, _pin in [normalize_pin(p) for p in (graph.get("no_connects") or [])]
        )
        graph["components"] = [
            comp for comp in graph.get("components", [])
            if comp.get("ref") not in removed_refs or comp.get("ref") in still_used
        ]

    return warnings


def add_missing_power_flags(graph: dict) -> list[str]:
    """KiCad ERC needs an explicit power output on externally supplied rails."""
    warnings: list[str] = []
    by_ref = component_lookup(graph)
    pin_type_cache: dict[str, dict[str, str]] = {}
    for net in graph.get("nets", []):
        pins = [normalize_pin(p) for p in (net.get("pins") or [])]
        has_power_symbol = any(
            (by_ref.get(ref, {}).get("lib_id") or "").startswith("power:")
            and by_ref.get(ref, {}).get("lib_id") != "power:PWR_FLAG"
            for ref, _pin in pins
        )
        has_flag = any(by_ref.get(ref, {}).get("lib_id") == "power:PWR_FLAG" for ref, _pin in pins)
        has_real_power_output = False
        has_power_input = False
        for ref, pin in pins:
            comp = by_ref.get(ref)
            if not comp or comp.get("lib_id") == "power:PWR_FLAG":
                continue
            lib_id = str(comp.get("lib_id") or "")
            if lib_id not in pin_type_cache:
                pin_type_cache[lib_id] = symbol_pin_types(lib_id)
            pin_type = pin_type_cache[lib_id].get(pin)
            if pin_type == "power_out":
                has_real_power_output = True
                break
            if pin_type == "power_in":
                has_power_input = True
        power_like_name = re.search(POWER_NET_PATTERN, str(net.get("name") or "").upper()) is not None
        if (not has_power_symbol and not (has_power_input and power_like_name)) or has_flag or has_real_power_output:
            continue
        ref = next_flag_ref(graph["components"])
        graph["components"].append({
            "ref": ref,
            "lib_id": "power:PWR_FLAG",
            "value": "PWR_FLAG",
        })
        net.setdefault("pins", []).append(f"{ref}.1")
        by_ref[ref] = graph["components"][-1]
        warnings.append(f"added missing PWR_FLAG {ref} to net {net.get('name') or '<unnamed>'}")
    return warnings


def add_components(sch, graph: dict) -> dict[str, object]:
    components: dict[str, object] = {}
    for i, comp in enumerate(graph["components"]):
        ref = str(comp.get("ref") or "").strip()
        lib_id = str(comp.get("lib_id") or "").strip()
        if not ref or not lib_id:
            raise ValueError(f"component #{i} requires ref and lib_id")
        if ref in components:
            raise ValueError(f"duplicate component ref: {ref}")
        x, y = component_position(comp, i)
        props = dict(comp.get("properties") or {})
        components[ref] = sch.components.add(
            lib_id=resolve_local_symbol_lib_id(lib_id),
            reference=ref,
            value=str(comp.get("value") or ""),
            position=(x, y),
            footprint=comp.get("footprint") or None,
            rotation=float(comp.get("rotation") or 0),
            **props,
        )
    return components


def normalize_pin(pin) -> tuple[str, str]:
    if isinstance(pin, str) and "." in pin:
        ref, num = pin.split(".", 1)
        return ref.strip(), num.strip()
    if isinstance(pin, list) and len(pin) == 2:
        return str(pin[0]).strip(), str(pin[1]).strip()
    if isinstance(pin, dict):
        return str(pin.get("ref") or "").strip(), str(pin.get("pin") or "").strip()
    raise ValueError(f"invalid pin reference: {pin!r}")


def graph_pins_for_ref(graph: dict, ref: str) -> list[str]:
    pins: list[str] = []
    for net in graph.get("nets", []) or []:
        for item in net.get("pins") or []:
            pin_ref, pin_num = normalize_pin(item)
            if pin_ref == ref and pin_num:
                pins.append(pin_num)
    return pins


PinPoint = tuple[str, str, str, float, float]


def graph_pin_points(sch, graph: dict) -> list[PinPoint]:
    points: list[PinPoint] = []
    for net in graph.get("nets", []) or []:
        net_name = str(net.get("name") or "").strip()
        for item in net.get("pins") or []:
            ref, pin = normalize_pin(item)
            if not ref or not pin:
                continue
            pos = sch.get_component_pin_position(ref, pin)
            if pos is not None:
                points.append((net_name, ref, pin, round(float(pos.x), 2), round(float(pos.y), 2)))
    return points


def clear_label_stub(points: list[PinPoint], ref: str, pin: str, start: tuple[float, float], end: tuple[float, float]) -> bool:
    eps = 0.01
    x1, y1 = start
    x2, y2 = end
    for _net, other_ref, other_pin, x, y in points:
        if other_ref == ref and other_pin == pin:
            continue
        if abs(x - x2) < eps and abs(y - y2) < eps:
            return False
        if abs(y1 - y2) < eps and abs(y - y1) < eps and min(x1, x2) + eps < x < max(x1, x2) - eps:
            return False
        if abs(x1 - x2) < eps and abs(x - x1) < eps and min(y1, y2) + eps < y < max(y1, y2) - eps:
            return False
    return True


def net_role(net: dict) -> str:
    return str(net.get("role") or net.get("net_role") or net.get("type") or "").strip().lower()


def pin_type_for(by_ref: dict[str, dict], cache: dict[str, dict[str, str]], ref: str, pin: str) -> str:
    comp = by_ref.get(ref) or {}
    lib_id = str(comp.get("lib_id") or "")
    if lib_id not in cache:
        cache[lib_id] = symbol_pin_types(lib_id)
    return str(cache[lib_id].get(pin) or "").strip().lower()


def externally_driven_net(graph: dict, net: dict, pins: list[tuple[str, str]], cache: dict[str, dict[str, str]]) -> bool:
    """Infer nets driven from off-board/passive sources instead of net names."""
    role = net_role(net)
    if role in {"external_input", "externally_driven", "antenna_input", "rf_input"}:
        return True
    if role in {"power", "ground", "external_output", "bidirectional"}:
        return False
    name = str(net.get("name") or "")
    if re.search(POWER_NET_PATTERN, name.upper()):
        return False

    by_ref = component_lookup(graph)
    has_input = False
    has_driver = False
    has_external_or_passive = False
    for ref, pin in pins:
        comp = by_ref.get(ref) or {}
        lib_id = str(comp.get("lib_id") or "")
        if lib_id.startswith("power:"):
            has_driver = True
            continue
        pin_type = pin_type_for(by_ref, cache, ref, pin)
        category = component_category(lib_id, ref)
        if pin_type in {"output", "power_out", "bidirectional", "tri_state"}:
            has_driver = True
        if pin_type in {"input", "power_in"}:
            has_input = True
        if category in {"connector", "resistor", "capacitor", "inductor"} or pin_type in {"passive", "unspecified"}:
            has_external_or_passive = True
    return has_input and has_external_or_passive and not has_driver


def driver_label_pin(graph: dict, pins: list[tuple[str, str]], cache: dict[str, dict[str, str]]) -> tuple[str, str] | None:
    by_ref = component_lookup(graph)
    for wanted in ({"connector"}, {"resistor", "capacitor", "inductor"}, {"part"}):
        for ref, pin in pins:
            comp = by_ref.get(ref) or {}
            lib_id = str(comp.get("lib_id") or "")
            pin_type = pin_type_for(by_ref, cache, ref, pin)
            if component_category(lib_id, ref) in wanted or pin_type in {"passive", "unspecified"}:
                return ref, pin
    return pins[0] if pins else None


def inject_global_output_labels(path: Path) -> None:
    if not GLOBAL_OUTPUT_LABELS:
        return
    blocks = []
    for name, (x, y), shape in GLOBAL_OUTPUT_LABELS:
        blocks.append(
            f'\n\t(global_label {json.dumps(name)}\n'
            f'\t\t(shape {shape})\n'
            f'\t\t(at {x:g} {y:g} 0)\n'
            '\t\t(effects\n'
            '\t\t\t(font\n'
            '\t\t\t\t(size 0.8 0.8)\n'
            '\t\t\t)\n'
            '\t\t\t(justify left)\n'
            '\t\t)\n'
            f'\t\t(uuid "{uuid.uuid4()}")\n'
            '\t)\n'
        )
    text = path.read_text()
    marker = "\n\t(no_connect\n"
    if marker not in text:
        marker = "\n\t(sheet_instances\n"
    text = text.replace(marker, "".join(blocks) + marker, 1)
    path.write_text(text)


def label_anchor_for_pin(sch, graph: dict, ref: str, pin: str, pin_points: list[PinPoint]) -> tuple[float, float]:
    """Place net labels just outside the symbol pin instead of on top of it."""
    pos = sch.get_component_pin_position(ref, pin)
    if pos is None:
        raise ValueError(f"could not locate pin {ref}.{pin}")
    comp = component_lookup(graph).get(ref, {})
    cx, cy = component_position(comp, 0)
    dx = float(pos.x) - cx
    dy = float(pos.y) - cy

    same_x = 0
    same_y = 0
    for other_pin in graph_pins_for_ref(graph, ref):
        other = sch.get_component_pin_position(ref, other_pin)
        if other is None:
            continue
        if abs(float(other.x) - float(pos.x)) < 0.01 and abs(float(other.y) - float(pos.y)) >= 0.01:
            same_x += 1
        if abs(float(other.y) - float(pos.y)) < 0.01 and abs(float(other.x) - float(pos.x)) >= 0.01:
            same_y += 1

    offset = 5.08
    start = (round(float(pos.x), 2), round(float(pos.y), 2))
    if same_x > same_y or (same_x == same_y and abs(dx) >= abs(dy)):
        primary = (-1.0 if dx <= 0 else 1.0, 0.0)
        secondary = (0.0, -1.0 if dy <= 0 else 1.0)
    else:
        primary = (0.0, -1.0 if dy <= 0 else 1.0)
        secondary = (-1.0 if dx <= 0 else 1.0, 0.0)
    candidates = [
        primary,
        secondary,
        (-primary[0], -primary[1]),
        (-secondary[0], -secondary[1]),
    ]
    anchors = [(round(start[0] + vx * offset, 2), round(start[1] + vy * offset, 2)) for vx, vy in candidates]
    for anchor in anchors:
        if clear_label_stub(pin_points, ref, pin, start, anchor):
            return anchor
    return anchors[0]


def wire_nets(sch, graph: dict, refs: set[str]) -> list[str]:
    warnings: list[str] = []
    GLOBAL_OUTPUT_LABELS.clear()
    pin_points = graph_pin_points(sch, graph)
    labeled_pin_positions: set[tuple[str, float, float]] = set()
    pin_type_cache: dict[str, dict[str, str]] = {}
    for net in graph.get("nets", []):
        name = str(net.get("name") or "").strip()
        pins = [normalize_pin(p) for p in (net.get("pins") or [])]
        pins = [(r, p) for r, p in pins if r and p]
        if len(pins) < 2:
            warnings.append(f"net {name or '<unnamed>'} has fewer than two pins")
            continue
        for ref, _pin in pins:
            if ref not in refs:
                raise ValueError(f"net {name} references unknown component {ref}")
        driver_pin = None
        if externally_driven_net(graph, net, pins, pin_type_cache):
            driver_pin = driver_label_pin(graph, pins, pin_type_cache)
        for ref, pin in pins:
            try:
                pin_pos = sch.get_component_pin_position(ref, pin)
                if pin_pos is None:
                    raise ValueError(f"could not locate pin {ref}.{pin}")
                pin_key = (name, round(float(pin_pos.x), 2), round(float(pin_pos.y), 2))
                if pin_key in labeled_pin_positions:
                    continue
                labeled_pin_positions.add(pin_key)
                label_pos = label_anchor_for_pin(sch, graph, ref, pin, pin_points)
                sch.add_wire_to_pin(label_pos, ref, pin)
                if driver_pin:
                    GLOBAL_OUTPUT_LABELS.append((name, label_pos, "output"))
                else:
                    sch.add_label(name, position=label_pos, size=0.8)
            except Exception as e:  # noqa: BLE001
                raise RuntimeError(
                    f"failed to label net {name} on {ref}.{pin}: {e}"
                ) from e
    return warnings


def demote_single_pin_nets(graph: dict) -> list[str]:
    """Convert one-pin nets into explicit no-connects before KiCad generation."""
    warnings: list[str] = []
    nets_out: list[dict] = []
    connected_multi: set[tuple[str, str]] = set()

    for net in graph.get("nets", []) or []:
        pins = [normalize_pin(item) for item in (net.get("pins") or [])]
        pins = [(ref, pin) for ref, pin in pins if ref and pin]
        if len(pins) >= 2:
            connected_multi.update(pins)

    no_connects = {normalize_pin(p) for p in graph.get("no_connects", []) or []}
    for net in graph.get("nets", []) or []:
        name = str(net.get("name") or "").strip() or "<unnamed>"
        pins = [normalize_pin(p) for p in (net.get("pins") or [])]
        pins = [(ref, pin) for ref, pin in pins if ref and pin]
        if len(pins) >= 2:
            nets_out.append(net)
            continue
        if not pins:
            warnings.append(f"removed empty net {name}")
            continue
        pin = pins[0]
        if pin not in connected_multi and pin not in no_connects:
            no_connects.add(pin)
            warnings.append(f"converted single-pin net {name} on {pin[0]}.{pin[1]} to no-connect")
        else:
            warnings.append(f"removed single-pin net {name} on {pin[0]}.{pin[1]}")

    graph["nets"] = nets_out
    graph["no_connects"] = [f"{ref}.{pin}" for ref, pin in sorted(no_connects)]
    return warnings


def validate_connectivity(components: dict[str, object], graph: dict) -> None:
    connected = {normalize_pin(p) for net in graph.get("nets", []) for p in (net.get("pins") or [])}
    no_connects = {normalize_pin(p) for p in graph.get("no_connects", []) or []}
    missing: list[str] = []
    for ref, comp in components.items():
        for pin in comp.list_pins():
            pin_num = str(pin.get("number") or "")
            pin_type = str(pin.get("type") or "")
            key = (ref, pin_num)
            if key in connected or key in no_connects or pin_type == "no_connect":
                continue
            missing.append(f"{ref}.{pin_num}")
    if missing:
        shown = ", ".join(missing[:20])
        extra = "" if len(missing) <= 20 else f" (+{len(missing) - 20} more)"
        raise ValueError(f"unconnected pins missing from nets/no_connects: {shown}{extra}")


def validate_footprints(graph: dict) -> list[str]:
    warnings: list[str] = []
    for comp in graph.get("components", []):
        fp = str(comp.get("footprint") or "").strip()
        if not fp or ":" not in fp:
            continue
        try:
            resolve_footprint_path(fp)
        except FileNotFoundError:
            warnings.append(f"footprint not found for {comp.get('ref')}: {fp}")
    return warnings


def selected_part_keys() -> set[tuple[str, str, str]]:
    """Return physical parts accepted by upstream deterministic selection."""
    keys: set[tuple[str, str, str]] = set()

    def add_part(part: dict) -> None:
        symbol = str(part.get("symbol_lib_id") or part.get("lib_id") or "").strip()
        footprint = str(part.get("footprint_lib_id") or part.get("footprint") or "").strip()
        lcsc = str(part.get("lcsc") or "").strip()
        if symbol and footprint and lcsc:
            keys.add((symbol, footprint, lcsc))

    compact_path = STATE_DIR / "part_resolution_compact.json"
    if compact_path.exists():
        try:
            compact = json.loads(compact_path.read_text())
            for part in (compact.get("locked_parts") or {}).values():
                if isinstance(part, dict):
                    add_part(part)
        except Exception:
            pass

    generic_path = STATE_DIR / "generic_parts.json"
    if generic_path.exists():
        try:
            generic = json.loads(generic_path.read_text())
            for part in generic.get("parts") or []:
                if isinstance(part, dict):
                    add_part(part)
        except Exception:
            pass
    return keys


def validate_part_provenance(graph: dict) -> list[str]:
    allowed = selected_part_keys()
    if not allowed:
        return []
    issues: list[str] = []
    for comp in graph.get("components", []):
        ref = str(comp.get("ref") or "").strip()
        lib_id = str(comp.get("lib_id") or "").strip()
        footprint = str(comp.get("footprint") or "").strip()
        lcsc = str(comp.get("lcsc") or "").strip()
        if lib_id.startswith("power:"):
            continue
        if not footprint:
            issues.append(f"{ref}: physical component has no selected footprint")
            continue
        key = (lib_id, footprint, lcsc)
        if key not in allowed:
            issues.append(
                f"{ref}: physical component is not from selected locked/generic parts "
                f"({lib_id}, {footprint}, {lcsc or 'no LCSC'})"
            )
    return issues


def write_candidate_resolution_report(report: dict) -> None:
    FOOTPRINT_CANDIDATES_JSON.write_text(json.dumps(report, indent=2))
    lines = [
        "# Footprint Candidates",
        "",
        f"- Status: {report.get('status')}",
        f"- Applied replacements: {len(report.get('applied') or [])}",
        f"- Unresolved footprints: {len(report.get('unresolved') or [])}",
        "",
    ]
    for item in report.get("applied") or []:
        lines.append(f"- {', '.join(item.get('refs') or [])}: `{item.get('from')}` -> `{item.get('to')}`")
    for item in report.get("unresolved") or []:
        lines.append(f"- Unresolved {', '.join(item.get('refs') or [])}: `{item.get('footprint')}`")
    FOOTPRINT_CANDIDATES_MD.write_text("\n".join(lines).rstrip() + "\n")


def resolve_blocking_footprints(graph: dict, pcb_path: Path | None) -> tuple[dict, list[str]]:
    if pcb_path is None:
        return graph, []
    preflight = check_graph_footprints(graph, pcb_path)
    applied: list[dict] = []
    unresolved: list[dict] = []
    warnings: list[str] = []
    for item in preflight.get("results", []):
        if item.get("status") not in {"fail", "error", "missing"}:
            continue
        fp = str(item.get("footprint") or "")
        refs = list(item.get("refs") or [])
        if not fp or not refs:
            continue
        report = candidate_report(pcb_path, fp)
        selected = report.get("selected")
        reason = "same-library same-base footprint variant with exact pad-number set and isolated DRC pass/warning"
        if not selected:
            broad = broad_candidate_report(graph, pcb_path, fp, refs)
            report["broad_candidate_report"] = broad
            selected = broad.get("selected")
            reason = "installed footprint matched selected part/package constraints, required pins, and isolated DRC pass/warning"
        if selected:
            for comp in graph.get("components", []):
                if comp.get("ref") in refs and comp.get("footprint") == fp:
                    comp["footprint"] = selected
            applied.append({
                "refs": refs,
                "from": fp,
                "to": selected,
                "reason": reason,
                "candidate_report": report,
            })
            warnings.append(f"replaced footprint for {', '.join(refs)}: {fp} -> {selected}")
        else:
            unresolved.append({
                "refs": refs,
                "footprint": fp,
                "candidate_report": report,
            })
    if applied or unresolved:
        status = "resolved" if applied and not unresolved else "partial" if applied else "unresolved"
        write_candidate_resolution_report({"status": status, "applied": applied, "unresolved": unresolved})
        (STATE_DIR / "circuit_graph.json").write_text(json.dumps(graph, indent=2) + "\n")
    return graph, warnings


def add_no_connects(sch, graph: dict) -> list[str]:
    warnings: list[str] = []
    for item in graph.get("no_connects", []) or []:
        ref, pin = normalize_pin(item)
        try:
            pos = sch.get_component_pin_position(ref, pin)
            sch.no_connects.add(position=pos)
        except Exception as e:  # noqa: BLE001
            warnings.append(f"could not add no-connect for {ref}.{pin}: {e}")
    return warnings


def component_category(lib_id: str, ref: str) -> str:
    if lib_id == "Device:LED" or "LED" in lib_id:
        return "led"
    if lib_id.startswith("Device:R"):
        return "resistor"
    if lib_id.startswith("Device:C"):
        return "capacitor"
    if lib_id.startswith("Device:L"):
        return "inductor"
    if "D_" in lib_id or lib_id.endswith(":D"):
        return "diode"
    if ref.startswith("J"):
        return "connector"
    if ref.startswith("U"):
        return "ic"
    return "part"


def write_baseline_artifacts(graph: dict, report: dict) -> None:
    user_components = [
        c for c in graph.get("components", [])
        if not str(c.get("lib_id") or "").startswith("power:")
    ]
    groups: dict[tuple[str, str, str, str], dict] = {}
    for comp in user_components:
        lcsc = str(comp.get("lcsc") or "")
        is_pcb_primitive = lcsc.startswith("PCB_PRIMITIVE")
        key = (
            str(comp.get("value") or ""),
            str(comp.get("lib_id") or ""),
            str(comp.get("footprint") or ""),
            lcsc,
        )
        item = groups.setdefault(key, {
            "refdes": [],
            "quantity": 0,
            "value": comp.get("value") or "",
            "category": component_category(str(comp.get("lib_id") or ""), str(comp.get("ref") or "")),
            "package": "",
            "manufacturer": comp.get("manufacturer"),
            "mpn": comp.get("mpn"),
            "lcsc_part": "" if is_pcb_primitive else comp.get("lcsc"),
            "jlc_assembly": {"available": bool(comp.get("lcsc")) and not is_pcb_primitive, "type": comp.get("tier") or "unknown"},
            "kicad_symbol": comp.get("lib_id"),
            "kicad_footprint": comp.get("footprint"),
            "risk": "low",
        })
        item["refdes"].append(comp.get("ref"))
        item["quantity"] += 1
    bom = {"items": list(groups.values())}
    (STATE_DIR / "bom.json").write_text(json.dumps(bom, indent=2))

    nets = [str(n.get("name") or "") for n in graph.get("nets", [])]
    intent = {
        "functional_blocks": [{"name": "schematic", "description": "Generated from circuit_graph.json"}],
        "critical_nets": [
            {"net": n, "type": "power" if n.upper() in {"VBUS", "VOUT", "GND", "12V_OUT"} else "signal", "priority": "high"}
            for n in nets
        ],
        "placement_hints": [],
        "test_points": [n for n in nets if n.upper() in {"VBUS", "VOUT", "GND", "12V_OUT"}],
    }
    if not (STATE_DIR / "schematic_intent.json").exists():
        (STATE_DIR / "schematic_intent.json").write_text(json.dumps(intent, indent=2))

    (REPORTS_DIR / "schematic_report.md").write_text(
        "# Schematic\n\n"
        f"Generated `{report['schematic']}` from `state/circuit_graph.json` using `graph_to_schematic.py`.\n\n"
        f"- Components: {len(user_components)}\n"
        f"- Nets: {len(graph.get('nets', []))}\n"
        f"- Generator warnings: {len(report.get('warnings', []))}\n"
    )
    (REPORTS_DIR / "part_selection_report.md").write_text(
        "# Part Selection\n\n"
        + "\n".join(
            f"- {', '.join(item['refdes'])}: {item['value']} "
            f"({item['kicad_symbol']}, {item.get('lcsc_part') or 'no LCSC'})"
            for item in bom["items"]
        )
        + "\n"
    )

    status = {
        "agent": "Schematic + BOM Agent",
        "status": "pass_with_warnings" if report.get("warnings") else "pass",
        "outputs": [
            f"project/{report['schematic']}",
            "state/circuit_graph.json",
            "state/layout_intent_draft.json",
            "state/layout_intent.json",
            "state/layout_intent_status.json",
            "state/schematic_generation.json",
            "state/bom.json",
            "state/schematic_intent.json",
            "reports/layout_intent_report.md",
            "reports/schematic_report.md",
            "reports/part_selection_report.md",
        ],
        "blocking_issues": [],
        "warnings": report.get("warnings", []),
        "next_recommended_agent": "layout",
    }
    (STATE_DIR / "schematic_bom_status.json").write_text(json.dumps(status, indent=2))


def fail_schematic_status(reason: str, blocking: list[str], warnings: list[str] | None = None) -> None:
    status_path = STATE_DIR / "schematic_bom_status.json"
    if status_path.exists():
        status = json.loads(status_path.read_text())
    else:
        status = {
            "agent": "Schematic + BOM Agent",
            "outputs": ["state/circuit_graph.json"],
            "warnings": [],
        }
    outputs = list(status.get("outputs") or [])
    for item in ("state/layout_intent_status.json", "reports/layout_intent_report.md"):
        if item not in outputs:
            outputs.append(item)
    status["outputs"] = outputs
    status["status"] = "fail"
    status["blocking_issues"] = list(status.get("blocking_issues") or []) + [reason] + blocking
    status["warnings"] = list(status.get("warnings") or []) + list(warnings or [])
    status["next_recommended_agent"] = "schematic_bom"
    status_path.write_text(json.dumps(status, indent=2))


def apply_footprint_preflight_to_status(graph: dict, pcb_path: Path | None) -> tuple[list[str], list[str]]:
    if pcb_path is None:
        warnings = ["footprint preflight skipped: no .kicad_pcb found in /workspace/project"]
        status_path = STATE_DIR / "schematic_bom_status.json"
        if status_path.exists():
            status = json.loads(status_path.read_text())
            status["status"] = "pass_with_warnings" if status.get("status") == "pass" else status.get("status", "pass_with_warnings")
            status["warnings"] = list(status.get("warnings") or []) + warnings
            status_path.write_text(json.dumps(status, indent=2))
        return [], warnings

    preflight = check_graph_footprints(graph, pcb_path)
    write_footprint_policy_reports(preflight, STATE_DIR, REPORTS_DIR)
    blocking = footprint_blocking_issues(preflight)
    warnings = footprint_warning_messages(preflight)
    status_path = STATE_DIR / "schematic_bom_status.json"
    if status_path.exists():
        status = json.loads(status_path.read_text())
        outputs = list(status.get("outputs") or [])
        for item in ("state/footprint_preflight.json", "reports/footprint_preflight.md"):
            if item not in outputs:
                outputs.append(item)
        if FOOTPRINT_CANDIDATES_JSON.exists() and "state/footprint_candidates.json" not in outputs:
            outputs.append("state/footprint_candidates.json")
        if FOOTPRINT_CANDIDATES_MD.exists() and "reports/footprint_candidates.md" not in outputs:
            outputs.append("reports/footprint_candidates.md")
        status["outputs"] = outputs
        status["warnings"] = list(status.get("warnings") or []) + warnings
        if blocking:
            status["status"] = "fail"
            status["blocking_issues"] = list(status.get("blocking_issues") or []) + blocking
            status["next_recommended_agent"] = "schematic_bom"
        elif warnings and status.get("status") == "pass":
            status["status"] = "pass_with_warnings"
        status_path.write_text(json.dumps(status, indent=2))
    return blocking, warnings


def main() -> int:
    if any(arg in ("-h", "--help") for arg in sys.argv[1:]):
        print(
            "Usage: graph_to_schematic.py\n"
            "Reads /workspace/run/state/circuit_graph.json and writes the "
            "manifest target under /workspace/project.\n"
            "Required graph keys: components[], nets[]. Optional: schematic, paper, no_connects[]."
        )
        return 0

    try:
        configure_project_symbol_search_path()
        import kicad_sch_api as ksa
    except Exception as e:  # noqa: BLE001
        print(json.dumps({"status": "failed", "error": f"kicad-sch-api unavailable: {e}"}))
        return 2

    graph_path = STATE_DIR / "circuit_graph.json"
    graph = load_graph(graph_path)
    provenance_issues = validate_part_provenance(graph)
    if provenance_issues:
        reason = "circuit_graph.json failed selected-part provenance validation"
        fail_schematic_status(reason, provenance_issues)
        report = {
            "status": "blocked_by_part_provenance",
            "blocking_issues": [reason] + provenance_issues,
            "warnings": [],
        }
        (STATE_DIR / "schematic_generation.json").write_text(json.dumps(report, indent=2))
        print(json.dumps(report))
        return 1
    out = target_schematic(graph)
    graph, footprint_resolution_warnings = resolve_blocking_footprints(graph, target_pcb())
    name = out.stem
    warnings = footprint_resolution_warnings
    warnings.extend(assign_readable_positions(graph))
    warnings.extend(ensure_project_symbol_libraries(graph))
    warnings.extend(prune_redundant_power_flags(graph))
    warnings.extend(add_missing_power_flags(graph))
    warnings.extend(demote_single_pin_nets(graph))
    graph_path.write_text(json.dumps(graph, indent=2) + "\n")
    warnings.extend(validate_footprints(graph))
    sch = ksa.create_schematic(name)
    sch.set_paper_size(str(graph.get("paper") or "A4"))
    components = add_components(sch, graph)
    validate_connectivity(components, graph)
    warnings.extend(wire_nets(sch, graph, set(components)))
    warnings.extend(add_no_connects(sch, graph))
    sch.save(str(out))
    inject_global_output_labels(out)

    summary = sch.get_validation_summary()
    report = {
        "status": "generated",
        "schematic": out.name,
        "warnings": warnings,
        "validation": summary,
    }
    (STATE_DIR / "schematic_generation.json").write_text(json.dumps(report, indent=2))
    write_baseline_artifacts(graph, report)
    try:
        validate_layout_intent_files()
    except LayoutIntentError as exc:
        reason = "layout_intent_draft.json failed deterministic validation"
        fail_schematic_status(reason, exc.errors, exc.warnings)
        report["status"] = "blocked_by_layout_intent"
        report["blocking_issues"] = [reason] + exc.errors
        report["warnings"].extend(exc.warnings)
        (STATE_DIR / "schematic_generation.json").write_text(json.dumps(report, indent=2))
        print(json.dumps(report))
        return 1
    blocking, fp_warnings = apply_footprint_preflight_to_status(graph, target_pcb())
    if fp_warnings:
        report["warnings"].extend(fp_warnings)
        (STATE_DIR / "schematic_generation.json").write_text(json.dumps(report, indent=2))
    if blocking:
        report["status"] = "blocked_by_footprint_preflight"
        report["blocking_issues"] = blocking
        (STATE_DIR / "schematic_generation.json").write_text(json.dumps(report, indent=2))
        print(json.dumps(report))
        return 1
    print(json.dumps(report))
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except Exception as e:  # noqa: BLE001
        report = {"status": "failed", "error": str(e)}
        try:
            fail_schematic_status("graph_to_schematic.py failed", [str(e)])
            (STATE_DIR / "schematic_generation.json").write_text(json.dumps(report, indent=2))
        except Exception:
            pass
        print(json.dumps(report))
        raise SystemExit(1)
