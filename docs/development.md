# SLV Development

SLV is implemented as a single Rust workspace at the repository root.

## Layout

- `crates/slv-core` — formats, crypto, vaults and their history in Git, environments, profiles, keystore,
  session, cloud KMS.
- `crates/slv-cli` — the commands, their output, and what Tab suggests.
- `crates/slv-tui` — interactive TUI.
- `crates/slv-web` — the web interface: the server on `127.0.0.1`, the encrypted connection, what the page can
  ask for (`src/api`), and the terminal next to it. `page/` holds the built page, see [below](#web-interface).
- `crates/slv-k8s` — Kubernetes operator, job, webhook, and certificate rotation.
- `crates/slv-sharedlib` — native C ABI `cdylib`.
- `crates/slv-app` — single `slv` binary with `SLV_MODE` dispatch. Its tests run this binary and check
  what scripts rely on: options, output, exit codes, and what happens to files.
- `charts/slv` — single Helm chart supporting `operator`, `job`, and `cronjob` modes.
- `k8s/crd` — the definition of the resource `SLV`. `scripts/package-chart.sh` puts it into the chart.
- `k8s/samples` — an example that the documentation up to version 0.25 has used. The website still has it.
- `action/` — the GitHub Action. `action.yaml` runs `action/dist`, which `npm run all` makes from
  `action/index.js`.
- `pages/scripts` — the install scripts, which the website serves.
- `tests/fixtures` — vaults, keys and profiles of older versions, which have to stay readable.
- `tests/terminal` — uses `slv` like a person in a terminal: questions, the TUI, and Tab in all shells.
- `tests/git` — uses profiles on servers that it starts itself: over SSH with every kind of key, and over HTTP
  with a token.
- `tests/macos` — does the same with `slv` for Mac, but on Linux, see [below](#macos-builds).
- `tests/windows` — does the same with `slv` for Windows, see [below](#windows-builds).
- `tests/web` — uses `slv web` like a person with a browser, and with the terminal next to it.
- `tests/c-library` — a C program that uses the shared library.
- `tests/k8s` — the operator and the jobs in a real cluster.
- `website/` — the website, with all documentation in `website/content/docs.md`, and in `website/app` the
  source of the page of the web interface.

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
(`SLV_VERSION`, `SLV_COMMIT_DATE`, `SLV_FULL_COMMIT`, `SLV_RELEASE_URL`, `SLV_REPOSITORY`, `SLV_WEBSITE`);
unstamped builds default to version `777.77.77`. The last two are for the guide in `slv web`: in the release
of a fork, its commands and links lead to the fork.

In a terminal, and from C:

```bash
python3 tests/terminal/cli.py target/debug/slv
python3 tests/terminal/tui.py target/debug/slv
python3 tests/terminal/completion.py target/debug/slv   # all shells that are installed
python3 tests/git/profile.py target/debug/slv           # needs `sshd`
tests/c-library/run.sh
```

On a Mac, the tests with passwords block the keychain for `slv`, because it is the one of whoever runs them.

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

## What a command prints

People and scripts read the same commands, so all of them follow these rules. The documentation promises them
as well, under "Results and messages", "Data for scripts" and "Exit codes".

- Only the result goes to stdout, with `say!`, `print_value` or `print_table`. What was done (`done!`), hints
  (`note!`), questions, warnings and errors go to stderr. `--quiet` hides the first two.
- An error is a `Failure`: an exit code, what is wrong, and what to do about it. `slv-core` only knows what is
  wrong, because others use it too. `failure.rs` in `slv-cli` adds the rest.
- A command that shows more than one value also has `--format json` and `yaml` (`show.rs`). Such data may get
  more fields, but none may go away or get another name. A table or a sentence can change at any time.
- Names and values can come from anybody. The macros write everything that would control the terminal in another
  way, and `print_value` does so if stdout is a terminal.
- A question takes a single key, and Enter means no. Only for an offer that most people want (`input::offer`),
  Enter means yes. If nobody can answer, a command stops and names the option that makes the question
  unnecessary.
- Sentences are short and name the thing: `Added API_KEY to shop.slv.yaml`. Errors and warnings start with a
  small letter and have no full stop, because `error:` stands in front of them.

`crates/slv-app/tests/cli.rs` checks the streams, the codes and the data, and `tests/terminal/cli.py` what a
person sees and answers in a terminal.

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
  CI opens every page of it with each build. If one looks different, that fails, and
  `data/record.py` has to record them again. The version in the recording doesn't
  matter: `pages.yaml` asks the latest release for its own, and the demo shows that.
- `data/card.py` draws `static/img/slv-social-card.jpg`, the picture that chats show
  next to a link. The logo, the colors and the typeface in it come from the website.
  Run it again when one of them changes.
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
The demo takes the version from `SLV_ABOUT`, which is the output of `slv version`.

## Web interface

`slv web` hands out a page, and everything else goes through one encrypted WebSocket between the two.

- The page is written in TypeScript without a framework, in `website/app`. It uses the colors, icons and
  pieces of the website (`website/src`), so both look the same. The guide in it is `docs.md` of the same
  commit.
- `npm run app` in `website` builds it into `crates/slv-web/page`. This folder is part of the repository, so
  that nobody needs Node.js to build SLV. **Run it after every change in `website/app`, in `docs.md`, or in
  what the page takes from `website/src`.** `npm test` compares the two and fails if you forget it.
- Everything works with the keyboard. A list is one stop for Tab (`data-area`), the arrow keys move between its
  entries (`data-item`), and a button names the key that presses it (`hotkey` in `parts.ts`). `areas.ts` and
  `keyboard.ts` do the rest, also the line at the bottom that shows the keys.
- The connection is `Noise_NNpsk0_25519_AESGCM_SHA256`. In Rust, the crate `snow` does this. The page only
  uses the cryptography of the browser (`website/app/src/noise.ts`). Both are checked with the same vector,
  `website/test/noise.json`.
- The page never gets more than it shows. Passwords are only asked in the terminal, and so is everything
  that a page alone must not decide. Whatever comes from files or from others gets into the page as text:
  only `html` makes elements, and browsers refuse everything else (Trusted Types).

The tests in the crate cover the rules, and all ways around them that we could think of. The others use the
real program with real browsers. They need
[Playwright](https://playwright.dev/python/):

```bash
python3 -m pip install playwright==1.66.1
python3 -m playwright install --with-deps chromium firefox webkit
python3 tests/web/web.py target/debug/slv                 # everything, about five minutes
python3 tests/web/web.py target/debug/slv webkit team     # one browser, one test
```

## Releases

A tag such as `v0.34.0` builds, tests and publishes everything (`release.yaml`). Started by hand, the same workflow
is a trial that publishes nothing.

The page of a release begins with `docs/releases/v0.34.0.md`, and lists all commits below it. Without this file,
there is only the list. So write it before the tag, for people who use SLV and don't know its code:

- What is new or works now, the most important thing first, with the command that somebody would type.
- What may surprise somebody after the update, and what to do then.
- Everything else belongs into the commits.

## macOS builds

CI builds the macOS artifacts on Linux. `scripts/setup-macos-cross.sh` sets up
the system's clang, the LLD that ships with Rust, and a pinned Apple SDK.
`scripts/verify-macho.py` checks the binaries: architecture, oldest supported
macOS, linked libraries, code signature, and the shared library's exports.

`tests/macos/run.sh` then uses `slv` for Mac in a terminal, also on Linux.
[Darling](https://www.darlinghq.org) can run programs for macOS there, and has a
keychain of its own. So this is the only test that saves a password in one.

Darling isn't finished, and there are only untested builds of the last few days.
So this test never stops a release, and a real Mac has the last word. To test
the latest release on one, start the Test Action workflow by hand:

```bash
gh workflow run test-action.yaml
```

## Windows builds

CI builds the Windows artifacts on Linux too. For SSH, SLV uses OpenSSL on
Windows, because what Windows has for that knows neither Ed25519 keys nor many
newer servers. On ARM, `scripts/build-openssl.sh` builds it, because the crate
that does it elsewhere doesn't know that target. To build SLV on a Windows
machine, you need Strawberry Perl for OpenSSL. The Perl of Git can't do it. If
it comes first, put the path of the other one into `OPENSSL_SRC_PERL`.

`tests/windows/terminal.py` then uses `slv.exe` in a terminal of a real Windows
machine. The tests in `tests/terminal` need functions that Windows doesn't have,
so this is mostly about what SLV does in another way there: how it reads keys
and starts programs, Tab in PowerShell, the window of Git Bash, the clipboard,
the Credential Manager, and the browser.

It saves a password in the Credential Manager of whoever runs it, so it only
runs with `CI=true`. What goes wrong is also on the page of the workflow run,
because only those who are signed in can read the log.
