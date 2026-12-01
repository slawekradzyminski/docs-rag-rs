# docs-rag-rs: implementation plan

A retrieval-augmented question-answering service over the documentation of
every awesome-localstack project. It runs only on a student's local stack,
needs the student's own Anthropic API key, and doubles as a system under test
for LLM-testing lessons. The architecture decision is in
[adr-10-draft.md](adr-10-draft.md); this file is the build plan.

Status: planned 2026-12-01. Progress is noted under each phase.

## Ground rules

- **Stay out of the Rust migration's way.** The backend swap (awesome-localstack
  PR on branch `backend-rs-swap`) and the jms-email-consumer migration run in
  parallel. This project lives in its own repository and touches
  awesome-localstack only in phase 4 and phase 6, on a branch cut from
  `origin/main`, never from a migration branch, and never in files those
  branches change (`docker-compose.yml`, `lightweight-docker-compose.yml`,
  Ansible, release-train scripts).
- **Conventions of the Rust services.** Copy them from payment-service-rs and
  notification-service-rs: `rust-version` 1.100 in `rust-toolchain.toml`,
  sqlx 0.9, the shared lint block with per-item `#[expect(reason)]`,
  cargo-deny, Dependabot (cargo, actions, docker; weekly, grouped), a
  `healthcheck` subcommand, a distroless image, and a test Postgres from
  `TEST_DATABASE_URL` or the production `postgres:16.14-bookworm` digest on a
  random port (skipped locally, required under CI). Run cargo with
  `PATH=/opt/homebrew/opt/rustup/bin:$PATH`, because Homebrew's `rust` shadows
  rustup and ignores the pinned toolchain.
- **Verify like CI before any push.** Linux build in Docker, the image built
  and smoke-tested, the integration tests against a real Postgres.
- **Keys.** `ANTHROPIC_API_KEY` only from the environment; never logged,
  never in an image, a Compose file or a test fixture. Locally:
  `ANTHROPIC_API_KEY=$WAITCHER_ANTHROPIC_API_KEY`. CI never needs a key.
- **No mutation testing.** Gates are the crate's own tests, the keyless
  retrieval evaluation, and (from phase 4) the Compose profile run.

## Shape

One binary, `docs-rag`, with subcommands:

| Subcommand | Purpose |
| --- | --- |
| `ingest` | Build the index from the corpus manifest |
| `search "<query>"` | Ranked chunks with citations, no model |
| `ask "<question>"` | Answer with citations (`--mode llm\|mock`, `--strategy agentic\|full-context`) |
| `mcp` | MCP server over stdio |
| `serve` | HTTP API: `POST /ask`, `GET /search`, `GET /sources`, `GET /health` |
| `eval` | Run the golden dataset and print a report |
| `healthcheck` | Container healthcheck |

`lsrag` is a shell alias for `docker compose run --rm docs-rag`, or the
binary itself when built locally.

Crates (check the current versions when starting): axum and tower-http for
HTTP, sqlx for Postgres, clap for the CLI, reqwest for the Anthropic Messages
API (there is no official Rust SDK; tool use and prompt caching are plain
JSON), rmcp (the official Rust MCP SDK) for the MCP server,
pulldown-cmark for Markdown chunking, tracing with an OTLP exporter for
traces.

Modules: `corpus` (manifest, fetch, chunk), `index` (Postgres schema,
search), `llm` (provider trait; `anthropic`, `mock`), `agent` (the tool loop,
citations, refusal), `api`, `mcp`, `eval`.

## Corpus

`corpus.toml` lists each repository, the git ref and include and exclude
globs. The refs come from the image pins of the current release train, so the
index matches what the stack runs.

| Repository | Include |
| --- | --- |
| awesome-localstack | `README.md`, `AGENTS.md`, `docs/**/*.md`, `docs-site/docs/**/*.md`, `docker-compose*.yml` |
| backend-rs, warehouse-service-rs, payment-service-rs, notification-service-rs, ollama-mock-rs | `README.md`, `AGENTS.md`, `docs/**/*.md`, OpenAPI specs |
| vite-react-frontend | `README.md`, `AGENTS.md`, `docs/**/*.md` |
| awesome-localstack-e2e-tests | `README.md`, `AGENTS.md` |
| jms-email-consumer (or its Rust port) | `README.md`, `docs/**/*.md` |

Always excluded: `.env*`, `**/secrets/**`, Vault and Ansible vault files,
anything matching a key pattern (the ingester refuses a chunk that looks like
a credential and names the file).

Chunking: split by Markdown heading; a chunk keeps its heading path; long
sections split at paragraph boundaries around 400–800 tokens; Compose and
OpenAPI files chunk per service or per path. Each chunk's indexed text starts
with a context line: `repo · path · heading path · version`.

## Storage

A database `docs_rag` on the existing PostgreSQL server with its own role
(ADR 4). Tables: `sources` (repo, ref, commit, ingested_at), `documents`
(path, title), `chunks` (heading path, text, `tsvector` with a GIN index,
token count). `pg_trgm` on the heading path and text helps identifiers such
as `EVENTS_TRANSPORT` or `card-refund.requested` that the English text
configuration splits badly. Search = `websearch_to_tsquery` ranked by
`ts_rank_cd`, merged with trigram matches by reciprocal rank fusion. A
`vector` column comes only in phase 7.

## Answering

- **Agentic (default).** System prompt plus tools `search_docs(query, repo?,
  limit?)`, `read_document(repo, path, heading?)` and `list_sources()`. The
  loop allows up to six tool rounds, then forces an answer. The model must
  cite `[repo/path#heading@version]` for each claim; the service checks that
  every cited chunk was actually retrieved in this conversation and drops or
  flags citations that were not. With no supporting chunk the answer is a
  refusal saying which sources were searched.
- **Full-context.** The whole corpus in one cached system prompt (prompt
  caching), same citation rules. A baseline to compare against.
- **Mock.** No model: retrieval only, the top chunks quoted with citations.
- Default model `claude-sonnet-5-5`, configurable with `RAG_MODEL`;
  temperature 0. The response always carries the retrieved chunks with
  scores, the tool calls, token usage, the model and a trace id.

## Phases

Each phase ends with something usable and its own tests.

### Phase 0: repository and CI

`cargo new`, conventions copied from payment-service-rs, the subcommand
skeleton, `healthcheck`, CI (fmt, clippy, tests with Postgres, cargo-deny,
image build). Exit: CI green on an empty service.

**Done 2026-12-01.** Skeleton, `serve` with `GET /health`, `healthcheck`, CI workflow,
cargo-deny, Dependabot, distroless image and `scripts/container-smoke.sh`. Verified
locally (fmt, clippy, tests on a real Postgres, `cargo deny check`, image build and
container contract); GitHub CI has not run yet because nothing is pushed.

### Phase 1: ingest and search, no model

The manifest, fetching repositories at refs (local checkouts or a shallow
clone), chunking, the schema and migrations, `ingest` and `search`. Unit tests
for chunking (headings, code fences, front matter, long sections, Compose and
OpenAPI). Integration tests on a real Postgres for ranking.

First half of the golden dataset (`eval/golden.yaml`): about 40 questions with
the documents that must be retrieved. Categories: single fact, multi-hop
across services, profile- and version-specific, identifiers and config keys,
out-of-scope (must find nothing relevant). `eval --retrieval-only` reports
recall@5, recall@10 and MRR and runs in CI with no key. Exit: recall@10 at
least 0.85 on the dataset, the threshold kept as a CI gate.

**Done 2026-12-01.** `corpus.toml` (the release-train pins: backend-rs v1.0.0, the other
`-rs` services v1.1.0, frontend v3.15.1, consumer v3.6.0; awesome-localstack and the e2e
tests at a commit), shallow fetch per ref or local checkouts (`--checkouts`, `--local`),
Markdown, Compose and OpenAPI JSON chunkers, a credential filter, the schema, `ingest` and
`search`. Search fuses an IDF-weighted full-text list (document frequencies from `ts_stat`,
headings weighted 1.5×) with a literal identifier list (trigram index) by reciprocal rank
fusion, at most two chunks per document before other documents get a turn. Golden dataset:
41 questions (36 in scope, 5 out of scope); some expectations list alternative documents
(`a | b`) where several documents state the same answer. First result: recall@5 0.722,
recall@10 0.903, MRR 0.611; multi-hop is the weakest category (recall@10 0.625), which the
agentic loop of phase 2 is meant to cover. CI ingests the corpus and gates on
recall@10 ≥ 0.85.

### Phase 2: answers with Claude

The provider trait, the Anthropic client (tool use, prompt caching, retries
on 429 and 529 with backoff, a clear error on a missing or rejected key), the
agent loop, citation checking, refusal, the mock provider, `ask`. Tests of the
loop against a fake Messages API (wiremock): tool calls in sequence, the
round limit, a citation to an unretrieved chunk, a refusal, malformed tool
input, an API error mid-loop. Exit: `ask` answers ten hand-picked questions
correctly with valid citations, run manually with a key.

**Done 2026-12-01.** `llm::anthropic` (Messages API `2026-10-21` over reqwest; retries on
408/409/429/5xx/529 and connection errors with doubling backoff and `retry-after`;
`x-should-retry` honoured; named errors for a missing or rejected key), the `Provider` and
`Library` traits, the agentic loop (parallel tool calls answered in one message, assistant
turns echoed unchanged, `tool_choice: none` plus a nudge after `RAG_MAX_ROUNDS`), citation
checking (exact chunk or document-level citation; unverified ones dropped, or only flagged with
`RAG_CITATION_CHECK=off`), refusals naming the searched sources, the full-context strategy, the
keyless mock mode and `ask`. 15 wiremock tests cover the loop. Manual check: 10/10 correct
with valid citations ([report](../eval/reports/2026-12-01-phase2-manual-check.md)).
Deviations from the plan: no `temperature` (Sonnet 5.5 rejects sampling parameters; answers
are not deterministic, as the ADR already says); `RAG_EFFORT` defaults to `medium`; server-side
refusal fallbacks (`fallbacks: "default"`) are on for the models that take them and can be
turned off with `RAG_FALLBACKS=off`; system prompt and conversation use prompt caching.

### Phase 3: MCP server

`mcp` over stdio with the tools `search_docs`, `read_document`,
`list_sources` and `ask`. Tests drive the server through rmcp's client over
an in-process transport. A manual check in Claude Code:
`claude mcp add docs-rag -- docker compose run --rm -T docs-rag mcp`. Exit:
Claude Code answers stack questions using only these tools.

**Done 2026-12-01.** `mcp` (rmcp 3.12, stdio) with `search_docs`, `read_document`,
`list_sources` (the same tool code the agent uses, read-only annotations) and `ask` (structured
result: the whole answer object). Bad arguments come back as tool errors, not protocol
errors; without a key `ask` names `ANTHROPIC_API_KEY` and the retrieval tools keep working.
Seven tests drive the server through rmcp's client over an in-process duplex pipe against a
real PostgreSQL. Manual check, before the Compose overlay exists: headless Claude Code
(`claude -p` with a temporary `--mcp-config` pointing at the local binary, every built-in tool
disallowed) answered two stack questions correctly with citations, calling only
`mcp__docs-rag__search_docs`.

### Phase 4: HTTP API, image and Compose profile

`serve` with the endpoints above; the distroless image; publish to Docker Hub
as `slawekradzyminski/docs-rag-rs` with the index built in CI. In
awesome-localstack, on a branch from `origin/main`:

- `docker-compose.rag.yml`, an overlay for the lightweight and the full
  profile: the service on `127.0.0.1:8095` only, its database and role, no
  gateway route.
- A contract script `scripts/verify-rag-local-only.sh` failing when `docs-rag`
  appears in any production Compose file, Ansible or the gateway
  configuration; wired into CI.
- `docker compose config --quiet` for every combination; a CI profile run
  with `RAG_MODE=mock`.
- ADR 10 from the draft; `docs/DOCS_RAG.md` and a docs-site page; the README
  and PROFILE_URLS rows.

Exit: the PR is green, and the stack with the overlay answers through HTTP,
MCP and the CLI.

**Built 2026-12-01; the PR's CI is pending.** docs-rag-rs:
- `serve` (`POST /ask`, `GET /search`, `GET /sources`, `GET /health`; llm mode without a
  key refuses to start).
- An index snapshot built from `corpus.toml` during the image build and loaded on start.
- The image `slawekradzyminski/docs-rag-rs:0.1.0` (amd64 and arm64), published by the tag
  workflow.

The repository is public; changes go straight to `master`.

awesome-localstack [PR #136](https://github.com/slawekradzyminski/awesome-localstack/pull/136)
(branch `docs-rag-overlay` from `origin/main` at 51e8ddd, PostgreSQL 19):
- `docker-compose.rag.yml` with its own `docs_rag` database and role, created by a one-shot.
- `scripts/verify-rag-local-only.sh` and `scripts/verify-docs-rag.sh`, both in CI.
- ADR **11** (ADR 10 became "No metrics stack in production" on main), `docs/DOCS_RAG.md`,
  a wiki page, and the README and PROFILE_URLS entries.

With a real key, the overlay answered correctly over HTTP, the CLI and MCP `ask`. Claude Code
answered through the overlay's MCP command.

### Phase 5: evaluation harness

Grow the golden dataset to about 80 questions, each with required facts and
forbidden claims. `eval` with a key reports, per strategy (agentic,
full-context): retrieval recall and MRR, answer correctness and faithfulness
(an LLM judge, `claude-haiku-5-5` by default, with its own rubric and a
small human-labelled set to check the judge), citation precision, refusal
accuracy on out-of-scope questions, tokens, cost and latency. Output as
Markdown and JSON. Runs manually or on a schedule with the user's key, never
in default CI. Exit: a first report comparing the two strategies, committed
under `eval/reports/`.

**Done 2026-12-01.**
- **The dataset:** 77 questions, each in-scope one with required facts, most with forbidden claims:
  - the 41 tuning questions;
  - 36 held-out ones, written by a separate agent that saw only the corpus;
  - `split` and `lang` fields; 8 questions in Polish; 11 out of scope.
- **The judge:** `claude-haiku-5-5` with structured output checks every fact, every forbidden claim
  and every claim of the answer against the excerpts it cites. The verdict follows from those
  checks in code.
- **The judge check:** `eval/judge-check.yaml` holds 18 hand-labelled cases, most of them
  corrupted correct answers. The judge agreed on 18/18 verdicts and 17/18 faithfulness labels.
- **The command:** `eval` without `--retrieval-only` (`--strategy`, `--only`, `--out`,
  `--judge-check`) reports correctness, fact coverage, forbidden claims, faithfulness, citation
  validity, refusals, the agent's retrieval recall and MRR, tokens, cost and latency. It breaks
  results down by category, language and split, as Markdown and JSON.
- **First report** ([findings](../eval/reports/2026-12-01-phase5-findings.md)), after three
  dataset corrections:
  - both strategies answer 62/66 in-scope questions correctly and refuse 11/11 out-of-scope ones;
  - agentic costs $0.04 a question, full-context $0.11 plus about $2 for a cold cache (a
    780K-token prompt);
  - agentic stays the default.
- **Overfitting is measured:** keyless recall@10 is 0.903 on the tuning questions, 0.678 on the
  held-out ones and 0.571 on Polish ones. The agent compensates by searching again. The CI gate is
  now a regression gate on the tuning split. The run cost about $14 in API usage.

### Phase 6: the testing lab

Fault switches, documented like the fault-injection lab: `RAG_TOP_K`,
`RAG_STRATEGY`, `RAG_MAX_ROUNDS`, a stale index from an older release
(`RAG_INDEX_VERSION`), citation checking off, and an opt-in poisoned document
carrying a prompt injection (linked from the security testing lab). Each
switch gets an exercise with an expected observable effect. A docs-site page
for testers with exercises in promptfoo or pytest, plus an example of testing
it through MCP. Exit: every switch measurably moves at least one metric of
the evaluation.

### Phase 7 (optional): embeddings

A small local embedding model inside the container (ONNX, e.g. a bge-small
class model), a pgvector column, hybrid ranking. Exit: the evaluation report
shows whether it beats keyword search plus agentic retrieval, and the default
stays whichever wins.

## Open questions for the user

- Should the repository be public from the start, like the other `-rs`
  repositories? **Yes.**
- Is it OK to push straight to `master` in this repository, the way
  ollama-mock-rs works, or should changes go through pull requests? **Straight to `master`.**
- Default model for answers: `claude-sonnet-5-5` (better answers) or
  `claude-haiku-5-5` (cheaper for students)? **`claude-sonnet-5-5`.**
- Phase 4 publishes an image to Docker Hub: same account as the other
  services? **Yes.**
