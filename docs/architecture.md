# Architecture

The Rust core owns the store, sandbox, service adapters and scenario interpreter. The CLI and MCP library call this core directly. The VS Code extension and GitHub Action invoke the CLI with argument arrays and parse JSON. The C clock and RNG library is compiled by the shim crate and embedded into the Rust binary.

## Branching and transactions

1. Discovery writes project configuration to .twinfork/config.toml. A scan excludes environment files, common credential paths, Git internals, editor settings, build caches and symlinks. SQLite files use an online backup to fold committed WAL frames into a single image. A Git revision uses ls-tree and cat-file without checking out or executing project files.
2. The store hashes bytes with SHA-256. A tree maps relative names to object identifiers, size and executable bits. A snapshot references one tree and holds cache data, SQL history, queue offsets, provider records, webhook backlog, fixture observations, virtual time and faults.
3. A branch manifest references the current snapshot, fork point and named checkpoints. An unchanged branch initially shares the parent’s root object. A process file lock serializes publication. Each manifest is written to a temporary file, synced, renamed and followed by a directory sync.
4. Exec materializes an independent checkout on demand. Linux tries FICLONE. macOS tries clonefile on individual files. Unsupported filesystems use an ordinary copy. A successful command must pass the output scan and compare its original snapshot with the current pointer before publishing. A conflicting update requires retrying the command.
5. Reset moves back to a saved state. A fast-forward merge requires the parent to retain its original snapshot and both forks to be embedded. There is no three-way merge. Collection finds reachable objects through all current, original and checkpoint roots. Reports, bundles and native data have separate retention.

A file scan is not a volume-wide freeze. Pause background writers for a consistent multi-file capture. CoW here means immutable content sharing with file-level materialization. There is no live process-memory clone or mounted OverlayFS fallback. Logical size deltas do not measure resident RAM or physical storage allocation.

## Native PostgreSQL and Redis

Install PostgreSQL 15 or newer with initdb, pg_ctl, psql and pg_dump, plus redis-server and redis-cli on PATH. Run as a normal user in a disposable trusted project. Never point this adapter at production. It creates its own cluster and Redis directories below .twinfork/state/svc.

```bash
twinfork init
twinfork up --native
twinfork fork experiment --native --small
twinfork checkpoint experiment before
twinfork reset experiment --checkpoint before --json
twinfork down --native
```

The adapters bind to loopback, generate local passwords and store connection details in private files. Read the returned database name, user, port and connection_file fields from the local CLI. Never commit or publish the connection files. Each fork has a database in a shared cluster and a separate Redis process. All databases share the local administrative account. This configuration is for trusted fixtures only.

A native fork clones an idle PostgreSQL template with FILE_COPY or WAL_LOG. A named checkpoint uses pg_dump with connected readers, pg_restore to a sealed template, a bounded pause on Redis writes and a separate RDB image. Reset prepares replacement stores and publishes the new mapping. Keep external writers coordinated. Existing PostgreSQL sessions can keep using the old database. See [database and queue recovery](queues.md) for the two broker modes and reconnection requirements.

A normal embedded child does not inherit live service processes. Choose --native for both parent and child. Scenario SQL always uses the embedded SQLite runner. It does not migrate your native databases. Native snapshots and stale service directories are retained for recovery, even after a pointer is discarded. Use down --native before archiving a disposable project. For restart, use up --native followed by up NAME --native. A failure while starting services may leave a valid fork or a partially provisioned service. Inspect status and retry up for that name.

## Deterministic reproduction

A .twin file is gzip-compressed JSON with format twinfork/1. It contains scenario configuration, initial logical state, migration and query text, events, findings, faults and a fingerprint. The interpreter starts a fresh in-memory database and reconstructs prior history. It denies external attachments and selected nondeterministic functions. A matching replay compares the regenerated trace, findings and state fingerprint. The hash checks consistency, not authenticity.

Shrinking removes chunks of the input sequence and preserves the signature of the first failure. Setup and checks remain fixed. Only scenario failures can be shrunk. A comparison-only N+1 warning needs its baseline and cannot be minimized as a single replay. Up to 500 inputs and 4,000 trials are supported. A trace is limited to 4,096 events and 32 MiB of decompressed bundle data. Query results are limited to 1,000 rows. Large working sets and untrusted inputs still require external resource limits.

Linux deterministic exec uses a preload library for dynamically linked clock and RNG calls. The child gets a seeded 2 MiB file at /dev/urandom. Reopening it starts at byte zero and reading past its end returns EOF. Python receives PYTHONHASHSEED. A schedule step orders logical HTTP and gRPC events. Monotonic timeout clocks stay native.

When the directly launched executable is a native 64-bit static ELF file or carries a Go build note, TwinFork uses dynamically linked QEMU user mode inside bubblewrap. QEMU translates guest wall-clock reads, including those that would otherwise use the vDSO. A seccomp user notification listener handles direct getrandom calls in the emulator thread group. It has no process attachment interface. The outer sandbox still denies ptrace, process_vm_writev and network creation. Use a kernel supporting seccomp user notifications and install dynamic qemu-x86_64 or qemu-aarch64 on PATH under /usr/bin. TWINFORK_QEMU_DIR selects a trusted alternative installation prefix.

Launch the target binary directly. Static executables indirectly spawned by a shell, unrelated threads, native OS scheduling, hardware entropy, SIP-protected applications and arbitrary socket delivery orders have no general replay guarantee. Seeded bytes are predictable and unsuitable for secrets.

## Trust boundary

Use a disposable, trusted project. Never use sensitive workspaces, arbitrary downloaded traces, or a shared production host. There has been no independent security audit.

- Linux exec uses bubblewrap with a private user, process, IPC and UTS environment, read-only system files, disposable home and writable checkout. A seccomp filter denies socket creation and other selected calls. The implementation uses socket denial instead of depending on network namespaces. Kernel sandbox failure stops the command. macOS uses an experimental Seatbelt profile. The installed system and contents of /usr remain in the trust boundary.
- The broker issues a random child lease tied to fork identity, listener port, generation and expiry. It stores the digest and removes the record after the process exits. A reset advances the lease epoch. Exec never gains socket permission. Taint propagates to child branches, survives reset, blocks new client leases and stops outgoing webhook retries. Integrations must mark external input with X-TwinFork-Context or use the taint command.
- Known dangerous output paths, symlinks, special files and .pth files cause the staged write set to be discarded. This is a publication check. Persistence during the process lifetime, resource exhaustion, embedded source secrets and all indirect package-install paths are not comprehensively controlled.
- Headers, query strings, known sensitive JSON fields and selected key patterns are omitted or redacted in fixture capture. Free text, SQL literals, positional parameters, paths and custom fields can still contain sensitive information. Use synthetic data and review bundles before sharing. The Action can upload bundles when a check fails. Disable that option for any non-synthetic repository.
- Git, compiler tools, native service binaries and the local MCP process run as the current user. They must be trusted. No transparent TLS interception or machine trust-store modification is provided.

