// faezor-pcb: the local MCP server. One user, no accounts, no web pages: the user's own agent (Claude Code, Codex, Cursor,
// VS Code, ...) connects to /mcp (src/mcp.ts) and works on the boards in BOARDS_DIR, which are plain KiCad projects.
//
//   deno task start        (deno.json; settings: src/config.ts)
//
// Safe by default: it listens on 127.0.0.1, and answers only requests whose Host is its own (DNS rebinding) and whose
// Origin, when a browser sends one, is its own too. Hosted on a server, it belongs behind a reverse proxy that signs
// people in (docs/hosting.md): there is nothing here that would.

import { config } from "./src/config.ts";
import { Projects } from "./src/projects.ts";
import { McpServer } from "./src/mcp.ts";
import { kicad, kicadMissingText } from "./src/kicad.ts";
import { json } from "../web/src/util.ts";

const cfg = config();

// Tools inherit the image binaries or the builds from scripts/build.sh.
for (
  const [key, rel] of [["PCBR_BIN", "pcbr/target/release/pcbr"], [
    "PCBPLACE",
    "placer/target/release/pcbplace",
  ]]
) {
  const p = `${cfg.agent.workbenchDir}/${rel}`;
  if (!Deno.env.get(key) && await Deno.stat(p).then((s) => s.isFile, () => false)) Deno.env.set(key, p);
  if (!Deno.env.get(key)) {
    console.warn(`[faezor] ${key} is not set and ${rel} is not built: scripts/build.sh builds it`);
  }
}
Deno.env.set("PCB_REMOTE", "");
Deno.env.set("PCB_KICAD", "ws");
const projects = new Projects(cfg);
const mcp = new McpServer(cfg, projects, Deno.env.toObject());

kicad(cfg.agent.workbenchDir).then((k) => {
  if (!k.ok) console.warn(`[kicad] ${kicadMissingText(k)}`);
}).catch((e) => console.error(`[kicad] ${e}`));
// a fresh installation starts with the workbench's example boards as projects
if (Deno.env.get("FAEZOR_SEED_EXAMPLES") !== "0") {
  projects.seedExamples(`${cfg.agent.workbenchDir}/examples`).then((added) => {
    if (added.length) console.log(`[examples] ${added.length} example boards added as projects: ${added.join(", ")}`);
  }).catch((e) => console.error(`[examples] ${e}`));
}

/** DNS rebinding: a page of another site that resolves its own name to this machine must get nothing */
function hostAllowed(req: Request): boolean {
  const host = (req.headers.get("host") ?? "").toLowerCase();
  return cfg.allowedHosts.includes(host);
}
function originAllowed(req: Request): boolean {
  const o = req.headers.get("origin");
  if (!o) return true;
  try {
    return cfg.allowedHosts.includes(new URL(o).host.toLowerCase());
  } catch {
    return false;
  }
}

const plain = (t: string, status = 200) =>
  new Response(t, {
    status,
    headers: { "content-type": "text/plain; charset=utf-8", "x-content-type-options": "nosniff" },
  });

async function handler(req: Request): Promise<Response> {
  if (!hostAllowed(req)) return plain("This server answers only to its own address (PUBLIC_URL, ALLOWED_HOSTS).", 421);
  if (!originAllowed(req)) return plain("Cross-origin requests are not allowed.", 403);
  const path = new URL(req.url).pathname;
  try {
    if (path === "/mcp") return await mcp.handle(req);
    if (path === "/health") return json({ ok: true });
    if (path === "/") return plain(`faezor-pcb is an MCP server: connect your agent to ${cfg.publicUrl}/mcp\n`);
    return plain("Not found", 404);
  } catch (e) {
    console.error(e);
    return json({ ok: false, error: "Something went wrong on the server." }, 500);
  }
}

if (import.meta.main) {
  Deno.serve({
    port: cfg.port,
    hostname: cfg.hostname,
    onListen: () => {
      console.log(`faezor-pcb: MCP endpoint for your agent: ${cfg.publicUrl}/mcp`);
      console.log(`  listening on ${cfg.hostname}:${cfg.port}   boards: ${cfg.boardsDir}   data: ${cfg.dataDir}`);
    },
  }, handler);
  for (const s of ["SIGINT", "SIGTERM"] as const) {
    Deno.addSignalListener(s, () => {
      mcp.stop();
      Deno.exit(0);
    });
  }
}

export { handler };
