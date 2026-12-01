# docs-rag-rs contributor guide

A local-only question-answering service over every awesome-localstack repository: Claude Code
(`claude -p`) answers from a knowledge base of plain files, with citations. The architecture
decision is `docs/adr-10-draft.md`; the build plan, with the status of each phase, is
`docs/plan.md`.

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
- `cargo test` needs no key, no Docker and no database: the harness tests run a fake `claude`
  script, the judge tests a fake Messages API.
- Silence a lint only on the item that needs it, with `#[expect(..., reason = "...")]`.
- When the Dockerfile or runtime behaviour changes, build the image and run the container
  contract, as CI does:
  `docker build -t docs-rag-rs:local . && scripts/container-smoke.sh docs-rag-rs:local`.

## Rules

- `ANTHROPIC_API_KEY` and `CLAUDE_CODE_OAUTH_TOKEN` come only from the environment. Never log
  them, print them, or put them in an image, a Compose file, a fixture or a test. The harness
  child process gets an empty environment plus one credential. CI never needs a key.
- Logs go to stderr; stdout carries answers and the MCP protocol.
- The knowledge base never takes `.env` files, secrets, Vault configuration, keys or binaries, and
  the build leaves out any file that looks like it holds a credential. The harness gets the
  read-only tools `Read`, `Grep` and `Glob`, nothing else.
- Local only: this service is never part of a production Compose file, Ansible or the gateway.
