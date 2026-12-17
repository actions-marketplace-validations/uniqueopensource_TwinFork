# Editor, MCP and GitHub integrations

## VS Code, Cursor and Windsurf

Use a trusted folder. Install [TwinFork from the VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=uniqueoss.twinfork) or choose **Extensions → Install from VSIX** and select a [release package](https://github.com/uniqueopensource/TwinFork/releases/tag/v0.1.0) for the workspace host. Each Linux and macOS package includes its native CLI. [Follow the recorded checkout example](https://uniqueoss.com/docs/twinfork#editor). On Windows use a remote WSL2 window whose extension host runs in Linux. Alternatively, build the extension from source with `npm run vsix` and set the machine setting `twinfork.binary` to a trusted, absolute CLI path.

1. Open the shop example. Choose **TwinFork → Start base** from the command palette.
2. Edit the scenario or add a migration. Choose **Create fork → Current workspace** to include these changes.
3. In the activity bar, choose **Compare with parent** or **Verify fork**. Inspect the Problems panel, source badges and the side-by-side event viewer.
4. Open **Replay bundles** and choose **Debug replay**. Next and Step Back walk captured events. Reverse Continue moves to the first event. Continue seeks the next failure. Variables display recorded inputs, output rows, payloads and plans. A valid source hint enables a source jump.

The inspector compares events by index. A source hint is supplied by the scenario or migration location. The debugger inspects trace history. It does not rewind a live application or infer arbitrary stack frames. The extension uses the first workspace folder. Cursor and Windsurf compatibility has not been tested.

## Read-only VS Code Web review

Generate a portable view in a trusted workspace with `twinfork review --json > twinfork.review.json` after running diff and verify. Open the folder in VS Code Web with the TwinFork browser entry point enabled. Review the export for private data before copying it. Web mode reads the export, displays diagnostics and supports timeline and DAP navigation. Creating and resetting forks requires the CLI or desktop extension.

## Local MCP

Initialize a disposable project and create base first. For an MCP client that accepts an mcpServers map, replace both paths below.

```json
{
  "mcpServers": {
    "twinfork": {
      "command": "/absolute/path/to/twinfork",
      "args": ["-C", "/absolute/path/to/project", "mcp"]
    }
  }
}
```

Each UTF-8 JSON-RPC message occupies one stdin line. Only messages appear on stdout. A modern request can include the following parameters.

```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "method": "tools/call",
  "params": {
    "_meta": {
      "io.modelcontextprotocol/protocolVersion": "2026-07-28",
      "io.modelcontextprotocol/clientInfo": {"name": "local-example", "version": "1"},
      "io.modelcontextprotocol/clientCapabilities": {}
    },
    "name": "fork_stack",
    "arguments": {"name": "review", "from": "base", "ephemeral": true}
  }
}
```

| Tool | Arguments |
| --- | --- |
| fork_stack | name, optional from and ephemeral. Creates an embedded fork without an HTTP listener. |
| discard_fork | name. Native service branches require the CLI. |
| run_in_twin | name and optional argv and deterministic. Without argv it runs the fixture. Shell execution is off by default. |
| behavioral_diff | base and head |
| verify_invariants | name and optional base |
| check_schema_compat | name and base |
| rewind_and_replay | name and optional checkpoint. A supplied checkpoint resets an embedded fork. The bundle itself is self-contained. |
| inject_fault | name and faults containing latency_ms, drop_webhook, fail_http, db_deadlock or skew_ms |
| inspect_twin_state | optional name |
| shrink | name. Saves the reduced case under a new bundle identifier. |

The server exposes `server/discover`, a legacy `initialize` response, tool and resource listings, structured results and form elicitation for an absent asynchronous fork name. The response wrapper has `structuredContent.ok` and `structuredContent.data`. Tool failures include `isError`. The schema list is compiled into the server from `schemas/tools.json`.

A request that advertises `io.modelcontextprotocol/tasks` under `io.modelcontextprotocol/clientCapabilities.extensions` can receive a task for behavioral_diff, verify_invariants or shrink. Read taskId, status, createdAt and lastUpdatedAt directly from the result. Poll tasks/get after pollIntervalMs. A task in input_required supplies inputRequests. Respond with tasks/update and an inputResponses map keyed by the prompt identifier. A task in completed carries result and a task in failed carries error. Both update and cancel return a complete acknowledgment. Poll for the final state. Task cancellation cannot undo a prior side effect. Records are valid for one hour and are bound to the authenticated caller. In-flight computation does not resume after a restart.

For a missing fork, advertise `elicitation.form` and answer with `{"fork":{"action":"accept","content":{"fork":"base"}}}`. A client without the tasks extension can also use direct multi-round elicitation. Repeat the original tools/call with the same arguments, the returned requestState and the inputResponses map. The state can be used once. Subscriptions accept taskIds, resourceSubscriptions and resourcesListChanged. Each stream begins with an acknowledgment. Task and resource changes include the subscription ID.

Resources use twin://forks/{id}/state, twin://diffs/{id} and twin://bundles/{id}/trace. Resource updates and list changes can be requested with subscriptions/listen using notifications.resourceSubscriptions and notifications.resourcesListChanged. The implementation polls local state. The default server cannot run an arbitrary command. Only trusted local stdio sessions may opt into `mcp --allow-exec`. A command runs through the same kernel sandbox as the CLI.

### Streamable HTTP

Set a separate random test-only bearer value of at least 32 characters in TWINFORK_MCP_TOKEN. Use `twinfork mcp --http 8090`. It binds to 127.0.0.1 and serves POST /mcp. Include Authorization with the Bearer scheme, JSON Content-Type, an Accept header listing application/json and text/event-stream, MCP-Protocol-Version, Mcp-Method and Mcp-Name for named tools or resources. Mirror the request body metadata in these headers. An Origin, if included, must match the loopback endpoint or the exact configured --origin. HTTP command execution is disabled.

To use an existing authorization server, unset TWINFORK_MCP_TOKEN and set TWINFORK_MCP_OAUTH_CONFIG to a trusted JSON file with issuer, public_key_pem and clients. Each clients key is an approved HTTPS Client ID Metadata Document URL. The value can be an inline document containing the matching client_id, client_name and redirect_uris or an object containing a sha256 hex digest of the expected document. The latter uses curl to load the approved URL once at startup, with a 64 KiB bound, integrity checking, no redirects and an optional ca_file for loopback only. Client requests never choose a fetch target.

The resource server publishes protected-resource metadata and verifies signed RS256 access tokens, including issuer, endpoint audience, client registration, expiration, subject and twinfork scope. It does not provide a third-party login service. External issuers and clients remain responsible for their redirect and authorization policies.

### Local authorization code tests

To run an isolated authorization server, use an OAuth configuration containing `test_authority` set to true, `test_ca_file` set to a new absolute private path and the same clients map. Omit issuer and public_key_pem. Supply a fresh random TWINFORK_MCP_TEST_APPROVAL of at least 32 characters only to the server and local operator. Read the issuer URL from the protected-resource metadata and trust the generated test CA only in the test client. The local issuer provides metadata, JWKS, a consent page, a one-minute single-use authorization code and a five-minute access token. Use a public client, S256 PKCE, the exact redirect_uri, the full resource URL and scope twinfork. Verify the returned iss against the issuer saved before authorization, as well as state, on both grant and rejection. The automated round trip is in tests/protocol_extra.py. Use the external issuer configuration for real identities.

TWINFORK_MCP_REVIEW=1 on HTTP requires local approval before shrink. Advertise URL elicitation support. Open the prompt’s one-use local URL and approve the specific trace. Return action accept for the review with tasks/update or a direct follow-up. A changed bundle requires new approval. Never expose these listeners on a public interface.

Protocol references include [the July 2026 specification](https://modelcontextprotocol.io/specification/2026-07-28), [the transport bindings](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports) and [the tasks overview](https://modelcontextprotocol.io/extensions/tasks/overview).

## GitHub Action

The root action.yml runs the compiled Node 24 entry point. The distribution bundle is checked into this source package. No marketplace listing or hosted repository is required to test it locally. The example uses the v0 tag. For reproducible builds, pin your workflow to a reviewed commit.

```yaml
name: Compare fixtures
on: pull_request
permissions:
  contents: read
  pull-requests: write
jobs:
  compare:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
          persist-credentials: false
      - uses: uniqueopensource/TwinFork@v0
        with:
          fail-on-n-plus-one: 'true'
          fail-on-schema-break: 'true'
          fail-on-new-egress: 'true'
          upload-replay-bundle: 'false'
```

The caller can supply a trusted absolute `binary` input. Otherwise the Action builds the CLI with Cargo from the action directory. It resolves the base from base-ref, the pull request base SHA or HEAD~1. It compares that commit to the checked-out HEAD in an isolated no-checkout local clone. For a pull request merge ref this includes the merge result. Both commit objects must be present. Add .twinfork/config.toml to the project if fixture discovery needs custom directories.

The report separates policy warnings from blocking findings. Invariant failures and empty coverage block the check. PR comments use a stable HTML marker. With restricted write permissions the summary remains available and the Action logs a warning. On failure the default upload setting sends available replay bundles to GitHub Actions artifacts with seven-day retention. Only enable uploads on synthetic fixtures that may be shared with repository readers. Never expose privileged credentials to a pull request that can change action code.

