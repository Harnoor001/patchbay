#!/bin/bash
# Ports: 2201 everything allowed | 2202 keyboard-interactive only | 2203 key AND password
#        2204 same as 2201 with different host keys | 2205 RSA host key only | 2206 key only
#        2207 host certificate | 2208 one for another name | 2209 one that has expired. All three
#        also take user certificates.
#        2299 on the container's loopback, so only reachable through a jump host
set -e
for set in a b; do
  mkdir -p /etc/ssh/$set
  for t in ed25519 rsa ecdsa; do ssh-keygen -q -t $t -N '' -f /etc/ssh/$set/$t; done
done
cp /keys/ca /etc/ssh/ca && chmod 600 /etc/ssh/ca && cp /keys/ca.pub /etc/ssh/ca.pub
certify() { # set name valid
  mkdir -p /etc/ssh/$1 && ssh-keygen -q -t ed25519 -N '' -f /etc/ssh/$1/ed25519
  ssh-keygen -q -s /etc/ssh/ca -h -I "$1" -n "$2" -V "$3" /etc/ssh/$1/ed25519.pub
}
certify good 127.0.0.1,box.lab always:forever; certify other other.lab always:forever; certify stale 127.0.0.1 20200101:20200201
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
serve 2201 "$A" PasswordAuthentication=yes KbdInteractiveAuthentication=no Banner=/etc/ssh/banner X11Forwarding=yes
serve 2202 "$A" PasswordAuthentication=no KbdInteractiveAuthentication=yes PubkeyAuthentication=no
serve 2203 "$A" PasswordAuthentication=yes KbdInteractiveAuthentication=no AuthenticationMethods=publickey,password
serve 2204 "b/ed25519 b/rsa" PasswordAuthentication=yes KbdInteractiveAuthentication=no
serve 2205 "a/rsa" PasswordAuthentication=yes KbdInteractiveAuthentication=no
serve 2206 "$A" PasswordAuthentication=no KbdInteractiveAuthentication=no
for c in good:2207 other:2208 stale:2209; do
  k=/etc/ssh/${c%:*}/ed25519-cert.pub
  serve ${c#*:} "${c%:*}/ed25519" HostCertificate=$k TrustedUserCAKeys=/etc/ssh/ca.pub PasswordAuthentication=yes KbdInteractiveAuthentication=no
done
# A screen: an X server on 6087, published for X11 tests, and VNC on the inside with a password.
xauth -q -f /etc/ssh/screen add :87 . 0123456789abcdef0123456789abcdef
echo screen87 | vncpasswd -f > /etc/ssh/vnc && chmod 600 /etc/ssh/vnc
Xvnc :87 -listen tcp -auth /etc/ssh/screen -geometry 640x480 -depth 24 -localhost -rfbport 5987 -SecurityTypes VncAuth -PasswordFile /etc/ssh/vnc -AlwaysShared >/dev/null 2>&1 &
# A small web page on the inside, for port forwards.
mkdir -p /srv/web && echo "hello from the inside" > /srv/web/index.html
(cd /srv/web && exec python3 -m http.server 8099 --bind 127.0.0.1 >/dev/null 2>&1) &
serve 2299 "$A" ListenAddress=127.0.0.1 PasswordAuthentication=yes KbdInteractiveAuthentication=no
wait
