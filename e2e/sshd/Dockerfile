# A throwaway server with one SSH instance per situation Patchbay has to handle, and the older
# things it can talk to: Telnet, FTP, VNC and RDP.
# Test accounts only. compose.yml binds every port to 127.0.0.1.
FROM debian:bookworm-slim
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends openssh-server procps ncurses-bin vim-tiny tmux netcat-openbsd python3 openssh-client sudo xauth x11-utils tigervnc-standalone-server tigervnc-tools && rm -rf /var/lib/apt/lists/*
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends inetutils-telnetd openbsd-inetd vsftpd xrdp openssl && rm -rf /var/lib/apt/lists/*
RUN mkdir -p /run/sshd /keys && useradd -m -s /bin/bash -G sudo tester && echo 'tester:correct horse' | chpasswd \
 && useradd -m -s /bin/bash locked && echo 'locked:nobody-knows' | chpasswd
COPY fake-docker /usr/local/bin/docker
COPY fake-nvidia-smi /usr/local/bin/nvidia-smi
RUN chmod 755 /usr/local/bin/docker /usr/local/bin/nvidia-smi
COPY start.sh /start.sh
CMD ["/bin/bash", "/start.sh"]
