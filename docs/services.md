# Testing a service locally

Start a fork with `twinfork up --https` and inspect `twinfork status base --json`. The direct listener uses a short-lived localhost certificate. No public domain or system root is modified.

## HTTPS client routing

The trusted `client` command sets HTTPS_PROXY and https_proxy for a second, temporary loopback endpoint. The proxy accepts HTTP/1.1 CONNECT on port 443 only for these application-owned TLS names.

| Test hostname | Fixture |
| --- | --- |
| stripe.twinfork.test | Stripe |
| github.twinfork.test | GitHub |
| slack.twinfork.test | Slack |
| auth0.twinfork.test | Auth0 |
| s3.twinfork.test | S3 |
| openai.twinfork.test | OpenAI |
| anthropic.twinfork.test | Anthropic |

Use the provider path directly with the selected test hostname. A leaf is issued on first use for that exact alias. The TLS ClientHello name and inner Host must match the chosen alias. The client must send X-TwinFork-Lease inside TLS. Real credentials, browser origins, transfer-encoded bodies and outside destinations are refused. The local CA bundle, temporary home and lease have the lifetime of the trusted client command. The proxy opens no upstream connection. Applications that ignore proxy environment variables should use the direct endpoint below.

```bash
twinfork client base -- sh -c 'curl -fsS --cacert "$SSL_CERT_FILE" -H "X-TwinFork-Lease: $TWINFORK_TOKEN" https://stripe.twinfork.test/v1/customers'
```

## Direct endpoint and recording

The trusted client command uses a fresh directory, a cleared environment, a temporary home, the endpoint in TWINFORK_URL, the one-run credential in TWINFORK_TOKEN and the CA in SSL_CERT_FILE and NODE_EXTRA_CA_CERTS. Use an absolute path to a trusted client program. It runs as the host user. Untrusted code belongs in `exec`, where networking is disabled.

```bash
twinfork record base
twinfork client base -- node -e '
fetch(process.env.TWINFORK_URL + "/api.stripe.com/v1/customers", {
  method: "POST",
  headers: {
    "Content-Type": "application/json",
    "X-TwinFork-Lease": process.env.TWINFORK_TOKEN,
    "Idempotency-Key": "order-42"
  },
  body: JSON.stringify({ metadata: { order: 42 } })
}).then(async response => {
  if (!response.ok) throw Error(String(response.status))
  console.log(await response.json())
})'
twinfork record base --finish
twinfork replay .twinfork/bundles/record-base.twin
twinfork down
```

The recorder compares scrubbed outputs and logical timestamps against a fresh execution before saving. Keep the scenario and fault profile stable while recording. Requests go to an explicit local endpoint. It never forwards intercepted traffic. Known contact fields, credentials and query strings are removed or masked. Use synthetic input even when recording. Free text, SQL, opaque blobs and custom fields can contain private information.

## Supported operations

| Host prefix | Example operations |
| --- | --- |
| api.stripe.com | Manage customers, create charges, confirm, capture or cancel intents, and issue partial or full refunds up to the captured amount. |
| api.github.com | Create, list and edit repository issues, post comments, create pull requests and merge open requests. |
| slack.com | Create and list channels, send, edit or delete messages and read channel history or thread replies. |
| auth0.local | Create, read and delete users. Obtain a synthetic token with sub and client_id, inspect sessions and revoke them. Discovery and JWKS expose the test public key. |
| s3.amazonaws.com | Create buckets and store JSON objects, inspect ETags and version IDs, list and delete objects, and reject deletion of a nonempty bucket. |
| api.openai.com, api.anthropic.com | PUT a text fixture at /responses/ followed by the SHA-256 hex hash of model, a colon and the last text prompt. POST to /v1/chat/completions, /v1/responses or /v1/messages. A missing seed returns 422. Read a saved reply by appending its ID to the request path. |

These are subsets of each API. The local OIDC signing seed is predictable. Never trust these tokens outside a disposable test. The image and text models do not run inference.

Use a `seed` step to join database foreign keys to service identifiers. For example, after the shop migration the following step populates one local customer per matching account.

```json
{
  "kind": "seed",
  "host": "api.stripe.com",
  "path": "/v1/customers/{id}",
  "key": "stripe_customer_id",
  "sql": "SELECT stripe_customer_id, id AS account_id FROM accounts"
}
```

A subsequent SQL seed can set `body.references` to `{"customer": "api.stripe.com/v1/customers/{id}"}`. Select the database foreign key as customer. The engine checks all selected rows against the existing provider keys before installing any row in that step. A missing reference produces a finding and prevents commit.

Use `twinfork openapi spec.yaml` or a JSON document to emit a scenario route map. Local references, nested objects, arrays, enums, numeric limits, combined schemas, typed path parameters and success examples are supported. Concrete paths take precedence over parameter templates. The engine validates the body before mutation. Response examples provide defaults, and subsequent calls see stored changes. External references, recursive schemas, vendor-specific authentication and full OpenAPI code generation are outside this interpreter.

For concurrent fixture I/O use a `schedule` step with a body array of up to 64 HTTP or logical gRPC steps. The configured seed and current tick select the processing order. Results include each original request index and its completion tick. The host OS scheduler and arbitrary application socket races remain outside replay.

Use `--webhook-port 8081` to deliver synthetic events to a test receiver at 127.0.0.1 on /webhook. The worker sends the JSON payload and an X-TwinFork-Signature header containing sha256= followed by the HMAC-SHA256 hex digest over the body. The fixture key is fixture- followed by the decimal seed. Non-2xx responses trigger retries with bounded backoff. Receivers should deduplicate by event ID. A request marked with X-TwinFork-Context set to pr, web or mcp taints the fork and revokes outgoing delivery and client leases. Reset does not clear taint.

A successful mutation queues a signed event across all seven providers. The synthetic envelope includes the source, path, method, scrubbed response and logical timestamp. Stripe, GitHub and Slack events also carry provider-style signature headers calculated with the fixture key. Repeating a successful request with the same idempotency key and equivalent scrubbed body reuses the first result without emitting another event. A conflicting body returns 409. Each host has an independent per-minute logical budget. A 429 response includes Retry-After. Use synthetic inputs because scrubbed private fields cannot distinguish two requests.
