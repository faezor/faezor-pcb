// The MCP endpoint over stdio, for clients that only start a command: every line from stdin goes to the server's
// /mcp (Streamable HTTP), every answer comes back as a line. In the container: `faezor-mcp` (docker exec -i faezor
// faezor-mcp); elsewhere: deno run --allow-net stdio.ts [http://127.0.0.1:8470/mcp]

const url = Deno.args[0] ?? Deno.env.get("FAEZOR_MCP_URL") ?? "http://127.0.0.1:8470/mcp";
const enc = new TextEncoder();
const dec = new TextDecoder();
const out = Deno.stdout.writable.getWriter();
let buf = "";
let chain = Promise.resolve();

async function forward(line: string) {
  let id: unknown = null;
  try {
    id = JSON.parse(line)?.id ?? null;
  } catch { /* the server answers a parse error */ }
  try {
    const r = await fetch(url, {
      method: "POST",
      headers: { "content-type": "application/json", accept: "application/json, text/event-stream" },
      body: line,
    });
    const text = await r.text();
    if (text.trim()) await out.write(enc.encode(text.trim().replace(/\n/g, " ") + "\n"));
  } catch (e) {
    if (id !== null) {
      const err = { jsonrpc: "2.0", id, error: { code: -32000, message: `faezor is not reachable at ${url}: ${e}` } };
      await out.write(enc.encode(JSON.stringify(err) + "\n"));
    }
  }
}

for await (const chunk of Deno.stdin.readable) {
  buf += dec.decode(chunk, { stream: true });
  let nl;
  while ((nl = buf.indexOf("\n")) >= 0) {
    const line = buf.slice(0, nl).trim();
    buf = buf.slice(nl + 1);
    // each call runs at once (a long one must not hold up a ping); answers carry their call's id
    if (line) {
      const p = forward(line);
      chain = chain.then(() => p);
    }
  }
}
await chain;
