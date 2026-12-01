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

## HTTP API (`docs-rag serve`, the image's default command)

| Endpoint | Purpose |
| --- | --- |
| `POST /ask` `{"question": "...", "mode"?: "llm"\|"mock", "strategy"?: "agentic"\|"full-context"}` | Answer with citations, retrieved chunks, tool calls, token usage, trace id |
| `GET /search?q=...&repo=...&k=...` | Ranked chunks, no model |
| `GET /sources` | Indexed repositories and versions |
| `GET /health` | 200 when the database answers |

In `llm` mode `serve` refuses to start without `ANTHROPIC_API_KEY` (use `RAG_MODE=mock` without a
key). The image carries the index as a snapshot (`/docs-rag-index.json`, built from
`corpus.toml` during the image build) and loads it into the database on start, once per
snapshot. `docs-rag snapshot --out FILE` writes one; `docs-rag ingest --snapshot FILE` loads one.
Re-indexing from local checkouts runs from a local build (`docs-rag ingest --checkouts DIR`); the
image has no git.

## Index and search (no key needed)

```bash
export DATABASE_URL=postgres://docs_rag:docs_rag@localhost:5432/docs_rag
docs-rag ingest                          # fetch every repository of corpus.toml at its ref and index it
docs-rag ingest --checkouts ~/IdeaProjects   # or read local checkouts as they are
docs-rag search "What does EVENTS_TRANSPORT control?"
docs-rag eval --retrieval-only           # recall@5, recall@10 and MRR over eval/golden.yaml
```

## Answers

```bash
ANTHROPIC_API_KEY=... docs-rag ask "How does a card refund reach the payment service?"
docs-rag ask --mode mock "..."               # no key: the best chunks, quoted with citations
docs-rag ask --strategy full-context "..."   # the whole corpus in one cached prompt (costly)
docs-rag ask --json "..."                    # chunks, scores, tool calls, usage, trace id
```

| Variable | Default | Meaning |
| --- | --- | --- |
| `DATABASE_URL` | `postgres://docs_rag:docs_rag@localhost:5432/docs_rag` | The index |
| `ANTHROPIC_API_KEY` | none | Your own key; needed in `llm` mode only, never logged |
| `RAG_MODE` | `llm` | `llm` or `mock` |
| `RAG_STRATEGY` | `agentic` | `agentic` or `full-context` |
| `RAG_MODEL` | `claude-sonnet-5-5` | The answering model |
| `RAG_EFFORT` | `medium` | `output_config.effort` |
| `RAG_MAX_ROUNDS` | `6` | Tool rounds before the model must answer |
| `RAG_TOP_K` | `8` | Chunks per `search_docs` call |
| `RAG_CITATION_CHECK` | `on` | `off` keeps unverified citations (flagged) |
| `RAG_FALLBACKS` | `on` | Server-side refusal fallbacks for the models that support them |

## MCP server

`docs-rag mcp` serves `search_docs`, `read_document`, `list_sources` and `ask` over stdio. The
retrieval tools need no key, so your own agent does the reasoning. With a local build:

```bash
claude mcp add docs-rag --env DATABASE_URL=postgres://docs_rag:docs_rag@localhost:5432/docs_rag \
  -- /path/to/docs-rag mcp
```

With the stack's Compose overlay (phase 4): `claude mcp add docs-rag -- docker compose run --rm -T docs-rag mcp`.
