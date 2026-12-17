# Shipping TwinFork 0.1.0

The source and Linux packages are suitable for local evaluation. Keep the tag unpublished until every native runner succeeds and the selected integrations are ready.

## What the workflows do

The CI workflow runs Rust compilation, formatting, Clippy, TypeScript, Vitest, an Action distribution check, protocol validation, CLI and database tests, both broker recovery suites, desktop and browser extension hosts, and a macos-latest APFS, Seatbelt and DYLD job. Separate editor jobs run desktop VS Code under Xvfb and browser VS Code under Playwright. Missing prerequisites fail the corresponding job.

A stable version tag such as `v0.1.0` starts the release workflow. Its first job calls the same CI workflow. The version in the tag must match all four crates and the JS distribution manifests. The matrix produces CLI archives and VSIX packages for x64 and arm64 Linux and macOS.

The signing job prepares a Git source archive, the npm tarball, a tap formula and a checksum file. It requests a GitHub build attestation and makes a Sigstore bundle for each file. The workflow verifies signatures before staging a draft GitHub Release. Registry jobs publish packages independently and sign both container image digests. The GitHub Release becomes public after those jobs succeed. The final job updates the tap. Publication across registries cannot be rolled back as one transaction. Inspect existing versions before rerunning a failed publication.

## Operator setup

1. Confirm the repository and tap names in the manifests. They default to `uniqueopensource/TwinFork` and `uniqueopensource/homebrew-tap`. Restrict writes to version tags and configure a protected GitHub environment named `release`.
2. Reserve the Rust package names and npm scope. Configure each registry's trusted publisher for the repository, `release.yml` and the environment. First publication can require an initial owner setup at the registry. Never store npm or Cargo credentials in this source tree.
3. Register the `uniqueoss` publisher on both editor registries. Configure the GitHub environment secrets `VSCE_PAT` and `OVSX_PAT`. Set `DOCKERHUB_USERNAME`, `DOCKERHUB_TOKEN`, the variable `DOCKERHUB_NAMESPACE`, and a narrow `HOMEBREW_TAP_TOKEN` for the formula repository.
4. Confirm the MCP Registry namespace `io.github.uniqueopensource/twinfork` matches the repository owner and the npm package's `mcpName`. The publisher uses GitHub OIDC. The Marketplace listing uses the root action.yml and requires a separate Marketplace release decision.
5. Run the CI workflow and inspect native tests and built archives. Check GitHub signing identity and published digests before promoting a build. A local artifact from a scratch workspace has no GitHub or Sigstore attestation.

## Local verification

Run the commands in [CONTRIBUTING.md](../CONTRIBUTING.md). Use `cargo package --workspace --locked` to assemble and verify the interdependent crates before publishing. Use `bash scripts/package.sh` to build the CLI archive and VSIX for the current platform. The packaging task requires Rust, OpenSSL development libraries, Node and the locked npm dependencies.

The container is for fixture, replay and MCP use. Mount a disposable project at /project with write access for the image user. It has no bundled PostgreSQL, Redis or nested kernel sandbox. Avoid privileged mode. Use the host binary for native services and kernel-isolated process execution.
