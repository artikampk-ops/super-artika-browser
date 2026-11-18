#!/bin/bash
ps -eo pid,ppid,rss,comm,args | grep -i -E 'webkit|bwrap' | grep -v grep | cut -c1-220
echo ---
for p in $(ls /proc | grep -E '^[0-9]+$'); do e=$(readlink /proc/$p/exe 2>/dev/null); case "$e" in *WebKit*|*bwrap*) echo "$p $e";; esac; done
echo "threads of app: $(ls /proc/$(pgrep -x super-artika)/task | wc -l)"
