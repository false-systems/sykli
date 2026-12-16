# tend: check open pull requests without a person driving

For the built-in command see [`sykli tend`](../../docs/reference.md#check-open-pull-requests).
It shares the clone list but keeps separate state, reports lock conflicts
instead of rewriting files, and needs neither this script nor its schedule.
Use one runner at a time; the two locks are independent.

An example, not part of sykli. `tend.sh` looks at every open pull request of
the repositories you name, runs each one's checks and a review, and prints one
line for each saying what it still needs.

**It pushes nothing and lands nothing.** Everything it makes stays in your
clone.

## Try it

```console
$ examples/tend/tend.sh ~/src/probe
probe#1  feature: conflicts with main in: a.txt
probe#2  behind: proof proven, review fine, person not-needed; needs main merged in (judged as merged, locally)
probe#3  broken: proof failed, review none, person not-needed; holds main; log: …/worktrees/probe-broken/.sykli/tend.log
```

This is the output of a real pass over a small repository made for the
purpose; only the log's path is shortened. Run it again and nothing is redone:

```console
$ examples/tend/tend.sh ~/src/probe
probe#1  feature: conflicts with main in: a.txt (as judged before; nothing moved)
…
```

Each line reads:

| Part | Meaning |
| --- | --- |
| `proof` | Whether the repository's own checks (`sykli run sykli.json`) passed. |
| `review` | What `sykli review` said: `fine`, `look` or `blocking`. `none` when the checks failed, since nothing was reviewed. |
| `person` | Whether the change waits for a person's `sykli approve`. |
| `holds main` | The branch already contains the default branch, so what was checked is the pull request's own commit. |
| `needs main merged in` | It does not. What was checked is the branch merged with the default branch, made locally and never pushed. |
| `conflicts with main in:` | That merge does not go through; the pull request was left alone. |
| `log:` | Where to read why, when the checks failed or the review was `blocking`. |
| `not a judgement … to be tried again` | The checks could not run, or no review happened (no reviewer could be started, it was not signed in, it ran out of time). No judgement is remembered, so a later pass tries again; only the time of the attempt is kept (`tried/`), so that the next pass takes the other pull requests first. |

## What it needs

- `git`, `gh` (signed in), `jq`, `sykli` and `toimija` on your `PATH`.
- A reviewer agent that `sykli review` can start: `codex` or `claude`.
- In each repository: a `sykli.json`, an `origin` on GitHub, and `/.toimija/*`
  in `.gitignore`. Without that last one no review can happen, and the line
  says so.

## What one pass does

For each open pull request:

1. Fetches `origin` and makes (or reuses) a worktree of its own for the
   branch, on a local branch named `tend/<branch>`.
2. Merges the default branch in, in that worktree only. If only `sykli.lock`
   conflicts, it pins the contracts again; any other conflict is reported.
3. Runs `tend.json` there: first the repository's checks, then the review.
4. Asks `sykli status --json` where the branch stands and prints the line.

It skips:

- draft pull requests, unless you set `TEND_DRAFTS=1`;
- pull requests from forks;
- a branch that a live `toimija` session has checked out (someone is working
  on it), and says so;
- a pull request it has already judged, until its head or the default branch
  moves.

## Settings

| Variable | Default | What |
| --- | --- | --- |
| `TEND_MAX` | `2` | How many pull requests one pass checks and reviews. Checks can take a quarter of an hour and a review starts an agent, so the rest wait for the next pass, and their lines say so. |
| `TEND_DRAFTS` | `0` | `1` includes drafts. |
| `TEND_REPOS_FILE` | `~/.config/sykli-tend/repos` | The repositories to look at when you name none: one absolute path a line. |
| `TEND_STATE_DIR` | `~/.local/state/sykli-tend` | Where it keeps its lock, the last report (`report`), what it has judged (`done/`) and when it last tried what it could not judge (`tried/`). |
| `TEND_WORKTREES` | `$TEND_STATE_DIR/worktrees` | Where it makes the worktrees. |

To have a pull request judged again, delete its file under
`$TEND_STATE_DIR/done/`. Files and worktrees are named after the branch, with
a short digest of its full name, so `fix/x` and `fix_x` never share one.

`gh` is asked for at most 100 open pull requests in a repository. If it
returns that many, the pass says so and exits 4.

Exit codes:

| Code | Meaning |
| --- | --- |
| 0 | Every open pull request was judged, in this pass or an earlier one. A failed check or a blocking review is still a judgement. |
| 4 | Partial: at least one was left for the next pass, skipped or could not be read. Its line says which. |
| 1 | It could not run (a tool is missing, a folder cannot be made). |
| 2 | Wrong usage. |
| 75 | Another pass is running. |

## What it leaves on disk

One worktree for each pull request branch it judged, with the build output of
that repository's checks. It does not remove them. When a pull request is
closed, remove its worktree with `git worktree remove`.

## Run it on a schedule (macOS)

launchd starts one pass, and the pass exits. Nothing stays running.

1. Copy `systems.false.sykli-tend.plist` to `~/Library/LaunchAgents/`.
2. In the copy, put the absolute path of `tend.sh` and your `PATH`.
3. List your repositories in `~/.config/sykli-tend/repos`.
4. Load it:

```sh
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/systems.false.sykli-tend.plist
```

It then runs every 30 minutes. To run a pass now, or to stop it:

```sh
launchctl kickstart gui/$(id -u)/systems.false.sykli-tend
launchctl bootout gui/$(id -u)/systems.false.sykli-tend
```

The last report is in `~/.local/state/sykli-tend/report`. Everything a pass
printed is in the log file the plist names.

## Why `tend.json` looks the way it does

- **Both tasks have `reuse: false`.** sykli already caches the repository's
  checks by its own rules. The outer tasks must run every time to ask.
- **`USER="$(id -un)"` before the review.** A sykli task gets only `PATH`,
  `HOME` and `TMPDIR`. Without `USER`, `claude` says it is not signed in, and
  there is no review.
- **The review is started with `toimija run`.** sykli starts its reviewer
  without telling anyone. Wrapping the command makes the review show up in
  `toimija sessions` with the role `reviewer`. How sykli starts the reviewer
  itself does not change.
