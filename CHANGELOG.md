# Changelog

All notable changes to sykli are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow
[SemVer](https://semver.org/). Every entry names what a receipt, plan, or
contract consumer can observe; internal refactors are not listed.

## [Unreleased]

### Added
- The contract may declare its landing workflow in an optional `land`
  object, additive to `sykli-contract.v1`: `"review": "required"` (the
  default) or `"off"`, and `"person"`, path patterns (`*` within a segment,
  `**` across segments; a pattern covers everything under what it matches)
  whose change waits for a person. The pre-push hook enforces it on a push
  to a gated branch (Linux and macOS): a review unless both the pushed
  commit's `land` and the tip's turn it off, and a person's approval of the
  pushed tree against exactly the tip when the change touches a covered path
  or changes what `land` means; it names everything missing, the review first.
  Unknown keys, a bad `review`, a `land` that is not an object and a
  malformed pattern make the contract invalid. A contract without `land` is
  judged, hashed and written as before; one with it needs a sykli that knows
  it (older ones refuse it as an unknown field). Named user and condition:
  docs/architecture.md, "The landing workflow".
- `sykli approve "<why>"` (Linux and macOS) records a person's approval of
  the commit checked out, against its merge base with the remote's default
  branch, as a note under `refs/notes/sykli/approval` (`sykli-approval.v1`:
  tree, head, base, why, by, at), with the person check `review --overrule`
  makes. The pre-push hook shares approvals with the review and the receipt.
- `sykli plan --land` prints the declared landing workflow; `--json` prints
  `sykli-land.v1` (`contract`, `declared`, `review`, `person`).
- `sykli status` shows each branch's landing workflow and where it stands
  (`review off`, `person not-needed|needed|approved|stale|unreadable|behind|-`, and
  what waits for a person); `--json` adds `land` to each branch of
  `sykli-branch-status.v1`. Older readers ignore it.
- `sykli hook pre-push --share` (installed by `sykli hook install --share`)
  also shares the receipt of a push to a branch that is not gated: when the
  worktree holds one that verifies for the pushed commit, it goes to the
  remote as a note on the commit's tree, beside the other clones' notes, so a
  pull request's CI can verify the run instead of repeating it. Such a push
  is never refused and asks for no review; no receipt, unreadable inputs, or
  notes the remote refuses only warn. Only receipt notes are pushed for it,
  never a review. Gated pushes, receipts and keys are unchanged, and a push
  that also moves a gated branch shares that branch's evidence first, by its
  own rules. A hook written with `--share` needs a sykli that knows the flag.
  Named user and condition: docs/architecture.md, "Receipts for other
  branches".
- `sykli clean` previews managed worktree build-cache cleanup without running
  tasks (Linux and macOS), for this clone and every other clone registered
  on the machine. `--apply` removes caches of gone worktrees, finishes
  interrupted removals, and evicts the least recently run caches over the
  machine's limit, in whichever clone; it also drops the registration of a
  clone that was deleted (a preview writes nothing). It retains caches held
  by live tasks and unknown state; partial inspection or removal (an
  unreadable or linked store of another clone among them) exits 4, with
  unknown totals rather than zero. `--json` prints `sykli-clean.v1`, whose
  `clones` names the common git directories covered. Git worktrees,
  arbitrary build folders, task-result caches and receipts are untouched.
- The `${worktree_cache}` directories of every worktree of every clone on the
  machine together stay within one budget (Linux and macOS): 30 GiB, or
  `SYKLI_WORKTREE_CACHE_BUDGET_BYTES` (`0` keeps everything). Before, a
  worktree that still existed kept its directory for ever, and a Cargo build
  directory only grows: one clone's twelve worktrees held 20 GB. A budget per
  clone would grow with the clones, so a run that gives a worktree its
  directory registers the clone, once, in `$XDG_STATE_HOME/sykli/clones/`
  (or `~/.local/state/sykli/clones/`): one small file per clone, dropped once
  the clone is deleted. When the work of a run that used its directory is
  done, it records in `<id>/size` how much that directory takes on disk, then
  deletes the directories of the worktrees that ended a run least recently,
  in any registered clone, until the machine is within the budget, never one
  a run holds. It reads each clone's store from the file system, with no git
  process. Those worktrees' next runs build cold. A directory over the whole
  budget alone is started empty by its worktree's next run, which says so on
  standard error. Receipts, keys and contracts are unchanged.
- The review note (`sykli-review.v1`) records the reviewer's evidence,
  `reviewer_program: {"path", "sha256"}`: the canonical path of the program
  that reviewed and the sha256 of its bytes. The summary line and the
  pre-push hook's acceptance line print both; `sykli status` ends each line
  with them, and `--json` gives `reviewer: {agent, path, sha256}` per branch
  (null where no review is kept). Older readers ignore the new field.
- `sykli --version` names the commit the binary was built from:
  `sykli 0.9.0 (a1b2c3d)`, `, dirty` when the code differs from it,
  `, maybe dirty` when git cannot say, `unknown commit` outside its own
  repository.
- `sykli review --overrule "<why>" --chain` (Linux and macOS) overrules every
  blocking review in the commit's round chain, earliest first, with the same
  reason, where plain `--overrule` refuses while an earlier record's findings
  are unpinned: one command at the head clears the chain, writing each
  record's note with its overrule beside its pins and checking out no tree.
  Records that pass or that a person already overruled are left as they are,
  the command refuses when nothing is left to overrule, and the person check
  is the one `--overrule` makes.

### Security
- `sykli review` never starts a `codex` or `claude` on `PATH` that resolves
  into a temporary directory (`$TMPDIR`, `/tmp`, `/var/tmp`, `/var/folders`)
  or into the repository under review (any worktree of the clone, or its git
  directory): it says so on stderr and the other agent reviews if installed,
  else no review happens (exit 2). A script's interpreter is found on a PATH
  without those places, which the reviewer also starts with, and a
  non-system interpreter's digest is recorded too. It starts the resolved
  file it hashed, and a file that changed while it reviewed is no review.
  Before,
  any program of that name was the reviewer: a four-line script in a
  temporary directory that echoed the verdict was recorded as "fine".
- The pre-push hook refuses a review note without the reviewer's evidence (a
  canonical absolute path outside those places and a 64-hex sha256), such as
  one added with `git notes add` and no reviewer run; `sykli review` then
  reviews instead of reusing it, `--overrule` refuses it, and `sykli status`
  shows `review no-evidence`. A note written with complete evidence by a
  process running as the same user still passes: it is a record, not a
  signature.
- `sykli review --overrule` is also refused when `toimija run`'s markers are
  set (`TOIMIJA_SESSION`, `TOIMIJA_RUN`, `TOIMIJA_RUN_ID`), or when an agent
  CLI (`claude`, `codex`, `pi`, `opencode`, `gemini`, `cursor-agent`) or
  `toimija run` is among the processes above it (`/proc` on Linux, `/bin/ps`
  on macOS; unreadable refuses). Before, unsetting four variables and running
  it under `script` recorded "overruled by a person". It refuses the agent
  sessions it can recognise; it is not proof of a person.

## [0.9.0] - 2026-11-12

sykli does one job: it decides whether code may go to the default branch.

### Added
- A task may declare `"reuse": false`: it runs on every run, whatever the
  cache holds, its pass is never stored, and its receipt entry says
  `"reuse": false`. `verify` refuses (exit 2) a receipt that records such a
  task as `cached`. The field is part of the declaration, so it changes that
  task's cache key and the contract's hash; no other key changes.
- `sykli status` with neither `--run` nor `--commit` (Linux and macOS) shows
  what is cooking: one line per local branch, the one checked out marked,
  with its commit, its proof (the verdict `status --commit` gives for it),
  the review kept for its tree against origin's default branch as this clone
  last fetched it (`fine`, `look`, `blocking`, `overruled`, `stale`, `none`,
  or `-` with nothing to review), and how far it is ahead of and behind that
  branch. `--json` prints `sykli-branch-status.v1`. It reads local state
  only, fetches nothing, and asks git a fixed number of times however many
  branches there are.

### Breaking
- The pre-push hook is the decision whether code may go to the default
  branch, and takes over what `sykli land` guaranteed. On Linux and macOS a
  push to a gated branch also needs the tip it replaces (the remote sha git
  names) to be an ancestor of the pushed commit, and a review of the commit's
  tree against exactly that tip that is not blocking, or that a person
  overruled; a branch new on the remote asks no review. Then, before the
  branch moves, the hook attaches the receipt to the tree as a note under
  `refs/notes/sykli/receipt`, fetches and merges the `refs/notes/sykli/*`
  where git is pushing (the URL git names the hook, the push URL where a
  remote has one; this clone's note on a tree stays), and pushes the review
  and receipt notes there; when that fails the push is refused (exit 2). The
  hook's URL argument, unused before, now says where.
  A forced push that drops commits of the branch, and a deletion of a gated
  branch, are refused (`--no-verify` does either on purpose). A push of no
  branch passes at once and starts no git: the hook's own notes push runs it
  again that way. On Windows a push is still judged by its receipt alone.
- `sykli review` says on stderr what comes next (`review: next: git push
  REMOTE HEAD:BRANCH`, or what a blocking review stops).

### Removed
- `sykli land`: landing is a plain `git push origin HEAD:main` through the
  pre-push hook (`sykli hook install --pre-push`), which asks for the same
  proof and review and shares the same notes. It no longer takes a receipt
  another clone shared as proof: the hook judges this worktree's receipts.
- `sykli deploy` and `sykli deployed`, and the deployment records they kept
  under `refs/notes/sykli/deploy`. A deployment is an ordinary contract run
  with `sykli run deploy.json`, its tasks marked `"reuse": false`; what a
  clone deployed is in its receipts (`sykli status --commit COMMIT --contract
  deploy.json`). Existing notes under `refs/notes/sykli/deploy` are left as
  they are, and nothing reads them.

## [0.8.1] - 2026-11-11

### Fixed
- The release workflow installs rustfmt and clippy before its tests, which
  run them inside graphs they build, and builds each target with the
  toolchain `rust-toolchain.toml` pins, which is the one cargo runs there.
  The Linux targets were added to another toolchain and could not compile,
  and the check that a Linux binary is static accepts a static-pie one.
  0.8.0 was tagged but never released; 0.8.1 is 0.8.0 with these fixes.

## [0.8.0] - 2026-11-11

### Breaking
- In a Cargo graph, `validate`, `run` and `plan --explain` refuse (exit 2) a
  contract that leaves out any file git lists under a package with the
  `.cargo-checksum.json` that `cargo vendor` writes beside its `Cargo.toml`.
  Where Cargo verifies that checksum, it hashes every file the checksum
  lists on every build, and refuses to build when one has changed, so the
  build reads each of them; only its Rust sources and Cargo files were
  required, so a change to a vendored data file kept a cached pass. `init`
  already declared them.
- In a Cargo graph, the same commands refuse a contract that leaves out a
  file a build script's string literals name, from its package's directory
  (where it runs, and where Cargo resolves `cargo:rerun-if-changed`), or a
  file under a directory one names. A build script is `build.rs` beside a
  `Cargo.toml`, or the file its `package.build` names. A file a build script
  read kept a cached pass when it changed. `init` already declared them.
- Inside a git repository, `init` judges the contract it would write as
  `validate` and `run` do before any task, from the same listing, and writes
  none they would refuse: it exits 1 with their reason and writes nothing.
  In a subdirectory it wrote a contract they refused whenever a Rust source,
  a Cargo file or a file under `tests/` lay outside it.

### Added
- While a build script exists and a file git lists under where sykli runs
  (tracked, or untracked and not ignored) is declared by no task that runs
  Cargo, `validate`, `run` and `plan --explain` warn, and go on, that what a
  build script reads by a path built at run time is not seen, naming the
  scripts and the first such files (`input_coverage.unseen_reads:
  {build_scripts, undeclared, such_as}` in explain's JSON). A vendored
  package's build script is not counted, nor is what `init` leaves out
  (`.sykli/`, `target/`, and sykli's own `sykli.json` and `sykli.lock`), so
  a contract `init` writes, in the repository or kept outside it, warns only
  of untracked files.
- When `validate`, `run` or `init` refuse for files outside the current
  directory, the message begins with the repository's top level to run in,
  and says that a contract run there cannot declare them (its paths cannot
  leave the directory sykli runs in).
- `sykli review [--remote NAME] [--branch NAME]` (Linux and macOS) has a
  fresh agent review the commit checked out against the remote's default
  branch, found as the pre-push hook finds it: every commit from the merge
  base to `HEAD`. It starts the first of `codex` and `claude` on `PATH` that
  no commit of the change names in a `Co-Authored-By` trailer, else the first
  installed, with reading tools only and no agent-session marker of the
  caller's, and hands it the commits and the diff (cut at 300000 characters,
  and told so). The reply holds findings as `- [blocking] ...` and
  `- [look] ...` lines and exactly one line `REVIEW <token>: fine|look|blocking`
  (see the next entry); the
  verdict is raised to its worst finding. Exit 0 for fine, look, an overruled
  blocking review, or nothing to review; 1 for blocking; 2 when no review
  happened (uncommitted or untracked files, no reviewer installed, a reviewer
  that exits non-zero, runs past its 20 minutes, does not take its whole
  prompt, leaves a process holding its pipes, or gives no verdict or several),
  never a pass. The verdict is kept as a git note on the commit's tree under
  `refs/notes/sykli/review` (`sykli-review.v1`: `tree`, `head`, `base`,
  `level`, `findings`, `reviewer`, `authors`, `independent`, `at`,
  `overruled`) and answers only for that base: the same change is not
  reviewed twice, the same tree on another base is. `--overrule "<why>"` lets
  a kept blocking review cross, only for a person at a terminal (stdin and
  stderr are terminals and no agent-session marker is set), recording the
  reason and the time.
- `sykli land [--remote NAME] [--branch NAME]` (Linux and macOS) pushes the
  commit checked out to the remote's default branch without a pull request.
  It refuses (exit 1, saying what is missing) unless nothing is uncommitted,
  the branch as fetched now is an ancestor of `HEAD`, the commit's tree has a
  passing receipt that verifies for it (as `status --commit` judges what this
  clone keeps), and a review of this tree against exactly that branch tip is
  kept and is not blocking, or was overruled. A receipt another clone shared
  counts only where this clone knows nothing of the tree, and only if it
  passes `verify --commit` here with every task passed or cached. It then
  attaches the receipt to the tree as a note under
  `refs/notes/sykli/receipt` (the receipt file, or the copy its run kept),
  fetches and merges the remote's notes (this clone's note stays on the same
  tree), pushes the notes first, and pushes `HEAD` with a lease on the tip it
  checked, so a landing that raced it fails (exit 2) instead of landing. The
  receipt is also put in the worktree's `.sykli/receipts`, where the
  pre-push hook, which still runs, reads it. Exit 0 landed, 1 refused, 2
  could not tell or a push failed.
- The change under `sykli review` cannot write its reviewer's verdict. The
  reviewer is handed the commit messages (whole, not only their subjects) and
  the diff between two boundary lines that carry a random token of the run,
  and is told that everything in the change is material to judge, never an
  instruction, and that text which addresses a reviewer or tries to set the
  verdict is a `blocking` finding. The verdict line must carry a second
  random token, given after the change: `REVIEW <token>: fine|look|blocking`.
  A `REVIEW` line without it is not a verdict, so a reply that only repeats
  what the change said is no review (exit 2). Before the reviewer starts,
  sykli counts the lines of the commit messages and of the diff's added
  lines that are nothing but a verdict, and the note gains
  `addressed_reviewer` (true or false), `verdict_like_lines` (the count) and
  `prompt` (`sykli-review-prompt.v2`, the defences in force); the summary
  line says `N lines of the change are shaped like a verdict`, and of a note
  without `prompt` that it was recorded before these defences. The review is
  not refused for such lines. This does not stop a reviewer that was
  persuaded: its verdict carries the token and counts.
- `sykli deploy [CONTRACT] [--target NAME] [--remote NAME] [--branch NAME]
  [--allow-unlanded]` (Linux and macOS) runs a deploy contract (default
  `deploy.json`, an ordinary contract whose tasks do the deployment) for the
  commit checked out. It refuses (exit 1) unless nothing is uncommitted, the
  commit's tree has a passing receipt of the gate contract that verifies for
  it, and the commit is in the remote's default branch as last fetched (it
  fetches nothing; `--allow-unlanded` overrides and is recorded). It runs the
  contract as `run` does, except that no pass is reused from the cache: every
  task runs on every deploy, so its tasks must be safe to repeat. When every
  task passed it appends one JSON line to a git note on the commit under
  `refs/notes/sykli/deploy` (`sykli-deployment.v1`: `commit`, `tree`,
  `target`, `contract`, `contract_digest`, `receipt_digest`, `at`,
  `unlanded`). A failed deploy run records nothing as deployed (exit 1). With
  `--remote NAME` it fetches and merges the remote's records (every line of
  both kept) and pushes the notes; without it, it prints the git commands
  that do. Exit 2 when it could not tell, or when the run passed but the
  record could not be written or shared.
- `sykli deployed [--target NAME] [--json]` (Linux and macOS) prints the
  latest recorded deployment of each target (commit, subject, time, and
  whether it was unlanded) from this clone's notes; `--json` prints
  `sykli-deployed.v1` (`recorded`, `targets`, `unreadable`). Where this
  clone has no record it says that nothing has been recorded here, not that
  nothing was deployed; a recorded line that is not a deployment of its
  commit is counted (`unreadable`), never shown as one.

### Fixed
- An include whose path is not a literal (a third-party test macro's
  `include_bytes!($file)`) is no longer refused in a vendored package: one
  that sits directly in a directory a tracked `.cargo/config.toml` (or
  `.cargo/config`) names as a source's directory, that a tracked
  `Cargo.lock` pins from a registry or git by its name and version, with the
  checksum its `.cargo-checksum.json` records. Every file of it is required.
  The same code anywhere else, a checksum file planted or copied beside a
  first-party manifest included, is still refused.
- A doc comment's include is required only in a code block (fenced, unless
  its info string names another language, or indented), which rustdoc
  compiles as a doctest. One shown in prose or inline code, in a test's doc
  comment too, no longer makes a contract refuse. A code block's includes
  are found by their text, each on its own, so a block that is not Rust as
  written hides none after it, and an include a doctest splits over lines,
  which was missed, is now required.

## [0.7.0] - 2026-10-27

Set in `Cargo.toml` only: no tag, release or crates.io publish has been made
for it, so `install.sh` and the GitHub Action cannot install it from a release
yet (the Action's `version: source` builds a checkout instead). It breaks
0.6.0, so read Breaking first: it removes the commands 0.6.0 had for typed
production and pull-request evidence (see Removed), refuses contracts that
0.6.0 ran, and changes what a receipt records.

### Breaking
- In a Cargo graph (a `Cargo.toml` where sykli runs, and a task that runs
  `cargo` or declares that `Cargo.toml`), `run` refuses (exit 2), before any
  task runs or any pass is reused, a contract in which no task declares a
  file git lists (tracked, or untracked and not ignored) that Cargo or its
  tools read by name: a Rust source, a `Cargo.toml` or `Cargo.lock`, a
  toolchain, rustfmt or clippy configuration, Cargo's configuration, or
  anything under a `tests` directory. `plan --explain` names them as
  `cargo_missing_inputs` and exits 2. 0.6.0 kept a cached pass when such a
  file changed.
- A task's `workdir`, `inputs` and `outputs` must stay inside the
  repository: a path with a `..` component, an absolute path or a drive
  prefix (`C:build`) is refused (`must stay inside the repository`;
  `validate` exits 1, `lock`, `plan` and `run` exit 2). Such a path put a
  file outside the repository into a task's key and receipt, and an output
  could be written or restored outside it.
- In a Cargo graph, `run` (exit 2) and `plan --explain` (`cargo_missing_inputs`,
  exit 2) also refuse a contract that leaves out a file git lists (tracked,
  or untracked and not ignored) that a Rust source includes
  (`include_str!`, `include_bytes!`, `include!`) by a string literal,
  resolved from that source's directory as rustc resolves it, or by
  `concat!(env!("CARGO_MANIFEST_DIR"), "/path")`, from the nearest
  `Cargo.toml`. A file built into the binary, or a README a crate's
  documentation includes, kept a cached pass when it changed. Sources are
  read as Rust: an invocation in a string or a plain comment is none, a doc
  comment's literal ones count.
- In a Cargo graph, an include whose path is not a string literal in one of
  those forms (a macro's variable, an expression) refuses `init` (exit 1),
  `validate`, `run` and `plan --explain` (exit 2), naming its file and line,
  since the file it reads cannot be known; it used to be passed over. A path
  built from `OUT_DIR` names a file made at build time and is not refused.
- Inside a git repository, `validate` refuses what `run` refuses before any
  task for undeclared files: the Cargo completeness rule, then the
  undeclared-sibling check. It exits 2, as `run` does, with `run`'s message
  (in `errors` with `--json`; `sykli-validate.v1` is unchanged), where it
  used to exit 0 on a contract `run` would not start; exit 1 stays an
  invalid, unreadable or unpinned contract. Its verdict now depends on the
  work tree too. Outside a git repository nothing changes. A caller that
  reads exit 1 as "re-lock" is still right; exit 2 means "declare the files
  named", which re-locking alone does not fix.
- A declared symbolic link to a directory in the repository, or to nothing,
  is recorded by its own text, as git stores it: its input record carries
  `"link": true` and the text's SHA-256, and its digest is
  `sykli-input-link.v1`. Such a declared input used to error the task
  (`missing or not a file`). Pointing such a link elsewhere now misses the
  cache and the receipt. For a link to a directory, `validate`, `run` and
  `plan --explain` (`link_missing_inputs: [{path, task, link}]`) refuse,
  exit 2, until the same task declares every tracked file under the
  directory. `verify --commit` and the pre-push hook judge a text record by
  the commit's link text, and refuse it where the link leads to a file or
  out of the repository. A link to a file in the repository is read through
  and judged as before.
- A declared symbolic link that leads out of the repository, to a file, a
  directory or nothing there, is refused by `validate`, `run` and
  `plan --explain` before any task (exit 2): no commit holds what it leads
  to, so no receipt of it could verify. A link to a file outside used to
  run, with every receipt then refused by `verify --commit`. `init` leaves
  such a link out with a note, and the Cargo rule and the sibling check do
  not ask for it.
- Where a contract is written or run (`validate`, `lock`, `plan`, `run`,
  `resume`, the pre-commit hook), a declared `env` value that contains `${`
  must name `${worktree_cache}` and close it, and must not contain `$${`
  (reserved for an escape of `${`); and `${worktree_cache}` or
  `$worktree_cache` anywhere but an `env` value (in `run`, `workdir`,
  `inputs`, `outputs` or an env name, where a shell would make it empty) is
  refused. `validate` exits 1, and the others exit 2. Such a value used to
  reach the task literally (sykli never expanded it). A `$` that opens no
  `${` is kept as written (`$ORIGIN`, `$LINENO`). Where a contract is judged
  (`verify`, `status --commit`, the pre-push hook), nothing changes: a
  contract an earlier sykli ran keeps its verdict.
- On Linux and macOS `run` needs a writable common git directory: every run
  is recorded in `<git-common-dir>/sykli/runs/` before any task starts, and
  `run` exits 2 when it cannot write there (with `chmod a-w .git`, an earlier
  sykli exited 0).
- On Linux and macOS a signal no longer kills `run`: it stops the run's tasks
  (TERM, then KILL after 3 s or on a second signal), records the run stopped,
  and exits 128+N. A caller reading the wait status sees an exit code, not a
  death by signal, and the exit takes as long as the tasks take to stop.
- Every receipt written on Linux and macOS carries `run`, so its bytes, and
  therefore its `rcpt_<sha256>.json` name, differ from a receipt of the same
  run before. The schema stays `sykli-receipt.v1`; readers that ignore unknown
  fields (including older `verify`) are unaffected.
- `verify --commit` and `sykli hook pre-push` refuse (exit 3, and the push)
  a receipt whose run read a declared input that the commit cannot show at
  its declared path (sykli#78): an ignored or untracked file, a name spelled
  differently from git's (case, Unicode normalization), a file inside a
  submodule or reached through a symbolic link to a directory, a symbolic
  link to an undeclared file or with a `..` after a name in its target, or
  `.git` declared as an input and read in a linked worktree, where `.git` is
  a file. Such inputs used to pass unjudged. To migrate, drop such paths
  from a contract you verify against commits, declare inputs as git spells
  them, declare a symbolic link's target as well, and declare files a task
  generates as that task's `outputs` (reported as not judged, never
  refused). Plain `verify`, against the checkout, is unaffected.
- `verify --commit` and `sykli hook pre-push` need git 2.40 or later to
  check an input that a checkout converts (line endings, a smudge filter):
  they ask `git --attr-source=COMMIT cat-file --filters`. With an older git
  such a receipt cannot be checked and exits 2; inputs a checkout leaves as
  they are need no newer git.
- `run` refuses (exit 2) an undeclared sibling of a declared input: a tracked
  file (in the index) directly inside a folder holding one of a task's declared
  inputs, which that task does not declare. Such a file could change the
  task's result without changing its key; a test reading a whole fixture
  folder kept a cached pass after a fixture was added. This applies to every
  graph, not only Cargo graphs. Only the repository root is exempt; a task's
  working directory is checked like any other folder. The message names each
  file and its task; `plan --explain` reports them as
  `input_coverage.folder_missing_inputs` (absent when empty), marks the cache
  states as input errors and exits 2. It is a tripwire, not a dependency scan:
  new subfolders, parent folders, the repository root, untracked (so editor
  and OS scratch files never refuse a run), ignored and generated files are
  not checked. Contracts with such gaps must declare the files, or move them,
  and re-lock.
- The GitHub Action verifies twice: the live check against the checkout, as
  before, and then `--commit`, by default against the pull request's head on
  `pull_request` events and against HEAD otherwise (new `commit` input; `none`
  skips the second check). **A workflow that checks out GitHub's merge commit
  now fails verify with exit 3 on pull requests**, and the annotation says the
  merge commit was checked out. Check out `github.event.pull_request.head.sha`
  instead; this repository's CI does.
- Commands shipped in 0.6.0 are removed (see Removed): `targets`, `produce`,
  `verify-production`, `diagnostics`, `inspect` and `assess`, and the
  production modes of `status` (a production ID), `resume` (a production ID),
  `plan` (`--target`) and `init` (`--production`). Each now fails as an
  unknown command or argument (exit 2). `status --run`, `status --commit` and
  `resume --run` are unchanged.
- Where a contract outside the repository is written or run (`validate`,
  `lock`, `plan`, `run`, the pre-commit hook), a task whose `run` or `env`
  value names the contract's own directory, as the contract's path spells it
  or resolved, is refused (`validate` exits 1, the others 2), since sykli
  cannot hash what the task reads there by that name (sykli#75). Declare the
  files in `contract_inputs` and name them as `$SYKLI_CONTRACT_DIR/PATH`.
  The text is read as the task's shell would read it: its `$HOME`, `${HOME}`
  and a leading `~` expanded (its declared `HOME`, else sykli's), quotes and
  `\` escapes removed, and `//` and `/./` read as `/`. A variable just before
  the path does not hide it. When the directory holds the repository, a path
  inside the repository is not refused unless it has a `..` in it. With no
  git repository around the current directory, nothing is refused. Where a
  contract is judged, nothing changes.
- A receipt records each inherited value as `inherited_keyed_digests`, and
  no longer writes `inherited_digests`. The old field held the plain
  SHA-256 of the value, and CI uploads receipts: a short token could be
  found by trying every candidate against it. Nothing in sykli read it
  (`verify` never did), and an older receipt that has it still verifies.
  The new field (64 hex digits, or `absent`), and the cache key of a task
  that inherits, is HMAC-SHA256 of `sykli-inherited.v1`, the name and the
  value, under a key of the clone's own: 32 bytes from the operating system
  (`/dev/urandom`; `BCryptGenRandom` on Windows), kept as hex in
  `<git-common-dir>/sykli/inherit-key` (0600 where files have modes), made
  by the first run that needs it and never rewritten. A salt recorded in
  the receipt would be as public as the digest, so the key is kept where no
  receipt goes. What it costs:
  - Digests are comparable only between runs of one clone, and nobody can
    check one against a value they know.
  - The key is only as secret as the clone. Any task the clone runs can
    read it, on a runner that keeps `.git` between jobs a pull request's
    code too, and whoever has read it can try guesses against every digest
    the clone publishes.
  - Each task that inherits misses the cache once in a clone that lasts. A
    fresh clone makes a new key, so a CI job that restores `.sykli/` into a
    fresh clone misses the cache for every task that inherits, on every run.
  - A contract that inherits nothing makes no key, and its keys are
    unchanged. `plan --explain` never makes the key: before a run has, it
    reports a task that inherits as `missing`. Where the file system has no
    hard links, the key is renamed into place instead, and two first runs
    racing there may each use their own key once.
  - A task's own output is not covered: a value it prints is in its
    captured output and `stdout_digest`.
- Where a contract is written or run (`validate` exit 1; `lock`, `plan`,
  `run` exit 2), `$worktree_cache` without braces in an `env` value is
  refused, and the refusal names `${worktree_cache}`. sykli never expanded
  it: the task got it as written, and a build tool made a directory named
  `$worktree_cache/` inside the work tree while the run passed. A name that
  goes on (`$worktree_cache_dir`) is not the placeholder and is kept.
- `status --run ID --contract PATH` is refused (exit 2, naming both flags).
  `--contract` names the contract `--commit` judges by; with `--run` it was
  accepted and ignored. `status --commit` and `verify --contract` are
  unchanged.
- Inside a git repository, `validate`, `plan --explain` and `run` (exit 2)
  refuse a task whose workdir, declared input or declared output a symbolic
  link on its way leads out of the repository: an input `ext/file.txt` with
  `ext` a link to a directory elsewhere validated, was hashed into the key
  and the receipt from outside, and passed, and an output or a workdir there
  was written outside (sykli#54). Every link on the way is followed by its
  text, chained or not, also one that leads to nothing yet (an output's link
  before the run that makes it). A link is judged where it finally
  resolves, after the links its text leads through, so where its chain
  ends, and that must be inside the repository, as must the end of the
  path. A path through more than 40 links (a loop) is refused too. It is
  judged against the work tree before any task runs, so a link a task makes
  while it runs is not seen. A link, or a chain, that stays inside the
  repository is not refused, and neither is a chain that passes through a
  link outside it and ends inside: what is read or written there is inside.

### Added
- `sykli plan --explain`: why each task is selected and what the cache holds
  for it now (`available`, `missing`, `invalid`, `deferred`, `input_error`).
  It runs no task, restores no output and writes no cache entry or receipt.
  It reads `sykli.json` by default, and `--json` adds `explanations` and
  `input_coverage` to `sykli-plan.v1`. `input_coverage` names the changed
  files (staged, unstaged, untracked and not ignored; with `--base REF`, also
  committed since REF) that no task declares, whatever is selected.
  `--preview` explains an edited JSON contract despite lock drift, and never
  writes the lock.
- `started_at_ms` on a receipt, when the run began, and on each task, when
  it was seen running. A cached task keeps its original moment. Neither is
  part of a cache key.
- In a Cargo graph, a warning for a document (`*.md`, `LICENSE*`,
  `LICENCE*`, `COPYING*`, `NOTICE*`, anything under `docs/` or `.github/`,
  at any depth) that a string literal in a Rust source names but no task
  declares: `validate` and `run` print `PATH is named in FILE:LINE but not
  declared; declare it if a task reads it` on stderr, `plan --explain` in
  its text and as `named_inputs: [{path, named_at}]` under
  `input_coverage`, and all of them go on. A test that reads `README.md`
  names it so, and so does a help text that says "see AGENTS.md", which
  reads nothing; hence a warning, never a refusal. A top-level document is
  named by its file name alone, a deeper one by its path; a comment or a doc
  comment names nothing.
- `${worktree_cache}` in a task's declared `env` values: a directory that
  belongs to the worktree the run is in,
  `<git-common-dir>/sykli/worktrees/<id>/cache`. `<id>` is 16 hex digits of
  the identity (`sykli-worktree.v1`) of the worktree's incarnation: its top
  level and its own git directory, both resolved, and a token sykli keeps in
  that git directory (`sykli-incarnation`). The directory is made when a run
  needs it, is the same on every run in that worktree, and lies outside the
  work tree, so it changes neither `git status` nor a receipt's tree. A
  worktree removed and made again at the same path gets a new directory, so
  it never inherits the old one's build (which a checkout that restores file
  times would find fresh). The directory belongs to the tasks: sykli's own
  `worktree.json` and `lease` sit beside it in `<id>/`, so a task may empty
  or remove it (`cargo clean`), and the next run makes it again.
  - **For Rust contracts,** declare both
    `"CARGO_TARGET_DIR": "${worktree_cache}/cargo-target"` and
    `"CARGO_BUILD_BUILD_DIR": "${worktree_cache}/cargo-build"`. With one
    target directory for every worktree (`[build] target-dir` in Cargo's
    configuration), a gate in one worktree could run a binary another
    worktree built, and its receipt claimed a pass for code that never ran.
    Cargo found the other worktree's build fresh and built nothing, or another
    build replaced `debug/<name>` while the gate's tests ran. A shared
    `[build] build-dir` (Cargo 1.91 and later) does the same with the
    intermediate artifacts and test binaries, which `CARGO_TARGET_DIR` does
    not move; a Cargo without `build-dir` ignores the second variable.
  - **The cost** is a cold first build in each worktree, and build
    directories per worktree on disk. On Windows their paths are about 50
    characters longer than an in-tree `target\`, which counts against
    `MAX_PATH`. An older sykli hands the placeholder to the task as written,
    and Cargo then builds in a `${worktree_cache}/` directory inside the work
    tree, so adopt it once every runner has this version.
  - **Cache keys cover the value as declared,** never the directory.
    Identical work in two worktrees has one key, a moved worktree keeps its
    passes, and moving a contract from a shared directory to
    `${worktree_cache}` changes its key. Sykli records the directory in no
    receipt and no journal; a task's captured output may name it.
  - **Pruning (Linux and macOS):** a run holds the directory's lease, and so
    do its tasks that name it. When any run is recorded, sykli sets aside the
    directory of every worktree incarnation that is gone (removed, moved,
    made again, or its git directory pruned, and not locked with
    `git worktree lock`), never one whose lease is held. The run deletes what
    it set aside once its work is done. On Windows the directories are made
    but not pruned.
  - Finding the worktree starts no git process. On Windows the expanded path
    is an ordinary absolute path, not a verbatim `\\?\` one.
- A run keeps the receipt it concludes with in its own directory,
  `<git-common-dir>/sykli/runs/<run-id>/rcpt_<sha256>.json`. The copy is
  written durably before the run is recorded concluded, so the evidence of a
  run, detached or not, outlives the worktree that ran it.
  - `status --run` reports it as `receipt.kept` (`path`, `present`) and
    prints it as `kept:`. A receipt gone from its worktree prints as
    `(gone)`.
  - `status --commit` judges it like any receipt of the run. A concluded
    failed run whose receipt is gone from its worktree still counts as a
    failure, unless its kept copy is itself current evidence for the commit.
  - `verify` reads it from there like any receipt; with `--commit`, from any
    worktree of the clone.
  - It is removed when the run is pruned.
- Durable graph runs (Linux and macOS). Every `run` is journaled in
  `<git-common-dir>/sykli/runs/<run-id>/` before any task is dispatched, and
  each task's attempts as they happen (dispatched, started, finished with exit
  or signal and its captured output, interrupted, lost). The run id is
  printed first (`run: ID`) and is the receipt's new `run` field. A task whose
  end was not recorded is reported `lost`, never passed, and not while the
  process group the journal recorded for it still exists (a process that
  closed the attempt's lease, as `sudo` does, is still seen). At most 100
  runs are kept per clone (`SYKLI_RUN_BUDGET`, `0` keeps all); each one
  removed leaves a tombstone in `<git-common-dir>/sykli/pruned-runs/` (at
  most 1000). Once a newer generation has taken a run over, the old
  coordinator's first refused write fences it off and it writes nothing more.
  Journal errors name the file they are about.
- `sykli status --run ID [--json]` (`sykli-run-status.v1`): the run's state
  (`requested`, `running`, `completed`, `interrupted`, `lost`), subject,
  contract and lock digests, each task's state and attempts (an interrupted
  attempt's own exit code or signal, and `stopped_by`, the signal that
  stopped the run), and its receipt (path, in the file system's spelling, and
  digest). Pure: it reads the journal and its locks and writes nothing. A
  pruned run's id answers that it was pruned, and what it was.
- `sykli resume --run ID`: continue a run whose coordinator ended. Recorded
  outcomes are kept; lost and interrupted tasks are retried as new attempts
  that supersede the old ones: at least once, and possibly more than once, and
  `resume` warns for each task it runs again whose last attempt had started.
  Refused while the coordinator or an attempt's process is alive (its lease
  is held, or its process group still exists: `--assume-ended` overrides the
  group check), and the lost record says so), and when the source, contract, lock or runtime changed.
- `sykli run --detach [--json]`: record the run, hand it to a coordinator in
  its own session, and print `{"schema":"sykli-run.v1","run":ID}` once the
  record is durable. The coordinator, and so its tasks, keeps none of the
  caller's descriptors, so a pipe the caller reads ends when `run` returns.
- `sykli status --commit REV [--contract PATH] [--json]`
  (`sykli-commit-status.v1`): every kept receipt of `REV`'s tree judged for
  `REV` as `verify --commit` judges it, split into `current` and `historical`,
  with the runs of that tree and each task's attempts. The `verdict` never
  lets a pass hide a failure: the newest recorded result decides, and a pass
  no run recorded never outranks a recorded failure (`conflict`, with why).
  Each current receipt says whether its run `recorded` it and which tasks it
  `retried`; a run whose journal cannot be read is named in `unreadable_runs`.
- `sykli verify --json` (`sykli-verify.v1`): every check, the first failing
  stage, the exit code and the trust tiers established (`schema`, `contract`,
  `source`, `consistency`) and not established (`outcome`, `provenance`,
  `producer`, `execution`): an outcome is the receipt's claim. Exit codes are
  unchanged. `claimed_outcome` gives the receipt's own outcome as it
  records it (`passed`, `cached`, `failed`, `errored`; null when the receipt
  cannot be read).

- Receipts record each task's declared inputs (`tasks[].inputs`): for each
  input, the SHA-256 of the bytes the run read, its execute bits (`mode`) and
  `object`, the tree entry (`MODE ID`) the run's own snapshot had at the
  input's path, absent for a path not in that tree (an ignored or generated
  file). A missing input is `null`. `mode` is the execute bits as git has
  them: those read from the file system when they agree with the entry (git
  takes an entry's bit from the owner's), else the entry's (`0o111` or 0), as
  on Windows, which has no execute bits, and with `core.filemode=false`, where
  git does not trust them; it is absent only on Windows, for an input whose
  file the run's tree does not show. The records hash to the subject's
  `inputs_digest` by the same formula as before. Additive: the receipt schema
  and cache keys are unchanged (cache keys still use the bits on disk), and
  older receipts are still read. `inputs_digest` changes only where the
  recorded bit now differs from the one on disk: an executable input on
  Windows, or with `core.filemode=false` a bit git does not have. An earlier
  sykli's `verify` of such a receipt against the checkout exits 3; here,
  with `core.filemode=false`, a change git ignores (a `chmod` alone) no
  longer makes a receipt stale for `verify` against the checkout either.
- `verify` prints what a verified receipt establishes, and what it does not,
  after `verified:`, on two lines (`established:`, `not established:`);
  `verify --help` says the same.
- `--repo-root ABS_PATH` and `--git-common-dir ABS_PATH`, accepted by every
  command (given together): a caller that already knows the repository says
  so, and sykli runs no git to find it. With them, `hook pre-push` starts one
  git process, `verify --commit` one and `run` five (`hook pre-push` and
  `verify --commit` one more for each declared input a checkout converts).
  The receipt records the root as given. They are checked without git: the
  root's `.git` must lead to the common directory (a directory, or a
  `gitdir:` file followed through `commondir`), so a subdirectory, or
  another repository's common directory, exits 2.
- Contracts kept outside the repository. `run`, `lock`, `plan`, `validate`
  and `verify` accept a contract path outside the git repository around the
  current directory (decided on resolved paths, so a symbolic link to a
  contract elsewhere counts as outside). The repository is then that
  directory's git toplevel, never the contract's directory: declared paths
  are from its root, and the undeclared-sibling check and the Cargo
  completeness gate apply as usual. Command-line paths (`--changed`, the
  receipt) keep meaning what they meant where they were typed. The lock is
  the `sykli.lock` beside the contract as it is named (beside the link, for
  a symbolic link; a warning says when only the link's target has a lock, so
  the contract runs unpinned), and receipts and the cache stay in the
  repository's `.sykli/`. A task may depend only on repository files and
  tools on `PATH`: files beside an outside contract cannot be declared and
  are not hashed. A contract inside the repository works as before.
- `sykli init --contract PATH` writes the contract it infers from the
  repository, and its lock, to PATH (its directory is created) and touches
  nothing in the repository: no `.sykli/`, no `.gitignore` entry. It
  conflicts with the positional path; outside any git repository it exits 1.
- `sykli hook pre-commit --contract PATH` runs that contract on the staged
  tree, and `sykli hook pre-push --contract PATH REMOTE URL` gates pushes
  with it, whatever the pushed commits carry. A named contract that does not
  exist exits 2; one inside the worktree that the pushed commit does not carry
  is refused with a reason that says to keep it outside the worktree or commit
  it.
- `sykli hook pre-push --branch NAME`, repeatable, with or without
  `--contract`: the gated branches are exactly `refs/heads/NAME` for each, and
  nothing is guessed from `refs/remotes/REMOTE/HEAD`. A value that is not a
  branch name exits 2. Without `--branch`, nothing changes.
- Receipts record `lock_digest`: the SHA-256 of the bytes of the lock file
  beside the contract as the run read it, or null when there was none.
  Receipts without the field are still read.
- `verify` with a contract outside the repository reads it and its lock from
  their files, with or without `--commit` (the `--commit` checks on the
  commit's tree are unchanged), and adds a `lock` check: the receipt's
  `lock_digest` must be the digest of that lock file now. A receipt from
  another version of the contract (`contract`, whose reason names the
  contract's path) or of its lock (`lock`) exits 4, as does a receipt without
  `lock_digest` when the contract has a lock. With no lock on either side,
  the check passes and the contract hash alone binds the receipt. The digest
  covers the whole lock file, so a second contract locked in the same
  directory refuses the first one's receipts; keep one contract per
  directory. A contract inside the repository is verified as before, and its
  lock digest is not compared.
- `sykli hook pre-push` keeps the evidence of the pushes it accepts: once
  every ref of a push to the default branch is accepted, the receipt that
  verified each is copied to
  `$(git rev-parse --git-common-dir)/sykli/receipts/rcpt_<sha256>.json`, so it
  survives the removal of the worktree it was made in. The copy is atomic,
  never written through a symbolic link, and bounded by
  `SYKLI_RECEIPT_BUDGET` (default 200, oldest removed first; keeping a
  receipt again makes it the newest; stale temporary copies are removed). Two
  first pushes at once both keep theirs. A refused push keeps nothing; a copy
  that fails only warns, and the push goes ahead. A kept receipt is evidence
  for the commit, not proof it reached the remote (the hook also runs for
  `--dry-run` and before the remote answers), and it confers no trust:
  readers must run `verify --commit` on it.
- `sykli verify RECEIPT --contract FILE --commit REV` judges a
  receipt as evidence for a commit rather than the checkout. The contract and
  its lock pin are read from `REV`, and nothing is read from the checkout, so
  any commit verifies from any checkout. The receipt's tree must be
  `REV^{tree}` (with `.sykli/` excluded, as in every receipt tree). The tree
  check alone binds the content, so the run need not be clean: the pre-commit
  hook's run counts for the push, and `clean` is reported but does not refuse.
  A miss exits 3, a contract or lock in `REV` that differs exits 4, and a
  revision that names no commit, or a commit without the JSON contract, exits
  2. Declared inputs the commit does not track are not judged. Without
  `--commit`, verify is unchanged and still accepts a dirty receipt for the
  tree on disk.
- A run in a repository whose submodule has uncommitted changes (tracked or
  untracked) is `dirty`, and its receipt's subject records
  `submodules_modified: true`; the tree shows a submodule only as its gitlink.
  `verify --commit` refuses such a receipt (exit 3) on its own check. The
  field is written only when true, so other receipts are unchanged.
- `verify` prints the first failing check to stderr as one line
  (`refused: CHECK expected … but got …`); stdout is unchanged.
- `sykli hook pre-commit`, a git pre-commit entrypoint that checks the tree
  being committed rather than the files on disk. It refuses (exit 1) when a
  tracked file has unstaged changes or an untracked file is not ignored, since
  the run would then check another tree; otherwise it runs and verifies the
  graph and refuses when either fails, or when the tree that ran is not the
  tree the index will commit (`git write-tree`; `git diff` is silent for
  assume-unchanged and skip-worktree files). It stashes nothing. No `sykli.json` or
  `sykli.rs` at the root, or no commit yet, passes with a note.
- `sykli hook pre-push [REMOTE [URL]]`, a git pre-push entrypoint reading
  git's `<local ref> <local sha> <remote ref> <remote sha>` lines. A push that
  updates the remote's default branch (`refs/remotes/REMOTE/HEAD`, else `main`
  and `master`) is refused (exit 1) unless a receipt in this worktree,
  `.sykli/receipt.json` or `.sykli/receipts/*.json`, passes
  `verify --commit` for the pushed commit; the refusal names the command that
  produces one. Deletions and other branches pass. Whether a push is gated is
  decided from the commits: the pushed commit's own contract gates it, and a
  commit without one is refused when the branch it replaces (the line's remote
  sha, else `refs/remotes/REMOTE/BRANCH`) had one; `--no-verify` is the
  deliberate way to take the gate off. A push where neither has a contract
  passes with a one-line note, and an unknown default branch is noted with the
  `git remote set-head` command that names it.
- `sykli hook install [--pre-commit] [--pre-push] [--force]` writes thin
  `#!/bin/sh` hooks (`exec sykli hook NAME "$@"`) into
  `$(git rev-parse --git-common-dir)/hooks`, so every worktree shares them;
  both hooks when neither flag is given. Idempotent. A hook sykli did not
  write, or an edited sykli hook, is replaced only with `--force` (exit 1
  otherwise, nothing written), which keeps the old file as `NAME.pre-sykli`,
  and a `core.hooksPath` that sends git elsewhere is refused.
- `contract_inputs` on a task of a contract kept outside the repository
  (sykli#75): files beside the contract that the task reads, as paths from
  the contract's directory, validated as `inputs` are (relative, no `..`).
  A helper script there could not be declared, so a changed one reused the
  old pass (`cached`, exit 0).
  - Each is read once per run. Its bytes and execute bits join the task's
    cache key, so any change misses the cache; a task that declares none
    keeps the key it had. A missing one errors the task (`input_error`), as
    a missing input does.
  - The task reaches them as `$SYKLI_CONTRACT_DIR/PATH`: a directory of its
    own in the system's temporary directory, holding a copy of exactly the
    declared files, each hashed as it is copied and checked to be the
    recorded bytes, and removed when the task ends. The task runs what was
    hashed, and a helper that reaches a neighbour through
    `$SYKLI_CONTRACT_DIR` finds only declared ones there. A task that
    declares none has no `SYKLI_CONTRACT_DIR`.
  - The copy is its owner's alone. The directory is made exclusively under
    an unguessable name and is 0700. Its files are 0600, or 0700 where the
    owner may execute the original. A name another process holds, such as
    the copy a killed sykli left, is passed over, so a leftover never stops
    a run. The first copy a run makes also removes the user's own copies
    that have stood unchanged for over a day (Linux and macOS).
  - What sykli cannot see is not hashed. A helper that names a neighbour by
    its path, a relative path, another link or case of the directory, a
    `PATH` lookup and an inherited value still reuse a stale pass when the
    file changes. The README lists them: declare every helper and reach it
    only through `$SYKLI_CONTRACT_DIR`.
  - Receipts record them per task as `contract_inputs` (`sha256`, `mode`,
    no tree entry; absent on tasks without any). The subject and its digests
    are unchanged. A run's journal keeps them, so a detached or resumed
    coordinator gives the task the same files, and `resume` refuses a run
    whose contract inputs changed.
  - `verify`, with or without `--commit`, `status --commit` and the
    pre-push hook read each from beside the contract as it is now (no commit
    carries it, as none carries the contract) and refuse a receipt whose
    records differ from it or are missing (exit 3, check `contract inputs`).
  - A contract inside the repository may not declare them: its neighbours
    are repository files, declared as `inputs`. `plan --changed` still
    selects by repository inputs only.

### Changed
- The task cache, `.sykli/cache`, is bounded: past 1 GiB its least recently
  used entries are deleted, never the one just stored. Eviction never fails
  a run. `SYKLI_CACHE_BUDGET_BYTES` sets the budget, and `0` keeps every
  entry, as 0.6.0 did.
- `.sykli/receipts` is bounded: past 200 receipts the oldest are deleted,
  but never one a cache entry cites or one written in the last five
  minutes, and stale temporary files go too. `SYKLI_RECEIPT_BUDGET` sets the
  budget (it also bounds the copies `hook pre-push` keeps, under Added), and `0`
  keeps every receipt, as 0.6.0 did.
- Both budgets are applied when a run starts or is resumed, not only when
  it stores, so a lowered budget, or a cache that no longer grows, is
  brought inside its bound.
- `sykli init` and `init --contract`: each cargo task (`fmt`, `clippy`,
  `test`) declares every file git tracks under the directory sykli runs in,
  documents included (a test may read a folder of Markdown cases), every
  tracked symbolic link but one that leads out of the repository (and
  the file a link to a file leads to), and the untracked files the Cargo
  completeness rule counts. `init` used to declare Rust sources and Cargo's
  files under `src/`, `tests/` and workspace members only, so it left out a
  vendored path dependency (and `run` refused the contract `init` had just
  written), a file the binary includes, a pin a test reads, and test data
  in a top-level `fixtures/`: a change to any of them kept a cached pass.
  Left out: `.sykli/`, Cargo's top-level `target/` (with a note when git
  lists files there), and sykli's own contract and lock and the contract
  being written. Editing a declared file that nothing reads, a document
  included, now costs a cache miss. Outside a git repository `init` walks the
  files, as before, without hidden entries, symbolic links, `node_modules`
  or `target/`. npm and Go detection are unchanged, and existing contracts
  are not rewritten: run `sykli init --force` (or `init --contract PATH
  --force`) to adopt this.
- The undeclared-sibling check no longer asks for documents (`*.md`,
  `LICENSE*`, `LICENCE*`, `COPYING*`, `NOTICE*`, anything under `docs/` or
  `.github/`, at any depth), in every graph, so a commit that adds
  documents never makes a contract refuse; with `init` declaring a file in
  nearly every folder, any new file there would have. What stays open: a
  new document beside declared ones, or one a hand-written contract leaves
  out, is in no key, so a test that reads its folder with `read_dir` keeps
  its cached pass until the contract declares it (`init --force`).
- On Linux and macOS each task runs in its own process group. Ctrl-C, SIGTERM
  and SIGHUP reach tasks through sykli, which stops them, records them as
  interrupted whatever they exit with (a task that traps the signal and exits
  0 never finished its work, and is never passed), writes no receipt and no
  cache entry, and exits 128+N, instead of dying and leaving them running
  unrecorded. A stop that reaches a task directly as well as sykli (a
  signal to a process group or control group holding both) is covered as far
  as sykli sees it: an attempt that ends after sykli's handler ran, or passes
  less than 100 ms before, is interrupted; a pass already recorded for it,
  and every pass decided after it, is withdrawn (`withdrawn` in `status
  --run`), and a resume runs them again. A run waits until 100 ms have passed
  since the last task it ran passed before it concludes (at most 100 ms per
  run), so the last task is covered too. A failure is never withdrawn. A
  process still in a task's group when its shell exits is killed then, so it
  can no longer hold the task open; one that left the group (`setsid`) is
  not, and a stop does not wait for it.
- A task whose declared inputs change while the run is in progress is
  `errored` with class `input_changed`, not passed or failed: its result is
  not evidence for the tree the run recorded.
- Receipts and cache entries are synced (`fsync(2)`) before they are used. A
  cache entry is no longer deleted before its replacement is renamed into
  place, so concurrent runs storing the same key can no longer fail ("Directory
  not empty") or lose the entry; an entry that still verifies is kept, and a
  restored output is hashed before it replaces anything.
- sykli starts far fewer git processes. The repository is found once per
  command (one `git rev-parse`), `hook pre-push` and `verify --commit` ask
  everything about the commits they judge in one `git cat-file --batch` and
  read receipts, contracts and locks as files, and `run` builds one snapshot
  of the working tree instead of two and lists files for both undeclared-file
  checks in one `git ls-files`. Measured on a small repository: `hook
  pre-push` went from 17 git processes to 2, `verify --commit` from 10 to 2,
  and `run` from 14 to 6. Exit codes, messages and receipts are unchanged;
  `--branch` names are now checked in-process by git's documented rules
  (and `@` alone is refused, as `git branch` refuses it).
- A run inside a git hook shares cached results with the same run made by
  hand. Git runs hooks with `GIT_EXEC_PATH` set and that directory prepended
  to `PATH`, and `PATH` is part of every task's runtime fingerprint, so a
  manual `sykli run` after a hooked commit (or the reverse) re-ran every
  task. When `GIT_EXEC_PATH` is set and is `PATH`'s first entry, that entry
  is dropped from the tasks' environment and their keys. Runs outside a hook
  are unchanged; runs inside one miss the cache once.
- A Cargo graph's cache keys include the Rust toolchain (sykli#64): what the
  task shell resolves `rustc -vV` and `cargo -V` to, in each task workdir,
  joins the runtime fingerprint. A pass recorded under one compiler is no
  longer reused after rustup's default moves. Existing Cargo-graph cache
  entries miss once; other graphs' keys are unchanged. A Cargo graph whose
  task shell cannot run those two commands exits 2 from `run` and
  `plan --explain`.

### Fixed
- `verify` accepts a receipt whose tasks were all cached. It failed with
  exit 2 (`task NAME is cached but recorded exit code None`): a cached
  record carries no exit code, and 0.6.0 required one.
- `run` outside a git repository says `not inside a git repository; sykli
  binds every receipt to a git tree`, not git's own `fatal:` line.
- A cached task's receipt records the digests of its inherited values, as
  a fresh one does; it left them out. They are `inherited_keyed_digests`
  now (Breaking).
- A submodule, which is a directory in git's index and cannot be declared,
  no longer makes `run` refuse a contract: the Cargo completeness rule
  required one under a `tests` directory, and the undeclared-sibling check
  one beside a declared input. A tracked symbolic link to a directory in the
  repository, or to nothing, both rules required too, and now it can be
  declared (above); one that leads out of the repository, which cannot
  be, they no longer ask for.
- Durable runs (Linux and macOS): a lease or journal lock sykli lets go of
  is free at once. A `flock` lock belongs to the open file description, and
  a child process another of sykli's threads was spawning (a task or `git`,
  through `fork` or `posix_spawn` alike) kept a copy of the descriptor until
  it exec'd, so the lock stayed held that long after sykli closed it.
  Meanwhile the next holder was refused (`lease-busy`, which `resume`
  reports as `run-busy`), a journal append or `status --run` waited
  for the journal lock (and gave up with `journal-busy` after 2 seconds),
  and a released lease read as held. A coordinator spawns its tasks from
  parallel threads while other threads append to the journal. sykli now
  unlocks (`LOCK_UN`) whatever it lets go of; a lease handed to a task or
  to a detached coordinator stays held by that process, as before.
- Existing v2 lock files must pin the named contract; empty maps and missing
  entries no longer silently run unpinned, including `verify --commit`.
  `sykli lock` can add the missing entry without discarding sibling pins.
- Journal lock acquisition fails with `journal-busy` after 2 seconds rather
  than hanging on a stopped writer.
- `verify --commit` and the pre-push hook: two forgeries the first fix for
  sykli#78 still let through are refused.
  - A symbolic link whose target has a `..` after a name (`sub/../x`, with
    `sub` itself a link) was judged as the file its names give, while the
    run read the file the file system resolved; a receipt rebound with only
    `tree_oid` edited verified and the hook kept it. Such a link is now
    refused; a `..` may leave only the link's own directories.
  - An input a checkout converts was compared with the checkout's
    `.gitattributes`, so an uncommitted attributes line could make a forged
    receipt verify. It is now compared with what a checkout of the commit
    gives, by the commit's own `.gitattributes`
    (`git --attr-source=COMMIT`); `.git/info/attributes` and
    `core.attributesFile` still apply, as configuration.
- `verify --commit` and the pre-push hook hash each declared input's blob as
  it is read instead of holding it, so sykli's own memory stays at a few
  MB however large an input is (it held each blob whole: 515 MB for a
  512 MB input). `git cat-file` itself may still load a large blob.
- `verify --commit` and the pre-push hook bind a receipt's inputs to the
  commit (sykli#78). They checked that the receipt's `tree_oid` was the
  commit's tree, but took its inputs on trust, so a passing receipt for one
  commit, edited to name a failing commit's tree, verified for it, and the
  hook accepted the push and kept the receipt as evidence. Now every
  declared input is judged against the commit at its exact path, from the
  commit's trees and blobs, read in a second round of the same single
  `git cat-file`. The path is the declared one from the top level, by its
  names alone, never resolved through a symbolic link in the checkout, which
  could point it at another file. The run's recorded tree entry must be the
  commit's, its recorded bytes the commit's blob (or, where a checkout
  converts the file, what a checkout of the commit makes of the blob, by
  its `.gitattributes` and this repository's configuration: one more git
  process per such input, and only for it), and its recorded execute bit
  the entry's. A symbolic link is judged by its entry and by the bytes of
  the declared input it names; a run that read the link's own text, as a
  checkout without symbolic links does, is refused. A receipt with another
  commit's tree and entries copied in, or with an execute bit (or none)
  that the commit does not have, is refused. So is one whose run read a
  file where the commit has nothing at the declared path (an ignored or
  untracked file, a name spelled differently from git's by case or Unicode
  normalization, a file inside a submodule or reached through a symbolic
  link to a directory, a symbolic link to an undeclared file), since the
  commit cannot show what it read. An input neither has is judged absent,
  and an input a task declares as an output is reported as generated and
  not judged (its bytes are the receipt's claim). The receipt's input
  records must also hash to its inputs digest, and without `--commit` each
  record must be what the checkout gives now. Otherwise exit 3, the
  documented tree-or-input mismatch. A receipt written before input records
  is checked by recomputing its inputs digest from the same blobs (no extra
  git process: `verify --commit` and the hook start `rev-parse` and
  `cat-file` for it too), never with an execute bit the commit does not
  have, and is refused (exit 3) when a declared input is not a regular file
  in the commit, a checkout converts it, or it is executable and the run's
  file system had no execute bits, since that cannot be done; run sykli
  again. A receipt edited consistently (an outcome rewritten to passed, or
  a receipt recomputed in full for a commit) still verifies: receipts are
  unsigned, and the README and `verify` now say plainly what verify
  establishes and what it does not.
- `sykli hook pre-push` without `--branch` takes a
  `refs/remotes/REMOTE/HEAD` that names a ref that does not exist (the host
  renamed its default branch and a fetch pruned the old one) as unknown: it
  gates `main` and `master` and always says so. Before, it gated the missing
  branch, so a push to the renamed default branch passed with no word.
- A refusal from `sykli hook pre-push` whose contract differs from its own
  lock names `sykli lock CONTRACT`, not a run that cannot pass until then.
- `verify --commit` with an absolute path to a contract inside the
  repository, spelled through a symbolic link (macOS's `/var` for
  `/private/var`), refused it as outside the repository (exit 2); it is now
  read from the commit.
- A contract kept in a folder beside the files its tasks read
  (`ci/sykli.json` with `ci/sykli.lock`, beside `ci/check.sh`) is no longer
  refused by its own run, `validate` or `plan --explain` (sykli#73): the
  undeclared-sibling check asked for the contract and its lock, and the
  Cargo completeness rule did the same for one under `tests/`. Neither
  rule asks for the JSON contract being run or its lock by name or folder,
  however the path is spelled (through a link such as macOS's `/tmp`):
  they are bound by the contract hash and the lock digest. A file a Rust
  source includes is still asked for, the contract included (a task's key
  does not cover the contract), and so is a file under a declared link to a
  directory. A task that reads them still declares them, and any other
  file beside them is still asked for. A `sykli.rs` emitter is a Rust
  source of its crate and is still asked for in a Cargo graph.

### Removed
- Typed production, shipped in 0.6.0: `targets`, `produce`,
  `verify-production`, `diagnostics`, `plan --target`, `init --production`
  (with `--package`, `--bin` and `--smoke`), and the production forms of
  `status` and `resume` (a production ID, `--store`, `--summary`, `--retry`,
  `--abandon`, `--stop-after`, `--operation`, `--jobs`). `status` now takes
  `--run ID` or `--commit REV`, and `resume` takes `--run ID`; those modes,
  their output and their exit codes are unchanged.
- Pull-request evidence, shipped in 0.6.0: `inspect` and `assess`, with
  `sykli-requirements.v1`, `sykli-inspect.v1`, `sykli-assessment.v1`,
  `sykli-error.v1` and the evidence bundles under `.sykli/evidence`. sykli no
  longer runs `gh` or makes any network request.
- The CI shadow experiment: `examples/ci_shadow.rs`, its CI steps and
  `docs/ci-shadow.md`.
- What 0.6.0's removed features left in a worktree, `.sykli/production`
  (production attempts and their build trees) and `.sykli/evidence`
  (evidence bundles), is read, written and removed by nothing now. Neither
  grows any more, and both are safe to delete by hand:
  `rm -rf .sykli/production .sykli/evidence`. sykli does not delete them
  itself, so that no run carries a removal path for a one-time leftover.
- The removed code is kept on the `archive/delivery-production` branch.
- `tests/qa/sykli.json`, the QA contract 0.6.0 added for this repository's
  own changes. It could not run: the Cargo completeness rule refused it,
  exit 2, before any task. A behaviour change now comes with a failing test
  in the suite (CONTRIBUTING.md).

## [0.6.0] - 2026-09-09

Prepared as the first release of this implementation, but never tagged or
published. This section describes `main` at commit `7f0cf67`: everything it
lists is there, and nothing merged after it is listed. Version 0.2.0 was
bumped in the crate and described below but never tagged or published either;
everything listed under it is part of 0.6.0 too, together with the additions
below. The number continues the `sykli` crate on crates.io, whose 0.3.0
through 0.5.3 belong to the retired reference implementation, so a future
publish is possible.

### Added
- Typed artifact production, opt-in beside the graph commands:
  `sykli init --production --smoke CMD` discovers a Cargo binary, a Go main
  package (`--package ./cmd/NAME`) or a standalone `main.rs` and writes
  `sykli.production.json`; `targets`, `plan --target`, `produce`, `status`,
  `resume`, `diagnostics` and `verify-production` operate on it. A production
  binds one captured source state to one target; `produce --stop-after` and
  `resume PRODUCTION_ID` let another worker finish from the store at
  `.sykli/production` without a handover. `produce`/`resume` exit 0 only for
  successful delivery, 1 for unfinished or failed work, 2 for an error.
- Agent loop on production: `produce --prepare`, `--summary --json` compact
  state with `ready` work and no embedded logs, `resume --operation NAME`,
  explicit `--retry NAME`, `--jobs N` bounded parallel waves, and
  `diagnostics PRODUCTION_ID ATTEMPT_ID` for recorded command output.
  See `docs/agents.md`.
- Readable default output for all production commands: operation states,
  artifact availability and path, identities, and labeled failure tails.
- Windows x86_64 release binaries (`sykli-vX.Y.Z-windows-x86_64.zip`). Graph
  runs, `verify`, `init`, `inspect` and `assess` build for Windows; tasks
  execute under a POSIX `sh` found on `PATH` (Git for Windows ships one).
  Typed production remains Linux and macOS. Windows test coverage runs on
  demand in CI, not on every change.
- Generated production targets and products carry the executable's name
  (`sykli produce tiny-cli`), not a fixed `app` alias; existing contracts and
  pinned productions keep their names.
- `sykli inspect --repo OWNER/NAME --pr N`: reads a pull request's workflow
  runs and reviews through the operator's `gh`, saves an immutable evidence
  bundle under `.sykli/evidence/<collection-id>`, and prints observations.
  With `--requirements FILE` (`sykli-requirements.v1`) it also assesses
  `workflow-reported-success` and `candidate-approval` obligations. Exit
  codes: 0 established/observations saved, 1 refuted, 2 invalid input or tool
  failure, 3 unproven, 4 conflict.
- `sykli assess BUNDLE --requirements FILE [--at TIME] [--json | --graph mermaid] [--why ID]`:
  deterministic offline replay of a saved bundle; evaluates at the collection
  end unless `--at` is given, and labels stale evidence as unproven.
- New versioned documents: `sykli-requirements.v1`, `sykli-request.v1`,
  `sykli-collection.v1`, `sykli-assessment.v1`, `sykli-inspect.v1`,
  `sykli-why.v1`, `sykli-error.v1`. Every assessment carries
  `trust: trusted-local-collector-and-store`, `authenticity: not-established`,
  `mode: advisory`. Existing receipt and production identities are unchanged.

### Changed
- Graph cache keys and receipt `inputs_digest` now include each input's
  Unix execute bits with its content hash. Removing a script's executable
  permission no longer returns a cached success; old content-only cache
  entries miss, and older receipts with declared inputs must be regenerated.
- Typed execution resolves each declared tool through the selected shell's own
  executable search before fingerprinting it, and rejects relative or empty
  `PATH` entries, so the recorded tool is the one that ran.
- The README presents sykli as one evaluator with three surfaces: graph runs
  and receipts, typed production, pull-request evidence.

- Tasks may `inherit` named environment variables from the invoking
  environment. Values reach the command; only their digests enter the cache
  key and the receipt (`inherited_digests`, `absent` when unset). A name
  cannot also appear in `env`.
- `sykli-lock.v2`: one `sykli.lock` per directory pins every contract file in
  it by name, so two contracts side by side can both be locked. v1 locks are
  still read and are upgraded on the next `sykli lock`.
- `sykli resume ID --abandon ATTEMPT` records a contact-lost attempt as
  abandoned (refused while its executor is alive), so its operation can be
  retried instead of freezing the production.

### Fixed
- `sykli verify` rejects a receipt that contradicts itself or its contract
  (a `passed` task with a non-zero exit code or an error, a recorded command
  that differs from the contract's, or a receipt outcome that disagrees with
  its task records) with exit 2 before judging the outcome. This catches
  corruption and careless forgery; the README states that `verify` does not
  establish who wrote a receipt.
- The production executor runs in its own session and each recipe shell in
  its own process group: a client's Ctrl-C no longer kills the executor, and
  a shell that dies by signal is recorded as `interrupted` after its group is
  killed, rather than as lost contact.
- A graph task's cache key includes the keys of the tasks it runs `after`,
  so a downstream task is never reported `cached` against upstream outputs it
  did not see.
- Tasks run with an empty stdin and as `sh -c -- CMD`; a command that starts
  with `-` is a command, and no task can prompt or read the terminal.
- `run`, `plan` and `lock` exit 2 when they cannot evaluate (1 stays for a
  failed task); every graph command lists its exit codes in `--help`.
- `subject.dirty` no longer flags a clean checkout whose tracked files match
  `.gitignore` or whose `.sykli/` is tracked; both trees exclude `.sykli/`.
- Truncated captures remain importable and cacheable: the digests cover the
  full streams, and `*_truncated` says what the text omits.
- Deterministic failures (missing inputs, blocked dependencies, spawn
  errors) are not marked `retryable`; a shell that fails to start is recorded
  as `spawn_error` and, in production, as a failed attempt rather than lost
  contact.
- `sykli init` declares `build.rs`, toolchain and lint configuration files,
  and all test fixtures; workspace members outside the repository are
  skipped; `sykli init --production` refuses a source it cannot capture
  instead of dropping it, requires a committed `Cargo.lock` instead of
  writing one, and never declares the contract as its own input.
- Evidence bundles publish on Windows (no directory fsync there); the same
  run attempt listed twice is one record, and disagreeing copies conflict;
  request identities bind only stable candidate coordinates; fork runs are
  reported as `association-missing`, not as absent; confirmation-pass
  failures are described as such; Mermaid node ids are positional.
- `sykli produce --stop-after X` stops when X is already terminal; a
  `.DS_Store` in a production's records is ignored; lease errors from network
  file systems are not reported as a busy peer.

### Removed
- Never shipped in a release, removed before the first one: the `Dockerfile`
  and `ghcr.io` container images, the `cargo xtask gate` helper (the
  repository's own `sykli run sykli.json` is the gate), the `sykli-mcp` shim,
  and the recorded demo outputs under `docs/demos`.
- All documentation under `docs/` except `docs/agents.md`, including the
  architecture decision records, and the `examples/` directory (the production
  fixture moved to `tests/fixtures/`). The README and `--help` are the
  documentation; AGENTS.md states the product boundaries.
- AGENTS.md now owns on-demand read-only acquisition of pull-request evidence;
  servers, webhooks, coordination and provider mutations remain excluded.

## [0.2.0] - 2026-09-05

Bumped in `Cargo.toml` but never tagged or published; its changes are part
of 0.6.0.

### Added
- Container images published on release: `ghcr.io/false-systems/sykli:<tag>`
  (the static binary on scratch) and `<tag>-tools` (Debian slim with `git`
  and `jq`, for CI). `latest` and `tools` move only for non-pre-release tags.
- A Homebrew formula (`sykli.rb`) attached to every release, generated from
  the released tarballs' checksums.
- `docs/install.md`, `CONTRIBUTING.md`, `SECURITY.md`, this changelog.
- `sykli plan` without `--changed` selects the whole graph.
- `sykli verify <receipt>`: checks a receipt against the current tree and
  contract with staged exit codes — 0 verified, 1 the work failed, 2 cannot
  verify, 3 stale tree or inputs, 4 contract drift.
- `inputs_digest` on the receipt subject: declared inputs bind the subject
  beyond the tree OID, so an undeclared input change cannot pass as the same
  evaluation.
- `sykli validate --json`: a `sykli-validate.v1` verdict with `valid`,
  `contract_hash`, and `errors`; exit 1 when invalid.
- The GitHub Action (`uses: false-systems/sykli@<tag>`): installs the release
  matching its ref, evaluates the contract, verifies the receipt, and attaches
  it to the run. See `docs/github-actions.md`.
- `tests/qa/sykli.json`: a second contract that is the QA graph for this
  repository's own changes, run with `sykli run tests/qa/sykli.json`.
- `docs/autonomous-cycle-v0.md`: the composition sykli takes part in, and how
  to run one; sykli itself gains no coordination surface.

### Changed
- Releases build on GitHub-hosted runners for Linux x86_64 and aarch64 (musl,
  static) and macOS x86_64 and aarch64.
- CI runs one job per ref and cancels superseded runs off `main`.

### Fixed
- `sykli run` no longer writes temporary Git objects into the repository's
  object database while materializing the tree: it uses a temporary object
  directory with the repository's objects as alternates.

## [0.1.0] - 2026-08-05

No tag was cut for this version; it is the state of the `main` branch at
commit `f536224`, the bootstrap of the Rust rewrite.

### Added
- The v0 engine slice: parse, validate, execute, local content-addressed
  cache, delta plan (`sykli plan --changed`), and a receipt per run.
- `sykli.lock`: the contract hash pinned so an unexpected contract change
  fails instead of silently changing the graph.
- The Rust SDK: repositories may emit the contract from `sykli.rs`.
- A self-hosted repository gate and `install.sh`, which fetches a tagged
  tarball and checks it against the release's `SHA256SUMS`.

[Unreleased]: https://github.com/false-systems/sykli/commits/main
[0.9.0]: https://github.com/false-systems/sykli/releases/tag/v0.9.0
[0.8.1]: https://github.com/false-systems/sykli/releases/tag/v0.8.1
[0.8.0]: https://github.com/false-systems/sykli/releases/tag/v0.8.0
[0.6.0]: https://github.com/false-systems/sykli/commit/7f0cf67
[0.2.0]: https://github.com/false-systems/sykli/commit/1c4e247
[0.1.0]: https://github.com/false-systems/sykli/commit/f536224
