# Sourced by cae after handing off to the new checkout. A Git reset alone
# leaves systemd starting the same broken executable.
native_backup=
native_confirmed=false

install_binaries() {
    local tool output
    if ! command -v cargo >/dev/null; then
        [[ ! -x $SHELL_DIR/cae-shell/install.sh ]] || die "cargo is needed to update cae-shell. Install Rust and run 'cae' again."
        return 0
    fi

    say "checking the Rust binaries"
    for tool in cli tools; do
        [[ -x $SHELL_DIR/$tool/install.sh ]] || continue
        if "$SHELL_DIR/$tool/install.sh" >/dev/null 2>&1; then
            step "$tool current"
        else
            warn "$tool did not build. Features that require the updated binary may be unavailable."
        fi
    done

    [[ -x $SHELL_DIR/cae-shell/install.sh ]] || return 0
    mkdir -p "$BIN_DIR"
    native_backup=$(mktemp -d "$BIN_DIR/.cae-update.XXXXXXXX")
    # An EXIT trap can see status 0 after a signal interrupts a child.
    # Only a successfully verified restart commits the new installation.
    trap finish_update EXIT
    # Bash can otherwise ignore an interrupt if the foreground child
    # completes successfully while it is waiting.
    trap 'exit 129' HUP
    trap 'exit 130' INT
    trap 'exit 143' TERM
    if ! output=$("$SHELL_DIR/cae-shell/install.sh" --defer-restart "$native_backup" 2>&1); then
        printf '%s\n' "$output" >&2
        die "cae-shell failed to install. Fix the error above and run 'cae' again."
    fi
    step "cae-shell current"
}

restore_native() {
    local unit=${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/$CAE_UNIT
    local path saved installed link failed=0
    for path in "$BIN_DIR/cae-shell" "$unit"; do
        saved=$native_backup/${path##*/}
        # A relative symlink can be dangling inside the backup directory.
        [[ -f $saved || -L $saved ]] || continue
        installed=${CARGO_TARGET_DIR:-$SHELL_DIR/cae-shell/target}/release/cae-shell
        if [[ $path == "$unit" ]]; then
            installed=$native_backup/next.service
            [[ -f $installed ]] || installed=$SHELL_DIR/cae-shell/$CAE_UNIT
        fi
        if [[ -L $saved ]]; then
            # A relative link can resolve to the new binary from here.
            link=$(readlink "$saved") || return 1
            [[ -L $path && $(readlink "$path") == "$link" ]] && continue
        elif [[ $saved -ef $path ]]; then
            continue
        fi
        if [[ -L $path ]] || { [[ -e $path ]] && ! cmp -s "$installed" "$path"; }; then
            warn "$path changed during the update. Leaving it alone."
            failed=1
            continue
        fi
        if [[ -L $saved ]]; then
            ln -sfnT -- "$link" "$path" || return 1
        else
            mv -fT "$saved" "$path" || return 1
        fi
        if [[ $path == "$unit" ]]; then
            systemctl --user daemon-reload || return 1
        fi
    done
    return "$failed"
}

finish_update() {
    cleanup_root_script
    if ! $native_confirmed && ! restore_native; then
        warn "could not restore the previous installation. Check $native_backup"
        return 1
    fi
    rm -f -- "$native_backup"/{cae-shell,cae-shell.new,copy,bar_ready.py,next.service} "$native_backup/$CAE_UNIT"
    rmdir "$native_backup"
}

recover_shell() {
    local updated_head=$1 now retry=false
    if [[ -n $native_backup && ( -f $native_backup/cae-shell || -L $native_backup/cae-shell ||
                                -f $native_backup/$CAE_UNIT || -L $native_backup/$CAE_UNIT ) ]]; then
        warn "restoring the previous native installation"
        restore_native || die "could not restore the previous installation"
        retry=true
    fi

    now=$(git -C "$SHELL_DIR" rev-parse HEAD)
    if [[ $now != "$updated_head" ]]; then
        warn "checkout changed during the update. Leaving it alone."
    elif [[ -n $PREVIOUS_HEAD && $now != "$PREVIOUS_HEAD" ]]; then
        # The previous release might predate the bar check.
        if [[ -n $native_backup ]]; then
            cp "$BAR_CHECK" "$native_backup/"
            BAR_CHECK=$native_backup/bar_ready.py
        fi
        warn "rolling the checkout back to ${PREVIOUS_HEAD:0:8}"
        if git -C "$SHELL_DIR" reset --keep "$PREVIOUS_HEAD" >/dev/null 2>&1; then
            retry=true
        else
            warn "could not roll back without losing local changes. Leaving the checkout alone."
        fi
    fi
    if $retry && restart_shell; then
        die "update failed. The previous shell is running again. Report the log above."
    fi

    # A previous migration's backups may predate the user's edits. Offer
    # a temporary desktop without undoing their session configuration.
    if standalone && systemctl --user is-failed --quiet "$CAE_UNIT" &&
        quickshell_to_fall_back_on && timeout 20 qs --version >/dev/null 2>&1; then
        warn "trying Quickshell for this session"
        if start_quickshell; then
            die "update failed. Quickshell is running for this session. The login configuration was left alone."
        fi
    fi
    die "could not confirm a running shell. Try: $(no_shell_advice)"
}
