# Project configuration

Run `twinfork init` in the project root. TwinFork detects Compose files, environment file names, common package manifests, ORM markers, SQL migration directories and OpenAPI JSON. It reads no values from environment files during discovery. Detection never starts arbitrary project services.

## Example .twinfork/config.toml

```toml
version = 1
scenario = "twinfork.scenario.json"
migrations = ["migrations", "db/migrations"]
queries = ["queries"]
n_plus_one = 3
epoch_ms = 1700000000000
seed = 42
rate_limit = 100
timeout_secs = 60
max_file_mb = 16
openapi = ["openapi.json"]
detected = []
```

| Field | Meaning |
| --- | --- |
| version | Configuration format 1. Unknown keys are rejected. |
| scenario | Project-relative path in the fork tree. Stored outside the private .twinfork directory. |
| migrations | Directories containing UTF-8 SQLite-compatible SQL. Paths are ordered lexically. Files ending in .down.sql are skipped. |
| queries | Previous .sql files to prepare on the candidate schema. Keep one statement per file where possible. |
| n_plus_one | Flag at least this many occurrences of the same normalized query when the count increases. Range 2–1,000. |
| epoch_ms, seed | Initial Unix milliseconds and deterministic fixture seed. Use test values only. |
| rate_limit | Positive per-host request budget per 60,000 logical milliseconds. |
| timeout_secs | Maximum exec duration from 1–600 seconds. |
| max_file_mb | Maximum captured file size from 1–256 MiB. Exceeding it stops the scan. |
| openapi | OpenAPI JSON or YAML for path templates, request validation, examples and success codes. |
| detected | Informational list of project markers. |

The config belongs to the project and applies across all forks. The bundle preserves a copy of the configuration used for that run. The canonical schema describes TOML after parsing into JSON-compatible values. See `schemas/config.schema.json`.

## Scenario format

A scenario contains optional setup operations, a sequence of inputs and optional checks. The runner first applies migrations. An example with source hints follows.

```json
{
  "setup": [
    {"kind":"migration","sql":"CREATE TABLE ledger(id INTEGER PRIMARY KEY, balance INTEGER CHECK(balance >= 0)); INSERT INTO ledger VALUES(1,10);"}
  ],
  "steps": [
    {"kind":"sql","sql":"SELECT * FROM ledger WHERE id=?","params":[1],"file":"src/checkout.py","line":8},
    {"kind":"http","host":"api.stripe.com","method":"POST","path":"/v1/charges","body":{"amount":5},"key":"order-1","status":200,"parent":1},
    {"kind":"enqueue","key":"paid","body":{"id":1},"parent":2}
  ],
  "checks": [
    {"kind":"assert","sql":"SELECT * FROM ledger WHERE balance < 0"}
  ]
}
```

A source line is one-based. A parent points to an earlier zero-based event index, including setup and migration events. Use `expect` for a non-null exact JSON result. The runner compares scrubbed values. The shop example has an executable migration and an old-client query.

| kind | Inputs and behavior |
| --- | --- |
| migration | SQL batch executed by SQLite. Previously committed migrations are reconstructed from history. |
| sql | One parameterized statement. Reads return rows and query plans. Writes return a change count. |
| assert | A query returning zero rows passes. Any returned row is a counterexample unless an exact expectation is supplied. |
| http, grpc | Logical calls with host, method, path, body, optional idempotency key and expected status. gRPC uses the same JSON fixture semantics. |
| seed | Install a record at a host and path. Selected SQL results containing stripe_customer_id, s3_key or auth0_sub also seed matching records. |
| set, get | Store or read a cache value by key. |
| enqueue, dequeue | Append a JSON message or advance a per-queue consumer offset by one. |
| webhook | Deliver the oldest local pending event. Signatures are reproducible fixture HMACs derived from the public seed. |
| write | Record a logical file delta. Use exec for real file changes in a checkout. |
| clock, random | Return the current logical time or a reproducible test value. |

The runner flags SQL constraint errors, negative balances, unhandled calls and failed expectations. Tree-sitter parses Prisma, Drizzle, SQLAlchemy and TypeORM declarations to extract table and column references. The sqlparser AST separates sqlc queries. The checker prepares those references against SQLite after the candidate migrations. Read-only prior queries with captured arguments also run. Dynamic models, raw string extraction, joins built at runtime and vendor-specific SQL can require explicit fixtures.

## Faults

Supply flags to run, diff or verify for a one-run override. Use inject to persist a profile until reset or another inject. A supplied profile replaces the complete previous one.

```bash
twinfork inject candidate --inject-latency 80 --clock-skew=-3s
twinfork run candidate --fail-http api.stripe.com:503
twinfork verify candidate --db-deadlock
twinfork run candidate --drop-webhook
twinfork inject candidate
```

Latency is 0–60,000 milliseconds. It advances logical time in scenarios and delays loopback replies. Skew accepts ms, s, m, h and d. Failure status codes range from 400 to 599. Deadlock injection returns a deterministic simulated SQL failure. Replay uses the recorded profile.

## Local HTTP fixture

Start with `twinfork up`. Read `services.http` in `twinfork status base --json`. Set the application’s test API base URL explicitly. Use synthetic payloads only.

```bash
url=$(twinfork status base --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["services"]["http"])')
curl "$url/health"
curl -H 'Content-Type: application/json' -H 'Idempotency-Key: order-8' \
  -d '{"amount":125}' "$url/api.stripe.com/v1/charges"
```

The ordinary fixture listener accepts a loopback Host header without a browser Origin. Any local process can access the plain HTTP listener. Use HTTPS with a lease or choose offline mode on shared machines. The trusted client command also provides a separate short-lived CONNECT endpoint for reserved test names. Neither endpoint forwards traffic to the Internet or installs a system CA.

See [local services](services.md) for supported endpoints, HTTPS, webhooks, schedules and SQL seeding. See [queue recovery](queues.md) for SQS visibility and native broker checkpoint semantics.

## Offline package checks

Use an independently maintained JSON map such as `{"example":{"approved":true,"age_days":40}}`. Run `twinfork guard registry.json example`. Unapproved, unknown and younger-than-seven-day entries fail. The checker suggests names within one edit or adjacent transposition. It does not fetch registry metadata or transparently instrument every installer.

