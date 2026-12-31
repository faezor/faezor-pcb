# Build it yourself

## The image

```sh
git clone https://github.com/faezor/faezor-pcb && cd faezor-pcb
docker compose up -d --build        # or: docker build -t faezor-pcb:local .
```

The [Dockerfile](../Dockerfile) builds the router and the placer with a pinned Rust (1.99.0) and installs KiCad
10.0.6 and every other Debian package from a fixed snapshot of snapshot.debian.org, so a build today and one next year
get the same packages. It builds for the machine's own CPU (amd64 or arm64); `docker buildx build --platform
linux/amd64,linux/arm64` builds both.

## Natively on macOS and Linux

Everything also runs without a container. You need:

- **KiCad 10** from [kicad.org/download](https://www.kicad.org/download/) - faezor finds it by itself: the KiCad app on
  macOS (`/Applications/KiCad`), and on Linux `kicad-cli` on PATH with a `python3` that imports `pcbnew` (the
  distribution's packages), else the Flatpak. Anywhere else: set `KICAD_CLI` and `KICAD_PYTHON`. Without it, the
  agent's KiCad steps refuse and say why; install it and go on - no restart.
  10.0.6 is the version tested; newer 10.x usually works.
- **Python 3.11+** for the workbench's own tools, with its packages: `python3 -m venv .venv && .venv/bin/pip install -r
  requirements.txt pymupdf pdfplumber pypdf`, then start faezor with `PYTHON=.venv/bin/python`.
- **Rust** ([rustup](https://rustup.rs)) for the router and the placer, **Deno 2** ([deno.com](https://deno.com)) for
  the server, and `git`, `pdftotext` (poppler), `curl`, `rsync`, and `npm install -g @gltf-transform/cli` (the 3D
  model's compression).

```sh
scripts/build.sh                       # pcbr/target/release/pcbr, placer/target/release/pcbplace
cd server && PYTHON=../.venv/bin/python DATA_DIR=~/.local/share/faezor deno task start
```

The server finds the binaries it built (or `PCBR_BIN`, `PCBPLACE`), keeps the boards in `boards/` of the checkout
(`BOARDS_DIR`) and their histories in `DATA_DIR`, and listens on http://127.0.0.1:8470. All settings:
[configuration.md](configuration.md).

## Windows

Run it in WSL 2 (with KiCad 10 installed inside WSL) or with Docker: the workbench's scripts are bash.

## Parts on their own

The router and the placer are ordinary Rust programs: `cd pcbr && cargo build --release` gives `pcbr`, which
routes a board model with a spec ([docs/pcbr.md](pcbr.md)); `cd placer && cargo build --release` gives
`pcbplace`. The workbench's scripts (`tools/pcbr_flow.sh`, `tools/autoplace.py`) export a KiCad board to their
inputs and bring the result back into KiCad.

## Tests

```sh
cd server && deno task check && deno task test
(cd pcbr && cargo test --release) && (cd placer && cargo test --release)
python3 scripts/scrub.py
```
