# Suggestions of slv for fish. They come from slv itself. Nothing else in the line is ever run.

function __slv_suggest
    set -l typed (string replace -ra -- '[\'"\\\\]' '' (commandline -ct))
    set -l words (commandline -opc)
    set -e words[1]
    # fish finds out by itself what fits. It only has to be clear what is being typed: an option,
    # or one more name behind a comma.
    set -l begin (string match -r -- '^.*[,=]|^--?' "$typed")
    set -l answer (command slv __complete $words "$begin" 2>/dev/null)
    set -l files $answer[-1]
    set -e answer[-1]

    set -l option (string match -r -- '^-[^=]*=' "$typed")
    set -l value (string replace -- "$option" '' "$typed")
    set -l fits
    for line in $answer
        string match -q -- "*$value*" $line; and set fits 1
        echo -- "$option$line"
    end
    if test "$files" = :0 -a -z "$fits"
        for line in (__fish_complete_path "$value")
            echo -- "$option$line"
        end
    end
end

complete -c slv -f -k -a '(__slv_suggest)'
