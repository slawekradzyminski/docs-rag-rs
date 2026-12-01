# docs-rag-rs

Answers questions about the [awesome-localstack](https://github.com/slawekradzyminski/awesome-localstack)
documentation, with citations. It runs only on a student's machine, with the student's own
Anthropic API key, or keyless in mock mode. It is also a system under test for the LLM-testing
lessons. See [docs/adr-10-draft.md](docs/adr-10-draft.md) for the decision and
[docs/plan.md](docs/plan.md) for the build plan.

```bash
cargo test --locked                                # needs Docker for the PostgreSQL container
docker build -t docs-rag-rs:local .
scripts/container-smoke.sh docs-rag-rs:local       # the container contract
```

Port 8095 · Health `GET /health` · container healthcheck `/docs-rag healthcheck`.
