#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0
# DCO sign-off gate: every non-merge commit in BASE..HEAD must carry a
# "Signed-off-by: Name <email>" trailer (see CONTRIBUTING.md).
set -euo pipefail

if [ "$#" -ne 2 ]; then
  echo "usage: scripts/check-dco.sh BASE_SHA HEAD_SHA" >&2
  exit 2
fi

base="$1"
head="$2"
fail=0
count=0
for sha in $(git rev-list --no-merges "$base..$head"); do
  count=$((count + 1))
  if ! git log -1 --format=%B "$sha" | grep -qE '^Signed-off-by: .+ <[^<>@ ]+@[^<>@ ]+>$'; then
    subject="$(git log -1 --format=%s "$sha")"
    echo "[check-dco] FAIL: $sha (${subject}) has no Signed-off-by trailer; use 'git commit -s'" >&2
    fail=1
  fi
done

if [ "$fail" -eq 0 ]; then
  echo "[check-dco] OK ($count commits)"
fi
exit "$fail"
