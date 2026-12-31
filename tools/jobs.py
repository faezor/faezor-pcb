#!/usr/bin/env python3
"""Background jobs for long work (routing, the gate, a release): start, watch, wait, cancel - from a shell or an agent
(the MCP server tools/pcbw_mcp.py uses it). Jobs run on this machine; a command that goes to another machine
(tools/ws.sh with PCB_REMOTE) is stopped there too when the job is cancelled (WS_TTY=1: the remote side gets a
terminal and hangs up with the local ssh).

  python3 tools/jobs.py start [--light] [--board B] [--label L] -- <command...>
  python3 tools/jobs.py list | status <id> [--wait S] | log <id> [--lines N] [--grep RE] | cancel <id>

At most one *heavy* job (the default) runs at a time per checkout: starting a second one fails and names the running
one. (Per checkout: two checkouts that share a remote machine do not see each other's jobs.) A job's files: cache/jobs/<id>/{meta.json, log, exit}. Cancelling signals the job's process group (never by name).
"""
import argparse, fcntl, json, os, re, signal, subprocess, sys, time

WB = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
JOBS = os.path.join(WB, "cache", "jobs")
# lines worth surfacing from any of the repo's tools
MARK = re.compile(r"(_OK|_FAIL|_WARN|JLC3D_SUMMARY|PCBR_DONE|RELEASE_OK|CHECK_OK|CHECK_FAIL|violations:|unconnected:|negotiation end|"
                  r"phase \d\w* (done|round)|phase 0c:|skew:.*short|channel .*skew|ERROR|Traceback|^=== |^OK$|^FAILED \(|^Ran \d+ tests)")


class Busy(RuntimeError):
    pass


def _read(*p):
    with open(os.path.join(*p)) as f:
        return f.read()


def _write(p, text):
    with open(p, "w") as f:
        f.write(text)


def _meta(d):
    return json.loads(_read(d, "meta.json"))


def _dir(jid):
    d = os.path.join(JOBS, jid)
    if not os.path.isdir(d):
        raise KeyError(f"no job {jid}")
    return d


def _age(pid):
    """seconds since the process started; None when that cannot be told"""
    try:
        ticks = int(_read(f"/proc/{pid}/stat").rsplit(")", 1)[1].split()[19])
        return float(_read("/proc/uptime").split()[0]) - ticks / os.sysconf("SC_CLK_TCK")
    except (OSError, IndexError, ValueError):
        pass
    out = subprocess.run(["ps", "-o", "etime=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()
    m = re.fullmatch(r"(?:(\d+)-)?(?:(\d+):)?(\d+):(\d+)", out)
    if not m:
        return None
    d, h, mi, s = (int(x or 0) for x in m.groups())
    return ((d * 24 + h) * 60 + mi) * 60 + s


def _alive(pid, since=None):
    """is the job's process still there? `since`: when the job started (meta "started") - a process younger than the
    job is not the job: the PID of a job that died was given to something else (a two-day-old lost job's PID went to
    a system helper and every heavy job was refused as "one is running")"""
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return since is None or not _younger(pid, since)
    # a zombie (finished, not reaped by its parent) counts as finished
    try:
        st = _read(f"/proc/{pid}/stat").split()[2]
        alive = st != "Z"
    except OSError:
        out = subprocess.run(["ps", "-o", "stat=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()
        alive = bool(out) and not out.startswith("Z")
    return alive and (since is None or not _younger(pid, since))


def _younger(pid, since, slack=10.0):
    age = _age(pid)
    return age is not None and age + slack < time.time() - since


def _state(d, meta):
    ex = os.path.join(d, "exit")
    for again in (False, True):
        if os.path.exists(ex):
            rc = int(_read(ex).strip() or -1)
            if meta.get("cancelled"):
                return "cancelled", rc
            return ("done" if rc == 0 else "failed"), rc
        # the second look at the exit code: a job that finished while its process was being looked up (the look takes
        # 10-30 ms where there is no /proc) is done, not lost - it writes its exit code before it goes
        if not again and _alive(meta["pid"], meta.get("started")):
            return "running", None
    return ("cancelled" if meta.get("cancelled") else "lost"), None  # died without writing its exit code


def running(heavy_only=True):
    out = []
    if not os.path.isdir(JOBS):
        return out
    for jid in sorted(j for j in os.listdir(JOBS) if not j.startswith(".")):
        try:
            meta = _meta(os.path.join(JOBS, jid))
        except (OSError, ValueError):
            continue
        if (meta.get("heavy") or not heavy_only) and _state(os.path.join(JOBS, jid), meta)[0] == "running":
            out.append(meta)
    return out


def start(cmd, label=None, board=None, heavy=True, env=None):
    """start `cmd` (argv list) in the checkout; returns the job's meta"""
    os.makedirs(JOBS, exist_ok=True)
    with open(os.path.join(JOBS, ".lock"), "w") as lk:  # the check and the start as one step (two agents at once)
        fcntl.flock(lk, fcntl.LOCK_EX)
        return _start(cmd, label, board, heavy, env)


def _start(cmd, label, board, heavy, env):
    if heavy:
        busy = running(True)
        if busy:
            raise Busy(f"job {busy[0]['id']} ({busy[0]['label']}) is running - one heavy job at a time; wait for it or "
                       f"cancel it")
    kind = re.sub(r"[^a-z0-9]+", "-", (label or os.path.basename(cmd[0])).lower()).strip("-")[:24] or "job"
    jid = f"{time.strftime('%Y%m%d-%H%M%S')}-{kind}-{os.urandom(2).hex()}"
    d = os.path.join(JOBS, jid)
    os.makedirs(d)
    e = dict(os.environ, WS_TTY="1", PYTHONUNBUFFERED="1", **(env or {}))
    # detached: a new process group whose leader exits at once, the job itself reparented to init (no zombies in a
    # long-lived starter, survives it); the job records its own exit code
    wrap = ["bash", "-c", '( cd "$0"; "$@"; echo $? > "$JOBDIR/exit" ) < /dev/null & echo $! > "$JOBDIR/pid"', WB] + list(cmd)
    e["JOBDIR"] = d
    with open(os.path.join(d, "log"), "w") as log:  # the job keeps its own copy of the descriptor
        p = subprocess.Popen(wrap, stdout=log, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL, env=e,
                             start_new_session=True)
        p.wait()
    meta = {"id": jid, "label": label or " ".join(cmd)[:120], "board": board, "cmd": cmd, "heavy": heavy,
            "pid": int(_read(d, "pid")), "pgid": p.pid, "started": time.time(),
            "host": os.uname().nodename}
    _write(os.path.join(d, "meta.json"), json.dumps(meta, indent=1))
    return meta


def _lines(d):
    try:
        with open(os.path.join(d, "log"), errors="replace") as f:
            return f.read().replace("\r\n", "\n").replace("\r", "\n").splitlines()
    except OSError:
        return []


def status(jid, wait=0.0, tail=15):
    """state (running / done / failed / cancelled / lost), exit code, runtime, the marker lines and the last lines;
    with `wait`, blocks up to that many seconds for the job to finish"""
    d = _dir(jid)
    meta = _meta(d)
    t_end = time.time() + max(0.0, wait)
    while True:
        st, rc = _state(d, meta)
        if st != "running" or time.time() >= t_end:
            break
        time.sleep(min(2.0, max(0.1, t_end - time.time())))
    lines = _lines(d)
    end = os.path.getmtime(os.path.join(d, "exit")) if os.path.exists(os.path.join(d, "exit")) else time.time()
    return {"id": jid, "label": meta["label"], "board": meta.get("board"), "state": st, "exit": rc,
            "runtime_s": round(end - meta["started"], 1), "markers": [l for l in lines if MARK.search(l)][-25:],
            "tail": lines[-tail:]}


def log(jid, lines=80, grep=None):
    ls = _lines(_dir(jid))
    if grep:
        rx = re.compile(grep)
        ls = [l for l in ls if rx.search(l)]
    return ls[-lines:]


def cancel(jid):
    d = _dir(jid)
    meta = _meta(d)
    if _state(d, meta)[0] != "running":
        return status(jid)
    meta["cancelled"] = True
    _write(os.path.join(d, "meta.json"), json.dumps(meta, indent=1))
    pgid = meta["pgid"]  # the group of everything the job started (start_new_session)
    try:
        os.killpg(pgid, signal.SIGTERM)
        for _ in range(50):
            if not _alive(meta["pid"], meta.get("started")):
                break
            time.sleep(0.1)
        else:
            os.killpg(pgid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    if not os.path.exists(os.path.join(d, "exit")):
        _write(os.path.join(d, "exit"), "-15\n")
    return status(jid)


def jobs(limit=20):
    out = []
    if os.path.isdir(JOBS):
        for jid in sorted(j for j in os.listdir(JOBS) if not j.startswith("."))[-limit:]:
            try:
                meta = _meta(os.path.join(JOBS, jid))
            except (OSError, ValueError):
                continue
            st, rc = _state(os.path.join(JOBS, jid), meta)
            out.append({"id": jid, "label": meta["label"], "board": meta.get("board"), "state": st, "exit": rc,
                        "started": time.strftime("%Y-%m-%d %H:%M:%S", time.localtime(meta["started"]))})
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("start")
    s.add_argument("--light", action="store_true", help="not counted against the one-heavy-job limit")
    s.add_argument("--board"); s.add_argument("--label")
    s.add_argument("command", nargs=argparse.REMAINDER)
    sub.add_parser("list")
    s = sub.add_parser("status"); s.add_argument("id"); s.add_argument("--wait", type=float, default=0)
    s = sub.add_parser("log"); s.add_argument("id"); s.add_argument("--lines", type=int, default=80); s.add_argument("--grep")
    s = sub.add_parser("cancel"); s.add_argument("id")
    a = ap.parse_args()
    try:
        if a.cmd == "start":
            cmd = a.command[1:] if a.command[:1] == ["--"] else a.command
            r = start(cmd, a.label, a.board, not a.light)
        elif a.cmd == "list":
            r = jobs()
        elif a.cmd == "status":
            r = status(a.id, a.wait)
        elif a.cmd == "log":
            print("\n".join(log(a.id, a.lines, a.grep)))
            return 0
        else:
            r = cancel(a.id)
    except (Busy, KeyError) as e:
        print(f"JOBS_FAIL: {e}", file=sys.stderr)
        return 1
    print(json.dumps(r, indent=1))
    return 0


if __name__ == "__main__":
    sys.exit(main())
