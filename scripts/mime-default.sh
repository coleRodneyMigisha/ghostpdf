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
    # Spaces round the = are allowed, and the last entry wins.
    awk -v k="$1" '/^\[/ { s = ($0 == "[Default Applications]"); next }
        s && (i = index($0, "=")) { key = substr($0, 1, i - 1); gsub(/[ \t]/, "", key)
            if (key == k) { v = substr($0, i + 1); sub(/^[ \t]+/, "", v) } }
        END { print v }' "$CONF"
}

# Put back the recorded value (a list of apps is kept as it was), or remove our
# entry if there was none. Written through a symlink, and all at once.
restore() {
    file=$(readlink -f "$CONF")
    cp -p "$file" "$file.ghostpdf" # keeps the file's permissions
    awk -v k="$1" -v prev="$2" -v app="$APP" '
        /^\[/ { s = ($0 == "[Default Applications]") }
        s && (i = index($0, "=")) { key = substr($0, 1, i - 1); gsub(/[ \t]/, "", key)
            v = substr($0, i + 1); gsub(/[ \t]|;$/, "", v)
            if (key == k && v == app) { if (prev != "") print k "=" prev; next } }
        { print }' "$file" > "$file.ghostpdf"
    mv "$file.ghostpdf" "$file"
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
    # Record each type that is not ghostpdf's already, so a choice made since
    # the last "set" is the one that comes back.
    [ -f "$STATE" ] || : > "$STATE"
    for t in $TYPES; do
        cur=$(explicit "$t")
        case "$cur" in "$APP" | "$APP;") continue ;; esac
        { grep -v "^$t=" "$STATE" || true; printf '%s=%s\n' "$t" "$cur"; } > "$STATE.new"
        mv "$STATE.new" "$STATE"
        echo "before: $t explicit='$cur' effective='$(effective "$t")'"
    done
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
        if [ "$cur" != "$APP" ] && [ "$cur" != "$APP;" ]; then
            echo "$t: explicit default is '$cur', not ghostpdf; left alone"
            continue
        fi
        restore "$t" "$prev"
        echo "restored: $t explicit='$(explicit "$t")' effective='$(effective "$t")'"
    done
    rm -f "$STATE"
    ;;
*)
    echo "usage: $0 set|unset" >&2
    exit 2
    ;;
esac
