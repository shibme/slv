#compdef slv
# Suggestions of slv for zsh. They come from slv itself. Nothing else in the line is ever run.

_slv() {
    local tab=$'\t' program=${${(Q)words[1]}/#\~\//$HOME/} typed=${(Q)PREFIX} line name
    local -a before answer names items keys shown
    (( $+commands[$program] )) || [[ -x $program && $program == */* ]] || program=slv

    # zsh finds out by itself what fits. It only has to be clear what is being typed: an option, or
    # one more name behind a comma.
    case $typed in
        *[,=]*) typed=${(M)typed##*[,=]} ;;
        --*) typed=-- ;;
        -*) typed=- ;;
        *) typed= ;;
    esac
    before=("${(@Q)words[2,CURRENT-1]}")
    answer=("${(@f)$($program __complete "${before[@]}" "$typed" 2> /dev/null)}")
    [[ $PREFIX == -*=* ]] && compset -P '*='
    for line in "${(@)answer[1,-2]}"; do
        name=${line%%$tab*}
        names+=("${${name//\\/\\\\}//:/\\:}")
        items+=("$names[-1]${${line#"$name"}/$tab/:}")
        # Nobody reads a key, and it can be longer than the window. What comes after it has to fit, too.
        [[ $name == SLV_EPK_* ]] || continue
        keys+=("$name")
        shown+=("${(r:COLUMNS / 2:)name##*,}${${line#"$name"}/$tab/  -- }")
    done
    (( $#keys )) && compadd -l -V suggestion -d shown -a keys && return
    # Names with a backslash only stay as they are if they are also in a list of their own.
    _describe -V 'suggestion' items ${${(M)names:#*\\\\*}:+names} && return
    [[ $answer[-1] == :0 ]] && _files
}

if [[ $funcstack[1] == _slv ]]; then
    _slv "$@"
else
    # Without anything else that sets it up, zsh has no completion at all.
    (( $+functions[compdef] )) || { autoload -Uz compinit && compinit -i }
    compdef _slv slv
fi
