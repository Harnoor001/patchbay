#!/bin/bash
# Makes throwaway keys and starts the test server. Nothing here touches ~/.ssh.
set -e
cd "$(dirname "$0")"
RUN=../.run; mkdir -p $RUN/keys $RUN/ssh; chmod 700 $RUN/ssh
gen() { [ -f "$RUN/ssh/$1" ] || ssh-keygen -q -f "$RUN/ssh/$1" "${@:2}"; }
gen id_ed25519 -t ed25519 -N '' -C 'plain ed25519'
gen locked_ed25519 -t ed25519 -N 'open sesame' -C 'has a passphrase'
gen team_rsa -t rsa -b 3072 -N '' -C 'team rsa'
gen lab_ecdsa -t ecdsa -b 384 -N '' -C 'lab ecdsa'
gen old_pem -t rsa -b 3072 -m PEM -N '' -C 'pem format'
gen old_pem_locked -t rsa -b 3072 -m PEM -N 'open sesame' -C 'pem with passphrase'
gen stranger -t ed25519 -N '' -C 'not authorised anywhere'
# An authority for certificates. Kept out of ssh/, which the tests use as a home folder.
[ -f $RUN/keys/ca ] || ssh-keygen -q -f $RUN/keys/ca -t ed25519 -N '' -C 'the test authority'
mkdir -p $RUN/certs
certify() { # name user valid
  cp $RUN/ssh/$1.pub $RUN/certs/$1.pub && ssh-keygen -q -s $RUN/keys/ca -I "$1 for $2" -n "$2" -V "$3" $RUN/certs/$1.pub
}
certify stranger tester always:forever; certify lab_ecdsa somebody-else always:forever
certify old_pem tester 20200101:20200201
cat $RUN/ssh/{id_ed25519,locked_ed25519,team_rsa,lab_ecdsa,old_pem,old_pem_locked}.pub > $RUN/keys/authorized_keys
docker compose up -d --build --quiet-pull 2>&1 | tail -3
# Docker opens the port before sshd is up, so wait for the greeting itself on the last port.
for i in $(seq 60); do
  if (exec 3<>/dev/tcp/127.0.0.1/2209; read -r -t 1 line <&3; [[ $line == SSH-2.0* ]]) 2>/dev/null; then exit 0; fi
  sleep 0.25
done
echo "test server did not start" >&2; docker logs patchbay-test-sshd | tail; exit 1
