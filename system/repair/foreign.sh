#!/usr/bin/env bash
# The scan and the confirmed switch both query the current package lists.
# A package may have disappeared or moved repositories since the scan.
set -u
case ${1:-} in --probe|--switch) ;; *) exit 2 ;; esac

candidates=()
while IFS= read -r name; do
    case $name in ''|caelestia++*|*-debug) continue ;; esac
    candidates+=("$name")
done < <(pacman -Qmq 2>/dev/null)

matches=()
samples=""
if (( ${#candidates[@]} )); then
    # Some names are expected to be missing. Each matching package may
    # appear in multiple repositories, in the configured preference order.
    while read -r name repo; do
        matches+=("$name")
        (( ${#matches[@]} <= 12 )) && samples+="$name($repo) "
    done < <(LC_ALL=C pacman -Si -- "${candidates[@]}" 2>/dev/null | awk '
        $1 == "Repository" && $2 == ":" { repo = $3 }
        $1 == "Name" && $2 == ":" && repo && !seen[$3]++ { print $3, repo }
    ')
fi

if [[ $1 == --probe ]]; then
    echo "foreignrepo|${#matches[@]}|$samples"
elif (( ${#matches[@]} )); then
    exec pacman -S --noconfirm -- "${matches[@]}"
else
    echo "No matching packages remain."
fi
