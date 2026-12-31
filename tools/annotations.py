"""Part annotations: what the key parts of a board are, as numbered markers on its 3D model and as the blocks of its
schematic.

The same list in two places: `annotations:` in share.yaml (tools/share.py: the older share pages' model-viewer
hotspots) and run/annotations.yaml, which the design agent writes (tools/parts3d.py: the markers of the web site's 3D
view; tools/schgen.py: one framed block per group, its heading the name, its note the `what` and the `notes`). Each
marker entry:

  - refs: [U1]                 # the parts it stands for (one or more), all on one side of the board
    name: Main processor       # a few words
    what: The computer itself. # one or two plain sentences: what it does on this board, for a non-expert
    h: 1.3                     # optional: mm above the board surface (default: just above the tallest part)
    notes:                     # optional: design notes for the schematic (why a value, limits, pinout, boot ...)
      - 5.1 kOhm CC pull-downs make it a USB-C sink.

Design notes that are not about one group can be entries of their own (they are no 3D markers):

  - note: Header J2 is 3.3 V logic; pin 3 can supply 80 mA.   # the text
    refs: [J2]                 # optional: shown in the block that holds these parts
    block: UART header         # optional, instead of refs: the group (by name) to show it in
                               # neither: a general note (the schematic's Notes block)
"""

FIELDS = {"refs", "name", "what", "h", "notes"}
NOTE_FIELDS = {"note", "refs", "block"}
MAX_GROUPS = 30
MAX_NOTES = 40  # design notes in all (a handful per board is the aim)
NOTE_LEN = 300


class AnnotationError(ValueError):
    pass


def markers(annotations):
    """the marker entries (3D view, share pages), without the standalone design notes"""
    return [a for a in annotations if "note" not in a]


def notes_of(annotations):
    """the standalone design notes: [{"refs": [...], "block": str|None, "text": str}]"""
    return [{"refs": list(a.get("refs") or []), "block": a.get("block"), "text": a["note"]}
            for a in annotations if "note" in a]


def sides(annotations, side_of, split=False):
    """annotations against the board's parts (`side_of`: ref -> "top" | "bottom") -> [(annotation, side, refs)] in
    order. Refs that are not on the board are an error; so are refs on both sides, unless `split` (then one entry per
    side, top first)."""
    out = []
    for a in annotations:
        miss = [r for r in a["refs"] if r not in side_of]
        if miss:
            raise AnnotationError(f"annotation {a['name']!r}: refs not on the board: {miss}")
        by = {}
        for r in a["refs"]:
            by.setdefault(side_of[r], []).append(r)
        if len(by) != 1 and not split:
            raise AnnotationError(f"annotation {a['name']!r}: refs on both sides {a['refs']}")
        for s in ("top", "bottom"):
            if s in by:
                out.append((a, s, by[s]))
    return out


def check_schema(annotations):
    """the agent's run/annotations.yaml: a list of entries with exactly the fields above, plain text of sane length;
    every problem in one message"""
    probs = []
    if not isinstance(annotations, list) or not annotations:
        raise AnnotationError("run/annotations.yaml: expected a non-empty list of {refs, name, what}")
    if len(annotations) > MAX_GROUPS:
        probs.append(f"{len(annotations)} entries, at most {MAX_GROUPS} (5-12 is the aim)")
    nnotes = 0
    for i, a in enumerate(annotations, 1):
        if not isinstance(a, dict):
            probs.append(f"entry {i}: not a mapping")
            continue
        if "note" in a:  # a standalone design note
            extra = set(a) - NOTE_FIELDS
            if extra:
                probs.append(f"entry {i}: unknown fields {sorted(extra)} for a note (allowed: note, refs, block)")
            nnotes += 1
            _text(a, "note", NOTE_LEN, i, probs)
            if "refs" in a:
                _refs(a, i, probs)
            if "block" in a and not (isinstance(a["block"], str) and a["block"].strip()):
                probs.append(f"entry {i}: block must be a group's name")
            continue
        extra = set(a) - FIELDS
        if extra:
            probs.append(f"entry {i}: unknown fields {sorted(extra)} (allowed: refs, name, what, h)")
        _refs(a, i, probs)
        for k, n in (("name", 60), ("what", 400)):
            _text(a, k, n, i, probs)
        if "notes" in a:
            ns = a["notes"]
            if isinstance(ns, str):
                ns = a["notes"] = [ns]
            if not isinstance(ns, list):
                probs.append(f"entry {i}: notes must be a list of sentences")
            else:
                nnotes += len(ns)
                for j, t in enumerate(ns):
                    if not isinstance(t, str) or not t.strip():
                        probs.append(f"entry {i}: note {j + 1} is empty")
                    elif len(t) > NOTE_LEN:
                        probs.append(f"entry {i}: note {j + 1} is {len(t)} characters, at most {NOTE_LEN}")
                    elif any(ord(c) < 32 and c not in "\n\t" for c in t):
                        probs.append(f"entry {i}: note {j + 1} has control characters")
                    else:
                        ns[j] = " ".join(t.split())
        if "h" in a and not (isinstance(a["h"], (int, float)) and not isinstance(a["h"], bool) and 0 <= a["h"] <= 30):
            probs.append(f"entry {i}: h must be a number of mm between 0 and 30")
    if nnotes > MAX_NOTES:
        probs.append(f"{nnotes} design notes, at most {MAX_NOTES} (a handful per board is the aim)")
    if not markers(annotations):
        probs.append("no marker entries (refs, name, what) - only notes")
    if probs:
        raise AnnotationError("run/annotations.yaml: " + "; ".join(probs))
    return annotations


def _refs(a, i, probs):
    refs = a.get("refs")
    if isinstance(refs, str):
        refs = a["refs"] = [r.strip() for r in refs.split(",") if r.strip()]
    if not isinstance(refs, list) or not refs or not all(isinstance(r, str) and r for r in refs):
        probs.append(f"entry {i}: refs must be a list of references, e.g. [U1, U2]")
    elif len(set(refs)) != len(refs):
        probs.append(f"entry {i}: a ref twice in {refs}")


def _text(a, k, n, i, probs):
    v = a.get(k)
    if not isinstance(v, str) or not v.strip():
        probs.append(f"entry {i}: {k} missing")
    elif len(v) > n:
        probs.append(f"entry {i}: {k} is {len(v)} characters, at most {n}")
    elif any(ord(c) < 32 and c not in "\n\t" for c in v):
        probs.append(f"entry {i}: {k} has control characters")
    else:
        a[k] = " ".join(v.split())
