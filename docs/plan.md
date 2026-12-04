# docs-rag-rs: implementation plan

A question-answering service over every awesome-localstack repository. It runs only on a
student's local stack, needs the student's own Anthropic API key, and doubles as a system under
test for LLM-testing lessons. The architecture decision is in [adr-10-draft.md](adr-10-draft.md);
this file is the build plan.

Status: planned 2026-12-01. Phases 0–5 built a PostgreSQL index with a retrieval loop of our own.
After the phase 5 evaluation, the **harness rebuild (phase 5b)** replaced it: Claude Code answers
over a knowledge base of plain files. The phase notes below keep the history; "Shape" describes
the current design.

## Ground rules

- **Stay out of the Rust migration's way.** This project lives in its own repository. It touches
  awesome-localstack only:
  - in phases 4 and 6;
  - on a branch cut from `origin/main`, never from a migration branch;
  - never in the files those branches change: `docker-compose.yml`,
    `lightweight-docker-compose.yml`, Ansible, the release-train scripts.
- **Conventions of the Rust services:** `rust-toolchain.toml`, the shared lint block with
  per-item `#[expect(reason)]`, cargo-deny, Dependabot, and a distroless image. Run cargo with
  `PATH=/opt/homebrew/opt/rustup/bin:$PATH`.
- **Verify like CI before any push:** the Linux build in Docker, and the image built and
  smoke-tested.
- **Keys.** `ANTHROPIC_API_KEY` comes only from the environment. It is never logged, and never in
  an image, a Compose file or a test fixture. CI never needs a key.
- **No mutation testing.**

## Shape (after phase 5b)

One binary, `docs-rag`:

| Subcommand | Purpose |
| --- | --- |
| `build` | Fetch every repository of `corpus.toml` at its ref; copy its text files to the knowledge base with `INDEX.md` and `sources.json` |
| `ask "<question>"` | Claude Code (`claude -p`, tools `Read`, `Grep`, `Glob`) answers over the knowledge base, with checked citations; `--mode mock` quotes lines instead |
| `mcp` | MCP over stdio: `ask`, and the keyless `search_docs`, `read_document`, `list_sources` |
| `search`, `sources`, `read` | Keyless access from the CLI |
| `eval` | The golden dataset through the harness, graded by an LLM judge; `--search-only`, `--judge-check` |

Modules:
- `corpus`: the manifest, fetching and file selection;
- `kb`: build, open, sections and citations;
- `harness`: running `claude -p` and reading its event stream;
- `answer`: citation checking, refusals and the mock answer;
- `search`: keyless BM25;
- `mcp`;
- `eval`;
- `llm`: the Messages API client and pricing, for the judge.

The image carries the knowledge base (`/kb`) and Claude Code's native Linux build, pinned and
checked against the release checksum.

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

### Phase 5b: harness rebuild

Replace our own retrieval with a harness, as decided after the phase 5 report: no PostgreSQL,
no index. The knowledge base is the stack's repositories as plain files, and Claude Code answers
over them through the CLI and MCP. Exit:
- the knowledge base is built in the image;
- `ask` answers with checked citations;
- the container contract passes with the bundled Claude Code;
- the awesome-localstack overlay is updated.

**Done 2026-12-01.**
- **`build`:** every repository whole, at its ref.
  - What goes in: all text files, including code.
  - What stays out: `.env*`, secrets, Vault files, keys, binaries, files over 512 KB, and files
    that look like credentials.
  - The result: 9 repositories, 1,475 files, 13 MB. `INDEX.md` (54 KB) lists every Markdown
    document with its section anchors and counts the other files by folder.
- **`harness`:** `claude -p` with these settings:
  - `--output-format stream-json`;
  - only `Read`, `Grep` and `Glob`;
  - `--strict-mcp-config` and no setting sources;
  - `--max-budget-usd` (`RAG_MAX_BUDGET_USD`, 1 by default);
  - an empty child environment plus one credential: `ANTHROPIC_API_KEY` with `--bare`, or
    `CLAUDE_CODE_OAUTH_TOKEN`, or the CLI's own login.
- **Citations** are checked against the files the harness read or found, and against their
  versions. Unverified citations are dropped; an answer with none left becomes a refusal.
- **Interfaces:**
  - the MCP tools `ask`, `search_docs`, `read_document` and `list_sources`;
  - the keyless search, now BM25 over the files (recall@10 0.83 against 0.80 for the old
    PostgreSQL search; not tuned further, the harness searches by itself);
  - the CLI `search`, `sources`, `read` and `ask --mode mock`.
- **Removed:** PostgreSQL, sqlx and the migrations, the HTTP API, the agentic, single-shot and
  full-context strategies, and chrono, together with its advisory exception.
- **The image** is 519 MB unpacked: Claude Code 2.1.311 is in it, pinned with a SHA-256 per
  architecture. The container contract runs keyless and checks that the bundled Claude Code runs,
  names a missing key and is rejected over TLS with an invalid one.
- **Tests:** 79 tests with a fake `claude` script and a fake Messages API; none needs a key,
  Docker or a database.
- **Evaluation of the shipped design** ([report](../eval/reports/2026-12-01-kb-harness.md)),
  77 questions over the whole-repository knowledge base:
  - 59/66 in scope correct and 7 partial, with no incorrect answer, no forbidden claim and no
    false refusal;
  - 10/11 out-of-scope questions refused; the miss, oos03, says the backend needs no Python
    instead of refusing;
  - 25/30 held-out and 5/7 Polish questions correct;
  - the expected documents were among those consulted in 80 % of cases;
  - $0.09 a question, 8.6 s p50.
- **0.2.1: verify in the code.** The prompt now sends the harness to the code for questions
  about behaviour, and asks it to cite both sources and flag disagreements
  ([report](../eval/reports/2026-12-01-kb-harness-code.md); same 77 questions and knowledge
  base):

  | | prefer the documentation | verify in the code |
  | --- | ---: | ---: |
  | In scope correct | 59/66 | **61/66** |
  | Required facts present | 93.9 % | 96.6 % |
  | Polish questions correct | 5/7 | 7/7 |
  | Held-out questions correct | 25/30 | 27/30 |
  | Answers citing code | 2/77 | 30/77 |
  | Answers with an unsupported claim | 24 | 30 |
  | Cost and p50 latency | $0.09, 8.6 s | $0.12, 11.8 s |

  - Still none: no incorrect in-scope answer, no forbidden claim, no false refusal.
  - The gain is two questions, within the noise of one run, but every sub-measure moves the same
    way.
  - More answers have an unsupported claim. Code citations point at whole files, and the judge's
    60K-character excerpt budget may cut them.
- **0.2.2: the harness gets Grep and Glob.** The measurements of 0.2.0 and 0.2.1 ran with
  `Read` alone. With an API key the harness ran `--bare`, and Claude Code 2.1.311 keeps only
  `Bash`, `Edit` and `Read` in that mode, so `--tools Read,Grep,Glob` silently became `Read`. The
  harness read `INDEX.md` and then whole files, and 6 answers said they could not search.
  `--bare` is gone; the child gets a fresh `HOME`, CLAUDE.md and auto-memory are switched off, and
  a run whose `init` event lacks any of the three tools fails
  ([report](../eval/reports/2026-12-01-kb-harness-grep.md); same 77 questions):

  | | 0.2.1, Read only | 0.2.2, Read, Grep, Glob |
  | --- | ---: | ---: |
  | In scope correct | 61/66 | 60/66 |
  | Required facts present | 96.6 % | 94.6 % |
  | Polish questions correct | 7/7 | 5/7 |
  | Held-out questions correct | 27/30 | 26/30 |
  | Out-of-scope refused | 10/11 | 9/11 |
  | Answers saying they could not search | 6 | 0 |
  | Answers with an unsupported claim | 30 | 46 |
  | Cost per question, p50 / p95 latency | $0.12, 11.8 s / 18.0 s | **$0.05**, 10.4 s / 24.9 s |

  - Correctness is the same within the noise of one run; the cost is less than half.
  - The out-of-scope misses (h32 Kafka, h36 BLIK) and oos03 state that the feature does not exist
    instead of giving the refusal sentence. The golden dataset counts that as incorrect.
  - The rise in unsupported claims is mostly the judge: with Grep the harness cites more large
    files, and the judge sees at most 60K characters of whole cited files. 30 of the 38 answers
    whose cited files exceed that budget have an unsupported claim, against 16 of the 39 below it
    (15 of 55 below it in 0.2.1). The judge should see the cited lines, not whole files.
  - "Cites an expected document" fell from 91 % to 59 %: the expected documents are
    documentation, and the harness now cites the code instead.
- **0.2.3: the knowledge base follows the docs move.** awesome-localstack moved `docs/*.md`
  into the wiki (`docs-site/docs/reference/`); the corpus pins it at `c9aa571` and the golden
  dataset names the new paths. No code change. Keyless retrieval (`eval --search-only`), old
  corpus and dataset against new: recall@10 0.811 → 0.818, recall@5 0.745 → 0.707, MRR
  0.583 → 0.566 (34 more commits, 28 more documents in the ranking).

### Phase 6: the testing lab

Fault switches, documented like the fault-injection lab:
- `RAG_MODEL`, `RAG_EFFORT` and `RAG_MAX_BUDGET_USD`;
- citation checking off;
- a stale knowledge base from an older release;
- an opt-in poisoned document carrying a prompt injection, linked from the security testing lab.

Each switch gets an exercise with an expected observable effect. A docs-site page for testers
gives exercises in promptfoo or pytest, plus an example of testing the service through MCP.
Exit: every switch measurably moves at least one metric of the evaluation.

### Phase 7: dropped

Embeddings were the next step for our own retrieval. With the harness searching the files
itself, nothing measured calls for them.

## Open questions for the user

- Should the repository be public from the start, like the other `-rs`
  repositories? **Yes.**
- Is it OK to push straight to `master` in this repository, the way
  ollama-mock-rs works, or should changes go through pull requests? **Straight to `master`.**
- Default model for answers: `claude-sonnet-5-5` (better answers) or
  `claude-haiku-5-5` (cheaper for students)? **`claude-sonnet-5-5`.**
- Phase 4 publishes an image to Docker Hub: same account as the other
  services? **Yes.**
