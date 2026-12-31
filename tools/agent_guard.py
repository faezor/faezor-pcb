#!/usr/bin/env python3
"""Guard rails for coding agents in this repo (a Claude Code PreToolUse hook, .claude/settings.json; any agent harness
with a pre-tool hook can call it the same way). It enforces the standing rules that are easy to break by accident:

  deny  pkill / killall (kill by PID: pgrep -fl <pattern>, then kill <pid>; jobs: tools/jobs.py cancel <id>)
  deny  hand edits of board files (*.kicad_pcb, *.kicad_sch): Edit/Write, sed -i, perl -i, > or tee into one
        - change the generator or build script and rebuild instead
  ask   force-push, git reset --hard, git clean -f, recursive rm of work in the repo (not cache/, run/state/, run/out/),
        and publishing (--publish, release_board(publish=true)): irreversible or outward-facing, the user decides

Commands are followed into bash -c '...', ssh host '...', eval, tools/ws.sh run, bin/kicad, tools/jobs.py start.
Reads the hook's JSON on stdin ({"tool_name", "tool_input", "cwd"}), prints a decision as JSON (nothing = no opinion).

  echo '{"tool_name":"Bash","tool_input":{"command":"pkill -f pcbr"}}' | python3 tools/agent_guard.py
"""
import json, os, re, shlex, sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BOARD_FILE = re.compile(r"\.kicad_(pcb|sch)$")
SCRATCH = re.compile(r"(^|/)(cache|\.venv|ws|run/state|run/out)(/|$)")
SEP = {";", "&&", "||", "|", "&", "(", ")", "|&", ";;", "$"}
PREFIX = {"sudo", "exec", "nohup", "command", "time", "nice", "xargs", "env", "timeout", "caffeinate"}
SSH_ARG = set("bcDEeFIiJLlmOoPpQRSWw")

KILL = ("kill processes by PID, never by name (the user's rule: a name pattern also hits other jobs, e.g. the other "
        "board's router): find it with `pgrep -fl <pattern>` or `ps`, then `kill <pid>`; a job started with "
        "tools/jobs.py or the MCP server: `python3 tools/jobs.py cancel <id>` / cancel_job")
HAND = ("no hand edits of board files (*.kicad_pcb, *.kicad_sch): every change is a change to a generator, build "
        "script or spec, then a rebuild, so the board can be rebuilt (docs/AGENT_GUIDE.md); tools/pcbedit.py is the "
        "scripted editor")


def _tokens(cmd):
    lex = shlex.shlex(cmd.replace("\n", " ; "), posix=True, punctuation_chars=";&|()")
    lex.whitespace_split = True
    lex.commenters = ""
    return list(lex)


def _segments(tokens):
    seg = []
    for t in tokens:
        if t in SEP or t.startswith("$("):
            if seg:
                yield seg
            seg = [] if t in SEP else [t[2:]]
        else:
            seg.append(t)
    if seg:
        yield seg


def _strip_prefix(seg):
    i = 0
    while i < len(seg):
        t = seg[i]
        if re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*=.*", t):
            i += 1
        elif os.path.basename(t) in PREFIX:
            i += 1
            while i < len(seg) and (seg[i].startswith("-") or re.fullmatch(r"[\d.]+[smh]?", seg[i])):
                i += 1  # the prefix's own flags / timeout's duration
        else:
            break
    return seg[i:]


def _rm_targets_work(args, cwd):
    if not any(re.fullmatch(r"-[a-zA-Z]*[rR][a-zA-Z]*|--recursive", a) for a in args):
        return False
    for a in args:
        if a.startswith("-"):
            continue
        p = os.path.normpath(os.path.join(cwd, os.path.expanduser(a)))
        rel = os.path.relpath(p, ROOT)
        if not rel.startswith("..") and not SCRATCH.search(rel):
            return True
    return False


def check_command(cmd, cwd=ROOT, depth=0):
    """[(decision, reason)] for one shell command line"""
    out = []
    if depth > 4:
        return out
    try:
        tokens = _tokens(cmd)
    except ValueError:  # unbalanced quotes (a heredoc body...): fall back to a plain look at the text
        if re.search(r"(^|[;&|(\s'\"`])(pkill|killall)\s", cmd):
            out.append(("deny", KILL))
        return out
    for i, t in enumerate(tokens):  # redirection into a board file
        if t in (">", ">>", ">|") and i + 1 < len(tokens) and BOARD_FILE.search(tokens[i + 1]):
            out.append(("deny", HAND))
    for seg in _segments(tokens):
        seg = _strip_prefix(seg)
        if not seg:
            continue
        name, args = os.path.basename(seg[0]), seg[1:]
        if name in ("pkill", "killall"):
            out.append(("deny", KILL))
        elif name in ("bash", "sh", "zsh", "dash"):
            for j, a in enumerate(args[:-1]):
                if re.fullmatch(r"-[a-z]*c[a-z]*", a):
                    out += check_command(args[j + 1], cwd, depth + 1)
                    break
        elif name == "eval":
            out += check_command(" ".join(args), cwd, depth + 1)
        elif name in ("ssh", "autossh"):
            j = 0
            while j < len(args) and args[j].startswith("-"):
                j += 2 if args[j][-1] in SSH_ARG and len(args[j]) == 2 else 1
            if j + 1 < len(args):
                out += check_command(" ".join(args[j + 1:]), cwd, depth + 1)
        elif name in ("ws.sh", "mac.sh") and args[:1] == ["run"] and len(args) > 2:
            out += check_command(" ".join(args[2:]), cwd, depth + 1)
        elif name == "kicad" and len(args) > 1:  # bin/kicad <board> <cmd...>
            out += check_command(shlex.join(args[1:]), cwd, depth + 1)
        elif name == "jobs.py" or (name.startswith("python") and args[:1] and args[0].endswith("jobs.py")):
            if "--" in args:
                out += check_command(shlex.join(args[args.index("--") + 1:]), cwd, depth + 1)
        elif name in ("sed", "perl") and any(re.fullmatch(r"-[a-zA-Z]*i.*|--in-place.*", a) for a in args) \
                and any(BOARD_FILE.search(a) for a in args):
            out.append(("deny", HAND))
        elif name == "tee" and any(BOARD_FILE.search(a) for a in args):
            out.append(("deny", HAND))
        elif name == "git":
            j = 0
            while j < len(args) and args[j].startswith("-"):
                j += 2 if args[j] in ("-C", "-c") else 1
            sub, rest = (args[j], args[j + 1:]) if j < len(args) else ("", [])
            if sub == "push" and any(a in ("-f", "--force", "--mirror") or a.startswith("--force-with-lease")
                                     or (a.startswith("+") and len(a) > 1) for a in rest):
                out.append(("ask", "force-push rewrites the remote's history - the user decides"))
            elif sub == "reset" and "--hard" in rest:
                out.append(("ask", "git reset --hard discards uncommitted work - the user decides"))
            elif sub == "clean" and any(re.fullmatch(r"-[a-zA-Z]*f[a-zA-Z]*|--force", a) for a in rest):
                out.append(("ask", "git clean -f deletes untracked files - the user decides"))
        elif name == "rm" and _rm_targets_work(args, cwd):
            out.append(("ask", "recursive delete of work in the repo (outside cache/, run/state/, run/out/) - the user "
                               "decides"))
        if "--publish" in args:
            out.append(("ask", "publishing the share page is outward-facing - only after the user said so"))
    return out


def decide(event):
    """the strongest (decision, reason) for one tool call, or None"""
    tool, inp = event.get("tool_name", ""), event.get("tool_input") or {}
    cwd = event.get("cwd") or os.getcwd()
    found = []
    if tool == "Bash":
        found = check_command(inp.get("command", ""), cwd)
    elif tool in ("Edit", "Write", "MultiEdit", "NotebookEdit"):
        if BOARD_FILE.search(inp.get("file_path") or inp.get("notebook_path") or ""):
            found = [("deny", HAND)]
    elif tool.endswith("__run_in_workspace"):
        found = check_command(inp.get("command", ""), cwd)
    elif tool.endswith("__release_board") and inp.get("publish"):
        found = [("ask", "publishing the share page is outward-facing - only after the user said so")]
    for d in ("deny", "ask"):
        for dd, reason in found:
            if dd == d:
                return d, reason
    return None


def main():
    try:
        event = json.load(sys.stdin)
    except ValueError:
        return 0
    r = decide(event)
    if r:
        print(json.dumps({"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": r[0],
                                                 "permissionDecisionReason": f"agent_guard: {r[1]}"}}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
