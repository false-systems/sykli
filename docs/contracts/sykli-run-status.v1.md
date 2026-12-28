# Contract: `sykli-run-status.v1`

> **Status:** spec + golden fixture, 28 December 2026 (WP-12-S companion). Emitter: `sykli status
> --run ID --json` (Linux and macOS). Consumer: `leon` (live view) — the only cross-tool consumer
> found; leon **rejects** `sykli-run-status.v2`, and no v2 exists, so any v2 needs a coordinated
> consumer change. Both sides should test against
> [the fixture](../../fixtures/sykli-run-status.v1.fixture.json); sykli's own gate runs the check in
> `tests/contracts.rs`.

The fixture captures `sykli status --run 2415d9f5… --json` from sykli 0.9.0 (`6de7edc`) in a
scratch repository, after a two-task gate run (`lint`, then `test` after it) completed with both
tasks passed. Absolute path prefixes are replaced with `/path/to/repo`; the real document names
the repository's own paths in the file system's spelling. This is a wire example, not a record of
any later run.

The document answers: **what is this run's state, and what did it record?** Status reads the
journal and its locks, runs no git once the repository is known, and writes nothing.

## Top-level fields

| Field | Type | Meaning |
| --- | --- | --- |
| `schema` | string | always `sykli-run-status.v1` |
| `run` | string | the run id |
| `state` | string | see below |
| `generation` | number | the coordinator generation; each coordinator that takes a run over opens a new one |
| `coordinator_live` | bool | whether the run's coordinator still holds its lease — the coordinator only, not its attempts: an orphaned attempt may still be running (its own lease), and the run's `state` is then `lost` while that attempt's task says `running` |
| `requested_at_ms` | number | when the run was requested |
| `contract` | string | the contract path as the run recorded it |
| `contract_digest` | string | the contract's canonical hash the run ran under |
| `lock_digest` | string \| null | the lock's digest, when the run was locked |
| `subject` | object | what ran: `{"tree", "commit", "dirty", "head_tree", "head_commit", "inputs_digest", "repository"}` — `commit` is null when the tree was dirty; `tree` is the tree that actually ran, not necessarily HEAD's |
| `tasks` | array | one entry per contract task, in contract order |
| `receipt` | object \| null | null until the run concludes; then `{"path", "digest", "present", "kept": {"path", "present"}}` |
| `outcome` | string \| null | the run's outcome once concluded (`passed`, `failed`, `errored`, `cached`, `blocked`, `partial`) |
| `stopped` | object \| null | `{"signal", "reason"}` when the run was interrupted |
| `through_sequence` | number | how many journal records were read |
| `trust` | string | what the document establishes: `trusted-local-coordinator-and-journal; no authenticity claim` |

### `state`

| Wire value | Meaning |
| --- | --- |
| `requested` | the coordinator is alive and no task has dispatched yet |
| `running` | the coordinator is alive and at least one task has dispatched |
| `completed` | the run concluded and its receipt was written durably |
| `interrupted` | the run was stopped by a signal |
| `lost` | the coordinator ended without concluding the run; an orphaned attempt may still be running |
| `unreadable` | the journal does not load. **Never emitted by `status --run` itself** — that command errors instead (see below). In a commit-status document it appears as a `runs[]` entry state whenever the document is emitted and the tree has an unreadable run. In an emitted **v1** document that means the gap is historical — superseded by a newer complete readable run of the same tree and contract — or the run ran under **another contract**: the gap walk is contract-scoped, so such a run creates no gap for the evaluated contract and is listed without supersession. A current-affecting unreadable journal of the evaluated contract refuses the v1 document (exit 2) instead of emitting one; the shadow **v2** projector emits verdict `unknown` with the gaps instead (see the v2 draft spec). The projected `runs[]` entry carries no `error` field; a refusal message names the run and the record |

`status --run` never emits an empty or partial document for a run it cannot
read: it exits 2 and, with `--json`, prints the JSON diagnostic
`{"code": 2, "message": "error", "cause": "…"}` on stderr (plain text without
`--json`). The `cause` names what happened: a run this clone never kept answers
`unknown run <id>`; a run removed by the run budget answers from its tombstone
(`sykli/pruned-runs/`), saying what it was (`run <id> was pruned: it was
<state>…`); a run whose journal does not load names the record that failed.

## Task entries

| Field | Type | Meaning |
| --- | --- | --- |
| `name` | string | the task name |
| `state` | string | `pending`, `running`, or the deciding outcome: `passed`, `failed`, `errored`, `cached`, `blocked`, `partial`, `interrupted`, `lost` |
| `attempts` | array | every attempt, oldest first — see below |
| `reused` | object | present only when the task was decided from the cache without an attempt: `{"provenance": "<receipt record name>"}` |

## Attempt entries

| Field | Type | Meaning |
| --- | --- | --- |
| `id` | string | the attempt id |
| `started` | number \| null | when it began (ms) |
| `finished` | number \| null | when it ended (ms) |
| `exit` | number \| null | the exit code |
| `signal` | number \| null | the signal it ended with, when it did |
| `outcome` | string \| null | `passed`, `failed`, `errored`, `cached`, `blocked`, `partial`, `interrupted`, `lost`; null while it runs. A withdrawn pass reads `interrupted` |
| `stopped_by` | number \| null | the signal that interrupted it, when interrupted |
| `supersedes` | string \| null | the attempt id this one retries |
| `generation` | number | the coordinator generation that ran it |
| `process_group` | number \| null | its process group id, when started |
| `recorded` | bool | whether its end is recorded |
| `withdrawn` | bool | whether its accepted pass was withdrawn (a stop may have caused it) |
| `reason` | string \| null | why it was lost, or why its pass was withdrawn |

## The receipt and its kept copy

`receipt.path` is the receipt as the run wrote it (`.sykli/receipts/rcpt_<sha256>.json`), in the
file system's spelling however the repository was named; `present` says whether it is still
there. `receipt.kept` is the copy the run wrote durably in its own directory, in the Git common
directory at `sykli/runs/<run-id>/rcpt_<sha256>.json`, **before** the run was recorded completed.
The copy outlives the worktree that ran the run: after a disposable checkout is removed,
`status --run` from any other worktree of the clone still names it, `verify KEPT --commit REV`
judges it, and `status --commit` counts it. It goes when the run is pruned.

## Rules a consumer relies on

1. Nothing is written and no git runs once the repository is known; the document is a read of
   the journal and its locks.
2. A missing piece is `null`, never guessed and never zero.
3. A consumer that does not understand a `state` or outcome token must say so, never render it
   as green.
4. The journal is local and unsigned, trusted like the receipts, and claims no authenticity
   (`trust` says exactly this).

## Read scope (OQ-7)

`receipt.path` and `receipt.kept.path` name files in **sykli's private receipt store**:
`.sykli/receipt.json`, `.sykli/receipts/`, and the Git common directory's `sykli/receipts/` and
`sykli/runs/<run-id>/` (sykli `src/status.rs` `kept_receipt_paths`; `src/runs.rs`). Per the
owner's OQ-7 answer (register all listed reads), the verified cross-boundary read of that store
is registered here: **toimija reads sykli's receipt files directly**, at the paths the
commit-status document names in `current[].receipt` (toimija `src/graph.rs:897-908` reads each
file; `:917-930` selects them by `judgement == "verified"` and `started_at_ms`) — register E-03,
edge index row 21. Sykli's own `verify` and pre-push hook also read receipts. **Every other
consumer reaches receipts only through the status documents** (E-02…E-05); the run-status
document itself is read by leon's live view, which rejects any v2.
