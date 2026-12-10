#!/usr/bin/env bash
# Test for install.sh: runs it against a throwaway HOME and checks the symlinks.
set -euo pipefail
cd "$(dirname "$0")/.."
REPO="$PWD"

SCRATCH=$(mktemp -d)
trap 'rm -rf "$SCRATCH"' EXIT

fail=0
check() { # name expected actual
    if [[ $2 == "$3" ]]; then echo "ok   $1"; else echo "FAIL $1: expected [$2] got [$3]"; fail=1; fi
}

# run <args...>: runs install.sh with a fresh HOME, sets H (the HOME) and CODE.
run() {
    H=$(mktemp -d "$SCRATCH/home.XXXX")
    set +e
    OUT=$(HOME="$H" bash "$REPO/install.sh" "$@" 2>&1)
    CODE=$?
    set -e
}

run
check "desktop exits 0" 0 "$CODE"
check "desktop links the desktop Claude settings" "$REPO/.claude/settings.json" "$(readlink "$H/.claude/settings.json")"
check "desktop links .zshrc" "$REPO/.zshrc" "$(readlink "$H/.zshrc")"

run --server
check "server exits 0" 0 "$CODE"
check "server links the server Claude settings" "$REPO/.claude/settings.server.json" "$(readlink "$H/.claude/settings.json")"
check "server still links .zshrc" "$REPO/.zshrc" "$(readlink "$H/.zshrc")"
check "server still links the statusline" "$REPO/.claude/statusline.sh" "$(readlink "$H/.claude/statusline.sh")"

run --bogus
check "unknown flag exits 1" 1 "$CODE"
check "unknown flag is reported" yes "$(grep -q 'Unknown option: --bogus' <<<"$OUT" && echo yes || echo no)"
check "unknown flag links nothing" "" "$(find "$H" -mindepth 1 -print -quit)"

# The server settings must not depend on tools the server does not get.
S="$REPO/.claude/settings.server.json"
check "server settings are valid JSON" yes "$(python3 -I -m json.tool "$S" >/dev/null 2>&1 && echo yes || echo no)"
check "server settings have no gentle-ai" no "$(grep -q 'gentle-ai' "$S" && echo yes || echo no)"
check "server settings have no engram" no "$(grep -qi 'engram' "$S" && echo yes || echo no)"
check "server settings have no claude-dock" no "$(grep -q 'claude-dock' "$S" && echo yes || echo no)"
check "server settings have no local marketplace" no "$(grep -q '"directory"' "$S" && echo yes || echo no)"
check "server settings keep the codegraph hook" yes "$(grep -q 'codegraph prompt-hook' "$S" && echo yes || echo no)"

exit "$fail"
