#!/usr/bin/env bash
# Runs the benchmark; on Linux also shows which way glibc's memcpy goes.
# Needs an idle machine on mains power. Takes about two minutes.
set -euo pipefail
cd "$(dirname "$0")"
cargo build -q --release
b=./target/release/ringcopy
dir=${1:-${XDG_RUNTIME_DIR:-${TMPDIR:-/tmp}}}
"$b" "$dir" 40
if [[ "$(uname -s)" == Linux ]]; then
    ldd --version | head -1
    for ld in /lib64/ld-linux-x86-64.so.2; do "$ld" --list-tunables 2>/dev/null | grep -E 'rep_movsb_threshold|non_temporal_threshold|shared_cache_size' || true; done
    cat /sys/kernel/mm/transparent_hugepage/{enabled,shmem_enabled}
    nt=glibc.cpu.x86_non_temporal_threshold rep=glibc.cpu.x86_rep_movsb_threshold
    one() { echo "== memcpy, $1"; GLIBC_TUNABLES=$2 "$b" "$dir" 8 | grep -E '^ref  memcpy' | head -1; }
    one "always cache-bypassing" "$nt=0x200000"
    one "rep movsb, never cache-bypassing" "$nt=0xfffffffff"
    one "vector loop, never cache-bypassing" "$nt=0xfffffffff:$rep=0xfffffffff"
fi
