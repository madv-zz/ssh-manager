#!/usr/bin/env bash
set -euo pipefail
scripts/build-release.sh 2>&1 | tail -1
program=$CARGO_TARGET_DIR/dist/ssh-manager
tmp=$(mktemp -d)
ssh-keygen -q -N '' -t ed25519 -f "$tmp/host"
ssh-keygen -q -N '' -t ed25519 -f "$tmp/user"
cat >"$tmp/sshd_config" <<C
Port 2222
ListenAddress 127.0.0.1
HostKey $tmp/host
AuthorizedKeysFile $tmp/user.pub
PidFile $tmp/pid
StrictModes no
UsePAM no
C
/usr/sbin/sshd -D -f "$tmp/sshd_config" & sshd=$!
export DISPLAY=:9
Xvfb :9 -screen 0 1280x800x24 >/dev/null 2>&1 & screen=$!
sleep 1
# A few hosts for the list on the left.
mkdir -p ~/.ssh
printf 'Host core-router\n  Tag production\nHost lab-switch\n  Tag vrp\n' >~/.ssh/config
# The first screen offers a vault; Escape goes on without one.
"$@" "$program" connect "$(id -un)@127.0.0.1" -p 2222 -i "$tmp/user" & app=$!
trap 'kill $app $screen $sshd 2>/dev/null || true' EXIT
shot() { xwd -root -silent | convert xwd:- -crop 1100x640+0+0 "target/e2e/$1.png"; }
type_line() { xdotool type --delay 30 "$1"; xdotool key Return; sleep 1; }

sleep 4
# The desktop groups the windows by this name.
[ -n "$(xdotool search --class '^ssh-manager$')" ] || { echo 'no window class' >&2; exit 1; }
echo 'window class: ssh-manager'
# Without a window manager the window has to be given the keyboard.
xdotool windowfocus "$(xdotool search --name ssh-manager | head -1)"
sleep 1
shot 0-setup
xdotool key Escape # skip the setup
sleep 1
shot 0-vault
xdotool key Escape # the vault screen: go on without one
sleep 3
shot 1-host-key
xdotool mousemove 557 398 click 1 # "Trust this once"
sleep 3
xdotool windowfocus "$(xdotool search --name ssh-manager | head -1)"
type_line 'printf "\e[32mgreen\e[0m \e[7minverse\e[0m\n"; stty size'
type_line 'sleep 100'
xdotool key ctrl+c
type_line 'echo after-interrupt'
shot 2-shell

# Triple click the output line, then read the clipboard from outside.
xdotool mousemove 270 348 click --repeat 3 --delay 80 1
sleep 1
echo "clipboard after triple click: $(timeout 5 xclip -o -selection clipboard | head -1)"
# Right click pastes what another program put there; a line without a line
# break goes to the prompt at once and runs on Enter. (With one it is shown
# first, as several lines are below.)
printf 'touch %s/pasted; echo from-outside' "$tmp" | xclip -i -selection clipboard
xdotool mousemove 700 450 click 3
sleep 2
xdotool key Return
sleep 2
shot 3-pasted
[ -e "$tmp/pasted" ] || { echo 'a right click did not paste' >&2; exit 1; }
echo 'pasted by right click: yes'
# Several lines are shown first.
printf 'echo one\necho two\n' | xclip -i -selection clipboard
xdotool click 3
sleep 2
shot 4-confirm
xdotool key Escape
sleep 1
# A tool window is a window of its own: Help, then Updates.
xdotool mousemove 156 12 click 1
sleep 1
xdotool mousemove 175 38 click 1
sleep 3
echo "windows: $(xdotool search --onlyvisible --name 'ssh-manager|updates' | wc -l)"
shot 5-tool-window
# Ctrl+Q in a tool window closes that window, not the program.
xdotool windowfocus "$(xdotool search --onlyvisible --name updates | head -1)"
sleep 1
xdotool key ctrl+q
sleep 2
[ -z "$(xdotool search --onlyvisible --name updates)" ] || { echo 'the tool window stayed' >&2; exit 1; }
kill -0 "$app" || { echo 'the program closed' >&2; exit 1; }
echo 'tool window closed by its own command: yes'
xdotool windowfocus "$(xdotool search --name ssh-manager | head -1)"
sleep 1
ticks() { awk '{print $14+$15}' "/proc/$app/stat"; }
before=$(ticks); sleep 10
echo "idle processor ticks in 10 s: $(($(ticks) - before))"
grep VmRSS "/proc/$app/status"
