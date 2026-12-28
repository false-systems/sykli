//! Local evidence of concluded checks, saved review verdicts and confirmed
//! landings. No event counts as proof or permission to push.

mod protocol;
mod sdlc;
#[cfg(test)]
#[rustfmt::skip]
#[path = "../vendor/sdlc.v1/vectors.rs"]
mod vectors;
pub(crate) mod store;

fn product() -> protocol::Product {
    protocol::Product::new("sykli").expect("fixed product name")
}

fn authority() -> [protocol::Relation; 5] {
    [
        "verifies",
        "supports",
        "requires",
        "invalidates",
        "sealed_by",
    ]
    .map(|r| protocol::Relation::new("sdlc.v1", r).expect("fixed relation"))
}

use protocol::{Occurrence, Outcome as FpOutcome, Severity};

fn valid_work_id(id: &str) -> bool {
    id.strip_prefix("wid.").is_some_and(|s| {
        s.len() == 32
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

pub(crate) fn work_id() -> Option<String> {
    std::env::var("TOIMIJA_WORK_ID")
        .ok()
        .filter(|id| valid_work_id(id))
}

pub(crate) fn correlate(event: &mut Occurrence, work: Option<&str>) {
    if let Some(id) = work.filter(|id| valid_work_id(id)) {
        event.correlation_keys.push(id.into());
    }
}

/// Preserve the request's original launch through detach and resume.
/// Only a start in this exact checkout can be a causal parent. Keep its
/// existing string representation in the journal.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub(crate) enum Operation {
    Started(String),
    Session { session: String },
}

impl Operation {
    fn key(&self) -> &str {
        match self {
            Self::Started(id) | Self::Session { session: id } => id,
        }
    }
}

pub(crate) fn operation() -> Option<Operation> {
    let repo = crate::repo::repository().ok()?;
    operation_at(repo.resolved()?, &repo.common_dir)
}

fn operation_at(repository: &std::path::Path, common: &std::path::Path) -> Option<Operation> {
    let session = std::env::var("TOIMIJA_SESSION").ok()?;
    let (time, pid) = session.split_once('-')?;
    if ![time, pid]
        .iter()
        .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let root = std::env::var_os("TOIMIJA_REPO_ROOT").filter(|s| !s.is_empty());
    let start = std::env::var_os("TOIMIJA_WORK_STARTED_ID").filter(|s| !s.is_empty());
    // Outside Git, Toimija removes both repository fields (or sets both
    // empty for an agent shell). An incomplete repo handoff isn't that.
    if root.is_none() && start.is_none() {
        let state = std::env::var_os("TOIMIJA_STATE_DIR")?;
        if std::path::Path::new(&state).is_absolute()
            && std::env::var("TOIMIJA_RUN").as_deref() == Ok("1")
            && std::env::var("TOIMIJA_RUN_ID").ok()? == session
        {
            return Some(Operation::Session { session });
        }
        return None;
    }
    if start?.to_str()? != format!("work-{session}") {
        return None;
    }
    let root = std::path::PathBuf::from(root?);
    if !root.is_absolute() {
        return None;
    }
    let root = root.canonicalize().ok()?;
    if repository == root {
        Some(Operation::Started(session))
    } else {
        crate::repo::leads_to(&root, common).then_some(Operation::Session { session })
    }
}

#[cfg(unix)]
fn common_dir(root: &std::path::Path) -> Result<std::path::PathBuf, String> {
    crate::review::git_identity(
        root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .map(std::path::PathBuf::from)
}

/// The `review.verdict` occurrence a fresh review record emits. Pure, so the
/// emitted payload can be checked against the vendored contract in tests.
#[cfg(unix)]
fn verdict_event(
    id: &str,
    record: &crate::review::Record,
    operation: Option<Operation>,
    work: Option<&str>,
) -> Occurrence {
    use crate::review::Level;
    let (severity, outcome) = match record.level {
        Level::Fine => (Severity::Info, FpOutcome::Success),
        Level::Look => (Severity::Warning, FpOutcome::Success),
        Level::Blocking => (Severity::Warning, FpOutcome::Failure),
    };
    // Only the result and Git identifiers leave the note.
    let mut event = Occurrence::raw(
        "sykli",
        "review.verdict",
        id,
        severity,
        outcome,
        serde_json::json!({
            "commit": record.head, "tree":record.tree,"base":record.base,"verdict":record.level,
        }),
    );
    if let Some(op) = operation {
        event.correlation_keys.push(op.key().into());
    }
    correlate(&mut event, work);
    event
}

#[cfg(unix)]
pub(crate) fn review_verdict(
    root: &std::path::Path,
    record: &crate::review::Record,
) -> Result<(), String> {
    // Identify this fresh verdict, not a reuse or a person's overrule.
    let id = format!(
        "review-{}",
        crate::sha256(&crate::random_key().map_err(|e| e.to_string())?)
    );
    let common = common_dir(root)?;
    let operation = root
        .canonicalize()
        .ok()
        .and_then(|path| operation_at(&path, &common));
    let event = verdict_event(&id, record, operation, work_id().as_deref());
    store::save(&common, &event)
}

/// The `land.merged` occurrence one confirmed landing emits. Pure, so the
/// emitted payload can be checked against the vendored contract in tests.
#[cfg(unix)]
fn land_event(repo: &str, pr: u64, branch: &str, commit: &str) -> Occurrence {
    let key = crate::sha256(format!("{}#{pr}", repo.to_ascii_lowercase()).as_bytes());
    let id = format!("land-{key}-{commit}");
    let mut event = Occurrence::raw(
        "sykli",
        "land.merged",
        &id,
        Severity::Info,
        FpOutcome::Success,
        serde_json::json!({"pr":pr,"target":branch,"commit":commit}),
    );
    // Observing a merge in a later session doesn't make that session its cause.
    event.correlation_keys.push(format!("pr-{key}"));
    event
}

#[cfg(unix)]
pub(crate) fn land_merged(
    root: &std::path::Path,
    repo: &str,
    pr: u64,
    branch: &str,
    commit: &str,
) -> Result<(), String> {
    store::save(&common_dir(root)?, &land_event(repo, pr, branch, commit))
}

/// sykli's run outcome, on the occurrence's own vocabulary.
fn map(outcome: crate::Outcome) -> (Severity, FpOutcome) {
    match outcome {
        crate::Outcome::Partial => (Severity::Info, FpOutcome::Unknown),
        crate::Outcome::Passed | crate::Outcome::Cached => (Severity::Info, FpOutcome::Success),
        crate::Outcome::Failed | crate::Outcome::Blocked => (Severity::Warning, FpOutcome::Failure),
        crate::Outcome::Errored => (Severity::Error, FpOutcome::Failure),
    }
}

/// Build the `check.finished` occurrence for a concluded run: the receipt's
/// digest identifies the event, not the work or its checked commit.
pub(crate) fn check_finished(
    digest: &str,
    outcome: crate::Outcome,
    head_commit: Option<&str>,
    tree: &str,
    dirty: bool,
    run: Option<&str>,
    operation: Option<&Operation>,
) -> Occurrence {
    let (severity, fp_outcome) = map(outcome);
    let mut event = Occurrence::raw(
        "sykli",
        "check.finished",
        digest,
        severity,
        fp_outcome,
        serde_json::json!({
            "commit": head_commit.filter(|_| !dirty),
            "tree": tree,
            "dirty": dirty,
            "run": run,
            "outcome": outcome,
        }),
    );
    if let Some(op) = operation {
        event.correlation_keys.push(op.key().into());
        if let Operation::Started(key) = op {
            event.causation_id = Some(format!("work-{key}"));
        }
    }
    event
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_passing_check_is_info_success_and_names_its_commit() {
        let occurrence = check_finished(
            "abc123",
            crate::Outcome::Passed,
            Some("deadbeef"),
            "tree",
            false,
            Some("attempt"),
            Some(&Operation::Started("100-42".into())),
        );
        assert_eq!(occurrence.id, "abc123");
        assert_eq!(occurrence.source, "sykli");
        assert_eq!(occurrence.occurrence_type.as_str(), "check.finished");
        assert_eq!(occurrence.schema_id, "sdlc.check.finished");
        assert_eq!(occurrence.severity, Severity::Info);
        assert_eq!(occurrence.outcome, Some(FpOutcome::Success));
        assert_eq!(occurrence.causation_id.as_deref(), Some("work-100-42"));
        assert_eq!(occurrence.correlation_keys, ["100-42"]);
    }

    #[test]
    fn a_failed_check_is_warning_and_an_error_is_error() {
        let failed = check_finished("d", crate::Outcome::Failed, None, "t", false, None, None);
        assert_eq!(failed.severity, Severity::Warning);
        assert_eq!(failed.outcome, Some(FpOutcome::Failure));

        let errored = check_finished("d", crate::Outcome::Errored, None, "t", false, None, None);
        assert_eq!(errored.severity, Severity::Error);
    }

    /// Every shape the `check.finished` producer emits, checked against the
    /// vendored sdlc.v1 payload contract. Null values (`commit` withheld on
    /// a dirty tree, no run id) stay as they are: the contract requires the
    /// keys, and their presence is what it checks.
    #[test]
    fn emitted_check_finished_payloads_meet_the_vendored_contract() {
        let tree = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let run = "1111111111111111111111111111111111111111111111111111111111111111";
        let cases = [
            check_finished(
                "abc123",
                crate::Outcome::Passed,
                Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
                tree,
                false,
                Some(run),
                Some(&Operation::Started("100-42".into())),
            ),
            check_finished("d", crate::Outcome::Failed, None, tree, false, None, None),
            check_finished(
                "d",
                crate::Outcome::Partial,
                Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
                tree,
                true,
                Some(run),
                None,
            ),
            check_finished("d", crate::Outcome::Errored, None, tree, true, None, None),
            check_finished(
                "d",
                crate::Outcome::Cached,
                Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
                tree,
                false,
                Some(run),
                None,
            ),
            check_finished(
                "d",
                crate::Outcome::Blocked,
                None,
                tree,
                false,
                Some(run),
                None,
            ),
        ];
        for occurrence in &cases {
            vectors::check_payload("check.finished", &occurrence.data)
                .unwrap_or_else(|error| panic!("{error}"));
        }
        // The nulls the producer has always emitted are still emitted.
        assert!(cases[1].data["commit"].is_null());
        assert!(cases[1].data["run"].is_null());
        assert!(cases[2].data["commit"].is_null());
        assert_eq!(cases[0].data["run"], run);
    }

    /// The payload `review.verdict` emits for each verdict level, checked
    /// against the vendored sdlc.v1 payload contract.
    #[cfg(unix)]
    #[test]
    fn emitted_review_verdict_payloads_meet_the_vendored_contract() {
        use crate::review::{Independent, Level, Record};
        let record = |level: Level| Record {
            schema: "sykli-review.v1".into(),
            tree: "cccccccccccccccccccccccccccccccccccccccc".into(),
            head: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
            base: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            level,
            findings: Vec::new(),
            reviewer: "claude".into(),
            authors: vec!["codex".into()],
            independent: Independent::Yes,
            at: 0,
            overruled: None,
            prompt: None,
            addressed_reviewer: None,
            verdict_like_lines: None,
            reviewer_program: None,
            follows: None,
        };
        for level in [Level::Fine, Level::Look, Level::Blocking] {
            let work = "wid.0123456789abcdef0123456789abcdef";
            let event = verdict_event(
                "review-abc123",
                &record(level),
                Some(Operation::Started("100-42".into())),
                Some(work),
            );
            assert_eq!(event.correlation_keys, ["100-42", work]);
            vectors::check_payload("review.verdict", &event.data)
                .unwrap_or_else(|error| panic!("{error}"));
            assert_eq!(event.data["verdict"], level.to_string());
        }
        let standalone = verdict_event("review-abc123", &record(Level::Fine), None, None);
        let session = verdict_event(
            "review-session",
            &record(Level::Look),
            Some(Operation::Session {
                session: "100-42".into(),
            }),
            None,
        );
        assert_eq!(session.correlation_keys, ["100-42"]);
        assert!(session.causation_id.is_none());
        vectors::check_payload("review.verdict", &standalone.data)
            .unwrap_or_else(|error| panic!("{error}"));
        assert!(standalone.correlation_keys.is_empty());
    }

    /// The payload `land.merged` emits, checked against the vendored sdlc.v1
    /// payload contract.
    #[cfg(unix)]
    #[test]
    fn emitted_land_merged_payload_meets_the_vendored_contract() {
        let event = land_event(
            "False-Systems/Sykli",
            7,
            "main",
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        );
        vectors::check_payload("land.merged", &event.data)
            .unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(event.data["pr"], 7);
        assert_eq!(event.data["target"], "main");
        assert_eq!(event.correlation_keys.len(), 1);
    }
}
