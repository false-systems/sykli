# Contract: `sykli-verdict-comment.v1`

> **Status:** spec + golden fixture, 29 December 2026 (WP-13 slice 1, W-3/OQ-W2: a single
> verdict comment; fold-in B.2: a stable machine-parseable status block). Emitter:
> `sykli review --pr N` (Linux and macOS), which posts exactly one comment on the pull
> request through `gh pr comment`. Consumers: any agent or automation that reads
> `gh pr view N --json comments` — no toimija needed. Both sides should test against
> [the fixture](../../fixtures/sykli-verdict-comment.v1.fixture.txt); sykli's own gate runs
> the check in `tests/contracts.rs`, and the emitter parses its own comment back before
> posting it (a comment that does not parse is not posted). The status document behind the
> block's values is [sykli-status-pr.v1](sykli-status-pr.v1.md).

The fixture is the comment `sykli review --pr 332` posted in a hermetic world: a fine
review, the gate not yet proven at comment time, CI pending. It is a wire example, not a
verdict on any real pull request.

The comment answers: **what did the review of this pull request's head find, and what still
blocks landing, as of the moment the comment was posted?**

## Format

The comment body is exactly one block between two marker lines, and nothing else:

```
<!-- sykli-verdict:v1 -->
## sykli review: LEVEL
head: SHORT_OID base: SHORT_OID (FRESHNESS)
findings: N blocking · M look
gate: GATE · CI: CI
missing: LIST
<!-- /sykli-verdict:v1 -->
```

| Line | Rule |
| --- | --- |
| markers | exactly `<!-- sykli-verdict:v1 -->` and `<!-- /sykli-verdict:v1 -->`, each alone on its line; exactly one block per comment |
| level | `## sykli review: ` then `fine`, `look` or `blocking` |
| head/base | `head: ` then the head commit's first 12 hex digits, ` base: ` then the base tip's first 12 hex digits, then ` (` + `fresh` or `stale` + `)` — `fresh` when the review just recorded answers for this head tree against this base tip, `stale` when the base has moved past it |
| findings | `findings: N blocking · M look` — decimal counts, separated by ` · ` (space, U+00B7 MIDDLE DOT, space) |
| gate/CI | `gate: ` + `proven`, `unproven` or `unknown`, then ` · CI: ` + `green`, `failing`, `pending` or `unknown` — snapshots at comment time; `sykli status --pr N --json` is the live view |
| missing | `missing: none`, or the `missing` tokens of sykli-status-pr.v1 (`owner-word`, `re-review`, `gate`, `ci`) in that canonical order, separated by `, ` |

## Rules a consumer relies on

1. **Parse before displaying, strictly.** The body must be exactly one block —
   the opening marker line, the five lines in order, the closing marker line —
   with no surrounding prose and no marker repeated anywhere; the `missing`
   tokens must appear in canonical order without repeats. A comment that fails
   any of this is not a verdict; treat it as unreadable, never as fine.
   `sykli`'s own parser (`src/pr.rs` `parse_comment`) is the reference
   implementation; the emitter parses its own comment back before posting it.
2. The block is greppable: `gh pr view N --json comments` and a search for
   `sykli-verdict:v1` find it without any other tool.
3. The gate and CI lines are snapshots at the moment the comment was posted (CI is usually
   still running then); they are not a live status. Read `sykli status --pr N --json` for
   the live view.
4. A fork (cross-repository) pull request gets no comment at all — a read-only token cannot
   post one — and the review is advisory-only there (WP-13 W-4): its note is kept locally
   under `refs/notes/sykli/review-advisory`, never the shared review ref, so no gated push
   can publish it as landing evidence. The absence of a block on a fork PR says nothing
   about its review.
5. One comment per review run: a re-run posts a new comment (a fresh note), it does not edit
   the old one.
