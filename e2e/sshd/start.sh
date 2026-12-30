#!/bin/bash
# Ports: 2201 everything allowed | 2202 keyboard-interactive only | 2203 key AND password
#        2204 same as 2201 with different host keys | 2205 RSA host key only | 2206 key only
#        2207 host certificate | 2208 one for another name | 2209 one that has expired. All three
#        also take user certificates.
#        2211 without SFTP, where `router` finds next to nothing
#        2301 Telnet | 2304 RDP | 2305 VNC | 6087 an X server
#        FTP: 2302 vsftpd | 2303 vsftpd with TLS | 2308 the same with TLS from the start
#             2306 ProFTPD with TLS | 2307 ProFTPD, two connections at most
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
for u in keeper pilot; do
  install -d -m 700 -o $u -g $u /home/$u/.ssh
  install -m 600 -o $u -g $u /keys/authorized_keys /home/$u/.ssh/authorized_keys
done
print() { ssh-keygen -lf /keys/authorized_keys | grep -F "$1" | cut -d' ' -f2; }
cat > /var/log/auth.log <<X
2026-10-01T08:00:00.000000+00:00 box sshd[11]: Accepted publickey for keeper from 10.0.0.9 port 50000 ssh2: ED25519 SHA256:somebodywholeftlongago
2026-11-20T09:30:00.000000+00:00 box sshd[12]: Accepted publickey for keeper from 10.0.0.5 port 50000 ssh2: RSA $(print 'team rsa')
2026-12-03T10:11:12.000000+00:00 box sshd[13]: Accepted publickey for keeper from 10.0.0.4 port 50000 ssh2: RSA $(print 'team rsa')
2026-12-04T10:11:12.000000+00:00 box sshd[14]: Accepted publickey for tester from 10.0.0.7 port 50000 ssh2: ECDSA $(print 'lab ecdsa')
X
chmod 644 /var/log/auth.log

# Something that has been running for a while, once the container has.
su keeper -c 'exec -a "python train.py" sleep infinity' -s /bin/bash &

serve() { # port hostkeys extra-options...
  local port=$1 keys=$2; shift 2
  local args=(-D -e -f /dev/null -o Port=$port -o UsePAM=yes -o PidFile=none -o LogLevel=VERBOSE
    -o AcceptEnv="PATCHBAY_*" -o PrintMotd=no -o MaxAuthTries=6 -o MaxStartups=500)
  [ $port = 2211 ] || args+=(-o Subsystem="sftp internal-sftp")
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
serve 2211 "$A" PasswordAuthentication=yes KbdInteractiveAuthentication=no
serve 2206 "$A" PasswordAuthentication=no KbdInteractiveAuthentication=no
for c in good:2207 other:2208 stale:2209; do
  k=/etc/ssh/${c%:*}/ed25519-cert.pub
  serve ${c#*:} "${c%:*}/ed25519" HostCertificate=$k TrustedUserCAKeys=/etc/ssh/ca.pub PasswordAuthentication=yes KbdInteractiveAuthentication=no
done
# A screen: an X server, which is also a VNC server, which RDP shows as well.
touch /etc/ssh/screen && xauth -q -f /etc/ssh/screen add :87 . 0123456789abcdef0123456789abcdef
echo screen87 | vncpasswd -f > /etc/ssh/vnc && chmod 600 /etc/ssh/vnc
Xvnc :87 -listen tcp -auth /etc/ssh/screen -geometry 640x480 -depth 24 -rfbport 2305 -SecurityTypes VncAuth -PasswordFile /etc/ssh/vnc -AlwaysShared >/dev/null 2>&1 &
openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -subj /CN=test.lab -keyout /etc/ssh/tls.key -out /etc/ssh/tls.crt 2>/dev/null
cat > /etc/xrdp/test.ini <<'X'
[Globals]
ini_version=1
fork=true
port=2304
tcp_nodelay=true
security_layer=tls
certificate=/etc/ssh/tls.crt
key_file=/etc/ssh/tls.key
autorun=screen
max_bpp=32
allow_channels=true
[Logging]
EnableSyslog=false
EnableConsole=true
ConsoleLevel=INFO
[Channels]
cliprdr=true
[screen]
name=screen
lib=libvnc.so
username=na
password=ask
ip=127.0.0.1
port=2305
X
xrdp --nodaemon --config /etc/xrdp/test.ini > /var/log/xrdp-test.log 2>&1 &
echo "2301 stream tcp nowait root /usr/sbin/telnetd telnetd" > /etc/inetd-test.conf
inetd -i /etc/inetd-test.conf &
mkdir -p /run/vsftpd/empty
ftp() { # port first-data-port extra-options...
  printf '%s\n' listen=YES listen_port=$1 background=NO local_enable=YES write_enable=YES local_umask=022 pasv_min_port=$2 pasv_max_port=$(($2 + 9)) \
    pasv_address=127.0.0.1 seccomp_sandbox=NO utf8_filesystem=YES secure_chroot_dir=/run/vsftpd/empty pam_service_name=vsftpd "${@:3}" > /etc/vsftpd-$1.conf
  vsftpd /etc/vsftpd-$1.conf &
}
ftp 2302 2310
T="ssl_enable=YES force_local_logins_ssl=YES force_local_data_ssl=YES rsa_cert_file=/etc/ssh/tls.crt rsa_private_key_file=/etc/ssh/tls.key"
ftp 2303 2320 $T
ftp 2308 2350 $T implicit_ssl=YES
proftpd_on() { # port first-data-port extra-lines
  cat > /etc/proftpd-$1.conf <<X
ModulePath /usr/lib/proftpd
LoadModule mod_tls.c
ServerName "test"
ServerType standalone
DefaultServer on
UseIPv6 off
Port $1
PassivePorts $2 $(($2 + 9))
MasqueradeAddress 127.0.0.1
User proftpd
Group nogroup
RequireValidShell off
AuthPAMConfig proftpd
AllowOverwrite on
PidFile /run/proftpd-$1.pid
ScoreboardFile /run/proftpd-$1.score
$3
X
  proftpd -n -q -c /etc/proftpd-$1.conf > /var/log/proftpd-$1.log 2>&1 &
}
proftpd_on 2306 2330 "TLSEngine on
TLSRequired on
TLSRSACertificateFile /etc/ssh/tls.crt
TLSRSACertificateKeyFile /etc/ssh/tls.key
TLSVerifyClient off
TLSLog /var/log/proftpd-tls.log"
proftpd_on 2307 2340 "MaxClientsPerHost 2"
# A small web page on the inside, for port forwards.
mkdir -p /srv/web && echo "hello from the inside" > /srv/web/index.html
(cd /srv/web && exec python3 -m http.server 8099 --bind 127.0.0.1 >/dev/null 2>&1) &
serve 2299 "$A" ListenAddress=127.0.0.1 PasswordAuthentication=yes KbdInteractiveAuthentication=no
wait
