#!/bin/sh
# Stands in for ssh in the git tests: records how git called it and runs the
# server command here.
env >"$FAKE_LOG.env"
ulimit -v >"$FAKE_LOG.memory"
printf '%s\n' "$*" >>"$FAKE_LOG"
for last; do :; done
# ssh does not pass these on to a server.
unset $(env | sed -n 's/^\(GIT_[A-Z_]*\)=.*/\1/p')
# Leave a process of its own writing, then fill the temporary repository.
if [ -n "${FAKE_FLOOD:-}" ]; then
    (
        i=0
        while [ $i -lt 200 ]; do
            touch "$HOME/repository/still-$i"
            i=$((i + 1))
            sleep 0.05
        done
    ) </dev/null >/dev/null 2>&1 &
    echo $! >"$FAKE_LOG.child"
    head -c 70000000 /dev/zero >"$HOME/repository/large"
    exec sleep 10
fi
# Hang while git-upload-pack or git-receive-pack is called, writing into the
# temporary repository from a process of its own. After it, the server command
# runs, so that a push that was not stopped would arrive.
if [ -n "${FAKE_HANG:-}" ]; then
    case $last in
    "$FAKE_HANG "*)
        (
            i=0
            while [ $i -lt 200 ]; do
                touch "$HOME/repository/still-$i"
                i=$((i + 1))
                sleep 0.05
            done
        ) </dev/null >/dev/null 2>&1 &
        echo $! >"$FAKE_LOG.child"
        touch "$FAKE_LOG.hanging"
        sleep 2
        ;;
    esac
fi
# The push arrives, and then the connection does not end.
if [ -n "${FAKE_AFTER_PUSH:-}" ]; then
    case $last in
    git-receive-pack*)
        sh -c "$last"
        touch "$FAKE_LOG.hanging"
        exec sleep 10
        ;;
    esac
fi
if [ -n "${FAKE_BEFORE_PUSH:-}" ]; then
    case $last in
    git-receive-pack*) sh "$FAKE_BEFORE_PUSH" >/dev/null 2>&1 ;;
    esac
fi
exec sh -c "$last"
