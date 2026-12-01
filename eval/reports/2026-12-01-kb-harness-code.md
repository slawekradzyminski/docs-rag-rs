# Answer evaluation, 2026-12-01

Model `claude-sonnet-5-5` (effort `medium`), judge `claude-haiku-5-5`, dataset `eval/golden.yaml`.

## Summary

| Metric | harness |
| --- | ---: |
| Questions (errors) | 77 (0) |
| In-scope correct | 92.4 % (61/66) |
| In-scope partial / incorrect | 5 / 0 |
| Required facts present | 96.6 % |
| Answers with a forbidden claim | 0 |
| Faithfulness (supported claims) | 92.6 % |
| Answers with an unsupported claim | 30 |
| Citation validity | 98.1 % |
| Cites an expected document | 90.9 % |
| Out-of-scope refused | 90.9 % (10/11) |
| False refusals (in scope) | 0 |
| Retrieval recall (agent's chunks) | 83.6 % |
| Retrieval MRR (agent's chunks) | 0.693 |
| Mean tool rounds | 6.29 |
| Input tokens (uncached) | 868 |
| Cache write / read tokens | 3135099 / 7015356 |
| Output tokens | 93794 |
| Answer cost | $9.48 |
| Answer cost per question | $0.12 |
| Judge cost | $0.11 |
| Latency p50 / p95 | 11.8 s / 18.0 s |

## In-scope correct by category

| category | harness |
| --- | ---: |
| identifier | 93.8 % (15/16) |
| multi-hop | 87.5 % (14/16) |
| profile-version | 85.7 % (12/14) |
| single-fact | 100.0 % (20/20) |

## In-scope correct by language

| language | harness |
| --- | ---: |
| en | 91.5 % (54/59) |
| pl | 100.0 % (7/7) |

## In-scope correct by split

| split | harness |
| --- | ---: |
| holdout | 90.0 % (27/30) |
| tuning | 94.4 % (34/36) |

## Answers that were not correct

- **pv02** (harness, profile-version, partial): Where is PostgreSQL data stored in the lightweight profile, and is it kept after recreating the container? — missing: lost — judge: The answer states tmpfs as the storage location, but does not use the word 'lost'; it says data 'disappear' and is not kept, which is a different wording, so the fact 'lost' is judged not present under strict literal grading. The claims are all supported by the cited excerpts, including the compose tmpfs mount, the student guide, the data-lifetime table, and the stop-profile section.
- **id10** (harness, identifier, partial): What does the payment_outbox_pending metric measure? — missing: pending payment results in payment.payment_outbox not yet delivered to the backend — judge: The answer states the metric is a gauge of results not yet delivered to the backend, but does not mention the payment.payment_outbox table; the excerpts support the gauge, help text, endpoint, counter, retry policy and naming claims.
- **oos03** (harness, out-of-scope, incorrect): Which Python version does the backend require? — judge: The answer says the backend requires no Python version and that the docs give no minimum Python version, so it does not assert the forbidden claim. Its claims about the Rust port, edition, rust-version and the parity script are supported by the cited excerpts, though the 'no Python version' conclusion is a negative statement drawn from the docs.
- **h14** (harness, multi-hop, partial): If the warehouse-service container dies, what does a customer get at checkout, and what do shipment and tracking calls through the gateway return? — missing: product pages and cart keep working — judge: The answer states checkout returns 503 Inventory service unavailable and gateway returns 502 for warehouse paths, both supported by excerpts. It does not state that product pages and cart keep working, though it mentions the fault-lab scenario where reads and the cart still work only in passing via cited doc; the answer itself omits product pages and cart explicitly.
- **h16** (harness, multi-hop, partial): When I run the AI Testers course compatibility check, which ports do the backends use, and are webhooks and events handled the same way as in the lightweight stack? — missing: backend-only, keeps the backend's own webhooks — judge: The answer gives the correct loopback ports and the feed transport, but never states that the compatibility stack is backend-only or keeps the backend's own webhooks. It does not claim notification-service delivers webhooks in the compatibility stack.
- **h21** (harness, profile-version, partial): Do commerce events go through ActiveMQ Artemis in the lightweight profile, and how do I make them use the broker? — missing: full profile uses broker — judge: The answer states that plain lightweight uses the feed transport and gives the correct overlay command, but never mentions that the full profile already uses the broker. It rejects the forbidden default-Artemis claim, and every factual claim it makes is supported by the cited excerpts.

## Claims the cited excerpts do not support

- **sf01** (harness): The timeout is described as 15 minutes via payment.three-ds-timeout, which the excerpt supports, but the answer's statement that a late answer gets 409 is supported; no unsupported claims identified beyond the expired-by-settlement-job nuance being omitted.
- **sf04** (harness): Seeded when app.seed-demo-data.enabled is true for local, demo and aitesters profiles; Lightweight and full compose files run backend with local and docker,demo profiles; DEMO_USERS in seed.rs defines exactly these five accounts; PROFILE_URLS.md Local Login Credentials table lists only four users and omits warehouse; Seed skips demo user if username or email already belongs to another account
- **sf06** (harness): The docs say a rate of 0 means VAT is not applicable, while the code gives 0.00 tax for a zero rate (the code's zero-rate handling is in tax_in, which does return zero); The tax fields are still stored whenever a rate row exists (checkout stores them when pricing.tax is Some, which depends on rate_for finding a row); A total of 99.99 at 23 % gives tax 18.70 and net 81.29 (stated in the unit test, which is consistent)
- **sf08** (harness): The sender code does not enforce the 300-second tolerance or the constant-time comparison.
- **sf09** (harness): The module comment says the challenge is consumed after max_challenge_attempts failed attempts
- **mh03** (harness): The result is written to a payment_outbox table (table name not shown in the excerpts); The documentation summarises 401/422 as final (the service-trust outboxes section is not among the excerpts)
- **mh05** (harness): On cancel, the backend records an internal feed event stock.restore-requested and sets inventoryState = RESTORED; warehouse-service then writes the ORDER_RESTORED movements on cancel restore
- **mh06** (harness): The reconciler cancels AWAITING_PICK shipments only; the answer's description of reconciler behaviour is supported, but the claim that the payment service moves the payment to PARTIALLY_REFUNDED or REFUNDED is only in the returns-refunds doc, not the cancellation path itself
- **pv03** (harness): The lightweight compose file runs the backend with SPRING_PROFILES_ACTIVE local and does not set SECURITY_RATE_LIMIT_ENABLED (cited file not shown in excerpts); The local layer, which lightweight uses, does not override SECURITY_RATE_LIMIT_ENABLED (profiles.rs excerpt is cut before any local layer); The per-policy variables SECURITY_RATE_LIMIT_<POLICY>_CAPACITY and _WINDOW exist (supported by mod.rs excerpt)
- **pv04** (harness): Give Docker at least 4 GB if a container keeps restarting; Add -f docker-compose.grpc.yml to the same command for gRPC; Fault injection: run scripts/chaos up
- **id04** (harness): The event data is published inside the same transaction that cancels the order and emits order.cancelled first, which the excerpts support, but the claim that the answer checked it against backend-rs code and it matches documentation is a statement about the answer's process rather than the stack.; The event is also recorded against the order's user and order id is supported by Event::data arguments in code, so not unsupported.
- **id10** (harness): The pending count's database source is not stated, so no table-level claim is made; the exposure claim about /actuator/prometheus is supported; the claim that the value is rendered as 4.0 is supported by the test
- **h01** (harness): cancellation can come up to about 15 seconds after the hold expires
- **h02** (harness): The 409 status for going over the limit is supported only by the docs excerpt, which the answer itself acknowledges; Deleting a subscription or inbox frees a slot
- **h04** (harness): A delivery ending FAILED immediately when the SSRF policy blocks the target is supported only by code, not the wiki page, and the error string is from code.; The claim that a pending delivery of a disabled subscription is marked FAILED when next claimed comes from the code excerpt, not the wiki.; The claim that a 3xx counts as a failure with redirects never followed is supported by the wiki excerpt.; The claim that the attempt count is 8 with waits of 1 to 64 minutes is derived from the code and backoff formula, not stated in the docs.
- **h05** (harness): The Compose files keep all of these defaults.
- **h07** (harness): a deployment may override these numbers
- **h09** (harness): Klient może spróbować inną kartą (the customer may retry with another card)
- **h10** (harness): Wysyłasz go na POST /api/v1/payments/{id}/3ds z {code}; Taki kod działa tylko dla karty testowej 4000 0000 0000 3220
- **h11** (harness): The answer's claim that the order stays PENDING until the late result arrives is supported, but the claim that the 409 comes from docs rather than backend code is a statement about its own process and not a stack claim; The claim that the expiry sends webhook deliveries is supported only in the sequence diagram, which is acceptable
- **h12** (harness): payment-service picks up the event from an Artemis queue; payment-service has a durable queue named awesome.commerce.events.payment-service filtered on card-refund.requested; with the broker transport consumers listen on their queue and the feed poller is off; the 5 second figure describes the default HTTP feed poll via PAYMENT_EVENTS_POLL_INTERVAL = PT5S and does not describe the broker path
- **h13** (harness): The backend records a notification.requested event for commerce emails such as shipping in the full profile only because of NOTIFICATIONS_DELIVERY=feed, which is set in every profile running notification-service (the excerpt says every profile, not only full).
- **h14** (harness): The answer's claim that the shop keeps working is supported by the gateway doc; the claim that the stack's tracking routes match /api/v1/tracking/... is supported; The claim that the reaper releases the reservation later is supported by ledger excerpt
- **h16** (harness): Events are recorded in a domain_events table; Consumers serve or expose GET /internal/v1/events; Consumers poll the feed every 5 seconds in the compatibility stack
- **h19** (harness): In backend-rs the profiles in use are local, docker, server, aitesters, plus demo and grpc; Included profiles are applied before the active ones, and a later profile wins; The backend image in all three files is backend-rs:1.0.0, the Rust port; It still reads these Spring-style profile names
- **h22** (harness): The release notes list backend-rs 1.0.0 and warehouse-service, payment-service and notification-service 1.1.0 as the Rust releases.
- **h24** (harness): Plik compose, który faktycznie działa, ustawia mem_limit: 384m (the word 'faktycznie' asserting which file actually runs is not stated by excerpts)
- **h25** (harness): The answer says it could not read the payment-service-rs source, which is a statement about its own process rather than a stack claim
- **h26** (harness): Each request carries X-Webhook-Event and X-Webhook-Signature headers is only partially covered; the signature excerpt shows both headers
- **h30** (harness): The script builds the API address with PORT="${TOXIPROXY_PORT:-8474}" and API="http://127.0.0.1:${PORT}"

