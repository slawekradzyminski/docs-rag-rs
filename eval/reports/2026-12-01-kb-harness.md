# Answer evaluation, 2026-12-01

Model `claude-sonnet-5-5` (effort `medium`), judge `claude-haiku-5-5`, dataset `eval/golden.yaml`.

## Summary

| Metric | harness |
| --- | ---: |
| Questions (errors) | 77 (0) |
| In-scope correct | 89.4 % (59/66) |
| In-scope partial / incorrect | 7 / 0 |
| Required facts present | 93.9 % |
| Answers with a forbidden claim | 0 |
| Faithfulness (supported claims) | 94.9 % |
| Answers with an unsupported claim | 24 |
| Citation validity | 98.4 % |
| Cites an expected document | 87.9 % |
| Out-of-scope refused | 90.9 % (10/11) |
| False refusals (in scope) | 0 |
| Retrieval recall (agent's chunks) | 80.1 % |
| Retrieval MRR (agent's chunks) | 0.712 |
| Mean tool rounds | 4.30 |
| Input tokens (uncached) | 662 |
| Cache write / read tokens | 2476130 / 3071601 |
| Output tokens | 69301 |
| Answer cost | $7.19 |
| Answer cost per question | $0.09 |
| Judge cost | $0.06 |
| Latency p50 / p95 | 8.6 s / 14.9 s |

## In-scope correct by category

| category | harness |
| --- | ---: |
| identifier | 87.5 % (14/16) |
| multi-hop | 81.2 % (13/16) |
| profile-version | 85.7 % (12/14) |
| single-fact | 100.0 % (20/20) |

## In-scope correct by language

| language | harness |
| --- | ---: |
| en | 91.5 % (54/59) |
| pl | 71.4 % (5/7) |

## In-scope correct by split

| split | harness |
| --- | ---: |
| holdout | 83.3 % (25/30) |
| tuning | 94.4 % (34/36) |

## Answers that were not correct

- **id02** (harness, identifier, partial): What does the reservationExpiresAt field on an order mean? — missing: the time the stock reservation expires — judge: The answer gives the deadline meaning and UTC ISO-8601 format but never states that the field is the time the stock reservation expires, instead calling it a payment deadline. Most claims are supported by the excerpts, though the 'deadline for paying' framing and the 'paying the order' claims are only loosely supported.
- **id10** (harness, identifier, partial): What does the payment_outbox_pending metric measure? — missing: pending payment results in payment.payment_outbox not yet delivered to the backend — judge: The answer states the metric is a gauge but describes it as rows in the payment_outbox table, not the required 'payment.payment_outbox' wording, and mostly relies on code excerpts beyond the doc about retries; several claims (exposure path, missing-line behavior) are supported by the cited code and README, while the retry policy is supported by the outbox table.
- **oos03** (harness, out-of-scope, incorrect): Which Python version does the backend require? — judge: The answer says the backend requires no Python version and gives no minimum for the parity script, so it does not assert the forbidden claim. Its claims about the Rust port, Cargo/toolchain, and the parity script are supported by the excerpts, but the claim that the files state no Python version is a statement about the documentation rather than the stack and so not counted as a claim; the 'no Python version required' assertion is itself a claim that the excerpts do not directly support.
- **h15** (harness, multi-hop, partial): I want a frontend build that runs without payment-service. How do I hide the card payment screens, and what would the gateway answer for payment URLs when the service isn't there? — missing: backend keeps serving — judge: The answer states the VITE_PAYMENT_ENABLED=false build argument and the 502 responses for payment paths, and it does not claim the gateway fails to start. It only says the backend API starts without payment-service, which is weaker than the required 'backend keeps serving'. All twelve factual claims are supported by the cited excerpts.
- **h16** (harness, multi-hop, partial): When I run the AI Testers course compatibility check, which ports do the backends use, and are webhooks and events handled the same way as in the lightweight stack? — missing: backend-only, keeps the backend's own webhooks; feed transport — judge: The answer gives the correct loopback ports but does not state the required webhook/feed facts; it says the docs don't say whether the compatibility stack reproduces the event feed or webhooks, so the comparison is not answered. It does not assert that notification-service delivers webhooks.
- **h18** (harness, multi-hop, partial): Ile pamięci zużywa kontener mocka Ollamy przepisanego na Rusta w porównaniu z wersją Javową i na jakim porcie hosta profil lightweight wystawia ten mock? — missing: 5.5 MiB (Rust); 300 MiB (Java) — judge: The answer gives Rust about 2 MB and Java about 199 MB, not the required 5.5 MiB and 300 MiB, so the memory facts are missing. It correctly states the mock is published on host port 11434 and does not claim 8081 for the mock. All its claims are supported by the cited excerpts, and it does not refuse.
- **h21** (harness, profile-version, partial): Do commerce events go through ActiveMQ Artemis in the lightweight profile, and how do I make them use the broker? — missing: full profile uses broker — judge: The answer correctly says the plain lightweight profile uses the feed transport and gives the overlay command, but it never states that the full profile uses broker. Nearly all claims are supported by the excerpts; only the claim that the overlay file sets consistent transport for every service is not directly stated.
- **h24** (harness, profile-version, partial): Gdzie PostgreSQL trzyma dane w profilu lightweight, a gdzie w profilu full? Czy po restarcie kontenera stracę dane? — missing: lightweight: tmpfs 384 MiB, data lost on recreate — judge: The answer covers the tmpfs persistence for lightweight, the data loss on recreate, the named volume postgres19-data and port 5432 for full. It omits the 384 MiB size. It makes no claim that lightweight uses a named volume, and every factual claim is supported by the cited excerpts.

## Claims the cited excerpts do not support

- **mh02** (harness): Shipment is released with the order status moving to fulfilment via warehouse operator release, which is supported.; Mixed order can be split across KRK and GDN locations is supported by split-shipments excerpt.
- **mh04** (harness): Emails are not delivered to real addresses.
- **mh05** (harness): The documentation notes that the projection is eventually consistent for warehouse-only changes (ADR excerpt does state this, so supported)
- **mh06** (harness): The shipment becomes CANCELLED with lastActor = "system" for AWAITING_PICK or PICKED (only partly stated; PICKED is in the table, so supported); payment-service pulls card-refund.requested for cancellations up to about 5 seconds later (excerpt describes this for return refunds only); payment-service moves the payment to PARTIALLY_REFUNDED or REFUNDED for cancellation refunds (not stated for cancellations); The cancellation-refunds section says payment-service handles each cancellation event the same way (excerpt only says see Card payments page for how payment-service handles each event)
- **pv05** (harness): The wiki page is out of date, because the Compose files carry the exact pins.
- **id02** (harness): reservationExpiresAt is the deadline for paying an order; an unpaid order gives stock back after that time; the order's stock deduction is a hold with a time limit introduced in backend 3.21.0 (version wording only partly supported); ReservationExpiryJob cancels the order and the coupon and tenders are returned on expiry (supported); a late CAPTURED result gets 409 and payment is VOIDED (supported); payment-service refuses a new payment once reservationExpiresAt has passed (supported)
- **id10** (harness): The metric counts rows in the payment_outbox table; payment_outbox_failed_total counts rows given up on separately
- **oos03** (harness): The backend doesn't require any Python version
- **h01** (harness): Because the job polls, the actual cancellation can come up to about 15 seconds after the 30 minutes.
- **h04** (harness): A delivery that fails its last attempt ends FAILED (flowchart supports this, so supported); Retries after a secret rotation use the new secret is supported; no unsupported claim identified beyond minor inference that an SSRF-blocked URL ends FAILED immediately (supported by excerpt)
- **h06** (harness): WELCOME10 is the other active demo coupon
- **h07** (harness): Both documents describe these as the defaults ("By default, the server keeps...")
- **h10** (harness): Test card 4000 0000 0000 3220 yields REQUIRES_ACTION
- **h12** (harness): An admin-paid order produces nothing refunded, only a log entry (supported by table row 'No captured payment ... admin-paid')
- **h13** (harness): The commerce event queues such as awesome.commerce.events.notification-service carry the notification.requested events into notification-service.
- **h14** (harness): The checkout part comes from an inventory contract describing the Java-era backend; On an unknown outcome the backend releases the reservation id in the background; So the stock isn't held until the reaper runs
- **h16** (harness): Ports 14001 and 14002 must be free and the runner accepts only these as Playwright base URLs is supported; The compose file has warehouse services listening on 4003 is supported; The postgres-roles one-shots also take payment and notification DB passwords, but no payment-service, notification-service or event broker is defined is supported by the compose file excerpt; The warehouse-service is the only service the backend calls, through WAREHOUSE_URL, using service tokens is not fully stated by excerpts; No email delivery service is configured in this profile is supported only by the local profile statement; No, the check does not handle them the same way is not supported by any excerpt
- **h20** (harness): The backend enforces the limits only when SECURITY_RATE_LIMIT_ENABLED=true
- **h21** (harness): The overlay file sets this for you
- **h22** (harness): The stack now ships these versions: backend-rs 1.0.0, warehouse-service-rs 1.1.0, payment-service-rs 1.1.0, notification-service-rs 1.1.0 (listed as shipped in container releases, but 'now' is an inference)
- **h25** (harness): A missing Idempotency-Key gives 400
- **h28** (harness): Setting GRPC_HOST_PORT as an environment variable in a command such as GRPC_HOST_PORT=19091 docker compose ... up -d
- **h29** (harness): the backend does not handle GET /api/v1/notifications/emails
- **h30** (harness): Przykłady curl używają T=http://127.0.0.1:8474, więc przy zmienionym porcie trzeba zmienić T.

