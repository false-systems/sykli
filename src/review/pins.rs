//! Resolution evidence for earlier blocking review findings.
//!
//! A pin is reviewer-attested evidence: the regression test that fails
//! without the fix and passes with it, and the mutation-inventory mutant
//! where the repository has one. Sykli checks that every earlier blocking
//! finding has such a pin or an overrule before a later review can pass; it
//! does not execute the named test or mutant itself.

use std::collections::HashSet;
use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{Forbidden, Level, Record};

/// One earlier blocking finding resolved by a later review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Pin {
    /// The head of the earlier review whose finding this resolves.
    pub(crate) head: String,
    /// The index in that review's findings, or None for a blocking verdict
    /// with no blocking finding of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) finding: Option<usize>,
    /// The regression test that fails without the fix and passes with it.
    pub(crate) test: String,
    /// The mutation-inventory mutant, where the repository has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) mutant: Option<String>,
}

/// One blocking finding that no later pin or overrule resolves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Unresolved {
    pub(crate) head: String,
    pub(crate) finding: Option<usize>,
    pub(crate) text: String,
}

impl Unresolved {
    fn key(&self) -> (String, Option<usize>) {
        (self.head.clone(), self.finding)
    }
}

impl fmt::Display for Unresolved {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> Result<(), fmt::Error> {
        let head = self.head.get(..12).unwrap_or(&self.head);
        match self.finding {
            Some(index) => write!(f, "{head} finding {index}: {}", self.text),
            None => write!(f, "{head} verdict: {}", self.text),
        }
    }
}

/// Parse one `- [pin] HEAD INDEX: TEST[; mutant: MUTANT]` reply line.
/// INDEX is zero-based in the note, or `verdict` for a bare blocking verdict.
pub(super) fn parse_line(line: &str) -> Result<Option<Pin>, String> {
    let Some(rest) = line.strip_prefix("- [pin]") else {
        return Ok(None);
    };
    let (target, evidence) = rest
        .split_once(':')
        .ok_or_else(|| format!("pin `{line}` has no `:` after its target"))?;
    let mut target = target.split_whitespace();
    let head = target
        .next()
        .ok_or_else(|| format!("pin `{line}` names no earlier review head"))?;
    let finding = target
        .next()
        .ok_or_else(|| format!("pin `{line}` names no finding index or `verdict`"))?;
    if target.next().is_some() {
        return Err(format!("pin `{line}` has extra words in its target"));
    }
    let finding = if finding == "verdict" {
        None
    } else {
        Some(
            finding
                .parse::<usize>()
                .map_err(|_| format!("pin `{line}` has an invalid finding index"))?,
        )
    };
    let (test, mutant) = match evidence.split_once("; mutant:") {
        Some((test, mutant)) => (test, Some(mutant.trim())),
        None => (evidence, None),
    };
    let test = test.trim();
    if test.is_empty() {
        return Err(format!("pin `{line}` names no regression test"));
    }
    if mutant.is_some_and(str::is_empty) {
        return Err(format!("pin `{line}` has an empty mutant"));
    }
    Ok(Some(Pin {
        head: head.to_string(),
        finding,
        test: test.to_string(),
        mutant: mutant.map(str::to_string),
    }))
}

/// The pin lines and explanation a later reviewer needs for these findings.
pub(super) fn prompt_list(unresolved: &[Unresolved]) -> String {
    let mut text = String::from(
        "Before this review can be fine or look, every earlier blocking finding below must be\n\
         pinned by evidence you checked, or overruled by a person on that earlier head. A pin\n\
         names the regression test that fails without the fix and passes with it, and the\n\
         mutation-inventory mutant where this repository has one. Do not invent a pin: run or\n\
         read the evidence. If any finding is not pinned, the verdict must remain blocking.\n\
         Only a person can overrule; never mark an overrule yourself.\n",
    );
    for finding in unresolved {
        let index = finding
            .finding
            .map_or_else(|| "verdict".to_string(), |index| index.to_string());
        // Only the hash and index are outside the change boundary. The
        // finding's text is material inside it (`material_list` below), so a
        // quoted finding cannot address the reviewer as an instruction.
        text.push_str(&format!(
            "- earlier {} {index}\n  reply with `- [pin] {} {index}: <regression test>[; mutant: <mutant>]`\n",
            finding.head, finding.head,
        ));
    }
    text
}

/// The unresolved findings as material inside the change boundary.
pub(super) fn material_list(unresolved: &[Unresolved]) -> String {
    let mut text = String::new();
    for finding in unresolved {
        let index = finding
            .finding
            .map_or_else(|| "verdict".to_string(), |index| index.to_string());
        text.push_str(&format!(
            "- [blocking] {} {index}: {}\n",
            finding.head, finding.text
        ));
    }
    text
}

/// Validate pins in a new reply against the findings that were unresolved
/// before it. A fine/look reply must resolve all of them; a blocking reply
/// may resolve only some, but every pin it contains must name a real target.
pub(super) fn validate_new(
    unresolved: &[Unresolved],
    level: Level,
    pins: &[Pin],
) -> Result<(), String> {
    let mut seen = HashSet::new();
    for pin in pins {
        let key = (pin.head.clone(), pin.finding);
        let Some(finding) = unresolved.iter().find(|finding| finding.key() == key) else {
            return Err(format!(
                "pin for {} does not name an unresolved blocking finding",
                target_name(&pin.head, pin.finding)
            ));
        };
        if !seen.insert(key) {
            return Err(format!(
                "more than one pin names {}",
                target_name(&finding.head, finding.finding)
            ));
        }
    }
    if level != Level::Blocking {
        let missing = unresolved
            .iter()
            .filter(|finding| !seen.contains(&finding.key()))
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        if !missing.is_empty() {
            return Err(format!(
                "a {} review cannot pass over unpinned blocking findings: {}",
                level,
                missing.join("; ")
            ));
        }
    }
    Ok(())
}

fn target_name(head: &str, finding: Option<usize>) -> String {
    let head = head.get(..12).unwrap_or(head);
    match finding {
        Some(index) => format!("{head} finding {index}"),
        None => format!("{head} verdict"),
    }
}

/// Write a review and its optional pin array as one JSON note. Keeping the
/// array in the review note makes the verdict and its evidence atomic and
/// lets older readers ignore it. Empty pins retain the original encoding.
pub(super) fn write_with_pins(
    root: &Path,
    record: &Record,
    pins: &[Pin],
    notes: &str,
) -> Result<(), String> {
    if pins.is_empty() {
        return super::write_record(root, record, notes);
    }
    let bytes = note_bytes(record, pins)?;
    if std::env::var_os("SYKLI_TEND_CREATE_ONLY").is_some() {
        super::add_review(root, &record.tree, &bytes, notes)
    } else {
        super::write_note(root, notes, &record.tree, &bytes)
    }
}

/// The exact bytes a review note holds for this record and its pins, as
/// `write_with_pins` writes them: the record alone when there are no pins
/// (the original encoding `write_record` keeps), the record with a `pins`
/// field when there are. This is the single source of truth for the note
/// encoding, so a reader that must reproduce a note byte for byte — the PR
/// verdict delivery's unchanged-check, `verify_note_unchanged` —
/// reconstructs exactly what the writer wrote, pins included. (Before this
/// existed the check re-serialized the bare `Record`, so any pinned note
/// mismatched and verdict delivery failed with a false "replaced" error.)
pub(crate) fn note_bytes(record: &Record, pins: &[Pin]) -> Result<Vec<u8>, String> {
    if pins.is_empty() {
        let text = serde_json::to_string_pretty(record).map_err(|error| error.to_string())? + "\n";
        return Ok(text.into_bytes());
    }
    let mut value = serde_json::to_value(record)
        .map_err(|error| format!("the review could not be encoded: {error}"))?;
    value
        .as_object_mut()
        .ok_or_else(|| "the review is not a JSON object".to_string())?
        .insert(
            "pins".to_string(),
            serde_json::to_value(pins)
                .map_err(|error| format!("the review pins could not be encoded: {error}"))?,
        );
    let mut bytes = serde_json::to_vec_pretty(&value)
        .map_err(|error| format!("the review could not be encoded: {error}"))?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// The pins a note's bytes carry: empty when the note has no `pins` field.
pub(crate) fn pins_of(bytes: &[u8]) -> Result<Vec<Pin>, String> {
    let value: serde_json::Value = serde_json::from_slice(bytes)
        .map_err(|error| format!("the review is not JSON: {error}"))?;
    match value.get("pins") {
        None => Ok(Vec::new()),
        Some(pins) => serde_json::from_value(pins.clone())
            .map_err(|error| format!("the review has invalid pins: {error}")),
    }
}

/// Read the pin array beside a record, checking that the note did not change
/// between reading the review and reading its evidence.
pub(super) fn read_pins(root: &Path, record: &Record) -> Result<Vec<Pin>, String> {
    let Some(bytes) = super::read_note(root, super::NOTES, &record.tree)? else {
        return Ok(Vec::new());
    };
    let kept = super::record_of(&bytes, &record.tree)?;
    if kept != *record {
        return Err(format!(
            "the review of {} changed while its pins were read",
            record.head
        ));
    }
    let value: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|error| format!("the review of {} is not JSON: {error}", record.head))?;
    match value.get("pins") {
        None => Ok(Vec::new()),
        Some(pins) => serde_json::from_value(pins.clone())
            .map_err(|error| format!("the review of {} has invalid pins: {error}", record.head)),
    }
}

/// The round chain of `record`, earliest first: `record` itself and every
/// review its `follows` links reach, each checked to answer for the same
/// base and to carry the reviewer's evidence, as `unresolved` checks them.
pub(crate) fn chain(
    root: &Path,
    record: &Record,
    forbidden: &Forbidden,
) -> Result<Vec<Record>, String> {
    let mut chain = vec![record.clone()];
    let mut seen = HashSet::from([record.head.clone()]);
    while let Some(follows) = chain.last().and_then(|record| record.follows.clone()) {
        if chain.len() >= super::EARLIER_LIMIT {
            return Err(format!(
                "the review chain of {} is longer than {} rounds",
                record.head,
                super::EARLIER_LIMIT
            ));
        }
        if !seen.insert(follows.clone()) {
            return Err(format!(
                "the review chain of {} contains a cycle",
                record.head
            ));
        }
        let tree = super::git(root, &["rev-parse", &format!("{follows}^{{tree}}")])?;
        let earlier = super::read_record(root, &tree)?.ok_or_else(|| {
            format!(
                "the review chain of {} has no note on {follows}",
                record.head
            )
        })?;
        if earlier.head != follows {
            return Err(format!(
                "the review chain of {} names head {follows}, but its note is of {}",
                record.head, earlier.head
            ));
        }
        if earlier.base != record.base {
            return Err(format!(
                "the review chain of {} changes base at {follows}",
                record.head
            ));
        }
        if let Some(why) = super::unproven(&earlier, forbidden) {
            return Err(format!("the review chain of {} {why}", record.head));
        }
        chain.push(earlier);
    }
    chain.reverse();
    Ok(chain)
}

/// Every blocking finding in `record`'s round chain that no later pin or
/// overrule resolves. Pins in a record resolve only strictly earlier heads;
/// a review cannot pin its own findings.
pub(crate) fn unresolved(
    root: &Path,
    record: &Record,
    forbidden: &Forbidden,
) -> Result<Vec<Unresolved>, String> {
    let chain = chain(root, record, forbidden)?;

    let mut resolved = HashSet::new();
    let mut pinned = HashSet::new();
    for (index, record) in chain.iter().enumerate() {
        if record.overruled.is_some() {
            if record.level != Level::Blocking {
                return Err(format!(
                    "the {} review is overruled but not blocking",
                    record.head
                ));
            }
            for finding in blocking_items(record) {
                resolved.insert(finding.key());
            }
        }
        for pin in read_pins(root, record)? {
            let key = (pin.head.clone(), pin.finding);
            let Some(target_index) = chain[..index]
                .iter()
                .position(|candidate| candidate.head == pin.head)
            else {
                return Err(format!(
                    "pin in {} names {}, which is not an earlier head in its chain",
                    record.head,
                    target_name(&pin.head, pin.finding)
                ));
            };
            let target = &chain[target_index];
            if target.level != Level::Blocking {
                return Err(format!(
                    "pin in {} names a non-blocking review at {}",
                    record.head, pin.head
                ));
            }
            let valid = match pin.finding {
                Some(finding) => target
                    .findings
                    .get(finding)
                    .is_some_and(|finding| finding.level == Level::Blocking),
                None => !target
                    .findings
                    .iter()
                    .any(|finding| finding.level == Level::Blocking),
            };
            if !valid {
                return Err(format!(
                    "pin in {} names {}, which is not a blocking finding",
                    record.head,
                    target_name(&pin.head, pin.finding)
                ));
            }
            if !pinned.insert(key.clone()) {
                return Err(format!(
                    "more than one pin in the chain resolves {}",
                    target_name(&pin.head, pin.finding)
                ));
            }
            resolved.insert(key);
        }
    }

    let mut missing = Vec::new();
    for record in &chain {
        for finding in blocking_items(record) {
            if !resolved.contains(&finding.key()) {
                missing.push(finding);
            }
        }
    }
    Ok(missing)
}

/// The blocking items of one record. A blocking verdict with no blocking
/// finding is itself an item, so it cannot disappear between rounds.
fn blocking_items(record: &Record) -> Vec<Unresolved> {
    let mut items = record
        .findings
        .iter()
        .enumerate()
        .filter(|(_, finding)| finding.level == Level::Blocking)
        .map(|(index, finding)| Unresolved {
            head: record.head.clone(),
            finding: Some(index),
            text: finding.text.clone(),
        })
        .collect::<Vec<_>>();
    if items.is_empty() && record.level == Level::Blocking {
        items.push(Unresolved {
            head: record.head.clone(),
            finding: None,
            text: if record.findings.is_empty() {
                "blocking verdict listed no findings".to_string()
            } else {
                "blocking verdict listed no blocking finding".to_string()
            },
        });
    }
    items
}

/// Why a kept or incoming review may not pass, or None when its round chain
/// is resolved. A currently blocking review remains blocking either way.
pub(crate) fn ensure_passable(
    root: &Path,
    record: &Record,
    forbidden: &Forbidden,
) -> Result<(), String> {
    if super::exit_code(record) != 0 {
        return Ok(());
    }
    // A first-round review has no earlier finding to resolve. Avoid rereading
    // its note just to discover that fact, keeping the hook's Git budget.
    if record.follows.is_none() {
        return Ok(());
    }
    let missing = unresolved(root, record, forbidden)?;
    if missing.is_empty() {
        return Ok(());
    }
    Err(format!(
        "the review of {} passes over unpinned blocking findings: {}",
        record.head,
        missing
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ")
    ))
}
