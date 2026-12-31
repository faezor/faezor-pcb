#!/usr/bin/env python3
"""Validate greenfield layout intent against circuit_graph.json.

Agents propose functional clusters in layout_intent_draft.json. This tool turns
that proposal into the deterministic layout_intent.json consumed by
layout_to_pcb.py. It does not infer missing clusters for greenfield boards:
invalid or missing intent is a schematic/BOM-stage error that the agent must fix.
"""

from __future__ import annotations

import argparse
import json
import re
from collections import defaultdict
from pathlib import Path
from typing import Any

RUN_DIR = Path("/workspace/run")
STATE_DIR = RUN_DIR / "state"
REPORTS_DIR = RUN_DIR / "reports"

DEFAULT_GRAPH = STATE_DIR / "circuit_graph.json"
DEFAULT_DRAFT = STATE_DIR / "layout_intent_draft.json"
DEFAULT_OUT = STATE_DIR / "layout_intent.json"
DEFAULT_STATUS = STATE_DIR / "layout_intent_status.json"
DEFAULT_REPORT = REPORTS_DIR / "layout_intent_report.md"

GROUND_NET_RE = re.compile(r"(^|[/_.-])(gnd|vss|pgnd|agnd)([/_.-]|$)", re.IGNORECASE)
POWER_NET_RE = re.compile(
    r"(^|[/_.-])(vbus|vin|vout|vbat|bat|vcc|vdd|pwr|\+?\d+(\.\d+)?v\w*|sw|fb)([/_.-]|$)",
    re.IGNORECASE,
)
CONNECTOR_REF_RE = re.compile(r"^(J|P|X|CN|CONN)\d+", re.IGNORECASE)
ACTIVE_REF_RE = re.compile(r"^(U|IC|Q|M|MOD)\d+", re.IGNORECASE)
PASSIVE_REF_RE = re.compile(r"^(R|C|L|D|FB|F|TVS|NTC|PTC|RV)\d+", re.IGNORECASE)
CONTROL_REF_RE = re.compile(r"^(SW|S|JP|JMP)\d+", re.IGNORECASE)

ALLOWED_CLUSTER_TYPES = {
    "power_stage",
    "regulator",
    "connector_support",
    "input",
    "output",
    "interface",
    "local_support",
    "passive_network",
    "mechanical",
    "functional_block",
}
ALLOWED_EDGE_PREFERENCES = {"left", "right", "top", "bottom", "none", "center"}


class LayoutIntentError(ValueError):
    def __init__(self, errors: list[str], warnings: list[str] | None = None):
        super().__init__("; ".join(errors))
        self.errors = errors
        self.warnings = warnings or []


def load_json(path: Path) -> dict[str, Any]:
    if not path.exists():
        raise LayoutIntentError([f"missing required file: {path}"])
    try:
        data = json.loads(path.read_text())
    except Exception as exc:  # noqa: BLE001
        raise LayoutIntentError([f"{path} is not valid JSON: {exc}"]) from exc
    if not isinstance(data, dict):
        raise LayoutIntentError([f"{path} must contain a JSON object"])
    return data


def normalize_pin(pin: Any) -> tuple[str, str]:
    if isinstance(pin, str) and "." in pin:
        ref, num = pin.split(".", 1)
        return ref.strip(), num.strip()
    if isinstance(pin, list) and len(pin) == 2:
        return str(pin[0]).strip(), str(pin[1]).strip()
    if isinstance(pin, dict):
        return str(pin.get("ref") or "").strip(), str(pin.get("pin") or "").strip()
    return "", ""


def physical_components(graph: dict[str, Any]) -> dict[str, dict[str, Any]]:
    out: dict[str, dict[str, Any]] = {}
    for comp in graph.get("components") or []:
        ref = str(comp.get("ref") or "").strip()
        lib_id = str(comp.get("lib_id") or "")
        footprint = str(comp.get("footprint") or "").strip()
        if ref and footprint and not lib_id.startswith("power:"):
            out[ref] = comp
    return out


def graph_nets(graph: dict[str, Any]) -> tuple[dict[str, set[str]], dict[str, set[str]]]:
    by_net: dict[str, set[str]] = defaultdict(set)
    by_ref: dict[str, set[str]] = defaultdict(set)
    for net in graph.get("nets") or []:
        name = str(net.get("name") or "").strip()
        if not name:
            continue
        for pin in net.get("pins") or []:
            ref, _num = normalize_pin(pin)
            if ref:
                by_net[name].add(ref)
                by_ref[ref].add(name)
    return dict(by_net), dict(by_ref)


def component_role(ref: str, comp: dict[str, Any]) -> str:
    text = " ".join(str(comp.get(k) or "") for k in ("lib_id", "footprint", "value"))
    if CONNECTOR_REF_RE.match(ref) or "Connector" in text or "TerminalBlock" in text:
        return "connector"
    if CONTROL_REF_RE.match(ref) or re.search(r"\b(switch|button|jumper|dip|selector|potentiometer)\b", text, re.IGNORECASE):
        return "control"
    if PASSIVE_REF_RE.match(ref):
        return "passive"
    if ACTIVE_REF_RE.match(ref):
        return "active"
    return "part"


def net_kind(name: str, degree: int) -> str:
    if GROUND_NET_RE.search(name):
        return "plane"
    if degree >= 8:
        return "global"
    if POWER_NET_RE.search(name) or degree >= 5:
        return "board_level"
    return "local"


def refs_connected_without_ground(member_refs: list[str], by_net: dict[str, set[str]]) -> tuple[bool, list[str]]:
    member_set = set(member_refs)
    meaningful_nets = [
        name
        for name, refs in by_net.items()
        if len(refs & member_set) >= 2 and not GROUND_NET_RE.search(name)
    ]
    if len(member_set) <= 1:
        return True, meaningful_nets
    graph: dict[str, set[str]] = {ref: set() for ref in member_refs}
    for name in meaningful_nets:
        refs = sorted(by_net[name] & member_set)
        for ref in refs:
            graph[ref].update(other for other in refs if other != ref)
    seen = set()
    stack = [member_refs[0]]
    while stack:
        ref = stack.pop()
        if ref in seen:
            continue
        seen.add(ref)
        stack.extend(sorted(graph.get(ref, set()) - seen))
    return seen == member_set, meaningful_nets


def members_touch_critical_nets(
    member_refs: list[str],
    critical_nets: list[str],
    by_net: dict[str, set[str]],
) -> tuple[bool, list[str]]:
    missing: list[str] = []
    for ref in member_refs:
        if not any(ref in by_net.get(net, set()) for net in critical_nets):
            missing.append(ref)
    return not missing, missing


def normalize_cluster(
    raw: dict[str, Any],
    index: int,
    components: dict[str, dict[str, Any]],
    by_net: dict[str, set[str]],
    net_names: set[str],
) -> tuple[dict[str, Any] | None, list[str], list[str]]:
    errors: list[str] = []
    warnings: list[str] = []
    if not isinstance(raw, dict):
        return None, [f"clusters[{index}] must be an object"], []

    cluster_id = str(raw.get("id") or f"cluster_{index + 1}").strip()
    cluster_type = str(raw.get("type") or "").strip()
    if cluster_type not in ALLOWED_CLUSTER_TYPES:
        errors.append(
            f"{cluster_id}: type must be one of {sorted(ALLOWED_CLUSTER_TYPES)}, got {cluster_type!r}"
        )

    anchor = str(raw.get("anchor") or raw.get("anchor_ref") or "").strip()
    members = [str(ref).strip() for ref in raw.get("members", raw.get("member_refs", [])) or [] if str(ref).strip()]
    if not anchor:
        errors.append(f"{cluster_id}: missing anchor")
    elif anchor not in components:
        errors.append(f"{cluster_id}: anchor {anchor!r} is not a physical component in circuit_graph.json")
    elif anchor not in members:
        members = [anchor] + members
        warnings.append(f"{cluster_id}: added anchor {anchor} to members")

    seen_members: list[str] = []
    for ref in members:
        if ref in seen_members:
            continue
        seen_members.append(ref)
        if ref not in components:
            errors.append(f"{cluster_id}: member {ref!r} is not a physical component in circuit_graph.json")
    members = seen_members
    if len(members) < 1:
        errors.append(f"{cluster_id}: members must not be empty")

    critical_nets = [str(n).strip() for n in raw.get("critical_nets", []) or [] if str(n).strip()]
    for net in critical_nets:
        if net not in net_names:
            errors.append(f"{cluster_id}: critical net {net!r} is not in circuit_graph.json")

    roles = {ref: component_role(ref, components[ref]) for ref in members if ref in components}
    anchor_role = component_role(anchor, components[anchor]) if anchor in components else ""
    access_like_cluster = False
    if critical_nets:
        has_non_ground_critical = any(not GROUND_NET_RE.search(net) for net in critical_nets)
        all_members_touch_critical, _missing_access_refs = members_touch_critical_nets(members, critical_nets, by_net)
        role_values = set(roles.values())
        access_like_cluster = (
            has_non_ground_critical
            and all_members_touch_critical
            and (
                cluster_type in {"input", "output", "interface", "mechanical"}
                or (
                    cluster_type == "local_support"
                    and anchor_role == "connector"
                    and role_values <= {"connector", "control", "passive", "part"}
                )
            )
        )

    if members and not errors:
        connected, meaningful_nets = refs_connected_without_ground(members, by_net)
        if len(members) > 1 and not connected:
            if access_like_cluster:
                warnings.append(
                    f"{cluster_id}: members are not mutually connected; accepted as an external access group "
                    "because every member touches a declared critical net"
                )
            else:
                errors.append(f"{cluster_id}: members must be connected by at least one non-ground net, not only GND")
        if critical_nets:
            missing_from_cluster = [
                net for net in critical_nets
                if len(by_net.get(net, set()) & set(members)) == 0
            ]
            if missing_from_cluster:
                if access_like_cluster:
                    warnings.append(
                        f"{cluster_id}: removed critical nets not present in cluster members: {missing_from_cluster}"
                    )
                    critical_nets = [net for net in critical_nets if net not in set(missing_from_cluster)]
                else:
                    errors.append(f"{cluster_id}: critical nets not present in cluster members: {missing_from_cluster}")
            if access_like_cluster:
                all_members_touch_critical, missing_access_refs = members_touch_critical_nets(members, critical_nets, by_net)
                if not all_members_touch_critical:
                    errors.append(
                        f"{cluster_id}: external access members not present on declared critical nets: {missing_access_refs}"
                    )
        elif meaningful_nets:
            critical_nets = meaningful_nets[:8]

    if anchor in components:
        if cluster_type in {"connector_support", "output"} and anchor_role != "connector":
            errors.append(f"{cluster_id}: {cluster_type} anchor {anchor} must be connector-like")
        if cluster_type == "input" and anchor_role not in {"connector", "control"}:
            errors.append(f"{cluster_id}: input anchor {anchor} must be connector-like or user-control-like")
        if cluster_type == "interface" and anchor_role not in {"connector", "control", "active"}:
            errors.append(f"{cluster_id}: interface anchor {anchor} must be connector-like, user-control-like, or active-controller-like")
        if cluster_type in {"power_stage", "regulator"} and anchor_role not in {"active", "part"}:
            errors.append(f"{cluster_id}: {cluster_type} anchor {anchor} must be active/controller-like")
        if cluster_type == "local_support" and anchor_role not in {"active", "part"} and not access_like_cluster:
            errors.append(f"{cluster_id}: local_support anchor {anchor} must be active/controller-like")
        if cluster_type == "local_support" and access_like_cluster:
            warnings.append(
                f"{cluster_id}: connector-like local_support accepted as external access; prefer type 'output' or 'interface'"
            )

    if cluster_type == "power_stage":
        passive_count = sum(1 for role in roles.values() if role == "passive")
        if roles.get(anchor) != "active" or passive_count < 2:
            errors.append(f"{cluster_id}: power_stage needs an active anchor and at least two passive/support members")

    edge = str(raw.get("edge_preference") or raw.get("edge") or "none").strip().lower()
    if edge not in ALLOWED_EDGE_PREFERENCES:
        errors.append(f"{cluster_id}: edge_preference must be one of {sorted(ALLOWED_EDGE_PREFERENCES)}")
    if cluster_type in {"connector_support", "input", "output", "interface"} and anchor_role in {"connector", "control"} and edge not in {"left", "right", "top", "bottom"}:
        errors.append(f"{cluster_id}: external access anchor {anchor} must declare edge_preference left/right/top/bottom")

    placement_goal = str(raw.get("placement_goal") or raw.get("goal") or "compact").strip()
    if placement_goal not in {"compact", "edge", "separated", "centered", "short_critical_nets"}:
        warnings.append(f"{cluster_id}: unknown placement_goal {placement_goal!r}; layout will treat it as compact")
        placement_goal = "compact"

    normalized = {
        "id": cluster_id,
        "type": cluster_type,
        "anchor": anchor,
        "members": members,
        "critical_nets": critical_nets,
        "placement_goal": placement_goal,
        "edge_preference": edge,
        "roles": roles,
        "notes": raw.get("notes", []),
    }
    if raw.get("rotation") is not None:
        try:
            normalized["rotation"] = float(raw["rotation"])
        except Exception:
            errors.append(f"{cluster_id}: rotation must be numeric when provided")
    return normalized, errors, warnings


def validate_layout_intent(graph: dict[str, Any], draft: dict[str, Any]) -> tuple[dict[str, Any], list[str]]:
    errors: list[str] = []
    warnings: list[str] = []
    components = physical_components(graph)
    by_net, by_ref = graph_nets(graph)
    net_names = set(by_net)

    clusters_raw = draft.get("clusters")
    if not isinstance(clusters_raw, list) or not clusters_raw:
        raise LayoutIntentError(["layout_intent_draft.json requires a non-empty clusters[] array"])

    clusters: list[dict[str, Any]] = []
    seen_ids: set[str] = set()
    owned: dict[str, str] = {}
    for i, raw in enumerate(clusters_raw):
        cluster, cluster_errors, cluster_warnings = normalize_cluster(raw, i, components, by_net, net_names)
        errors.extend(cluster_errors)
        warnings.extend(cluster_warnings)
        if not cluster:
            continue
        if cluster["id"] in seen_ids:
            errors.append(f"duplicate cluster id: {cluster['id']}")
        seen_ids.add(cluster["id"])
        for ref in cluster["members"]:
            owner = owned.get(ref)
            if owner and owner != cluster["id"]:
                errors.append(f"{ref} is assigned to both {owner} and {cluster['id']}; split shared nets instead of duplicating parts")
            owned[ref] = cluster["id"]
        clusters.append(cluster)

    missing = sorted(set(components) - set(owned))
    if missing:
        errors.append(
            "all physical components must appear in exactly one cluster; missing: "
            + ", ".join(missing[:30])
            + ("" if len(missing) <= 30 else f" (+{len(missing) - 30} more)")
        )

    raw_net_classes = draft.get("net_classes") or []
    explicit_net_classes: dict[str, dict[str, Any]] = {}
    if raw_net_classes and not isinstance(raw_net_classes, list):
        errors.append("net_classes must be an array when provided")
    for i, raw in enumerate(raw_net_classes if isinstance(raw_net_classes, list) else []):
        if not isinstance(raw, dict):
            errors.append(f"net_classes[{i}] must be an object")
            continue
        name = str(raw.get("net") or raw.get("name") or "").strip()
        if not name:
            errors.append(f"net_classes[{i}] missing net")
            continue
        if name not in net_names:
            errors.append(f"net_classes[{i}] references unknown net {name!r}")
            continue
        explicit_net_classes[name] = dict(raw)

    net_classes: list[dict[str, Any]] = []
    for name in sorted(net_names):
        refs = by_net[name]
        explicit = explicit_net_classes.get(name, {})
        kind = str(explicit.get("type") or explicit.get("kind") or net_kind(name, len(refs))).strip()
        if kind not in {"plane", "global", "board_level", "local", "power", "signal"}:
            warnings.append(f"net {name}: unknown class {kind!r}; using board_level")
            kind = "board_level"
        net_classes.append({
            "net": name,
            "type": kind,
            "priority": explicit.get("priority", "high" if kind in {"plane", "power", "board_level"} else "normal"),
            "trace_width_mm": explicit.get("trace_width_mm"),
            "connected_refs": sorted(refs),
        })

    if errors:
        raise LayoutIntentError(errors, warnings)

    return {
        "version": 1,
        "source": "layout_intent_draft.json",
        "clusters": clusters,
        "net_classes": net_classes,
        "component_roles": {ref: component_role(ref, comp) for ref, comp in sorted(components.items())},
        "warnings": warnings,
    }, warnings


def write_artifacts(
    intent: dict[str, Any] | None,
    errors: list[str],
    warnings: list[str],
    out_path: Path,
    report_path: Path,
    status_path: Path,
) -> None:
    out_path.parent.mkdir(parents=True, exist_ok=True)
    report_path.parent.mkdir(parents=True, exist_ok=True)
    status_path.parent.mkdir(parents=True, exist_ok=True)
    if intent is not None:
        out_path.write_text(json.dumps(intent, indent=2) + "\n")
    def output_name(path: Path) -> str:
        try:
            return str(path.relative_to(RUN_DIR))
        except ValueError:
            return str(path)

    status = {
        "agent": "Layout Intent Validator",
        "status": "fail" if errors else "pass_with_warnings" if warnings else "pass",
        "outputs": [
            output_name(out_path) if out_path.exists() else None,
            output_name(report_path),
            output_name(status_path),
        ],
        "blocking_issues": errors,
        "warnings": warnings,
        "next_recommended_agent": "schematic_bom" if errors else "layout",
    }
    status["outputs"] = [item for item in status["outputs"] if item]
    status_path.write_text(json.dumps(status, indent=2) + "\n")

    lines = ["# Layout Intent", ""]
    lines.append(f"- Status: {status['status']}")
    if intent is not None:
        lines.append(f"- Clusters: {len(intent.get('clusters') or [])}")
        lines.append(f"- Net classes: {len(intent.get('net_classes') or [])}")
    if errors:
        lines.extend(["", "## Blocking Issues", ""])
        lines.extend(f"- {e}" for e in errors)
    if warnings:
        lines.extend(["", "## Warnings", ""])
        lines.extend(f"- {w}" for w in warnings)
    if intent is not None:
        lines.extend(["", "## Clusters", ""])
        for cluster in intent.get("clusters") or []:
            lines.append(
                f"- `{cluster['id']}` ({cluster['type']}): anchor `{cluster['anchor']}`, "
                f"members {', '.join(cluster['members'])}"
            )
    report_path.write_text("\n".join(lines).rstrip() + "\n")


def validate_layout_intent_files(
    graph_path: Path = DEFAULT_GRAPH,
    draft_path: Path = DEFAULT_DRAFT,
    out_path: Path = DEFAULT_OUT,
    report_path: Path = DEFAULT_REPORT,
    status_path: Path = DEFAULT_STATUS,
) -> dict[str, Any]:
    try:
        graph = load_json(graph_path)
        draft = load_json(draft_path)
        intent, warnings = validate_layout_intent(graph, draft)
        write_artifacts(intent, [], warnings, out_path, report_path, status_path)
        return intent
    except LayoutIntentError as exc:
        write_artifacts(None, exc.errors, exc.warnings, out_path, report_path, status_path)
        raise


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--graph", type=Path, default=DEFAULT_GRAPH)
    parser.add_argument("--draft", type=Path, default=DEFAULT_DRAFT)
    parser.add_argument("--out", type=Path, default=DEFAULT_OUT)
    parser.add_argument("--report", type=Path, default=DEFAULT_REPORT)
    parser.add_argument("--status", type=Path, default=DEFAULT_STATUS)
    args = parser.parse_args()

    try:
        intent = validate_layout_intent_files(args.graph, args.draft, args.out, args.report, args.status)
        print(json.dumps({"status": "pass", "clusters": len(intent.get("clusters") or [])}))
        return 0
    except LayoutIntentError as exc:
        print(json.dumps({"status": "fail", "blocking_issues": exc.errors, "warnings": exc.warnings}))
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
