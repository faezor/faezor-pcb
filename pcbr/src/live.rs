//! Shared live-view writer for pcbr and pcbplace. Checkpoints include the complete
//! board state for late joiners and operations for an already connected viewer.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

/// seconds between checkpoints
pub const PERIOD: f64 = 2.5;
/// a checkpoint at a stage end: at least this long after the one before
pub const MIN_GAP: f64 = 0.3;
/// the whole state in every KEY_EVERY-th checkpoint
pub const KEY_EVERY: u64 = 8;
/// what a run directory keeps (whole stretches from a full state on are dropped from the front past these)
pub const KEEP_BYTES: u64 = 16 << 20;
pub const KEEP_FILES: usize = 400;
/// run directories kept side by side (the oldest go when a new run starts)
pub const KEEP_RUNS: usize = 12;
/// head.json's "updated" is renewed this often while nothing new is written (the run is alive)
pub const BEAT: f64 = 5.0;

/// one checkpoint for the writer thread: `body` formats it (on that thread) into the string it gets
pub struct Chunk {
    pub key: bool,
    pub done: bool,
    /// the stats as JSON (an object)
    pub stats: String,
    pub body: Box<dyn FnOnce(&mut String) + Send>,
}

struct Job {
    seq: u64,
    t: f64,
    chunk: Chunk,
}

struct Shared {
    slot: Mutex<Option<Job>>,
    cv: Condvar,
    idle: AtomicBool,
}

/// file names this module writes (a run directory is cleared and pruned by these only)
fn ours(name: &str) -> bool {
    name == "base.json"
        || name == "head.json"
        || name.ends_with(".tmp")
        || (name.starts_with('k')
            && name.ends_with(".json")
            && name[1..name.len() - 5].bytes().all(|c| c.is_ascii_digit()))
}

fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)
}

fn epoch_s() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// the writer side, the same for every engine: numbering, timing, the writer thread, retention
pub struct Writer {
    dir: PathBuf,
    head: String,
    t0: Instant,
    last: Option<Instant>,
    seq: u64,
    shared: Arc<Shared>,
    #[cfg(not(target_family = "wasm"))]
    thread: Option<std::thread::JoinHandle<WriterState>>,
    #[cfg(target_family = "wasm")]
    state: WriterState,
    /// seconds spent on the engine's thread (capture and hand-over)
    pub spent: f64,
}

/// the writer thread's own state: what is on disk
struct WriterState {
    dir: PathBuf,
    head: String,
    /// kept checkpoints: (seq, bytes, whole state)
    kept: std::collections::VecDeque<(u64, u64, bool)>,
    bytes: u64,
    last_key: u64,
    written: u64,
    out: String,
    /// the newest head.json without its "updated" time: (before, after) it
    last_head: Option<(String, String)>,
}

impl WriterState {
    fn write(&mut self, j: Job) {
        let Job { seq, t, chunk } = j;
        self.out.clear();
        let _ = write!(
            self.out,
            "{{\"v\":1,\"seq\":{seq},\"t\":{t:.2},\"key\":{},\"done\":{},\"stats\":{},",
            chunk.key, chunk.done, chunk.stats
        );
        (chunk.body)(&mut self.out);
        self.out.push('}');
        let path = self.dir.join(format!("k{seq}.json"));
        if write_atomic(&path, self.out.as_bytes()).is_err() {
            return;
        }
        let n = self.out.len() as u64;
        self.written += n;
        self.kept.push_back((seq, n, chunk.key));
        self.bytes += n;
        if chunk.key {
            self.last_key = seq;
        }
        // retention: whole stretches from a full state on, dropped from the front
        while (self.bytes > KEEP_BYTES || self.kept.len() > KEEP_FILES) && self.kept.iter().skip(1).any(|k| k.2) {
            loop {
                let (s, b, _) = self.kept.pop_front().unwrap();
                self.bytes -= b;
                let _ = std::fs::remove_file(self.dir.join(format!("k{s}.json")));
                if self.kept.front().is_some_and(|k| k.2) {
                    break;
                }
            }
        }
        let first = self.kept.front().map_or(seq, |k| k.0);
        let a = format!(
            "{{{},\"seq\":{seq},\"key\":{},\"first\":{first},\"done\":{},\"t\":{t:.2},",
            self.head, self.last_key, chunk.done
        );
        let b = format!(",\"bytes\":{},\"stats\":{}}}", self.written, chunk.stats);
        self.last_head = Some((a, b));
        self.beat();
    }
    /// head.json again with the time now: the run is alive (a viewer takes a run whose head is old for gone)
    fn beat(&mut self) {
        if let Some((a, b)) = &self.last_head {
            let _ = write_atomic(
                &self.dir.join("head.json"),
                format!("{a}\"updated\":{:.2}{b}", epoch_s()).as_bytes(),
            );
        }
    }
}

impl Writer {
    /// a new run in `dir` (created; our files from an earlier run removed, older run directories next to it pruned);
    /// `base` is the static board as JSON (an object). None when the directory cannot be written.
    pub fn start(dir: &str, kind: &str, engine: &str, base: &str) -> Option<Writer> {
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(&dir).ok()?;
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                if ours(&e.file_name().to_string_lossy()) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        prune_runs(&dir);
        let started = epoch_s();
        #[cfg(not(target_family = "wasm"))]
        let run = format!("{:x}-{:x}", (started * 1000.0) as u64, std::process::id());
        #[cfg(target_family = "wasm")]
        let run = format!("{:x}", (started * 1000.0) as u64);
        let head = format!(
            "\"v\":1,\"kind\":{},\"engine\":{},\"run\":{},\"started\":{started:.2},\"period\":{PERIOD},\"key_every\":{KEY_EVERY}",
            json_str(kind),
            json_str(engine),
            json_str(&run)
        );
        let rest = base.trim().strip_prefix('{').unwrap_or("}").trim_start();
        let b = if rest.starts_with('}') {
            format!("{{{head}}}")
        } else {
            format!("{{{head},{rest}")
        };
        write_atomic(&dir.join("base.json"), b.as_bytes()).ok()?;
        let st = WriterState {
            dir: dir.clone(),
            head: head.clone(),
            kept: Default::default(),
            bytes: 0,
            last_key: 0,
            written: 0,
            out: String::with_capacity(1 << 20),
            last_head: None,
        };
        let shared = Arc::new(Shared {
            slot: Mutex::new(None),
            cv: Condvar::new(),
            idle: AtomicBool::new(true),
        });
        #[cfg(not(target_family = "wasm"))]
        let thread = {
            let sh = shared.clone();
            let mut st = st;
            Some(
                std::thread::Builder::new()
                    .name("live".into())
                    .spawn(move || {
                        loop {
                            let job = {
                                let mut g = sh.slot.lock().unwrap();
                                loop {
                                    if let Some(j) = g.take() {
                                        break j;
                                    }
                                    let (g2, to) =
                                        sh.cv.wait_timeout(g, std::time::Duration::from_secs_f64(BEAT)).unwrap();
                                    g = g2;
                                    if to.timed_out() && g.is_none() {
                                        st.beat();
                                    }
                                }
                            };
                            let done = job.chunk.done;
                            st.write(job);
                            sh.idle.store(true, Ordering::Release);
                            if done {
                                return st;
                            }
                        }
                    })
                    .ok()?,
            )
        };
        Some(Writer {
            dir,
            head,
            t0: Instant::now(),
            last: None,
            seq: 0,
            shared,
            #[cfg(not(target_family = "wasm"))]
            thread,
            #[cfg(target_family = "wasm")]
            state: st,
            spent: 0.0,
        })
    }

    /// seconds since the start
    pub fn t(&self) -> f64 {
        self.t0.elapsed().as_secs_f64()
    }
    /// the writer is free for the next checkpoint
    pub fn idle(&self) -> bool {
        self.shared.idle.load(Ordering::Acquire)
    }
    /// a checkpoint is due: PERIOD seconds since the last (MIN_GAP at a stage end) and the writer is free
    pub fn due(&self, stage_end: bool) -> bool {
        let gap = if stage_end { MIN_GAP } else { PERIOD };
        self.idle() && self.last.is_none_or(|l| l.elapsed().as_secs_f64() >= gap)
    }
    /// wait until the writer is free (a stage end that must be seen now)
    pub fn wait_idle(&self) {
        while !self.idle() {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
    /// the next checkpoint must hold the whole state
    pub fn key_next(&self) -> bool {
        self.seq % KEY_EVERY == 0
    }
    /// hand a checkpoint to the writer (the caller checked `due`, or it is the last one)
    pub fn send(&mut self, chunk: Chunk) {
        self.seq += 1;
        self.last = Some(Instant::now());
        let job = Job {
            seq: self.seq,
            t: self.t(),
            chunk,
        };
        #[cfg(not(target_family = "wasm"))]
        {
            self.shared.idle.store(false, Ordering::Release);
            *self.shared.slot.lock().unwrap() = Some(job);
            self.shared.cv.notify_one();
        }
        #[cfg(target_family = "wasm")]
        self.state.write(job);
    }
    /// the last checkpoint (done), written before this returns; the bytes written in all
    pub fn finish(mut self, mut chunk: Chunk) -> u64 {
        chunk.done = true;
        // wait for the writer to be free (the slot holds one job)
        #[cfg(not(target_family = "wasm"))]
        {
            self.wait_idle();
            self.send(chunk);
            self.thread.take().and_then(|t| t.join().ok()).map_or(0, |s| s.written)
        }
        #[cfg(target_family = "wasm")]
        {
            self.send(chunk);
            self.state.written
        }
    }
    pub fn dir(&self) -> &Path {
        &self.dir
    }
    pub fn head(&self) -> &str {
        &self.head
    }
}

/// run directories next to `dir` beyond the newest KEEP_RUNS (by their head.json): our files removed, then the
/// directory if that leaves it empty
fn prune_runs(dir: &Path) {
    let Some(parent) = dir.parent() else { return };
    let Ok(rd) = std::fs::read_dir(parent) else { return };
    let mut runs: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    for e in rd.flatten() {
        let p = e.path();
        if p == dir || !e.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        if let Ok(m) = std::fs::metadata(p.join("head.json")).and_then(|m| m.modified()) {
            runs.push((m, p));
        }
    }
    runs.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, p) in runs.into_iter().skip(KEEP_RUNS.saturating_sub(1)) {
        if let Ok(rd) = std::fs::read_dir(&p) {
            for e in rd.flatten() {
                if ours(&e.file_name().to_string_lossy()) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        let _ = std::fs::remove_dir(&p);
    }
}

pub fn json_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

/// micrometres
#[inline]
pub fn um(x: f64) -> i32 {
    (x * 1000.0).round() as i32
}

/// ints as a JSON array into `out`
pub fn ints(out: &mut String, v: &[i32]) {
    out.push('[');
    for (k, x) in v.iter().enumerate() {
        if k > 0 {
            out.push(',');
        }
        let _ = write!(out, "{x}");
    }
    out.push(']');
}

/// the static board for base.json: copper layers, outline, pads, fixed copper, zone outlines, the routed nets' names
pub fn base_json(m: &crate::model::Model, names: &[String], rl: &[usize]) -> String {
    let mut out = String::with_capacity(1 << 18);
    let idx: std::collections::HashMap<&str, usize> = names.iter().enumerate().map(|(i, n)| (n.as_str(), i)).collect();
    let net = |n: &str| -> i64 { idx.get(n).map_or(-1, |&i| i as i64) };
    let poly = |out: &mut String, p: &[[f64; 2]]| {
        let v: Vec<i32> = p.iter().flat_map(|q| [um(q[0]), um(q[1])]).collect();
        ints(out, &v);
    };
    out.push_str("{\"layers\":[");
    for (k, l) in m.layers.iter().enumerate() {
        if k > 0 {
            out.push(',');
        }
        out.push_str(&json_str(l));
    }
    out.push_str("],\"route_layers\":");
    ints(&mut out, &rl.iter().map(|&l| l as i32).collect::<Vec<_>>());
    out.push_str(",\"nets\":[");
    for (k, n) in names.iter().enumerate() {
        if k > 0 {
            out.push(',');
        }
        out.push_str(&json_str(n));
    }
    out.push_str("],\"outline\":[");
    for (k, p) in m.outline.iter().enumerate() {
        if k > 0 {
            out.push(',');
        }
        poly(&mut out, p);
    }
    // pads: [net, [layers], [polygon], ...more polygons], drill [x, y, d] for holes
    out.push_str("],\"pads\":[");
    let mut first = true;
    for pd in &m.pads {
        for (layers, polys) in &pd.polys {
            for p in polys {
                if p.len() < 3 {
                    continue;
                }
                if !first {
                    out.push(',');
                }
                first = false;
                let _ = write!(out, "[{},", net(&pd.net));
                ints(&mut out, &layers.iter().map(|&l| l as i32).collect::<Vec<_>>());
                out.push(',');
                poly(&mut out, p);
                out.push(']');
            }
        }
    }
    out.push_str("],\"refs\":[");
    // one label per part: its pads' centre
    let mut parts: Vec<(&str, f64, f64, usize)> = Vec::new();
    for pd in &m.pads {
        match parts.iter_mut().find(|x| x.0 == pd.refdes) {
            Some(x) => {
                x.1 += pd.pos[0];
                x.2 += pd.pos[1];
                x.3 += 1;
            }
            None => parts.push((&pd.refdes, pd.pos[0], pd.pos[1], 1)),
        }
    }
    for (k, (r, x, y, n)) in parts.iter().enumerate() {
        if k > 0 {
            out.push(',');
        }
        let _ = write!(out, "[{},{},{}]", json_str(r), um(x / *n as f64), um(y / *n as f64));
    }
    out.push_str("],\"holes\":");
    let holes: Vec<i32> = m
        .pads
        .iter()
        .filter_map(|p| p.drill.map(|d| [um(p.pos[0]), um(p.pos[1]), um(d[0].min(d[1]))]))
        .flatten()
        .collect();
    ints(&mut out, &holes);
    // fixed tracks [net, layer, x1, y1, x2, y2, w] and vias [net, x, y, d]
    out.push_str(",\"tracks\":[");
    for (k, t) in m.tracks.iter().enumerate() {
        if k > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "[{},{},{},{},{},{},{}]",
            net(&t.0),
            t.1,
            um(t.2),
            um(t.3),
            um(t.4),
            um(t.5),
            um(t.6)
        );
    }
    out.push_str("],\"vias\":[");
    for (k, v) in m.vias.iter().enumerate() {
        if k > 0 {
            out.push(',');
        }
        let _ = write!(out, "[{},{},{},{}]", net(&v.0), um(v.1), um(v.2), um(v.3));
    }
    // zones: [net, keepout, [layers], [outline]]
    out.push_str("],\"zones\":[");
    let mut first = true;
    for z in &m.zones {
        for p in &z.outline {
            if !first {
                out.push(',');
            }
            first = false;
            let _ = write!(out, "[{},{},", net(&z.net), z.keepout.is_some());
            ints(&mut out, &z.layers.iter().map(|&l| l as i32).collect::<Vec<_>>());
            out.push(',');
            poly(&mut out, p);
            out.push(']');
        }
    }
    out.push_str("]}");
    out
}

use crate::{
    emit::route_segs,
    env::{Env, Seg},
    route::NetR,
};
use serde_json::{Value, json};
use std::collections::HashMap;

/// Snapshot the main routing phases without recording individual grid searches.
pub struct RouteView {
    writer: Writer,
    ids: HashMap<String, usize>,
    previous: Vec<usize>,
}

impl RouteView {
    pub fn start(model: &crate::model::Model, names: &[String], layers: &[usize]) -> Option<Self> {
        let dir = std::env::var("PCBR_LIVE").ok().filter(|d| !d.is_empty())?;
        let writer = Writer::start(&dir, "route", "pcbr", &base_json(model, names, layers))?;
        let ids = names.iter().enumerate().map(|(i, n)| (n.clone(), i)).collect();
        let mut view = Self {
            writer,
            ids,
            previous: vec![],
        };
        view.stage("start");
        Some(view)
    }

    fn chunk(&mut self, stage: &str, round: usize, open: usize, count: usize, nets: Vec<(usize, Value)>) -> Chunk {
        let previous = std::mem::replace(&mut self.previous, nets.iter().map(|n| n.0).collect());
        Chunk {
            key: true,
            done: false,
            stats: json!({"stage":stage,"round":round,"open":open,"nets":count}).to_string(),
            body: Box::new(move |out| {
                let mut ops: Vec<_> = previous.iter().map(|i| json!(["n", i, [[], []]])).collect();
                ops.extend(nets.iter().map(|(i, c)| json!(["n", i, c])));
                let _ = write!(out, "\"ops\":{},\"state\":{}", Value::Array(ops), json!({"nets":nets}));
            }),
        }
    }

    pub fn stage(&mut self, stage: &str) {
        let chunk = self.chunk(stage, 0, 0, 0, vec![]);
        self.writer.wait_idle();
        self.writer.send(chunk);
    }

    fn copper(segs: &[Seg], vias: impl Iterator<Item = (f64, f64, f64)>) -> Value {
        let paths: Vec<_> = segs
            .iter()
            .map(|&(l, x, y, u, v, w)| [l as i32, um(w), um(x), um(y), um(u) - um(x), um(v) - um(y)])
            .collect();
        let holes: Vec<_> = vias.flat_map(|(x, y, d)| [um(x), um(y), um(d)]).collect();
        json!([paths, holes])
    }

    pub fn routes(
        &mut self,
        env: &Env,
        nets: &[NetR],
        pairs: &HashMap<String, (Vec<Seg>, Vec<(f64, f64)>)>,
        round: usize,
        open: usize,
    ) {
        let mut rows = vec![];
        for (name, (ss, vs)) in pairs {
            if let Some(&id) = self.ids.get(name) {
                rows.push((id, Self::copper(ss, vs.iter().map(|&(x, y)| (x, y, env.via_d)))));
            }
        }
        for n in nets {
            if let (Some(&id), Some(r)) = (self.ids.get(&n.name), &n.route) {
                let (mut ss, mut vs, mut ts) = (vec![], vec![], vec![]);
                route_segs(env, n, r, &mut ss, &mut vs, &mut ts);
                rows.push((
                    id,
                    Self::copper(
                        &ss,
                        vs.iter()
                            .map(|&(x, y)| (x, y, env.via_d))
                            .chain(ts.iter().map(|&(x, y, k)| (x, y, env.vts[k as usize].d))),
                    ),
                ));
            }
        }
        let chunk = self.chunk("plane joins", round, open, nets.len() + pairs.len(), rows);
        self.writer.wait_idle();
        self.writer.send(chunk);
    }

    pub fn finish(mut self, sol: &Value) {
        let mut rows = vec![];
        for n in sol["nets"].as_array().into_iter().flatten() {
            let Some(&id) = self.ids.get(n["name"].as_str().unwrap_or("")) else {
                continue;
            };
            let ss: Vec<Seg> = serde_json::from_value(n["segments"].clone()).unwrap_or_default();
            let vias = ["vias", "tvias"]
                .into_iter()
                .flat_map(|key| n[key].as_array().into_iter().flatten())
                .map(|v| {
                    let d = v[2]
                        .as_u64()
                        .and_then(|k| sol["via_types"][k as usize]["d"].as_f64())
                        .or_else(|| sol["via"]["d"].as_f64())
                        .unwrap_or(0.0);
                    (v[0].as_f64().unwrap_or_default(), v[1].as_f64().unwrap_or_default(), d)
                });
            rows.push((id, Self::copper(&ss, vias)));
        }
        let chunk = self.chunk(
            "done",
            sol["iters"].as_u64().unwrap_or(0) as usize,
            sol["unrouted"].as_u64().unwrap_or(0) as usize,
            rows.len(),
            rows,
        );
        self.writer.finish(chunk);
    }
}
