#!/usr/bin/env python3
"""The board's pins as the firmware sees them: firmware/board/pins.json and firmware/board/pins.h, the input of the
Firmware product (faezor.ai's firmware agent and expert editor). Generated from the netlist, never written by hand:
the site regenerates them whenever the board changes, and firmware written for other pins is out of date.

  pinmap.py boards/<b> [--cov <simcoverage.json>] [--out <dir>]   -> <board>/firmware/board/pins.{json,h} (PINMAP_OK)
  pinmap.py boards/<b> --print                                      the JSON on stdout, nothing written

Inputs: run/state/circuit_graph.json (the netlist), run/out/parts3d.json (pin names, part kinds), the simulator's
coverage (the MCU, and what each LED / button / UART is - the site's own analysis, `simrun coverage`; without it the
MCU is the part with the most port-like pins). Generic: pin names are read as P<port letter><n> (PA5), P<port>.<n>
(P0.13), GPIO<n> / IO<n> (ESP32, RP2040) - nothing per chip family.

pins.h names every MCU pin that connects to something else (not power or ground) after what it drives: LED_D2, BUTTON_SW1,
UART2_TX, else the net's own name (SDA, IMU_INT1), else the other part's pin (U7_TXD). For each: *_PIN_NAME ("PA5"),
*_PORT ('A' or 0) and *_NUM (5), or *_GPIO (4); LEDs and buttons also *_ACTIVE (1: lit / pressed while high).
"""
import argparse, hashlib, json, os, re, sys

VERSION = 1
POWER = re.compile(r"^(GND|AGND|DGND|PGND|VSS\w*|VDD\w*|VCC\w*|VBAT|VREF[+-]?|VCAP\w*|V3V3|3V3|5V|VIN|AVDD|DVDD)$",
                   re.I)
POWER_NET = re.compile(r"^(GND|AGND|DGND|PGND|GNDA|GNDD|\+?\d+V\d*|\+?\d+V\d+|VBUS|VBAT|VCC|VDD|VIN|VSYS|3V3|5V)\b",
                       re.I)


def _load(path):
    try:
        with open(path) as f:
            return json.load(f)
    except (OSError, ValueError):
        return None


def parse_pin(name):
    """what a pin name says about its GPIO: {"port": "A", "num": 5} | {"port": 0, "num": 13} | {"gpio": 4} | {}"""
    n = name.strip().upper()
    m = re.match(r"^P([A-K])(\d{1,2})(?![\d.])", n)
    if m:
        return {"port": m.group(1), "num": int(m.group(2))}
    m = re.match(r"^P(\d)[._](\d{1,2})\b", n)
    if m:
        return {"port": int(m.group(1)), "num": int(m.group(2))}
    m = re.match(r"^(?:GPIO|IO|GP)(\d{1,2})\b", n)
    if m:
        return {"gpio": int(m.group(1))}
    return {}


def macro(s):
    s = re.sub(r"[^A-Za-z0-9]+", "_", s).strip("_").upper()
    return ("N_" + s) if s[:1].isdigit() else s or "PIN"


def generate(board, cov):
    g = _load(os.path.join(board, "run", "state", "circuit_graph.json"))
    if not g:
        raise SystemExit(f"PINMAP_FAIL {board}: no netlist (run/state/circuit_graph.json)")
    p3 = _load(os.path.join(board, "run", "out", "parts3d.json")) or {}
    names = {}  # "U1.14" -> "PA5"
    kinds = {}
    for p in p3.get("parts", []):
        kinds[p["ref"]] = p.get("kind", "")
        for pin in p.get("pins") or []:
            if isinstance(pin, list) and len(pin) >= 2:
                names[f"{p['ref']}.{pin[0]}"] = str(pin[1])
    comps = {c["ref"]: c for c in g.get("components", [])}
    nets = g.get("nets", [])
    net_of = {}
    for n in nets:
        for p in n.get("pins", []):
            net_of[p] = n
    # the MCU(s): the coverage's, else the part with the most port-like pin names
    mcus = [m for m in (cov or {}).get("mcu", []) if m.get("ref") in comps]
    if not mcus:
        best = None
        for ref in comps:
            k = sum(1 for key, v in names.items() if key.startswith(ref + ".") and parse_pin(v))
            if k >= 8 and (best is None or k > best[1]):
                best = (ref, k)
        if best:
            mcus = [{"ref": best[0], "mpn": comps[best[0]].get("mpn") or comps[best[0]].get("value", ""), "model": None}]
    if not mcus:
        raise SystemExit(f"PINMAP_FAIL {board}: no microcontroller found (no coverage MCU, no part with 8+ GPIO pins)")
    parts = (cov or {}).get("parts", {})
    plat = (cov or {}).get("platform") or {}
    uart_pins = {}
    for u in plat.get("uarts") or []:
        per = macro(u.get("periph", "UART"))
        for role in ("tx", "rx"):
            if u.get(role):
                uart_pins[u[role]] = f"{per}_{role.upper()}"
    out = {"version": VERSION, "generated_by": "tools/pinmap.py (faezor.ai): do not edit - regenerated whenever "
           "the board changes", "mcus": [], "pins": []}
    used = set()
    for m in mcus:
        mref = m["ref"]
        simulated = bool((cov or {}).get("ready")) and bool(m.get("model"))
        out["mcus"].append({"ref": mref, "mpn": m.get("mpn", ""), "model": m.get("model"), "simulated": simulated})
        prefix = "" if len(mcus) == 1 else f"{mref}_"
        mine = sorted((k for k in net_of if k.startswith(mref + ".")),
                      key=lambda k: (int(re.sub(r"\D", "", k.split(".", 1)[1]) or 0), k))
        for key in mine:
            pad = key.split(".", 1)[1]
            pname = names.get(key, pad)
            n = net_of[key]
            netname = n.get("name", "")
            if POWER.match(pname.split("-")[0]) or POWER_NET.match(netname):
                continue
            others = [p for p in n.get("pins", []) if not p.startswith(mref + ".")]
            if not others:
                continue
            info = parse_pin(pname)
            conn = []
            for o in others:
                r, op = o.split(".", 1)
                conn.append({"ref": r, "pin": op, "name": names.get(o, op),
                             "part": kinds.get(r) or comps.get(r, {}).get("value", "")})
                if not conn[-1]["name"]:
                    conn[-1]["name"] = op
            # what it is: an LED or button the coverage knows (through a resistor too), a UART pin, else the net
            role, active, detail, name = "signal", None, "", None
            base = pname.split("-")[0].upper()
            for ref, pc in parts.items():
                if pc.get("pin") and pc.get("pin").upper() in (base, pname.upper()) and pc.get("class") in ("led", "button"):
                    role = pc["class"]
                    active = 1 if pc.get("active") == "high" else 0 if pc.get("active") == "low" else None
                    name = ("LED_" if role == "led" else "BUTTON_") + macro(ref)
                    detail = pc.get("why", "")
                    break
            if not name and (base in uart_pins or pname in uart_pins):
                role, name = "uart", uart_pins.get(base) or uart_pins.get(pname)
            if not name:
                auto = re.match(r"^(Net-|unconnected-|N\$|/?Net\()", netname, re.I) or not netname
                if auto:
                    o = conn[0]
                    name = macro(f"{o['ref']}_{o['name']}")
                else:
                    name = macro(netname.lstrip("/"))
            name = prefix + name
            k = 2
            while name in used:
                name = f"{prefix}{name}_{k}"
                k += 1
            used.add(name)
            out["pins"].append({"mcu": mref, "pad": pad, "pin": pname, **info, "net": netname, "macro": name,
                                "role": role, **({"active": active} if active is not None else {}),
                                "detail": detail, "connects": conn[:12]})
    content = json.dumps({"mcus": out["mcus"], "pins": out["pins"]}, sort_keys=True)
    out["fingerprint"] = hashlib.sha256(content.encode()).hexdigest()
    return out


def header(d, title=""):
    L = ["/* firmware/board/pins.h - GENERATED by faezor.ai (tools/pinmap.py) from the board's netlist.",
         " * Do not edit: it is regenerated whenever the board changes (firmware/board/pins.json has the same facts).",
         f" * Board: {title}" if title else " *",
         " * " + "; ".join(f"MCU {m['ref']} {m['mpn']}" + (" (simulated)" if m["simulated"] else "") for m in d["mcus"]),
         f" * Fingerprint: {d['fingerprint'][:16]}", " */", "#ifndef PCBW_BOARD_PINS_H", "#define PCBW_BOARD_PINS_H", ""]
    for p in d["pins"]:
        m = p["macro"]
        to = ", ".join(f"{c['ref']}.{c['name']}" for c in p["connects"][:4])
        what = p["detail"] or f"net {p['net']}: {to}"
        L.append(f"/* {p['mcu']} pin {p['pad']} {p['pin']} - {what} */")
        L.append(f'#define {m}_PIN_NAME "{p["pin"]}"')
        if "port" in p:
            L.append(f"#define {m}_PORT {repr(p['port']) if isinstance(p['port'], str) else p['port']}")
            L.append(f"#define {m}_NUM {p['num']}")
        if "gpio" in p:
            L.append(f"#define {m}_GPIO {p['gpio']}")
        if "active" in p:
            L.append(f"#define {m}_ACTIVE {p['active']}  /* 1: {'lit' if p['role'] == 'led' else 'pressed'} "
                     "while high, 0: while low */")
        L.append("")
    L += ["#endif /* PCBW_BOARD_PINS_H */", ""]
    return "\n".join(L)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("board")
    ap.add_argument("--cov", help="the simulator's coverage of the board (simcoverage.json)")
    ap.add_argument("--out", help="the folder to write (default <board>/firmware/board)")
    ap.add_argument("--title", default="")
    ap.add_argument("--print", action="store_true")
    a = ap.parse_args()
    cov = _load(a.cov) if a.cov else None
    d = generate(a.board, cov)
    if a.print:
        print(json.dumps(d, indent=1))
        return
    out = a.out or os.path.join(a.board, "firmware", "board")
    os.makedirs(out, exist_ok=True)
    for name, text in (("pins.json", json.dumps(d, indent=1) + "\n"), ("pins.h", header(d, a.title))):
        tmp = os.path.join(out, f".{name}.{os.getpid()}.tmp")
        with open(tmp, "w") as f:
            f.write(text)
        os.replace(tmp, os.path.join(out, name))
    print(f"PINMAP_OK {d['fingerprint'][:16]} {out}: " + "; ".join(f"{m['ref']} {m['mpn']}" for m in d["mcus"]) +
          f", {len(d['pins'])} pins ({sum(1 for p in d['pins'] if p['role'] in ('led', 'button'))} LEDs / buttons)")


if __name__ == "__main__":
    main()
