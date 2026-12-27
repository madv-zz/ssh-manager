# Builds the Linux release on the oldest system we support, so that the result
# also starts there and on everything newer: Ubuntu 22.04 (glibc 2.35), which
# also covers Debian 12 (glibc 2.36). Do not move to a newer release without
# dropping the old one on purpose (docs/releasing.md).
# The compiler comes from the official Rust image: it is built against a much
# older glibc and runs here unchanged.
FROM rust:1.100.1-bookworm@sha256:ee8a3230f0354f37138a93947f3e75893448215e160623e125340aa2da114b1d AS rust

FROM ubuntu:22.04@sha256:f8094bc50f643efc04935a4bc01e4050c7e117cfaefc6653c8215aa876f7762f
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates cmake gcc g++ libc6-dev make golang-1.23-go perl git zip \
 && rm -rf /var/lib/apt/lists/*
COPY --from=rust /usr/local/rustup /usr/local/rustup
COPY --from=rust /usr/local/cargo /usr/local/cargo
ENV RUSTUP_HOME=/usr/local/rustup PATH=/usr/local/cargo/bin:/usr/lib/go-1.23/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
# What rust-toolchain.toml asks for, so that nothing is fetched during a build.
RUN rustup component add rustfmt clippy
RUN CARGO_HOME=/usr/local/cargo cargo install --locked cargo-cyclonedx@0.5.10 \
 && rm -rf /usr/local/cargo/registry
ARG UID=1000
ARG GID=1000
# -o: the ids of whoever builds may already be in use in the image.
RUN groupadd -o -g "$GID" dev && useradd -o -m -u "$UID" -g dev dev \
 && mkdir -p /cache/cargo /cache/target && chown -R dev:dev /cache
ENV CARGO_HOME=/cache/cargo CARGO_TARGET_DIR=/cache/target
USER dev
WORKDIR /work
