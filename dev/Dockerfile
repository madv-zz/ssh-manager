# Development environment. Nothing needs to be installed on the host except Docker.
# The tag tells Dependabot which flavour to follow; without it, it follows "latest".
FROM rust:1.100.1-trixie@sha256:d8efef4176c256ac3b3a94cb964ce570e37906df5a818b4e8a0993a886b5932f AS dev
RUN apt-get update \
 && apt-get install -y --no-install-recommends cmake golang-go perl openssh-client openssh-server \
 && rm -rf /var/lib/apt/lists/*
RUN rustup component add rustfmt clippy \
 && cargo install --locked cargo-audit@0.23.0 \
 && cargo install --locked cargo-deny@0.22.3 \
 && rm -rf /usr/local/cargo/registry
ARG UID=1000
ARG GID=1000
RUN groupadd -g "$GID" dev && useradd -m -u "$UID" -g dev dev \
    # sshd without PAM refuses a locked account, also for key logins.
    && usermod -p '*' dev \
 && mkdir -p /cache/cargo /cache/target && chown -R dev:dev /cache
ENV CARGO_HOME=/cache/cargo CARGO_TARGET_DIR=/cache/target
USER dev
WORKDIR /work

# The development image plus a virtual screen, for dev/e2e.sh.
FROM dev AS e2e
USER root
RUN apt-get update \
 && apt-get install -y --no-install-recommends xvfb xauth x11-apps imagemagick xdotool xclip \
    libxkbcommon-x11-0 libxkbcommon0 libxcursor1 libxrandr2 libxi6 libx11-xcb1 qemu-user \
 && rm -rf /var/lib/apt/lists/*
USER dev

# The development image plus a nightly compiler and cargo-fuzz, for dev/fuzz.sh.
FROM dev AS fuzz
USER root
RUN export CARGO_HOME=/usr/local/cargo \
 && rustup toolchain install nightly-2026-12-20 --profile minimal \
 && cargo install --locked cargo-fuzz@0.13.2 \
 && rm -rf /usr/local/cargo/registry
USER dev
