//! Local evidence of concluded checks, saved review verdicts and confirmed
//! landings. No event counts as proof or permission to push.

mod protocol;
mod sdlc;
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

/// Capture the launch once, not the environment of whoever resumes a run.
/// A tool invoked in a different checkout is not part of this launch.
pub(crate) fn operation() -> Option<String> {
    operation_at(crate::repo::repository().ok()?.resolved()?)
}

fn operation_at(repository: &std::path::Path) -> Option<String> {
    let session = std::env::var("TOIMIJA_SESSION").ok()?;
    let (time, pid) = session.split_once('-')?;
    if ![time, pid]
        .iter()
        .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        || std::env::var("TOIMIJA_WORK_STARTED_ID").ok()? != format!("work-{session}")
    {
        return None;
    }
    let root = std::fs::canonicalize(std::env::var_os("TOIMIJA_REPO_ROOT")?).ok()?;
    (repository == root).then_some(session)
}

#[cfg(unix)]
fn common_dir(root: &std::path::Path) -> Result<std::path::PathBuf, String> {
    crate::review::git(
        root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .map(std::path::PathBuf::from)
}

#[cfg(unix)]
pub(crate) fn review_verdict(
    root: &std::path::Path,
    record: &crate::review::Record,
) -> Result<(), String> {
    use crate::review::Level;
    let (severity, outcome) = match record.level {
        Level::Fine => (Severity::Info, FpOutcome::Success),
        Level::Look => (Severity::Warning, FpOutcome::Success),
        Level::Blocking => (Severity::Warning, FpOutcome::Failure),
    };
    // Identify this fresh verdict, not a reuse or a person's overrule.
    // Only the result and Git identifiers leave the note.
    let id = format!(
        "review-{}",
        crate::sha256(&crate::random_key().map_err(|e| e.to_string())?)
    );
    let mut event = Occurrence::raw(
        "sykli",
        "review.verdict",
        &id,
        severity,
        outcome,
        serde_json::json!({
            "commit": record.head, "tree":record.tree,"base":record.base,"verdict":record.level,
        }),
    );
    if let Some(key) = root
        .canonicalize()
        .ok()
        .and_then(|path| operation_at(&path))
    {
        event.correlation_keys.push(key);
    }
    store::save(&common_dir(root)?, &event)
}

#[cfg(unix)]
pub(crate) fn land_merged(
    root: &std::path::Path,
    repo: &str,
    pr: u64,
    branch: &str,
    commit: &str,
) -> Result<(), String> {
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
    store::save(&common_dir(root)?, &event)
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
    operation: Option<&str>,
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
    if let Some(key) = operation {
        event.correlation_keys.push(key.into());
        event.causation_id = Some(format!("work-{key}"));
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
            Some("100-42"),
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
}
