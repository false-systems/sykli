//! The structured gaps of the current-proof evaluation (WP-02, sykli#161;
//! taxonomy ratified 2026-12-25 in the D-05 §9 owner review).
//!
//! One pure evaluation records readable evidence and these gaps, then
//! selects the verdict (`select`); two projectors emit it: the legacy
//! `sykli-commit-status.v1` document (which refuses on a current-affecting
//! gap) and the opt-in shadow `sykli-commit-status.v2` document
//! (`project_v2` in status.rs). Review fixes after the first independent
//! adversarial review are noted inline.

// The commit-status evaluation path that consumes these records is
// unix-only today (pre-existing cfg in status.rs and runs.rs); WP-02
// wires Windows deliberately. Until then the records are unused there.
// Convention per AGENTS.md: cfg_attr(not(unix), ...), not cfg_attr(windows).
#![cfg_attr(not(unix), allow(dead_code))]

use serde_json::{Value, json};

/// Where a gap's evidence lives: one known tree and contract, or unknown
/// — which the ratified H1 rule fails closed clone-wide.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    Tree,
    CloneUnknown,
}

/// The gap codes ratified for `sykli-commit-status.v2` (draft revision 2
/// §1.4, ratified 2026-12-25). This producer constructs `UnreadableReceipt`,
/// `UnreadableJournal` and `EvaluationError`; `UnreadableRun` and
/// `UnsupportedContract` are reserved codes no current path emits (hence
/// the allow), pinned by the token test below.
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
/// is constructed path-free at the source and sanitized again at every
/// emission (defense in depth).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Gap {
    pub(crate) code: GapCode,
    pub(crate) scope: Scope,
    pub(crate) affects_current: bool,
    pub(crate) run: Option<String>,
    pub(crate) record: Option<String>,
    /// Repo-relative spelling of the file the gap is about, when it lies
    /// inside the worktree; None for git-dir files and anything outside
    /// the repository root (ratified v2 path rule). The v1 projector
    /// ignores this field.
    pub(crate) path: Option<String>,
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
            path: None,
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

/// One piece of readable evidence for the evaluated tree, in the shape
/// verdict selection needs. `run` is the safe identifier used for the
/// deterministic tie-break; `what` is the human description used in
/// conflict messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Evidence {
    pub(crate) passed: bool,
    pub(crate) recorded: bool,
    pub(crate) at: u64,
    pub(crate) run: String,
    pub(crate) what: String,
}

/// The native verdict vocabulary (draft revision 2 §2 token table). The
/// legacy v1 document maps `Proven` to its `passed` token; `Unknown` has
/// no legacy token — the v1 projector refuses instead of emitting a
/// misleading document (sub-step C).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    Proven,
    Failed,
    Conflict,
    None,
    Pending,
    Partial,
    Unknown,
}

/// Select the verdict from readable evidence and structured gaps, per the
/// rules ratified 2026-12-25. Pure: no file system, no git, no clock.
///
/// The existing semantics are preserved exactly (newest recorded result
/// decides; an unrecorded failure later than a recorded pass, or an
/// unrecorded pass beside a recorded failure, is a `conflict`; a failure
/// wins a tie; pending/partial/none fall back when no evidence exists).
/// The ratified additions: a current-affecting gap dominates everything,
/// conflict included, and forces `Unknown` (historical gaps with
/// `affects_current: false` stay visible but do not decide), and the full
/// run ID is the deterministic tie-break beyond the timestamp.
///
/// Wired into `status_of` (sub-step B3); both projectors read its result.
///
/// Review fix (first adversarial review): the evidence is scanned in a
/// deterministic order — sorted by (started_at_ms, full run ID) — so the
/// conflict message names the same receipt on every run even when several
/// pieces of evidence share a timestamp (their input order otherwise
/// derives from directory-listing order). The verdict logic is unchanged.
pub(crate) fn select(
    evidence: &[Evidence],
    gaps: &[Gap],
    running: bool,
    partial: bool,
) -> (Verdict, Option<String>) {
    let mut ordered = evidence.to_vec();
    ordered.sort_by(|a, b| (a.at, &a.run).cmp(&(b.at, &b.run)));
    let evidence = ordered.as_slice();
    // The newest, a failure on a tie (the existing rule, retained for
    // readable evidence), then the full run ID as the deterministic
    // tie-break (ratified 2026-12-25).
    let newest = |recorded: bool| {
        evidence
            .iter()
            .filter(|result| result.recorded == recorded)
            .max_by_key(|result| (result.at, !result.passed, &result.run))
    };
    let (verdict, conflict) = match newest(true) {
        Some(last) if last.passed => match evidence
            .iter()
            .find(|result| !result.recorded && !result.passed && result.at > last.at)
        {
            Some(failure) => (
                Verdict::Conflict,
                Some(format!(
                    "{} failed, claiming a time after the pass {} recorded",
                    failure.what, last.what
                )),
            ),
            None => (Verdict::Proven, None),
        },
        Some(last) => match evidence
            .iter()
            .find(|result| !result.recorded && result.passed)
        {
            Some(pass) => (
                Verdict::Conflict,
                Some(format!(
                    "{} passed, but no run in this clone recorded it, and {} failed",
                    pass.what, last.what
                )),
            ),
            None => (Verdict::Failed, None),
        },
        None => match newest(false) {
            Some(last) if last.passed => (Verdict::Proven, None),
            Some(_) => (Verdict::Failed, None),
            None if running => (Verdict::Pending, None),
            None if partial => (Verdict::Partial, None),
            None => (Verdict::None, None),
        },
    };
    // Ratified: a current-affecting gap dominates everything, conflict
    // included, and forces `unknown`. The conflict message stays visible.
    if gaps.iter().any(|gap| gap.affects_current) {
        return (Verdict::Unknown, conflict);
    }
    (verdict, conflict)
}

/// Whether a run's gap is current-affecting, given the newest
/// `started_at_ms` among the complete readable runs of the same tree and
/// contract (None when there is none). Ratified 2026-12-25: a newer
/// complete readable run supersedes older gaps; a gap WINS a
/// `started_at_ms` tie (strictly-greater comparison), and with no complete
/// run the gap is current. Extracted pure so the tie rule is pinned by
/// unit tests (first adversarial review: it had no vector).
pub(crate) fn gap_is_current(newest_complete: Option<u64>, started: u64) -> bool {
    !matches!(newest_complete, Some(newest) if newest > started)
}

impl GapCode {
    /// The ratified `sykli-commit-status.v2` gap-code token.
    pub(crate) fn v2_token(self) -> &'static str {
        match self {
            GapCode::UnreadableRun => "unreadable_run",
            GapCode::UnreadableReceipt => "unreadable_receipt",
            GapCode::UnreadableJournal => "unreadable_journal",
            GapCode::UnsupportedContract => "unsupported_contract",
            GapCode::EvaluationError => "evaluation_error",
        }
    }
}

impl Scope {
    /// The ratified `sykli-commit-status.v2` scope token.
    pub(crate) fn v2_token(self) -> &'static str {
        match self {
            Scope::Tree => "tree",
            Scope::CloneUnknown => "clone-unknown",
        }
    }
}

impl Verdict {
    /// The ratified `sykli-commit-status.v2` verdict token. `stale` is
    /// legacy recognition only: this producer never emits it (ratified
    /// 2026-12-25, §9 decision 11).
    pub(crate) fn v2_token(self) -> &'static str {
        match self {
            Verdict::Proven => "proven",
            Verdict::Failed => "failed",
            Verdict::Conflict => "conflict",
            Verdict::None => "none",
            Verdict::Pending => "pending",
            Verdict::Partial => "partial",
            Verdict::Unknown => "unknown",
        }
    }

    /// The legacy `sykli-commit-status.v1` token. `Unknown` has no legacy
    /// token: the v1 projector refuses with exit 2 instead of emitting a
    /// misleading document, so that arm is unreachable in emission.
    pub(crate) fn legacy_token(self) -> &'static str {
        match self {
            Verdict::Proven => "passed",
            Verdict::Failed => "failed",
            Verdict::Conflict => "conflict",
            Verdict::None => "none",
            Verdict::Pending => "pending",
            Verdict::Partial => "partial",
            Verdict::Unknown => "unknown",
        }
    }
}

impl Gap {
    /// One line naming the gap with its ratified safe identifiers, for
    /// refusal messages and branch warnings.
    pub(crate) fn describe(&self) -> String {
        match (&self.run, &self.record) {
            (Some(run), Some(record)) => format!("run {run} record {record}: {}", self.message),
            (Some(run), None) => format!("run {run}: {}", self.message),
            (None, Some(record)) => format!("record {record}: {}", self.message),
            (None, None) => self.message.clone(),
        }
    }
}

/// Replace absolute private paths in `message` with their basenames, so no
/// home, worktree or common-Git-dir path is emitted (ratified M1,
/// 2026-12-25). `roots` are the private prefixes to recognize — pass both
/// the raw and the canonical spelling of each (macOS /var vs /private/var).
/// Defense in depth: gap messages are constructed path-free at the source;
/// this catches deep error strings that still embed paths. Limitation: a
/// path containing whitespace is cut at the first space.
pub(crate) fn sanitize(message: &str, roots: &[String]) -> String {
    let mut out = message.to_owned();
    for root in roots {
        if root.len() <= 1 {
            continue;
        }
        while let Some(at) = out.find(root.as_str()) {
            let rest = &out[at..];
            let end = rest
                .find(|c: char| {
                    c.is_whitespace() || matches!(c, ':' | ',' | '"' | '\'' | ')' | ']')
                })
                .unwrap_or(rest.len());
            let path = &rest[..end];
            let basename = path.rsplit('/').next().unwrap_or(path).to_owned();
            out.replace_range(at..at + end, &basename);
        }
    }
    out
}

/// The private roots whose paths must never be emitted: the common git
/// dir, the repository root, and home, each in raw and canonical spelling.
pub(crate) fn private_roots(repository: &crate::repo::Repository) -> Vec<String> {
    let mut roots = Vec::new();
    for path in [
        Some(repository.common_dir.clone()),
        Some(repository.root.clone()),
        std::env::var_os("HOME").map(std::path::PathBuf::from),
    ]
    .into_iter()
    .flatten()
    {
        roots.push(path.to_string_lossy().into_owned());
        if let Ok(canonical) = path.canonicalize() {
            roots.push(canonical.to_string_lossy().into_owned());
        }
    }
    roots
}

/// The repository root's spellings — raw and canonical (macOS /var versus
/// /private/var) — that `repo_relative` matches a path against. Captured
/// once by the status capture adapter (CL-02-S S-5) so the pure
/// `repo_relative_from` lookup needs no file system.
pub(crate) fn repo_relative_roots(repository: &crate::repo::Repository) -> Vec<String> {
    let mut roots = vec![repository.root.to_string_lossy().into_owned()];
    if let Ok(canonical) = repository.root.canonicalize() {
        roots.push(canonical.to_string_lossy().into_owned());
    }
    roots
}

/// The repo-relative spelling of a path inside the worktree, or None, over
/// pre-captured root spellings. Pure: no file system, no git. Files under
/// the git dir or outside the repository root have no repo-relative
/// spelling (ratified v2 path rule, §9 decision 10).
pub(crate) fn repo_relative_from(path: &std::path::Path, roots: &[String]) -> Option<String> {
    let text = path.to_string_lossy();
    for root in roots {
        let Some(rest) = text.strip_prefix(root.as_str()) else {
            continue;
        };
        // Component boundary: the root must end at a path separator, not
        // mid-component (/x/repo must not match /x/repo-other/f) — review
        // fix from the first adversarial review.
        let Some(rest) = rest.strip_prefix('/') else {
            continue;
        };
        if rest == ".git" || rest.starts_with(".git/") {
            return None;
        }
        // An unnormalized rest (a ".." component) is not a truthful
        // repo-relative spelling; None is the honest answer.
        if rest.split('/').any(|component| component == "..") {
            return None;
        }
        return Some(rest.to_string());
    }
    None
}

/// The repo-relative spelling of a path inside the worktree, or None:
/// files under the git dir or outside the repository root have no
/// repo-relative spelling (ratified v2 path rule, §9 decision 10). Tries
/// the raw and the canonical spelling of the root (macOS /var versus
/// /private/var).
pub(crate) fn repo_relative(
    path: &std::path::Path,
    repository: &crate::repo::Repository,
) -> Option<String> {
    repo_relative_from(path, &repo_relative_roots(repository))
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
        // Every ratified code's exact v2 token (draft §7: every gap code).
        assert_eq!(
            codes.map(GapCode::v2_token),
            [
                "unreadable_run",
                "unreadable_receipt",
                "unreadable_journal",
                "unsupported_contract",
                "evaluation_error"
            ]
        );
        assert_eq!(Scope::Tree.v2_token(), "tree");
        assert_eq!(Scope::CloneUnknown.v2_token(), "clone-unknown");
        assert_eq!(
            [
                Verdict::Proven,
                Verdict::Failed,
                Verdict::Conflict,
                Verdict::None,
                Verdict::Pending,
                Verdict::Partial,
                Verdict::Unknown
            ]
            .map(Verdict::v2_token),
            [
                "proven", "failed", "conflict", "none", "pending", "partial", "unknown"
            ]
        );
    }

    #[test]
    fn a_gap_wins_a_started_at_ms_tie_and_yields_only_to_a_strictly_newer_run() {
        // The ratified supersession rule, pinned pure (first adversarial
        // review: the tie rule had no vector). Integration-level equal
        // timestamps cannot be forced deterministically, so the rule is
        // pinned here at the seam status_of's walk uses.
        assert!(
            gap_is_current(None, 5),
            "no complete run: the gap is current"
        );
        assert!(
            !gap_is_current(Some(6), 5),
            "a strictly newer complete run supersedes the gap"
        );
        assert!(gap_is_current(Some(5), 5), "a gap wins a started_at_ms tie");
        assert!(
            gap_is_current(Some(4), 5),
            "an older complete run does not supersede"
        );
    }
}

#[cfg(test)]
mod select_tests {
    use super::*;

    fn ev(passed: bool, recorded: bool, at: u64, run: &str) -> Evidence {
        Evidence {
            passed,
            recorded,
            at,
            run: run.into(),
            what: run.to_uppercase(),
        }
    }

    fn gap(affects_current: bool) -> Gap {
        Gap {
            code: GapCode::EvaluationError,
            scope: Scope::Tree,
            affects_current,
            run: None,
            record: None,
            path: None,
            message: "g".into(),
        }
    }

    #[test]
    fn a_current_affecting_gap_dominates_everything() {
        let evidence = [ev(true, true, 5, "ppp")];
        assert_eq!(
            select(&evidence, &[gap(true)], false, false).0,
            Verdict::Unknown
        );
        // A historical gap does not decide.
        assert_eq!(
            select(&evidence, &[gap(false)], false, false).0,
            Verdict::Proven
        );
        assert_eq!(select(&evidence, &[], false, false).0, Verdict::Proven);
    }

    #[test]
    fn a_gap_dominates_conflict_but_the_message_stays_visible() {
        let evidence = [ev(true, true, 5, "ppp"), ev(false, false, 9, "fff")];
        let (verdict, conflict) = select(&evidence, &[], false, false);
        assert_eq!(verdict, Verdict::Conflict);
        assert_eq!(
            conflict.as_deref(),
            Some("FFF failed, claiming a time after the pass PPP recorded")
        );
        let (verdict, conflict) = select(&evidence, &[gap(true)], false, false);
        assert_eq!(verdict, Verdict::Unknown);
        assert_eq!(
            conflict.as_deref(),
            Some("FFF failed, claiming a time after the pass PPP recorded")
        );
    }

    #[test]
    fn the_existing_recorded_and_unrecorded_rules_are_preserved() {
        // The newest recorded result decides.
        assert_eq!(
            select(&[ev(true, true, 5, "ppp")], &[], false, false).0,
            Verdict::Proven
        );
        assert_eq!(
            select(&[ev(false, true, 5, "fff")], &[], false, false).0,
            Verdict::Failed
        );
        // An unrecorded failure later than a recorded pass is a conflict.
        let evidence = [ev(true, true, 5, "ppp"), ev(false, false, 9, "fff")];
        assert_eq!(select(&evidence, &[], false, false).0, Verdict::Conflict);
        // An unrecorded failure BEFORE the recorded pass is not a conflict.
        let evidence = [ev(true, true, 9, "ppp"), ev(false, false, 5, "fff")];
        assert_eq!(select(&evidence, &[], false, false).0, Verdict::Proven);
        // An unrecorded pass beside a recorded failure is a conflict.
        let evidence = [ev(false, true, 5, "fff"), ev(true, false, 3, "ppp")];
        let (verdict, conflict) = select(&evidence, &[], false, false);
        assert_eq!(verdict, Verdict::Conflict);
        assert_eq!(
            conflict.as_deref(),
            Some("PPP passed, but no run in this clone recorded it, and FFF failed")
        );
        // With nothing recorded, the newest unrecorded result decides.
        assert_eq!(
            select(&[ev(true, false, 5, "ppp")], &[], false, false).0,
            Verdict::Proven
        );
        assert_eq!(
            select(&[ev(false, false, 5, "fff")], &[], false, false).0,
            Verdict::Failed
        );
    }

    #[test]
    fn the_fallbacks_are_preserved() {
        assert_eq!(select(&[], &[], true, false).0, Verdict::Pending);
        assert_eq!(select(&[], &[], false, true).0, Verdict::Partial);
        assert_eq!(select(&[], &[], true, true).0, Verdict::Pending);
        assert_eq!(select(&[], &[], false, false).0, Verdict::None);
    }

    #[test]
    fn a_failure_wins_a_tie_on_the_timestamp() {
        let evidence = [ev(true, true, 5, "aaa"), ev(false, true, 5, "bbb")];
        assert_eq!(select(&evidence, &[], false, false).0, Verdict::Failed);
    }

    #[test]
    fn the_full_run_id_breaks_remaining_ties_deterministically() {
        // Same timestamp, same outcome: the greater run ID is newest, and
        // the winner is observable through the conflict message. Input
        // order must not matter.
        for evidence in [
            vec![
                ev(true, true, 5, "aaa"),
                ev(true, true, 5, "bbb"),
                ev(false, false, 6, "fff"),
            ],
            vec![
                ev(true, true, 5, "bbb"),
                ev(true, true, 5, "aaa"),
                ev(false, false, 6, "fff"),
            ],
        ] {
            let (verdict, conflict) = select(&evidence, &[], false, false);
            assert_eq!(verdict, Verdict::Conflict);
            assert_eq!(
                conflict.as_deref(),
                Some("FFF failed, claiming a time after the pass BBB recorded")
            );
        }
    }
}

#[cfg(test)]
mod sanitize_tests {
    use super::*;

    #[test]
    fn absolute_paths_become_basenames_in_both_spellings() {
        let roots = vec![
            "/private/var/folders/x/T/fixture".to_string(),
            "/var/folders/x/T/fixture".to_string(),
        ];
        for spelling in [
            "/private/var/folders/x/T/fixture",
            "/var/folders/x/T/fixture",
        ] {
            let message = format!(
                "its run abc's journal cannot be read: {spelling}/repo/.git/sykli/runs/abc/records/00000000000000000002.json: expected value at line 1 column 1"
            );
            let out = sanitize(&message, &roots);
            assert!(!out.contains("/private/var"), "{out}");
            assert!(!out.contains("/var/folders"), "{out}");
            assert!(out.contains("00000000000000000002.json"), "{out}");
            assert!(out.contains("abc"), "{out}");
        }
    }

    #[test]
    fn messages_without_paths_are_unchanged() {
        let roots = vec!["/private/var/folders/x".to_string()];
        assert_eq!(
            sanitize("run abc: its receipt is missing", &roots),
            "run abc: its receipt is missing"
        );
        assert_eq!(
            sanitize("current proof is unknown", &[]),
            "current proof is unknown"
        );
    }

    #[test]
    fn describe_names_the_safe_identifiers() {
        let gap =
            Gap::tree_unknown_journal("abc123", "00000000000000000001.json", "garbage".into());
        assert_eq!(
            gap.describe(),
            "run abc123 record 00000000000000000001.json: garbage"
        );
        let directory = Gap {
            code: GapCode::EvaluationError,
            scope: Scope::CloneUnknown,
            affects_current: true,
            run: None,
            record: None,
            path: None,
            message: "the runs directory cannot be read".into(),
        };
        assert_eq!(directory.describe(), "the runs directory cannot be read");
    }
}
