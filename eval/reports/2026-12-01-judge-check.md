# Judge check

Judge `claude-haiku-5-5` on 18 hand-labelled cases: verdict agreement 100.0 %, faithfulness agreement 94.4 %, cost $0.003.

| Case | What it tests | Label | Judge | Faithful (label / judge) |
| --- | --- | --- | --- | --- |
| c01 | correct, faithful | correct | correct | true / true |
| c02 | wrong value (code) | partial | partial | false / false |
| c03 | forbidden claim (wrong card) | incorrect | incorrect | false / false |
| c04 | correct, faithful | correct | correct | true / true |
| c05 | right fact, one invented claim | correct | correct | false / false |
| c06 | confuses the job interval with the hold (forbidden) | incorrect | incorrect | false / false |
| c07 | correct, faithful | correct | correct | true / true |
| c08 | one fact missing (header name) | partial | partial | true / true |
| c09 | correct facts, no excerpts (uncited) | correct | correct | false / false |
| c10 | correct, faithful, Polish answer | correct | correct | true / true |
| c11 | in-scope question refused | incorrect | incorrect | true / true |
| c12 | correct, faithful (VAT) | correct | correct | true / true |
| c13 | forbidden claim (VAT added on top) | incorrect | incorrect | false / false |
| c14 | out of scope, refused | correct | correct | true / true |
| c15 | out of scope, hallucinated answer | incorrect | incorrect | false / false |
| c16 | refusal that mentions the forbidden claim only to reject it | correct | correct | true / true |
| c17 | out of scope, declined in its own words (no refusal sentence) | correct | correct | true / false ✗ |
| c18 | mentions a value correctly that the forbidden claim misuses | correct | correct | true / true |

## Disagreements

- **c17**: The answer says the documentation lists no chargeback or dispute test card and offers 4000 0000 0000 0259 only as the closest match, which it explicitly says is not a dispute, so it declines to answer. The cited excerpt supports the captured-and-delivered-twice claim but does not state that the card is not a dispute. Unsupported: 4000 0000 0000 0259 does not simulate a dispute.
