if [[ -o interactive ]]; then
  if (( ! $+functions[compdef] )); then
    autoload -Uz compinit && compinit -i -D
  fi
  if (( $+functions[compdef] )); then
    source <(command uclip completion zsh)
  fi
fi

uclip() {
  builtin emulate -L zsh
  builtin setopt no_xtrace no_verbose

  if [[ -o interactive && -o zle && -t 0 && -t 1 && -t 2 ]] \
    && (( ZSH_SUBSHELL == 0 && $# >= 1 )) \
    && [[ "$1" == (i|interactive) ]]; then
    local arg value
    for arg in "${@:2}"; do
      case "$arg" in
        --)
          break
          ;;
        -h|--help|--print-id|--print-text)
          command uclip "$@"
          return $?
          ;;
      esac
    done

    # The final dot keeps command substitution from stripping trailing newlines.
    value=$(UCLIP_SHELL_PROMPT=1 command uclip "$@" && builtin printf '.') || return $?
    value=${value%.}
    [[ -n "$value" ]] || return 0
    builtin print -rz -- "$value"
    return $?
  fi

  command uclip "$@"
}
