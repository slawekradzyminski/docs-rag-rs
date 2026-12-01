<!-- The text of ADR 11 in awesome-localstack docs/ARCHITECTURE_DECISIONS.md (ADR 10 is taken
on main). Keep the two in step. -->

## ADR 11: A local-only documentation assistant

**Status:** accepted, December 2026. Revised the same month: the first build, a PostgreSQL
index with our own retrieval loop, was replaced by Claude Code over plain files after the
evaluation below.

### Context

The documentation of the stack is spread over this repository and the repositories of every
service:
- here: `docs/`, `docs-site/`, the README and AGENTS.md;
- in the services: READMEs, contracts, OpenAPI specs, contributor guides, and the code itself.

Students ask the same questions about it again and again: which profile runs what, how an order
travels through warehouse, payment and notification, what a contract field means. An assistant
that answers from these repositories, with citations, helps them. The course also needs a
realistic LLM feature to test:
- groundedness and citations;
- refusals;
- prompt injection through indexed content.

Constraints:
- The production server has one vCPU and anonymous public traffic. A service that spends money
  per question would need rate limiting, a budget cap and a key on the server.
- Anthropic offers no embeddings API.
- The stack's repositories are about 1,500 text files and 13 MB.

### What was measured

The first build answered with a retrieval loop of our own: PostgreSQL full-text search, a
Messages API tool loop, and citation checking. A golden dataset of 77 questions was used to
compare four ways of answering with `claude-sonnet-5-5`:
- 36 held-out questions, written without seeing the retrieval code;
- 8 questions in Polish;
- 11 out of scope.

The [full report](https://github.com/slawekradzyminski/docs-rag-rs/blob/master/eval/reports/2026-12-01-strategies.md):

| | single search, one call | our tool loop | Claude Code over the files | whole corpus in the prompt |
| --- | ---: | ---: | ---: | ---: |
| In-scope correct | 68 % | 94 % | 88 % | 94 % |
| Polish questions correct | 1/7 | 6/7 | 6/7 | 6/7 |
| Multi-hop correct | 9/16 | 13/16 | 15/16 | 14/16 |
| Cost per question | $0.02 | $0.04 | $0.09 | $0.11, plus about $2 to write the cache |

- **A single search is not enough.** Searching once with the student's own words misses too
  often, above all in Polish.
- **An agent that searches again is what works.** Claude Code over plain files is as good as our
  own loop over a database, at about twice the cost and latency. It needs no index, no database
  and no retrieval code.
- **The whole corpus in the prompt is not worth it.** It is 780K tokens, about $2 before the
  first answer, and close to the context limit.

### Decision

- **Local only.** `docs-rag` runs only on a student's machine, as an opt-in Compose overlay
  (`docker-compose.rag.yml`). It is never part of the production Compose files, Ansible or the
  gateway; a contract script checks that.
- **A knowledge base of plain files.** `docs-rag build` copies every repository, whole, at the
  version the release train pins:
  - what goes in: documentation, specs and code;
  - what stays out: secrets, binaries and files over 512 KB;
  - two files are generated: an `INDEX.md` map and a `sources.json`;
  - the knowledge base is built in CI and baked into the image;
  - there is no database and no index.
- **The harness answers.** `docs-rag ask` runs Claude Code headless (`claude -p`) in the
  knowledge base:
  - its tools are `Read`, `Grep` and `Glob` only;
  - for questions about behaviour it checks the code, cites it next to the documentation and
    flags where the two disagree (0.2.1: 61/66 correct, against 59/66 when it preferred the
    documentation, at $0.12 against $0.09 a question);
  - it starts from an empty environment and runs `--bare` with the student's key, under a
    per-answer budget cap.

  The pinned Claude Code binary is in the image, checked against its release checksum.
- **Bring your own key.** The student sets `ANTHROPIC_API_KEY` in a git-ignored `.env`. The key
  never goes into an image or a committed file. Without a key `ask` names the missing variable.
- **Keyless tools and a mock mode.**
  - The MCP tools `search_docs`, `read_document` and `list_sources` need no key: a student's own
    agent can reason over the same knowledge base.
  - `RAG_MODE=mock` quotes the best matching lines instead of asking a model.
  - CI never needs a key: tests use a fake `claude` and a fake Messages API.
- **Mandatory citations and refusals.** Every claim cites `[repo/path@version]` or
  `[repo/path#anchor@version]`.
  - A citation holds only when it names a file at its version that the harness read or found.
    Other citations are removed.
  - An answer left without one becomes a refusal that names the repositories searched.
- **Two interfaces:** the CLI (`docker compose run --rm docs-rag ask "..."`) and an MCP server
  over stdio (`docker compose run --rm -T docs-rag`).
- **Built to be tested.**
  - Every answer returns the documents consulted, the tool calls, token usage, cost and a trace
    id.
  - The golden dataset, an LLM judge checked against hand-labelled answers, and reports in the
    repository measure correctness, faithfulness, citations, refusals, cost and latency.

Rejected:
- **Deploying it to production:** a key on the server and anonymous spending behind it.
- **Our own retrieval over PostgreSQL:** built, measured and replaced. It is no better than the
  harness and has more parts.
- **Embeddings and a vector database:** a second model or a second key, and nothing measured
  calls for them.
- **The whole corpus in one prompt:** about $2 per cold cache, and close to the context limit.

### Consequences

- **Students pay for their own questions,** about $0.09 each. The production server, its memory
  budget and its secrets do not change.
- **The image is large,** about 520 MB unpacked, mostly the Claude Code binary, which ships with
  it.
- **Releases.** The knowledge base and the Claude Code version must be bumped with the release
  train, or answers describe old versions.
- **Answers vary** with the model and the harness version. Tests on real answers assert
  properties and thresholds over the golden dataset, not exact text.
- **External calls.** The stack gains a service that sends repository content to an external
  API. Credential-looking files are left out of the knowledge base.
