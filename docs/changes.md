## TwinFork 0.1.0

Reproduce a payment outage in a local checkout. The demo starts with six inputs, isolates the request that failed, replays it and verifies the reset.

- Check application queries against migrations and see the failing input in VS Code.
- Compare two commits with `uniqueopensource/TwinFork@v0` in GitHub Actions.
- Inspect a replay with the VS Code timeline or ask a local MCP client to inspect a branch.
- Checkpoint local PostgreSQL, Redis and test service state. For a single Kafka or Redpanda broker, reconnect using the new topic and consumer group mapping after reset.

### Try the sample

Extract the archive for your OS and CPU. From its directory run `bash scripts/demo.sh`. The middle verification fails on purpose. The last verification should pass.

Each target has a separate CLI archive and VSIX. Each attached file has a Cosign bundle. For a verified CLI installation, install Cosign and run `sh install.sh` from this release. The installer checks the certificate identity and signature on the matching archive before installing to `~/.local/bin`.

Use synthetic data in trusted workspaces. Online checkpoints require coordinated writers. The proxy only accepts TwinFork test names. Static Linux workloads require a compatible dynamic QEMU user emulator. See the [service guide](https://github.com/uniqueopensource/TwinFork/blob/v0.1.0/docs/services.md) and [test notes](https://github.com/uniqueopensource/TwinFork/blob/v0.1.0/docs/verification.md).
