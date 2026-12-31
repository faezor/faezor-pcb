# faezor-pcb: one image with everything - KiCad 10.0.6, the workbench (tools/, bin/, specs/, knowhow/),
# the router (pcbr) and the placer (pcbplace) built for this CPU, and the MCP server
# your agent connects to (Deno). Every Debian package is pinned through snapshot.debian.org.
#
#   docker build -t faezor-pcb .
#   docker compose up -d          (compose.yaml: the ports, the volumes)
#
# KiCad 10.0.6 is the version every tool here is tested with; Debian sid has it for amd64 and arm64.

ARG SNAPSHOT=20261006T000000Z

# ---- the router and the placer
FROM debian:sid-20261005 AS rust
ARG SNAPSHOT
ENV DEBIAN_FRONTEND=noninteractive RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH=/opt/cargo/bin:$PATH
RUN rm -f /etc/apt/sources.list.d/debian.sources \
    && echo "deb [check-valid-until=no] http://snapshot.debian.org/archive/debian/${SNAPSHOT} sid main" > /etc/apt/sources.list \
    && printf 'Acquire::Retries "5";\nAcquire::http::Timeout "120";\n' > /etc/apt/apt.conf.d/80retries \
    && apt-get update && apt-get install -y --no-install-recommends ca-certificates curl build-essential \
    && rm -rf /var/lib/apt/lists/*
RUN curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain 1.99.0 --no-modify-path
WORKDIR /src
COPY pcbr/ pcbr/
COPY placer/ placer/
RUN cd pcbr && cargo build --release --locked && cd ../placer && cargo build --release --locked

# ---- the image
FROM debian:sid-20261005
ARG SNAPSHOT
ENV DEBIAN_FRONTEND=noninteractive LANG=C.UTF-8 LC_ALL=C.UTF-8 PYTHONUNBUFFERED=1
RUN rm -f /etc/apt/sources.list.d/debian.sources \
    && echo "deb [check-valid-until=no] http://snapshot.debian.org/archive/debian/${SNAPSHOT} sid main" > /etc/apt/sources.list \
    && printf 'Acquire::Retries "5";\nAcquire::http::Timeout "120";\n' > /etc/apt/apt.conf.d/80retries \
    && apt-get update && apt-get install -y --no-install-recommends \
       ca-certificates curl git unzip zip jq rsync procps file less ripgrep poppler-utils qpdf xvfb \
       python3 python3-pip python3-venv nodejs npm \
    && rm -rf /var/lib/apt/lists/*

ARG KICAD=10.0.6+dfsg-1 KICAD_LIBS=10.0.6-1 KICAD_TEMPLATES=10.0.0-1
RUN apt-get update && apt-get install -y --no-install-recommends \
       kicad=${KICAD} kicad-libraries=${KICAD} kicad-symbols=${KICAD_LIBS} kicad-footprints=${KICAD_LIBS} \
       kicad-packages3d=${KICAD_LIBS} kicad-templates=${KICAD_TEMPLATES} \
    && rm -rf /var/lib/apt/lists/* \
    && kicad-cli version | grep -qx 10.0.6
# 10.0.6's pcbnew.py walks its iterators with it.next(), which SWIG 4.4's iterators no longer have (KiCad 10.0.7 has
# next(it) there): the same change, checked on a board with a track and a drawing
RUN P=/usr/lib/python3/dist-packages/pcbnew.py && test "$(grep -c 'item = it.next()' $P)" = 3 \
    && sed -i 's/item = it\.next()/item = next(it)/' $P \
    && python3 -c "import pcbnew; b = pcbnew.BOARD(); b.Add(pcbnew.PCB_TRACK(b)); b.Add(pcbnew.PCB_SHAPE(b)); \
assert len(b.GetTracks()) == 1 and len(list(b.GetDrawings())) == 1"

COPY requirements.txt /tmp/requirements.txt
RUN pip3 install --break-system-packages --no-cache-dir -r /tmp/requirements.txt \
       sexpdata==1.0.2 kicad-sch-api==0.5.6 pydantic requests beautifulsoup4 pdfplumber pypdf \
    && npm install -g @gltf-transform/cli@4.1.1 && npm cache clean --force
COPY --from=denoland/deno:bin-2.9.7 /deno /usr/local/bin/deno

RUN useradd -m -u 1000 -s /bin/bash faezor && mkdir -p /data /opt/pcbw && chown faezor:faezor /data /opt/pcbw
COPY --chown=faezor:faezor . /opt/pcbw/
COPY --from=rust --chown=faezor:faezor /src/pcbr/target/release/pcbr /src/pcbr/target/release/pcbr-thermal-grid /opt/pcbw/bin/
COPY --from=rust --chown=faezor:faezor /src/placer/target/release/pcbplace /opt/pcbw/bin/pcbplace
RUN printf '#!/bin/sh\nexec deno run --allow-net --allow-env /opt/pcbw/server/stdio.ts "$@"\n' > /usr/local/bin/faezor-mcp \
    && chmod +x /usr/local/bin/faezor-mcp \
    && rm -rf /opt/pcbw/pcbr/target /opt/pcbw/placer/target \
    && mkdir -p /opt/pcbw/boards /data/cache && ln -sfn /data/cache /opt/pcbw/cache \
    && chown -R faezor:faezor /opt/pcbw/boards /data

USER faezor
WORKDIR /opt/pcbw/server
RUN deno cache main.ts stdio.ts
# PCBW_SPECS=board: a board's parts are checked against the board's own specs (each written from its datasheet)
# PCB_WB_DATASHEETS, PCB_WB_CACHE: the datasheet and parts caches on the data volume (kept across rebuilds)
ENV HOME=/home/faezor HOST=0.0.0.0 PORT=8470 DATA_DIR=/data WORKBENCH_DIR=/opt/pcbw PYTHON=python3 \
    PCB_WB_DATASHEETS=/data/datasheets PCB_WB_CACHE=/data/cache/parts \
    PYTHONPATH=/opt/pcbw/tools PCB_REMOTE= PCB_KICAD=ws PCBW_SPECS=board \
    PCBPLACE=/opt/pcbw/bin/pcbplace PCBR_BIN=/opt/pcbw/bin/pcbr
VOLUME ["/data", "/opt/pcbw/boards"]
EXPOSE 8470
HEALTHCHECK --interval=30s --timeout=5s CMD curl -fs http://127.0.0.1:8470/health || exit 1
CMD ["deno", "task", "start"]
