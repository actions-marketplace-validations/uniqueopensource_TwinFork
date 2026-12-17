# TwinFork clients

The [0.1.0 release](https://github.com/uniqueopensource/TwinFork/releases/tag/v0.1.0) has direct downloads. These work independently of marketplace review. Use only trusted workspaces and synthetic data.

| Client | Package | First step |
| --- | --- | --- |
| Claude Desktop | [TwinFork.mcpb](https://github.com/uniqueopensource/TwinFork/releases/download/v0.1.0/TwinFork.mcpb) | Open the [extension](Desktop) and leave the folder field empty for the sample. |
| Claude Code | [TwinForkClaude.zip](https://github.com/uniqueopensource/TwinFork/releases/download/v0.1.0/TwinForkClaude.zip) | Add [the UniqueOSS marketplace](Claude) and select TwinFork. |
| Cursor | [TwinForkCursor.zip](https://github.com/uniqueopensource/TwinFork/releases/download/v0.1.0/TwinForkCursor.zip) | Extract the [agent plugin](Cursor) into your local plugins folder. |
| Google Antigravity | [TwinForkAntigravity.zip](https://github.com/uniqueopensource/TwinFork/releases/download/v0.1.0/TwinForkAntigravity.zip) | Install the [plugin](Antigravity) from its folder. |
| ChatGPT and Codex | [TwinForkAgent.zip](https://github.com/uniqueopensource/TwinFork/releases/download/v0.1.0/TwinForkAgent.zip) | Use a [compatible local plugin loader](Agent). Public directory access is separate. |
| IntelliJ IDEA, WebStorm and PyCharm | [TwinForkJetBrains.zip](https://github.com/uniqueopensource/TwinFork/releases/download/v0.1.0/TwinForkJetBrains.zip) | Choose [Install Plugin from Disk](JetBrains) and select your installed CLI. |
| Cline | [Setup instructions](../llms-install.md) | Run the setup once to register an isolated shop. |

The four agent plugins require Docker. They share a pinned multiarchitecture image, start with networking disabled and mount no host files. The sample resets whenever the client restarts the container. Claude Desktop bundles four native binaries. JetBrains and Cline use a local executable. Native builds support Linux and macOS on x64 and ARM64.

## Verify a download

Save [ClientChecksums](https://github.com/uniqueopensource/TwinFork/releases/download/v0.1.0/ClientChecksums) and [its signature](https://github.com/uniqueopensource/TwinFork/releases/download/v0.1.0/ClientChecksums.sigstore.json) beside the downloaded package. With Cosign installed, run the following commands, substituting the name of the file you downloaded.

```sh
cosign verify-blob --bundle ClientChecksums.sigstore.json \
  --certificate-identity https://github.com/uniqueopensource/TwinFork/.github/workflows/clients.yml@refs/heads/main \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com ClientChecksums
awk '$2 == "TwinFork.mcpb"' ClientChecksums | shasum -a 256 -c -
```

[Client builds and tests](https://github.com/uniqueopensource/TwinFork/actions/workflows/clients.yml) · [Service support](../docs/services.md) · [Report a problem](https://github.com/uniqueopensource/TwinFork/issues)
