#!/usr/bin/env bash
# Refuse agent session memory in the tracked tree.
# Exits 0 when no tracked path looks like session memory, 1 when one does
# (each offending path is named), 2 when the check cannot run.
set -euo pipefail

ROOT="$(git rev-parse --show-toplevel 2>/dev/null || true)"
if [[ -z "$ROOT" ]]; then
  echo "check-no-session-memory: not inside a git repository." >&2
  exit 2
fi

matches() {
  local path="$1"
  local base
  case "$path" in
    .codevira/* | */.codevira/*) return 0 ;;
    .claude/projects/* | */.claude/projects/*) return 0 ;;
    .claude/settings.local.json | */.claude/settings.local.json) return 0 ;;
    .specstory/* | */.specstory/*) return 0 ;;
    .aider* | */.aider*) return 0 ;;
  esac
  base="${path##*/}"
  case "$base" in
    sessions.jsonl | decisions.jsonl) return 0 ;;
  esac
  return 1
}

offenders=()
while IFS= read -r -d '' tracked; do
  if matches "$tracked"; then
    offenders+=("$tracked")
  fi
done < <(cd "$ROOT" && git ls-files -z)

if ((${#offenders[@]})); then
  echo "Agent session memory must not be tracked. Offending paths:" >&2
  for path in "${offenders[@]}"; do
    echo "  $path" >&2
  done
  echo "Remove them with: git rm -r --cached <path>" >&2
  exit 1
fi

echo "check-no-session-memory: no tracked session memory."
