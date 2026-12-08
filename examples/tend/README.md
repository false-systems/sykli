# tend: prove and review open pull requests without a person driving

An example, not part of sykli: a contract (`tend.json`) and a script
(`tend.sh`) that use `sykli run`, `sykli review` and `sykli status` as they
are. For each open pull request of the repositories you name, one pass:

1. fetches `origin`, and makes (or reuses) a worktree of its own for the
   branch, on a local branch `tend/<branch>`;
2. merges the default branch in, there only. A conflict is reported and the
   pull request is left alone; a conflict in `sykli.lock` alone is settled by
   pinning the contracts again;
3. runs `tend.json` in that worktree: the repository's own gate
   (`sykli run sykli.json`), then `sykli review`, started through
   `toimija run --role reviewer` so that `toimija sessions` shows the review
   while it runs;
4. asks `sykli status --json` where the branch stands and prints one line.

```console
$ examples/tend/tend.sh ~/src/probe
probe#1  feature: conflicts with main in: a.txt
probe#2  behind: proof proven, review fine, person not-needed; needs main merged in (judged as merged, locally)
probe#3  clash: not judged this pass (TEND_MAX=2)
```

Those lines are a real pass over a small repository made for the purpose.
When a review is not `fine` or `look`, or the proof did not pass, the line
ends with the log to read.

**It pushes nothing and lands nothing.** The merge, the receipt and the
review stay in the clone. When the branch already holds the default branch,
the commit judged is the pull request's own head, so the receipt and the
review are the ones a push of it needs. When it does not, the line says the
branch needs the default branch merged in, and what was judged is that merge
as made locally.

## What it needs

- `git`, `gh` (signed in), `jq`, `sykli` and `toimija` on `PATH`.
- A repository with a `sykli.json`, an `origin` on GitHub, and `.toimija/`
  ignored (`/.toimija/*` in `.gitignore`): a review is of a commit with nothing
  beside it, and toimija keeps a session marker in the worktree while the
  reviewer runs.
- A reviewer agent `sykli review` can start (`codex` or `claude`).

## What it leaves alone, and what it remembers

- A draft pull request, unless `TEND_DRAFTS=1`. A pull request from a fork.
- A branch a live `toimija` session has checked out: its line says it was
  passed over.
- A pull request it has judged, until its head or the default branch moves.
  What it remembers is one small file for each branch under
  `$TEND_STATE_DIR/done/` (two lines: the two commits, and the line it
  printed); delete the file to have it judged again.

One pass proves and reviews at most `TEND_MAX` pull requests (default 2): a
proof can take a quarter of an hour and a review starts an agent. The rest
get a line saying so and wait for the next pass.

| Variable | Default | What |
| --- | --- | --- |
| `TEND_MAX` | `2` | Proofs and reviews in one pass. |
| `TEND_DRAFTS` | `0` | `1` judges drafts too. |
| `TEND_REPOS_FILE` | `~/.config/sykli-tend/repos` | Repositories when none are named: one absolute path a line. |
| `TEND_STATE_DIR` | `~/.local/state/sykli-tend` | The lock, the last report (`report`) and what was judged. |
| `TEND_WORKTREES` | `$TEND_STATE_DIR/worktrees` | Where the worktrees are made. |

Exit codes: 0 every open pull request was judged, now or in an earlier pass;
4 partial (one was left for the next pass, passed over or could not be read:
its line says which); 1 it could not run; 2 wrong usage; 75 another pass is
running.

**Bounds.** The worktrees are ordinary git worktrees and are not removed by
this script: one for each open pull request branch judged, each with the
build cache its gate makes. Remove one with `git worktree remove` when its
pull request is closed. `sykli clean` covers their sykli caches once the
worktrees are gone.

## Running it from launchd (macOS)

Nothing here stays running: launchd starts one pass, the pass exits.
`systems.false.sykli-tend.plist` is a template. Copy it to
`~/Library/LaunchAgents/`, put the absolute path of `tend.sh` and your `PATH`
in it, list the repositories in `~/.config/sykli-tend/repos`, then:

```sh
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/systems.false.sykli-tend.plist
launchctl kickstart gui/$(id -u)/systems.false.sykli-tend   # one pass now
launchctl bootout gui/$(id -u)/systems.false.sykli-tend      # stop starting passes
```

The last report is `~/.local/state/sykli-tend/report`; what a pass printed is
in the log file the plist names.

## Why the contract looks the way it does

- **`reuse: false` on both tasks.** The proof inside is cached by sykli's own
  rules; the outer task must run each time to ask.
- **`USER="$(id -un)"` before the reviewer.** A task gets only `PATH`, `HOME`
  and `TMPDIR`. `claude` finds its sign-in through `USER`; without it the
  reviewer says it is not signed in and no review happens (exit 2).
- **`toimija run … -- sykli review`.** sykli starts its reviewer as a session
  of its own, with no agent marker, so nothing lists it. Wrapping the command
  makes the review a session other agents can see, with the role `reviewer`,
  and changes nothing in how the reviewer itself is started.
