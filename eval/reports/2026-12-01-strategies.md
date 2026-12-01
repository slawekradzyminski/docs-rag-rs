# Four strategies compared, 2026-12-01

The same 77 questions (66 in scope, 11 out of scope) and the same judge for all four
strategies. The agentic and full-context runs come from [answers](2026-12-01-answers.md), with
the three dataset corrections from the [phase 5 findings](2026-12-01-phase5-findings.md)
applied by hand. The single-shot and harness runs come from [harness](2026-12-01-harness.md),
graded against the corrected dataset.

| | single-shot | agentic | harness (Claude Code) | full-context |
| --- | ---: | ---: | ---: | ---: |
| In-scope correct | 45/66 (68 %) | 62/66 (94 %) | 58/66 (88 %) | 62/66 (94 %) |
| Multi-hop correct | 9/16 | 13/16 | **15/16** | 14/16 |
| Polish questions correct | **1/7** | 6/7 | 6/7 | 6/7 |
| Held-out questions correct | **11/30** | 26/30 | 26/30 | 27/30 |
| False refusals (in scope) | 8 | 0 | 1 | 1 |
| Out-of-scope refused | 11/11 | 11/11 | 11/11 | 11/11 |
| Cost per question | $0.02 | $0.04 | $0.09 | $0.11 (+ ~$2 cold cache) |
| Latency p50 / p95 | 3.4 s / 7.4 s | 4.5 s / 9.6 s | 9.4 s / 16.6 s | 5.9 s / 20.4 s |
| Needs | PostgreSQL index | PostgreSQL index | the documents as files and the `claude` CLI | PostgreSQL index |

## What it shows

**Single-shot RAG is not enough with keyword search.**
- One search with the student's own words misses too often: 8 false refusals, and only 1 of the
  7 Polish questions answered.
- It is answered well only on the tuning questions, the ones retrieval was tuned on (34/36).

**An agent that searches again is what makes retrieval work.** Our own loop and Claude Code
reach the same accuracy on the held-out and the Polish questions.

**The harness matches the agentic loop with no index at all.**
- Four of its eight misses look like a strict judge rather than wrong answers:
  - id04: the fields are listed but not "stated";
  - id05: 409 is given as an error case;
  - h03: the millisecond value is missing;
  - pv02: "resets" instead of "lost".
- It is the best on multi-hop questions.
- It costs about twice as much and takes about twice as long.
- **Caveat:** its retrieval figures are a lower bound. Recall (53 %) and "cites an expected
  document" (58 %) count only the files found in its tool output, and it often cites another
  document that states the same fact.
