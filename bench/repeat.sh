#!/usr/bin/env bash
# Copyright 2026 The Dwarpal Authors
# SPDX-License-Identifier: Apache-2.0
#
# Runs bench/run.sh several times and reports the median and spread, so one
# noisy run can't decide the result. The gateway order flips on every run.
#
#   bench/repeat.sh                       # Dwarpal and NGINX, 5 runs
#   RUNS=9 bench/repeat.sh dwarpal nginx kong
#
# Settings (environment): RUNS (default 5) and everything run.sh takes.
set -euo pipefail
cd "$(dirname "$0")"

GATEWAYS=(${*:-dwarpal nginx})
RUNS=${RUNS:-5}
BASE=${OUT:-results/$(date -u +%Y%m%dT%H%M%SZ)-repeat}
mkdir -p "$BASE"

for i in $(seq 1 "$RUNS"); do
    if (( i % 2 )); then order=("${GATEWAYS[@]}"); else
        order=(); for (( j=${#GATEWAYS[@]}-1; j>=0; j-- )); do order+=("${GATEWAYS[$j]}"); done
    fi
    echo "== run $i of $RUNS: ${order[*]}"
    OUT="$BASE/run$i" ./run.sh "${order[@]}" > "$BASE/run$i.log" 2>&1 || {
        echo "run $i failed; see $BASE/run$i.log" >&2; exit 1; }
done

python3 summary.py "$BASE" | tee "$BASE/summary.md"
