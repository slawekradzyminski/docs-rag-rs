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

CI gates on recall@10 ≥ 0.85 over the `tuning` questions, the ones retrieval was tuned on: a
regression gate. The `holdout` questions (written later, by an agent that never saw the retrieval
code) and the Polish ones are reported separately and never tuned on.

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

## Evaluation with a model

Runs with your key, by hand, never in CI. Each run costs real money: the whole dataset through both
strategies was about $12 on 2026-12-01, almost all of it the full-context strategy (its first
question writes a ~780K-token prompt to the cache). Use `--strategy agentic` or `--only` for
cheap runs.

```bash
export ANTHROPIC_API_KEY=...
docs-rag eval --judge-check eval/judge-check.yaml        # is the judge still right? (< $0.01)
docs-rag eval --only sf01,h09,h31                        # a few questions, both strategies
docs-rag eval --strategy agentic --out eval/reports/$(date +%F)-answers   # writes .md and .json
```

Each answer is graded by an LLM judge (`claude-haiku-5-5`, `RAG_JUDGE_MODEL` or `--judge-model`
to change it) with structured output: every required fact (present?), every forbidden claim
(made?), and every claim of the answer against the excerpts it cites (supported?). The verdict
comes from those checks in code: correct when every fact is present and no forbidden claim is
made, partial when some are present, incorrect otherwise; an in-scope refusal is incorrect and
an out-of-scope question is correct only when refused. `eval/judge-check.yaml` holds hand-labelled
answers (most of them deliberate corruptions of a correct one) to check the judge before trusting
it. The report compares the strategies on correctness, fact coverage, faithfulness, citation
validity, refusals, the agent's retrieval recall and MRR, tokens, cost and latency, by category,
language and split. Reports live in [eval/reports](eval/reports).

## MCP server

`docs-rag mcp` serves `search_docs`, `read_document`, `list_sources` and `ask` over stdio. The
retrieval tools need no key, so your own agent does the reasoning. With a local build:

```bash
claude mcp add docs-rag --env DATABASE_URL=postgres://docs_rag:docs_rag@localhost:5432/docs_rag \
  -- /path/to/docs-rag mcp
```

With the stack's Compose overlay (phase 4): `claude mcp add docs-rag -- docker compose run --rm -T docs-rag mcp`.
