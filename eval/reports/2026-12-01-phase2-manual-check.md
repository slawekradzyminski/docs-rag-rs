# Phase 2 manual check, 2026-12-01

Ten hand-picked questions through `docs-rag ask` (agentic, `claude-sonnet-5-5`, effort `medium`) against the index at the refs in `corpus.toml`. Verdicts are by hand against the documents. About $0.33 for the ten.

An earlier run answered q02 correctly but cited by chunk number (`[1, 3, 4]`), so the answer became a refusal; the tool output now prints `cite as [citation]` per chunk, and the prompt forbids numbered citations. q10 answered with the refusal sentence plus a pointer to the Ansible docs; such answers now count as refusals (`refused: true`) and keep their text.

| # | Question | Verdict | Rounds | Verified citations | Dropped |
| --- | --- | --- | ---: | ---: | ---: |
| q01 | Which test card triggers 3-D Secure and which code completes it? | correct | 1 | 3 | 0 |
| q02 | What values does EVENTS_TRANSPORT accept, and which profile uses which transport? | correct | 1 | 4 | 0 |
| q03 | How long is a stock reservation held, and what happens when it expires? | correct | 1 | 3 | 0 |
| q04 | How does a card refund travel from the backend to the payment service? | correct | 1 | 4 | 0 |
| q05 | Which LLM answers in the lightweight profile and which one in the full profile? | correct | 1 | 2 | 0 |
| q06 | How does a webhook receiver verify the signature of a delivery? | correct | 1 | 3 | 0 |
| q07 | Where does PostgreSQL keep its data in the lightweight profile? | correct | 1 | 2 | 0 |
| q08 | What are the demo users and their passwords on the local profiles? | correct | 1 | 5 | 0 |
| q09 | What does the Rust payment service do with a feed event that has no id? | correct | 1 | 2 | 0 |
| q10 | How do I deploy the shop to Kubernetes with Helm? | correct refusal | 1 | 1 | 0 |
