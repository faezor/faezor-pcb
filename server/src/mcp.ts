// The MCP endpoint (Streamable HTTP at /mcp; JSON responses, no sessions): faezor-pcb's whole interface for
// the user's own agent - Claude Code, Codex, Cursor, VS Code or any MCP client. Its tools:
//
//   projects     list_projects, create_project, project_status, save_version, list_versions, restore_version
//   the shell    bash, read_file, write_file, edit_file, glob, grep, view_image (src/box.ts: in the workbench)
//   the board    the workbench's MCP server (tools/pcbw_mcp.py, src/pcbw.ts): board_summary, render_board, drc,
//                place_board, route_board, check_board, release_board, search_parts, fetch_datasheet, jobs, ...
//
// Questions to the user are the agent's own business: its client has a question form or a chat for them.
//
// The workbench's guide (knowhow/rules.md, docs/) comes as the server's instructions, as resources and through read_doc; its skills
// (new-board, route-board, ...) as prompts. A background job (placement, routing, the gate, the release) is followed
// until it ends, then the board is saved as a new version.

import { boardDir } from "../../web/src/paths.ts";
import type { Config } from "./config.ts";
import { listArtifacts, readChecks } from "../../web/src/jobs/stages.ts";
import { commit, GIT_AUTHOR_FAEZOR } from "../../web/src/repo.ts";
import { listVersions } from "../../web/src/versions.ts";
import { type Projects } from "./projects.ts";
import { Box, BOX_TOOLS, boxTools } from "./box.ts";
import { type McpTool, type ToolResult, Workbench } from "./pcbw.ts";
import { restoreVersion } from "./restore.ts";
import { kicad, kicadMissingText, kicadNow, NEEDS_KICAD } from "./kicad.ts";

type Json = Record<string, unknown>;

export const PROTOCOLS = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const MAX_BODY = 4 * 1024 * 1024;
/** jobs whose end saves a version (the board changed) */
const SAVING_JOBS = new Set(["place_board", "route_board", "release_board", "run_in_workspace", "jlc_3d_models"]);

const text = (t: string, isError = false): ToolResult => ({ content: [{ type: "text", text: t }], isError });
const ok = (v: unknown): ToolResult => text(typeof v === "string" ? v : JSON.stringify(v, null, 2));

const INSTRUCTIONS = [
  "faezor-pcb: a PCB design workbench (KiCad 10, JLCPCB as the fab) that you drive with these tools. The user follows " +
  "your work in this conversation; there is no web page.",
  "Start: list_projects, or create_project for a new board. Then read_doc('rules') - how to design a board here, " +
  "step by step - and read_doc('AGENT_GUIDE') for the workflow and its lessons; the prompts new-board, route-board, " +
  "release-board and diagnose-open-net are the playbooks.",
  "Decisions only the user can make: ask them yourself, with your client's question tool if it has one, otherwise in " +
  "your reply. Documents you cannot get: ask the user for the file and put it into the board's research/ folder.",
  "Long work (place_board, route_board, check_board, release_board, run_in_workspace) runs as a job: poll job_status " +
  "with wait_s. One heavy job at a time. Never edit .kicad_pcb / .kicad_sch by hand: change the generator or build " +
  "script and rebuild. A job that changed the board saves a version by itself; save_version after other changes.",
].join("\n");

const BOARD = { type: "string", description: "the project (its id from list_projects)" };
/** this server's own tools (the rest are the workbench's, src/pcbw.ts) */
const OWN_TOOLS = new Set([
  "list_projects",
  "create_project",
  "project_status",
  "save_version",
  "list_versions",
  "restore_version",
]);

function ownTools(): McpTool[] {
  return [
    {
      name: "list_projects",
      description: "The projects on this installation: id (the board folder boards/<id>), title, design stage, " +
        "versions.",
      inputSchema: { type: "object", properties: {} },
      annotations: { readOnlyHint: true },
    },
    {
      name: "create_project",
      description: "A new project: an empty board folder boards/<id> with README.md (the request) and project.json " +
        "(the title), and its first version. Returns its id: pass it as `board` to every other tool.",
      inputSchema: {
        type: "object",
        properties: {
          title: { type: "string", description: "a short product-like name, e.g. 'USB-C to UART adapter'" },
          request: { type: "string", description: "what the user asked for, in their words" },
        },
        required: ["title"],
      },
    },
    {
      name: "project_status",
      description: "One project at a glance: its stage, its outputs (renders, order files, checks), its versions, " +
        "and its jobs.",
      inputSchema: { type: "object", properties: { board: BOARD }, required: ["board"] },
      annotations: { readOnlyHint: true },
    },
    {
      name: "save_version",
      description: "Save the board's files as a new version, with a one-line message of what changed. " +
        "Jobs that change the board save one by themselves.",
      inputSchema: {
        type: "object",
        properties: { board: BOARD, message: { type: "string", description: "what changed, one line" } },
        required: ["board", "message"],
      },
    },
    {
      name: "list_versions",
      description: "The board's versions, oldest first: number, time, message, DRC and gate numbers.",
      inputSchema: { type: "object", properties: { board: BOARD }, required: ["board"] },
      annotations: { readOnlyHint: true },
    },
    {
      name: "restore_version",
      description: "Make the board's files those of an earlier version again, saved as a new version (nothing is " +
        "lost). Only when the user asks for it.",
      inputSchema: {
        type: "object",
        properties: { board: BOARD, version: { type: "number", description: "the version number (v3: 3)" } },
        required: ["board", "version"],
      },
    },
  ];
}

/** a workbench tool's description without hosted-only hints; its `board` parameter described as the project */
function adoptTool(t: McpTool): McpTool {
  const schema = structuredClone(t.inputSchema) as { properties?: Record<string, Json> };
  if (schema.properties?.board) schema.properties.board = { ...schema.properties.board, ...BOARD };
  return { ...t, inputSchema: schema as Json };
}

/** the design guide served as resources: name -> file in the workbench (knowhow/rules.md, the rest in docs/) */
const RESOURCES: Array<[string, string, string]> = [
  ["rules", "knowhow/rules.md", "How to design a board with this workbench, step by step (start here)"],
  ["AGENT_GUIDE", "docs/AGENT_GUIDE.md", "The workflow and the lessons behind it"],
  ["placement", "docs/placement.md", "Placement: rules, the placer, block placement"],
  ["pcbr", "docs/pcbr.md", "How the router routes"],
  ["schematic", "docs/schematic.md", "The generated schematic"],
  ["part-spec-format", "docs/part-spec-format.md", "Part specs: the format"],
  ["release", "docs/release.md", "Order files and the release"],
  ["router", "docs/pcbr.md", "pcbr routing settings (routes.yaml)"],
];
const PROMPTS: Array<[string, string]> = [
  ["new-board", "From a request to a placed board: requirements, parts and datasheets, netlist, placement"],
  ["route-board", "Route a placed board with pcbr and get it DRC-clean"],
  ["diagnose-open-net", "Find out why a net stays open after routing, and fix it"],
  ["release-board", "Order files, the gate and the final look"],
];

interface Watch {
  board: string;
  tool: string;
  label: string;
}

export class McpServer {
  private workbench: Workbench;
  private box: Box;
  private watches = new Map<string, Watch>();
  private watchTimer: ReturnType<typeof setInterval> | null = null;

  constructor(
    private cfg: Config,
    private projects: Projects,
    env: Record<string, string> = {},
  ) {
    const root = cfg.agent.workbenchDir;
    this.workbench = new Workbench(root, cfg.python, env);
    this.box = new Box(root, cfg.boardsDir, cfg.python);
  }

  private async tools(): Promise<McpTool[]> {
    const wb = await this.workbench.list().catch((e) => {
      console.error(`[mcp] the workbench's tools are not available: ${e}`);
      return [] as McpTool[];
    });
    const root = this.cfg.agent.workbenchDir;
    return [...ownTools(), ...boxTools(root) as McpTool[], ...wb.map(adoptTool)];
  }

  // ---------- JSON-RPC

  async handle(req: Request): Promise<Response> {
    if (req.method === "GET") {
      return new Response("This MCP endpoint answers POST only (no server-sent stream).", {
        status: 405,
        headers: { allow: "POST" },
      });
    }
    if (req.method === "DELETE") return new Response(null, { status: 204 });
    if (req.method !== "POST") return new Response(null, { status: 405, headers: { allow: "POST" } });
    const body = await req.text();
    if (body.length > MAX_BODY) return rpcError(null, -32600, "request too large", 413);
    let msg: unknown;
    try {
      msg = JSON.parse(body);
    } catch {
      return rpcError(null, -32700, "parse error", 400);
    }
    const batch = Array.isArray(msg);
    const msgs = (batch ? msg : [msg]) as Json[];
    const calls = msgs.filter((m) => m && typeof m === "object" && m.method !== undefined);
    const out: Json[] = [];
    for (const m of calls) {
      const r = await this.one(m);
      if (r) out.push(r);
    }
    if (!out.length) return new Response(null, { status: 202 });
    return new Response(JSON.stringify(batch ? out : out[0]), {
      headers: { "content-type": "application/json", "cache-control": "no-store" },
    });
  }

  private async one(m: Json): Promise<Json | null> {
    if (!m || typeof m !== "object" || m.jsonrpc !== "2.0") {
      return { jsonrpc: "2.0", id: null, error: { code: -32600, message: "invalid request" } };
    }
    const id = m.id;
    if (id === undefined || id === null) return null; // a notification
    const reply = (result: unknown) => ({ jsonrpc: "2.0", id, result });
    const fail = (code: number, message: string) => ({ jsonrpc: "2.0", id, error: { code, message } });
    const params = (m.params ?? {}) as Json;
    try {
      switch (String(m.method)) {
        case "initialize": {
          const want = String(params.protocolVersion ?? "");
          const client = (params.clientInfo ?? {}) as Json;
          console.log(
            `[mcp] ${client.name ?? "a client"} ${client.version ?? ""} connected (protocol ${want || "?"}, ` +
              `capabilities ${JSON.stringify(params.capabilities ?? {})})`,
          );
          return reply({
            protocolVersion: PROTOCOLS.includes(want) ? want : PROTOCOLS[0],
            capabilities: { tools: { listChanged: false }, resources: {}, prompts: {} },
            serverInfo: { name: "faezor", title: "faezor-pcb", version: "0.1.0" },
            instructions: INSTRUCTIONS +
              (kicadNow()?.ok === false ? `\n\nWARNING: ${kicadMissingText(kicadNow()!)}` : ""),
          });
        }
        case "ping":
          return reply({});
        case "tools/list":
          return reply({ tools: await this.tools() });
        case "tools/call":
          return reply(await this.call(String(params.name ?? ""), (params.arguments ?? {}) as Json));
        case "resources/list":
          return reply({
            resources: RESOURCES.map(([name, , description]) => ({
              uri: `faezor://knowhow/${name}`,
              name,
              description,
              mimeType: "text/markdown",
            })),
          });
        case "resources/read": {
          const uri = String(params.uri ?? "");
          const r = RESOURCES.find(([name]) => uri === `faezor://knowhow/${name}`);
          if (!r) return fail(-32002, `no resource ${uri}`);
          const t = await Deno.readTextFile(`${this.cfg.agent.workbenchDir}/${r[1]}`);
          return reply({ contents: [{ uri, mimeType: "text/markdown", text: t }] });
        }
        case "prompts/list":
          return reply({
            prompts: PROMPTS.map(([name, description]) => ({
              name,
              description,
              arguments: [{ name: "board", description: "the project", required: false }],
            })),
          });
        case "prompts/get": {
          const name = String(params.name ?? "");
          if (!PROMPTS.some(([n]) => n === name)) return fail(-32602, `no prompt ${name}`);
          const skill = await Deno.readTextFile(`${this.cfg.agent.workbenchDir}/knowhow/skills/${name}/SKILL.md`);
          const board = String((params.arguments as Json | undefined)?.board ?? "");
          const body = skill.replace(/^---\n[\s\S]*?\n---\n/, "");
          return reply({
            description: PROMPTS.find(([n]) => n === name)![1],
            messages: [{
              role: "user",
              content: {
                type: "text",
                text: `Follow this playbook${board ? ` for the board ${board}` : ""} with the faezor tools ` +
                  `(boards/<board> is the project's board folder):\n\n${body}`,
              },
            }],
          });
        }
        default:
          return fail(-32601, `method not found: ${m.method}`);
      }
    } catch (e) {
      return fail(-32603, e instanceof Error ? e.message : String(e));
    }
  }

  // ---------- tools

  async call(name: string, a: Json): Promise<ToolResult> {
    const board = typeof a.board === "string" ? a.board.trim() : "";
    if (board && !(await this.projects.get(board))) {
      return text(`No project "${board}". list_projects shows them; create_project makes one.`, true);
    }
    let r: ToolResult;
    try {
      const k = NEEDS_KICAD.has(name) ? await kicad(this.cfg.agent.workbenchDir) : null;
      r = k && !k.ok ? text(kicadMissingText(k), true) : await this.dispatch(name, board, a);
    } catch (e) {
      r = text(e instanceof Error ? e.message : String(e), true);
    }
    // a background job: followed until it ends, then the board is saved as a version
    const job = board && !r.isError ? jobOf(r) : null;
    if (job) this.watch(job, { board, tool: name, label: jobLabel(name, a) });
    return r;
  }

  private async dispatch(name: string, board: string, a: Json): Promise<ToolResult> {
    switch (name) {
      case "list_projects": {
        const list = await this.projects.list();
        return ok(
          await Promise.all(list.map(async (p) => ({
            id: p.id,
            title: p.title,
            summary: p.summary,
            stage: p.stage,
            versions: (await listVersions(this.cfg, p.id).catch(() => [])).length,
          }))),
        );
      }
      case "create_project": {
        const p = await this.projects.create(String(a.title ?? ""), String(a.request ?? ""));
        return ok({
          board: p.id,
          folder: `boards/${p.id}`,
          next: "read_doc('rules') and follow it for this board.",
        });
      }
    }
    // the workbench's tools without a board (read_doc, the job tools, list_boards) go straight through
    const own = OWN_TOOLS.has(name) || BOX_TOOLS.has(name);
    if (!own) return await this.workbench.call(name, a);
    if (!board) return text("board is required (list_projects shows the projects)", true);
    switch (name) {
      case "project_status": {
        const p = await this.projects.refresh(board);
        const b = boardDir(this.cfg, board);
        const versions = await listVersions(this.cfg, board).catch(() => []);
        return ok({
          board,
          title: p.title,
          stage: p.stage,
          outputs: (await listArtifacts(b)).map((x) => x.path),
          checks: await readChecks(b),
          versions: versions.length,
          latest: versions.at(-1)?.subject ?? null,
          jobs: this.jobsOf(board),
        });
      }
      case "save_version": {
        const msg = String(a.message ?? "").trim().split("\n")[0].slice(0, 200) || "Update";
        const sha = await commit(this.cfg, board, GIT_AUTHOR_FAEZOR, `Design run: ${msg}`);
        await this.projects.refresh(board);
        return ok(sha ? `Saved as a new version (${sha.slice(0, 8)}).` : "Nothing changed since the last version.");
      }
      case "list_versions": {
        const vs = await listVersions(this.cfg, board);
        return ok(vs.map((v) => ({
          version: v.n,
          at: new Date(v.at).toISOString(),
          message: v.subject,
          files_changed: v.files,
          drc: v.drc,
          checks: v.checks,
        })));
      }
      case "restore_version": {
        const r = await restoreVersion(this.cfg, this.projects, board, Number(a.version));
        return ok(`Restored v${r.from}: the board's files are those of v${r.from} again, saved as v${r.n}.`);
      }
    }
    return await this.box.call(name, board, a);
  }

  // ---------- background jobs: followed until they end

  private watch(job: string, w: Watch) {
    this.watches.set(job, w);
    this.watchTimer ??= setInterval(() => this.poll().catch((e) => console.error(`[mcp] jobs: ${e}`)), 2000);
  }

  private polling = false;
  private async poll() {
    if (this.polling) return;
    this.polling = true;
    try {
      for (const [job, w] of [...this.watches]) {
        const r = await this.workbench.call("job_status", { job, wait_s: 0 });
        let st: Json;
        try {
          st = JSON.parse(Workbench.text(r));
        } catch {
          continue;
        }
        if (String(st.state ?? "") === "running") continue;
        this.watches.delete(job);
        if (SAVING_JOBS.has(w.tool) || w.tool === "check_board" || w.tool === "promote_run") {
          await commit(this.cfg, w.board, GIT_AUTHOR_FAEZOR, `Design run: ${w.label}`).catch((e) =>
            console.error(`[mcp] ${w.board}: version after ${w.label}: ${e}`)
          );
          await this.projects.refresh(w.board).catch(() => {});
        }
      }
    } finally {
      this.polling = false;
      if (!this.watches.size && this.watchTimer !== null) {
        clearInterval(this.watchTimer);
        this.watchTimer = null;
      }
    }
  }

  /** the agent's background jobs on a board that are still running */
  jobsOf(board: string): Array<{ id: string; what: string }> {
    return [...this.watches.entries()].filter(([, w]) => w.board === board).map(([id, w]) => ({ id, what: w.label }));
  }

  stop() {
    this.workbench.stop();
    if (this.watchTimer !== null) clearInterval(this.watchTimer);
  }
}

function rpcError(id: unknown, code: number, message: string, status: number): Response {
  return new Response(JSON.stringify({ jsonrpc: "2.0", id, error: { code, message } }), {
    status,
    headers: { "content-type": "application/json" },
  });
}

/** the job id in a workbench tool's answer ({"job": "...", ...}) */
function jobOf(r: ToolResult): string | null {
  const s = r.structuredContent as Json | undefined;
  if (s && typeof s.job === "string") return s.job;
  try {
    const o = JSON.parse(Workbench.text(r));
    return typeof o?.job === "string" ? o.job : null;
  } catch {
    return null;
  }
}

const JOB_LABELS: Record<string, string> = {
  place_board: "Placement",
  route_board: "Routing",
  check_board: "Verification gate",
  release_board: "Order files",
  run_in_workspace: "KiCad step",
  jlc_3d_models: "JLC 3D models",
};
/** one line, at most `max` characters */
function short(s: string, max: number): string {
  const t = s.replace(/\s+/g, " ").trim();
  return t.length > max ? t.slice(0, max - 1) + "…" : t;
}
function jobLabel(tool: string, a: Json): string {
  const base = JOB_LABELS[tool] ?? tool.replace(/_/g, " ");
  if (tool === "route_board" && a.tag) return `${base} ${a.tag}`;
  if (tool === "run_in_workspace" && a.command) return `${base}: ${short(String(a.command), 60)}`;
  return base;
}
