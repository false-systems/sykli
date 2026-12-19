<img src="docs/assets/sykli.svg" alt="sykli: Checks declared. Proof kept." width="100%">

# sykli

**Sykli is one binary that runs your repository's checks as a declared graph
and keeps proof of what passed.** *Sykli* is Finnish for *cycle*.

It is for someone who works with coding agents such as Claude Code, Codex, pi
or opencode, and for anyone tired of re-running every check. Reach for it when
an agent says "the tests pass" and you want that tied to the exact files it
ran against. You need Git, a POSIX `sh` and, to install from source, Rust.
Only `sykli review` needs an agent CLI.

Most repositories know their checks only as a list of commands in a CI file.
Nobody can say which of them a change needs, whether last night's pass still
holds, or what exactly was tested. Sykli makes the checks a graph you declare:
each task names its command and the files it reads. It runs the graph in
order, reuses any result whose inputs have not changed, and writes a receipt
that ties every outcome to the exact tree it ran against. It works the same on
your laptop, in CI and for a coding agent.

Keep Cargo, npm, Go and your shell scripts. Sykli does not replace your tools.
It decides which of them need to run and keeps a verifiable record of what did.

## See it

<img src="docs/assets/see-it.svg" alt="sykli run passes lint and test and writes a receipt. A second sykli run reuses both results: cached. After lint.sh is edited, sykli verify refuses the receipt: tree expected 98019716… but got 3ba0f24c…" width="100%">

Two tasks, `lint` then `test`, each reading one script. The first run passes
both and writes a receipt. The second finds nothing changed and runs nothing.
Then a file is edited, and the receipt is refused. Real output, trimmed,
hashes shortened.

<details><summary>The same, as text</summary>

```console
$ sykli run
passed: lint
passed: test
receipt: .sykli/receipts/rcpt_89317086….json

$ sykli run
cached: lint
cached: test
receipt: .sykli/receipts/rcpt_379ff4b4….json

$ echo 'echo sneaky' > lint.sh
$ sykli verify .sykli/receipts/rcpt_379ff4b4….json
refused: tree expected 98019716… but got 3ba0f24c…
```

</details>

Once the code changes, the old receipt no longer verifies. The
[reference](docs/reference.md#see-it-in-30-seconds) has the whole run and the
graph, to copy and try.

## Install

From source, with Rust 1.85 or newer:

```sh
cargo install --git https://github.com/false-systems/sykli --branch main --locked sykli
```

This version is not on crates.io yet. Once it is published,
`cargo install sykli --locked` installs it; until then, use the command above.

It runs on Linux, macOS and Windows. `review`, `status`, `resume` and `clean` are on
Linux and macOS only, and so is the review the pre-push hook asks for.

Running tasks needs Git, a POSIX `sh` and your project's own toolchain. On
Windows, Git for Windows supplies `sh`.

## Use

The 60-second start, in a Cargo, npm or Go repository with at least one
commit:

```sh
sykli init             # write sykli.json: one task per check it finds, with its inputs
sykli run              # run them; prints passed or failed per task, and a receipt
sykli hook install     # git now refuses a commit that fails, and a push to the default branch without proof and a review
```

Run `sykli run` again and every task says `cached`: nothing changed, so
nothing runs. The commands in full, in the order you meet them:

```sh
sykli init             # detect the ecosystems, write sykli.json and pin it
sykli plan --graph     # show what each task requires, reads and writes
sykli plan --explain   # which tasks a change needs and what is cached; runs nothing
sykli run              # run the graph and write a receipt
sykli verify RECEIPT --contract sykli.json   # does a receipt still match this tree?
sykli hook install     # refuse a commit that fails; refuse a push to the default branch that is not proven and reviewed
```

`sykli plan --graph --changed PATH` marks affected tasks without hiding the
rest of the graph. Use `--json` for a `graph` array in the plan: each task
names its working directory and has typed `requires`, `reads`, `writes`, or
`reads_contract_input` relationships. File paths are relative to the task's
working directory except for contract inputs, which are relative to the
contract's directory. The graph shows declarations, not observed reads and
writes, and does not infer a dependency between tasks that name the same file.
It reads JSON contracts only (default: `sykli.json`), so it never runs a Rust
emitter or a task. Plain `sykli plan` still accepts Rust emitters.

From a proven commit to the default branch, on Linux and macOS:

```sh
sykli run                   # prove the commit: a receipt of its tree
sykli review                # a fresh agent reviews the change: fine, look or blocking
sykli approve "<why>"       # a person, at a terminal, where the contract's land asks for one
git push origin HEAD:main   # the pre-push hook lets a proven, reviewed commit through
sykli status                # every local branch: proven? reviewed? approved? how far from main?
sykli clean                 # preview reclaimable managed build caches; changes nothing
sykli clean --apply         # recheck locks and remove eligible caches, never worktrees
```

The pre-push hook (`sykli hook install --pre-push`) is what decides: it
refuses a push to the default branch unless the tip it replaces is an
ancestor of the commit, the commit has a passing receipt, and its tree has a
review against exactly that tip, with the reviewer's evidence, that is not
blocking; then it shares the receipt and the review with the remote, as git
notes, before the branch moves. On Windows it judges the receipt alone.

What a push needs beyond its proof is the repository's to declare, in the
contract's optional `land`. `"review": "off"` lands on proof alone once both
the pushed commit and the tip it replaces say so. `"person": ["AGENTS.md",
".github/**"]` makes a change to those paths wait for a person's
`sykli approve "<why>"` of exactly that tree, and any change to what `land`
itself means always does: a push cannot relax its own workflow. `sykli plan --land` prints the workflow, and `sykli status` shows where
each branch stands ([reference](docs/reference.md#the-landing-workflow)).

A deployment is an ordinary contract run with `sykli run deploy.json`, its
tasks marked `"reuse": false` so that they run every time.

Managed build caches (`${worktree_cache}`) share one budget across every
clone on the machine: 30 GiB by default (`SYKLI_WORKTREE_CACHE_BUDGET_BYTES`),
with the least recently run cache evicted first, in whichever clone. Once a
run finishes, its own cache is eligible too; caches still used by a running
task are protected. `sykli clean` shows what can be reclaimed without
deleting worktrees or proof.

`sykli <command> --help` documents every flag and exit code.

## How it works

| | What it is | Where it lives |
|---|---|---|
| **Contract** | The work you declare: tasks, commands, the files each one reads, and what runs after what. | `sykli.json`, pinned by `sykli.lock` |
| **Receipt** | One evaluation: commands, outcomes, output digests, and which results were reused. | `.sykli/receipts/` |
| **Verify** | A check that a receipt is consistent with the tree and contract in front of you. | `sykli verify` |

A task's cached pass is reused only when its declaration, the contents of its
declared inputs, the toolchain and everything upstream are unchanged. Receipts
bind a tree, not a commit: a pass for one commit holds for every commit with
the same tree, and for no other.

## Check open pull requests

On Linux and macOS, `sykli tend --max 0 .` lists work without running PR
code. Use `sykli tend .` to check and review up to two PRs in separate
worktrees. Only name clones whose same-repository PRs you trust to run
locally. [One pass](docs/reference.md#check-open-pull-requests) fetches
from origin and asks GitHub what is open; it never pushes or lands a PR.
To record a confirmed merge instead, use `sykli tend --merged 42 .`.
It verifies the merged result against the target's history without
reviewing or merging anything.

## How it fits

Sykli is one of four small tools for working with coding agents. Each one does
one job and works alone.

<img src="docs/assets/loop.svg" alt="A piece of work moves through five steps: start, check, review, land, deploy. toimija starts it. sykli checks and reviews it, lets it land on main only with proof and a review, and runs the deploy. ohjaa holds what agents know, and vessa counts what agents used and points each commit back to its session." width="100%">

- **toimija** starts the session and tells the agent where the work stands.
- **sykli** decides whether a change may reach main: it runs the declared checks, keeps the proof and has a second agent review the change, and its hook refuses a push to main without both. Deploys run through it too.
- **ohjaa** holds what agents are told, and writes it into each agent's own instruction file. A person decides it.
- **vessa** counts what agents used, and points each commit back to the agent sessions behind it.

[Your first loop](https://github.com/false-systems/toimija/blob/main/docs/first-loop.md) walks one small change through all four.

## What it does not do

- It does not replace your build tools or install them.
- It does not see every file a command reads. Two kinds of undeclared file
  make `run` refuse (exit 2): a tracked file in the same folder as a declared
  input (the repository root and documents aside), and, in a Cargo graph, a
  file the sources include. Any other file a command reads but the task does
  not declare (in another folder, untracked, or outside the repository) can
  give a stale cached pass.
- A receipt is a record, not a signature. It shows that the tree and contract
  match; it does not prove who ran the tasks or that they ran.
- A review is a model's judgement, recorded with which agent gave it and the
  reviewer's evidence: the canonical path of the program that ran and the
  sha256 of that file. A reviewer in a temporary directory or in the
  repository is refused, and the pre-push hook refuses a review note without
  that evidence. It is a record, not a signature: a note written with all of
  it by a process running as you still passes. The gate stops mistakes and
  shortcuts, not a determined process on your account. A review is not proof
  that the change is correct. A change can carry text that tries to steer its
  reviewer. Sykli fences the change off, counts a verdict only with a token
  the change cannot know, and records what it saw; that stops a planted
  verdict line, not a reviewer that was persuaded
  ([measured](docs/reference.md#a-change-that-addresses-its-reviewer)).
- It runs no server. Apart from the worktrees, reports and state of an
  explicit `tend` pass, it keeps a registry of clones, one small file per clone in
  `$XDG_STATE_HOME/sykli/clones/` (or `~/.local/state/sykli/clones/`), so that
  every clone's build caches share one budget. Only a run whose contract uses
  `${worktree_cache}`, and `sykli clean --apply`, write it (Linux and macOS).

## More

- [Reference](docs/reference.md): every command, the cache, durable runs, hooks, review and push, and deploying with a contract.
- [Local checks before committing and pushing](docs/reference.md#local-checks-before-committing-and-pushing): set up the hooks in an existing repository.
- [Agent guide](docs/agents.md): JSON queries, explanations and commit status for coding agents.
- [Changelog](CHANGELOG.md), [contributing](CONTRIBUTING.md) and [security policy](SECURITY.md).
- [Licence](LICENSE): MIT.

<p align="center"><sub>Part of <a href="https://false-systems.com">False Systems</a> · computing as craft</sub></p>
