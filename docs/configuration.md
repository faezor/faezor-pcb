# Configuration

Environment variables of the server (`server/src/config.ts`); the image sets the ones marked *image*.

| Variable | Default | |
|---|---|---|
| `PORT` | 8470 | the port the server listens on |
| `HOST` | 127.0.0.1 (*image*: 0.0.0.0) | the address it listens on |
| `PUBLIC_URL` | `http://127.0.0.1:<PORT>` | the address agents use (the Host check) |
| `ALLOWED_HOSTS` | | more host names it answers to, comma-separated (a reverse proxy's name) |
| `DATA_DIR` | /data | histories, caches |
| `BOARDS_DIR` | `<workbench>/boards` | the board folders (keep it the workbench's `boards/`: the tools expect them there) |
| `WORKBENCH_DIR` | the checkout | the workbench: tools/, bin/, specs/, knowhow/ |
| `PYTHON` | python3 | the Python with the workbench's packages (and pcbnew) |
| `PCBR_BIN`, `PCBPLACE` | *image*: /opt/pcbw/bin/... | the router and the placer; else `pcbr/` and `placer/` builds of the checkout |
| `KICAD_CLI`, `KICAD_PYTHON` | found by itself | KiCad 10's kicad-cli and the Python that imports pcbnew (macOS: the KiCad app; Linux: on PATH, else the Flatpak); set them only when KiCad is somewhere else |
| `PCBW_SPECS` | *image*: board | `board`: a board's parts are checked against the board's own specs only |
| `PCBW_LIVE` | | `1`: the router and the placer write a step log of their work ([pcbr.md](pcbr.md), "Live view") |

The workbench's own settings (routing parameters, check thresholds) live in each board's files: `erc.yaml`,
`run/routes.yaml`, the build scripts - the design guide describes them.
