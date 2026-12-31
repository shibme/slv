# Suggestions of slv for Bash. They come from slv itself. Nothing else in the line is ever run.

_slv() {
    local tab=$'\t' line=${COMP_LINE:0:COMP_POINT} words=() names=() descriptions=()
    local i rest word typed option kept quote program answer last text width=0 size differ
    local end_of_quote="'\\''"

    # Bash also splits the line at `=` and `:`. What has no space before it belongs together.
    for ((i = 0; i <= COMP_CWORD; i++)); do
        rest=${line#"${line%%[![:space:]]*}"}
        word=${COMP_WORDS[i]}
        ((i == COMP_CWORD)) && word=$rest
        if ((i > 0)) && [[ $rest == "$line" ]]; then
            words[${#words[@]} - 1]+=$word
        else
            words+=("$word")
        fi
        line=${rest#"$word"}
    done
    typed=${words[${#words[@]} - 1]}
    # Bash only replaces the end of the word, $2. What stays must not be part of the suggestions.
    kept=${typed%"$2"}
    [[ $kept == *[\"\'] ]] && quote=${kept:${#kept}-1}
    kept=${kept//[\"\'\\]/}
    [[ $typed == -*=* ]] && option=${typed%%=*}=
    for i in "${!words[@]}"; do
        words[i]=${words[i]//[\"\'\\]/}
    done

    program=$(type -P -- "${words[0]}") || program=slv
    answer=$("$program" __complete "${words[@]:1}" 2> /dev/null) || return
    while IFS= read -r line; do
        names+=("${line%%"$tab"*}")
        [[ $line == *"$tab"* ]] && line=${line#*"$tab"} || line=
        descriptions+=("$line")
    done <<< "$answer"
    last=$((${#names[@]} - 1))
    # Bash 3, which is part of macOS, can't turn off its own suggestions, or keep the order.
    if [[ $(type -t compopt) == builtin ]]; then
        [[ ${names[last]} == :4 ]] && compopt +o default
        compopt -o nosort 2> /dev/null
    fi

    for ((i = 0; i < last; i++)); do
        text=$option${names[i]}
        text=${text#"$kept"}
        # Bash puts it into the line as it is, and the line must stay what it was: one word more.
        case $quote in
            \') text=${text//\'/$end_of_quote} ;;
            \")
                text=${text//\\/\\\\}
                text=${text//\"/\\\"}
                text=${text//\$/\\\$}
                text=${text//\`/\\\`}
                ;;
            *)
                # Most need nothing for that, and Bash 3 would be slow with a long key.
                if [[ $text == *[!A-Za-z0-9_.,/:=@%+-]* ]]; then
                    rest=${text//[A-Za-z0-9_.,\/:=@%+-]/}
                    [[ $rest == *[[:ascii:]]* ]] && printf -v text %q "$text"
                fi
                ;;
        esac
        COMPREPLY+=("$text")
        ((${#text} > width)) && width=${#text}
    done
    # Bash would put the description of a single suggestion into the line, and these two ways to
    # complete (37 and 42) put every suggestion there.
    ((last < 2 || COMP_TYPE == 37 || COMP_TYPE == 42)) && return
    # Nobody reads a key, and it can be longer than the window. What comes after it has to fit, too.
    size=$((${COLUMNS:-80} - 1))
    [[ ${names[0]} == SLV_EPK_* ]] && size=$((size / 2))
    ((width > size)) && width=$size
    # Bash puts the part that all suggestions begin with into the line. If that is more than what is
    # visible of them, they have to stay as they are.
    for text in "${COMPREPLY[@]}"; do
        [[ ${text:0:width} == "${COMPREPLY[0]:0:width}" ]] || differ=1
    done
    [[ -n $differ ]] || return 0
    for ((i = 0; i < last; i++)); do
        [[ -n ${descriptions[i]} ]] || continue
        printf -v text "%-${width}s  (%s)" "${COMPREPLY[i]:0:width}" "${descriptions[i]}"
        COMPREPLY[i]=${text:0:${COLUMNS:-80} - 1}
    done
}

complete -o default -F _slv slv
