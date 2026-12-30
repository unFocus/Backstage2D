#!/bin/bash
# run.sh W H SCALE static|live max|def secs
S=$(dirname "$0"); W=$1 H=$2 SC=$3
export XDG_STATE_HOME=$S/state XDG_CONFIG_HOME=$S/config; mkdir -p $S/state $S/config
rm -rf $S/state/*
export GDK_DEBUG=no-portals GIO_USE_VFS=local GTK_A11Y=none
export BENCH_FILE=$S/stage.txt; rm -f $S/stage.txt
export XDG_CURRENT_DESKTOP=KDE BACKSTAGE_PROJECT=$PWD/samples/bounce.bs2d
export BENCH=$4 BACKSTAGE_AUDIO=off; [ "$5" = max ] && export BENCH_MAX=1
[ -n "$6" ] && export GSK_RENDERER=$6
unset WAYLAND_DISPLAY DISPLAY
dbus-run-session -- timeout 16 kwin_wayland --virtual --width $W --height $H --scale $SC --no-lockscreen --socket bench-$$ \
  -- $PWD/target/release/backstage_tools > $S/out.txt 2>&1
L=$(tail -1 $S/stage.txt | grep -o 'size.*'); grep "$L" $S/stage.txt >> $S/out.txt 2>/dev/null
python3 - $S/out.txt "$*" <<'P'
import sys,re,statistics as st
L=open(sys.argv[1]).read().split('\n')
i=[k for k,l in enumerate(L) if l.startswith('TICK 5')]
if not i: print("FAILED"); print('\n'.join(L[-15:])); sys.exit()
L=L[i[0]:]
def q(v): return f"{st.median(v):.2f} (p95 {sorted(v)[int(len(v)*.95)]:.2f})" if v else '-'
g={k:[] for k in('encode','gpu','write')}; rd=[];pt=[];fps=[];size=''
for l in L:
    m=re.search(r'STAGE encode (\S+) gpu (\S+) write (\S+) size (\S+)',l)
    if m:
        for k,x in zip(g,m.groups()): g[k].append(float(x))
        size=m[4]
    m=re.match(r'READ (\S+)',l);  rd+= [float(m[1])] if m else []
    m=re.match(r'PAINT (\S+)',l); pt+= [float(m[1])] if m else []
    m=re.match(r'TICK \d+ fps (\d+)',l); fps+= [int(m[1])] if m else []
import collections
gsk=[l for l in open(sys.argv[1]) if l.startswith('GSK')]
print(sys.argv[2],gsk[0].strip() if gsk else '',"stage",size,"fps",fps[1:-1]); 
print("   encode",q(g['encode']),"| gpu+readback",q(g['gpu']),"| ring write",q(g['write']),"| ring read",q(rd),"| gtk paint",q(pt),len(pt))
P
