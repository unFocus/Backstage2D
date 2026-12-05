#!/usr/bin/env bash
# Lists input devices and whether each reports pen pressure and tilt, from
# the kernel's device list (no root needed). See "Checking a pen" in
# docs/platforms.md: the digitizer can claim tilt a given pen doesn't send,
# so confirm it live (Krita's Tablet Tester) too.
set -euo pipefail
awk '
/^N:/ { name = substr($0, 4) }
/^B: ABS=/ {
    n = split(substr($0, 8), w, " ")
    v = strtonum("0x" w[n])
    printf "%-50s pressure: %-3s tilt: %s\n", name,
        (and(rshift(v, 24), 1) ? "yes" : "no"),
        (and(rshift(v, 26), 3) == 3 ? "yes" : "no")
}' /proc/bus/input/devices
