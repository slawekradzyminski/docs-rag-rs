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
COPY src ./src
RUN cargo build --release --locked

# The knowledge base: every repository of corpus.toml fetched at its ref and copied as files.
# Built here, so the image published by CI carries a knowledge base built in CI.
FROM build AS kb
COPY corpus.toml ./
RUN /app/target/release/docs-rag build --manifest corpus.toml --cache /tmp/corpus --out /kb

# The harness: Claude Code's native Linux build, pinned and checked against the checksums of
# its release manifest (https://downloads.claude.ai/claude-code-releases/<version>/manifest.json).
FROM rust:1.100-trixie AS claude
ARG TARGETARCH
ARG CLAUDE_VERSION=2.1.311
RUN set -eu; \
    case "$TARGETARCH" in \
      amd64) platform=linux-x64; sum=86dc1fcc69498159eaf15f446613e847010f9036bfbbdffd4c49350be8489ada ;; \
      arm64) platform=linux-arm64; sum=2e2496c9a8065df93acb0fca2d341f59a6b8777649b2e025ab8c9bcd5eef61f3 ;; \
      *) echo "unsupported architecture $TARGETARCH" >&2; exit 1 ;; \
    esac; \
    curl -fsSL --retry 3 -o /claude \
      "https://downloads.claude.ai/claude-code-releases/$CLAUDE_VERSION/$platform/claude"; \
    echo "$sum  /claude" | sha256sum -c -; \
    chmod 0755 /claude

FROM gcr.io/distroless/cc-debian13:nonroot
COPY --from=build /app/target/release/docs-rag /docs-rag
COPY --from=claude /claude /usr/local/bin/claude
COPY --from=kb /kb /kb
ENV RAG_KB=/kb \
    RAG_HARNESS_CLAUDE=/usr/local/bin/claude \
    HOME=/home/nonroot
# A one-shot container: `docker compose run --rm docs-rag ask "..."`, or `mcp` (the default)
# for an MCP client on stdio.
ENTRYPOINT ["/docs-rag"]
CMD ["mcp"]
