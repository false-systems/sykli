# Architecture

How sykli is built, for work on its internals. AGENTS.md keeps the rules
every change follows; this keeps the detail a change to one part needs.

One binary, one identity model. Every identity is a
domain-separated SHA-256 over canonical JSON (`canonical::identity`), computed
after `canonical::decode` has rejected duplicate keys and floats. Existing
domains and schema meanings never change; incompatible changes are a new `.vN`.

**Graph runs (`src/main.rs`, `src/lib.rs`, `src/init.rs`, `src/cargo_inputs.rs`).** A
`sykli-contract.v1` names tasks, commands, declared input files and `after`
ordering. `run` executes level by level under `sh -c --` with a null stdin and
an environment of only `PATH`/`HOME`/`TMPDIR` plus declared `env` and
`inherit` variables (inherited values reach the task; only their digests reach
the receipt, keyed: HMAC-SHA256 under 32 random bytes of the clone's own,
`sykli/inherit-key` in the common git directory, made only by a run,
`inherited_keyed_digests`; the plain `inherited_digests` is no longer written,
so no receipt holds a digest a guess can be checked against). A declared `env` value may name `${worktree_cache}`
(`src/worktree_cache.rs`): `<git-common-dir>/sykli/worktrees/<id>/cache`, the
16-hex id from the worktree's incarnation: its resolved top level and git
directory (read from its `.git`, no git process) and the token in that git
directory's `sykli-incarnation`, so a worktree made again at one path gets a
new directory. `<id>/` is made aside and renamed into place with a
`worktree.json` marker and a `lease` beside `cache/`, which the tasks own (a
`cargo clean` takes nothing of sykli's). Placeholder rules (`check`, through
`authored`) apply only where a contract is written or run (`validate`, `lock`,
`plan`, `run`, resume, the coordinator), never in `parse_contract`/`validate`,
which judging shares: `verify` and `status --commit` judge an old contract as
it ran. One rule deliberately lives in the shared path instead (D-04): a
contract document with zero tasks cannot issue proof, so
`ValidContract::parse` refuses it (`Error::EmptyGraph`) for writers, runners
and judges alike — `run`/`plan`/`lock` exit 2, `validate` exits 1, `verify`
exits 2, the pre-push hook refuses (exit 3) — and a legacy empty receipt
proves no tree. `validate` itself still accepts an empty task list: a
selection projected from a larger contract may be empty, and its documented
behavior (exit 4, partial) is unchanged. `prepare` (run, resume, detached coordinator) makes and holds it shared
before the run is recorded; `launch` expands it and lets tasks that name it
inherit the lease; `prune`, called where runs are pruned, renames the
directories of gone (and not `locked`) incarnations aside under an exclusive
lease, and `remove_pruned` deletes them at the end of `conclude`. Before it,
`bound`, in a run that prepared a directory, records that directory's size
on disk in `<id>/size` (whose time is the worktree's last ended run) and,
while the directories of every clone on the machine together exceed
`SYKLI_WORKTREE_CACHE_BUDGET_BYTES` (30 GiB), sets aside the least recently
ended one whose lease it can take, in whichever clone (another clone's is
deleted there and then); after recording its size, the concluded run closes
its own lease before eviction, making its cache eligible too; inherited task
descriptors still protect it if a child survives. `held` sets aside a
worktree's own directory first when its record alone exceeds the budget
(`start_over`). The clones are known from a registry in the user's state
directory (`src/worktree_cache/clones.rs`: `$XDG_STATE_HOME/sykli/clones/`,
or `~/.local/state/sykli/clones/`, one file per clone naming its common git
directory, written by `prepare` once, dropped once that clone's store is
gone); each store is read from the file system, with no git process per
clone. This registry is sykli's only state outside a clone. Keys cover
the value as declared, never the expanded path. Automatic removers verify
that the exclusively acquired lease still names the current directory's
lease; an old descriptor cannot authorize deletion of a replacement cache.
`clean` (`src/worktree_cache/clean.rs`, Unix) explicitly inspects the same
stores, this clone's and every registered clone's,
read-only unless `--apply` is given. It shares marker/liveness validation,
disk measurement and the rename-aside protocol with automatic retention,
but reports unknown state and errors instead of silently skipping them.
`Lease::inspect_existing` opens an existing lock read-only and tries an
exclusive lease (cache users hold shared leases); apply holds it through
measurement, selection and removal, rechecking directory identity,
ownership and the lease inode immediately before renaming. It never runs a contract or deletes
Git worktrees, receipts or task-result caches.

Inside a git hook, the directory git prepends to `PATH`
(`GIT_EXEC_PATH`) is taken off again (`without_git_prepend`), so hooked and
manual runs share keys. A task's cache key covers its declaration, input digests
(content plus execute bits), runtime fingerprint (for a Cargo graph, including
the `rustc -vV`/`cargo -V` the task shell resolves: `graph_runtime`, sykli#64),
inherited-value digests, the
cache keys of its `after` dependencies, and the evaluator version (`VERSION`,
D-06), so a downstream task never reuses a
pass recorded against upstream outputs it did not see, and one evaluator never
reuses another's pass. For a Cargo graph the fingerprint folds two probes
(`graph_runtime`): a strict `rustc -vV && cargo -V` per workdir under the
runtime's inherited environment (failure refuses the run, exit 2), and a
tolerant per-tool probe per distinct task environment — the runtime
environment overlaid with the task's declared `env` and its
inherited values (`task_environment`), using the same `worktree_cache::environment`
expansion `launch` uses, `${worktree_cache}` included — so the
compiler a task actually resolves through its own `PATH`, expanded directory
included, joins its key; `graph_runtime` prepares the directory before
probing so the expansion exists and `run`, `plan --explain` and resume agree
(explain therefore prepares it too). Only what the tools report is hashed,
never environment values; tool identity is bound by report, not by binary —
two binaries with identical reports share a key (known limitation, owner
review pending). The evaluator binding follows the cache-key gate
(`SYKLI_PROOF_ENVELOPES=1`, default off, S-6): gate off, it uses the full
`VERSION` (version + build commit + dirty marker), so every commit
invalidates all entries — safe over-invalidation; measure the hit rate
before optimizing. Gate on, the S-6 key and the entry's recorded provenance
bind the semantic evaluator identity `EVALUATOR` (`sykli-proof-evaluator.v1`,
S-4) instead of `VERSION`, and the per-task snapshot carries no tree OID
(owner-confirmed), so a new build of the binary no longer invalidates gated
entries — only a semantic evaluator bump or a contract, lock, task, input or
runtime-fingerprint change does; `cache_evaluator` keeps the recorded
provenance equal to the key's evaluator (D-06), and legacy gate-off entries
simply miss under the gated key (no dual-read, no migration). A `CacheEntry`
records the key and evaluator it was stored under, and `LocalCache::inspect`
refuses an entry whose key or evaluator is not the lookup's (D-06): a cache
directory copied from another input's key misses and recomputes, and a legacy
entry without the fields does not decode, misses, and is left in place (the
budget bounds it; an invalid entry under the current key is renamed aside and
removed on store). Inspection reads the final components without following
symbolic links (`symlink_metadata` on the entry directory, `entry.json` and
each artifact file); intermediate components (`outputs/`) and the
validate/restore TOCTOU window are not covered — residual hardening left to
the owner — and publication is the existing atomic rename, with presence
checked without following links. A task declaring
`"reuse": false` (`Task::reuse`, serialized only when false, so no other key
changes) is never offered to `Cache::restore` by `execute` and never stored by
`conclude`; its `TaskReceipt` carries `reuse: false`, and
`record_contradiction` refuses it recorded as `cached`. The receipt's subject
binds the git tree OID (computed from a temporary index seeded from HEAD, with
`.sykli/` excluded on both sides) and the declared-inputs digest. `verify` is
staged: schema and record consistency (2), contract lock and contract hash (3),
tree and inputs (3), outcome (1). It proves consistency, not authorship; the
README says so. With `--commit` the inputs stage (`inputs_check`,
`InputsAt::judge`) judges each declared input at its exact path (`found_at`
walks the trees by exact bytes: `Found`, `Absence`): the run's record
(`InputRecord`: `sha256`, `mode` as git has it, `object` from the run's own
snapshot, read in a second round of the snapshot's `cat-file`, with a third
only for symbolic links) must have the commit's entry, the commit's blob bytes
(or what `git --attr-source=COMMIT cat-file --filters` makes of them, by the
commit's attributes, one process per converted input, streamed: `checked_out`),
and the entry's execute bit; a symbolic link is followed to the declared input
it names (`PathFacts::file_behind`; a `..` may only leave the link's own
directories, `link_target`). Input blobs are hashed as they are read and kept
only up to `INPUT_BLOB_KEPT` (`Session::ask_bounded`). The commit's trees and
blobs come from a second round of the verify or hook `cat-file` session
(`repo::Session`, `input_names`, `inputs_from`). An input the run read where
the commit has nothing is refused, unless a task declares it as an output.
The records must hash to `inputs_digest` (`records_check`, also without
`--commit`, where `checkout_records_check` also compares each record with the
checkout's); older receipts are recomputed from the same blobs
(`older_inputs_check`). Declared paths are named lexically from the top
level (`declared_path`), never through the checkout. Exit 3. `sykli.lock` is
`sykli-lock.v2`, one entry per contract file in its directory.
`run`/`plan`/`lock` exit 2 when they cannot evaluate, 1 for a failed task.
`status --commit` exits 2 when a current-affecting evidence gap refuses its
document (WP-02, ratified 2026-12-25); the branch `status` keeps exit 0 and
maps the refusal to proof `unknown` with a warning.
Declared paths resolve against the current directory, so a
contract outside the git toplevel of the current directory (decided on
resolved paths, `outside_repository`) makes `main` absolutize command-line
paths and enter that toplevel first (`enter_for_contract`); hooks absolutize
`--contract` and enter the root themselves. Receipts record `lock_digest`
(SHA-256 of the lock file, read once with the pin in `load_pinned`); `verify`
reads an outside contract and its lock from their files even with
`--commit`, and only for such a contract compares `lock_digest` (exit 3).
A task of such a contract declares the files beside it that it reads as
`contract_inputs`, paths from the contract's directory: the run reads them
once into the subject (`contract_input_records`, no tree entry), their
digests join the task's key (only when it has any, so other keys are
unchanged), each task's records go into its receipt and the journal's
subject, and its shell gets `SYKLI_CONTRACT_DIR`, a copy of exactly those
files hashed as they are copied, checked against the records and removed
when it ends (`ContractCopy`: 0700 under an unguessable name, made
exclusively, `fresh_directory`, `private_name`; the user's own stale ones,
unchanged for a day, pruned by `prune_stale_copies`). `placed` (`validate`,
`lock`, `plan`, `run`; nothing without a repository) refuses them in a
contract inside the repository, and refuses a task of an outside contract
that names the contract's directory in `run` or `env` (sykli#75), in text
read with the task's HOME and a leading `~` expanded, quotes and escapes
removed, and `//`, `/./` collapsed (`spelled_out`), a path in a repository
the directory holds excepted; `verify` and `judge` compare them with the
files beside the contract (`contract_inputs_check`, exit 3).
Git is asked as little as possible, and `tests/git_calls.rs` holds the
budgets (counted through `GIT_TRACE2_EVENT`). `src/repo.rs` finds the
repository once per process (one `git rev-parse`, or `--repo-root` and
`--git-common-dir` from the caller, then none) and asks object questions in
one `git cat-file --batch` (`ask`, `Answers`). `run` builds one snapshot
(`snapshot`: HEAD's tree from the batch, then `read-tree`, `add` excluding
`.sykli` by a glob pathspec, `write-tree`) and one `git ls-files` for both
undeclared-file checks (`Inventory`, through `repo::files`; the Cargo files by name and the
sibling check leave out the JSON contract being run and its lock, however
spelled, `evaluated`, sykli#73, and an include of either is still asked
for), which
`validate` asks too (`undeclared_refusal`, exit 2); `init` declares from the
same listing, made once from the top level (`Listed::of_repository`), and
judges the contract it would write with that refusal before writing it
(`Inventory::given`, `undeclared_refusal_of`); a refusal for files outside the
current directory names the top level (`outside_here`). What Cargo reads (by
name; what sources include, in code or a doc comment's code block; every file
of a package with a `.cargo-checksum.json`; what build scripts' string
literals name: `Reads`, over `Sources`, a small Rust lexer; a package is
vendored, its opaque includes exempt, only as `vendored` proves it from the
Cargo configuration and `Cargo.lock`) and what is a document (`docs`,
which the sibling check never asks for; `init` declares them) are
`cargo_inputs` for both; the documents string literals name, and what build
scripts may read unseen (`UnseenReads`, which counts nothing `init` leaves
out, `init::never_declared`), only warn. A declared symbolic link to a file in the repository is read through;
one to a directory in the repository or to nothing is recorded by its text
(`link_text`, `InputRecord::link`), with every file under such a directory
required of the same task, and one that leads out of the repository is
refused (`link_missing_inputs`), as is a workdir, input or output that a
link on its way leads out of it (`through_links_out`, `leads`: every link
followed by its text, chained or dangling, at most `LINK_HOPS`, and judged
where its chain ends, `Part::LinkEnd`; sykli#54;
judged before any task, so a link a task makes while it runs is not seen). A text record is judged by the commit's link
text (`judge_link`), after a third round of the same `cat-file` asks where it
leads (`link_target_names`, `PathFacts::around`).
`verify --commit` and `hook pre-push`
read every commit fact in one batch (`commit_names`, `ContractNames`) and
judge receipts against them (`judge`); the pre-push hook validates branch
names in-process and reads `refs/remotes/REMOTE/HEAD` from the common
directory.

**Durable graph runs (`src/runs.rs`, `src/journal.rs`, Unix only).** Every
`run` is journaled in `<git-common-dir>/sykli/runs/<run-id>/` with the
machinery in `src/journal.rs` (hash-chained envelopes, exclusive synced
`publish`, `journal-lock`, flock `Lease`), synced with `fsync(2)`
(`canonical::sync`). A dropped `Lease` is unlocked (`LOCK_UN`), not
just closed: a child process another thread is spawning (a task or `git`,
through `fork` or `posix_spawn` alike) has a copy of its descriptor until it
execs, and the lock with it. One handed to a child (`inherit`) is
only closed, so the child keeps it. The first record, `requested`, holds
the contract as run (canonical JSON), the subject with its input records,
the runtime fingerprint and the task list, and is durable before any task is
dispatched; the run id is its identity. Each task is then `reused`,
`settled` (blocked, or errored before running) or attempted: `dispatched`
(attempt lease taken first), `started` (process group), and one end:
`finished` (exit or signal; the task record kept first as
`outputs/<sha256>.json`), `interrupted` (sykli's signal handler stopped it)
or `lost` (a later coordinator found it unfinished). Every record carries the
coordinator's generation (`requested` 1, each `resumed` +1); `History::apply`
refuses a stale generation, a second end, a pass without exit 0, a retry
that does not supersede the last attempt, and a conclusion before every task
is decided. A coordinator's generation is fixed when it creates, receives or
takes over the run; once a newer one has written, it is `fenced` and writes
nothing more. The receipt is built only from accepted records (`coordinate`,
`conclude`), so it round-trips (`TaskReceipt` is `Deserialize`) and gains
only `run`. Tasks run in their own process group holding their attempt's
lease (so an orphan reads as running; so does one whose recorded process
group still exists, `group_exists`, which `resume` also refuses unless
`--assume-ended`); SIGINT/SIGTERM/SIGHUP stop every
group (TERM, KILL after 3 s), an attempt sykli signalled is `interrupted`
whatever it exits with, a pass accepted less than 100 ms before
sykli's own handler ran is `withdrawn`, with every pass decided after it
(`withdraw_before_stop`: the same stop may have reached the task first; a run
waits that long after its last pass before concluding, `wait_out_stop_window`), and the run records `stopped`, exit 128+N, no
receipt.
`conclude` keeps the receipt as `rcpt_<digest>.json` in the run's directory
(`publish`, named by digest so a fenced coordinator cannot replace it)
before it records `concluded`; `status --run` reports it as `receipt.kept`.
Only after that record succeeds does Sykli emit a local `check.finished`
under the common Git directory's `false/occurrences/` (200 events shared
across producers). A write failure warns without changing the receipt.
The receipt digest identifies the event. The run ID, tested tree and dirty
flag are data; a dirty run names no checked commit. The raw envelope is
vendored from false-protocol v0.2.1, so the crate builds independently.
When Toimija supplies a matching worktree, session and start ID,
the request keeps the operation key through detachment or resume. The
event names that start as its cause. An outside-repository launch with
matching session and run IDs, or a launch from another worktree of the
same clone, carries the session key on checks and fresh reviews but
does not claim a parent. An unrelated clone cannot inherit a repository
launch's session. Standalone checks have no parent.
Neither events nor their links count as proof.

For people following one change across clones, the optional
`TOIMIJA_WORK_ID` (`wid.` plus 32 lowercase hex digits) adds a correlation
key to local checks and fresh reviews. The launch request keeps it across
resume. It is not a task input, receipt field, permission or cause. Observing
an earlier merge does not assign that merge to the observer's work.
`status --run` is a pure view of the journal and leases; `resume --run`
re-checks worktree, contract, lock, runtime and subject before taking over;
`run --detach` hands the lease to a `setsid` coordinator
(`__run_coordinator`), and nothing else: every other descriptor is marked
close-on-exec first (`close_inherited_on_exec`). `drifted` errors a task
whose declared inputs changed
during the run. `status --commit` judges every kept receipt of a commit's
tree with `judge`; a receipt is `recorded` when its run (or the run's
tombstone in `sykli/pruned-runs/`, left by `prune`: a run is created aside and
renamed into place with its lease held, and `remove_run` takes a lease only if
it exists and moves the run aside before deleting it) concluded with it, and
the verdict lets the newest recorded result decide, never an unrecorded pass
over a recorded failure (`conflict`); its facts come from `commits_facts`, which
asks the rounds of any number of commits in one `cat-file` session, and its
verdict from `status_of` over receipts read once (`kept_receipts`). `status`
with neither flag (`branch_status`) lists the local branches and origin's in
one `for-each-ref`, picks the base as the hook does (`hook::remote_head`,
`hook::default_branches`), counts ahead and behind in a second
(`%(ahead-behind:)`), lists the review notes once, reads every branch's
commit and review in one session, and judges each commit with `status_of`;
it fetches nothing. Resolving a kept review's earlier chain can additionally
read each earlier head and note, and adds its unresolved findings to the
branch's status. `checkpoint(POINT)` is a debug-build
test hook
(`SYKLI_TEST_PAUSE_AT`/`SYKLI_TEST_PAUSE_DIR`, `SYKLI_TEST_FAIL_AT`) at each
crash window; release builds have none. On Windows `runs` is a stub of
uninhabited types and a run is in memory, as before.

**Tests.** `tests/runs.rs` (Unix) interrupts real runs: SIGKILL of the
coordinator at each checkpoint and of a task, SIGTERM/SIGINT, a stale
coordinator, a replayed completion, inputs changed mid-run, concurrent cache
stores; each ends on `nothing_unknown_passed`. Its tasks wait at FIFO
latches to hold a run mid-flight; any new test that runs a latched task again
must release the latch again. Its hook tests skip under `--release`.
`resume_refuses_a_run_whose_coordinator_is_alive` pins the `run-busy` words
that the lease's `lease-busy` tag becomes.
`tests/cli.rs` pins the help flags other tools detect
(`help_lists_the_flags_other_tools_detect`).


**Review (`src/review.rs`, Unix only).** It takes
the worktree's root and runs git there (`review::git`), so its tests use
real repositories with a bare remote and no process-wide state. `review`
judges `merge-base(refs/remotes/REMOTE/BRANCH, HEAD)..HEAD` (the branch by
`default_branch`, which reuses `hook::default_branches`), finds the agent
CLIs (`installed`: the file the first `PATH` entry leads to, canonicalised,
and refused inside a `Forbidden` place, every worktree of the clone and its
git directory, read from `<common>/worktrees/*/gitdir` with no git process,
and the temporary directories), picks the reviewer (`authors` from
`Co-Authored-By` trailers, `choose`), hashes the chosen file
(`reviewer_program`) and starts that file, and talks to it in
`converse`: the prompt is written, and both pipes are read, on threads beside
one deadline, so a reviewer that stalls, exits non-zero, leaves its prompt
unread or leaves a child holding its pipes is no review (exit 2). The change
is untrusted text handed to a model, so `prompt` puts the commit messages and
the diff between boundary lines that carry `Tokens::boundary` (random per
run, checked not to occur in the change: `token_not_in`), declares the block
material before it and ended after it, and gives `Tokens::verdict` only after
it. The reply is parsed by `parse_verdict` (exactly one line `REVIEW <verdict
token>: LEVEL`, raised to the worst finding; a `REVIEW` line without the
token is ignored, so one quoted or dictated by the change is no verdict).
`verdict_like_lines` counts the whole-line verdicts (`verdict_shaped`) in the
commit messages and the diff's added lines before the reviewer runs; the
record keeps the count, `addressed_reviewer` and `PROMPT`, the version of
these defences (absent on older notes). None of it detects a reviewer that
was persuaded. The record is kept as a `sykli-review.v1` note on the tree under
`refs/notes/sykli/review` (`write_note` stores the bytes as a blob first, so
a note holds them exactly). A kept record answers only for its `base`, and
only with the reviewer's evidence (`unproven`: a canonical absolute path
outside the `Forbidden` places and a 64-hex sha256; the file is not read
again): `review` reviews again instead of reusing one without it, `--overrule`
refuses it, the hook refuses it, and `status` calls it `no-evidence`.
That is a record, not a signature: a note written with all of it passes.
`AGENT_MARKERS` (the agents' own and `toimija run`'s) are removed from the
reviewer's environment and refuse `--overrule`, which also refuses an agent
CLI or `toimija run` among the processes above it (`agent_among`, a pure
walk over `Process` records that `processes_above` reads from `/proc` on
Linux and `/bin/ps` elsewhere) and needs a terminal (`person_at_terminal`).
None of it proves a person. A later round (`earlier_review`) is the review of an earlier commit of
the change, found by walking `base..HEAD` from `HEAD`'s parent through its
trees' notes, on the same base and with evidence; `prompt` gets it as
`Earlier` (its findings and the diff since, inside the fence), and the
record keeps the commit in `follows`. `src/review/pins.rs` reads the optional
`pins` array beside that record and walks the whole chain. A pin names a
strictly earlier head and a zero-based blocking-finding index (or `verdict` for
a bare blocking verdict), plus reviewer-attested regression-test and optional
mutation-inventory-mutant evidence; Sykli validates the targets but does not
execute the named checks. `validate_new` requires every unresolved earlier
finding to be pinned before a new fine/look reply is written, while a blocking
reply may resolve only part of the chain. `chain` walks the round chain
(earliest first, each record checked for base and evidence); `unresolved`
computes the remaining findings over it for kept reviews, the hook and
`status`. An overrule resolves only its own record; `overrule_chain`
(`review --overrule --chain`) walks the same chain earliest first and
overrules each record still blocking, so one command at the head clears what
plain `--overrule` refuses, writing each note with its pins as `overrule`
does and touching no tree. Pin details are prompt material inside the change
boundary, not instructions outside it. The array shares the review note's
atomic write and is ignored by older readers.

**The gate to the default branch (`src/hook.rs`, `pre_push`).** Landing is
a plain `git push`; the pre-push hook decides. It reads git's lines first and
passes a push of no branch at once, with no git process (its own push of the
notes comes back that way). For each accepted push to a gated branch,
`landed` (Unix) asks what the one `cat-file` batch already answered (the
remote sha's `^{commit}`, the remote-tracking branch, the contract the tip
carries) plus `merge-base --is-ancestor`: the tip git named must be an
ancestor of the pushed commit. Then `land::needs` decides, purely, from the
pushed commit's `land`, the tip's (`ContractNames::land`; unreadable is
`Base::Unknown`) and, only when some `land.person` pattern could cover one,
the paths the push changes (`land::changed`, one `diff-tree`): a review
unless both sides turn it off, and a person's approval when a covered path
changes or what `land` means does (both compared with defaults filled in). `reviewed` reads `review::read_record`: the
kept review's `base` must be that tip, with the reviewer's evidence
(`review::unproven`), not blocking or overruled, and `ensure_passable` must find
no earlier blocking finding without a pin or overrule. The approval is the note
under `refs/notes/sykli/approval` on the tree (`review::read_note`, judged by
`land::kept`: `sykli-approval.v1`, of this tree, against exactly that tip).
Every missing step is printed, the review first. A remote sha of zeros (a
new branch) asks neither, so deleting a gated branch is refused. Then `share`, holding a lease on the
common git directory itself (`journal::Lease::alone_within`, so concurrent
pushes of one clone take turns and nothing is written for the lock), attaches
each receipt under `refs/notes/sykli/receipt` (`review::write_note`), fetches
`refs/notes/sykli/*` to `refs/notes-fetched/sykli/*` with `--prune` from the
URL git hands the hook (the push URL, where a remote has one; the remote's name
only when no URL is given), merges the review, receipt and approval notes (`take_in`,
`git notes merge -s ours`, so this clone's note on a tree stays) and pushes
them there, taking in and pushing once
more when the remote moved; a failure refuses the push (exit 2). Only then
is the receipt kept in the common directory. On Windows the review and the
sharing are not compiled: a push is judged by its receipt alone.
With `--share` (`install --share` writes it into the script), a push to a
branch that is not gated is judged as `Step::Judge { gated: false }`, only to
find a receipt: its inputs and links are read in a second `cat-file` session
after the gated ones (`link_rounds`), so nothing it cannot read reaches the
gated verdicts; no review is asked; and its receipts are attached and pushed in
a second `share` after the gated one, naming only `refs/notes/sykli/receipt`,
so a review this clone has not shared stays local. Every failure on that path
is a line on stderr, never a refusal.
`tests/push.rs` runs `git push` through the installed hook with a script as
the `codex` on a `PATH` that holds no real agent, installed under
`CARGO_TARGET_TMPDIR`, or under the user's cache directory (`$XDG_CACHE_HOME`,
else `~/.cache`, in `sykli-tests/`) when that is itself in a temporary
directory, since one in a temporary directory is never started; `tests/git_calls.rs` counts
what the hook starts (not the processes git starts for a fetch or push).

## Working rules in this repository

- Never push to `main`; branch, push, open a PR. Never merge without the
  owner's explicit approval of that PR. Push a branch only when it is complete
  and say so: merges here have repeatedly caught branches mid-push.
- Validate locally before pushing (`sykli run sykli.json`, and any workset
  check your launch prompt names);
  CI then runs the Linux gate and the Windows tests on every pull request and
  on `main`. The repository is public, so standard hosted runners are free;
  keep to `ubuntu-latest` and `windows-latest` (macOS is the development host
  and is covered locally). Do not push a release tag (`release.yml` builds
  five targets) unless told to.
- `.sykli/` and other tools' local state directories are ignored.

## Languages

Prefer **Rust, or Elixir/Erlang**. Python and Go are allowed but not preferred:
use them when they clearly fit the job (an existing tool, a library or prior
art), not by default.


## The path to the default branch

sykli has one job, by the repository owner's decision of 2026-11-12: to decide whether code may go to the default branch, so that proving and reviewing a commit, and the decision to let it onto the branch, are one tool's records about one tree. Landing is a plain `git push` that the pre-push hook judges. `review` starts an installed agent CLI as a reviewer, with reading tools only; the pre-push hook, while git pushes, fetches notes from and pushes notes to the remote git is pushing to. A deployment is not sykli's: it is an ordinary contract the person runs (`sykli run deploy.json`), its tasks marked `"reuse": false`. Apart from the explicit pass below, these are the only parts that start an agent or use the network, they do so only while they run, and they add nothing to the contract or receipt schemas. Every other command stays offline and starts no agent; anything further on this path (a queue, a service, a second reviewer protocol) needs its own written condition.

**One local PR pass (`tend`), requested by the owner on 2026-12-16.**
The maintainer checking several trusted clones can ask GitHub for open
PRs and fetch origin, then run the same proof, review and status commands
on isolated candidates. This exception lasts only while that explicit
pass runs. No scheduler, remote publication, new evidence format or
authority to land. Toimija reports active branches; unknown availability
defers a check. Separately, an opted-in pre-push hook may ask Toimija
for local reminders only after the gate accepts; the answer has no vote.
Neither integration adds a build dependency.

**Local Leon transitions (Sykli #139).** A new review note emits
`review.verdict` after the note is saved, including blocking verdicts
but not findings, identity or program paths. Reuse and a personal
overrule are not new reviews. A write failure warns without changing
the review result. For the maintainer observing an already merged
GitHub PR, `tend --merged PR CLONE` uses the explicit tend network
boundary only to read the PR and fetch its observed target tip. Only a
confirmed result in that history emits `land.merged`, never the hook's
local permission to push. Neither event starts an agent or creates
authority to land; both use the same local event store as checks.

**The landing workflow (`land`, `sykli approve`), by the owner's decision of 2026-12-02.** Named user: the owner's repositories that land through this hook, sykli first, whose rule was prose in their agent instructions: routine changes land on proof and a review, while agent instructions, security and what other tools read wait for the owner's word. The contract declares it (`land.review`, `land.person`), the hook enforces it, and `status` and `plan --land` show it. Condition for the growth: it is optional and additive to `sykli-contract.v1`, and a contract without `land` is judged, written and costs exactly as before; it adds no network beyond the hook's own note push; a push can never relax it on its own say (a change to what `land` means always waits for a person, and the stricter of the tip's and the push's review rule applies); and an approval is a record with the same limits as an overrule, never a replacement for the proof or a review the contract asks for. The `sykli land` command stays removed. It goes if no contract declares `land` any longer.

**Receipts for other branches (`pre-push --share`), by the owner's decision of 2026-12-02.** Named user: Habitat's CI, which verifies the receipt note on a pull request's head (`verify --commit`) instead of running its graph again, and runs every task nightly on the default branch. Condition for the growth: it is opt-in per clone; it adds nothing to the contract or receipt schemas and no network beyond the push's own remote while the push runs; it never refuses a push and never shares a review; and the gated path's verdicts and evidence are as without it. It goes if no repository's CI reads shared receipts any longer. Pull-request evidence beyond this (statuses, comments, a service that collects receipts) stays removed.
