//! Emit one `Occurrence` when a run concludes, and nothing else.
//!
//! This is the return of `occurrences` under Leon: sykli writes a single
//! `check.finished` occurrence beside the receipt when a run concludes. It
//! is local-only — a file, no server, no network, no new route out — and it
//! is bounded: the occurrence lives and dies with its receipt, so the same
//! receipt budget evicts both.
//!
//! The occurrence is the FALSE Protocol's event *shape*; the vocabulary
//! (`check.finished`, `sdlc.check.finished`) is sykli's own, declared here,
//! not in the crate.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use false_protocol::occurrence::{Occurrence, Outcome as FpOutcome, Severity};

/// sykli's run outcome, on the occurrence's own vocabulary.
fn map(outcome: crate::Outcome) -> (Severity, FpOutcome) {
    match outcome {
        crate::Outcome::Passed | crate::Outcome::Cached => (Severity::Info, FpOutcome::Success),
        crate::Outcome::Failed | crate::Outcome::Blocked => (Severity::Warning, FpOutcome::Failure),
        crate::Outcome::Errored => (Severity::Error, FpOutcome::Failure),
    }
}

/// Days since 1970-01-01 for a proleptic Gregorian date. (Howard Hinnant's
/// `days_from_civil`.) Only the inverse is used in production; this exists to
/// round-trip it in the tests.
#[cfg(test)]
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let mp = (month as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719_468
}

/// The proleptic Gregorian date for days since 1970-01-01.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (
        if month <= 2 { year + 1 } else { year },
        month as u32,
        day as u32,
    )
}

/// The current UTC time as an RFC 3339 string, second precision. std only.
fn rfc3339_now() -> Result<String, String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?;
    let secs = now.as_secs() as i64;
    let (year, month, day) = civil_from_days(secs.div_euclid(86_400));
    let tod = secs.rem_euclid(86_400);
    Ok(format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60
    ))
}

/// Build the `check.finished` occurrence for a concluded run.
///
/// The receipt's digest is the occurrence's id, and the commit that was
/// checked is the causation.
pub(crate) fn check_finished(
    digest: &str,
    outcome: crate::Outcome,
    head_commit: Option<&str>,
) -> Result<Occurrence, String> {
    let (severity, fp_outcome) = map(outcome);
    let mut builder = Occurrence::new("sykli", "check.finished")
        .with_id(digest)
        .with_timestamp(rfc3339_now()?)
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

/// Write `occ_<digest>.json` beside the receipt. Best-effort: the run is
/// already concluded by the receipt, so a missing occurrence must never undo
/// it. Idempotent — the same digest has the same bytes.
pub(crate) fn write(
    receipts_dir: &Path,
    digest: &str,
    occurrence: &Occurrence,
) -> Result<(), String> {
    let bytes = serde_json::to_vec(occurrence).map_err(|error| error.to_string())?;
    let path = receipts_dir.join(format!("occ_{digest}.json"));
    std::fs::write(&path, bytes).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_civil_days() {
        for (year, month, day) in [(1970, 1, 1), (2000, 2, 29), (2024, 12, 31), (2100, 1, 1)] {
            let days = days_from_civil(year, month, day);
            assert_eq!(civil_from_days(days), (year, month, day));
        }
    }

    #[test]
    fn timestamp_is_rfc3339() {
        let stamp = rfc3339_now().unwrap();
        assert_eq!(stamp.len(), 20, "YYYY-MM-DDTHH:MM:SSZ is 20 chars: {stamp}");
        assert!(stamp.ends_with('Z'));
    }

    #[test]
    fn a_passing_check_is_info_success_and_names_its_commit() {
        let occurrence =
            check_finished("abc123", crate::Outcome::Passed, Some("deadbeef")).unwrap();
        assert_eq!(occurrence.id, "abc123");
        assert_eq!(occurrence.source, "sykli");
        assert_eq!(occurrence.occurrence_type.as_str(), "check.finished");
        assert_eq!(occurrence.schema_id, "sdlc.check.finished");
        assert_eq!(occurrence.severity, Severity::Info);
        assert_eq!(occurrence.outcome, Some(FpOutcome::Success));
        assert_eq!(occurrence.causation_id.as_deref(), Some("deadbeef"));
    }

    #[test]
    fn a_failed_check_is_warning_failure_and_an_error_is_error() {
        let failed = check_finished("d", crate::Outcome::Failed, None).unwrap();
        assert_eq!(failed.severity, Severity::Warning);
        assert_eq!(failed.outcome, Some(FpOutcome::Failure));
        assert_eq!(failed.causation_id, None);

        let errored = check_finished("d", crate::Outcome::Errored, None).unwrap();
        assert_eq!(errored.severity, Severity::Error);
    }
}
