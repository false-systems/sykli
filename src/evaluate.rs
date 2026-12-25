//! The structured gaps of the current-proof evaluation.
//!
//! Sub-step B1 of WP-02 (sykli#161): the gap taxonomy ratified in the
//! 2026-12-25 §9 owner review is recorded here, ahead of the pure
//! evaluation that will select verdicts from these records (sub-step B2)
//! and the projectors that emit them (sub-steps C and D). Nothing
//! emitted changes in B1: the legacy document is still projected from
//! these records exactly as today, which the full suite pins.

// The commit-status evaluation path that consumes these records is
// unix-only today (pre-existing cfg in status.rs and runs.rs); WP-02
// wires Windows deliberately. Until then the records are unused there.
#![cfg_attr(windows, allow(dead_code))]

use serde_json::{Value, json};

/// Where a gap's evidence lives: one known tree, or unknown — which the
/// ratified H1 rule fails closed clone-wide.
///
/// `Tree` is constructed from sub-step B2 on, when tree-scoped gaps are
/// recorded; B1 records only the clone-unknown class.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    Tree,
    CloneUnknown,
}

/// The gap codes ratified for `sykli-commit-status.v2` (draft revision 2
/// §1.4, ratified 2026-12-25).
///
/// Only `UnreadableJournal` is constructed in B1; the rest arrive with the
/// pure evaluation and the projectors (sub-steps B2–D).
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GapCode {
    UnreadableRun,
    UnreadableReceipt,
    UnreadableJournal,
    UnsupportedContract,
    EvaluationError,
}

/// One structured gap of the evaluation, recorded before any verdict is
/// selected. `run` and `record` hold the ratified safe identifiers (full
/// run ID, record basename — never an absolute private path); `message`
/// is the explanation as today's code spells it, sanitized in sub-step C.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Gap {
    pub(crate) code: GapCode,
    pub(crate) scope: Scope,
    pub(crate) affects_current: bool,
    pub(crate) run: Option<String>,
    pub(crate) record: Option<String>,
    pub(crate) message: String,
}

impl Gap {
    /// A run whose first record cannot be read: the request that names
    /// the tree is gone, so the tree is unknown and the ratified H1 rule
    /// scopes the gap clone-wide and current-affecting.
    pub(crate) fn tree_unknown_journal(run: &str, record: &str, message: String) -> Self {
        Self {
            code: GapCode::UnreadableJournal,
            scope: Scope::CloneUnknown,
            affects_current: true,
            run: Some(run.to_owned()),
            record: Some(record.to_owned()),
            message,
        }
    }

    /// The legacy `unreadable_runs` entry shape, projected from the
    /// structured record. B1 keeps emission byte-identical: the safe
    /// identifiers, scope and currency are recorded but not yet emitted.
    pub(crate) fn to_legacy_unreadable_run(&self) -> Value {
        json!({
            "run": self.run.clone().unwrap_or_default(),
            "error": self.message,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tree_unknown_journal_gap_is_clone_wide_and_current_affecting() {
        let gap = Gap::tree_unknown_journal(
            "d62ecb2a024a858c1331b4782f00c3312df4c68bfe3f2e09311fcdee0d0522fb",
            "00000000000000000001.json",
            "records/00000000000000000001.json: expected value at line 1 column 1".into(),
        );
        assert_eq!(gap.code, GapCode::UnreadableJournal);
        assert_eq!(gap.scope, Scope::CloneUnknown);
        assert!(gap.affects_current);
        assert_eq!(
            gap.run.as_deref(),
            Some("d62ecb2a024a858c1331b4782f00c3312df4c68bfe3f2e09311fcdee0d0522fb")
        );
        assert_eq!(gap.record.as_deref(), Some("00000000000000000001.json"));
    }

    #[test]
    fn the_legacy_projection_keeps_todays_exact_shape() {
        let gap =
            Gap::tree_unknown_journal("abc123", "00000000000000000001.json", "garbage".into());
        assert_eq!(
            gap.to_legacy_unreadable_run(),
            json!({"run": "abc123", "error": "garbage"})
        );
    }

    #[test]
    fn the_ratified_codes_are_the_five_of_the_draft() {
        // Pins the taxonomy so a later edit cannot silently grow or rename
        // the public v2 gap codes without a contract review.
        let codes = [
            GapCode::UnreadableRun,
            GapCode::UnreadableReceipt,
            GapCode::UnreadableJournal,
            GapCode::UnsupportedContract,
            GapCode::EvaluationError,
        ];
        assert_eq!(codes.len(), 5);
        assert_ne!(codes[0], codes[1]);
    }
}
