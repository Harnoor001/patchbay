# A throwaway server with one SSH instance per situation Patchbay has to handle, and the older
# things it can talk to: Telnet, FTP, VNC and RDP.
# Test accounts only. compose.yml binds every port to 127.0.0.1.
FROM debian:bookworm-slim
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends openssh-server procps ncurses-bin vim-tiny tmux netcat-openbsd python3 openssh-client sudo xauth x11-utils tigervnc-standalone-server tigervnc-tools && rm -rf /var/lib/apt/lists/*
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends inetutils-telnetd openbsd-inetd vsftpd xrdp openssl && rm -rf /var/lib/apt/lists/*
RUN mkdir -p /run/sshd /keys && useradd -m -s /bin/bash -G sudo tester && echo 'tester:correct horse' | chpasswd \
 && useradd -m -s /bin/bash locked && echo 'locked:nobody-knows' | chpasswd
# For files as another user: root has a password, `picky` may use sudo but only in a terminal, and
# `router` lives on a small box that has no SFTP, no scp and no stat.
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends busybox && rm -rf /var/lib/apt/lists/*
RUN echo 'root:over the top' | chpasswd && useradd -m -s /bin/bash -G sudo picky && echo 'picky:hard to please' | chpasswd \
 && echo 'Defaults:picky requiretty' > /etc/sudoers.d/picky && chmod 440 /etc/sudoers.d/picky \
 && mkdir /opt/router && for a in sh ls cat readlink mkdir mv rm rmdir touch chmod wc find cp ln; do ln -s /bin/busybox /opt/router/$a; done \
 && printf '#!/bin/busybox sh\nexport PATH=/opt/router\nexec /bin/busybox sh "$@"\n' > /usr/local/bin/routersh && chmod 755 /usr/local/bin/routersh \
 && useradd -m -s /usr/local/bin/routersh router && echo 'router:small box' | chpasswd
# `keeper` has a key file that tests take keys out of, and may read when each was last used.
# `pilot` is watched by the interface tests, which say what its GPU, disk and programs do.
RUN for u in keeper pilot; do useradd -m -s /bin/bash $u && echo "$u:under the mat" | chpasswd; done
COPY fake-docker /usr/local/bin/docker
COPY fake-nvidia-smi /usr/local/bin/nvidia-smi
COPY fake-df /usr/local/bin/df
COPY fake-ps /usr/local/bin/ps
RUN chmod 755 /usr/local/bin/docker /usr/local/bin/nvidia-smi /usr/local/bin/df /usr/local/bin/ps
COPY start.sh /start.sh
CMD ["/bin/bash", "/start.sh"]
