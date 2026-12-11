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
check "desktop links the Herdr Core config" "$REPO/.config/herdr-core/config.toml" "$(readlink "$H/.config/herdr-core/config.toml")"

run --server
check "server exits 0" 0 "$CODE"
check "server links the server Claude settings" "$REPO/.claude/settings.server.json" "$(readlink "$H/.claude/settings.json")"
check "server still links .zshrc" "$REPO/.zshrc" "$(readlink "$H/.zshrc")"
check "server still links the statusline" "$REPO/.claude/statusline.sh" "$(readlink "$H/.claude/statusline.sh")"
check "server links the Herdr Core config" "$REPO/.config/herdr-core/config.toml" "$(readlink "$H/.config/herdr-core/config.toml")"
check "Herdr Core terminals open zsh" 'shell = ["/usr/bin/zsh"]' "$(grep '^shell' "$H/.config/herdr-core/config.toml" 2>/dev/null)"

# rerun <args...>: runs install.sh again in the same HOME as the last run.
rerun() {
    set +e
    OUT=$(HOME="$H" bash "$REPO/install.sh" "$@" 2>&1)
    CODE=$?
    set -e
}

# The mode chosen with --server sticks: a later plain run (e.g. from the
# dev-tools "Dotfiles" option) must not relink the desktop Claude settings.
run --server
rerun
check "plain rerun after --server exits 0" 0 "$CODE"
check "plain rerun after --server keeps the server settings" "$REPO/.claude/settings.server.json" "$(readlink "$H/.claude/settings.json")"
check "plain rerun says which mode it reused" yes "$(grep -q 'server mode' <<<"$OUT" && echo yes || echo no)"
rerun --desktop
check "--desktop switches back to the desktop settings" "$REPO/.claude/settings.json" "$(readlink "$H/.claude/settings.json")"
rerun
check "plain rerun after --desktop stays desktop" "$REPO/.claude/settings.json" "$(readlink "$H/.claude/settings.json")"

# A plain run on a fresh HOME stays desktop and records nothing.
run
check "plain run records no mode" no "$([ -e "$H/.config/dotfiles/mode" ] && echo yes || echo no)"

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
