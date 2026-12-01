# Phase 5 findings, 2026-12-01

The first answer evaluation. It compares the two strategies, agentic and full-context, on the
77-question golden dataset:
- 41 tuning questions, the ones retrieval was tuned on in phase 1;
- 36 held-out questions, written by an agent that saw only the corpus;
- 8 questions in Polish;
- 11 out-of-scope questions.

Answers come from `claude-sonnet-5-5` at effort `medium`. The grader is `claude-haiku-5-5`.

The generated reports:
- [answers](2026-12-01-answers.md) and its [JSON](2026-12-01-answers.json): every answer, judgement, token count and latency;
- [retrieval](2026-12-01-retrieval.md): keyless search ranking;
- [judge check](2026-12-01-judge-check.md).

## Headline

| | agentic | full-context |
| --- | ---: | ---: |
| In-scope correct, as measured | 60/66 (90.9 %) | 60/66 (90.9 %) |
| In-scope correct, after the dataset corrections below | **62/66 (93.9 %)** | **62/66 (93.9 %)** |
| Out-of-scope refused | 11/11 | 11/11 |
| Forbidden claims | 0 | 0 |
| False refusals (in scope) | 0 | 1 |
| Cost per question | $0.04 | $0.11 (cold cache: about $2 for the first question) |
| Latency p50 / p95 | 4.5 s / 9.6 s | 5.9 s / 20.4 s |

**Recommendation: keep `agentic` as the default.** The two strategies answer equally well. The
agentic one costs about a third as much, is faster at p95, and has no cold-cache cost. Each
full-context request sends about 780K tokens, about 78 % of the 1M context window. That limit is
already close, and the corpus will grow.

## Dataset corrections

Three tuning questions were wrong, not the answers. They are corrected in `eval/golden.yaml`. The
affected answers were re-graded by hand from the JSON report, without a new run:

- **pv08** (server monitoring) expected Prometheus and Alertmanager. At the pinned commit, the
  documents say production runs no metrics stack: the host watchdog and Waitcher replaced it in
  phase C.
  - The agentic answer said exactly that: re-graded as correct.
  - The full-context answer refused: still incorrect, a genuine false refusal.
- **mh07** (following a request) expected "correlation id". The documents use `X-Request-Id` and
  `traceparent`, and both answers explain those two. The agentic answer was already correct; the
  full-context answer is re-graded as correct.
- **id10** (`payment_outbox_pending`) expected only the line in `PORTING.md`. The metric is
  defined in `FAULT_INJECTION_LAB.md`, and both answers gave that definition. Both are re-graded
  as correct.

## What still fails (genuine)

- **Multi-hop answers lose details:** after the corrections, 13/16 are correct with the agentic strategy and 14/16 with full context.
  - h11 drops the 10-second settlement delay.
  - h16 does not say that webhooks stay in the backend.
  - h12 names the payment-service queue only loosely.
  - Facts spread across several documents are where answers lose most.
- **h18 (Polish, agentic):** the answer quotes memory figures from a different benchmark table
  (2–4 MB and 199–240 MB) instead of the ones the question means (5.5 MiB and 300 MiB). This is a
  real retrieval miss.
- **h27 (agentic):** the answer gives the per-queue DLQ names and the 5 attempts but not the
  `commerce.events.DLA` address.
- **h24 (Polish, full-context):** the answer confuses the tmpfs size with `mem_limit`.
- **pv08 (full-context):** a false refusal with the answer in its context.

## Retrieval: overfitting is real, and the agent hides most of it

| Keyless search, recall@10 | Value |
| --- | ---: |
| Tuning questions | 0.903 |
| Held-out questions | **0.678** |
| Polish questions | **0.571** |
| Multi-hop questions | 0.521 |

- **Single-shot ranking was overfitted to the tuning questions.** It also handles Polish poorly,
  because English full-text search cannot match Polish words.
- **The agent recovers most of this.** It searches again with other English wording, so the
  chunks it retrieves contain 91.9 % of the expected documents. Held-out answers are 86.7 %
  correct as measured (26/30), against 90.0 % for full context.
- **Raw search consumers are exposed.** Polish questions go through raw search in `mock` mode, in
  `/search` and in the MCP `search_docs` tool used by a student's own agent; there they get much
  weaker results. Query translation, or embeddings (phase 7), are the candidates.
- **The CI gate is now a regression gate on the tuning questions** (recall@10 ≥ 0.85). Held-out
  numbers are reported and must never be tuned on; new questions are the way to measure progress.

## Faithfulness and citations

- **Citations:** 100 % (agentic) and 99.7 % (full-context) of the citations the model wrote point
  at retrieved chunks.
- **Faithfulness:** the judge finds 90–93 % of claims supported by the cited excerpts. Answers
  with at least one unsupported claim: 27 (agentic) and 29 (full-context).
- **Read that count with care.** Most flagged claims are true details stated near, but not
  inside, the cited chunk: a neighbouring section, or a document cited at document level whose
  excerpt was cut at the judge's 60K-character budget. At least one flag is judge noise: mh03
  lists "no clear unsupported claim identified" as an unsupported claim. The verdicts are
  reliable; the faithfulness numbers are an upper bound on the problem.

## The judge

- **Agreement:** on 18 hand-labelled cases, the verdict matches in 18 and faithfulness in 17. In
  the remaining case (c17), the judge counts "the documentation lists no such card" as an
  unsupported claim, against its rubric.
- **Who labelled the cases:** the author (Claude) wrote and labelled them, not a person.
  Corrupting a correct answer makes most labels hold by construction. Even so, a person should
  review `eval/judge-check.yaml`.
- **Scoring rule:** correct means every required fact is present, so the verdict is strict on
  multi-fact questions. Partial answers are counted separately.

## Cost of this phase

About $14 in API usage:
- the full run: $3.18 for agentic answers, $8.41 for full-context answers, $0.10 for the judge;
- a 3-question trial run: about $2.2;
- three judge checks: under $0.01.

Almost all of it was the full-context strategy, whose cache is written fresh on each run.
