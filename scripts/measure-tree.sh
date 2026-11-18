#!/usr/bin/env bash
# Logs the total RSS and PSS of an app's whole process tree every 10 seconds.
# Use the same script for ARTIKA Browser 1.3.14 and Super ARTIKA M0 so the numbers compare.
#   ./measure-tree.sh artika-browser 15 artika-1.3.14.csv
#   ./measure-tree.sh super-artika-m0 15 m0.csv
# PSS (proportional set size) splits shared pages fairly; it is the better number on Linux.
set -euo pipefail
name="${1:?process name, e.g. artika-browser or super-artika-m0}"
minutes="${2:-15}"
out="${3:-measure-${name}.csv}"
interval=10

tree_pids() {
  local roots
  roots=$(pgrep -x "$name" || true)  # exact name, max 15 chars (see: ps -eo comm)
  [ -z "$roots" ] && return
  ps -eo pid=,ppid= | awk -v roots="$roots" '
    BEGIN { n = split(roots, r, /[ \n]+/); for (i = 1; i <= n; i++) if (r[i] != "") keep[r[i]] = 1 }
    { parent[$1] = $2; pids[NR] = $1 }
    END {
      changed = 1
      while (changed) { changed = 0; for (i in pids) { p = pids[i]; if (!(p in keep) && (parent[p] in keep)) { keep[p] = 1; changed = 1 } } }
      for (p in keep) print p
    }'
}

echo "time,processes,tree_rss_mb,tree_pss_mb,system_available_mb" > "$out"
end=$(( $(date +%s) + minutes * 60 ))
while [ "$(date +%s)" -lt "$end" ]; do
  count=0; rss=0; pss=0
  for pid in $(tree_pids); do
    [ -r "/proc/$pid/smaps_rollup" ] || continue
    count=$((count + 1))
    r=$(awk '/^Rss:/ {print $2}' "/proc/$pid/smaps_rollup"); p=$(awk '/^Pss:/ {print $2}' "/proc/$pid/smaps_rollup")
    rss=$((rss + ${r:-0})); pss=$((pss + ${p:-0}))
  done
  avail=$(awk '/MemAvailable/ {print int($2/1024)}' /proc/meminfo)
  line="$(date -Iseconds),$count,$((rss / 1024)),$((pss / 1024)),$avail"
  echo "$line" | tee -a "$out"
  sleep "$interval"
done
echo "Saved $out"
