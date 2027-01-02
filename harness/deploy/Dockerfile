# syntax=docker/dockerfile:1
FROM rust:1.101.0-bookworm AS build
WORKDIR /workspace
COPY rust-toolchain.toml harness/Cargo.toml harness/Cargo.lock ./
COPY harness/client ./client
COPY harness/protocol ./protocol
COPY harness/crates ./crates
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/workspace/target,sharing=locked \
    cargo build --locked --release -p intelligence-native && \
    cp target/release/intelligence-native /intelligence-native

FROM gcr.io/distroless/cc-debian12:nonroot AS runtime
WORKDIR /app
LABEL org.opencontainers.image.source="https://github.com/hyperlapse122/intelligence"
COPY --from=build --link /intelligence-native /app/intelligence-native
ENV INTELLIGENCE_BIND=0.0.0.0:8080
USER 65532:65532
EXPOSE 8080
ENTRYPOINT ["/app/intelligence-native"]
