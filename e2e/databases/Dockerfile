# A throwaway server that has databases on it, with the clients people really use.
# Test accounts only. compose.yml binds its port to 127.0.0.1.
FROM mongo:7.0
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends openssh-server sudo mysql-server postgresql redis-server python3-pip procps ncurses-bin && rm -rf /var/lib/apt/lists/*
RUN pip3 install -q --no-cache-dir cqlsh
RUN mkdir -p /run/sshd && useradd -m -s /bin/bash -G sudo tester && echo 'tester:correct horse' | chpasswd
COPY docker /usr/local/bin/docker
RUN chmod 755 /usr/local/bin/docker
COPY start.sh /start.sh
ENTRYPOINT []
CMD ["/bin/bash", "/start.sh"]
