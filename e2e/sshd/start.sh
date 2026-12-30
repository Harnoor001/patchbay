#!/bin/bash
# Ports: 2201 everything allowed | 2202 keyboard-interactive only | 2203 key AND password
#        2204 same as 2201 with different host keys | 2205 RSA host key only | 2206 key only
#        2299 on the container's loopback, so only reachable through a jump host
set -e
for set in a b; do
  mkdir -p /etc/ssh/$set
  for t in ed25519 rsa ecdsa; do ssh-keygen -q -t $t -N '' -f /etc/ssh/$set/$t; done
done
install -d -m 700 -o tester -g tester /home/tester/.ssh
install -m 600 -o tester -g tester /keys/authorized_keys /home/tester/.ssh/authorized_keys

serve() { # port hostkeys extra-options...
  local port=$1 keys=$2; shift 2
  local args=(-D -e -f /dev/null -o Port=$port -o UsePAM=yes -o PidFile=none -o LogLevel=VERBOSE
    -o Subsystem="sftp internal-sftp" -o AcceptEnv="PATCHBAY_*" -o PrintMotd=no -o MaxAuthTries=6 -o MaxStartups=500)
  for k in $keys; do args+=(-h /etc/ssh/$k); done
  for o in "$@"; do args+=(-o "$o"); done
  /usr/sbin/sshd "${args[@]}" &
}
A="a/ed25519 a/ecdsa a/rsa"
echo "Authorised test users only." > /etc/ssh/banner
serve 2201 "$A" PasswordAuthentication=yes KbdInteractiveAuthentication=no Banner=/etc/ssh/banner
serve 2202 "$A" PasswordAuthentication=no KbdInteractiveAuthentication=yes PubkeyAuthentication=no
serve 2203 "$A" PasswordAuthentication=yes KbdInteractiveAuthentication=no AuthenticationMethods=publickey,password
serve 2204 "b/ed25519 b/rsa" PasswordAuthentication=yes KbdInteractiveAuthentication=no
serve 2205 "a/rsa" PasswordAuthentication=yes KbdInteractiveAuthentication=no
serve 2206 "$A" PasswordAuthentication=no KbdInteractiveAuthentication=no
# A small web page on the inside, for port forwards.
mkdir -p /srv/web && echo "hello from the inside" > /srv/web/index.html
(cd /srv/web && exec python3 -m http.server 8099 --bind 127.0.0.1 >/dev/null 2>&1) &
serve 2299 "$A" ListenAddress=127.0.0.1 PasswordAuthentication=yes KbdInteractiveAuthentication=no
wait
