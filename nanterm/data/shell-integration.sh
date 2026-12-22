# nanterm shell integration (OSC 133): marks each prompt and each command's
# exit code, so nanterm shows ✓ / ✗ code beside finished commands and
# ctrl+shift+z / ctrl+shift+x jump between prompts. fish 4 does this on its
# own. For bash or zsh, source this file from ~/.bashrc or ~/.zshrc.

if [ -n "$ZSH_VERSION" ]; then
    __nanterm_precmd() { printf '\e]133;D;%s\a\e]133;A\a' "$?"; }
    precmd_functions+=(__nanterm_precmd)
elif [ -n "$BASH_VERSION" ]; then
    __nanterm_status() { printf '\e]133;D;%s\a' "$?"; }
    PROMPT_COMMAND="__nanterm_status${PROMPT_COMMAND:+; $PROMPT_COMMAND}"
    case "$PS1" in *133\;A*) ;; *) PS1='\[\e]133;A\a\]'"$PS1" ;; esac
fi
