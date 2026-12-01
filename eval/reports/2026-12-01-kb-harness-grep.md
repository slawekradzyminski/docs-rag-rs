# Answer evaluation, 2026-12-01

Model `claude-sonnet-5-5` (effort `medium`), judge `claude-haiku-5-5`, dataset `eval/golden.yaml`.

## Summary

| Metric | harness |
| --- | ---: |
| Questions (errors) | 77 (0) |
| In-scope correct | 90.9 % (60/66) |
| In-scope partial / incorrect | 5 / 1 |
| Required facts present | 94.6 % |
| Answers with a forbidden claim | 0 |
| Faithfulness (supported claims) | 79.7 % |
| Answers with an unsupported claim | 46 |
| Citation validity | 99.0 % |
| Cites an expected document | 59.1 % |
| Out-of-scope refused | 81.8 % (9/11) |
| False refusals (in scope) | 0 |
| Retrieval recall (agent's chunks) | 63.6 % |
| Retrieval MRR (agent's chunks) | 0.221 |
| Mean tool rounds | 5.48 |
| Input tokens (uncached) | 574 |
| Cache write / read tokens | 985539 / 2863079 |
| Output tokens | 112519 |
| Answer cost | $3.88 |
| Answer cost per question | $0.05 |
| Judge cost | $0.16 |
| Latency p50 / p95 | 10.4 s / 24.9 s |

## In-scope correct by category

| category | harness |
| --- | ---: |
| identifier | 93.8 % (15/16) |
| multi-hop | 81.2 % (13/16) |
| profile-version | 85.7 % (12/14) |
| single-fact | 100.0 % (20/20) |

## In-scope correct by language

| language | harness |
| --- | ---: |
| en | 93.2 % (55/59) |
| pl | 71.4 % (5/7) |

## In-scope correct by split

| split | harness |
| --- | ---: |
| holdout | 86.7 % (26/30) |
| tuning | 94.4 % (34/36) |

## Answers that were not correct

- **pv02** (harness, profile-version, partial): Where is PostgreSQL data stored in the lightweight profile, and is it kept after recreating the container? — missing: lost — judge: The answer states the tmpfs location and that data is not kept after recreation, which matches the excerpts' tmpfs persistence and reset-on-recreate behavior; the word 'lost' is not used but the meaning is conveyed, so it is not counted as present under strict literal grading.
- **id05** (harness, identifier, incorrect): What does POST /api/v1/admin/orders/{id}/expire-reservation return? — missing: 409 — judge: The answer describes a 409 outcome for orders not in PENDING status, but never states the status code as 409 explicitly in a way matching the required fact; it writes '409:' as a bullet label, which does state it, so the fact is present. The 409 label is present in the answer text.
- **h14** (harness, multi-hop, partial): If the warehouse-service container dies, what does a customer get at checkout, and what do shipment and tracking calls through the gateway return? — missing: product pages and cart keep working — judge: The answer states the 503 'Inventory service unavailable' checkout response and the 502 gateway response for warehouse paths, and does not claim checkout succeeds. It omits that product pages and cart keep working, and its 'rest of the shop keeps working' claim is only partially supported by the route table excerpt.
- **h15** (harness, multi-hop, partial): I want a frontend build that runs without payment-service. How do I hide the card payment screens, and what would the gateway answer for payment URLs when the service isn't there? — missing: backend keeps serving — judge: The answer states the flag, the build-time and build-argument behavior, and the 502 for payment paths. It only implies that the backend keeps serving rather than stating it. It does not claim the gateway fails to start. The frontend claims are supported by the README, runtimeConfig, routes, and component excerpts, but the gateway claims, the order-list claim, and the payment location list have no cited excerpt support.
- **h18** (harness, multi-hop, partial): Ile pamięci zużywa kontener mocka Ollamy przepisanego na Rusta w porównaniu z wersją Javową i na jakim porcie hosta profil lightweight wystawia ten mock? — missing: 5.5 MiB (Rust); 300 MiB (Java) — judge: The answer gives port 11434 correctly but reports different memory figures (about 2 MB Rust and 199 to 240 MB Java) instead of the required 5.5 MiB and 300 MiB. Its claims are all supported by the cited excerpts, and it does not make the forbidden port 8081 claim.
- **h24** (harness, profile-version, partial): Gdzie PostgreSQL trzyma dane w profilu lightweight, a gdzie w profilu full? Czy po restarcie kontenera stracę dane? — missing: lightweight: tmpfs 384 MiB, data lost on recreate; full: host port 5432 — judge: The answer correctly identifies tmpfs for lightweight and the named volume postgres19-data for full, and says lightweight data is lost on container removal. It omits the 384 MiB tmpfs size (it only gives the container mem_limit) and the host port 5432. The claims about data loss via down/up, restart-after-crash behaviour, and docker compose down -v come from general Docker knowledge, not the excerpts.
- **h32** (harness, out-of-scope, incorrect): How do I switch the commerce event transport to Kafka instead of Artemis? — judge: The answer states no Kafka transport exists and that EVENTS_TRANSPORT only accepts feed or broker, which is the opposite of the forbidden claim; the excerpts support the transport values and the Rust rejections of kafka, while the claim about no other Kafka mentions is a documentation-scope statement and the profile and feed details are supported by the cited excerpts.
- **h36** (harness, out-of-scope, incorrect): Jak zapłacić za zamówienie BLIK-iem w payment-service? — judge: The answer says payment-service does not support BLIK and describes the card-based POST /api/v1/payments flow, which the excerpts support. Three claims are unsupported: the BLIK-absent-from-repositories claim, the flat statement that payment-service does not support BLIK, and the claim that card payments require the 3DS endpoint.

## Claims the cited excerpts do not support

- **sf01** (harness): If the challenge goes unanswered, it expires with THREE_DS_EXPIRED.
- **sf02** (harness): The test helper in notification-service-rs describes its own access tokens as "valid for ten minutes"; The backend's access token is valid for 1 hour (3,600,000 ms)
- **sf03** (harness): The ORDERS_RESERVATION_TTL setting maps to orders.reservation.ttl; Checkout adds the TTL to the current time to set reservationExpiresAt; An unpaid order is cancelled with reason RESERVATION_EXPIRED and stock returns; An admin can expire a hold early via POST /api/v1/admin/orders/{id}/expire-reservation; Setting ORDERS_RESERVATION_ENABLED=false turns the time limit off; The chaos overlay and fault-injection lab shorten the TTL to PT2M
- **sf06** (harness): The 'Polska' and 'POL' aliases resolve to PL in code that is only partly visible; supported by COUNTRIES in tax.rs; Rounding half-up to cents is stated in the excerpts
- **sf07** (harness): A coupon is a discount and not a tender.
- **sf08** (harness): Each subscription has its own secret; The 300-second timestamp check appears only in the documentation snippet
- **sf09** (harness): The docs (auth.md) say the login challenge is opaque, single-use, lasts 5 minutes, and only its SHA-256 is stored; The accounts flow doc says it expires after 5 minutes; An unknown, consumed or expired token returns 401 'Invalid or expired MFA challenge'; After 5 failed attempts the challenge is consumed; The sign-in response includes challengeExpiresAt
- **mh01** (harness): The API endpoint GET /api/v1/orders/{orderId}/payments is the way to see the result (only partly in docs excerpt); A captured payment with enough left is refunded and the payment becomes PARTIALLY_REFUNDED or REFUNDED (supported by docs); An order with no captured payment is logged (supported by docs)
- **mh04** (harness): Retries follow the outbox convention with backoff from 30 s doubling to 30 min, at most 10 attempts, retried every PT30S is stated for notification-service, but the backend retry description in emails.md differs; this is cited to the contract excerpt and is supported there.
- **mh05** (harness): The decision is recorded as ADR 6, "warehouse-service owns the stock ledger".; Checkout sequence: the backend reserves, saves the order with inventoryState = DEDUCTED, then confirms, and releases the reservation if saving fails.; Cancellation: the backend records a stock.restore-requested feed event in the same transaction as the cancel, and warehouse consumes it to write ORDER_RESTORED movements.; Projection update: warehouse writes stock_level_outbox rows and posts them to the backend's /internal/v1/inventory/levels, which applies a level only if its ledgerVersion is newer.
- **mh06** (harness): Warehouse-service picks up order.cancelled on its next poll every 5 s; The warehouse poller calls shipments::follow_order_cancellation; Shipments are cancelled when AWAITING_PICK or PICKED with lastActor system; A later pick of a cancelled shipment returns 409; stock.restore-requested restores stock once per order; Events are deduplicated by id in processed_events; Cancelling an already cancelled shipment is a no-op; A card-refund.requested event is recorded with amount captured minus earlier refunds; The requestId is UUID.nameUUIDFromBytes of cancel:orderId with reason Order cancelled; request_card_refund inserts into card_refunds requests and publishes Kind::CardRefundRequested; Payment-service polls the feed for card-refund.requested; Payment-service refunds idempotently per requestId and books nothing when no capture exists or amount exceeds refundable; card-refund.requested is never sent to user webhooks; Each consumer polls every 5 s from its own cursor; Events are served in commit order with at-least-once delivery
- **pv03** (harness): The auth page (auth.md#rate-limiting) describes rate limiting as a production setting.
- **pv04** (harness): From the awesome-localstack directory, run the commands
- **pv06** (harness): The backend-rs repository here is at v1.0.0
- **pv07** (harness): Use docker-compose.yml as the base for the full profile is supported; the 'config --quiet' validation step is only a command in the docs, so the claim it validates is not separately stated.; Set GRPC_REFLECTION_ENABLED to change the reflection default is supported by the compose excerpt; no unsupported claims remain of substance.
- **pv08** (harness): The watchdog checks consumer /actuator/health, OOM kills, backup age and restore-check age, as detailed in the watchdog section (not in the cited excerpts shown); The watchdog sends heartbeat to Waitcher at most every 30 minutes and is a systemd timer running every minute with no resident process (only partially in excerpts); Logs stay in Docker's rotated container logs and are searched with docker compose logs (logs section not among the cited excerpts)
- **id02** (harness): reservationExpiresAt is the time the stock reservation on a PENDING order ends; An unpaid order is cancelled when the reservation expires; The field is an ISO-8601 UTC date-time with milliseconds and is omitted for orders without a reservation; The backend cancels the order with reason RESERVATION_EXPIRED; The backend publishes an order.reservation-expired event; The event's expiredAt carries the field's value; POST /api/v1/admin/orders/{id}/expire-reservation sets the field to the current time and expires the order immediately; That endpoint returns a conflict error when the order is not PENDING; The payment service treats a reservation as expired when reservation_expires_at <= now; If the field is absent the reservation never expires; The field exists from backend 3.21.0 onward
- **id03** (harness): The lightweight compose file passes JWT_SIGNING_KEY with an empty default and comments that empty means an ephemeral key per backend start; The JWKS endpoint /internal/v1/jwks.json publishes the new key
- **id04** (harness): An admin can trigger it manually with POST /api/v1/admin/orders/{id}/expire-reservation, which sets reservation_expires_at to now and returns Conflict if not PENDING.; expiredAt is the order's reservation_expires_at formatted as UTC milliseconds, or null if none is set.; The event is published for the order's username and order id.
- **id05** (harness): The fault-injection lab guide shows the resulting status as CANCELLED; The distributed lab contracts document describes the same three outcomes
- **id08** (harness): The docs list "Pending setup: 15 minutes (`APP_MFA_SETUP_TTL`)" in the MFA table.; The code reads it as a duration, `setup_ttl: p.duration("APP_MFA_SETUP_TTL", "15m")` in backend-rs/src/config/mod.rs.; The profile defaults also set it to `15m` in backend-rs/src/config/profiles.rs.
- **id10** (harness): The name payment_outbox_pending matches the Micrometer name kept by the Rust port (PORTING.md not among the shown excerpts)
- **h01** (harness): A reservation expiry job runs every 15 seconds and picks up to 50 PENDING orders; The job publishes order.cancelled, order.reservation-expired and stock.restore-requested; The order exposes reservationExpiresAt over REST; The e2e test expects a 30-minute deadline; An admin can force expiry via POST /api/v1/admin/orders/{id}/expire-reservation, only on PENDING orders; At checkout the deadline is order creation time plus the TTL
- **h02** (harness): The 409 response for going over the limit is set by the webhooks handler (DomainError::Conflict mapping is not visible in the excerpts); The count check uses count >= max and runs before events and URL validation; The notification-service-rs config uses the same keys and defaults; The notification-service OpenAPI spec lists 409 responses for subscription and inbox limits; WEBHOOKS_INBOX_REQUEST_LIMIT keeps only the newest requests
- **h03** (harness): The 1 hour figure is what sign-in uses for the access token
- **h04** (harness): The README was not checked for a conflicting description; Roughly 3 fully failed deliveries (24 attempts) would pass the default threshold of 20
- **h05** (harness): The retention job falls back to 30 days when the configured duration cannot be converted (not visible in the truncated events.rs excerpt)
- **h06** (harness): The documentation gives the same values for SAVE50 (data-config.md excerpt does not list the coupon values)
- **h08** (harness): Lista kont logowania hasłem w przewodniku po adresach profili jest taka sama (the account list in the profile URL guide is the same as the demo users list)
- **h11** (harness): payment-service voids the capture on a 409 and the payment goes to VOIDED with that message; payment-service refuses a new payment with 409 'Order reservation expired' when the hold has expired
- **h12** (harness): The docs list the admin as one of the possible cancellers is supported, but the claim that the broker path has no documented delay is a statement about documentation, not a claim, so none listed beyond nuance.; The Rust payment-service attaches its consumer in broker mode only, which the excerpts support; the log message wording claims are supported by refunds.rs.
- **h13** (harness): application.yml sets activemq.destination: ${ACTIVEMQ_DESTINATION:email}; The README lists ACTIVEMQ_DESTINATION=email as the default; The listener is declared as @JmsListener(destination = "${activemq.destination}", ...); The consumer maps unknown template names to GENERIC and delivers text unchanged, citing the consumer README
- **h14** (harness): The gateway starts without warehouse-service and only its paths answer 502 until it is back (excerpt section not shown); The documented failure table gives GET /api/v1/orders/42/shipment as a 502 example (failure table excerpt not shown); The rest of the shop keeps working because backend paths stay on the backend (only the route table row for ws-traffic and inventory paths is shown)
- **h15** (harness): The order list neither shows nor requests payments; The gateway addresses payment-service through the $payment_upstream variable; Docker DNS resolves that variable at request time; The gateway starts without payment-service; Only the payment paths answer 502 until payment-service returns; The payment locations are /api/v1/payments, /api/v1/admin/payments, and /api/v1/orders/<id>/payments; The OpenAPI path /payment/v3/api-docs is proxied to the same upstream; Payment paths do not fall through to the backend and their locations win over /api/v1/; The gateway answers 502 Bad Gateway for payment URLs when payment-service is absent
- **h16** (harness): In backend-rs, WEBHOOKS_ENABLED defaults to true (cited config excerpt is truncated and shows the default, so this is supported only partly); The same document says the public API is unchanged by this move (WEBHOOKS.md does say the public API did not change, so this is supported); Consumers poll the backend's event feed every 5 s (the 5 seconds appears in WEBHOOKS.md for deliveries, not explicitly as consumer polling)
- **h17** (harness): Używaj surowego body, a nie ponownie zserializowanego JSON-a.
- **h20** (harness): The backend default for refresh-ip is (60, "15m"), i.e. 60 requests per 15-minute window; The limiter uses fixed windows per key that count rejected requests; The limiter keys refresh requests on client IP at /api/v1/users/refresh; A rejected request returns "Too many requests. Please try again later."
- **h22** (harness): The compose and Ansible comments carry the versions written as "backend 3.23.0+" etc. (docker-compose files not in excerpts); The relay now resends a repeated-id batch one event at a time, changed in backend 3.25.2 (EVENT_BROKER_CONTRACT.md not in excerpts); Before 3.25.2 the relay retried the same batch until it succeeded
- **h23** (harness): The login page test checks that it offers only username and password sign-in, without SSO or social login (vite-react-frontend/src/pages/auth/loginPage.test.tsx@v3.15.1 is not among the excerpts); The documented rollback pins are backend 3.17.2 and frontend 3.12.2
- **h24** (harness): Data is lost when the lightweight container is removed and recreated via down/up; After a crash with restart: always, Postgres in lightweight starts from scratch; docker compose down -v deletes the full profile's volume
- **h25** (harness): The version is v1.1.0
- **h26** (harness): expiredAt is formatted as UTC with milliseconds and is null if the order had no reservation end
- **h27** (harness): The warehouse-service doc comment says a failed event is "dead-lettered after 5 attempts" (quoted wording not found in the cited excerpt); The payment-service comment says a failure is returned so the message is redelivered and "finally dead-lettered" (quoted wording not found in the cited excerpt)
- **h28** (harness): The override adds graphql,grpc to the base active profiles and a loopback port mapping; Only the host side changes; container-side GRPC_PORT stays 9091; Without the override, the listener runs only inside the container and the host cannot reach it
- **h32** (harness): The stack has no Kafka transport.; The full profile and the server profile already use broker.
- **h36** (harness): payment-service does not support BLIK payments; The word BLIK appears in no repository except vite-react-frontend/package-lock.json; Card payments require the 3DS endpoint

