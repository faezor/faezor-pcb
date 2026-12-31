#!/bin/bash
# Run commands in a board's KiCad workspace: on this machine, or on another one over SSH if this checkout says so.
#   tools/ws.sh run <board dir> <cmd...>   the command runs in the checkout ($R) with
#                                          PCB_WS = the board's workspace (symlinks: project, run, wb = tools, specs
#                                          = the workbench's, board_specs = the board's own specs/ if it has one,
#                                          cache, erc.yaml - what bin/kicad mounts at /workspace in the image),
#                                          KPY = KiCad's python (pcbnew), KCLI = kicad-cli, KICAD_FP_DIR, PYTHONPATH
#   tools/ws.sh push|pull <path>...        copy repo paths to / from the remote checkout (nothing to do when local)
#   tools/ws.sh sync                       the repo (minus caches, builds, git) to the remote checkout
#   tools/ws.sh info                       where commands run and with which KiCad
# Local by default. Remote when PCB_REMOTE is set - in the environment or in .pcbw.env at the checkout root (git-
# ignored, per machine): PCB_REMOTE=user@host, PCB_REMOTE_PORT (22), PCB_REMOTE_DIR (checkout below the remote home,
# default pcbw). push/pull use rsync --update (never over newer files).
# KiCad: $KPY / $KCLI if set, else the macOS app, else python3 (with pcbnew) and kicad-cli on PATH.
# WS_TTY=1 (job runners): `run` gives the remote command a terminal (unless the output is a pipe), so stopping the
# local ssh stops the remote command too.
set -e
WB="$(cd "$(dirname "$0")/.." && pwd)"
if [ -f "$WB/.pcbw.env" ]; then   # KEY=value lines; the environment wins (PCB_REMOTE= forces local for one command)
  while IFS='=' read -r k v; do
    [[ "$k" =~ ^[A-Z_][A-Z0-9_]*$ ]] && [ -z "${!k+x}" ] && export "$k=$v"
  done < <(grep -v '^[[:space:]]*#' "$WB/.pcbw.env")
fi
relp() { python3 -c 'import os,sys;print(os.path.relpath(sys.argv[1],sys.argv[2]))' "$1" "$2"; }
RD="${PCB_REMOTE_DIR:-pcbw}"
if [ -n "$PCB_REMOTE" ]; then
  SSH=(ssh -p "${PCB_REMOTE_PORT:-22}" -o BatchMode=yes -o ConnectTimeout=10 -o ServerAliveInterval=30 "$PCB_REMOTE")
  RSH="ssh -p ${PCB_REMOTE_PORT:-22} -o BatchMode=yes -o ConnectTimeout=10"
fi
# KiCad on whichever side runs the command (this text is evaluated there)
# KiCad 10 everywhere: the Mac's app, on Linux the Flatpak (tools/kpy10, tools/kcli10)
FINDKICAD='if [ -z "$KPY" ]; then KPY=python3; for p in /Applications/KiCad/KiCad.app/Contents/Frameworks/Python.framework/Versions/*/bin/python3; do [ -x "$p" ] && KPY=$p; done
    if [ "$(uname -s)" = Linux ] && flatpak info org.kicad.KiCad > /dev/null 2>&1; then KPY=$R/tools/kpy10; fi; fi
  if [ -z "$KCLI" ]; then KCLI=kicad-cli; [ -x /Applications/KiCad/KiCad.app/Contents/MacOS/kicad-cli ] && KCLI=/Applications/KiCad/KiCad.app/Contents/MacOS/kicad-cli
    if [ "$(uname -s)" = Linux ] && flatpak info org.kicad.KiCad > /dev/null 2>&1; then KCLI=$R/tools/kcli10; fi; fi'
case "$1" in
  sync)
    [ -n "$PCB_REMOTE" ] || exit 0
    rsync -a --delete -e "$RSH" --exclude .git --exclude '/cache/*' --exclude target --exclude target-dev \
      --exclude /bench --exclude /ws --exclude .venv --exclude '__pycache__' --exclude 'run/state/rs' --exclude 'run/state/snap' \
      "$WB/" "$PCB_REMOTE:$RD/"
    rsync -a -e "$RSH" "$WB/cache/kicad9_fp" "$WB/cache/jlcfp" "$WB/cache/jlcfp_index.json" "$PCB_REMOTE:$RD/cache/"
    ;;
  push) shift; [ -n "$PCB_REMOTE" ] || exit 0
    # source code by content, this side wins, an arriving file gets the remote's time (so cargo rebuilds it): with
    # --update a remote `touch` or a clock ahead silently kept old code there. The rest: the newer side wins (results
    # made on the remote stay).
    CODE=(--include='*/' --include='*.rs' --include='*.py' --include='*.sh' --include='*.toml' --include='Cargo.lock' --exclude='*')
    for p in "$@"; do
      rsync -rlpc "${CODE[@]}" -e "$RSH" "$WB/$p" "$PCB_REMOTE:$RD/$(dirname "$p")/"
      rsync -a --update --exclude='*.rs' --exclude='*.py' --exclude='*.sh' --exclude='*.toml' --exclude='Cargo.lock' \
        -e "$RSH" "$WB/$p" "$PCB_REMOTE:$RD/$(dirname "$p")/"
    done ;;
  pull) shift; [ -n "$PCB_REMOTE" ] || exit 0
    for p in "$@"; do rsync -a --update -e "$RSH" "$PCB_REMOTE:$RD/$p" "$WB/$(dirname "$p")/"; done ;;
  run)
    b="$2"; shift 2
    rel="$(relp "$(cd "$b" && pwd)" "$WB")"; name="$(echo "$rel" | tr / _)"
    if [ -n "$PCB_REMOTE" ]; then R='$HOME/'"$RD"; else R="$WB"; fi
    script="set -e; R=$R; cd \$R; ws=\$R/ws/$name; mkdir -p \$ws \$R/cache
      _ln() { [ \"\$(readlink \"\$2\" 2>/dev/null)\" = \"\$1\" ] || ln -sfn \"\$1\" \"\$2\"; }
      for d in project run; do _ln \$R/$rel/\$d \$ws/\$d; done
      _ln \$R/tools \$ws/wb; _ln \$R/specs \$ws/specs; _ln \$R/cache \$ws/cache
      if [ -f \$R/$rel/erc.yaml ]; then _ln \$R/$rel/erc.yaml \$ws/erc.yaml; fi
      if [ -d \$R/$rel/specs ]; then _ln \$R/$rel/specs \$ws/board_specs; else rm -f \$ws/board_specs; fi
      $FINDKICAD
      export PCB_WS=\$ws R KPY KCLI KICAD_FP_DIR=\$R/cache/kicad9_fp PYTHONPATH=\$R/tools PCBPLACE=\${PCBPLACE:-\$R/placer/target/release/pcbplace}
      export PATH=\$HOME/.cargo/bin:\$PATH:/opt/homebrew/bin
      $*"
    if [ -z "$PCB_REMOTE" ]; then exec bash -c "$script"; fi
    # WS_TTY (jobs): a terminal for the remote command, so it is stopped when the local ssh is - but only when the
    # output goes to a file or a terminal: into a pipe (| head, $(...)) a forced terminal makes ssh hang once the
    # reader is gone, and puts \r into every line
    if [ -n "$WS_TTY" ] && [ ! -p /dev/stdout ]; then exec "${SSH[0]}" -tt "${SSH[@]:1}" "$script"; fi
    exec "${SSH[@]}" "$script"
    ;;
  info)
    if [ -n "$PCB_REMOTE" ]; then where="$PCB_REMOTE:~/$RD (port ${PCB_REMOTE_PORT:-22})"; run=("${SSH[@]}"); else where="this machine ($WB)"; run=(bash -c); fi
    echo "commands run on: $where"
    "${run[@]}" "$FINDKICAD; echo \"KiCad python: \$KPY\"; echo \"kicad-cli: \$KCLI (\$(\$KCLI version 2>/dev/null || echo missing))\""
    ;;
  *) echo "usage: $0 run <board dir> <cmd> | push <path>.. | pull <path>.. | sync | info"; exit 2 ;;
esac
