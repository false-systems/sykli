# Contract: `sykli-review.v1`

> **Status:** spec + golden fixture, 28 December 2026 (WP-12-S companion). Artifact: a Git note
> at `refs/notes/sykli/review`, one note per **tree** (attached to the tree OID, so it follows
> the content, not the commit id). Emitter: `sykli review` (`sykli review --overrule` updates
> `overruled` on the kept note). Consumers: `toimija` (graph) and sykli itself (land, pre-push
> hook). The prompt in force is recorded in `prompt` (`sykli-review-prompt.v3`). Both sides
> should test against [the fixture](../../fixtures/sykli-review.v1.fixture.json); sykli's own gate
> runs the check in `tests/contracts.rs` and `src/review.rs`.

The fixture is a byte-identical copy of the note kept at `refs/notes/sykli/review` in the sykli
clone on tree `5fc1504f…`: WP-11 review round 2 (head `0e0ca98…`, base `9eb4e3f…`, 2026-12-28),
reviewer `codex`, verdict `look` with one finding, a later round (`follows` names the earlier
review's head), with the reviewer's evidence including its interpreter. This is a wire example,
not a review of any later tree.

The note answers: **what did one review of one tree against one base find, and who reviewed?**

## Fields

| Field | Type | Meaning |
| --- | --- | --- |
| `schema` | string | always `sykli-review.v1`; any other schema (a `sykli-review.v2` note, say) is rejected |
| `tree` | string | the tree OID the note is attached to; must equal the noted tree |
| `head` | string | the commit reviewed |
| `base` | string | the base commit the review was read against |
| `level` | string | `fine`, `look` or `blocking` — the verdict, raised to its worst finding |
| `findings` | array | one `{"level", "text"}` per finding, each `look` or `blocking` |
| `reviewer` | string | the harness name that reviewed |
| `authors` | array of strings | the harness names the change's commits name as authors |
| `independent` | string | `yes`, `no`, or `unknown` (no commit of the change names the agent that wrote it) |
| `at` | number | when the review was recorded, Unix **seconds** |
| `overruled` | object \| null | `{"why", "at"}` when a person let a blocking review cross; who cannot be known, so the reason and the time are what is kept |
| `prompt` | string, optional | which defences against a change that addresses its reviewer were in force (`sykli-review-prompt.v3`); absent on a review recorded before there were any |
| `addressed_reviewer` | bool, optional | whether the change held lines shaped like a verdict; absent before sykli looked |
| `verdict_like_lines` | number, optional | how many such lines; absent before sykli looked |
| `reviewer_program` | object, optional | the reviewer's evidence: `{"path", "sha256", "interpreter"?}` — the canonical absolute path of the file that was started and the sha256 of its bytes, read just before it started; `interpreter` (`{"path", "sha256"}`) when a script ran under a non-system interpreter. Absent on a review recorded before sykli kept it |
| `follows` | string, optional | the head commit of the earlier review this round followed (same base); absent on a first round and before sykli followed earlier rounds |

Optional fields are **absent, never defaulted**: a consumer must treat absence as "not
recorded", not as a value.

## Rules a consumer relies on

1. **Validate before displaying any verdict, including `fine`.** The record must parse, carry
   `schema == "sykli-review.v1"`, and name the noted tree; any failure maps to *unreadable*,
   never `fine` (toimija `src/graph.rs`; WP-08B REV-001/002, ratified 2026-12-27).
2. A review answers only for the tip it was read against: `base` must equal the base tip, else
   the review is *stale* and the pre-push hook refuses it.
3. **Reviewer evidence.** The pre-push hook refuses a review without `reviewer_program`
   (*no-evidence*): the path must be canonical, outside every temporary directory and the
   repository under review, and the sha256 64 hex digits. A note written by hand (e.g. `git
   notes add`) has none and is refused; `sykli review` then reviews the change instead of
   taking that note for a review.
4. **Standing limitation** (WP-08B REV-003, ratified 2026-12-27): a same-user forged note with
   complete evidence is indistinguishable from a real one — notes are trusted as their pushers
   are. This spec does not solve it.
5. Reviews are read from `refs/notes/sykli/review` **and from no other ref** (toimija
   `src/graph.rs`).
6. A later round blocks only on an earlier blocking finding that is still true or on what the
   commits since introduce; `follows` names the earlier review's head. A review on another base
   starts again.

## Read scope (OQ-7)

This note ref is a registered **public** edge (register E-06, edge index row 1), not a
private-store read: **toimija reads `refs/notes/sykli/review`** (graph) and **sykli's own land
and pre-push hook read it**. It is listed here so the contract's read scope is explicit per the
owner's OQ-7 answer (register all listed reads). The private-store read around the review
surface — toimija reading sykli's receipt files directly — is registered in
[sykli-run-status.v1](sykli-run-status.v1.md) and [sykli-branch-status.v1](sykli-branch-status.v1.md).
