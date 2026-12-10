# Path to Oh My Zsh installation
export ZSH="$HOME/.oh-my-zsh"

# Oh My Zsh theme (deshabilitado, usa Starship)
ZSH_THEME=""

# Plugins
plugins=(
    git
    zsh-autosuggestions
    zsh-syntax-highlighting
)

source $ZSH/oh-my-zsh.sh

# PATH
export PATH="$HOME/.local/bin:$HOME/go/bin:$PATH"

# Claude Code
export CLAUDE_AGENT_TEAMS=1

# Dotfiles environment variables
source "$HOME/dotfiles/.env"

# Aliases
# eza is the maintained successor of exa (Arch ships exa as a symlink to it;
# Debian 13 only packages eza). Without it, plain ls stays untouched.
if command -v eza >/dev/null 2>&1; then
    alias ls="eza --icons=auto"
    alias ll="eza --icons=auto -la"
    alias la="eza --icons=auto -a"
    alias lt="eza --icons=auto --tree --level=2"
fi
alias ..="cd .."
alias ...="cd ../.."
alias chss="cd ~/projects/work/chesserp-py-sdk/"
alias dm="cd ~/projects/work/sales-dashboard/"
alias etl="~/projects/work/medallion-etl/"
# Terminal title (muestra carpeta actual y comando en ejecución)
function precmd() {
    print -Pn "\e]2;%~\a"
}
function preexec() {
    print -Pn "\e]2;$1\a"
}

# Prompt: oh-my-posh, with starship as fallback if the binary is missing
if command -v oh-my-posh >/dev/null 2>&1; then
    eval "$(oh-my-posh init zsh --config "$HOME/.config/oh-my-posh/gentleman.omp.json")"
else
    eval "$(starship init zsh)"
fi

# Override alias gga → Gentleman Guardian Angel
unalias gga 2>/dev/null
alias gga="$HOME/.local/bin/gga"
alias cdr="claude --dangerously-skip-permissions  --resume"
export QT_QPA_PLATFORM=xcb
export QT_SCALE_FACTOR=1
export PATH=~/.npm-global/bin:$PATH

# configs
export PATH=/home/nh/.opencode/bin:$PATH


# opencode

# Editor for Claude Code (Ctrl+G, transcript v) and everything else
export EDITOR=nvim VISUAL=nvim

# bun completions
[ -s "/home/nh/.bun/_bun" ] && source "/home/nh/.bun/_bun"

# bun
export BUN_INSTALL="$HOME/.bun"
export PATH="$BUN_INSTALL/bin:$PATH"
