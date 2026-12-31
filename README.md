<p align="center"><img src="docs/img/logo.png" alt="faezor" width="96"></p>

<h1 align="center">faezor-pcb</h1>

<p align="center">
  <strong>A PCB design workbench for your own AI agent.</strong><br>
  Connect Claude Code, Codex, Cursor, VS Code or any other agent over MCP, describe the board you need, and the agent
  designs it end to end - requirements, datasheets, netlist, placement, routing, verification - to order-ready files
  for JLCPCB.
</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#documentation">Documentation</a> ·
  <a href="https://faezor.ai">faezor.ai</a> ·
  <a href="https://discord.gg/8YJNXp9XQ">Discord</a> ·
  <a href="https://x.com/faezorpcb">X</a>
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/licence-Apache--2.0-blue" alt="Licence: Apache-2.0"></a>
  <a href="https://www.kicad.org"><img src="https://img.shields.io/badge/KiCad-10-314CB0" alt="KiCad 10"></a>
  <a href="docs/mcp.md"><img src="https://img.shields.io/badge/MCP-server-6B5BD2" alt="MCP server"></a>
  <a href="https://discord.gg/8YJNXp9XQ"><img src="https://img.shields.io/badge/Discord-join-5865F2?logo=discord&logoColor=white" alt="Discord"></a>
</p>

<p align="center"><img src="docs/img/faezor-4d-radar.png" alt="The faezor 4D radar board in 3D: four radar chips on four wings, connected by a narrow strip to the main board with the FPGA, its memory, USB-C, a camera connector and the lever terminal block for supply and CAN" width="760"></p>

*The faezor 4D radar, designed by an AI agent with this workbench: four 60 GHz radar chips with their antennas in the
package, each on its own wing and all on one shared clock, an FPGA with DDR3 memory that collects their raw data, and
USB 3 to a PC. 911 parts and 562 nets on ten layers. Its KiCad project and order files are in
[examples/imaging-radar](examples/imaging-radar/).*

## Start with your requirements

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/img/steps-dark.png">
  <img src="docs/img/steps-light.png" alt="1, write a few lines: a radar ground-speed sensor; 60 GHz radar, IMU, STM32G474; 5 V and CAN FD on one header; 62 × 32 mm, two layers. 2, get the circuit board: the routed board in 3D.">
</picture>

## What is in it

It is the PCB part of [faezor](https://faezor.ai), open source under the Apache License 2.0:

- **An MCP server** with about 40 tools: projects and versions, a shell and files in the workbench, board summaries and
  copper pictures, KiCad's DRC, the placer, the router, the pre-order gate, JLC part search and datasheets, the
  release - and faezor's design guide and playbooks, so your agent works the way faezor's own does.
- **A router and a placer**: [pcbr](docs/pcbr.md), a grid-based whole-board router, and pcbplace, a placer that
  anneals the parts against rules derived from the board and ranks placements by quick routes. Both in Rust.
- **The checks KiCad does not do**: voltage domains and power budgets, datasheet-backed part rules, netlist =
  schematic = board, power loops and decoupling, JLC's pick-and-place emulation, live stock.

One user, on your machine. There are no accounts and nothing leaves your machine except what your agent sends to its
model provider and the part / datasheet lookups at JLC, LCSC and the vendors.

## Quick start

You need [Docker](https://docs.docker.com/get-docker/) (or Podman) and an MCP-capable agent. The image brings KiCad 10,
the router, the placer and everything else; the first build takes a while (KiCad and the Rust build), later ones are
quick.

```sh
git clone https://github.com/faezor/faezor-pcb && cd faezor-pcb
docker compose up -d --build
```

Then connect your agent over MCP - for Claude Code:

```sh
claude mcp add --transport http faezor http://127.0.0.1:8470/mcp
```

(Codex, Cursor, VS Code and others: [docs/connect-agent.md](docs/connect-agent.md).) Then ask it for a board:

> Use faezor to design a USB-C to 3.3 V UART adapter with a CH340C, 2 layers.

The agent asks you what only you can decide, right in your conversation. Your boards are plain KiCad projects in
`./boards`; open them in KiCad 10 whenever you like. Renders, the schematic PDF, the 3D model and the order files are in
each board's `run/out/`. A fresh installation
starts with the example boards from [examples/](examples/) as projects - a USB-UART adapter, an electronic dice and
the 4D radar - to look at, take apart, or ask your agent to change.

### Without Docker

On macOS or Linux it also runs natively: install [KiCad 10](https://www.kicad.org/download/) (faezor finds it),
Python 3.11+ with `requirements.txt`, Rust and Deno 2, then

```sh
scripts/build.sh
python3 -m venv .venv && .venv/bin/pip install -r requirements.txt pymupdf pdfplumber pypdf
cd server && PYTHON=../.venv/bin/python deno task start
```

Details and the remaining tools (git, pdftotext, gltf-transform): [docs/self-build.md](docs/self-build.md).

## Documentation

| | |
|---|---|
| [docs/install.md](docs/install.md) | Install with Docker, update, back up |
| [docs/connect-agent.md](docs/connect-agent.md) | Claude Code, Codex, Cursor, VS Code, other MCP clients |
| [docs/self-build.md](docs/self-build.md) | Build the image, or run everything natively on Linux |
| [docs/hosting.md](docs/hosting.md) | Run it on a server, behind a reverse proxy with sign-in |
| [docs/configuration.md](docs/configuration.md) | Settings |
| [docs/mcp.md](docs/mcp.md) | The MCP server: tools, resources, prompts |
| [docs/architecture.md](docs/architecture.md) | How it fits together |
| [knowhow/](knowhow/) | The design guide your agent reads: [rules.md](knowhow/rules.md), [AGENT_GUIDE.md](docs/AGENT_GUIDE.md), the playbooks in [knowhow/skills/](knowhow/skills/) |
| [examples/](examples/) | Three boards designed with faezor, with KiCad project, order files (Gerbers, BOM, pick and place), 3D model and check reports: [USB-UART adapter](examples/usb-uart/), [electronic dice](examples/electronic-dice/), [4D imaging radar](examples/imaging-radar/) |

Third-party terms: [NOTICE.md](NOTICE.md).

## What is where

```
server/     the MCP server (Deno, TypeScript)
web/src/    the server modules it shares with faezor.ai (version history, outputs, files)
tools/      the workbench: checks, placement, routing flow, outputs, the workbench's MCP tools (Python, KiCad's pcbnew)
bin/check   the pre-order gate
pcbr/   pcbr, the router (Rust)
placer/     pcbplace, the placer (Rust)
specs/      part specs and 3D-model stand-ins
docs/       using faezor-pcb, and the design guide (AGENT_GUIDE.md, placement, routing, release, part specs)
knowhow/    the agent's rules and the playbooks (skills)
examples/   finished boards
```

## Licence

faezor-pcb is licensed under the Apache License, Version 2.0 ([LICENSE](LICENSE)): use, change and redistribute it,
also commercially, keeping the licence and the notices.

The name faezor and its logo are trademarks of faezor; the licence does not grant rights to use them for other
products. Third-party parts and their licences: [NOTICE.md](NOTICE.md).
