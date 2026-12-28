#!/bin/sh
# Stands in for ssh in the git tests: records how git called it and runs the
# server command here.
env >"$FAKE_LOG.env"
ulimit -v >"$FAKE_LOG.memory"
printf '%s\n' "$*" >>"$FAKE_LOG"
for last; do :; done
# ssh does not pass these on to a server.
unset $(env | sed -n 's/^\(GIT_[A-Z_]*\)=.*/\1/p')
if [ -n "${FAKE_BEFORE_PUSH:-}" ]; then
    case $last in
    git-receive-pack*) sh "$FAKE_BEFORE_PUSH" >/dev/null 2>&1 ;;
    esac
fi
exec sh -c "$last"
