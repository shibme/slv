# SLV Development

SLV is implemented as a single Rust workspace at the repository root.

## Layout

- `crates/slv-core` — formats, crypto, vaults, environments, profiles, keystore, session, cloud KMS.
- `crates/slv-cli` — CLI command tree and formatting.
- `crates/slv-api` — deferred hidden `slv web` HTTP API placeholder (returns an explicit not-implemented error).
- `crates/slv-tui` — interactive TUI.
- `crates/slv-k8s` — Kubernetes operator, job, webhook, and certificate rotation.
- `crates/slv-sharedlib` — native C ABI `cdylib`.
- `crates/slv-app` — single `slv` binary with `SLV_MODE` dispatch.
- `crates/slv-testkit` — test normalization helpers.
- `xtask` — repository automation (`cargo xtask ...`).
- `charts/slv` — single Helm chart supporting `operator`, `job`, and `cronjob` modes.
- `k8s/` — CRD and sample manifests.
- `tests/parity` — static fixtures and Rust/PTY/shared-library smoke tests.
- `website/` — Docusaurus documentation site.

## Development

From the repository root:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace
./target/debug/slv version
```

Build metadata is injected at compile time through environment variables
(`SLV_VERSION`, `SLV_COMMIT_DATE`, `SLV_FULL_COMMIT`, `SLV_RELEASE_URL`);
unstamped builds default to version `777.77.77`.

Common smoke checks:

```bash
python3 tests/parity/tui_pty_smoke.py target/debug/slv
python3 tests/parity/cli_pty_smoke.py target/debug/slv
tests/parity/sharedlib_smoke.sh
```

Release and packaging checks:

```bash
scripts/local-dry-run.sh
scripts/validate-installers.sh
scripts/helm-dry-run.sh
```

The hidden experimental `slv web` REST API remains a deferred gap in
`crates/slv-api`.

## macOS builds

CI builds the macOS artifacts on Linux. `scripts/setup-macos-cross.sh` sets up
the system's clang, the LLD that ships with Rust, and a pinned Apple SDK. Linux
cannot run the result, so `scripts/verify-macho.py` checks the binaries instead:
architecture, oldest supported macOS, linked libraries, code signature, and the
shared library's exports.

To test the latest release on a real Mac runner, start the Test Action workflow
by hand:

```bash
gh workflow run test-action.yaml
```
