<img src="docs/assets/sykli.svg" alt="sykli · Checks you can verify" width="100%">

# Did this exact change pass?

**Sykli runs your project's checks and saves a receipt for the files it tested.**
When someone says “the tests passed”, you can check whether the result still
applies to the code in front of you. It works locally and in CI.

## Install

With Rust 1.85 or newer:

```sh
cargo install --locked --branch main \
  --git https://github.com/false-systems/sykli \
  sykli
```

You need Git, a POSIX shell and the tools your checks use. On Windows,
Git for Windows supplies `sh`. Review and the branch workflow below need
Linux or macOS.

## Use

In a Cargo, npm or Go repository with at least one commit and no Sykli
setup yet, start by inspecting the checks. For Cargo, have a `Cargo.lock`
first.

```sh
sykli init
sykli plan --explain
```

`init` writes the tasks and their inputs to `sykli.json`, pins the file in
`sykli.lock` and ignores local state in `.sykli/`. Read the commands before
running them. The plan explains what would run without running the tasks.

```sh
sykli run --json > .sykli/receipt.json
sykli verify .sykli/receipt.json \
  --contract sykli.json
```

## See it

<img src="docs/assets/see-it.svg" alt="Lint and test pass. The same receipt verifies against the original tree and is refused after a tracked file changes." width="100%">

Try editing a tracked file and repeating just the verify command.
**The old receipt should be refused.** A new run can still reuse a passing
task if its declaration, inputs, toolchain and upstream results match.
[Try the two-task example](docs/reference.md#a-graph-you-can-try).

## How it works

| Question | Command |
| --- | --- |
| What does each task read and depend on? | `sykli plan --graph` |
| Which tasks would an edit affect? | `sykli plan --graph --changed src/lib.rs` |
| Did the full set of checks pass? | `sykli run` |
| What does this branch need before it can land? | `sykli plan --land` |

A receipt belongs to a **tree**, not a commit ID. Two commits with identical
files can share a result. A successful `sykli run --changed src/lib.rs` is
still **partial** (exit 4), even if it selected every task. Use the full
run for proof.

## Review and push

On Linux and macOS, `sykli review` starts a fresh coding agent to review
the change. It needs an installed agent CLI. `sykli status` shows proof,
review and any required human approval by branch.

[Install Git hooks](docs/reference.md#git-hooks) if you want Git to enforce
the checks. By default, the pre-push hook requires proof and a non-blocking
review against the exact tip being replaced on the default branch. Windows
checks the receipt alone. The [landing rules](docs/reference.md#the-landing-workflow)
can require a person's approval for specific paths.

## Check open pull requests

On Linux or macOS, `sykli tend --max 0 .` lists work without running PR code.
`sykli tend .` checks and reviews up to two PRs in separate worktrees.
Use it only where you trust same-repository PRs to run locally. It contacts
GitHub and fetches from origin, but never pushes or merges.
[Record an already merged PR](docs/reference.md#check-open-pull-requests)
with `sykli tend --merged 42 .` after substituting its number.

## What it does not do

- Sykli uses declared inputs. It catches some omissions, including missing
  Cargo includes, but an undeclared file can still cause a stale cache hit.
  [Inspect input coverage](docs/reference.md#ask-before-you-run).
- A receipt is not a signature. It checks consistency, not who ran a command
  or whether someone fabricated a record. A [review](docs/reference.md#review-and-push)
  records the program and verdict; a model can still be wrong or influenced
  by the change it reads.
- No server runs in the background. [Managed build caches](docs/reference.md#inspect-and-clean-managed-build-caches)
  share a machine-wide budget across clones. Use `sykli clean` to preview
  reclaimable space without removing anything.

## How it fits

<img src="docs/assets/loop.svg" alt="Toimija shows where work stopped. Sykli checks a change. Ohjaa supplies rules. Vessa traces a commit." width="100%">

Each tool works on its own. [Try one change with all four](https://github.com/false-systems/toimija/blob/main/docs/first-loop.md) or explore
[Toimija](https://github.com/false-systems/toimija),
[Ohjaa](https://github.com/false-systems/ohjaa) and
[Vessa](https://github.com/false-systems/vessa).

## More

[Reference](docs/reference.md) · [Agent guide](docs/agents.md) · [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md) · [Changelog](CHANGELOG.md) · [MIT licence](LICENSE)

<p align="center"><sub>Part of <a href="https://false-systems.com">False Systems</a> · computing as craft</sub></p>
