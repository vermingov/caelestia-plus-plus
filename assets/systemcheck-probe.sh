#!/usr/bin/env bash
# Probe half of the system scan. Runs unprivileged,
# prints one machine-readable "key|field|field" line per check and never
# blocks: anything that can stall is timeout-wrapped, anything optional is
# guarded. Values must not contain "|" (tr'd away where user data flows in).
#
#   $1  shell checkout directory
#   $2  reserved for older shells
#   $3  space-separated list of runtime binaries to probe
#   $4  --startup limits the scan to setup and sandrunner link checks
set -u

SHELLDIR=${1:?shell dir}
BINS=${3:-}

privileged_versions() {
    local f unit repo_ver inst_ver en
    source "$SHELLDIR/assets/root-versions.sh"
    for f in max-perf anti-heat dynamic bed-mode redguard redwall; do
        case "$f" in
            redguard|redwall) unit="${f}d.service" ;;
            *) unit="$f-sync.path" ;;
        esac
        read_half_versions "$SHELLDIR/system/$f/install.sh" "/etc/caelestia/$f.version"
        if systemctl is-enabled -q "$unit" 2>/dev/null; then en=1; else en=0; fi
        echo "ver|$f|${repo_ver:-0}|${inst_ver:-0}|$en"
    done
}

sandrunner_link() {
    local sr_link sr_path
    # sandrunner is user-level (no root half): a symlink in ~/.local/bin is the
    # whole install (its packages are probed via the binaries list). Also report
    # whether ~/.local/bin is on PATH.
    sr_link=missing
    [[ -f $SHELLDIR/system/sandrunner/sandrunner &&
       $HOME/.local/bin/sandrunner -ef $SHELLDIR/system/sandrunner/sandrunner ]] && sr_link=ok
    case ":$PATH:" in *":$HOME/.local/bin:"*) sr_path=ok ;; *) sr_path=missing ;; esac
    echo "sandrunner|$sr_link|$sr_path"
}

portal_packages() {
    local p packages=(xdg-desktop-portal-hyprland qt6-wayland)
    local -A installed=()
    while IFS= read -r p; do
        [[ -n $p ]] && installed[$p]=ok
    done < <(pacman -Qq "${packages[@]}" 2>/dev/null)
    for p in "${packages[@]}"; do
        echo "pkg|$p|${installed[$p]:-missing}"
    done
}

quickshell() {
    local config=${XDG_CONFIG_HOME:-$HOME/.config} qs_version nice
    # A leftover binary alone does not mean this desktop uses Quickshell.
    # Check the same QML locations and startup choices as cae and doctor.sh.
    [[ -f $config/quickshell/caelestia/shell.qml || -f /etc/xdg/quickshell/caelestia/shell.qml ]] || return 0
    grep -qE '^[[:space:]]*-- cae starts from cae-shell\.service now:' "$HOME/.config/hypr/hyprland/execs.lua" 2>/dev/null && return 0
    timeout 5 systemctl --user is-enabled --quiet cae-shell.service >/dev/null 2>&1 && return 0

    # A running legacy shell can outlive a Qt update that broke its binary.
    qs_version=$(timeout 20 qs --version 2>&1) && echo "qsbin|ok" || echo "qsbin|broken|$(grep -o 'undefined symbol.*' <<< "$qs_version" | head -1 | cut -c1-120 | tr '|' '/')"

    # The probe's parent may be the native settings panel. Only diagnose
    # the scheduler for the user's own Caelestia Quickshell process.
    nice=$(ps -u "$UID" -o ni=,args= 2>/dev/null | awk '
        $2 ~ /(^|\/)(qs|quickshell)$/ && $3 == "-c" && $4 == "caelestia" && $5 != "ipc" { print $1; exit }
    ')
    if [[ $nice =~ ^[1-9][0-9]*$ ]]; then
        echo "qsnice|$nice|$(systemctl is-active ananicy-cpp 2>/dev/null)"
    fi
}

# --- Shell runtime -----------------------------------------------------------
for b in $BINS; do
    command -v "$b" >/dev/null 2>&1 && echo "bin|$b|ok" || echo "bin|$b|missing"
done

if [[ ${4:-} == --startup ]]; then
    privileged_versions
    sandrunner_link
    portal_packages
    exit 0
fi

ppd_state=$(systemctl is-active power-profiles-daemon 2>&1) && echo "ppd|active" || echo "ppd|inactive"
echo "pmconflict|$(pacman -Qq tlp auto-cpufreq laptop-mode-tools tuned tuned-ppd 2>/dev/null | tr '\n' ' ')"
echo "ppdunit|$(systemctl is-enabled power-profiles-daemon 2>&1 | head -1 | cut -c1-40 | tr '|' '/')|$(head -1 <<< "$ppd_state" | cut -c1-20)"
[ -f "$HOME/.face" ] && echo "face|ok" || echo "face|missing"
grep -qs 'IgnorePkg.*caelestia' /etc/pacman.conf && echo "ignpkg|ok" || echo "ignpkg|missing"
timeout 5 caelestia --version >/dev/null 2>&1 && echo "cli|ok" || echo "cli|broken"
quickshell

privileged_versions
echo "gitdirty|$(git -C "$SHELLDIR" status --porcelain 2>/dev/null | grep -c .)"

sandrunner_link

# --- Notification daemon ownership ---------------------------------------------
# Whoever owns org.freedesktop.Notifications on the session bus renders every
# notification. If that is not this quickshell, the shell's own (much nicer)
# notifications never appear — a stray dunst/mako/swaync grabbed the name
# first. Report the owning process and, if it is a systemd user unit, which
# one, so the scan can offer to stop it and hand notifications back.
nowner=$(busctl --user call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus GetNameOwner s org.freedesktop.Notifications 2>/dev/null | awk '{print $2}' | tr -d '"')
ncomm=""; nunit=""
if [ -n "$nowner" ]; then
    npid=$(busctl --user call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus GetConnectionUnixProcessID s "$nowner" 2>/dev/null | awk '{print $2}')
    [ -n "$npid" ] && ncomm=$(tr -d '\0' < "/proc/$npid/comm" 2>/dev/null)
    # Only a dedicated daemon unit is safe to mask. A daemon started from the
    # compositor's exec-once shares the compositor's own cgroup unit
    # (wayland-wm@…, graphical-session, the session scope) — masking that
    # would kill the desktop, so those are never treated as the culprit unit.
    [ -n "$npid" ] && nunit=$(grep -oE '[a-zA-Z0-9@._-]+\.service' "/proc/$npid/cgroup" 2>/dev/null | grep -viE 'user@|init\.scope|wayland-wm|graphical-session|hyprland|plasma|gnome-session|session\.slice' | head -1)
fi
echo "notifowner|${ncomm:-none}|${nunit}"

# --- Hyprland ----------------------------------------------------------------
hc=$(timeout 5 hyprctl configerrors 2>/dev/null | grep -vi 'no errors' | grep .) || true
echo "hyprerr|$(printf '%s' "$hc" | grep -c .)|$(printf '%s' "$hc" | head -1 | cut -c1-140 | tr '|' '/')"
portal_packages
echo "portals|$(pacman -Qq 2>/dev/null | grep '^xdg-desktop-portal-' | grep -v hyprland | grep -v gtk | tr '\n' ' ')"
systemctl --user is-active -q xdg-desktop-portal 2>/dev/null && echo "portalsvc|active" || echo "portalsvc|inactive"
pgrep -f 'polkit-gnome-auth|polkit-kde-auth|lxpolkit|hyprpolkitagent|mate-polkit|xfce-polkit' >/dev/null && echo "polkitagent|ok" || echo "polkitagent|missing"

# Monitors running below their panel's best refresh rate (same resolution)
timeout 5 hyprctl monitors -j 2>/dev/null \
    | python3 "$SHELLDIR/assets/systemcheck-refresh.py" 2>/dev/null || echo "refresh|0|"

# --- Packages / distro -------------------------------------------------------
osid=$(awk -F= '$1 == "ID" {gsub("\"", "", $2); print $2}' /etc/os-release 2>/dev/null)
echo "osid|$osid"
echo "kernel|$(uname -r)"
echo "cachyrepos|$(grep -c '^\[cachyos' /etc/pacman.conf 2>/dev/null)"

bash "$SHELLDIR/system/repair/foreign.sh" --probe

if [ -n "$(find /var/lib/pacman/sync -name '*.db' -mtime -14 2>/dev/null | head -1)" ]; then
    echo "dbage|fresh"
else
    echo "dbage|stale"
fi
pn=$(find /etc -name '*.pacnew' -o -name '*.pacsave' 2>/dev/null | head -20)
echo "pacnew|$(printf '%s' "$pn" | grep -c .)|$(printf '%s' "$pn" | head -6 | tr '\n' ' ' | tr '|' '/')"
if [ -e /var/lib/pacman/db.lck ] && ! pgrep -x pacman >/dev/null; then echo "paclock|stale"; else echo "paclock|ok"; fi
pacman -Qtdq 2>/dev/null | awk 'NF { n++; if (n <= 10) names = names $0 " " }
    END { printf "orphans|%d|%s\n", n, names }'
echo "paccache|$(du -sBG /var/cache/pacman/pkg 2>/dev/null | cut -f1 | tr -d G)|$(command -v paccache >/dev/null && echo 1 || echo 0)"
# Per-file warnings on stderr carry the reason; count only files that are
# actually gone. Running unprivileged, root-only paths (/boot, /var/named)
# read as "Permission denied" — those are fine, root sees them.
cor=$(LC_ALL=C pacman -Qk 2>&1 >/dev/null | awk -F': ' '/No such file or directory/ {print $2}' | sort -u) || true
echo "corrupt|$(printf '%s' "$cor" | grep -c .)|$(printf '%s' "$cor" | head -8 | tr '\n' ' ')"

# --- System health -----------------------------------------------------------
failed_units() {
    local key=$1
    shift
    systemctl "$@" --failed --no-legend --plain 2>/dev/null | awk -v key="$key" '
        NF { n++; names = names $1 " " }
        END { printf "%s|%d|%s\n", key, n, names }'
}
failed_units failed
failed_units userfailed --user
echo "journal|$(journalctl -b -p err -q --no-pager 2>/dev/null | grep -c .)"
echo "coredumps|$(timeout 5 coredumpctl list --since -24h --no-legend -q 2>/dev/null | grep -c .)"
echo "disk|$(df --output=pcent / 2>/dev/null | tail -1 | tr -d ' %')"
echo "swap|$(awk '/SwapTotal/{print $2}' /proc/meminfo)"

rootdev=$(findmnt -no SOURCE / 2>/dev/null | sed 's/\[.*//')
ssd=0
[ -n "$rootdev" ] && [ "$(lsblk -dno rota "$rootdev" 2>/dev/null | tr -d ' ')" = "0" ] && ssd=1
systemctl is-enabled -q fstrim.timer 2>/dev/null && trim=1 || trim=0
echo "fstrim|$trim|$ssd"

systemctl is-active -q rtkit-daemon 2>/dev/null && echo "rtkit|active" || echo "rtkit|inactive"
echo "governor|$(cat /sys/devices/system/cpu/cpufreq/policy0/scaling_governor 2>/dev/null)"
if locale 2>&1 >/dev/null | grep -q .; then echo "locale|bad"; else echo "locale|ok"; fi
echo "ntp|$(timedatectl show -p NTP --value 2>/dev/null)"

# --- Audio -------------------------------------------------------------------
systemctl --user is-active -q pipewire 2>/dev/null && echo "pipewire|active" || echo "pipewire|inactive"
if command -v pactl >/dev/null; then
    echo "dupsinks|$(timeout 5 pactl list short sinks 2>/dev/null | awk '{print $2}' | sort | uniq -d | tr '\n' ' ')"
else
    echo "dupsinks|"
fi
