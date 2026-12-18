//! Emit a `check.finished` occurrence when a run concludes, and nothing else.
//!
//! This is the return of `occurrences` under Leon: sykli writes a single
//! occurrence when a run concludes, local-only — a file, no server, no
//! network. The vocabulary (`check.finished`, `sdlc.check.finished`) is
//! sykli's own; the timestamp and the bounded write come from the protocol.

use false_protocol::occurrence::{Occurrence, Outcome as FpOutcome, Severity};

/// sykli's run outcome, on the occurrence's own vocabulary.
fn map(outcome: crate::Outcome) -> (Severity, FpOutcome) {
    match outcome {
        crate::Outcome::Passed | crate::Outcome::Cached => (Severity::Info, FpOutcome::Success),
        crate::Outcome::Failed | crate::Outcome::Blocked => (Severity::Warning, FpOutcome::Failure),
        crate::Outcome::Errored => (Severity::Error, FpOutcome::Failure),
    }
}

/// Build the `check.finished` occurrence for a concluded run: the receipt's
/// digest is the id, the checked commit is the causation.
pub(crate) fn check_finished(
    digest: &str,
    outcome: crate::Outcome,
    head_commit: Option<&str>,
) -> Result<Occurrence, String> {
    let (severity, fp_outcome) = map(outcome);
    let mut builder = Occurrence::new("sykli", "check.finished")
        .with_id(digest)
        .with_timestamp(false_protocol::occurrence::timestamp_now())
        .with_schema("sdlc.check.finished", "1")
        .severity(severity)
        .outcome(fp_outcome)
        .with_data(serde_json::json!({
            "commit": head_commit,
            "outcome": serde_json::to_value(outcome).ok(),
        }));
    if let Some(commit) = head_commit {
        builder = builder.with_causation(commit);
    }
    builder.build().map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_passing_check_is_info_success_and_names_its_commit() {
        let occurrence = check_finished("abc123", crate::Outcome::Passed, Some("deadbeef")).unwrap();
        assert_eq!(occurrence.id, "abc123");
        assert_eq!(occurrence.source, "sykli");
        assert_eq!(occurrence.occurrence_type.as_str(), "check.finished");
        assert_eq!(occurrence.schema_id, "sdlc.check.finished");
        assert_eq!(occurrence.severity, Severity::Info);
        assert_eq!(occurrence.outcome, Some(FpOutcome::Success));
        assert_eq!(occurrence.causation_id.as_deref(), Some("deadbeef"));
    }

    #[test]
    fn a_failed_check_is_warning_and_an_error_is_error() {
        let failed = check_finished("d", crate::Outcome::Failed, None).unwrap();
        assert_eq!(failed.severity, Severity::Warning);
        assert_eq!(failed.outcome, Some(FpOutcome::Failure));

        let errored = check_finished("d", crate::Outcome::Errored, None).unwrap();
        assert_eq!(errored.severity, Severity::Error);
    }
}
