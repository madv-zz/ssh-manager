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
"$@" "$program" connect "$(id -un)@127.0.0.1" -p 2222 -i "$tmp/user" & app=$!
trap 'kill $app $screen $sshd 2>/dev/null || true' EXIT
shot() { xwd -root -silent | convert xwd:- -crop 900x560+0+0 "target/e2e/$1.png"; }
type_line() { xdotool type --delay 30 "$1"; xdotool key Return; sleep 1; }

sleep 4
shot 1-host-key
xdotool mousemove 433 331 click 1 # "Trust this once"
sleep 3
xdotool windowfocus "$(xdotool search --name ssh-manager | head -1)"
type_line 'printf "\e[32mgreen\e[0m \e[7minverse\e[0m\n"; stty size'
type_line 'sleep 100'
xdotool key ctrl+c
type_line 'echo after-interrupt'
shot 2-shell
ticks() { awk '{print $14+$15}' "/proc/$app/stat"; }
before=$(ticks); sleep 10
echo "idle processor ticks in 10 s: $(($(ticks) - before))"
grep VmRSS "/proc/$app/status"
