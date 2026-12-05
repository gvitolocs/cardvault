#!/usr/bin/env bash
# Behaviour tests for scripts/check-no-session-memory.sh.
# Builds throwaway git repositories under $TMPDIR and removes them again,
# including when a test fails. Exits 0 when every case passes, 1 otherwise.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CHECK="$HERE/check-no-session-memory.sh"
if [[ ! -f "$CHECK" ]]; then
  echo "check-no-session-memory.test.sh: missing $CHECK" >&2
  exit 2
fi
if [[ -n "${TMPDIR:-}" && ! -d "$TMPDIR" ]]; then
  echo "check-no-session-memory.test.sh: TMPDIR=$TMPDIR is not a directory." >&2
  exit 2
fi

WORK="$(mktemp -d "${TMPDIR:-/tmp}/check-no-session-memory.XXXXXX")"
cleanup() {
  chmod -R u+rwX "$WORK" 2>/dev/null || true
  rm -rf "$WORK"
}
trap cleanup EXIT INT TERM

export GIT_CONFIG_NOSYSTEM=1
export GIT_CONFIG_GLOBAL=/dev/null

passed=0
failed=0

# new_repo <name> — an empty repository with one committed file.
new_repo() {
  local dir="$WORK/$1"
  mkdir -p "$dir"
  git -C "$dir" -c init.defaultBranch=main init -q
  echo seed >"$dir/README.md"
  git -C "$dir" add README.md
  git -C "$dir" -c user.name=test -c user.email=test@example.com commit -qm seed
  printf '%s\n' "$dir"
}

# stage <repo> <path> — create a tracked file at <path>.
stage() {
  local repo="$1" path="$2"
  mkdir -p "$repo/$(dirname "$path")"
  echo placeholder >"$repo/$path"
  git -C "$repo" add -- "$path"
}

run_check() {
  local repo="$1"
  (cd "$repo" && bash "$CHECK")
}

expect_accept() {
  local desc="$1" repo="$2"
  if run_check "$repo" >"$WORK/out" 2>&1; then
    passed=$((passed + 1))
    echo "ok - $desc"
  else
    failed=$((failed + 1))
    echo "not ok - $desc (expected exit 0)"
    sed 's/^/    /' "$WORK/out"
  fi
}

expect_reject() {
  local desc="$1" repo="$2" named="$3"
  local rc=0
  run_check "$repo" >"$WORK/out" 2>&1 || rc=$?
  if [[ "$rc" != 1 ]]; then
    failed=$((failed + 1))
    echo "not ok - $desc (expected exit 1, got $rc)"
    sed 's/^/    /' "$WORK/out"
    return
  fi
  if ! sed 's/^[[:space:]]*//' "$WORK/out" | grep -Fxq -- "$named"; then
    failed=$((failed + 1))
    echo "not ok - $desc (exit 1 but $named not named)"
    sed 's/^/    /' "$WORK/out"
    return
  fi
  passed=$((passed + 1))
  echo "ok - $desc"
}

# A tree without session memory passes, including look-alike paths that must
# stay acceptable: .claude/settings.json (not settings.local.json), a
# sessions.md note and a .codevira-cache/ entry.
clean="$(new_repo clean)"
stage "$clean" .claude/settings.json
stage "$clean" docs/sessions.md
stage "$clean" docs/aider-notes.md
stage "$clean" .codevira-cache/graph.json
expect_accept "clean repo passes" "$clean"

# One repository per refused pattern, so a fix cannot hide a sibling rule.
repo="$(new_repo codevira)"
stage "$repo" .codevira/config.yaml
expect_reject ".codevira/ is refused" "$repo" ".codevira/config.yaml"

repo="$(new_repo claude-projects)"
stage "$repo" .claude/projects/current-session.json
expect_reject ".claude/projects/ is refused" "$repo" ".claude/projects/current-session.json"

repo="$(new_repo claude-settings-local)"
stage "$repo" .claude/settings.local.json
expect_reject ".claude/settings.local.json is refused" "$repo" ".claude/settings.local.json"

repo="$(new_repo specstory)"
stage "$repo" .specstory/history/session.md
expect_reject ".specstory/ is refused" "$repo" ".specstory/history/session.md"

repo="$(new_repo aider)"
stage "$repo" .aider.conf.yml
expect_reject ".aider* is refused" "$repo" ".aider.conf.yml"

repo="$(new_repo aider-nested)"
stage "$repo" tools/.aider.cache/index.txt
expect_reject "a nested .aider* is refused" "$repo" "tools/.aider.cache/index.txt"

repo="$(new_repo sessions-anywhere)"
stage "$repo" notes/sessions.jsonl
expect_reject "sessions.jsonl is refused anywhere" "$repo" "notes/sessions.jsonl"

repo="$(new_repo decisions-anywhere)"
stage "$repo" deep/nested/decisions.jsonl
expect_reject "decisions.jsonl is refused anywhere" "$repo" "deep/nested/decisions.jsonl"

# Session memory that is present on disk but ignored and untracked passes.
repo="$(new_repo ignored)"
printf '%s\n' '.codevira/' >"$repo/.gitignore"
git -C "$repo" add .gitignore
mkdir -p "$repo/.codevira"
echo placeholder >"$repo/.codevira/decisions.jsonl"
if git -C "$repo" status --porcelain --ignored | grep -q '^!! \.codevira/'; then
  expect_accept "an untracked ignored .codevira/ file passes" "$repo"
else
  failed=$((failed + 1))
  echo "not ok - ignored fixture is not actually ignored"
fi

echo "check-no-session-memory.test.sh: $passed passed, $failed failed."
((failed == 0))
