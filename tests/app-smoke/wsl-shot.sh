#!/bin/bash
# Screenshot of the Linux app window to the given path; optional click on x,y first.
export DISPLAY=:0
W=$(xdotool search --name "Super ARTIKA" | head -1)
[ -n "$2" ] && xdotool mousemove --window "$W" "$2" "$3" click 1 && sleep 2
import -window "$W" "$1"
