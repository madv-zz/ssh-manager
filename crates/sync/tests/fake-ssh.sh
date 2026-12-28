#!/bin/sh
# Stands in for ssh in the git tests: records how git called it and runs the
# server command here.
env >"$FAKE_LOG.env"
printf '%s\n' "$*" >>"$FAKE_LOG"
for last; do :; done
# ssh does not pass these on to a server.
unset $(env | sed -n 's/^\(GIT_[A-Z_]*\)=.*/\1/p')
exec sh -c "$last"
