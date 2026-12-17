# TwinFork for Google Antigravity

Reproduce a checkout failure without connecting your application or your payment account. This plugin starts a fresh shop with synthetic data.

## Install

Use Docker Desktop or Docker Engine with Linux containers on x64 or ARM64. Start Docker and ensure the client can find the `docker` executable.

With the Antigravity CLI installed, run `agy plugin validate --strict ./clients/Antigravity` from the repository root. Install the folder using `agy plugin install ./clients/Antigravity`.

Docker pulls the pinned release from GitHub Container Registry on first use. The container runs with its network disabled and no host directories mounted. There are no API keys to enter. Files and branch history disappear when the session's container exits.

## Try it

1. Ask the client to inspect the `base` shop using `inspect_twin_state`.
2. Create a new fork named `cart` from `base` and verify its invariants.
3. Set `fail_http` to `api.stripe.com:502` on `cart` using `inject_fault`. Compare `base` and `cart`. The two payment requests should return 502.
4. Replay the failing fork and check whether the same requests fail. Clear faults by passing an empty `faults` object. Verify `cart` again.

The plugin ships the sample only. To work with your own disposable project, use the [local CLI guide](https://uniqueoss.com/twinfork). Review requested changes before approving them.

[Source and license](https://github.com/uniqueopensource/TwinFork) · [Test results and limits](https://github.com/uniqueopensource/TwinFork/blob/main/docs/verification.md)
