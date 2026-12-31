// faezor-pcb's server end to end, in-process: the Host and Origin checks, the MCP endpoint (its own tools;
// the workbench's Python tools when they are installed), versions and a restore, and the file tools' limits. Runs on a
// temporary data and boards folder.

import { assert, assertEquals, assertMatch } from "@std/assert";

// not under /tmp: the agent may write anywhere in /tmp, so boards there would hide the "no way out of the board" checks
const tmp = await Deno.makeTempDir({ dir: Deno.env.get("HOME") ?? ".", prefix: ".faezor-test-" });
const wb = new URL("../..", import.meta.url).pathname.replace(/\/$/, "");
Deno.env.set("DATA_DIR", `${tmp}/data`);
Deno.env.set("BOARDS_DIR", `${tmp}/boards`);
Deno.env.set("WORKBENCH_DIR", wb);
Deno.env.set("PORT", "8470");
Deno.env.set("FAEZOR_SEED_EXAMPLES", "0");
// the workbench's Python tools are optional here (CI has no KiCad): a Python that does not exist leaves them out
if (!Deno.env.get("FAEZOR_TEST_PYTHON")) Deno.env.set("PYTHON", "python3-not-installed");
const { handler } = await import("../main.ts");

const ORIGIN = "http://127.0.0.1:8470";
async function req(path: string, init: RequestInit & { json?: unknown } = {}) {
  const headers = new Headers(init.headers);
  if (!headers.has("host")) headers.set("host", "127.0.0.1:8470");
  if (init.json !== undefined) {
    headers.set("content-type", "application/json");
    init.body = JSON.stringify(init.json);
    init.method ??= "POST";
  }
  return await handler(new Request(`${ORIGIN}${path}`, { ...init, headers }));
}
let rpcId = 0;
async function tool(name: string, args: Record<string, unknown> = {}) {
  const r = await req("/mcp", {
    json: { jsonrpc: "2.0", id: ++rpcId, method: "tools/call", params: { name, arguments: args } },
  });
  const body = await r.json();
  const res = body.result as { content: Array<{ text?: string }>; isError?: boolean };
  return { text: res.content.map((c) => c.text ?? "").join("\n"), error: !!res.isError };
}

Deno.test("only its own host name, and no cross-origin browser requests", async () => {
  assertEquals((await req("/", { headers: { host: "evil.example" } })).status, 421);
  assertEquals((await req("/mcp", { headers: { host: "attacker.test:8470" }, json: {} })).status, 421);
  const r = await req("/mcp", { json: {}, headers: { origin: "https://evil.example" } });
  assertEquals(r.status, 403);
  assertEquals((await req("/health")).status, 200);
});

Deno.test("an MCP server and nothing else: no pages, no page API", async () => {
  const root = await req("/");
  assertEquals(root.headers.get("content-type"), "text/plain; charset=utf-8");
  assertMatch(await root.text(), /connect your agent to http:\/\/127\.0\.0\.1:8470\/mcp/);
  for (const p of ["/connect", "/p/usb-uart", "/static/css/app.css", "/api/projects"]) {
    const r = await req(p);
    assertEquals(r.status, 404, p);
    await r.body?.cancel();
  }
  assertEquals((await req("/mcp")).status, 405);
});

Deno.test("MCP: initialize, tools, the guide as resources and prompts", async () => {
  const init = await (await req("/mcp", {
    json: { jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: "2025-06-18", capabilities: {} } },
  })).json();
  assertEquals(init.result.serverInfo.name, "faezor");
  assertMatch(init.result.instructions, /read_doc\('rules'\)/);
  const tools = await (await req("/mcp", { json: { jsonrpc: "2.0", id: 2, method: "tools/list" } })).json();
  const names = tools.result.tools.map((t: { name: string }) => t.name);
  for (const n of ["create_project", "project_status", "bash", "write_file", "save_version", "restore_version"]) {
    assert(names.includes(n), n);
  }
  // questions are the agent's own business (its client has a form or a chat for them)
  for (const n of ["ask_user", "request_documents", "answer_questions", "wait_for_user", "progress"]) {
    assert(!names.includes(n), n);
  }
  const res = await (await req("/mcp", {
    json: { jsonrpc: "2.0", id: 3, method: "resources/read", params: { uri: "faezor://knowhow/rules" } },
  })).json();
  assertMatch(res.result.contents[0].text, /Designing a board with faezor/);
  const pr = await (await req("/mcp", {
    json: { jsonrpc: "2.0", id: 4, method: "prompts/get", params: { name: "route-board" } },
  })).json();
  assertMatch(pr.result.messages[0].content.text, /pcbr/);
  // a notification gets no answer
  assertEquals((await req("/mcp", { json: { jsonrpc: "2.0", method: "notifications/initialized" } })).status, 202);
});

Deno.test("a project: files inside the board only, versions and a restore", async () => {
  const c = await tool("create_project", { title: "Test Board", request: "A tiny test board." });
  assert(!c.error, c.text);
  const id = JSON.parse(c.text).board as string;
  assertEquals(id, "test-board");
  assertMatch(await Deno.readTextFile(`${tmp}/boards/${id}/README.md`), /A tiny test board\./);

  assert((await tool("write_file", { board: id, path: "tools/x.py", content: "x" })).error);
  assert((await tool("write_file", { board: id, path: `boards/${id}/../other/x.txt`, content: "x" })).error);
  assert(!(await tool("write_file", { board: id, path: `boards/${id}/notes.md`, content: "one" })).error);
  assertMatch((await tool("save_version", { board: id, message: "Notes" })).text, /Saved as a new version/);
  assert(!(await tool("write_file", { board: id, path: `boards/${id}/notes.md`, content: "two" })).error);
  await tool("save_version", { board: id, message: "Notes, again" });
  const vs = JSON.parse((await tool("list_versions", { board: id })).text);
  assertEquals(vs.length, 3);
  assertMatch((await tool("restore_version", { board: id, version: 2 })).text, /Restored v2.*saved as v4/);
  assertEquals(await Deno.readTextFile(`${tmp}/boards/${id}/notes.md`), "one");
  assertEquals(JSON.parse((await tool("project_status", { board: id })).text).versions, 4);

  // the title is the board's own project.json's; a deleted folder is gone, and its name is not given out again
  await tool("write_file", { board: id, path: `boards/${id}/project.json`, content: '{"title": "Renamed"}' });
  await tool("save_version", { board: id, message: "A new title" });
  const titles = async () => JSON.parse((await tool("list_projects")).text).map((p: { title: string }) => p.title);
  assert((await titles()).includes("Renamed"));
  await Deno.remove(`${tmp}/boards/${id}`, { recursive: true });
  assert(!(await titles()).includes("Renamed"));
  assert((await tool("project_status", { board: id })).error);
  assertEquals(JSON.parse((await tool("create_project", { title: "Test Board" })).text).board, "test-board-2");
});

Deno.test("a board folder copied in by hand is adopted", async () => {
  await Deno.mkdir(`${tmp}/boards/copied-in`, { recursive: true });
  await Deno.writeTextFile(`${tmp}/boards/copied-in/project.json`, JSON.stringify({ title: "Copied in" }));
  const list = JSON.parse((await tool("list_projects")).text);
  assert(list.some((p: { id: string; title: string }) => p.id === "copied-in" && p.title === "Copied in"));
});

Deno.test("a fresh installation gets the example boards once; a deleted one does not come back", async () => {
  const { Projects } = await import("../src/projects.ts");
  const root = `${tmp}/seed`;
  const cfg = { ...(await import("../src/config.ts")).config(), dataDir: `${root}/data`, boardsDir: `${root}/boards` };
  const ex = `${root}/examples`;
  for (const name of ["alpha", "beta"]) {
    await Deno.mkdir(`${ex}/${name}/run/state`, { recursive: true });
    await Deno.writeTextFile(`${ex}/${name}/project.json`, JSON.stringify({ title: `Board ${name}` }));
  }
  const projects = new Projects(cfg);
  assertEquals(await projects.seedExamples(ex), ["alpha", "beta"]);
  assertEquals((await projects.list()).map((p) => p.title).sort(), ["Board alpha", "Board beta"]);
  await Deno.remove(`${root}/boards/alpha`, { recursive: true });
  // a newer version brings another example: only that one arrives
  await Deno.mkdir(`${ex}/gamma`, { recursive: true });
  await Deno.writeTextFile(`${ex}/gamma/project.json`, JSON.stringify({ title: "Board gamma" }));
  assertEquals(await projects.seedExamples(ex), ["gamma"]);
  assertEquals((await projects.list()).map((p) => p.id).sort(), ["beta", "gamma"]);
});

Deno.test({
  name: "cleanup",
  sanitizeOps: false,
  sanitizeResources: false,
  fn: async () => {
    await Deno.remove(tmp, { recursive: true });
  },
});
