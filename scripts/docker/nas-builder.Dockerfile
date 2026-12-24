FROM rust:1.98.1-slim-bookworm@sha256:dacc9e51f252243eb59d2fb4cb4ad8b0d3f607b6a82c398cf8a321e59ff778a7

RUN dpkg --add-architecture arm64 \
    && apt-get update && apt-get install -y --no-install-recommends \
        build-essential musl-tools gcc-aarch64-linux-gnu musl-dev:arm64 \
        qemu-user curl ca-certificates git python3 binutils librsvg2-bin \
    && rm -rf /var/lib/apt/lists/* \
    && rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl
# Compile C dependencies with musl headers. Plain GNU host/cross linkers (without
# musl-gcc.specs) let Rust emit self-contained static PIEs with no dynamic INTERP.
ENV CC_x86_64_unknown_linux_musl=musl-gcc \
    CC_aarch64_unknown_linux_musl=aarch64-linux-musl-gcc \
    CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=aarch64-linux-gnu-gcc
