#!/usr/bin/env python3
"""The workbench's DRC severities: KiCad checks whose default severity is too weak for a board we hand over.

  python3 tools/drc_rules.py [--create] <board.kicad_pro | board.kicad_pcb | board folder> ...   # DRC_RULES_OK ...
  python3 tools/drc_rules.py --beside [--missing] <board.kicad_pcb> <its copy.kicad_pcb>         # DRC_RULES_BESIDE ...

KiCad keeps each check's severity in the project file (board.kicad_pro: board.design_settings.rule_severities), so
once the file carries these, KiCad's own DRC reports them as errors - kicad-cli, the gate (bin/check runs it with
--severity-error) and the editor alike. pcbnew writes KiCad's defaults whenever a build script saves a new board, so
tools/refill_zones.py (run after every build and every refill) and bin/check (before its DRC) set them again. Only
the checks below change; every other severity stays as the board has it. --create: a board without a project file
gets one that holds only these severities (KiCad takes its defaults for everything else, as it does without the file;
pcbnew of the Flatpak KiCad 10.0.7 saves a new board without one) - for the board's own project/board.kicad_pro only:
the routing flow copies the board's rules next to a copy that has none. Plain Python (json, re): it runs in KiCad's
python too (the Mac's has no PyYAML).

--beside: the rule files of a board next to a copy of it (beside() below) - the project file and the board's custom
rules. Every tool that fills or checks a copy of a board puts them there this way. --missing: only what the copy lacks.
"""
import json, os, re, shutil, sys

SEVERITIES = {
    # silkscreen over silkscreen: labels run into each other and cannot be read (a site run printed the four SWD
    # header labels GND SWCLK SWDIO NRST as one word, and the gate passed: KiCad's default is a warning)
    "silk_overlap": "error",
    # silkscreen over a solder-mask opening (a pad): the fab clips the print there, so text and marks come out cut
    "silk_over_copper": "error",
    # two drilled holes too close to each other (the board setup's hole-to-hole minimum, and a custom rule's
    # hole_to_hole constraint, e.g. a fab's spacing of pad holes): the second drill runs into the first hole, and the
    # fab's rule is broken. KiCad's default is a warning, so the gate passed boards whose via drills overlap (four
    # boards of this repository had such pairs of ground vias, down to 0 mm between the holes, and a pad-hole rule
    # written into a board's .kicad_dru was never counted)
    "hole_to_hole": "error",
}


# What KiCad reads from next to a board file, by the board's name: the project file (design rules, net classes, the
# severities above) and the custom rules (.kicad_dru: what the board setup cannot say, e.g. a fab's hole spacing for
# plated pads). KiCad's DRC and its zone fill take both from there. A copy of a board is filled and checked by its
# board's rules only when both lie next to it: without the .kicad_dru KiCad leaves those rules out and no report says
# so (the routing flow copied the .kicad_pro alone - a ten-layer board's routed copies were refilled and checked
# without its three hole rules).
RULE_FILES = (".kicad_pro", ".kicad_dru")


def beside(src, dst, missing=False):
    """the rule files of board `src` next to its copy `dst` (two .kicad_pcb paths): the .kicad_pro, and the .kicad_dru
    when `src` has one; a .kicad_dru that another state of the board left at `dst` is removed when `src` has none.
    missing=True: only what `dst` lacks (a copy that came with its own files keeps them). A `src` without a project
    file is an error: its copy would run on KiCad's defaults. Returns [(extension, copied | kept | removed | none)]."""
    for p in (src, dst):
        if not p.endswith(".kicad_pcb"):
            raise ValueError(f"{p}: not a .kicad_pcb path")
    s0, d0 = src[:-len(".kicad_pcb")], dst[:-len(".kicad_pcb")]
    done = []
    for ext in RULE_FILES:
        s, d = s0 + ext, d0 + ext
        if os.path.isfile(d) and (missing or os.path.realpath(s) == os.path.realpath(d)):
            done.append((ext, "kept"))
        elif os.path.isfile(s):
            shutil.copyfile(s, d)
            done.append((ext, "copied"))
        elif ext == ".kicad_pro":
            raise FileNotFoundError(f"{s}: the board has no project file - its copy {dst} would run on KiCad's defaults")
        elif os.path.isfile(d):
            os.remove(d)
            done.append((ext, "removed"))
        else:
            done.append((ext, "none"))
    return done


def custom_rules(path):
    """how many rules the .kicad_dru next to a board (or the file itself) holds; None without the file"""
    dru = path[:-len(".kicad_pcb")] + ".kicad_dru" if path.endswith(".kicad_pcb") else path
    if not os.path.isfile(dru):
        return None
    return len(re.findall(r"^\s*\(rule\s", open(dru, encoding="utf-8").read(), re.M))


def project_file(path):
    """the .kicad_pro for a .kicad_pro, a .kicad_pcb next to it, or a board folder (project/board.kicad_pro)"""
    if os.path.isdir(path):
        for p in (os.path.join(path, "project", "board.kicad_pro"), os.path.join(path, "board.kicad_pro")):
            if os.path.exists(p):
                return p
        return os.path.join(path, "project", "board.kicad_pro")
    if path.endswith(".kicad_pcb"):
        return path[:-len(".kicad_pcb")] + ".kicad_pro"
    return path


def apply_text(text, severities=None):
    """(new text, [(check, old, new)]) - a value already in the file is replaced in place (the rest of the file stays
    byte for byte); a check the file does not list yet is added through JSON"""
    sev = SEVERITIES if severities is None else severities
    changes, missing = [], []
    for key, want in sev.items():
        m = re.search(r'("%s"\s*:\s*)"([a-z_]+)"' % re.escape(key), text)
        if m is None:
            missing.append(key)
        elif m.group(2) != want:
            changes.append((key, m.group(2), want))
            text = text[:m.start()] + m.group(1) + f'"{want}"' + text[m.end():]
    if missing:
        d = json.loads(text)
        rs = d.setdefault("board", {}).setdefault("design_settings", {}).setdefault("rule_severities", {})
        for key in missing:
            changes.append((key, rs.get(key, "default"), sev[key]))
            rs[key] = sev[key]
        text = json.dumps(d, indent=2) + "\n"
    return text, changes


def apply(path, severities=None, create=False):
    """set the severities in the board's project file; returns the changes, or None if there is no project file and
    `create` is off (a copy without its rules must stay recognisable: tools/pcbr_flow.sh copies them in)"""
    pro = project_file(path)
    if not os.path.isfile(pro):
        if not create:
            return None
        old = json.dumps({"board": {"design_settings": {"rule_severities": {}}},
                          "meta": {"filename": os.path.basename(pro), "version": 3}}, indent=2) + "\n"
    else:
        old = open(pro, encoding="utf-8").read()
    new, changes = apply_text(old, severities)
    if new != old or not os.path.isfile(pro):
        tmp = pro + ".tmp"
        with open(tmp, "w", encoding="utf-8") as f:
            f.write(new)
        os.replace(tmp, pro)
    return changes


def main(argv):
    if not argv or argv[0] in ("-h", "--help"):
        print(__doc__.strip())
        return 0 if argv else 2
    if argv[0] == "--beside":
        rest = [a for a in argv[1:] if a != "--missing"]
        missing = "--missing" in argv
        if len(rest) != 2:
            print("usage: drc_rules.py --beside [--missing] <board.kicad_pcb> <its copy.kicad_pcb>")
            return 2
        try:
            done = beside(rest[0], rest[1], missing=missing)
        except (FileNotFoundError, ValueError) as e:
            print(f"DRC_RULES_FAIL {e}")
            return 1
        # --missing on a copy that has everything: nothing to say
        if not missing or any(w in ("copied", "removed") for _, w in done):
            n = custom_rules(rest[1])
            print(f"DRC_RULES_BESIDE {rest[1]}: " + ", ".join(f"{e} {w}" for e, w in done) +
                  (f" ({n} custom rules)" if n is not None else " (the board has no custom rules)"))
        return 0
    create = "--create" in argv
    for a in [a for a in argv if a != "--create"]:
        pro = project_file(a)
        existed = os.path.isfile(pro)
        ch = apply(a, create=create)
        if ch is None:
            print(f"DRC_RULES_SKIP {pro}: no project file (KiCad's defaults apply)")
        elif ch:
            print(f"DRC_RULES_OK {pro}: " + ("" if existed else "created, ") +
                  ", ".join(f"{k} {o} -> {n}" for k, o, n in ch))
        else:
            print(f"DRC_RULES_OK {pro}: unchanged (" + ", ".join(f"{k} {v}" for k, v in SEVERITIES.items()) + ")")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
