#!/bin/bash
# Starts the server with databases on it. Run sshd/up.sh first, which makes the keys. With
# "cassandra" that one starts too, which takes a gigabyte and about a minute.
set -e
cd "$(dirname "$0")"
docker compose ${1:+--profile "$1"} up -d --build --quiet-pull 2>&1 | tail -3
for i in $(seq 120); do
  if (exec 3<>/dev/tcp/127.0.0.1/2401; read -r -t 1 line <&3; [[ $line == SSH-2.0* ]]) 2>/dev/null; then break; fi
  [ "$i" = 120 ] && { echo "the databases did not start" >&2; docker logs patchbay-test-databases | tail; exit 1; }
  sleep 0.5
done
[ "$1" != cassandra ] || until docker logs patchbay-test-cassandra 2>&1 | grep -q "Starting listening for CQL"; do sleep 1; done
