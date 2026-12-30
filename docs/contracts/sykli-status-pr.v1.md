# Contract: `sykli-status-pr.v1`

> **Status:** spec + golden fixture, 29 December 2026 (WP-13 slice 1 fold-in, owner word
> 2026-12-29: "PR context for agents"). Emitter: `sykli status --pr N --json` (Linux and macOS;
> the command is read-only). Consumers: `toimija` (graph, pending) and any agent that can run
> `gh`. Both sides should test against [the fixture](../../fixtures/sykli-status-pr.v1.fixture.json);
> sykli's own gate runs the check in `tests/contracts.rs` and the hermetic emitter tests in
> `tests/pr.rs`. The verdict comment this document's sister contract describes is
> [sykli-verdict-comment.v1](sykli-verdict-comment.v1.md).

The fixture captures `sykli status --pr 332 --json` from a hermetic world (a bare origin, a
fake `gh`, a fake reviewer): a fine review published on the head tree, a passing run of the
head (gate `proven` with its receipt), CI `pending`, so `missing` lists `ci`. It is a wire
example, not a status of any real pull request.

The document answers: **where does one open pull request stand toward landing, as this clone
and one bounded `gh` read can tell?**

## Read scope — what the command reads, and what it never does

`sykli status --pr N --json` is **read-only**:

- It **fetches nothing** and writes nothing: no refs, no notes, no comments, no pushes. Head
  and base are resolved through bounded `gh` reads (`gh pr view N --json …`; the head tree
  git-natively when the head commit is in this clone, else one bounded
  `gh api repos/OWNER/REPO/git/commits/HEAD` read, owner and repository built from the
  pinned slug below, never from an answer `gh` gave). CI is one bounded
  `gh api …/check-runs` read. `gh api` takes no `--repo` (the installed gh
  rejects the flag); the repository is named in the endpoint instead. Git reads run with
  `GIT_NO_LAZY_FETCH=1`, so a partial clone cannot silently fetch missing objects into its
  object database on a read: what is not local reads `unknown` or fails said, never fetched.
  A partial clone on a git older than 2.45 (which ignores that variable) is refused outright.
- The command enters the repository root before reading, so it judges the same contract and
  the same receipts from any subdirectory it is invoked from.
- The review is read from this clone's `refs/notes/sykli/review` **and from no other ref**
  (sykli-review.v1 rule 5), as last fetched: a clone that has not fetched notes reads
  `unknown`, never `unreviewed`. Fetch notes first to see reviews published since.
- The gate is judged from this clone's kept receipts, as `sykli status --commit` judges them;
  a head commit this clone does not have cannot be judged and reads `unknown`.
- The owner's word is judged from the head and base commits' contracts and this clone's
  `refs/notes/sykli/approval` when both commits are here; otherwise it cannot be judged.

Every subprocess is bounded (timeout, output cap, kill and reap on timeout); a read that fails
maps to `unknown` with a `warnings` entry, never to a guessed value.

## Top-level fields

| Field | Type | Meaning |
| --- | --- | --- |
| `schema` | string | always `sykli-status-pr.v1` |
| `pr` | number | the pull request number asked for |
| `head` | string | the PR head commit OID, as `gh pr view` reports it |
| `base` | string | the PR base branch tip OID, as `gh pr view` reports it |
| `head_tree` | string | the head commit's tree OID — the tree the review note is kept on |
| `review` | object | the review kept on the head tree; see below |
| `gate` | object | `{"state", "receipt"}` — the gate for the head commit; see below |
| `ci` | object | `{"state"}` — the CI checks of the head commit; see below |
| `missing` | array of strings | what still blocks landing, in the canonical order `owner-word`, `re-review`, `gate`, `ci`; empty when nothing listed blocks |
| `warnings` | array of strings | every said gap; a readable item is never dropped silently |

A missing piece is `null`, never guessed and never zero — `findings` included:
when no note reads, `findings` is `null`, not `{"blocking": 0, "look": 0}`.
Optional-looking fields are present with `null` where nothing is recorded.

Every `gh pr` call is pinned to the repository the `--remote` names
(`--repo owner/name`, parsed from that remote's URL), so a multi-remote clone
cannot report or comment on another repository's pull request. A remote whose
URL is not a recognized GitHub form (a local path, an SSH alias, another
host) is **refused** — exit 2, no document — never left for `gh` to resolve
itself, which could answer another repository's pull request.

## `review`

| Field | Type | Meaning |
| --- | --- | --- |
| `state` | string | `fresh`, `stale`, `unreviewed`, `unreadable`, `no-evidence`, `unpinned` or `unknown` |
| `level` | string \| null | `fine`, `look` or `blocking` as the note records it; `null` when no note reads |
| `findings` | object \| null | `{"blocking": N, "look": M}` — the note's findings by severity; `null` when no note reads (a missing piece is never zero) |
| `note_tree` | string \| null | the tree the note is kept on; `null` when no note reads |
| `at` | number \| null | when the review was recorded, Unix seconds; `null` when no note reads |
| `overruled` | bool \| null | whether a person let the blocking review cross; `null` when no note reads |

### `state`

| Wire value | Meaning |
| --- | --- |
| `fresh` | a note on the head tree reads as a `sykli-review.v1` review, its `base` equals the current base tip (`base` above), and it carries the reviewer evidence the pre-push hook asks for |
| `stale` | a note reads, but its `base` is not the current base tip — the review answers for another base |
| `unreviewed` | this clone holds `refs/notes/sykli/review` and no note on the head tree |
| `unreadable` | a note on the head tree does not parse as a `sykli-review.v1` review of that tree — **any parse failure maps to `unreadable`, never `fine`** |
| `no-evidence` | a note reads and its base matches, but it lacks the reviewer evidence the pre-push hook refuses (no `reviewer_program`, a path in a temporary directory or in the repository, a sha256 that is not 64 hex digits) |
| `unpinned` | a passing note reads, its base matches, and it carries the evidence, but the pre-push hook still refuses it: an earlier blocking finding is neither pinned nor overruled, or the earlier-round chain is unreadable |
| `unknown` | this clone cannot tell: the notes ref is not fetched here, or the note read failed at the git level — a head tree that cannot be resolved at all is not this state but exit 2 with no document (rule 4) |

Freshness is tree-anchored, as the review contract keeps it: the note is looked up **on the
head tree**, so a new commit with the same tree (a reworded message) keeps its review; the
base must match the current base tip, else the review is `stale`.

## `gate`

| Field | Type | Meaning |
| --- | --- | --- |
| `state` | string | `proven` (a passing receipt verifies for the head commit), `unproven` (the deciding result is a failure, a conflict, a partial selection, or nothing decides), `unknown` (the head commit is not in this clone, or the judgement failed — with a warning) |
| `receipt` | string \| null | the deciding receipt's record name (`rcpt_<sha256>`) when `proven`; `null` otherwise |

The judgment is read-only whatever the environment says: the shadow projectors
(`SYKLI_COMMIT_STATUS_V2`, `SYKLI_PROOF_ENVELOPES`) are off, so no proof envelope
is published and the document keeps its stable v1 shape. The `receipt` named is
the one that **decided** the verdict, as the evaluator's selector decided it —
the newest *recorded* result when any run in this clone recorded one, else the
newest result — never merely the newest verified receipt.

## `ci`

| Wire value | Meaning |
| --- | --- |
| `green` | every check run of the head commit completed with conclusion `success`, `neutral` or `skipped`, and the answer's `total_count` accounts for every run read |
| `failing` | any check run concluded `failure`, `timed_out`, `cancelled`, `action_required`, `startup_failure`, or any other conclusion than the green ones |
| `pending` | any check run has not completed |
| `unknown` | the read failed, no check runs are reported, the answer names no usable `total_count` or an inconsistent one, or not all runs could be read — with a warning; never green by default |

## `missing`

What still blocks landing, in canonical order:

| Token | Present when |
| --- | --- |
| `owner-word` | the head commit's contract asks a person's word for the paths this PR changes (or for a workflow change) and no approval note on the head tree answers against this base — **or the judgement cannot be made** (a commit not in this clone, a contract unreadable): fail-closed, with a warning saying why |
| `re-review` | `review.state` is not `fresh`, or the level is `blocking` and not overruled |
| `gate` | `gate.state` is not `proven` |
| `ci` | `ci.state` is not `green` |

## Rules a consumer relies on

1. **Validate before displaying any verdict, including `fine`.** A `review.state` of
   `unreadable` or `unknown` is never rendered as a pass; a consumer that does not understand
   a token must say so, never render it as green.
2. Nothing is fetched and nothing is written: the document is a read of this clone plus
   bounded `gh` reads, and says so in `warnings` where a gap exists.
3. A missing piece is `null`, never guessed and never zero; `missing` over-reports rather
   than under-reports (fail-closed), and `warnings` says what could not be judged.
4. Exit codes: `0` the document was emitted (work may be unfinished — read `missing`); `2`
   the pull request could not be resolved at all (not a git repository, `gh pr view` failed,
   the PR is not open, head, base or head tree unresolvable) — no document is emitted then.
   Exit 2 is deliberately **outside the document vocabulary**: the `unknown` wire values of
   the state tables describe only documents that are emitted (exit 0), never this path —
   without a resolved head tree no note can be looked up, so there is no document to
   describe. A consumer maps exit 2 to `unknown` itself, fail-closed as rule 1 asks (the
   `toimija` consumer already does).
5. `--json` is required with `--pr`; the document goes to stdout, warnings to stderr.

## Read scope (OQ-7)

The reads this command makes are registered here per the owner's OQ-7 answer: `gh pr view`
and `gh api` (public GitHub reads of the pull request and its check runs); this clone's
`refs/notes/sykli/review` and `refs/notes/sykli/approval` (the registered public note edges,
E-06); this clone's kept receipts (the private-store read registered in
[sykli-run-status.v1](sykli-run-status.v1.md) and
[sykli-branch-status.v1](sykli-branch-status.v1.md)); and the head and base commits'
contracts, read from the commits themselves. Nothing else is read, and nothing is written.
