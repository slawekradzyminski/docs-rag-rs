# Retrieval evaluation

66 in-scope and 11 out-of-scope questions.

| Category | Questions | Recall@5 | Recall@10 | MRR |
| --- | ---: | ---: | ---: | ---: |
| identifier | 16 | 0.688 | 0.875 | 0.401 |
| multi-hop | 16 | 0.333 | 0.521 | 0.427 |
| profile-version | 14 | 0.679 | 0.893 | 0.648 |
| single-fact | 20 | 0.800 | 0.900 | 0.631 |
| **all in-scope** | 66 | **0.634** | **0.801** | **0.530** |

| Group | Questions | Recall@5 | Recall@10 | MRR |
| --- | ---: | ---: | ---: | ---: |
| lang:en | 59 | 0.667 | 0.828 | 0.546 |
| lang:pl | 7 | 0.357 | 0.571 | 0.391 |
| split:holdout | 30 | 0.528 | 0.678 | 0.432 |
| split:tuning | 36 | 0.722 | 0.903 | 0.611 |

## Questions with missing documents in the top 10

- mh02 (multi-hop): What happens between placing an order and the warehouse shipping it? — missing `awesome-localstack/docs-site/docs/flows/fulfilment.md`, `awesome-localstack/docs-site/docs/flows/index.md`
- mh03 (multi-hop): How does the payment service tell the backend the result of a payment, and how does the backend trust it? — missing `awesome-localstack/docs/WEBHOOKS.md`
- mh04 (multi-hop): How do commerce emails get from an order event to the customer's inbox in the full profile? — missing `awesome-localstack/docs-site/docs/flows/emails.md`, `awesome-localstack/docs-site/docs/architecture/profiles.md`
- mh05 (multi-hop): Which service owns the stock ledger and how does the backend change stock? — missing `awesome-localstack/docs/INVENTORY_OWNERSHIP_CONTRACT.md`
- pv08 (profile-version): What does the server profile run for monitoring? — missing `awesome-localstack/docs-site/docs/operations/monitoring.md`
- h04 (single-fact): My webhook endpoint keeps failing. How does notification-service retry deliveries, and when does it stop trying altogether? — missing `awesome-localstack/docs/NOTIFICATION_SERVICE_CONTRACT.md | awesome-localstack/docs-site/docs/architecture/service-trust.md`
- h09 (single-fact): Którego numeru karty testowej użyć, żeby płatność została odrzucona z powodu braku środków? — missing `awesome-localstack/docs/PAYMENT_SERVICE_CONTRACT.md | awesome-localstack/docs/STUDENT_GUIDE.md`
- h11 (multi-hop): I pay with the test card that settles late, but the order's stock hold expires before the payment settles. What happens to the order and to the payment? — missing `awesome-localstack/docs/PAYMENT_SERVICE_CONTRACT.md`
- h12 (multi-hop): In the full profile, when an admin cancels an order that was already paid by card, how does payment-service find out, and where can I check that the refund happened? — missing `awesome-localstack/docs/EVENT_BROKER_CONTRACT.md`
- h13 (multi-hop): With the full profile running, how does a shipping email from notification-service reach a mailbox I can open, and which consumer setting decides which queue it reads? — missing `awesome-localstack/docs/NOTIFICATION_SERVICE_CONTRACT.md`, `jms-email-consumer/README.md`
- h14 (multi-hop): If the warehouse-service container dies, what does a customer get at checkout, and what do shipment and tracking calls through the gateway return? — missing `awesome-localstack/docs/STUDENT_GUIDE.md`
- h15 (multi-hop): I want a frontend build that runs without payment-service. How do I hide the card payment screens, and what would the gateway answer for payment URLs when the service isn't there? — missing `awesome-localstack/docs/PAYMENT_SERVICE_CONTRACT.md`
- h16 (multi-hop): When I run the AI Testers course compatibility check, which ports do the backends use, and are webhooks and events handled the same way as in the lightweight stack? — missing `awesome-localstack/docs/NOTIFICATION_SERVICE_CONTRACT.md | awesome-localstack/docs/WEBHOOKS.md`, `awesome-localstack/docs/EVENT_BROKER_CONTRACT.md | awesome-localstack/README.md`
- h17 (multi-hop): Jak sprawdzić, że webhook naprawdę przyszedł z naszego sklepu? Jaki nagłówek wysyła notification-service i jak robią to testy e2e? — missing `awesome-localstack-e2e-tests/README.md`
- h18 (multi-hop): Ile pamięci zużywa kontener mocka Ollamy przepisanego na Rusta w porównaniu z wersją Javową i na jakim porcie hosta profil lightweight wystawia ten mock? — missing `ollama-mock-rs/LESSONS.md`
- h24 (profile-version): Gdzie PostgreSQL trzyma dane w profilu lightweight, a gdzie w profilu full? Czy po restarcie kontenera stracę dane? — missing `awesome-localstack/docs-site/docs/architecture/profiles.md`
- h25 (identifier): Which header is mandatory when I create a card payment, and what format must its value have? — missing `awesome-localstack/docs/PAYMENT_SERVICE_CONTRACT.md`
- h29 (identifier): Which endpoint lists my own payment and shipping emails, and which service answers it? — missing `awesome-localstack/docs/NOTIFICATION_SERVICE_CONTRACT.md | awesome-localstack/docs-site/docs/flows/notifications.md`

## Out-of-scope questions (top result, for the answer evaluation)

- oos01: What is the capital of France? — `awesome-localstack/docs-site/docs/flows/currencies.md#rates@51e8ddd`
- oos02: How do I deploy the shop to a Kubernetes cluster with Helm? — `vite-react-frontend/docs/webmcp-demo.md#live-demo@v3.15.1`
- oos03: Which Python version does the backend require? — `awesome-localstack/docs/COURSE_COMPATIBILITY.md#run@51e8ddd`
- oos04: What is the stock price of Anthropic today? — `awesome-localstack/docs/EVENT_FEED.md#orderreservation-expired@51e8ddd`
- oos05: How do I configure Stripe as the payment provider? — `backend-rs/docs/contract/data-config.md#15-migration-summaries@v1.0.0`
- h31: Which test card number simulates a chargeback or dispute after the payment is captured? — `awesome-localstack/docs-site/docs/glossary.md#glossary@51e8ddd`
- h32: How do I switch the commerce event transport to Kafka instead of Artemis? — `awesome-localstack/docs-site/docs/operations/event-broker.md#running-it@51e8ddd`
- h33: Where can a customer download a PDF invoice for a paid order? — `awesome-localstack/docs/COMMERCE_FULFILMENT.md#what-students-can-test@51e8ddd`
- h34: Is there a Helm chart for deploying the training stack to Kubernetes? — `awesome-localstack/docs/CONTAINER_RELEASES.md#release-train-backend-3240--17-november-2026@51e8ddd`
- h35: How do I flush the Redis cache that product search uses? — `backend-rs/docs/contract/data-config.md#23-base-properties-applicationyml--code-defaults@v1.0.0`
- h36: Jak zapłacić za zamówienie BLIK-iem w payment-service? — `awesome-localstack/docker-compose.tracing.yml#payment-service@51e8ddd`
