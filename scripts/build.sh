#!/bin/bash
# Build the router (pcbr) and the placer (pcbplace) of this checkout for this machine: pcbr/target/release/
# pcbr and placer/target/release/pcbplace, where the server finds them (docs/self-build.md). Needs Rust (rustup).
set -euo pipefail
cd "$(dirname "$0")/.."
command -v cargo > /dev/null || { echo "BUILD_FAIL: no cargo - install Rust first (https://rustup.rs)"; exit 1; }
(cd pcbr && cargo build --release --locked)
(cd placer && cargo build --release --locked)
ls -l pcbr/target/release/pcbr placer/target/release/pcbplace
echo BUILD_OK
