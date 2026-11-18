#!/bin/bash
# Linux Booster check: seeds a profile's cookie file with an X cookie and another site's
# cookie (profile closed), then Booster is run from the app; afterwards only X's stays.
#   bash linux-boost.sh seed | check
D=$HOME/.local/share/com.artika.super/profiles/x-u2-p1
case "$1" in
  seed)
    mkdir -p "$D"
    exp=$(( $(date +%s) + 86400 ))
    printf '# HTTP Cookie File\n#HttpOnly_.x.com\tTRUE\t/\tTRUE\t%s\tartika_marker\tlinux-keep\n.example.com\tTRUE\t/\tFALSE\t%s\ttracker\tjunk\n' "$exp" "$exp" > "$D/cookies"
    mkdir -p "$D/WebKitCache/Version 17" && echo cache > "$D/WebKitCache/Version 17/blob"
    cat "$D/cookies"; ls "$D" ;;
  check)
    echo "--- cookies after Booster:"; cat "$D/cookies"; echo "--- folders:"; ls "$D" ;;
esac
