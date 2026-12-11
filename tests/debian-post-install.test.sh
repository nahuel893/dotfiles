#!/usr/bin/env bash
# Offline test for debian-post-install.sh: every external command (sudo, apt-get,
# curl, git, chsh, ...) is a stub that only records its arguments, so nothing is
# installed and no network is used. The script runs from a scratch copy whose
# install.sh and scripts/theme-switch.sh are stubs too.
set -euo pipefail
cd "$(dirname "$0")/.."
REPO="$PWD"

SCRATCH=$(mktemp -d)
trap 'rm -rf "$SCRATCH"' EXIT

STUBS="$SCRATCH/stubs"
mkdir -p "$STUBS"
for cmd in sudo apt-get curl git chsh systemctl unzip fc-cache fc-list tar udevadm npm; do
    printf '#!/usr/bin/env bash\necho "%s $*" >> "$STUB_LOG"\n' "$cmd" > "$STUBS/$cmd"
    chmod +x "$STUBS/$cmd"
done

# The host's /usr/bin without the tools the script installs, so every run takes
# the install path no matter what this machine already has.
SYSBIN="$SCRATCH/sysbin"
mkdir -p "$SYSBIN"
for f in /usr/bin/*; do
    case "${f##*/}" in starship|oh-my-posh) ;; *) ln -s "$f" "$SYSBIN/" ;; esac
done

# run <mode-args...>: runs a fresh copy of the script, sets OUT, LOG and CODE.
run() {
    local box; box=$(mktemp -d "$SCRATCH/run.XXXX")
    mkdir -p "$box/repo/scripts" "$box/home"
    cp "$REPO/debian-post-install.sh" "$box/repo/"
    printf '#!/usr/bin/env bash\necho "dotfiles-install.sh $*" >> "$STUB_LOG"\n' > "$box/repo/install.sh"
    printf '#!/usr/bin/env bash\necho "theme-switch $*" >> "$STUB_LOG"\n' > "$box/repo/scripts/theme-switch.sh"
    : > "$box/log"
    set +e
    OUT=$(HOME="$box/home" SHELL=/bin/bash STUB_LOG="$box/log" PATH="$STUBS:$SYSBIN" \
        bash "$box/repo/debian-post-install.sh" "$@" 2>&1)
    CODE=$?
    set -e
    LOG=$(cat "$box/log")
}

fail=0
check() { # name expected actual
    if [[ $2 == "$3" ]]; then echo "ok   $1"; else echo "FAIL $1: expected [$2] got [$3]"; fail=1; fi
}
has() { grep -qE -- "$1" <<<"$LOG" && echo yes || echo no; }

# --server: CLI tools, shell and editor; no desktop.
run --server
check "server exits 0" 0 "$CODE"
check "server installs zsh" yes "$(has 'apt-get install -y zsh')"
check "server installs eza and ripgrep" yes "$(has 'apt-get install -y .*ripgrep.*eza')"
check "server installs neovim and git" yes "$(has 'apt-get install -y .*git.*neovim')"
check "server installs oh-my-zsh plugins" yes "$(has 'git clone https://github.com/zsh-users/zsh-autosuggestions')"
check "server installs starship from its real URL" yes "$(has '^curl -fsSL https://starship.rs/install.sh$')"
check "server changes shell to zsh" yes "$(has '^chsh -s .*zsh$')"
check "server installs btop, fd and bat" yes "$(has 'apt-get install -y btop .*fd-find bat')"
check "server installs AstroNvim" yes "$(has 'git clone --depth 1 https://github.com/AstroNvim/template')"
check "server installs oh-my-posh, failing on HTTP errors" yes "$(has '^curl -fsSL https://ohmyposh.dev/install.sh$')"
check "server links dotfiles in server mode" yes "$(has '^dotfiles-install.sh --server$')"
check "server skips sway" no "$(has 'apt-get install -y .*sway')"
check "server skips audio" no "$(has 'pipewire')"
check "server skips terminals and fonts" no "$(has 'kitty|fonts-|IosevkaTerm')"
check "server skips GUI apps" no "$(has 'firefox-esr|thunar')"
check "server skips network-manager" no "$(has 'network-manager')"
check "server skips backlight setup" no "$(has 'udevadm|usermod')"
check "server skips theme switch" no "$(has '^theme-switch')"

# No flag: the desktop install is unchanged.
run
check "desktop installs terminals and fonts" yes "$(has 'apt-get install -y kitty alacritty fonts-')"
check "desktop exits 0" 0 "$CODE"
check "desktop installs sway" yes "$(has 'apt-get install -y .*sway')"
check "desktop installs audio" yes "$(has 'pipewire')"
check "desktop installs GUI apps" yes "$(has 'firefox-esr')"
check "desktop installs network-manager" yes "$(has 'network-manager')"
check "desktop links dotfiles in desktop mode" yes "$(has '^dotfiles-install.sh $')"
check "desktop applies theme" yes "$(has '^theme-switch nord$')"

# Bad and help flags.
run --bogus
check "unknown flag exits 1" 1 "$CODE"
check "unknown flag is reported" yes "$(grep -q 'Unknown option: --bogus' <<<"$OUT" && echo yes || echo no)"
check "unknown flag installs nothing" "" "$LOG"
run --help
check "help exits 0" 0 "$CODE"
check "help mentions --server" yes "$(grep -q -- '--server' <<<"$OUT" && echo yes || echo no)"
check "help installs nothing" "" "$LOG"

exit "$fail"
