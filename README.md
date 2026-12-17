<img src="assets/twinfork-logo.webp" width="148" alt="TwinFork">

# TwinFork

[![Release 0.1.0](https://img.shields.io/badge/release-0.1.0-006753)](https://github.com/uniqueopensource/TwinFork/releases/tag/v0.1.0)
[![TwinFork CI](https://github.com/uniqueopensource/TwinFork/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/uniqueopensource/TwinFork/actions/workflows/ci.yml)
[![VS Code](https://img.shields.io/badge/VS%20Code-uniqueoss.twinfork-0078d4)](https://marketplace.visualstudio.com/items?itemName=uniqueoss.twinfork)
[![Open VSX](https://img.shields.io/badge/Open%20VSX-0.1.0-6c42bd)](https://open-vsx.org/extension/uniqueoss/twinfork)
[![MCP Registry](https://img.shields.io/badge/MCP-Registry-292c34)](https://registry.modelcontextprotocol.io/v0.1/servers/io.github.uniqueopensource%2Ftwinfork/versions/0.1.0)
[![License MIT](https://img.shields.io/badge/license-MIT-006753)](LICENSE)

[Setup guide](https://uniqueoss.com/docs/twinfork) · [Copy install commands](https://uniqueoss.com/#twinforkPackages) · [Watch the checkout replay](#replay-a-checkout-in-vs-code) · [Follow the Kafka walkthrough](https://uniqueoss.com/docs/twinfork#rollback)

**Reproduce a failing checkout, isolate the change and replay the shortest failing sequence.**

TwinFork 0.1.0 runs local test environments and replays failing scenarios. Its Rust core serves a CLI, an MCP server, a VS Code extension and a Node-based GitHub Action. Use synthetic test data in a trusted development workspace. The project has no hosted service or required cloud account.

## Replay a checkout in VS Code

In the [shop example](examples/shop), a checkout tries to set an account balance to `-999`. SQLite rejects the write. TwinFork highlights line 6, then lets you step back to the payment request on line 5 and forward to the failed update.

[![Screen recording of TwinFork in VS Code showing the SQL failure, the Problems panel and the debugger stepping between lines 6 and 5](assets/Checkout.gif)](https://raw.githubusercontent.com/uniqueopensource/TwinFork/main/assets/Checkout.mp4)

[Watch the 30 second recording in full resolution](https://raw.githubusercontent.com/uniqueopensource/TwinFork/main/assets/Checkout.mp4) · [Explore the shop](examples/shop/twinfork.scenario.json) · [See the test](packages/vscode-twinfork/src/host.ts)

The recording uses VS Code for the Web with a review exported by the CLI. The desktop extension runs the CLI directly. The [host test](scripts/host.mjs) introduces the invalid balance in a temporary copy of the shop.

<details>
<summary>See the Kafka rollback, checkpoints and GitHub Action report</summary>

![TwinFork checkout, Kafka offsets and PostgreSQL reset](assets/TwinFork.gif)

[Watch the replay and GitHub Action report](assets/TwinFork.mp4) · [Read how the broker test works](docs/replay.md)

![PostgreSQL, Redis, Stripe and Kafka state at the checkpoint](assets/Checkpoint.png)

![Recorded events and the failed SQL constraint in VS Code](assets/Replay.png)

![Behavioral Diff from the local GitHub Action run](assets/Report.png)

</details>

## Install

[Download a signed archive](https://github.com/uniqueopensource/TwinFork/releases/tag/v0.1.0) for Linux or macOS on x64 or ARM64. Each archive includes the shop and its demo script. To install the CLI and sample project using [Homebrew](https://github.com/uniqueopensource/homebrewtwinfork), run the following commands.

```sh
brew tap uniqueopensource/twinfork https://github.com/uniqueopensource/homebrewtwinfork.git
brew install uniqueopensource/twinfork/twinfork
```

Install `uniqueoss.twinfork` from the [VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=uniqueoss.twinfork) or [Open VSX](https://open-vsx.org/extension/uniqueoss/twinfork). The [package selector](https://uniqueoss.com/#twinforkPackages) also covers the Node.js archive, [GitHub Action](https://github.com/marketplace/actions/twinfork-behavioral-check), container image and MCP server.

[Install from UniqueOSS](clients#install-from-uniqueoss) in Codex, ChatGPT desktop or Claude Code. See [client downloads and setup](clients) for Claude Desktop, Cursor, Antigravity and JetBrains IDEs.

For Cline, follow the [local MCP setup](llms-install.md). It registers the sample shop in a private directory and uses the signed CLI archive for your platform.

## Run the example

Extract the matching CLI archive and run the demo in the extracted directory. Linux builds require glibc 2.39 or newer and OpenSSL 3. On macOS, install Homebrew OpenSSL 3.

```bash
./twinfork --version
bash scripts/demo.sh
```

The script copies the shop example to a temporary folder and prints its path. It creates a branch, verifies the existing queries, simulates a payment API outage, shrinks a six-step failure to one request, replays it, then resets the branch. The red result in the middle is intentional. The final verification should pass. No public APIs or native databases are needed.

For a source build, use a current stable Rust toolchain, a C compiler, OpenSSL development libraries and Git. SQLite is compiled into the executable. Build before running the example.

```bash
cargo build --release --locked --workspace
bash scripts/demo.sh
export PATH="$PWD/target/release:$PATH"
```

On Windows, use a Linux workspace inside WSL2. See [platform and test notes](docs/verification.md) before using them.

## Try a change

Work in a disposable copy of the sample project. The following commands expect `twinfork` on PATH.

```bash
cp -r examples/shop /tmp/twinfork-shop
cd /tmp/twinfork-shop
twinfork init
twinfork up --offline
printf '%s\n' 'ALTER TABLE accounts RENAME COLUMN balance TO amount;' > migrations/002.sql
twinfork fork candidate --worktree --offline
twinfork diff base candidate --json
twinfork verify candidate --base base
```

The old query asks for `balance`. The new migration renamed that column. Verification points to the previous query and includes the failing input. A compatible rollout adds the new column, migrates readers and writers, backfills existing records and removes the old column only after consumers have switched.

A regular fork shares the parent's immutable data. Use `--worktree` to snapshot your current edits or `--ref` to inspect a Git commit. Changing your checkout after creating a branch does not change the branch.

## Command guide

| Command | Effect |
| --- | --- |
| `init` | Discover project markers and create a local config. Existing config is preserved. |
| `up [name]` | Create base once or start the selected environment. Default HTTP listeners use an OS-assigned loopback port. |
| `fork review --from base --ephemeral` | Share the current parent snapshot, with an independent branch pointer and listener. |
| `ls`, `status [name]` | Show checkpoints, service URLs, file counts, logical deltas and queue offsets. |
| `live-broker base kafka --port 9092 --topic orders --group billing` | Register running loopback topics and consumer groups for online checkpoints. |
| `broker review kafka`, `broker review redpanda` | Allocate a local data directory or locate its current generation. |
| `up --https`, `client base -- PROGRAM` | Start a local TLS listener and launch a trusted host client with a scoped CA and lease. |
| `record base`, `record base --finish` | Capture, validate and export a scrubbed local traffic bundle. |
| `review --json` | Export reports and matching traces to stdout for a browser workspace. |
| `checkpoint review before` | Store a named recovery point. |
| `exec review -- /bin/sh -c 'echo ok > result.txt'` | Run in a disposable checkout. Only successful, validated changes are committed. |
| `exec review --deterministic -- /bin/date +%s` | Enable the optional fixture clock and RNG shim for this process. |
| `run review [--commit]` | Execute a fixture. Persist successful logical state only with the flag. |
| `diff base review` | Compare observed behavior and source trees. Writes a report and a head replay. |
| `verify review [--base base]` | Apply migrations, run scenarios, check constraints and test previous query compatibility. |
| `inject review --fail-http api.stripe.com:502` | Save a fault profile. Run `inject review` to clear it. |
| `replay file.twin`, `shrink file.twin` | Compare a fresh run against recorded output or minimize its first reproducible failure. |
| `reset review --checkpoint before` | Restore the selected snapshot. The default is `initial`. |
| `merge review` | Fast-forward an unchanged embedded parent. Your host checkout is never overwritten. |
| `discard review`, `gc [--ephemeral]` | Remove a pointer or reclaim unreachable embedded objects. Base is protected. |
| `taint review` | Mark the branch as exposed to untrusted context. Reset preserves this flag. |
| `openapi spec.json` | Compile routes, validation rules and response examples from OpenAPI JSON or YAML. |
| `guard registry.json package-name` | Check an offline package approval and age snapshot. |
| `doctor` | Test clone and execution support and report service tools and host settings. |
| `mcp`, `mcp --http 8090` | Start JSON-RPC over stdio or authenticated loopback HTTP. |
| `down [name]`, `down --native` | Stop local listeners or also shut down this project's private database services. |

Use `--json` for machine-readable output, `--verbose` for complete pretty-printed data, `--quiet` to suppress normal output, and `-C PATH` to select a project. MCP reserves stdout for protocol messages. The CLI returns 0 on success, 1 for findings or unmatched replays and 2 for usage or engine errors. A matching replay of a known failure returns 0 and includes the original findings. Run and verification report missing coverage when no fixture or migration was found.

## TwinFork on Glama

[![TwinFork MCP server on Glama](https://glama.ai/mcp/servers/uniqueopensource/TwinFork/badges/score.svg)](https://glama.ai/mcp/servers/uniqueopensource/TwinFork)

Browse the [server listing and quality report](https://glama.ai/mcp/servers/uniqueopensource/TwinFork). To explore the tools, start the [disposable shop](https://uniqueoss.com/docs/twinfork#mcp) and ask your MCP client to inspect `base` with `inspect_twin_state`. [MCP Inspector](https://glama.ai/mcp/inspector) also supports testing a compatible server connection.

## Integrations

- [Project configuration and scenarios](docs/config.md) cover migrations, faults, local HTTP fixtures, SQL, queues and synthetic webhooks.
- [Local service guide](docs/services.md) covers per-process CA trust, recordings, webhooks, fixture seeding and logical request schedules.
- [Queue recovery](docs/queues.md) explains single-node Kafka and Redpanda, local SQS and BullMQ rollback.
- [Architecture and limits](docs/architecture.md) explain the snapshot store, native services, sandbox and replay model.
- [MCP and editor setup](docs/integrations.md) includes stdio configuration, HTTP headers, tools, inspection and CI examples.
- [Validation results](docs/verification.md) distinguish passing tests from unsupported and untested behavior.
- [Contributing](CONTRIBUTING.md) explains builds, test commands and release packaging.

## Scope of this release

Use synthetic workloads. With `live-broker`, TwinFork creates new topics and consumer groups on a running private broker. Reconnect using the mapping from `status --json` after reset. Raw volume recovery requires a stopped broker. The test proxy accepts seven reserved TLS names. Provider operations, static Linux execution requirements and remaining platform checks are described in [validation results](docs/verification.md). Review [the release checklist](docs/release.md) before shipping.

## License

[MIT](LICENSE). The bundled Action includes third-party license notices in its distribution directory.

