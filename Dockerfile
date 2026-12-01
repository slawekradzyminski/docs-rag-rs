# syntax=docker/dockerfile:1
# Keep the Rust version in step with rust-toolchain.toml, and the Debian release
# (trixie = 13) in step with the distroless runtime image below.
#   docker build -t docs-rag-rs:local .
FROM rust:1.100-trixie AS chef
# cargo-chef splits the build in two: the dependencies are compiled from a recipe
# that only changes with Cargo.toml and Cargo.lock, so a code change reuses that
# layer and recompiles only this crate.
RUN cargo install cargo-chef --locked --version 0.1.78
WORKDIR /app

FROM chef AS planner
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS build
COPY --from=planner /app/recipe.json recipe.json
RUN cargo chef cook --release --locked --recipe-path recipe.json
COPY Cargo.toml Cargo.lock ./
COPY migrations ./migrations
COPY src ./src
RUN cargo build --release --locked

# The index: every repository of corpus.toml fetched at its ref and chunked, written as a
# snapshot file. Built here, so the image published by CI carries an index built in CI.
FROM build AS corpus
COPY corpus.toml ./
RUN /app/target/release/docs-rag snapshot --manifest corpus.toml --cache /tmp/corpus --out /app/index.json

FROM gcr.io/distroless/cc-debian13:nonroot
COPY --from=build /app/target/release/docs-rag /docs-rag
COPY --from=corpus /app/index.json /docs-rag-index.json
# Every command that reads the index loads this snapshot into the database first, once.
ENV RAG_SNAPSHOT=/docs-rag-index.json
EXPOSE 8095
# No shell in the image: Compose healthchecks run ["CMD", "/docs-rag", "healthcheck"].
HEALTHCHECK --interval=10s --timeout=5s --start-period=10s --retries=6 \
    CMD ["/docs-rag", "healthcheck"]
ENTRYPOINT ["/docs-rag"]
CMD ["serve"]
