# csrs in a container: the supervisor is the entry point; CS2 and everything
# that is yours (plugins, configs, data, logs) live in /home/csrs, a volume.
#
#   make cli package
#   docker build -f docker/Dockerfile -t csrs .
#   docker run -d --name cs2 -v csrs:/home/csrs -p 27015:27015/udp -p 27015:27015 csrs
#
# The first start installs CS2 (about 60 GB) into the volume. Options (env):
#   CSRS_RUST=1        install Rust in the volume, so plugins can be built from source
#   CSRS_API_TOKEN=... serve the HTTP API on 0.0.0.0:27080 with this token (16+ characters)
#   CSRS_GSLT=...      the Game Server Login Token
FROM debian:trixie-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates tar xz-utils curl gcc libc6-dev gdb binutils \
 && rm -rf /var/lib/apt/lists/*
RUN useradd -m -d /home/csrs -s /bin/bash csrs
COPY target/release/csrs /usr/local/bin/csrs
COPY build/package /opt/csrs/package
COPY docker/entrypoint.sh /usr/local/bin/csrs-entrypoint
USER csrs
ENV CSRS_HOME=/home/csrs
VOLUME /home/csrs
EXPOSE 27015/udp 27015/tcp 27080/tcp
STOPSIGNAL SIGTERM
ENTRYPOINT ["/usr/local/bin/csrs-entrypoint"]
