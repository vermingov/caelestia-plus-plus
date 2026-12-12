#!/usr/bin/env bash
# Scan each desktop file once. Keep executable lookup in Bash so shell
# builtins and absolute paths behave just like the other system checks.
set -u

# NUL ends a record. The rest of the record is the exact filename.
for d in "$@"; do
    [[ -d $d ]] || continue
    for f in "$d"/*.desktop; do
        [[ -f $f ]] || continue
        malformed=0; skip=0; try_line=""; exec_line=""
        # Large desktop files can contain thousands of translations.
        while mapfile -n 128 -t lines && (( ${#lines[@]} )); do
            for line in "${lines[@]}"; do
                case "$line" in
                    NoDisplay=true*|OnlyShowIn=*) skip=1 ;;
                    TryExec=*) [[ -n $try_line ]] || try_line=${line%$'\r'} ;;
                    Exec=*) [[ -n $exec_line ]] || exec_line=${line%$'\r'} ;;
                    ''|$'\r'|'#'*|'['*|*=*) ;;
                    *) malformed=1 ;;
                esac
            done
        done 2>/dev/null < "$f" || continue
        if (( malformed )); then
            printf 'malformed|%s\0' "$f"
        fi
        (( skip )) && continue

        # TryExec names the executable itself. Only Exec has arguments.
        exe=${try_line#*=}
        if [[ -n $exe ]]; then
            exe=${exe%\"}; exe=${exe#\"}
        else
            value=${exec_line#*=}
            value=${value#"${value%%[![:blank:]]*}"}
            exe=${value%%[[:blank:]]*}
            if [[ $exe == env || $exe == /usr/bin/env ]]; then
                value=${value#"$exe"}
                # Only scan simple assignments. An env option may consume
                # more arguments, so skip that launcher when uncertain.
                while :; do
                    value=${value#"${value%%[![:blank:]]*}"}
                    exe=${value%%[[:blank:]]*}
                    [[ $exe == -* ]] && continue 2
                    [[ $exe == *=* && ${exe%%=*} != */* ]] || break
                    # Keep "KEY=some value" and KEY="some value" together.
                    if [[ $exe == *\"* ]]; then
                        # Embedded escaped quotes require a real desktop parser.
                        [[ $value == *\"*\"* && $value != *'\"'* ]] || continue 2
                        value=${value#*\"*\"}
                    else
                        value=${value#"$exe"}
                    fi
                done
            fi
            if [[ $exe == \"* ]]; then
                [[ $value == \"*\"* && $value != *'\"'* ]] || continue
                exe=${value#*\"}
                exe=${exe%%\"*}
            fi
        fi
        [[ -n $exe ]] || continue
        if ! command -v "$exe" >/dev/null 2>&1 && [[ ! -x $exe ]]; then
            printf 'broken|%s\0' "$f"
        fi
    done
done
