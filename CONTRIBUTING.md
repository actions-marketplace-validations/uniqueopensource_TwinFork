# Contributing to TwinFork

Use stable Rust with rustfmt and Clippy, a C compiler, OpenSSL development libraries, Node 24, Python 3.12 and Git. The bundled GitHub Action targets Node 20. Develop only with synthetic data.

## Full validation

The Linux suite requires PostgreSQL 15 or later including initdb, pg_ctl, psql, pg_dump and pg_restore on PATH, Redis tools, bubblewrap, Linux seccomp user notification, dynamically linked qemu-user, Go 1.24, curl, openssl, Xvfb and Java 21. Run as an ordinary user on a host that permits local IPC and unprivileged namespaces.

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --locked
npm ci --ignore-scripts
npm run check
npm run build
npm test
npm run test:mcp
python3 -m pip install jsonschema confluent-kafka==2.16.2
python3 tests/mcp_schema.py
python3 tests/protocol_extra.py
python3 tests/acceptance.py
python3 tests/brokers.py kafka
python3 tests/brokers.py redpanda
xvfb-run -a npm run host-test
npx --no-install playwright install --with-deps chromium
npm run host-test:web
bash scripts/demo.sh
```

Set KAFKA_HOME to an Apache Kafka 4.0.0 installation and REDPANDA_BIN to the executable from Redpanda 26.3.2. The CI install script downloads and verifies those versions. Set VSCODE_EXECUTABLE_PATH to use an existing VS Code build. The web host accepts CHROMIUM_PATH and VSCODE_WEB_COMMIT. The protocol schema test accepts a local MCP_SCHEMA_FILE with the pinned upstream digest. The extension tests also accept MCP_TASKS_SCHEMA_FILE. Use TWINFORK_BROKER_TMP to select a disposable volume with ample space for Redpanda. Missing prerequisites fail the tests. On macOS, run the Rust suite, build the CLI and run `python3 tests/macos.py` on APFS with Xcode command line tools installed.

## Change a contract

Update scripts/schemas.mjs and run `node scripts/schemas.mjs`. Commit the schema files and crates/twinfork-mcp/tools.json together. Keep the generated Action synchronized with TypeScript by running `npm run build`. Include a failing input and a successful recovery test.

## Releases

See [the release guide](docs/release.md). Keep local state, connection files, unreviewed bundles and credentials out of the repository.
