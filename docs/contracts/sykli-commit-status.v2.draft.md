# Contract: `sykli-commit-status.v2` — **DRAFT, not promoted**

> **Status: DRAFT — clearly marked, 28 December 2026 (WP-12-S companion).** The owner has
> **not** chosen to promote `sykli-commit-status.v2`. **`sykli-commit-status.v1` remains the
> default document** and nothing here switches any default. This file records the shape the
> shadow projector emits today so the draft is reviewable beside the code; it is **not** a
> versioned spec and authorizes no producer switch, no shape change and no landing (D-15). The
> canonical engineering draft lives in the plan worktree,
> `technical/lean-sdlc-2026-12-25/draft-sykli-proof-v2.md` (D-05 §9, ratified as draft
> 2026-12-25); this file defers to it wherever they differ.
>
> **Before any default-switch decision, OQ-10 must be answered:** toimija's and leon's current
> read of v2 is unverified, and toimija's direct receipt-file read depends on the v1
> `current[].receipt` **path** field, which v2 replaces with a repo-relative-or-null `path` — a
> v2 document alone cannot reproduce that read (register E-03/E-04, OQ-10).

Emitter: `sykli status --commit REV --json` **with `SYKLI_COMMIT_STATUS_V2=1` in the
environment** — opt-in, default off (sykli `src/status.rs`; unset the variable to roll back).
One evaluation feeds both projectors; the branch surface never takes v2 (it stays
`sykli-branch-status.v1`). Consumer so far: `vessa` (digest, opted in, dual-reads v1/v2).

Where the v1 projector refuses (exit 2, a current-affecting gap), the shadow emits verdict
`unknown` with the gaps and exits 0 with the document — v2 has a native `unknown` token. That
exit policy is recorded for the separate producer-switch decision, not decided here.

## Envelope (as emitted by the shadow projector)

| Field | Type | Meaning |
| --- | --- | --- |
| `schema` | string | always `sykli-commit-status.v2` |
| `commit` | string | the commit id asked about |
| `tree` | string | the commit's tree OID |
| `contract` | object | `{"path", "hash"}` — `path` repo-relative or null, never absolute |
| `verdict` | string | `proven`, `failed`, `conflict`, `none`, `pending`, `partial`, `unknown`; `stale` is legacy recognition only, never emitted |
| `conflict` | string \| null | why, when `verdict` is `conflict`; sanitized |
| `evidence_gaps` | array | structured gaps — see below; v2 has no `unreadable_runs` field |
| `current` | array | sanitized entries — see below |
| `historical` | array | sanitized entries, never current evidence |
| `runs` | array | sanitized runs of the tree — see below |
| `trust` | string | the same trust text as v1 |

**No absolute path appears anywhere in the document.** Every string copied from raw evidence is
sanitized; an identifier that still reads as an absolute path afterwards is reduced to its
basename.

## `evidence_gaps` entries

| Field | Type | Meaning |
| --- | --- | --- |
| `code` | string | `unreadable_run`, `unreadable_receipt`, `unreadable_journal`, `unsupported_contract`, `evaluation_error` |
| `run` | string \| null | the full run id, sanitized |
| `record` | string \| null | the record basename |
| `path` | string \| null | repo-relative or null |
| `scope` | string | `tree` or `clone-unknown` |
| `affects_current` | bool | whether the gap decides the verdict (`unknown` when true) |
| `message` | string | terminal-safe explanation, sanitized |

## `current` / `historical` entries (sanitized)

| Field | Type | Meaning |
| --- | --- | --- |
| `run` | string \| null | sanitized |
| `record` | string \| null | the receipt file's basename |
| `digest` | string | the receipt's digest |
| `started_at_ms` | number \| null | type-checked, not copied; a non-integer projects as null |
| `outcome` | string \| null | sanitized |
| `judgement` | string | as v1 (`verified`, `failed`, `partial`, `not-applicable`, `unverifiable`, `unconcluded`, `unrecorded`) |
| `stage` | string \| null | the verify stage that decided, when it stopped |
| `recorded` | bool | whether a run in this clone recorded it |
| `retried` | array of strings \| null | task names with multiple attempts, each sanitized |
| `message` | string \| null | the v1 `refusal` line, sanitized |
| `path` | string \| null | **repo-relative or null** — replaces v1's absolute `receipt` path; this is the field OQ-10 turns on |

## `runs` entries (sanitized)

`{"run", "state", "outcome", "started_at_ms", "receipt": {"digest", "present",
"kept_present"}, "tasks": [{"name", "state", "attempts": [outcome…]}]}` — no receipt paths, only
digests and presence booleans.

## Rules a consumer relies on (draft)

1. `unknown` is native: a current-affecting gap yields verdict `unknown` with the gaps listed,
   never a misleading `proven`/`none`.
2. A consumer that does not understand a token must say so, never render it as green; `partial`
   must never render as `proven`.
3. Rollback is unsetting `SYKLI_COMMIT_STATUS_V2`; no legacy removal is authorized.
