#!/bin/bash
# Every check: lints, unit tests, and the end-to-end sections in groups that
# run side by side (each with its own profile and server), next to half a
# minute of random use. What they printed is kept in target/test-logs.
#
#   scripts/test.sh                 debug build
#   E2E_RELEASE=1 scripts/test.sh   release build
#   E2E_DIR=target/universal scripts/test.sh   what scripts/bundle.sh built to ship
cd "$(dirname "$0")/.." || exit 1

# Sections in a group build on what the ones before them opened.
GROUPS_=(
  "palette navigation links dialogs access"
  "downloads tabs extras spaces folders"
  "extensions windows session"
  "wheel sidebar settings blocker pages ink"
  "keeper lists"
  "addons"
)
# A section that is in no group would silently never run.
for s in $(sed -n 's/^if section \([a-z]*\);.*/\1/p' scripts/e2e.sh); do
  case " ${GROUPS_[*]} " in *" $s "*) ;; *) echo "section $s is in no group of $0"; exit 1 ;; esac
done

OUT=target/test-logs; mkdir -p "$OUT"; BAD=0
FLAGS=(); [ -n "$E2E_RELEASE$E2E_DIR" ] && FLAGS=(--release)
build() { [ -n "$E2E_DIR" ] || cargo build -q "${FLAGS[@]}"; }
if ! { cargo clippy -q --all-targets -- -D warnings && build && cargo test -q "${FLAGS[@]}"; } > "$OUT/unit.log" 2>&1; then
  cat "$OUT/unit.log"; echo "FAIL  lints or unit tests"; exit 1
fi
grep "test result" "$OUT/unit.log" | head -1

PIDS=()
for i in "${!GROUPS_[@]}"; do
  E2E_ONLY="${GROUPS_[$i]}" scripts/e2e.sh > "$OUT/$i.log" 2>&1 & PIDS+=($!)
done
scripts/stress.py 30 > "$OUT/stress.log" 2>&1 & STRESS=$!
for i in "${!GROUPS_[@]}"; do
  if wait "${PIDS[$i]}"; then echo "ok    ${GROUPS_[$i]}: $(grep " passed, " "$OUT/$i.log")"
  else BAD=1; echo "FAIL  ${GROUPS_[$i]}"; grep -A2 "FAIL" "$OUT/$i.log" || tail -20 "$OUT/$i.log"; fi
done
if wait "$STRESS"; then echo "ok    stress: $(tail -1 "$OUT/stress.log")"
else BAD=1; echo "FAIL  stress"; cat "$OUT/stress.log"; fi
exit $BAD
