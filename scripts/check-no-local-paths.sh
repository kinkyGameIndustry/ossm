#!/usr/bin/env bash
# Fails when one of the given files names a local folder of this machine:
# the home folder, the user name, the checkout or a temporary folder.
#
#   scripts/check-no-local-paths.sh dist/v2.2.4/*.bin
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
patterns=("$HOME" "$root" "/Users/" "/home/$USER/" "/private/tmp/" "/private/var/" "/var/folders/")
[[ ${#USER} -ge 4 ]] && patterns+=("$USER")

status=0
for file in "$@"; do
    for p in "${patterns[@]}"; do
        if LC_ALL=C grep -a -q -F -- "$p" "$file"; then
            echo "$file contains a local path ($p)" >&2
            status=1
        fi
    done
done
exit "$status"
