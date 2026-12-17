Reproduce a checkout failure locally, trace it to the SQL write in VS Code and step back to the payment request.

[Watch the 30 second demo](https://github.com/uniqueopensource/TwinFork#replay-a-checkout-in-vs-code) · [Setup guide](https://uniqueoss.com/twinfork) · [All install commands](https://uniqueoss.com/packages/twinfork)

### Downloads

| Computer | Command line and sample shop | VS Code extension |
| --- | --- | --- |
| macOS · Apple silicon | [Download for Mac](https://github.com/uniqueopensource/TwinFork/releases/download/v0.1.0/TwinFork-0.1.0-darwin-arm64.tar.gz) | [Apple silicon VSIX](https://github.com/uniqueopensource/TwinFork/releases/download/v0.1.0/TwinFork-0.1.0-darwin-arm64.vsix) |
| macOS · Intel | [Download for Mac](https://github.com/uniqueopensource/TwinFork/releases/download/v0.1.0/TwinFork-0.1.0-darwin-x64.tar.gz) | [Intel VSIX](https://github.com/uniqueopensource/TwinFork/releases/download/v0.1.0/TwinFork-0.1.0-darwin-x64.vsix) |
| Linux · x64 | [Download for Linux](https://github.com/uniqueopensource/TwinFork/releases/download/v0.1.0/TwinFork-0.1.0-linux-x64.tar.gz) | [x64 VSIX](https://github.com/uniqueopensource/TwinFork/releases/download/v0.1.0/TwinFork-0.1.0-linux-x64.vsix) |
| Linux · ARM64 | [Download for Linux](https://github.com/uniqueopensource/TwinFork/releases/download/v0.1.0/TwinFork-0.1.0-linux-arm64.tar.gz) | [ARM64 VSIX](https://github.com/uniqueopensource/TwinFork/releases/download/v0.1.0/TwinFork-0.1.0-linux-arm64.vsix) |

Install directly from the [VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=uniqueoss.twinfork) or [Open VSX](https://open-vsx.org/extension/uniqueoss/twinfork).

### Try the shop

Extract the command line archive and run `bash scripts/demo.sh` from the extracted folder. The script simulates a payment outage, isolates the failing request, replays it and resets the shop. The middle check fails on purpose. The final check should pass.

<details>
<summary>Installation requirements and file verification</summary>

Linux requires glibc 2.39 or newer and OpenSSL 3. On macOS, install OpenSSL 3 through Homebrew.

For a verified CLI installation, install Cosign, download [install.sh](https://github.com/uniqueopensource/TwinFork/releases/download/v0.1.0/install.sh) and run `sh install.sh`. The installer verifies the matching archive before writing to `~/.local/bin`. Each file includes a separate signature bundle in the assets below. [View checksums](https://github.com/uniqueopensource/TwinFork/releases/download/v0.1.0/SHA256SUMS).

</details>

Use synthetic data in trusted workspaces. Coordinate writers before online checkpoints and reconnect to the restored Kafka or Redpanda mapping. The proxy accepts TwinFork test names only. [Service coverage](https://github.com/uniqueopensource/TwinFork/blob/v0.1.0/docs/services.md) · [Test results and limits](https://github.com/uniqueopensource/TwinFork/blob/main/docs/verification.md)
