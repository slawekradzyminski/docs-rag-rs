# docs-rag-rs contributor guide

A local-only retrieval-augmented question-answering service over the documentation of every
awesome-localstack project. The architecture decision is `docs/adr-10-draft.md`; the build plan,
with the status of each phase, is `docs/plan.md`.

## Communication language

Use English for everything in this repository: responses, plans, docs, code comments, test
names and commit messages, unless the user asks otherwise for a specific artifact.

## Verification

Run all three checks after every code change, before reporting work as done and before every
commit. CI runs the same commands and fails on any of them.

```bash
cargo fmt --all
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

- Use the toolchain pinned in `rust-toolchain.toml`. Only rustup honours that file; Homebrew's
  `rust` ignores it (`PATH=/opt/homebrew/opt/rustup/bin:$PATH` on a Mac with both installed).
- `cargo test` uses `TEST_DATABASE_URL` (a `postgres://user:pass@host:port` server URL) when
  set; otherwise it starts a throwaway container of the production `postgres:16.14-bookworm`
  image on a random local port. Without Docker the database tests fail when `CI` is set and are
  skipped with a `SKIPPED:` line locally.
- Silence a lint only on the item that needs it, with `#[expect(..., reason = "...")]`.
- When the Dockerfile or runtime behaviour changes, build the image and run the container
  contract, as CI does:
  `docker build -t docs-rag-rs:local . && scripts/container-smoke.sh docs-rag-rs:local`.

## Rules

- `ANTHROPIC_API_KEY` comes only from the environment. Never log it, print it, or put it in an
  image, a Compose file, a fixture or a test. CI never needs a key: tests use the mock provider
  or a fake Messages API.
- Logs go to stderr; stdout carries answers and the MCP protocol.
- The corpus allowlist covers documentation and specs only; never index `.env` files, secrets or
  Vault configuration. The ingester refuses a chunk that looks like a credential.
- Local only: this service is never part of a production Compose file, Ansible or the gateway.
