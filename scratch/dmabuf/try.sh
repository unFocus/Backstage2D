#!/bin/bash
# try.sh W H SCALE SECS VAR=val...
S=$(dirname "$0"); W=$1 H=$2 SC=$3 T=$4; shift 4
export XDG_STATE_HOME=$S/state XDG_CONFIG_HOME=$S/config GDK_DEBUG=no-portals GIO_USE_VFS=local GTK_A11Y=none XDG_CURRENT_DESKTOP=KDE "$@"
unset WAYLAND_DISPLAY DISPLAY
echo "=== $W $H $SC $*"
dbus-run-session -- timeout $T kwin_wayland --virtual --width $W --height $H --scale $SC --no-lockscreen --socket try-$$ -- $S/target/release/dmabuf-try > $S/try.txt 2>&1
grep -E "^(GTK|STAGE|thread)|panic|Gdk-|Gsk-|VUID|critical" $S/try.txt | grep -v "Broken pipe"
