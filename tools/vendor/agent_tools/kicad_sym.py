#!/usr/bin/env python3
"""
Look up KiCad symbol pin information from installed and project-local libraries.

Usage:
  kicad_sym.py pins <lib_id>          # e.g. Device:R or Connector:USB_C_Receptacle_USB2.0_16P
  kicad_sym.py find <pattern>         # case-insensitive substring match across all symbols
  kicad_sym.py footprint <lib_id>     # default footprint, description, datasheet of a symbol

Output is JSON.

Symbol lookup pulls from project-local EasyEDA libraries first, then from
/usr/share/kicad/symbols/<lib>.kicad_sym (kicad-symbols package, present in
this container). Use this in place of grepping .kicad_sym files yourself.
"""

import json
import functools
import os
import re
import sys
from pathlib import Path

import sexpdata


SYM_DIR = Path("/usr/share/kicad/symbols")
PROJECT_DIR = Path("/workspace/project")


@functools.lru_cache(maxsize=256)
def _load_lib(lib_name: str):
    f = _library_file(lib_name)
    if f is None:
        return None
    return sexpdata.loads(f.read_text())


def _env_symbol_dirs() -> list[Path]:
    dirs: list[Path] = []
    for key in ("KICAD_SYMBOL_DIR", "KICAD9_SYMBOL_DIR", "KICAD8_SYMBOL_DIR", "KICAD7_SYMBOL_DIR"):
        raw = os.environ.get(key, "")
        for part in raw.split(os.pathsep):
            if part.strip():
                dirs.append(Path(part).expanduser())
    return dirs


def _library_search_dirs() -> list[Path]:
    dirs = [
        *_env_symbol_dirs(),
        PROJECT_DIR / "easyeda_libs",
        PROJECT_DIR,
        SYM_DIR,
    ]
    seen: set[Path] = set()
    out: list[Path] = []
    for directory in dirs:
        if directory in seen:
            continue
        seen.add(directory)
        out.append(directory)
    return out


def _library_file(lib_name: str) -> Path | None:
    for directory in _library_search_dirs():
        candidate = directory / f"{lib_name}.kicad_sym"
        if candidate.exists():
            return candidate
    return None


def _str(x):
    if isinstance(x, sexpdata.Symbol):
        return x.value()
    return str(x)


def _walk(node, name):
    """Yield child s-expressions whose head is `name`."""
    if not isinstance(node, list) or not node:
        return
    for child in node[1:]:
        if isinstance(child, list) and child and _str(child[0]) == name:
            yield child


def _find_symbol(lib_root, sym_name: str):
    for s in _walk(lib_root, "symbol"):
        if len(s) > 1 and _str(s[1]) == sym_name:
            return s
    return None


def _collect_pins(symbol_node, parent_name=None):
    """Return all pins in this symbol or its sub-units."""
    pins = []
    for pin in _walk(symbol_node, "pin"):
        electrical = _str(pin[1]) if len(pin) > 1 else ""
        # pin (number "X") (name "Y")
        number = name = ""
        for sub in pin[1:]:
            if isinstance(sub, list) and sub:
                head = _str(sub[0])
                if head == "number" and len(sub) > 1:
                    number = _str(sub[1])
                elif head == "name" and len(sub) > 1:
                    name = _str(sub[1])
        pins.append({"number": number, "name": name, "electrical": electrical})
    # sub-units (e.g. Connector:USB_C_Receptacle_USB2.0_16P_0_1, _1_1) live as nested symbols
    for sub in _walk(symbol_node, "symbol"):
        pins.extend(_collect_pins(sub))
    # de-dup by (number, name)
    seen = set()
    uniq = []
    for p in pins:
        k = (p["number"], p["name"])
        if k in seen:
            continue
        seen.add(k)
        uniq.append(p)
    # sort: numeric pins first (by int), then alphanumerics (A1, A2, B1...)
    def sort_key(p):
        n = p["number"]
        m = re.match(r"^(\d+)$", n)
        if m:
            return (0, int(m.group(1)), "")
        m = re.match(r"^([A-Za-z]+)(\d+)$", n)
        if m:
            return (1, int(m.group(2)), m.group(1))
        return (2, 0, n)
    uniq.sort(key=sort_key)
    return uniq


def _properties(symbol_node):
    out = {}
    for p in _walk(symbol_node, "property"):
        if len(p) >= 3:
            out[_str(p[1])] = _str(p[2])
    return out


def _extends(symbol_node):
    for child in symbol_node[1:]:
        if isinstance(child, list) and child and _str(child[0]) == "extends" and len(child) > 1:
            return _str(child[1])
    return None


def _inherited_symbols(lib_root, symbol_node, seen=None):
    """Yield base symbols named by KiCad `(extends "...")`, nearest first."""
    if seen is None:
        seen = set()
    base_name = _extends(symbol_node)
    if not base_name or base_name in seen:
        return
    seen.add(base_name)
    base = _find_symbol(lib_root, base_name)
    if base is None:
        return
    yield base
    yield from _inherited_symbols(lib_root, base, seen)


def cmd_pins(lib_id: str):
    """Return pinout for a symbol. Supports standard lib_id (Library:Name)
    and file paths (/path/to/file.kicad_sym:SymbolName or just file.kicad_sym)."""
    # Check if this is a file path to a .kicad_sym file
    if ".kicad_sym" in lib_id or lib_id.startswith("/"):
        if ":" in lib_id:
            file_path, sym_name = lib_id.rsplit(":", 1)
        else:
            file_path = lib_id
            sym_name = ""
        lib_path = Path(file_path)
        if not lib_path.exists():
            return {"error": f"file not found: {lib_path}", "tried": str(lib_path)}
        try:
            lib = sexpdata.loads(lib_path.read_text())
        except Exception as e:
            return {"error": f"failed to parse {lib_path}: {e}"}
        # If no symbol name given, list all symbols in the file
        if not sym_name:
            symbols = []
            for s in _walk(lib, "symbol"):
                if len(s) > 1:
                    symbols.append(_str(s[1]))
            return {"file": str(lib_path), "symbols": symbols, "count": len(symbols)}
        sym = _find_symbol(lib, sym_name)
        if sym is None:
            suggestions = []
            for s in _walk(lib, "symbol"):
                if len(s) > 1:
                    suggestions.append(_str(s[1]))
            return {"error": f"symbol not found in file: {sym_name}", "available_symbols": suggestions[:20]}
        pins = _collect_pins(sym)
        props = _properties(sym)
        return {
            "lib_id": lib_id,
            "file": str(lib_path),
            "description": props.get("Description", ""),
            "datasheet": props.get("Datasheet", ""),
            "default_footprint": props.get("Footprint", ""),
            "pin_count": len(pins),
            "pins": pins,
        }

    if ":" not in lib_id:
        return {"error": f"lib_id must be 'Library:Name' or '/path/to/file.kicad_sym:Name', got {lib_id!r}"}
    lib_name, sym_name = lib_id.split(":", 1)
    lib = _load_lib(lib_name)
    if lib is None:
        tried = [str(d / f"{lib_name}.kicad_sym") for d in _library_search_dirs()]
        return {"error": f"library not found: {lib_name}", "tried": tried}
    sym = _find_symbol(lib, sym_name)
    if sym is None:
        # try suggesting alternatives
        suggestions = []
        needle = sym_name.lower()
        for s in _walk(lib, "symbol"):
            if len(s) > 1:
                n = _str(s[1])
                if needle in n.lower():
                    suggestions.append(f"{lib_name}:{n}")
        return {"error": f"symbol not found: {lib_id}", "suggestions": suggestions[:10]}
    pins = _collect_pins(sym)
    props = {}
    for base in reversed(list(_inherited_symbols(lib, sym))):
        if not pins:
            pins = _collect_pins(base)
        props.update(_properties(base))
    props.update(_properties(sym))
    return {
        "lib_id": lib_id,
        "description": props.get("Description", ""),
        "datasheet": props.get("Datasheet", ""),
        "default_footprint": props.get("Footprint", ""),
        "pin_count": len(pins),
        "pins": pins,
    }


def cmd_footprint(lib_id: str):
    """Return just the symbol's metadata (default footprint, description, etc)."""
    info = cmd_pins(lib_id)
    if "error" in info:
        return info
    return {k: info[k] for k in ("lib_id", "description", "datasheet", "default_footprint")}


def cmd_find(pattern: str):
    needle = pattern.lower()
    hits = []
    for f in sorted(SYM_DIR.glob("*.kicad_sym")):
        try:
            text = f.read_text(errors="ignore")
        except Exception:
            continue
        lib_name = f.stem
        if needle not in text.lower():
            continue
        for match in re.finditer(r'\(\s*symbol\s+"([^"]+)"', text):
            n = match.group(1)
            if needle not in n.lower():
                continue
            hits.append({
                "lib_id": f"{lib_name}:{n}",
                "description": "",
            })
            if len(hits) >= 30:
                return hits
    return hits


def main():
    args = sys.argv[1:]
    if not args:
        print(__doc__.strip())
        return 1
    cmd, rest = args[0], args[1:]
    if cmd == "pins" and rest:
        print(json.dumps(cmd_pins(rest[0]), indent=2))
    elif cmd == "footprint" and rest:
        print(json.dumps(cmd_footprint(rest[0]), indent=2))
    elif cmd == "find" and rest:
        print(json.dumps(cmd_find(rest[0]), indent=2))
    else:
        print(__doc__.strip())
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
