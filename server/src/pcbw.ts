// The workbench's own MCP server (tools/pcbw_mcp.py: boards, nets, pictures, DRC, placement, routing, the gate, the
// release, jobs) as a child process, spoken to over stdio (JSON-RPC, one message per line). faezor-pcb's
// MCP endpoint (src/mcp.ts) offers its tools as its own. Started on first use, started again when it exits.

type Json = Record<string, unknown>;

export interface McpTool {
  name: string;
  description?: string;
  inputSchema: Json;
  annotations?: Json;
}

export interface ToolResult {
  content: Array<Json>;
  isError?: boolean;
  structuredContent?: unknown;
}

export class Workbench {
  private proc: Deno.ChildProcess | null = null;
  private writer: WritableStreamDefaultWriter<Uint8Array> | null = null;
  private next = 1;
  private waiting = new Map<number, { ok: (v: Json) => void; fail: (e: Error) => void }>();
  private ready: Promise<void> | null = null;
  private tools: McpTool[] = [];

  constructor(private workbenchDir: string, private python: string, private env: Record<string, string> = {}) {}

  private start(): Promise<void> {
    this.ready ??= (async () => {
      const proc = new Deno.Command(this.python, {
        args: [`${this.workbenchDir}/tools/pcbw_mcp.py`],
        cwd: this.workbenchDir,
        env: { PYTHONUNBUFFERED: "1", ...this.env },
        stdin: "piped",
        stdout: "piped",
        stderr: "inherit",
      }).spawn();
      this.proc = proc;
      this.writer = proc.stdin.getWriter();
      this.read(proc);
      proc.status.then((s) => {
        if (this.proc !== proc) return;
        console.error(`[workbench] tools/pcbw_mcp.py exited (${s.code}); it starts again on the next call`);
        this.proc = null;
        this.writer = null;
        this.ready = null;
        for (const w of this.waiting.values()) w.fail(new Error("the workbench's MCP server stopped"));
        this.waiting.clear();
      });
      await this.request("initialize", {
        protocolVersion: "2025-06-18",
        capabilities: {},
        clientInfo: { name: "faezor-pcb", version: "1" },
      });
      await this.notify("notifications/initialized");
      this.tools = ((await this.request("tools/list", {})).tools ?? []) as McpTool[];
    })().catch((e) => {
      this.ready = null;
      throw e;
    });
    return this.ready;
  }

  private async read(proc: Deno.ChildProcess) {
    const dec = new TextDecoder();
    let buf = "";
    for await (const chunk of proc.stdout) {
      buf += dec.decode(chunk, { stream: true });
      let nl;
      while ((nl = buf.indexOf("\n")) >= 0) {
        const line = buf.slice(0, nl).trim();
        buf = buf.slice(nl + 1);
        if (!line) continue;
        let m: Json;
        try {
          m = JSON.parse(line);
        } catch {
          continue;
        }
        const w = typeof m.id === "number" ? this.waiting.get(m.id) : undefined;
        if (!w) continue;
        this.waiting.delete(m.id as number);
        if (m.error) w.fail(new Error(String((m.error as Json).message ?? "workbench error")));
        else w.ok((m.result ?? {}) as Json);
      }
    }
  }

  private async send(msg: Json) {
    if (!this.writer) throw new Error("the workbench's MCP server is not running");
    await this.writer.write(new TextEncoder().encode(JSON.stringify(msg) + "\n"));
  }

  private request(method: string, params: Json): Promise<Json> {
    const id = this.next++;
    const p = new Promise<Json>((ok, fail) => this.waiting.set(id, { ok, fail }));
    this.send({ jsonrpc: "2.0", id, method, params }).catch((e) => {
      this.waiting.get(id)?.fail(e);
      this.waiting.delete(id);
    });
    return p;
  }

  private notify(method: string) {
    return this.send({ jsonrpc: "2.0", method });
  }

  async list(): Promise<McpTool[]> {
    await this.start();
    return this.tools;
  }

  async call(name: string, args: Json): Promise<ToolResult> {
    await this.start();
    return (await this.request("tools/call", { name, arguments: args })) as unknown as ToolResult;
  }

  /** the text of a tool's result (the JSON its tools return come as one text item) */
  static text(r: ToolResult): string {
    return r.content.filter((c) => c.type === "text").map((c) => String(c.text ?? "")).join("\n");
  }

  stop() {
    const p = this.proc;
    this.proc = null;
    this.ready = null;
    try {
      p?.kill("SIGTERM");
    } catch { /* gone */ }
  }
}
