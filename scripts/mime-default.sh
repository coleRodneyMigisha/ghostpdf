#!/bin/sh
# Make ghostpdf the default app for PDF at user level (no sudo), and undo it.
#   mime-default.sh set     remember the current defaults, then set dev.ghostpdf.app.desktop
#   mime-default.sh unset   restore what was recorded (only if ghostpdf is still the default)
# Only ~/.config/mimeapps.list (or $XDG_CONFIG_HOME) is touched.
set -eu

APP=dev.ghostpdf.app.desktop
TYPES="application/pdf"
STATE="${XDG_STATE_HOME:-$HOME/.local/state}/ghostpdf/previous-defaults"
CONF="${XDG_CONFIG_HOME:-$HOME/.config}/mimeapps.list"

command -v xdg-mime >/dev/null 2>&1 || { echo "xdg-mime not found" >&2; exit 1; }

# `xdg-mime query default` prints nothing on GNOME here, so read the explicit
# default from the [Default Applications] section of mimeapps.list instead.
explicit() {
    [ -f "$CONF" ] || return 0
    awk -v k="$1" '/^\[/ { s = ($0 == "[Default Applications]") } s && index($0, k "=") == 1 { print substr($0, length(k) + 2); exit }' "$CONF"
}

# What the desktop actually uses (explicit or implied), for display only.
effective() {
    if command -v gio >/dev/null 2>&1; then
        gio mime "$1" 2>/dev/null | sed -n '1s/^[^:]*: //p'
    fi
}

case "${1:-}" in
set)
    mkdir -p "$(dirname "$STATE")"
    if [ ! -f "$STATE" ]; then
        # Empty value = no explicit default was set before.
        : > "$STATE"
        for t in $TYPES; do
            printf '%s=%s\n' "$t" "$(explicit "$t")" >> "$STATE"
            echo "before: $t explicit='$(explicit "$t")' effective='$(effective "$t")'"
        done
    fi
    # shellcheck disable=SC2086
    xdg-mime default "$APP" $TYPES
    for t in $TYPES; do
        echo "now:    $t explicit='$(explicit "$t")' effective='$(effective "$t")'"
    done
    echo "previous explicit defaults recorded in $STATE (undo with: make unset-default)"
    ;;
unset)
    if [ ! -f "$STATE" ]; then
        echo "no recorded previous defaults; nothing to undo"
        exit 0
    fi
    for t in $TYPES; do
        prev=$(sed -n "s|^$t=||p" "$STATE")
        cur=$(explicit "$t")
        if [ "$cur" != "$APP" ]; then
            echo "$t: explicit default is '$cur', not ghostpdf; left alone"
            continue
        fi
        if [ -n "$prev" ]; then
            xdg-mime default "$prev" "$t"
        elif [ -f "$CONF" ]; then
            sed -i "\\|^$t=$APP\$|d" "$CONF"
        fi
        echo "restored: $t explicit='$(explicit "$t")' effective='$(effective "$t")'"
    done
    rm -f "$STATE"
    ;;
*)
    echo "usage: $0 set|unset" >&2
    exit 2
    ;;
esac
