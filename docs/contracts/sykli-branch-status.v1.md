# Contract: `sykli-branch-status.v1`

> **Status:** spec + golden fixture, 28 December 2026 (WP-12-S companion). Emitter: `sykli status --json`
> (Linux and macOS; `sykli status --branch NAME --json` compares against another fetched branch of
> origin). Consumers: `toimija` (pending, graph), `vessa` (digest, cockpit), `leon` (brief). Both
> sides should test against [the fixture](../../fixtures/sykli-branch-status.v1.fixture.json); sykli's
> own gate runs the check in `tests/contracts.rs`. **No v2 exists** (ratified D-05): the branch
> surface stays v1, and the shadow commit-status v2 projector never feeds it.

The fixture captures `sykli status --json` from sykli 0.9.0 (`6de7edc`) in a scratch repository
with two local branches — `main` at origin's default branch and `feature` one commit ahead — each
with a passing receipt, so both proofs read `proven`. No review notes are kept, so `review` reads
`none` and `-`, `reviewer` is null and `unresolved` is null. This is a wire example, not proof for any later branch.

The document `sykli status` answers: **where does each local branch stand against origin's default
branch, as this clone last fetched it?** It reads this clone's refs, notes, receipts and runs, and
nothing else: nothing is fetched, so run `git fetch` first to see the remote as it is now. Git is
asked a fixed number of times for the branches themselves, plus a bounded number per kept review
whose earlier-round chain is resolved (each earlier head and its note, up to the chain limit).

## Top-level fields

| Field | Type | Meaning |
| --- | --- | --- |
| `schema` | string | always `sykli-branch-status.v1` |
| `remote` | string | the remote compared against, always `origin` |
| `base` | object \| null | `{"branch", "commit"}` — origin's default branch as this clone last fetched it; `null` when it is unknown here, with a warning saying so |
| `branches` | array | one entry per local branch |
| `warnings` | array of strings | every said gap; a readable item is never dropped silently |

## Branch entries

| Field | Type | Meaning |
| --- | --- | --- |
| `branch` | string | the local branch name |
| `current` | bool | whether it is the branch checked out |
| `commit` | string | the branch's commit id |
| `tree` | string | the commit's tree OID |
| `proof` | string | see below |
| `review` | string \| null | see below |
| `reviewer` | object \| null | `{"agent", "path", "sha256", "interpreter"}` where a review is kept and reads; null itself where none is kept; `path`/`sha256` null on a note without reviewer evidence; `interpreter` null unless the reviewer was a script run under a non-system interpreter |
| `unresolved` | array \| null | every earlier blocking finding still without a pin or overrule, as `{"head", "finding", "text"}` entries — `head` the earlier review's head, `finding` its finding index (null for a blocking verdict with no finding of its own), `text` the finding. Always emitted: null when no review reads for the tree or the earlier findings cannot be determined, an empty array when a review reads and no earlier blocking finding is unresolved, else the list. See `unpinned` below |
| `ahead` | number \| null | commits the branch has that the base lacks; null when the base is unknown or git cannot count (git older than 2.41) |
| `behind` | number \| null | commits the base has that the branch lacks; null on the same conditions |
| `land` | object \| null | the landing workflow and where it stands; null where the branch's commit carries no readable contract |

### `proof`

The verdict `sykli status --commit` gives for the branch's commit, by the contract that commit
carries, with one relabel: the commit verdict `passed` reads `proven` here (`proven` is the branch
surface's label; `passed` is the commit document's wire verdict).

| Wire value | Meaning |
| --- | --- |
| `proven` | a passing receipt verifies for the commit |
| `failed` | the deciding result is a failure |
| `conflict` | unrecorded evidence contradicts the deciding recorded result |
| `pending` | no result decides and a run of the tree is requested or running |
| `none` | nothing decides and no run is pending |
| `partial` | only a selected subset of the contract proved (`run --changed`) — never full proof |
| `unknown` | the proof cannot be judged (a commit that carries no contract, say) or a current-affecting evidence gap refuses its commit document; a warning names the safe identifiers, never an absolute private path |

### `review`

The review kept for the branch's tree, against the base tip:

| Wire value | Meaning |
| --- | --- |
| `fine` \| `look` \| `blocking` | the kept review's level, read against exactly this base tip, with its reviewer's evidence |
| `unpinned` | the kept review passes (`fine`/`look`) but the pre-push hook refuses it over its earlier findings: either an earlier blocking finding is still without a pin or overrule (`unresolved` lists them), or the earlier chain cannot be read (`unresolved` is null and a warning says why). The hook refuses until each finding is pinned or overruled; status never reads `fine`/`look` for a review the hook refuses |
| `overruled` | a person let the blocking review cross (`sykli review --overrule`) |
| `stale` | the kept review was read against another tip than the base's; the pre-push hook would refuse it |
| `no-evidence` | the kept review lacks the reviewer's evidence; the hook refuses it too, and a warning says why |
| `unreadable` | the note kept for the tree is not a readable review of it; a warning says why |
| `none` | no review is kept for the tree |
| `-` | the branch has no commit the base lacks |
| null | the base or the notes listing is unknown here |

The human text surface prints `off` instead when neither the branch's landing workflow nor the
base's asks for a review; that substitution is text-only, the JSON field keeps the token above.

### `land`

| Field | Type | Meaning |
| --- | --- | --- |
| `review` | string | `"required"` or `"off"`, as the branch's commit declares it (`"required"` without `land`) |
| `person` | array of strings | the commit's `land.person` patterns (`[]` when none) |
| `needs` | object \| null | what a push of it onto the base would need beyond its proof, as the pre-push hook decides it: `{"review": bool, "person": bool, "touched": [paths], "changes_land": bool}`; null when the base, the change or the distance is unknown, nothing is ahead, or the branch is behind |
| `approval` | string \| null | `-`, `behind`, `not-needed`, `needed`, `approved`, `stale`, `unreadable` or `unknown`; null when the base is unknown |
| `approved_by` | string \| null | the approval's `by` when `approval` is `"approved"`, else null |

The base's workflow is read as the hook reads a tip: from the root contract the base commit
carries, never from the checkout.

## Rules a consumer relies on

1. The command exits 0 whenever it emits a document; warnings travel inside the document. A
   refused commit proof becomes proof `unknown` with a warning — never a missing branch entry
   (D-05 revision-2 rule).
2. `base: null` is a said gap with every readable item retained: branches, proofs and warnings
   are all still present (D-05 §9 item L4, ratified 2026-12-25).
3. A consumer that does not understand a `proof` or `review` token must say so, never render it
   as green. `partial` must never render as `proven`.
4. Older readers ignore `land` and `unresolved`; both fields were added without a version bump.
   A reader that sees `review` reading `unpinned` must not render the branch as passing, whether
   `unresolved` lists the findings or is null (the chain unreadable): the pre-push hook refuses
   the review either way.
5. A verdict is a judgement of *evidence*, never a claim that the work is correct or authored.

## Read scope (OQ-7)

The document itself names no file paths. Its `proof` column derives from the commit-status
evaluation, and its `review` column from the review notes ref. Per the owner's OQ-7 answer
(register all listed reads), the verified cross-boundary reads around this contract are
registered: **toimija reads sykli's receipt files directly** at the paths the commit-status
document names in `current[].receipt` (register E-03, edge index row 21; locations per sykli
`src/status.rs` `kept_receipt_paths`: `.sykli/receipt.json`, `.sykli/receipts/`, and the Git
common directory's `sykli/receipts/`) — see
[sykli-run-status.v1](sykli-run-status.v1.md) for the receipt-path fields and the false-brain
`agent-tooling/contracts/sykli-commit-status.v1.md` for the commit-status document; and
**toimija reads the review notes** at `refs/notes/sykli/review`, from no other ref — see
[sykli-review.v1](sykli-review.v1.md). Every other consumer reaches receipts only through the
status documents.
