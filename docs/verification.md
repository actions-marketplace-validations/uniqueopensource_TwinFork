# TwinFork 0.1.0 verification record

These checks used synthetic fixtures on an isolated Debian host and on GitHub Actions. Consult the [workflow history](https://github.com/uniqueopensource/TwinFork/actions) for the exact commit and platform.

| Check | Evidence |
| --- | --- |
| Rust | 26 unit and integration tests passed. The workspace compiled in release mode. Clippy ran with warnings treated as errors. |
| TypeScript | Type checking and eight Vitest tests passed. The PR formatter publishes bounded numeric or boolean counterexamples and excludes raw SQL and string values. |
| CLI and live services | All 17 black-box tests passed with the optimized executable. The suite has no optional service skips. |
| Data recovery | PostgreSQL 17 FILE_COPY and WAL_LOG, Redis RDB snapshots, a BullMQ job and AWS SDK requests to the local SQS endpoint recovered together. SQLite WAL capture and logical state recovery have separate Rust tests. |
| Native brokers | Apache Kafka 4.0.0 and Redpanda 26.3.2 ran as single-node processes. Each refused a live checkpoint, committed a consumer offset, stopped, saved a checkpoint, advanced, stopped again and reopened a restored directory. Each resumed at the saved offset. |
| Online rollback | Both brokers stayed running for separate online tests. An active PostgreSQL connection remained open. The checks restored PostgreSQL, Redis, a Stripe customer, saved topic records and the committed offset into a new generation. The original topic retained a later write. A second attempt against a stopped API failed without changing the active manifest. |
| VS Code Web | The real browser extension host ran a generated failing checkout. It loaded TreeView items, applied gutter ranges, published a constraint diagnostic with the failing input, rendered 12 webview rows and stepped forward and backward through an inline DAP session. |
| VSIX installation | The desktop Code CLI installed the Linux package into an empty profile. Its bundled executable reported version 0.1.0. Both original WebP files passed byte comparisons, and the extension includes a PNG for Marketplace. |
| VS Code desktop | The initial environment rejected the IPC socket with EPERM. The launcher now checks this before activation. The full [desktop and browser tests](https://github.com/uniqueopensource/TwinFork/actions/runs/49950563266) passed on hosted Linux runners, including Xvfb for Electron. |
| Network and local trust | A Node client verified the private HTTPS certificate, presented its scoped lease and recorded traffic. Anonymous requests were rejected. The scrubbed bundle replayed. A TLS client used CONNECT with an approved .test name, rejected an outside destination and mismatched SNI, and verified redacted form replay. The webhook receiver rejected its first request, then verified the retried payload and signature. |
| Isolation | The shell tests checked hidden environment files, cleared parent variables, denied sockets, restricted output paths, a read-only home, lease scope and revocation, and repeatable clocks and bytes. Linux static C and CGO-disabled Go 1.24.4 executables repeated their clocks and random bytes using dynamic QEMU user mode and seccomp notifications. The static C probe also checked the network restriction. |
| Migration checks | Two real Git commits exercised Prisma, Drizzle, SQLAlchemy, TypeORM and sqlc after a column rename. A clean Action run passed and a breaking change blocked the run. Live GitHub comments and artifact uploads require an actual workflow run. |
| MCP | Six request and result pairs passed the pinned 2026-07-28 JSON Schema. SDK checks also covered ping and legacy initialization. Integration tests covered stdio, HTTP headers, Origin rejection, SSE, OAuth access tokens, caller-bound tasks, cancellation and form and URL input. The independent task schema validated task creation, queries, updates, cancellation and a live status notification. A separate TLS metadata server exercised pinned CIMD retrieval and rejection of a changed hash. The local authorization flow checked S256 PKCE, issuer and state on redirects, approval, denial and one-time code use. Full implementation-wide conformance remains unverified. |
| Providers | Replays, independent rate budgets and HMAC signatures were validated for all seven providers. Additional tests cover refunds, pull requests, SQL relationships across providers and nested OpenAPI YAML validation. |
| Automation | Both workflow files passed actionlint. The MCP Registry manifest validated against the published server schema. All four Rust crates packaged and compiled using Cargo's temporary local registry. |
| Reproduction | The demonstration reduced a six-input payment outage to one request, reproduced the failure and passed after reset. |

The automated listener test checks startup and health for 20 independent embedded forks. Database and broker startup are measured separately from this check.

## Outstanding release requirements

- Check the APFS, Seatbelt and DYLD job on the release commit. Native arm64, WSL, Cursor and Windsurf were not run locally.
- Coordinate external writers at application boundaries. Online mode publishes new physical names. Multi-node clusters, automatic Compose startup and distributed live transactions remain outside the tested model.
- Use direct loopback URLs or reserved TwinFork test names for synthetic traffic. The process does not intercept third-party TLS sessions. API coverage is limited to the operations in the service guide. Free-form data requires human review.
- General thread scheduling and arbitrary network I/O are not virtualized. The package guard uses a supplied offline approval snapshot. The sandbox has no independent security audit.
- Verify the operator’s external OAuth client and issuer separately. The local authority is for synthetic tests only. The local tests do not cover every feature of the MCP conformance reference server.
- The [Homebrew tap install](https://github.com/uniqueopensource/homebrewtwinfork/actions/runs/49950803310) and [container build and MCP handshake](https://github.com/uniqueopensource/TwinFork/actions/runs/49951609786) passed. Check registry availability separately from the native release and verify each signature before installation.
