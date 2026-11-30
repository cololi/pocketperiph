#!/usr/bin/env bash
# Run one Codex worker on a task in its own worktree.
# Usage: [EXTRA_DIRS="dir1 dir2"] run-worker.sh <worktree-dir> <task-file> [extra instructions...]
set -euo pipefail
wt="$1"; task="$2"; shift 2
extra="${*:-}"
logdir="$(cd "$wt/.." && pwd)/logs"; mkdir -p "$logdir"
name="$(basename "$wt")"
extra_dirs=()
for d in ${EXTRA_DIRS:-}; do extra_dirs+=(--add-dir "$d"); done
prompt="You are a PocketPeriph worker. Follow AGENTS.md. Your task file is $task: implement it fully, then run its tests. $extra"
exec codex exec \
  -C "$wt" \
  -s workspace-write \
  -c sandbox_workspace_write.network_access=true \
  --add-dir "$HOME/.gradle" --add-dir "$HOME/.cargo" --add-dir "$HOME/.android" ${extra_dirs[@]+"${extra_dirs[@]}"} \
  --skip-git-repo-check \
  -o "$logdir/$name.final.md" \
  "$prompt" </dev/null >"$logdir/$name.log" 2>&1
