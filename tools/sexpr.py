"""Minimal S-expression reader for .kicad_pcb files (no pcbnew): parse(text) -> nested lists of str.

Used to compare boards across KiCad versions (the Mac runs KiCad 10, the image 9.0.2) and by tools that only read."""
import re

_TOK = re.compile(r'\(|\)|"(?:[^"\\]|\\.)*"|[^\s()"]+')


def parse(text):
    stack, cur = [], []
    for m in _TOK.finditer(text):
        t = m.group(0)
        if t == "(":
            stack.append(cur); cur = []
        elif t == ")":
            done = cur; cur = stack.pop(); cur.append(done)
        else:
            cur.append(t[1:-1] if t[0] == '"' else t)
    return cur[0]


def find(node, key):
    return [c for c in node if isinstance(c, list) and c and c[0] == key]


def get(node, key, default=None):
    r = find(node, key)
    return r[0] if r else default
