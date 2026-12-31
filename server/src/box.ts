// Shell and file tools for the user's agent, run in the workbench (the container): bash, read_file, write_file,
// edit_file, glob, grep, view_image. Paths are relative to the workbench checkout (tools/, bin/, specs/, knowhow/, boards/<board>/);
// files are written only inside the project's board folder or /tmp, and every command and write is checked first by
// the workbench's guard (tools/agent_guard.py: no hand edits of board files, no pkill / killall, no force-push).

type Content = { type: "text"; text: string } | { type: "image"; data: string; mimeType: string };
export interface BoxResult {
  content: Content[];
  isError?: boolean;
}

const MAX_OUT = 30_000;
const dec = new TextDecoder();
const enc = new TextEncoder();
const text = (t: string, isError = false): BoxResult => ({ content: [{ type: "text", text: t }], isError });

function clip(s: string): string {
  if (s.length <= MAX_OUT) return s;
  return `${s.slice(0, 10_000)}\n\n[... ${s.length - MAX_OUT} characters cut ...]\n\n${s.slice(-(MAX_OUT - 10_000))}`;
}

function b64(bytes: Uint8Array): string {
  let s = "";
  for (let i = 0; i < bytes.length; i += 0x8000) s += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(s);
}

/** the tools' descriptions name the board as the workbench's tools see it */
export function boxTools(root: string) {
  const board = { type: "string", description: "the project (its id from list_projects)" };
  return [
    {
      name: "bash",
      description:
        `Run a bash command in the workbench (${root}: tools/, bin/, specs/, knowhow/; the project's board ` +
        "is boards/<board>). KiCad 10 is installed (python3 imports pcbnew, kicad-cli on PATH), and so are the router " +
        "and the placer. stdout and stderr come back together with the exit code. Default timeout 600 s, at most " +
        "3600 s; longer work runs as a background job (python3 tools/jobs.py start --board <board> -- <cmd>, or the " +
        "job tools) that you poll. The working directory is the workbench unless workdir says otherwise.",
      inputSchema: {
        type: "object",
        properties: {
          board,
          command: { type: "string", description: "the bash command" },
          timeout_s: { type: "number", description: "seconds before the command is killed (default 600, max 3600)" },
          workdir: { type: "string", description: `working directory (default ${root})` },
        },
        required: ["board", "command"],
      },
    },
    {
      name: "read_file",
      description: `Read a text file with line numbers. Relative paths are relative to ${root} (the board: ` +
        "boards/<board>/...).",
      inputSchema: {
        type: "object",
        properties: {
          board,
          path: { type: "string" },
          offset: { type: "number", description: "first line (1-based)" },
          limit: { type: "number", description: "number of lines (default 2000)" },
        },
        required: ["board", "path"],
      },
    },
    {
      name: "write_file",
      description: "Create or overwrite a file in the project's board folder (boards/<board>/...) or /tmp; parent " +
        "folders are created. Board files (*.kicad_pcb, *.kicad_sch) are never written by hand: change the generator " +
        "or build script and rebuild.",
      inputSchema: {
        type: "object",
        properties: { board, path: { type: "string" }, content: { type: "string" } },
        required: ["board", "path", "content"],
      },
    },
    {
      name: "edit_file",
      description: "Replace text in a file of the project's board folder: old_string must occur exactly once unless " +
        "replace_all is true.",
      inputSchema: {
        type: "object",
        properties: {
          board,
          path: { type: "string" },
          old_string: { type: "string" },
          new_string: { type: "string" },
          replace_all: { type: "boolean" },
        },
        required: ["board", "path", "old_string", "new_string"],
      },
    },
    {
      name: "glob",
      description: "List files matching a glob pattern (** for any depth), newest first, at most 500.",
      inputSchema: {
        type: "object",
        properties: {
          board,
          pattern: { type: "string" },
          path: { type: "string", description: `base folder (default boards/<board>)` },
        },
        required: ["board", "pattern"],
      },
    },
    {
      name: "grep",
      description: "Search file contents with a regular expression (grep -E); returns file:line:text, at most 300 " +
        "lines.",
      inputSchema: {
        type: "object",
        properties: {
          board,
          pattern: { type: "string" },
          path: { type: "string", description: "file or folder (default boards/<board>)" },
          include: { type: "string", description: "file name glob, e.g. *.py" },
          ignore_case: { type: "boolean" },
        },
        required: ["board", "pattern"],
      },
    },
    {
      name: "view_image",
      description: "Look at an image file (png, jpg, webp, gif; at most 5 MB), e.g. the renders and check pictures " +
        "in boards/<board>/run/out.",
      inputSchema: { type: "object", properties: { board, path: { type: "string" } }, required: ["board", "path"] },
    },
  ];
}

export const BOX_TOOLS = new Set(boxTools("").map((t) => t.name));

export class Box {
  constructor(private root: string, private boardsDir: string, private python: string) {}

  /** a path as the agent writes it: absolute, or relative to the workbench - boards/<board>/... is the board folder
   * wherever BOARDS_DIR keeps it */
  private abs(p: unknown): string {
    const s = String(p ?? "").trim();
    if (!s) throw new Error("path is required");
    if (s.startsWith("/")) return s;
    const rel = s.replace(/^\.\//, "");
    return rel === "boards" || rel.startsWith("boards/") ? `${this.boardsDir}${rel.slice(6)}` : `${this.root}/${rel}`;
  }

  /** a path the agent may write: inside the board folder (no `..` out of it) or /tmp */
  private async writable(path: string, board: string): Promise<string> {
    const norm = (p: string) =>
      p.split("/").reduce<string[]>((a, x) => {
        if (x === "..") a.pop();
        else if (x && x !== ".") a.push(x);
        return a;
      }, []).join("/");
    const p = `/${norm(path)}`;
    const boardRoot = `/${norm(`${this.boardsDir}/${board}`)}`;
    // the board folder as the workbench path names it, too (boards/ may be a mount of its own)
    const viaRoot = `/${norm(`${this.root}/boards/${board}`)}`;
    const inside = (base: string) => p === base || p.startsWith(base + "/");
    if (!inside(boardRoot) && !inside(viaRoot) && !inside("/tmp")) {
      throw new Error(`Refused: write only inside the project's board folder (boards/${board}/) or /tmp`);
    }
    // no link on the way that leads out of it
    const dir = p.slice(0, p.lastIndexOf("/")) || "/";
    const real = await Deno.realPath(dir).catch(() => null);
    if (real) {
      const rb = await Deno.realPath(boardRoot).catch(() => boardRoot);
      if (!(real === rb || real.startsWith(rb + "/") || real === "/tmp" || real.startsWith("/tmp/"))) {
        throw new Error(`Refused: ${dir} leads out of the board folder`);
      }
    }
    return p;
  }

  private async guard(tool: string, input: Record<string, unknown>): Promise<string | null> {
    const g = `${this.root}/tools/agent_guard.py`;
    if (!(await Deno.stat(g).then(() => true, () => false))) return null;
    // the guard needs no packages: the system's python3, whatever PYTHON is
    const p = new Deno.Command("python3", { args: ["-I", g], stdin: "piped", stdout: "piped", stderr: "null" })
      .spawn();
    const w = p.stdin.getWriter();
    await w.write(enc.encode(JSON.stringify({ tool_name: tool, tool_input: input, cwd: this.root })));
    await w.close();
    const out = dec.decode((await p.output()).stdout).trim();
    if (!out) return null;
    try {
      const o = JSON.parse(out).hookSpecificOutput;
      if (o?.permissionDecision === "deny" || o?.permissionDecision === "ask") {
        return `Refused: ${o.permissionDecisionReason ?? "blocked by the workbench's guard"}` +
          (o.permissionDecision === "ask" ? " (ask the user, and let them do it themselves)" : "");
      }
    } catch { /* no decision */ }
    return null;
  }

  private async run(cmd: string[], opts: { timeoutS?: number; cwd?: string } = {}) {
    // its own process group (Linux: setsid), so a timeout stops everything the command started
    const linux = Deno.build.os === "linux";
    const p = new Deno.Command(linux ? "setsid" : cmd[0], {
      args: linux ? cmd : cmd.slice(1),
      cwd: opts.cwd ?? this.root,
      stdin: "null",
      stdout: "piped",
      stderr: "piped",
    }).spawn();
    let timedOut = false;
    const t = opts.timeoutS
      ? setTimeout(() => {
        timedOut = true;
        try {
          if (linux) Deno.kill(-p.pid, "SIGKILL");
          else p.kill("SIGKILL");
        } catch { /* gone */ }
      }, opts.timeoutS * 1000)
      : null;
    const r = await p.output();
    if (t) clearTimeout(t);
    return { code: r.code, out: dec.decode(r.stdout), err: dec.decode(r.stderr), timedOut };
  }

  async call(name: string, board: string, a: Record<string, unknown>): Promise<BoxResult> {
    switch (name) {
      case "bash": {
        const command = String(a.command ?? "");
        if (!command.trim()) return text("command is required", true);
        const refused = await this.guard("Bash", { command });
        if (refused) return text(refused, true);
        const timeoutS = Math.min(Math.max(Number(a.timeout_s) || 600, 1), 3600);
        const r = await this.run(["bash", "-c", `exec 2>&1\n${command}`], {
          timeoutS,
          cwd: a.workdir ? this.abs(a.workdir) : this.root,
        });
        const out = clip(r.out + r.err);
        if (r.timedOut) return text(`${out}\n[killed after ${timeoutS} s]`, true);
        return text(`${out}${out.endsWith("\n") || !out ? "" : "\n"}[exit ${r.code}]`, r.code !== 0);
      }
      case "read_file": {
        const path = this.abs(a.path);
        const st = await Deno.stat(path);
        if (st.size > 5_000_000) return text(`${path} is ${st.size} bytes; use bash (head, sed -n) instead`, true);
        const lines = (await Deno.readTextFile(path)).split("\n");
        const off = Math.max(1, Number(a.offset) || 1);
        const lim = Math.min(Math.max(1, Number(a.limit) || 2000), 5000);
        const body = lines.slice(off - 1, off - 1 + lim)
          .map((l, i) => `${String(off + i).padStart(6)}\t${l.length > 2000 ? l.slice(0, 2000) + "…" : l}`).join("\n");
        const more = off - 1 + lim < lines.length ? `\n[${lines.length} lines in total]` : "";
        return text(clip(body + more));
      }
      case "write_file": {
        const path = await this.writable(this.abs(a.path), board);
        const refused = await this.guard("Write", { file_path: path, content: "" });
        if (refused) return text(refused, true);
        await Deno.mkdir(path.slice(0, path.lastIndexOf("/")), { recursive: true });
        await Deno.writeTextFile(path, String(a.content ?? ""));
        return text(`wrote ${path}`);
      }
      case "edit_file": {
        const path = await this.writable(this.abs(a.path), board);
        const refused = await this.guard("Edit", { file_path: path });
        if (refused) return text(refused, true);
        const cur = await Deno.readTextFile(path);
        const old = String(a.old_string ?? "");
        const neu = String(a.new_string ?? "");
        if (!old) return text("old_string is empty", true);
        const n = cur.split(old).length - 1;
        if (n === 0) return text("old_string not found", true);
        if (n > 1 && !a.replace_all) return text(`old_string occurs ${n} times; add context or set replace_all`, true);
        await Deno.writeTextFile(path, a.replace_all ? cur.split(old).join(neu) : cur.replace(old, () => neu));
        return text(`edited ${path} (${a.replace_all ? n : 1} replacement${n > 1 && a.replace_all ? "s" : ""})`);
      }
      case "glob": {
        const base = a.path ? this.abs(a.path) : `${this.boardsDir}/${board}`;
        const py = "import glob,os,sys\nb,p=sys.argv[1],sys.argv[2]\n" +
          "fs=[f for f in glob.glob(os.path.join(b,p),recursive=True) if os.path.isfile(f)]\n" +
          "fs.sort(key=lambda f:-os.path.getmtime(f))\nprint('\\n'.join(fs[:500]) or '(no match)')";
        const r = await this.run([this.python, "-c", py, base, String(a.pattern ?? "*")], { timeoutS: 60 });
        return text(clip(r.out + r.err), r.code !== 0);
      }
      case "grep": {
        const target = a.path ? this.abs(a.path) : `${this.boardsDir}/${board}`;
        const args = ["grep", "-rnIE", "--exclude-dir=.git", "--exclude-dir=node_modules", "--exclude-dir=target"];
        if (a.ignore_case) args.push("-i");
        if (a.include) args.push(`--include=${String(a.include)}`);
        args.push("-e", String(a.pattern ?? ""), "--", target);
        const r = await this.run(args, { timeoutS: 120 });
        if (r.code === 1) return text("(no match)");
        const lines = r.out.split("\n").filter(Boolean);
        const body = lines.slice(0, 300).map((l) => (l.length > 400 ? l.slice(0, 400) + "…" : l)).join("\n");
        return text(
          clip(body + (lines.length > 300 ? `\n[${lines.length} matches, first 300 shown]` : "")),
          r.code > 1,
        );
      }
      case "view_image": {
        const path = this.abs(a.path);
        const ext = path.toLowerCase().split(".").pop() ?? "";
        const mime =
          ({ png: "image/png", jpg: "image/jpeg", jpeg: "image/jpeg", webp: "image/webp", gif: "image/gif" } as Record<
            string,
            string
          >)[ext];
        if (!mime) return text("not an image (png, jpg, webp, gif)", true);
        const bytes = await Deno.readFile(path);
        if (bytes.length > 5_000_000) return text("image larger than 5 MB", true);
        return { content: [{ type: "image", data: b64(bytes), mimeType: mime }] };
      }
    }
    return text(`unknown tool ${name}`, true);
  }
}
