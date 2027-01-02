# syntax=docker/dockerfile:1
FROM rust:1.101.0-bookworm AS build
WORKDIR /workspace
COPY rust-toolchain.toml harness/Cargo.toml harness/Cargo.lock ./
COPY harness/client ./client
COPY harness/protocol ./protocol
COPY harness/crates ./crates
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/workspace/target,sharing=locked \
    cargo build --locked --release -p intelligence-jobs && \
    cp target/release/intelligence-jobs /intelligence-jobs

FROM gcr.io/distroless/cc-debian12:nonroot AS runtime
WORKDIR /app
COPY --from=build --link /intelligence-jobs /app/intelligence-jobs
USER 65532:65532
ENTRYPOINT ["/app/intelligence-jobs"]
