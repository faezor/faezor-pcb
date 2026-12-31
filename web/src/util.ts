// Small helpers shared by the server, the job runner and the MCP bridge. No third-party code.

const enc = new TextEncoder();

export function b64url(bytes: Uint8Array): string {
  let s = "";
  for (const b of bytes) s += String.fromCharCode(b);
  return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

export function b64(bytes: Uint8Array): string {
  let s = "";
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) s += String.fromCharCode(...bytes.subarray(i, i + chunk));
  return btoa(s);
}

export function fromB64(s: string): Uint8Array {
  const bin = atob(s.replace(/-/g, "+").replace(/_/g, "/"));
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

export function randomBytes(n: number): Uint8Array {
  return crypto.getRandomValues(new Uint8Array(n));
}

/** an unguessable secret for links and cookies (256 bit) */
export function newToken(): string {
  return b64url(randomBytes(32));
}

const ALPHA = "0123456789abcdefghijklmnopqrstuvwxyz";

let lastStamp = 0;

/** the time in milliseconds, never the same twice in this process: a call in the same millisecond as the one before
 * gets the next number, so what is stamped with it keeps the order it was made in */
export function stamp(): number {
  lastStamp = Math.max(Date.now(), lastStamp + 1);
  return lastStamp;
}

/** time-sortable id: 9 chars of base36 stamps (see stamp) + 8 random chars. Ids made by one process sort in the order
 * they were made, also within one millisecond (the random part alone would not keep that order) */
export function newId(prefix = ""): string {
  const t = stamp().toString(36).padStart(9, "0");
  let r = "";
  for (const b of randomBytes(8)) r += ALPHA[b % 36];
  return prefix + t + r;
}

export async function sha256(text: string): Promise<string> {
  const d = await crypto.subtle.digest("SHA-256", enc.encode(text));
  return b64url(new Uint8Array(d));
}

export function timingSafeEqual(a: Uint8Array, b: Uint8Array): boolean {
  if (a.length !== b.length) return false;
  let r = 0;
  for (let i = 0; i < a.length; i++) r |= a[i] ^ b[i];
  return r === 0;
}

export function normEmail(email: string): string {
  return email.trim().toLowerCase();
}

export function validEmail(email: string): boolean {
  return email.length <= 254 && /^[^\s@<>()",;:]+@[^\s@<>()",;:]+\.[a-z]{2,}$/i.test(email);
}

// ---------- HTML

const ESC: Record<string, string> = { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" };

export function esc(v: unknown): string {
  return String(v ?? "").replace(/[&<>"']/g, (c) => ESC[c]);
}

/** HTML that is already safe (produced by html`` or trusted constants) */
export class Safe {
  constructor(readonly value: string) {}
  toString() {
    return this.value;
  }
}

export const raw = (s: string) => new Safe(s);

/** a whole HTML document (views/layout.ts page(), and the few frames that write their own <html>): what an HTML
 * response carries. A fragment is not one - main.ts's page() takes only a Doc, so a view that forgets its layout fails
 * the type check instead of shipping a page without styles (2026-10-27: /app/new for free accounts) */
export class Doc extends Safe {
  readonly #doc = true;
  /** the brand is checked by the compiler; this keeps the linter from calling it unused */
  get isDoc() {
    return this.#doc;
  }
}

export const doc = (s: Safe | string) => new Doc(String(s));

function part(v: unknown): string {
  if (v instanceof Safe) return v.value;
  if (Array.isArray(v)) return v.map(part).join("");
  if (v === false || v === null || v === undefined) return "";
  return esc(v);
}

/** tagged template: interpolations are escaped unless they are Safe (or arrays of Safe) */
export function html(strings: TemplateStringsArray, ...vals: unknown[]): Safe {
  let out = strings[0];
  for (let i = 0; i < vals.length; i++) out += part(vals[i]) + strings[i + 1];
  return new Safe(out);
}

// ---------- HTTP

export function json(data: unknown, status = 200, headers: HeadersInit = {}): Response {
  return new Response(JSON.stringify(data), {
    status,
    headers: { "content-type": "application/json; charset=utf-8", "cache-control": "no-store", ...headers },
  });
}

export function htmlResponse(body: Safe | string, status = 200, headers: HeadersInit = {}): Response {
  // a view that writes its own doctype (the World's frame) gets one, not two
  const text = String(body).replace(/^\s*<!doctype html>/i, "");
  // fail loudly: a fragment without its layout renders as an unstyled page (no head, no styles, no scripts)
  if (!/^\s*<html[\s>]/i.test(text)) {
    throw new Error(`htmlResponse: not a whole document (a view returned a fragment without its layout): ${
      text.trim().slice(0, 80)
    }`);
  }
  return new Response("<!doctype html>" + text, {
    status,
    headers: { "content-type": "text/html; charset=utf-8", "cache-control": "no-store", ...headers },
  });
}

export function redirect(location: string, status = 303, headers: HeadersInit = {}): Response {
  return new Response(null, { status, headers: { location, ...headers } });
}

export class HttpError extends Error {
  constructor(readonly status: number, message: string, readonly code = "error") {
    super(message);
  }
}

export function getCookie(req: Request, name: string): string | null {
  const h = req.headers.get("cookie");
  if (!h) return null;
  for (const p of h.split(";")) {
    const i = p.indexOf("=");
    if (i < 0) continue;
    if (p.slice(0, i).trim() === name) return decodeURIComponent(p.slice(i + 1).trim());
  }
  return null;
}

export async function readJson<T = Record<string, unknown>>(req: Request, max = 64 * 1024): Promise<T> {
  const len = Number(req.headers.get("content-length") ?? "0");
  if (len > max) throw new HttpError(413, "Request too large");
  const text = await req.text();
  if (text.length > max) throw new HttpError(413, "Request too large");
  try {
    return JSON.parse(text || "{}") as T;
  } catch {
    throw new HttpError(400, "Invalid JSON");
  }
}

export function str(v: unknown, max = 10_000): string {
  if (typeof v !== "string") return "";
  return v.slice(0, max);
}

// ---------- misc

/** a same-origin path for redirects after sign-in, else the fallback (no //host, backslashes, control chars) */
export function safeNext(next: unknown, base: string, fallback = "/app"): string {
  if (typeof next !== "string" || !next.startsWith("/") || next.startsWith("//")) return fallback;
  // deno-lint-ignore no-control-regex
  if (/[\\\x00-\x1f\x7f]/.test(next)) return fallback;
  try {
    const u = new URL(next, base);
    if (u.origin !== new URL(base).origin) return fallback;
    return u.pathname + u.search + u.hash;
  } catch {
    return fallback;
  }
}

export function slugify(text: string, max = 40): string {
  const s = text.toLowerCase().normalize("NFKD").replace(/[̀-ͯ]/g, "").replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "").slice(0, max).replace(/-+$/, "");
  return s || "board";
}

const STOP = new Set(
  "a an the that which with for to of and or in on at by from into my our your this these it is are be pcb board design new"
    .split(" "),
);

/** a short folder name from a title: its first meaningful words ("Drop-in adapter PCB that replaces ..." ->
 * drop-in-adapter-replaces-...) */
export function boardSlug(title: string, words = 4): string {
  const w = title.split(/\s+/).map((x) => slugify(x, 40)).filter((x) => x && x !== "board" && !STOP.has(x));
  return slugify(w.slice(0, words).join("-"), 40);
}

export function humanBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / 1024 / 1024).toFixed(1)} MB`;
}

export function ago(ms: number, now = Date.now()): string {
  const s = Math.max(0, Math.round((now - ms) / 1000));
  if (s < 60) return "just now";
  const m = Math.round(s / 60);
  if (m < 60) return `${m} min ago`;
  const h = Math.round(m / 60);
  if (h < 48) return `${h} h ago`;
  return `${Math.round(h / 24)} days ago`;
}

export function duration(ms: number): string {
  const s = Math.round(ms / 1000);
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}m ${s % 60}s`;
  return `${Math.floor(m / 60)}h ${m % 60}m`;
}

export const MIME: Record<string, string> = {
  html: "text/html; charset=utf-8",
  css: "text/css; charset=utf-8",
  js: "text/javascript; charset=utf-8",
  mjs: "text/javascript; charset=utf-8",
  json: "application/json",
  jsonl: "text/plain; charset=utf-8",
  svg: "image/svg+xml",
  png: "image/png",
  jpg: "image/jpeg",
  jpeg: "image/jpeg",
  webp: "image/webp",
  gif: "image/gif",
  ico: "image/x-icon",
  woff2: "font/woff2",
  wasm: "application/wasm",
  glb: "model/gltf-binary",
  pdf: "application/pdf",
  zip: "application/zip",
  csv: "text/csv; charset=utf-8",
  txt: "text/plain; charset=utf-8",
  md: "text/plain; charset=utf-8",
  yaml: "text/plain; charset=utf-8",
  yml: "text/plain; charset=utf-8",
  rpt: "text/plain; charset=utf-8",
  kicad_pcb: "text/plain; charset=utf-8",
  kicad_sch: "text/plain; charset=utf-8",
  kicad_pro: "text/plain; charset=utf-8",
  step: "model/step",
};

export function mimeOf(path: string): string {
  const ext = path.toLowerCase().split(".").pop() ?? "";
  return MIME[ext] ?? "application/octet-stream";
}

/** resolve `rel` inside `root`; null when it escapes (also through symlinks) or does not exist */
export async function safeJoin(root: string, rel: string): Promise<string | null> {
  if (rel.includes("\0")) return null;
  const parts = rel.split("/").filter((p) => p && p !== ".");
  if (parts.some((p) => p === "..")) return null;
  try {
    const realRoot = await Deno.realPath(root);
    const full = await Deno.realPath(`${realRoot}/${parts.join("/")}`);
    if (full !== realRoot && !full.startsWith(realRoot + "/")) return null;
    return full;
  } catch {
    return null;
  }
}
