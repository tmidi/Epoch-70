# One image with the three services: api, worker and signer. Build context: the
# repository root. The toolchain is the one in rust-toolchain.toml.

FROM rust:1.100.1-slim-bookworm AS build
WORKDIR /src
# Not rust-toolchain.toml: rustup would download the components it lists.
COPY Cargo.toml Cargo.lock ./
COPY crates crates
# The target directory is a cache mount, which is not part of any layer, so the
# binaries are copied out of it in the same step.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --locked -p patchfleet-api -p patchfleet-worker -p patchfleet-signer && \
    mkdir /out && \
    cp target/debug/patchfleet-api target/debug/patchfleet-worker target/debug/patchfleet-signer /out/

FROM debian:bookworm-slim
COPY --from=build /out/patchfleet-api /out/patchfleet-worker /out/patchfleet-signer /usr/local/bin/
# Compose runs the services as the host user; this is for any other run.
USER 65534:65534
