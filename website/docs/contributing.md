---
sidebar_position: 10
---

# Contributing to SLV

Thank you for your interest in contributing to SLV! This guide will help you get started.

## How to Contribute

- **🐛 Report bugs** — open an issue describing the problem
- **💡 Suggest features** — share your ideas for improvements
- **📝 Improve documentation** — help make the docs better
- **💻 Write code** — fix bugs or add new features
- **🧪 Write tests** — improve test coverage
- **🔍 Review pull requests** — help review and test changes

## Getting Started

### Prerequisites

- **Rust** 1.100 or later (the pinned toolchain is in `rust-toolchain.toml`)
- **Git**
- **Node.js** 18+ and npm (for documentation contributions)
- Platform tools required by the workspace dependencies (see `Cargo.toml`)

### Development Setup

```bash
git clone https://github.com/YOUR_USERNAME/slv.git
cd slv
git remote add upstream https://github.com/__SLV_REPOSITORY__.git
```

For documentation development:

```bash
cd website
npm install
```

### Build the Project

```bash
# Check and test the workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Build the CLI
cargo build -p slv-app
./target/debug/slv version
```

## Development Workflow

1. Create a branch:
   ```bash
   git checkout -b feature/your-feature-name
   ```
2. Make your changes and add/update tests.
3. Run formatting, clippy, tests, and relevant smoke checks:
   ```bash
   cargo fmt --all -- --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   python3 tests/parity/cli_pty_smoke.py target/debug/slv
   python3 tests/parity/tui_pty_smoke.py target/debug/slv
   ```
4. Commit with a clear message, push your branch, and open a pull request.

## Project Structure

```text
.
├── crates/                 # Rust workspace crates
│   ├── slv-app/            # Binary entry point
│   ├── slv-cli/            # CLI commands and formatting
│   ├── slv-core/           # Core formats, crypto, vaults, profiles, providers
│   ├── slv-tui/            # Terminal UI
│   ├── slv-k8s/            # Kubernetes operator, job, webhook, cert rotation
│   ├── slv-sharedlib/      # Native C ABI shared library
│   ├── slv-api/            # Deferred hidden web API
│   └── slv-testkit/        # Test helpers
├── charts/                 # Helm charts
├── k8s/                    # CRD and sample manifests
├── scripts/                # Release, packaging, and validation tooling
├── tests/parity/           # Static fixtures and smoke tests
├── action/                 # GitHub Action
└── website/                # Documentation site
```

## Code Style

- Follow standard Rust formatting (`cargo fmt`) and clippy recommendations.
- Keep warning-free builds (`cargo clippy --workspace --all-targets -- -D warnings`).
- Prefer clear, focused functions and add tests for behavioral changes.
- Keep persisted formats and release asset layouts backward-compatible.

## Documentation Contributions

The documentation site is built with [Docusaurus](https://docusaurus.io/).

```bash
cd website
npm install       # first time
npm start         # development server
npm run build     # production build
```

Documentation content lives under `website/docs/`, React components under
`website/src/components/`, and styling under `website/src/css/`.

## Testing

- Add unit/integration tests in the relevant crate or `tests/parity`.
- Use isolated temporary directories and explicit `SLV_APP_DATA_DIR`/`HOME` for
  tests that touch profiles or keystores.
- Release tooling checks live under `scripts/`.

## Pull Request Process

1. Rebase onto upstream `main`.
2. Ensure formatting, clippy, tests, and relevant smoke checks pass.
3. Update documentation for user-facing changes.
4. Open a focused pull request with a clear description and testing notes.

## Reporting Bugs

Include a description, steps to reproduce, expected vs actual behavior,
environment details (OS, Rust/SLV version), and relevant logs.

## Questions?

Use GitHub Discussions or Issues, or check the documentation at
[slv.sh](https://slv.sh).

## License

By contributing to SLV, you agree that your contributions are licensed under
the MIT License.
