FROM rust:bookworm AS builder

WORKDIR /usr/src/app

COPY Cargo.toml Cargo.lock ./
COPY rust-server/Cargo.toml ./rust-server/Cargo.toml
COPY src-tauri/Cargo.toml ./src-tauri/Cargo.toml

RUN mkdir -p rust-server/src src-tauri/src \
    && echo "fn main() {println!(\"dummy\")}" > rust-server/src/main.rs \
    && echo "fn main() {}" > src-tauri/src/main.rs \
    && echo "" > src-tauri/src/lib.rs
RUN cargo build --release -p rust-server

COPY rust-server ./rust-server

RUN touch rust-server/src/main.rs

RUN cargo build --release -p rust-server

FROM debian:bookworm-slim

RUN apt-get update && apt-get install -y \
    libssl-dev \
    ca-certificates \
    build-essential \
    clang \
    curl \
    bubblewrap \
    xz-utils \
    && rm -rf /var/lib/apt/lists/*

# Versions and checksums of Go, Zig and wasmtime match scripts/install_ci_toolchains.sh.
ENV GO_VERSION=1.22.0
ARG GO_SHA256=f6c8a87aa03b92c4b0bf3d558e28ea03006eb29db78917daec5cfb6ec1046265
RUN curl --proto '=https' --tlsv1.2 -fsSL -o go.tar.gz https://dl.google.com/go/go${GO_VERSION}.linux-amd64.tar.gz \
    && echo "${GO_SHA256}  go.tar.gz" | sha256sum --check \
    && tar -C /usr/local -xzf go.tar.gz \
    && rm go.tar.gz
ENV PATH="/usr/local/go/bin:${PATH}"

ENV ZIG_VERSION=0.15.2
ARG ZIG_SHA256=02aa270f183da276e5b5920b1dac44a63f1a49e55050ebde3aecc9eb82f93239
RUN curl --proto '=https' --tlsv1.2 -fsSL -o zig.tar.xz https://ziglang.org/download/${ZIG_VERSION}/zig-x86_64-linux-${ZIG_VERSION}.tar.xz \
    && echo "${ZIG_SHA256}  zig.tar.xz" | sha256sum --check \
    && mkdir /usr/local/zig \
    && tar -C /usr/local/zig --strip-components=1 -xJf zig.tar.xz \
    && rm zig.tar.xz
ENV PATH="/usr/local/zig:${PATH}"

ARG WASMTIME_VERSION=52.0.0
ARG WASMTIME_SHA256=40b9eea23f28010d0de957433dd90bb55e00f985a130b96eb4c4255c8328dab7
RUN curl --proto '=https' --tlsv1.2 -fsSL -o wasmtime.tar.xz https://github.com/bytecodealliance/wasmtime/releases/download/v${WASMTIME_VERSION}/wasmtime-v${WASMTIME_VERSION}-x86_64-linux.tar.xz \
    && echo "${WASMTIME_SHA256}  wasmtime.tar.xz" | sha256sum --check \
    && tar -C /usr/local/bin --strip-components=1 -xJf wasmtime.tar.xz wasmtime-v${WASMTIME_VERSION}-x86_64-linux/wasmtime \
    && rm wasmtime.tar.xz
ENV WASMTIME_PATH="/usr/local/bin/wasmtime"

ENV RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    PATH="/usr/local/cargo/bin:${PATH}"

# rustup verifies the toolchain it downloads; only its installer needs a checksum.
ARG RUST_VERSION=1.100.1
ARG RUSTUP_VERSION=1.29.4
ARG RUSTUP_SHA256=dd881cd289f588cae10e098b675fe77e2dc66cba7246a2ef2381f33a0f363c13
RUN curl --proto '=https' --tlsv1.2 -fsSL -o rustup-init https://static.rust-lang.org/rustup/archive/${RUSTUP_VERSION}/x86_64-unknown-linux-gnu/rustup-init \
    && echo "${RUSTUP_SHA256}  rustup-init" | sha256sum --check \
    && chmod +x rustup-init \
    && ./rustup-init -y --no-modify-path --profile minimal --default-toolchain ${RUST_VERSION} --target wasm32-wasip1 \
    && rm rustup-init

RUN useradd --uid 10001 --user-group --create-home --shell /usr/sbin/nologin zeile
ENV HOME="/home/zeile"

WORKDIR /app

# A new volume mounted on files/ takes the owner from the image.
RUN install -d -o zeile -g zeile files logs

COPY --from=builder /usr/src/app/target/release/rust-server ./app
COPY --chmod=755 rust-server/container/preflight.sh ./preflight.sh

USER zeile

EXPOSE 3099

CMD ["./app"]
