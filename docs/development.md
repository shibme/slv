# SLV Development

SLV is implemented as a single Rust workspace at the repository root.

## Layout

- `crates/slv-core` — formats, crypto, vaults, environments, profiles, keystore, session, cloud KMS.
- `crates/slv-cli` — the commands, their output, and what Tab suggests.
- `crates/slv-tui` — interactive TUI.
- `crates/slv-k8s` — Kubernetes operator, job, webhook, and certificate rotation.
- `crates/slv-sharedlib` — native C ABI `cdylib`.
- `crates/slv-app` — single `slv` binary with `SLV_MODE` dispatch. Its tests run this binary and check
  what scripts rely on: options, output, exit codes, and what happens to files.
- `charts/slv` — single Helm chart supporting `operator`, `job`, and `cronjob` modes.
- `k8s/crd` — the definition of the resource `SLV`. `scripts/package-chart.sh` puts it into the chart.
- `action/` — the GitHub Action. `action.yaml` runs `action/dist`, which `npm run all` makes from
  `action/index.js`.
- `pages/scripts` — the install scripts, which the website serves.
- `tests/fixtures` — vaults, keys and profiles of older versions, which have to stay readable.
- `tests/terminal` — uses `slv` like a person in a terminal: questions, the TUI, and Tab in all shells.
- `tests/c-library` — a C program that uses the shared library.
- `tests/k8s` — the operator and the jobs in a real cluster.
- `website/` — the website, with all documentation in `website/content/docs.md`.

Ideas that wait for somebody to build them are in [backlog.md](backlog.md).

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

In a terminal, and from C:

```bash
python3 tests/terminal/cli.py target/debug/slv
python3 tests/terminal/tui.py target/debug/slv
python3 tests/terminal/completion.py target/debug/slv   # all shells that are installed
tests/c-library/run.sh
```

The files of a release, the install scripts and the chart:

```bash
scripts/build-release.sh && scripts/test-artifacts.sh
scripts/validate-installers.sh
scripts/helm-dry-run.sh
```

To try the operator, the jobs and the chart in a real cluster, you need Docker,
kind, kubectl and Helm. The test makes a cluster of its own, never touches
another one, and deletes it at the end. CI runs it for every change and before
every release.

```bash
python3 tests/k8s/operator_e2e.py path/to/static/linux/slv
```

On macOS, build the Linux binary with `cargo zigbuild --target
aarch64-unknown-linux-musl -p slv-app`, and add `--slv target/debug/slv` for the
command that runs on your computer.

## Website

The website is a handful of TypeScript files that turn `website/content` into
plain HTML. It needs Node.js 24 or later and a few small packages: esbuild,
marked, highlight.js and the typeface.

```bash
cd website
npm install
npm start        # shows the site on http://127.0.0.1:4173 and follows your changes
npm run check && npm run build && npm test
```

- `content/docs.md` is the whole documentation. It is served as a page, as plain
  Markdown at `/docs.md`, and feeds the search. The build fails on broken links.
- `content/llms.md` is the guide for AI agents, served at `/llms.txt`.
- `data/tui.json` holds recorded screens of `slv tui` for the interactive demo.
  `data/record.py` records them again when the interface has changed.
- `src/pages` and `src/widgets.ts` make the HTML, `src/client` runs in the browser.
- `src/styles/base.css` names the colors, each with a value for light and for dark.
  A test makes sure that no part of the page is fixed to one of them.

Tests in `slv-cli` parse every command in the documentation and check that all
commands and options are documented:

```bash
cargo test -p slv-cli documentation
```

The content names the original repository and site. Builds of a fork replace them
with their own, taken from `GITHUB_REPOSITORY`, `SLV_SITE_URL` and `SLV_BASE_URL`.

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
