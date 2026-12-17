# TwinFork for Claude Desktop

Download [TwinFork.mcpb](https://github.com/uniqueopensource/TwinFork/releases/download/v0.1.0/TwinFork.mcpb) and open it in Claude Desktop. Review the extension permissions. Use Linux with glibc 2.39 or newer and OpenSSL 3, or macOS with Homebrew OpenSSL 3. The bundle contains x64 and ARM64 binaries for both platforms.

Leave the project picker empty to try the synthetic shop. Ask Claude to inspect `base`, create a branch called `cart`, and verify that branch. The sample is removed when the server exits normally. Docker, service credentials and a network connection are unnecessary for the local tools.

For a persistent test project, prepare a trusted directory with `twinfork init` and `twinfork up --offline`, then select it in the extension settings. Tool calls can modify fork state, including discarding a branch or restoring a checkpoint. Keep automatic approvals off. The launcher leaves shell command execution disabled. Disconnect before switching folders.

[Installation guide](https://uniqueoss.com/twinfork) · [Source](https://github.com/uniqueopensource/TwinFork)
