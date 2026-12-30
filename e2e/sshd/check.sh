#!/bin/bash
# Confirms with the system's own ssh that the test server behaves as each test expects.
cd "$(dirname "$0")"
s() { ssh -F /dev/null -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o BatchMode=yes -o IdentitiesOnly=yes -i ../.run/ssh/id_ed25519 "$@" 2>&1 | tail -1; }
for p in 2201 2204 2205 2206; do s -p $p tester@127.0.0.1 "echo $p: key accepted" & done
echo "2202: $(s -p 2202 tester@127.0.0.1 true)" &
echo "2203: $(s -p 2203 tester@127.0.0.1 true)" &
wait
