# docs-rag-rs

Answers questions about the [awesome-localstack](https://github.com/slawekradzyminski/awesome-localstack)
training stack, with citations. A **harness**, Claude Code (`claude -p`), reads a **knowledge
base** of plain files: every repository of the stack, whole, at the version the stack runs. There
is no database and no index. It runs only on a student's machine, with the student's own Anthropic
API key, or keyless in mock mode. It is also a system under test for the LLM-testing lessons.

- [docs/adr-10-draft.md](docs/adr-10-draft.md): the decision.
- [docs/plan.md](docs/plan.md): the build plan and what each phase delivered.

```bash
cargo test --locked                                # no key, no Docker, no database
docker build -t docs-rag-rs:local .
scripts/container-smoke.sh docs-rag-rs:local       # the container contract
```

## How it works

1. **`docs-rag build`** fetches every repository of [corpus.toml](corpus.toml) at its pinned ref
   and copies its text files (documentation, specs and code) to `kb/<repo>/<path>`.
   - **Left out:** `.env*`, secrets, Vault files, keys, binary files, files over 512 KB, and any
     file that looks like it holds a credential (the build names it).
   - **`INDEX.md`:** the map the harness reads first. It lists every Markdown document with its
     title and section anchors, and counts the other files by folder.
   - **`sources.json`:** the same as data, with the version of each repository.
2. **`docs-rag ask`** (or the MCP tool `ask`) runs `claude -p` in the knowledge base folder.
   - **Tools:** `Read`, `Grep` and `Glob` only; the harness does its own searching.
   - **Isolation:** the child process gets an empty environment and one credential. With a key or
     a token it also gets a fresh, empty `HOME` (no settings, plugins, memory or sessions of the
     user); CLAUDE.md files and auto-memory are off; `--max-budget-usd` caps the cost of one
     answer. Not `--bare`: it would also take `Grep` and `Glob` away, and a run that lacks any of
     the three tools fails.
3. **Every claim is cited** as `[repo/path@version]` or `[repo/path#anchor@version]`.
   - **What holds:** a citation that names a file of the knowledge base, at its version, that the
     harness actually read or found. Any other citation is removed.
   - **Refusal:** an answer left without a citation becomes "The documentation does not cover
     this question", followed by the repositories searched.

The image bakes in the knowledge base (`/kb`, built during the image build) and Claude Code's
native Linux build, pinned to a version and checked against the release's SHA-256.

## Use

```bash
docs-rag build --out kb                                   # or --checkouts ~/IdeaProjects
export RAG_KB=kb ANTHROPIC_API_KEY=...
docs-rag ask "How does a card refund reach the payment service?"
docs-rag ask --json "..."           # documents consulted, tool calls, usage, cost, trace id
docs-rag ask --mode mock "..."      # no key: the best matching lines, quoted with citations
docs-rag search EVENTS_TRANSPORT    # keyless search (BM25 over the files)
docs-rag sources [--repo NAME]      # repositories and versions, or one repository's documents
docs-rag read awesome-localstack/docs-site/docs/reference/EVENT_FEED.md [--anchor ...]
```

With Docker, from the image (the knowledge base is inside):

```bash
docker run --rm -e ANTHROPIC_API_KEY slawekradzyminski/docs-rag-rs ask "..."
```

| Variable | Default | Meaning |
| --- | --- | --- |
| `ANTHROPIC_API_KEY` | none | Your own key; never logged |
| `RAG_KB` | `kb` (`/kb` in the image) | The knowledge base |
| `RAG_MODE` | `llm` | `llm` (Claude Code) or `mock` (no model) |
| `RAG_MODEL` | `claude-sonnet-5-5` | The answering model |
| `RAG_EFFORT` | `medium` | `low`, `medium`, `high`, `xhigh` or `max` |
| `RAG_MAX_BUDGET_USD` | `1` | The most one answer may cost |
| `RAG_CITATION_CHECK` | `on` | `off` keeps unverified citations (flagged) |
| `RAG_HARNESS_CLAUDE` | `claude` | The Claude Code executable |
| `RAG_HARNESS_AUTH` | `auto` | `auto`, `api-key`, `oauth-token` (`CLAUDE_CODE_OAUTH_TOKEN` from `claude setup-token`) or `login` (the CLI's own login) |

## MCP server

`docs-rag mcp` (the image's default command) serves four tools over stdio:

- **`ask`:** a complete, cited answer from the harness. Needs a key; in mock mode it quotes lines.
- **`search_docs`, `read_document`, `list_sources`:** keyless access to the same knowledge base,
  for your own agent to reason over.

```bash
claude mcp add docs-rag --env RAG_KB=/path/to/kb -- /path/to/docs-rag mcp
```

With the stack's Compose overlay: `claude mcp add docs-rag -- docker compose run --rm -T docs-rag`.

## Evaluation with a model

These runs use your key, by hand, never in CI. A run of the 77 questions through the harness costs
about $7, plus about $0.15 for the judge.

```bash
export ANTHROPIC_API_KEY=... RAG_KB=kb
docs-rag eval --judge-check eval/judge-check.yaml        # is the judge still right? (< $0.01)
docs-rag eval --only sf01,h09,h31                        # a few questions
docs-rag eval --out eval/reports/$(date +%F)-harness     # writes .md and .json
docs-rag eval --search-only                              # keyless: how search_docs ranks
```

**The dataset.** [eval/golden.yaml](eval/golden.yaml) holds 77 questions:
- 41 tuning questions and 36 held out;
- 8 of them in Polish;
- 11 out of scope.

**The judge.** Every answer is graded by an LLM judge (`claude-haiku-5-5`; change it with
`RAG_JUDGE_MODEL` or `--judge-model`) with structured output. It checks:
- every required fact: is it present?
- every forbidden claim: is it made?
- every claim of the answer against the files it cites: is it supported?

**The verdict** comes from those checks in code:
- correct when every fact is present and no forbidden claim is made;
- partial when only some facts are present;
- incorrect otherwise;
- an in-scope refusal is incorrect, and an out-of-scope question is correct only when refused.

[eval/judge-check.yaml](eval/judge-check.yaml) holds hand-labelled answers for checking the judge.
Reports are in [eval/reports](eval/reports).
