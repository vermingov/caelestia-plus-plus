# Sourced by cae and System Check. Fill the caller's local repo_ver and
# inst_ver without executing an installer or spawning a pipeline per file.
read_half_versions() {
    local installer=$1 stamp=$2 line
    repo_ver= inst_ver=
    while IFS= read -r line || [[ -n $line ]]; do
        if [[ $line == root_half_version=* ]]; then
            repo_ver=${line#*=}
            break
        fi
    done 2>/dev/null < "$installer" || :
    if [[ -f $stamp ]]; then
        inst_ver=$(<"$stamp") || inst_ver=
    fi
    [[ $repo_ver =~ ^[0-9]+$ ]] || repo_ver=
    [[ $inst_ver =~ ^[0-9]+$ ]] || inst_ver=
}
