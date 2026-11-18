#!/bin/bash
# Linux check that a suspended profile's WebKit network process is released (and that the
# profile still opens afterwards). Runs in WSL/Ubuntu with the local test server.
#   bash linux-suspend.sh start <deb>   install the package and start the app
#   (approve the device: node seed.cjs approve)
#   bash linux-suspend.sh run           sign in as the team lead and open 4 X profiles
#   bash linux-suspend.sh login         restart the app (data kept) and sign in as the team lead
#                                       (WSLg gives a window the keyboard only when it opens)
#   bash linux-suspend.sh cookie <profile-key> <name>   that cookie from the profile's store
#   bash linux-suspend.sh stop
set -u
cd "$(dirname "$0")"
export DISPLAY=${DISPLAY:-:0} GDK_BACKEND=x11
LOG=/tmp/super-artika.log
DATA=$HOME/.local/share/com.artika.super

netprocs() {
  for p in $(pgrep -f WebKitNetworkProcess); do
    prof=$(ls -l /proc/$p/fd 2>/dev/null | grep -o 'profiles/[^/]*' | sort -u | tr '\n' ' ')
    rss=$(awk '/VmRSS/{print int($2/1024)}' /proc/$p/status 2>/dev/null)
    echo "  net $p ${rss}MB ${prof:-(shell)}"
  done
}
snapshot() { echo "== $1"; netprocs; echo "  web processes: $(pgrep -fc WebKitWebProcess)"; }
win() { xdotool search --name "Super ARTIKA" | head -1; }
# WSLg can't activate windows for xdotool: click into the window for focus, then send keys.
click() { xdotool mousemove --window "$(win)" "$1" "$2" click 1; sleep 0.5; }
key() { xdotool key --clearmodifiers "$@"; }

case "$1" in
  start)
    dpkg -i "$2" >/dev/null 2>&1 || apt-get -f install -y -qq >/dev/null
    rm -rf "$DATA"
    # Own session, so WebKit helper processes survive the shell that started it.
    ARTIKA_SERVER_URL=http://127.0.0.1:8787 setsid -f super-artika > "$LOG" 2>&1 < /dev/null
    sleep 8; xdotool search --name "Super ARTIKA" | head -1 && echo started ;;
  run)
    user=$(python3 -c 'import json;print(json.load(open("test-server.json"))["EMPLOYEE_USER"])')
    pass=$(python3 -c 'import json;print(json.load(open("test-server.json"))["EMPLOYEE_PASSWORD"])')
    # Username field (window maximised at 1908x975, as WSLg shows it).
    click 1390 502; xdotool type --delay 30 "$user"; key Tab; xdotool type --delay 30 "$pass"; key Return
    sleep 6; snapshot "signed in"
    for n in 1 2 3; do key ctrl+$n; sleep 12; snapshot "opened profile $n"; done
    key ctrl+4; sleep 14; snapshot "opened profile 4 (profile 1 suspended)"
    grep "released the network process" "$LOG" | sed 's/^/  /'
    echo "  x.com cookies kept on disk for profile 1: $(grep -c 'x.com' "$DATA/profiles/x-u2-p1/cookies" 2>/dev/null)"
    key ctrl+1; sleep 12; snapshot "profile 1 opened again"
    import -window "$(xdotool search --name 'Super ARTIKA' | head -1)" /tmp/super-artika.png 2>/dev/null && echo "  screenshot /tmp/super-artika.png" ;;
  login)
    pkill -x super-artika; sleep 1
    ARTIKA_SERVER_URL=http://127.0.0.1:8787 setsid -f super-artika >> "$LOG" 2>&1 < /dev/null
    sleep 8
    user=$(python3 -c 'import json;print(json.load(open("test-server.json"))["EMPLOYEE_USER"])')
    pass=$(python3 -c 'import json;print(json.load(open("test-server.json"))["EMPLOYEE_PASSWORD"])')
    click 1390 502; xdotool type --delay 30 "$user"; key Tab; xdotool type --delay 30 "$pass"; key Return
    sleep 5; echo "signed in" ;;
  cookie) awk -F'	' -v n="$3" '$6 == n { print $1, $6, $7 }' "$DATA/profiles/$2/cookies" 2>/dev/null || echo "no cookie file" ;;
  stop) pkill -f super-artika; echo stopped ;;
esac
