# Development environment. Nothing needs to be installed on the host except Docker.
FROM rust@sha256:ee8a3230f0354f37138a93947f3e75893448215e160623e125340aa2da114b1d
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
