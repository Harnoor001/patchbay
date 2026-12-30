# A throwaway SSH server with one instance per situation Patchbay has to handle.
# Test accounts only. compose.yml binds every port to 127.0.0.1.
FROM debian:bookworm-slim
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends openssh-server procps ncurses-bin vim-tiny && rm -rf /var/lib/apt/lists/*
RUN mkdir -p /run/sshd /keys && useradd -m -s /bin/bash tester && echo 'tester:correct horse' | chpasswd \
 && useradd -m -s /bin/bash locked && echo 'locked:nobody-knows' | chpasswd
COPY start.sh /start.sh
CMD ["/bin/bash", "/start.sh"]
