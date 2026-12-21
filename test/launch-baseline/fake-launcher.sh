#!/bin/sh
# Copy/link this file under a fake launcher name on the fixture PATH.
# It records the attempted argv and exits without starting Steam, Proton, or a game.
set -eu
record=${WHMM_FAKE_LAUNCHER_RECORD:?set WHMM_FAKE_LAUNCHER_RECORD to a file in the disposable root}
name=${0##*/}
temporary=${record}.tmp
{
  printf '%s\n' "$name"
  for arg in "$@"; do printf '%s' "$arg" | base64 | tr -d '\n'; printf '\n'; done
} > "$temporary"
mv "$temporary" "$record"
exit "${WHMM_FAKE_LAUNCHER_EXIT_CODE:-0}"
