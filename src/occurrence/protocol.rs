//! Vendored raw SDLC envelope from false-protocol v0.2.1 (MIT,
//! 9a7df9f66d6e827b8ae3cf6aa147744012bf61e5). Only the fields emitted by
//! local producers; unknown/enriched records are not ours to evict.
//! See occurrence/{event,types,time,store}.rs in that tag.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Debug,
    #[default]
    Info,
    Warning,
    Error,
    Critical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Success,
    Failure,
    Timeout,
    InProgress,
    Unknown,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum EnrichmentState {
    Raw,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Occurrence<D = serde_json::Value> {
    pub id: String,
    timestamp: String,
    pub source: String,
    #[serde(rename = "type")]
    pub occurrence_type: String,
    pub severity: Severity,
    pub outcome: Option<Outcome>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub correlation_keys: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub causation_id: Option<String>,
    enrichment_state: EnrichmentState,
    pub data: D,
    pub schema_id: String,
    schema_version: String,
}

impl Occurrence {
    pub fn raw(
        source: &str,
        kind: &str,
        id: &str,
        severity: Severity,
        outcome: Outcome,
        data: serde_json::Value,
    ) -> Self {
        Self {
            id: id.into(),
            timestamp: timestamp_now(),
            source: source.into(),
            occurrence_type: kind.into(),
            severity,
            outcome: Some(outcome),
            correlation_keys: Vec::new(),
            causation_id: None,
            enrichment_state: EnrichmentState::Raw,
            data,
            schema_id: format!("sdlc.{kind}"),
            schema_version: "1".into(),
        }
    }
}

impl<D> Occurrence<D> {
    pub fn valid(&self) -> bool {
        !self.id.trim().is_empty()
            && rfc3339(&self.timestamp).is_some()
            && self.schema_id == format!("sdlc.{}", self.occurrence_type)
            && self.schema_version == "1"
            && self.source != "ohjaa"
            && super::sdlc::recognizes(&self.source, &self.occurrence_type)
    }
}

use std::time::{SystemTime, UNIX_EPOCH};
/// How many occurrences a directory keeps before the oldest is evicted.
pub const BUDGET: usize = 200;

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

/// The current UTC time as an RFC 3339 string, second precision. No clock
/// crate, no allocation beyond the string.
pub fn timestamp_now() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_secs() as i64)
        .unwrap_or(0);
    let (year, month, day) = civil_from_days(seconds.div_euclid(86_400));
    let tod = seconds.rem_euclid(86_400);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60
    )
}

fn digits(text: &str, width: usize) -> Option<i32> {
    if text.len() != width || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn hour_minute(text: &str) -> Option<i32> {
    let (hour, minute) = text.split_once(':')?;
    let hour = digits(hour, 2)?;
    let minute = digits(minute, 2)?;
    (hour < 24 && minute < 60).then_some(hour * 60 + minute)
}

pub(super) fn rfc3339(text: &str) -> Option<()> {
    let (date, time) = text.split_once(['T', 't'])?;
    let (year, rest) = date.split_once('-')?;
    let (month, day) = rest.split_once('-')?;
    let year = digits(year, 4)?;
    let day = digits(day, 2)?;
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let last = match digits(month, 2)? {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return None,
    };
    if !(1..=last).contains(&day) {
        return None;
    }

    let (clock, zone) = time.split_at_checked(time.find(['Z', 'z', '+', '-'])?)?;
    let offset = match zone {
        "Z" | "z" => 0,
        _ if zone.starts_with('+') => hour_minute(&zone[1..])?,
        _ if zone.starts_with('-') => -hour_minute(&zone[1..])?,
        _ => return None,
    };
    let (hm, seconds) = clock.rsplit_once(':')?;
    let utc_minute = hour_minute(hm)? - offset;
    let seconds = match seconds.split_once('.') {
        Some((_, "")) => return None,
        Some((whole, fraction)) if fraction.bytes().all(|b| b.is_ascii_digit()) => whole,
        Some(_) => return None,
        None => seconds,
    };
    // A leap second can occur only in the final UTC minute of a month.
    // Check its position, not whether one was proclaimed for this date.
    match digits(seconds, 2)? {
        0..=59 => Some(()),
        60 if (day == last && utc_minute == 1439) || (day == 1 && utc_minute == -1) => Some(()),
        _ => None,
    }
}

// Product and Relation from semantic.rs, with string errors.

/// A predicate name, not a declaration of its meaning or allowed endpoints.
#[derive(Debug, Clone, Serialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Relation {
    pub namespace: String,
    pub name: String,
}

impl Relation {
    pub fn new(namespace: impl Into<String>, name: impl Into<String>) -> Result<Self, String> {
        let relation = Self {
            namespace: namespace.into(),
            name: name.into(),
        };
        relation.validate()?;
        Ok(relation)
    }

    fn validate(&self) -> Result<(), String> {
        validate_name(&self.namespace)?;
        validate_name(&self.name)
    }
}
fn validate_name(value: &str) -> Result<(), String> {
    if !value.split('.').all(|part| {
        let mut bytes = part.bytes();
        bytes.next().is_some_and(|b| b.is_ascii_alphanumeric())
            && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    }) {
        return Err(String::from("invalid namespace, kind or relation name"));
    }
    Ok(())
}
/// A product's own name, as it self-declares. The protocol defines the *shape*
/// of a fact — not which products exist or what each may assert. A product
/// names itself, and its authority grammar lives in its own repository.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct Product(String);

impl TryFrom<String> for Product {
    type Error = String;

    fn try_from(id: String) -> Result<Self, Self::Error> {
        Self::new(id)
    }
}

impl Product {
    pub fn new(id: impl Into<String>) -> Result<Self, String> {
        let id = id.into();
        if id.trim().is_empty()
            || id.contains(char::is_control)
            || id.contains(['\u{2028}', '\u{2029}'])
        {
            return Err(String::from(
                "product name must be nonempty and fit one line",
            ));
        }
        Ok(Self(id))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}
