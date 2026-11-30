#!/usr/bin/env bash
# Run one Codex worker on a task in its own worktree.
# Usage: run-worker.sh <worktree-dir> <task-file> [extra instructions...]
set -euo pipefail
wt="$1"; task="$2"; shift 2
extra="${*:-}"
logdir="$(cd "$wt/.." && pwd)/logs"; mkdir -p "$logdir"
name="$(basename "$wt")"
prompt="You are a PocketPeriph worker. Follow AGENTS.md. Your task file is $task: implement it fully, then run its tests. $extra"
exec codex exec \
  -C "$wt" \
  -s workspace-write \
  -c sandbox_workspace_write.network_access=true \
  --add-dir "$HOME/.gradle" --add-dir "$HOME/.cargo" --add-dir "$HOME/.android" \
  --skip-git-repo-check \
  -o "$logdir/$name.final.md" \
  "$prompt" >"$logdir/$name.log" 2>&1
