#!/bin/bash
# Runs every engine test at once, against the throwaway servers from sshd/up.sh and
# databases/up.sh. The test for Cassandra is left out if that one is not running. About half a minute
# once built. Set KEYCHAIN=1 to include the test that writes to the real login keychain.
set -uo pipefail
cd "$(dirname "$0")/.."
BUILT="$(cargo test -p patchbay-core --no-run 2>&1)" || { echo "$BUILT"; exit 1; }
OUT="$(mktemp -d)"; trap 'rm -rf "$OUT"' EXIT
one() {
  local bin; bin="$PWD/$(sed -n "s|.*(\(target/.*/$1-[0-9a-f]*\)).*|\1|p" <<< "$BUILT" | head -1)"
  (cd crates/patchbay-core && "$bin" "${@:2}") > "$OUT/$1" 2>&1 || touch "$OUT/failed"
}
one patchbay_core & one keys & one config_import &
one features --include-ignored & one live --ignored & one plain --include-ignored & one copies --include-ignored & one ftp --include-ignored &
one databases --include-ignored $(docker ps -q --filter name=patchbay-test-cassandra | grep -q . || echo --skip cassandra) &
[ -z "${KEYCHAIN:-}" ] || one keychain --ignored &
wait
for f in "$OUT"/*; do
  [ "$f" = "$OUT/failed" ] && continue
  echo "$(basename "$f"): $(grep 'test result' "$f")"
  grep -A8 'panicked' "$f"
done
[ ! -e "$OUT/failed" ]
