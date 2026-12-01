<!-- Draft. Goes into awesome-localstack docs/ARCHITECTURE_DECISIONS.md as
ADR 10 (8 and 9 are taken on main) in the phase-4 PR, with a row in the
table at the top of that file. -->

## ADR 10: A local-only docs RAG service

**Status:** proposed, December 2026. Nothing is built yet; the service name
`docs-rag`, the profile file `docker-compose.rag.yml` and the CLI name `lsrag`
are working names.

### Context

The documentation of the stack is spread over this repository (`docs/`,
`docs-site/`, the README and AGENTS.md) and the repositories of every service
(READMEs, contracts, OpenAPI specs, contributor guides). Students ask the same
questions about it again and again: which profile runs what, how an order
travels through warehouse, payment and notification, what a contract field
means. An assistant that answers from these documents, with citations, would
help them.

The course also needs a **realistic LLM feature to test**. The shop's `/llm`
section ([LLM integration](https://github.com/slawekradzyminski/awesome-localstack/blob/main/docs-site/docs/architecture/llm.md)) is a thin
proxy to a model; it has no retrieval, so it cannot teach retrieval quality,
groundedness, citations, refusals or prompt injection through indexed content.
A retrieval-augmented generation (RAG) service over the stack's own
documentation covers all of these with a corpus students already know.

Constraints:

- The production server has one vCPU, no GPU and anonymous public traffic. A
  service that spends money per question would need rate limiting, a budget
  cap and a key stored on the server.
- Anthropic offers no embeddings API, so an Anthropic API key alone does not
  cover vector search.
- The corpus is small (on the order of a hundred Markdown files plus specs), so
  full-context prompting with prompt caching is a real alternative to
  retrieval.

### Decision

- **Local only.** `docs-rag` runs only on a student's machine, as an opt-in
  profile (`docker-compose.rag.yml`) added to either the lightweight or the
  full profile. It is never part of the production Compose files, Ansible or
  the gateway's public routes; a contract script in `scripts/` checks that,
  like the deployment-silence check does for other services.
- **Bring your own key.** The student sets `ANTHROPIC_API_KEY` in a
  git-ignored `.env`. The key is passed in only through the environment, never
  through an image or a committed Compose file. Without a key the service
  refuses to start in `llm` mode and names the missing variable.
- **A keyless mock mode.** `RAG_MODE=mock` skips the model: it runs the same
  retrieval and returns an extractive answer (the top chunks, quoted, with
  their citations). Tests of the agent loop use a fake of the Anthropic
  Messages API. CI and keyless course exercises therefore cost nothing.
  (ollama-mock is not reused: it speaks the Ollama API, not Anthropic's, and
  has no tool-use scripts for these tools.)
- **Retrieval without embeddings first.** The MVP uses PostgreSQL full-text
  search (`tsvector`, ranked by `ts_rank_cd`) on chunks split by Markdown
  heading. Each chunk carries its repository, path, heading path and stack
  version, and that context is prepended to the indexed text. The model
  retrieves **agentically**: it gets the tools `search_docs`, `read_document`
  and `list_sources` and may call them several times before it answers.
  Embeddings (pgvector, with a small local ONNX model inside the container,
  so no second key) come later as a comparison mode, not as a requirement.
- **A full-context baseline.** `RAG_STRATEGY=full-context` puts the whole
  corpus in a cached prompt instead of retrieving, so students can measure
  whether retrieval earns its complexity.
- **Mandatory citations and refusals.** Every answer cites
  `repo/path#heading@version` for each claim. When the retrieved documents do
  not cover the question, the service says so instead of answering from the
  model's general knowledge.
- **A versioned index.** Ingestion reads each repository at the tag pinned by
  the current release train, so answers describe the versions the stack runs.
  The index is built in CI and shipped in the image; `lsrag reindex` rebuilds
  it from local checkouts.
- **One core, three thin interfaces.**
  - An HTTP API, `POST /ask` and `GET /search`, on a local port only.
  - An MCP server over stdio (`docker compose run --rm docs-rag mcp`, or the
    CLI binary) that exposes the retrieval tools, so the student's own agent
    (Claude Code, Cursor) does the reasoning. `ask` is offered too.
  - A CLI, `lsrag ask` and `lsrag search`.
- **Rust**, in line with the migration of the other services, on the existing
  PostgreSQL server with a database of its own (ADR 4).
- **Built to be tested.**
  - Every answer returns the retrieved chunks, their scores, the tool calls,
    the token usage and a trace id (exported to the tracing profile when it
    runs).
  - A golden dataset in the repository lists questions with the documents
    that must be retrieved and the facts the answer must contain. The
    evaluation reports recall@k, MRR, faithfulness, answer correctness,
    citation accuracy and refusal on out-of-scope questions, with an LLM
    judge for the answer metrics.
  - **Fault knobs**, documented like the fault-injection lab: `RAG_TOP_K`,
    `RAG_STRATEGY`, a stale index from an older release, and an opt-in
    "poisoned" document carrying a prompt injection for the security lab.
    These are switches a student turns on, not hidden defects.

Rejected alternatives:

- **Deploying it to production.** It would put an API key on the server and
  public, anonymous spending behind it, for a feature that is most useful next
  to a student's own editor.
- **A dedicated vector database** (Qdrant, Chroma). One more container and
  failure mode for a corpus PostgreSQL handles.
- **Embeddings from the start.** A second model to run or a second key, before
  it is shown that keyword search plus agentic retrieval is not good enough.

### Consequences

- Students pay for their own questions, and the production server, its memory
  budget and its secrets do not change.
- Without a key only the mock mode works; the course exercises must say which
  ones need a key.
- The index must be rebuilt with every release train, or answers describe old
  versions. The release checks gain a step that compares the index's versions
  with the pinned image versions.
- Answers vary with the model and its version even at temperature 0. Tests on
  real answers assert properties (citations present, required facts present,
  no forbidden claims) and thresholds over the golden dataset, not exact text.
- The stack gains its first service that sends repository content to an
  external API. The ingestion allowlist covers only documentation and specs,
  never `.env` files, secrets or Vault configuration.
