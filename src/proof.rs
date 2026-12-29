//! The CL-01 canonical form and sykli's proof envelopes (CL-02-S, sykli#168;
//! decisions S-1…S-8 ratified 2026-12-28 in false-brain
//! `technical/lean-sdlc-2026-12-25/cl02-characterization-2026-12-28.md`).
//!
//! The canonical form is the one the owner chose at the 2026-12-28 contract
//! review (false-brain `agent-tooling/contracts/envelope.v1.md` §2 and §9,
//! OQ-1…OQ-5), adopted verbatim from this repository's own `canonical.rs`:
//!
//! - the canonical bytes are **exactly serde_json's compact serialization**
//!   of the code-point-sorted value (OQ-1) — serde_json's map is a BTreeMap,
//!   so keys sort at every depth with no producer-side choice;
//! - **duplicate keys are rejected** at every depth, never last-wins, and
//!   **all floating-point numbers are rejected** (OQ-1), by
//!   `canonical::decode`'s `Unique` visitor on read and by the producer-side
//!   guard in [`canonical_value`];
//! - a document that is not valid UTF-8 is not a canonical document;
//! - the identity is **`sha256:<64 lowercase hex>`** over
//!   `domain ‖ 0x00 ‖ canonical bytes`, the domain being the schema ID string
//!   (OQ-2); the `id` field is **excluded from its own hash input**, and
//!   `previous`, `coverage` and attestation sit **inside** the hashed bytes
//!   (OQ-3);
//! - non-UTF-8 payload bytes travel as a JSON array of byte integers 0…255
//!   (OQ-5), never as a lossy string.
//!
//! On top of that form sit the ratified CL-02-S documents:
//!
//! - `sykli-input-snapshot.v1` (S-1): one identity for the cache key (S-6)
//!   and the proof envelope (S-2) — the contract path/hash/lock_digest, the
//!   tree, the tasks' declared inputs, the runtime fingerprint, the semantic
//!   evaluator identity (S-4) and the evidence references;
//! - `sykli-proof.v1` (S-2): the content-addressed proof envelope, published
//!   to `<common>/sykli/proofs/<sha256>.json` through `canonical::publish`;
//! - `sykli-proof-evaluator.v1` (S-4): the semantic evaluator identity,
//!   recorded beside the binary `VERSION` (the envelope's producer instance
//!   carries the binary version), so a release does not by itself
//!   invalidate every cache entry.
//!
//! Everything here rides the default-off shadow gate `SYKLI_PROOF_ENVELOPES=1`
//! (S-7, X-2): with the gate off no proof is published and no existing
//! document, identity domain or artifact changes (X-1). New envelopes carry
//! **safe identifiers only** (X-6): repo-relative paths or null, digests,
//! full run IDs — no absolute paths, no raw text, no machine names. Digests
//! copied from existing records keep their existing bare-hex spelling (X-1:
//! existing identity domains never change); only the new identities — the
//! snapshot's and the envelope's own `id` — use the CL-01 `sha256:<hex>`
//! form.
//!
//! Retention reconciliation (X-4, written down before any immutable-history
//! claim): proof envelopes are **not** immutable history. They are kept
//! under the same budgets as the runs they mirror (S-3): at most 100 proofs
//! (`SYKLI_RUN_BUDGET`, read exactly as the runs policy reads it; 0 keeps
//! every proof), the oldest evicted first, each eviction leaving a
//! `sykli-proof-tombstone.v1` note in `proofs/pruned/`, at most 1000
//! tombstones, the oldest removed first. Content addressing gives a proof
//! its identity, never its permanence; a consumer must read a proof while
//! it is kept, exactly as with run journals. Eviction orders by the proof's
//! own `recorded_at` (ties by id) rather than by filesystem mtime, so the
//! order is derived from content and deterministic on every filesystem; an
//! unreadable proof orders first, as a run whose first record is unreadable
//! orders oldest.
//!
//! `recorded_at` stays **inside** the hashed envelope bytes per the chosen
//! form (S-8; the golden vectors pin this), but it is adapter metadata,
//! never an authority or ordering input (ARC-003): the input snapshot
//! carries no recording time at all, so the evaluator's payload comparison
//! — the snapshot identity the cache key is built on (S-6) — excludes it by
//! construction.
//!
//! The evaluation path that emits these records is unix-only today
//! (pre-existing cfg in status.rs and runs.rs); the canonical form itself is
//! platform-independent and its tests run everywhere. Convention per
//! AGENTS.md: cfg_attr(not(unix), ...), not cfg_attr(windows).
#![cfg_attr(not(unix), allow(dead_code))]

use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// The semantic evaluator identity (CL-02-S S-4, ratified 2026-12-28):
/// changed when the evaluation's semantics change, not when the binary is
/// released, so a release does not destroy the cache hit rate. Recorded in
/// every input snapshot and proof payload, beside the binary `VERSION`
/// (which the envelope's producer instance carries).
pub(crate) const EVALUATOR: &str = "sykli-proof-evaluator.v1";

/// The schema ID of the input snapshot (S-1); also its identity domain
/// (OQ-2: the domain is the schema ID string).
pub(crate) const SNAPSHOT_SCHEMA: &str = "sykli-input-snapshot.v1";

/// The schema ID of the proof envelope (S-2); also its identity domain.
pub(crate) const PROOF_SCHEMA: &str = "sykli-proof.v1";

/// The schema ID of an evicted proof's tombstone (S-3), mirroring
/// `sykli-run-tombstone.v1`.
pub(crate) const TOMBSTONE_SCHEMA: &str = "sykli-proof-tombstone.v1";

/// The producer domain of every envelope sykli emits.
pub(crate) const PRODUCER_DOMAIN: &str = "false-systems/sykli";

/// The shadow gate (S-7, X-2): opt-in via `SYKLI_PROOF_ENVELOPES=1`, default
/// off, mirroring `SYKLI_COMMIT_STATUS_V2=1`.
pub(crate) const PROOF_GATE: &str = "SYKLI_PROOF_ENVELOPES";

/// Proofs kept per clone before the oldest are evicted (S-3): mirrors the
/// runs policy's default budget (`DEFAULT_RUN_BUDGET` in runs.rs), read from
/// the same `SYKLI_RUN_BUDGET` variable.
const PROOF_BUDGET: usize = 100;

/// Tombstones of evicted proofs kept per clone (`proofs/pruned/`), mirroring
/// the runs policy's `TOMBSTONE_BUDGET` in runs.rs.
const PROOF_TOMBSTONE_BUDGET: usize = 1000;

fn err(e: impl fmt::Display) -> String {
    e.to_string()
}

/// The producer-side guard of OQ-1: a canonical document carries no
/// floating-point number, at any depth. (`canonical::decode` already refuses
/// them on read; this binds native values too, which JSON text cannot carry
/// NaN or Infinity as.)
fn reject_floats(value: &Value) -> Result<(), String> {
    match value {
        Value::Number(number) if number.is_f64() => {
            Err("a floating-point number in a canonical document".to_owned())
        }
        Value::Array(values) => {
            for value in values {
                reject_floats(value)?;
            }
            Ok(())
        }
        Value::Object(map) => {
            for value in map.values() {
                reject_floats(value)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Canonical bytes of a value under the CL-01 chosen form (OQ-1): exactly
/// serde_json's compact serialization of the code-point-sorted value, with
/// floating-point numbers rejected producer-side too. Existing identity
/// domains keep using `canonical::canonical` unchanged (X-1).
pub(crate) fn canonical_value(value: &Value) -> Result<Vec<u8>, String> {
    reject_floats(value)?;
    serde_json::to_vec(value).map_err(err)
}

/// The bare SHA-256 of `bytes` as `sha256:<64 lowercase hex>`, the CL-01 id
/// form (OQ-2), for the new content identities of this slice.
pub(crate) fn content_digest(bytes: &[u8]) -> String {
    format!("sha256:{}", crate::sha256(bytes))
}

/// Whether `text` is an envelope id: `sha256:` and 64 lowercase hex digits.
pub(crate) fn valid_id(text: &str) -> bool {
    let Some(hex) = text.strip_prefix("sha256:") else {
        return false;
    };
    hex.len() == 64
        && hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The value without its `id` field: the hash input (OQ-3 — a hash over bytes
/// containing itself would be circular).
pub(crate) fn without_id(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut map = map.clone();
            map.remove("id");
            Value::Object(map)
        }
        other => other.clone(),
    }
}

/// The domain-separated identity (OQ-2+OQ-3): `sha256:<64 lowercase hex>`
/// over `domain ‖ 0x00 ‖ canonical bytes` of the value **without** its `id`
/// field; `previous`, `coverage` and attestation sit inside the hashed bytes.
pub(crate) fn envelope_identity(domain: &str, value: &Value) -> Result<String, String> {
    let mut bytes = domain.as_bytes().to_vec();
    bytes.push(0);
    bytes.extend(canonical_value(&without_id(value))?);
    Ok(content_digest(&bytes))
}

/// Now as an RFC 3339 UTC timestamp with second precision, the shape the
/// contract's golden envelopes carry (`2026-12-28T12:00:00Z`).
pub(crate) fn now_rfc3339() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    rfc3339(seconds)
}

/// `seconds` since the Unix epoch as an RFC 3339 UTC timestamp.
fn rfc3339(seconds: u64) -> String {
    let days = i64::try_from(seconds / 86_400).unwrap_or(i64::MAX);
    let of_day = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        of_day / 3600,
        (of_day % 3600) / 60,
        of_day % 60
    )
}

/// The civil date (year, month, day) of `days` since 1970-01-01, by
/// Howard Hinnant's `civil_from_days` (public domain).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = (if z >= 0 { z } else { z - 146_096 }) / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    (year + if month <= 2 { 1 } else { 0 }, month, day)
}

/// The contract identity inside an input snapshot (S-1): its repo-relative
/// path or None, its canonical hash, and the lock file's own digest when a
/// lock exists (None when the contract runs unpinned).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct SnapshotContract {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) path: Option<String>,
    pub(crate) hash: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) lock_digest: Option<String>,
}

/// One task's declared-input identity inside an input snapshot (S-1): the
/// digests of what the task declares, keyed as the contract declares them.
/// Empty maps are omitted, so a task that declares nothing adds only its
/// name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct SnapshotTask {
    pub(crate) name: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) inputs: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) inherited: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) contract_inputs: BTreeMap<String, String>,
}

/// The input snapshot (CL-02-S S-1, ratified 2026-12-28): one identity for
/// the cache key (S-6) and the proof envelope (S-2). It names the exact
/// inputs an evaluation read — the contract (repo-relative path or None,
/// hash, lock file digest), the tree, each task's declared inputs, the
/// runtime fingerprint, the semantic evaluator identity (S-4) and the
/// evidence references — and nothing else: no recording time (S-8), no
/// absolute paths, no raw text (X-6).
///
/// `tree_oid` and `runtime_fingerprint` are optional so one schema serves
/// both consumers: a proof envelope's snapshot names the evaluated tree and
/// carries no runtime fingerprint (status probes no runtime), while a
/// cache-key snapshot names the runtime and leaves the tree out, keeping
/// cache keys content-scoped exactly as the legacy key is (a tree oid in the
/// key would invalidate every entry on any tree change, declared inputs
/// included, and `plan --explain` reads no tree).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct InputSnapshot {
    schema: String,
    pub(crate) contract: SnapshotContract,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) tree_oid: Option<String>,
    pub(crate) tasks: Vec<SnapshotTask>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) runtime_fingerprint: Option<String>,
    evaluator: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) evidence: Vec<String>,
}

impl InputSnapshot {
    /// A snapshot under this slice's schema and semantic evaluator identity.
    pub(crate) fn new(
        contract: SnapshotContract,
        tree_oid: Option<String>,
        tasks: Vec<SnapshotTask>,
        runtime_fingerprint: Option<String>,
        evidence: Vec<String>,
    ) -> Self {
        Self {
            schema: SNAPSHOT_SCHEMA.to_owned(),
            contract,
            tree_oid,
            tasks,
            runtime_fingerprint,
            evaluator: EVALUATOR.to_owned(),
            evidence,
        }
    }
}

/// The snapshot as a canonical value, its `schema` field included (inside
/// the hashed bytes, as every envelope field but `id` is, OQ-3).
pub(crate) fn snapshot_value(snapshot: &InputSnapshot) -> Result<Value, String> {
    serde_json::to_value(snapshot).map_err(err)
}

/// The snapshot's identity (S-1): the CL-01 domain-separated hash under
/// `sykli-input-snapshot.v1` — the one identity the cache key (S-6) and the
/// proof envelope (S-2) share.
pub(crate) fn snapshot_identity(snapshot: &InputSnapshot) -> Result<String, String> {
    envelope_identity(SNAPSHOT_SCHEMA, &snapshot_value(snapshot)?)
}

/// Whether the shadow gate (S-7) is on: `SYKLI_PROOF_ENVELOPES=1`, default
/// off. Read fresh on every call — never cached — so the gate can be toggled
/// between runs and a test controls it through the process environment.
pub(crate) fn gate_on() -> bool {
    std::env::var_os(PROOF_GATE).is_some_and(|value| value == "1")
}

/// The cache-key domain separator (S-6): the identity domain of the v2 cache
/// key, distinct from the snapshot's and the proof envelope's domains.
pub(crate) const CACHE_KEY_DOMAIN: &str = "sykli-cache-key.v1";

/// The S-6 cache key: `sha256("sykli-cache-key.v1" ‖ 0x00 ‖ snapshot_identity
/// ‖ 0x00 ‖ canonical(task) ‖ 0x00 ‖ canonical(after-keys))`, returned as BARE
/// 64-hex — it names a cache directory, so it carries no `sha256:` prefix and
/// no ':'. `snapshot` is the per-task input snapshot (S-1), `task` the FULL
/// canonical task (a changed run command still changes the key, as the legacy
/// key serialized the whole task) and `after` the after-keys map, both as
/// values to canonicalize. Pure: no file system, no git, no clock, no
/// environment — the gate state is the caller's, carried in the snapshot's
/// construction, so this is unit-testable directly.
pub(crate) fn cache_key(
    snapshot: &InputSnapshot,
    task: &Value,
    after: &Value,
) -> Result<String, String> {
    let identity = snapshot_identity(snapshot)?;
    let mut bytes = CACHE_KEY_DOMAIN.as_bytes().to_vec();
    bytes.push(0);
    bytes.extend(identity.as_bytes());
    bytes.push(0);
    bytes.extend(canonical_value(task)?);
    bytes.push(0);
    bytes.extend(canonical_value(after)?);
    Ok(crate::sha256(&bytes))
}

/// What the proof envelope records of one evaluation (S-2), bundled so the
/// builder takes a single argument. Every string and entry here is already
/// sanitized by the caller — the proof reuses the shadow v2 projection, so
/// X-6 (safe identifiers only) holds by construction. The timestamps are the
/// caller's, so a test pins them; both sit inside the hashed bytes (OQ-3),
/// `recorded_at` being adapter metadata, never an authority or ordering
/// input (ARC-003, S-8).
pub(crate) struct ProofFacts {
    pub(crate) commit: String,
    pub(crate) tree: String,
    pub(crate) contract_path: Option<String>,
    pub(crate) contract_hash: String,
    pub(crate) lock_digest: Option<String>,
    /// The verdict as the ratified v2 token (`proven`, `unknown`, …).
    pub(crate) verdict: String,
    pub(crate) conflict: Option<String>,
    pub(crate) trust: String,
    /// The sanitized, v2-shaped structured gaps of the evaluation.
    pub(crate) gaps: Vec<Value>,
    pub(crate) current: Vec<Value>,
    pub(crate) historical: Vec<Value>,
    pub(crate) runs: Vec<Value>,
    pub(crate) snapshot: InputSnapshot,
    pub(crate) observed_at: String,
    pub(crate) recorded_at: String,
}

/// Build the proof envelope: the value with its `id` field, and the canonical
/// bytes to store (the compact serialization of the sorted value, `id`
/// included). The id is computed over the value without the `id` field
/// (OQ-3), so adding it changes nothing (the contract's golden case
/// `golden-id-field-excluded-from-its-own-hash`).
///
/// The payload carries the D-03 result shape (X-3): the verdict, the
/// conflict, the sanitized evidence and runs, and the trust text; the
/// structured gaps live in `coverage` (inside the hashed bytes, OQ-3), whose
/// `state` is `complete` when the evaluation recorded no gap and `partial`
/// when it did — the spellings the contract's golden envelopes pin. The gap
/// objects keep their ratified v2 shape; no `kind` mapping is invented here
/// (OQ-6 remains open). `input_snapshot` embeds the full snapshot value
/// (envelope.v1.md §3 marks its shape unpinned, flagged for the next
/// contract review); `payload_sha256`, `attestation`, `causation`,
/// `correlation` and `previous` are omitted (unsigned by default, D-12
/// deferred; no chaining in this slice).
pub(crate) fn proof_envelope(facts: &ProofFacts) -> Result<(Value, Vec<u8>), String> {
    let mut contract = Map::new();
    contract.insert(
        "hash".to_owned(),
        Value::String(facts.contract_hash.clone()),
    );
    if let Some(path) = &facts.contract_path {
        contract.insert("path".to_owned(), Value::String(path.clone()));
    }
    if let Some(digest) = &facts.lock_digest {
        contract.insert("lock_digest".to_owned(), Value::String(digest.clone()));
    }
    let mut payload = Map::new();
    // The semantic evaluator identity of the snapshot this proof embeds
    // (S-4) — one source of truth, recorded beside the binary VERSION that
    // the producer instance carries.
    payload.insert(
        "evaluator".to_owned(),
        Value::String(facts.snapshot.evaluator.clone()),
    );
    payload.insert("verdict".to_owned(), Value::String(facts.verdict.clone()));
    payload.insert(
        "conflict".to_owned(),
        facts
            .conflict
            .as_ref()
            .map(|conflict| Value::String(conflict.clone()))
            .unwrap_or(Value::Null),
    );
    payload.insert("tree".to_owned(), Value::String(facts.tree.clone()));
    payload.insert("contract".to_owned(), Value::Object(contract));
    payload.insert("current".to_owned(), Value::Array(facts.current.clone()));
    payload.insert(
        "historical".to_owned(),
        Value::Array(facts.historical.clone()),
    );
    payload.insert("runs".to_owned(), Value::Array(facts.runs.clone()));
    payload.insert("trust".to_owned(), Value::String(facts.trust.clone()));

    let mut subject = Map::new();
    subject.insert("type".to_owned(), Value::String("commit".to_owned()));
    subject.insert("id".to_owned(), Value::String(facts.commit.clone()));

    let mut producer = Map::new();
    producer.insert(
        "domain".to_owned(),
        Value::String(PRODUCER_DOMAIN.to_owned()),
    );
    producer.insert(
        "instance".to_owned(),
        Value::String(format!("sykli/{}", crate::VERSION)),
    );

    let mut coverage = Map::new();
    coverage.insert("gaps".to_owned(), Value::Array(facts.gaps.clone()));
    coverage.insert(
        "state".to_owned(),
        Value::String(
            if facts.gaps.is_empty() {
                "complete"
            } else {
                "partial"
            }
            .to_owned(),
        ),
    );

    let mut value = Map::new();
    value.insert("coverage".to_owned(), Value::Object(coverage));
    value.insert(
        "input_snapshot".to_owned(),
        snapshot_value(&facts.snapshot)?,
    );
    value.insert(
        "observed_at".to_owned(),
        Value::String(facts.observed_at.clone()),
    );
    value.insert("payload".to_owned(), Value::Object(payload));
    value.insert("producer".to_owned(), Value::Object(producer));
    value.insert(
        "recorded_at".to_owned(),
        Value::String(facts.recorded_at.clone()),
    );
    value.insert("schema".to_owned(), Value::String(PROOF_SCHEMA.to_owned()));
    value.insert("subject".to_owned(), Value::Object(subject));
    let mut value = Value::Object(value);
    let id = envelope_identity(PROOF_SCHEMA, &value)?;
    value
        .as_object_mut()
        .expect("the envelope is an object")
        .insert("id".to_owned(), Value::String(id));
    let bytes = canonical_value(&value)?;
    Ok((value, bytes))
}

/// `<common>/sykli/proofs`: the content-addressed proof store (S-2).
pub(crate) fn proofs_directory(common: &Path) -> PathBuf {
    common.join("sykli").join("proofs")
}

/// The file name of a proof envelope: its id's bare digest, so the store is
/// content-addressed and every proof is a new immutable file, never an edit
/// (ARC-004). The `sha256:` prefix is stripped — S-2 spells the store
/// `<sha256>.json`, and a name carries no `:` (Windows-safe).
pub(crate) fn proof_file_name(id: &str) -> String {
    format!("{}.json", id.strip_prefix("sha256:").unwrap_or(id))
}

/// The proof budget, read exactly as the runs policy reads `SYKLI_RUN_BUDGET`
/// (default `PROOF_BUDGET`; 0 keeps every proof).
fn proof_budget() -> usize {
    std::env::var("SYKLI_RUN_BUDGET")
        .ok()
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(PROOF_BUDGET)
}

/// `<common>/<components…>`, verified component by component, never through
/// a symbolic link (as the occurrence store verifies its own directory):
/// each component must be a real directory, created when `create` and
/// absent. Err when a component is a link or not a directory, or is absent
/// without `create`.
fn verified_directory(common: &Path, components: &[&str], create: bool) -> Result<PathBuf, String> {
    let mut path = common.to_owned();
    for component in components {
        path.push(component);
        if create {
            match fs::create_dir(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(err(error)),
            }
        }
        let meta = fs::symlink_metadata(&path).map_err(err)?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(format!(
                "{} is not a real directory; not writing through it",
                path.display()
            ));
        }
    }
    Ok(path)
}

/// Publish a proof envelope under `<common>/sykli/proofs/` (S-2), with the
/// retention budget given (S-3): the directory is verified component by
/// component, never through a symbolic link, and the bytes go through
/// `canonical::publish` — a synced temporary, an exclusive hard link, a
/// synced directory; an identical file already there is accepted, a
/// differing one is a conflict. Retention runs on every publish, as the
/// occurrence store's does.
pub(crate) fn publish_proof(common: &Path, id: &str, bytes: &[u8]) -> Result<(), String> {
    publish_proof_with_budget(common, id, bytes, proof_budget())
}

/// `publish_proof` with an explicit retention budget, so a test pins the
/// policy without reading the process environment.
fn publish_proof_with_budget(
    common: &Path,
    id: &str,
    bytes: &[u8],
    budget: usize,
) -> Result<(), String> {
    if !valid_id(id) {
        return Err(format!("invalid proof id {id:?}"));
    }
    // Verified component by component, never through a symbolic link.
    verified_directory(common, &["sykli", "proofs"], true)?;
    crate::canonical::publish(&proofs_directory(common).join(proof_file_name(id)), bytes)?;
    prune_proofs(common, budget)
}

/// Whether a path is a well-named proof file: `<64 lowercase hex>.json`.
/// Temporaries and the `pruned/` directory never count.
fn is_proof_file(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "json")
        && path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .is_some_and(|stem| {
                stem.len() == 64
                    && stem
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
}

/// Retention of the proof store (S-3), mirroring the runs policy: at most
/// `budget` proofs, the oldest evicted first, each eviction leaving a
/// tombstone in `proofs/pruned/` before the file is removed, and at most
/// `PROOF_TOMBSTONE_BUDGET` tombstones, the oldest removed first. Eviction
/// orders by the proof's own `recorded_at` (ties by id) — derived from
/// content, deterministic on every filesystem — and an unreadable proof
/// orders first, as a run whose first record is unreadable orders oldest.
fn prune_proofs(common: &Path, budget: usize) -> Result<(), String> {
    if budget == 0 {
        return Ok(());
    }
    // Read-only verification: a link or a non-directory means retention
    // stops here, never reads or removes through it. Retention is
    // best-effort and must never destroy evidence it cannot verify.
    let Ok(directory) = verified_directory(common, &["sykli", "proofs"], false) else {
        return Ok(());
    };
    let Ok(entries) = fs::read_dir(&directory) else {
        return Ok(());
    };
    let proofs = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|entry| entry.path())
        .filter(|path| is_proof_file(path))
        .collect::<Vec<_>>();
    if proofs.len() <= budget {
        return Ok(());
    }
    let mut keyed = proofs
        .into_iter()
        .map(|path| {
            let recorded = fs::read(&path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                .and_then(|value| value["recorded_at"].as_str().map(str::to_owned))
                .unwrap_or_default();
            let id = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or("")
                .to_owned();
            (recorded, id, path)
        })
        .collect::<Vec<_>>();
    keyed.sort();
    let over = keyed.len() - budget;
    for (_, _, path) in keyed.into_iter().take(over) {
        // The tombstone is written before the file goes, as a run's is, and
        // the file goes only when the tombstone was written: an unwritable
        // tombstone directory keeps the proof rather than destroying the
        // evidence silently (mirroring remove_run for runs).
        if note_pruned_proof(common, &path).is_ok() {
            let _ = fs::remove_file(&path);
        }
    }
    bound_proof_tombstones(common)
}

/// `<common>/sykli/proofs/pruned`: a note of each evicted proof, at most
/// `PROOF_TOMBSTONE_BUDGET`, the oldest removed first.
#[cfg(test)]
fn proof_tombstones(common: &Path) -> PathBuf {
    proofs_directory(common).join("pruned")
}

/// Write the tombstone of the proof in `path`, about to be evicted (S-3),
/// mirroring `note_pruned` for runs: what the proof said (its subject,
/// verdict and recording time) is read from the file; an unreadable proof
/// leaves an `unreadable` note saying so. The first note stands — but only
/// a real, readable tombstone of this proof counts (review fix): a
/// directory, a symbolic link, or an unrelated file at the path means no
/// valid eviction record exists, so the write fails and retention keeps
/// the proof rather than destroying evidence silently.
fn note_pruned_proof(common: &Path, path: &Path) -> Result<(), String> {
    let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
        return Ok(());
    };
    let directory = verified_directory(common, &["sykli", "proofs", "pruned"], true)?;
    let tombstone = directory.join(format!("{stem}.json"));
    let id = format!("sha256:{stem}");
    match fs::symlink_metadata(&tombstone) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_file() => {
            return Err(format!(
                "{} is not a regular file; not replacing it",
                tombstone.display()
            ));
        }
        Ok(_) => {
            let valid = fs::read(&tombstone)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                .is_some_and(|note| {
                    note["schema"].as_str() == Some(TOMBSTONE_SCHEMA)
                        && note["id"].as_str() == Some(id.as_str())
                });
            if valid {
                return Ok(());
            }
            return Err(format!(
                "{} is not a tombstone of this proof; not replacing it",
                tombstone.display()
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(err(error)),
    }
    let note = match fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
    {
        Some(proof) => serde_json::json!({
            "schema": TOMBSTONE_SCHEMA,
            "id": id,
            "pruned_at_ms": crate::canonical::now(),
            "subject": proof["subject"],
            "verdict": proof["payload"]["verdict"],
            "recorded_at": proof["recorded_at"],
        }),
        None => serde_json::json!({
            "schema": TOMBSTONE_SCHEMA,
            "id": id,
            "pruned_at_ms": crate::canonical::now(),
            "state": "unreadable",
            "subject": Value::Null,
            "verdict": Value::Null,
            "recorded_at": Value::Null,
        }),
    };
    crate::canonical::publish(&tombstone, &serde_json::to_vec(&note).map_err(err)?)
}

/// Keep at most `PROOF_TOMBSTONE_BUDGET` tombstones, the oldest removed
/// first, mirroring `bound_tombstones` for runs. The directory is verified
/// read-only, never followed through a link, and only real files count — a
/// link named like a tombstone is left alone, never removed through.
fn bound_proof_tombstones(common: &Path) -> Result<(), String> {
    let Ok(directory) = verified_directory(common, &["sykli", "proofs", "pruned"], false) else {
        return Ok(());
    };
    let Ok(entries) = fs::read_dir(&directory) else {
        return Ok(());
    };
    let mut notes = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect::<Vec<_>>();
    if notes.len() <= PROOF_TOMBSTONE_BUDGET {
        return Ok(());
    }
    notes.sort();
    let over = notes.len() - PROOF_TOMBSTONE_BUDGET;
    for (_, path) in notes.into_iter().take(over) {
        let _ = fs::remove_file(path);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The contract's golden group, pinned verbatim from false-brain
    /// `agent-tooling/contracts/envelope.v1.vectors.json` (2026-12-28): the
    /// domain is the contract's own schema ID, so these vectors check this
    /// implementation against the contract's bytes, not against itself.
    const GOLDEN_DOMAIN: &str = "false-protocol/envelope.v1";

    fn golden_input() -> Value {
        crate::canonical::decode(
            br#"{"schema":"false-protocol/envelope.v1","producer":{"domain":"false-systems/sykli","instance":"review-1"},"subject":{"type":"tree","id":"cafe02da4b"},"observed_at":"2026-12-28T12:00:00Z","recorded_at":"2026-12-28T12:00:01Z","payload":{"verdict":"passed"},"coverage":{"state":"complete","gaps":[]}}"#,
        )
        .unwrap()
    }

    #[test]
    fn golden_minimal_envelope() {
        let value = golden_input();
        assert_eq!(
            String::from_utf8(canonical_value(&value).unwrap()).unwrap(),
            r#"{"coverage":{"gaps":[],"state":"complete"},"observed_at":"2026-12-28T12:00:00Z","payload":{"verdict":"passed"},"producer":{"domain":"false-systems/sykli","instance":"review-1"},"recorded_at":"2026-12-28T12:00:01Z","schema":"false-protocol/envelope.v1","subject":{"id":"cafe02da4b","type":"tree"}}"#
        );
        assert_eq!(
            envelope_identity(GOLDEN_DOMAIN, &value).unwrap(),
            "sha256:bf69914b999ddc8bc8129e7f0d19b364351c368f47b35a99b7638b68600620eb"
        );
    }

    #[test]
    fn golden_subject_type_changes_the_id() {
        let mut value = golden_input();
        value["subject"]["type"] = Value::String("commit".to_owned());
        assert_eq!(
            envelope_identity(GOLDEN_DOMAIN, &value).unwrap(),
            "sha256:eef582e693969329f95fa97f08deb712b9c3ed56b3bcced1749014c803913f71"
        );
    }

    #[test]
    fn golden_non_utf8_payload_as_byte_array() {
        let mut value = golden_input();
        value["payload"] = crate::canonical::decode(br#"{"data":[0,255,10]}"#).unwrap();
        assert_eq!(
            String::from_utf8(canonical_value(&value["payload"]).unwrap()).unwrap(),
            r#"{"data":[0,255,10]}"#
        );
        assert_eq!(
            envelope_identity(GOLDEN_DOMAIN, &value).unwrap(),
            "sha256:148b220e96aba1d9270c603a5e8f67f93713417c0f1d65a014b8aceddd89559a"
        );
    }

    #[test]
    fn golden_id_field_excluded_from_its_own_hash() {
        let mut value = golden_input();
        value["id"] = Value::String(
            "sha256:bf69914b999ddc8bc8129e7f0d19b364351c368f47b35a99b7638b68600620eb".to_owned(),
        );
        assert_eq!(
            envelope_identity(GOLDEN_DOMAIN, &value).unwrap(),
            "sha256:bf69914b999ddc8bc8129e7f0d19b364351c368f47b35a99b7638b68600620eb"
        );
    }

    #[test]
    fn golden_previous_field_inside_hash() {
        let mut value = golden_input();
        value["previous"] = Value::Array(vec![Value::String(
            "sha256:0000000000000000000000000000000000000000000000000000000000000000".to_owned(),
        )]);
        assert_eq!(
            envelope_identity(GOLDEN_DOMAIN, &value).unwrap(),
            "sha256:67f90b3925ce2c4f07e16860edbf8a665c373afc7b217bdf7f4d530691d0092d"
        );
    }

    #[test]
    fn golden_coverage_change_changes_the_id() {
        let mut value = golden_input();
        value["coverage"] =
            crate::canonical::decode(br#"{"state":"partial","gaps":[{"kind":"unreadable"}]}"#)
                .unwrap();
        assert_eq!(
            envelope_identity(GOLDEN_DOMAIN, &value).unwrap(),
            "sha256:7cbc0362eb637e789ac024ca5c59e392f60cdc241aa98bdc469dba92ed2248a3"
        );
    }

    #[test]
    fn golden_attestation_field_inside_hash() {
        let mut value = golden_input();
        value["attestation"] =
            crate::canonical::decode(br#"{"kind":"person-review","by":"yair"}"#).unwrap();
        assert_eq!(
            envelope_identity(GOLDEN_DOMAIN, &value).unwrap(),
            "sha256:3659e74000398fea8736513dddb90feb466413e58e2cdf4fc5b9628cce6ab0c9"
        );
    }

    // ---- the canonicalization group -------------------------------------

    #[test]
    fn key_order_is_sorted_at_every_depth() {
        let value = crate::canonical::decode(br#"{"b":1,"a":2,"c":{"z":0,"y":1}}"#).unwrap();
        assert_eq!(
            String::from_utf8(canonical_value(&value).unwrap()).unwrap(),
            r#"{"a":2,"b":1,"c":{"y":1,"z":0}}"#
        );
    }

    #[test]
    fn duplicate_keys_are_rejected() {
        assert!(crate::canonical::decode::<Value>(br#"{"a":1,"a":2}"#).is_err());
        assert!(crate::canonical::decode::<Value>(br#"{"a":{"x":1,"x":2}}"#).is_err());
        assert!(crate::canonical::decode::<Value>(br#"[{"a":1,"a":2}]"#).is_err());
    }

    #[test]
    fn floating_point_numbers_are_rejected() {
        assert!(crate::canonical::decode::<Value>(br#"{"a":1.5}"#).is_err());
        assert!(crate::canonical::decode::<Value>(br#"{"a":{"b":2.0}}"#).is_err());
        // The producer-side guard binds native values too, which JSON text
        // cannot carry NaN or Infinity as.
        let mut value = golden_input();
        value["payload"] = Value::from(1.5);
        assert!(canonical_value(&value).is_err());
        assert!(envelope_identity(GOLDEN_DOMAIN, &value).is_err());
    }

    #[test]
    fn a_document_must_be_valid_utf8() {
        assert!(crate::canonical::decode::<Value>(&[0xFF, 0xFE, 0x00]).is_err());
    }

    #[test]
    fn domain_separation() {
        let value = golden_input();
        let one = envelope_identity(GOLDEN_DOMAIN, &value).unwrap();
        // The same canonical bytes under another schema never collide.
        assert_ne!(envelope_identity(PROOF_SCHEMA, &value).unwrap(), one);
        assert_ne!(envelope_identity(SNAPSHOT_SCHEMA, &value).unwrap(), one);
        // The same domain and bytes always agree.
        assert_eq!(envelope_identity(GOLDEN_DOMAIN, &value).unwrap(), one);
    }

    #[test]
    fn ids_are_sha256_prefixed_lowercase_hex() {
        let id = content_digest(b"sykli");
        assert!(valid_id(&id));
        assert_eq!(id.len(), "sha256:".len() + 64);
        assert!(!valid_id("sha256:short"));
        assert!(!valid_id(id.trim_start_matches("sha256:")));
        assert!(!valid_id(&id.to_uppercase()));
        assert!(!valid_id(""));
    }

    // ---- the clock --------------------------------------------------------

    #[test]
    fn rfc3339_pins_known_instants() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(1_798_459_200), "2026-12-28T12:00:00Z");
        assert_eq!(rfc3339(1_798_459_201), "2026-12-28T12:00:01Z");
        // A leap day, and the day after it.
        assert_eq!(rfc3339(951_825_600), "2000-02-29T12:00:00Z");
        assert_eq!(rfc3339(951_912_000), "2000-03-01T12:00:00Z");
        assert_eq!(rfc3339(86_400), "1970-01-02T00:00:00Z");
    }

    // ---- the input snapshot (S-1, S-4) ------------------------------------

    fn snapshot() -> InputSnapshot {
        InputSnapshot::new(
            SnapshotContract {
                path: Some("sykli.json".to_owned()),
                hash: "a".repeat(64),
                lock_digest: Some("b".repeat(64)),
            },
            Some("c".repeat(40)),
            vec![SnapshotTask {
                name: "test".to_owned(),
                inputs: BTreeMap::from([("src/lib.rs".to_owned(), "d".repeat(64))]),
                inherited: BTreeMap::new(),
                contract_inputs: BTreeMap::new(),
            }],
            Some("shell:sha256:e".to_owned()),
            vec!["f".repeat(64)],
        )
    }

    #[test]
    fn the_snapshot_records_the_semantic_evaluator_beside_the_binary_version() {
        // S-4: the snapshot names the semantic identity, not the binary
        // VERSION, so a release does not by itself change every snapshot.
        assert_eq!(EVALUATOR, "sykli-proof-evaluator.v1");
        assert_ne!(EVALUATOR, crate::VERSION);
        let value = snapshot_value(&snapshot()).unwrap();
        assert_eq!(value["schema"], Value::String(SNAPSHOT_SCHEMA.to_owned()));
        assert_eq!(value["evaluator"], Value::String(EVALUATOR.to_owned()));
    }

    #[test]
    fn the_snapshot_identity_is_deterministic_and_domain_separated() {
        let one = snapshot_identity(&snapshot()).unwrap();
        assert!(valid_id(&one));
        assert_eq!(snapshot_identity(&snapshot()).unwrap(), one);
        // The same bytes under the proof schema never collide (OQ-2).
        let value = snapshot_value(&snapshot()).unwrap();
        assert_ne!(envelope_identity(PROOF_SCHEMA, &value).unwrap(), one);
    }

    #[test]
    fn every_snapshot_field_changes_the_identity() {
        let one = snapshot_identity(&snapshot()).unwrap();

        let mut changed = snapshot();
        changed.evidence.push("0".repeat(64));
        assert_ne!(
            snapshot_identity(&changed).unwrap(),
            one,
            "evidence refs change the id"
        );

        let mut changed = snapshot();
        changed.contract.hash = "0".repeat(64);
        assert_ne!(
            snapshot_identity(&changed).unwrap(),
            one,
            "the contract hash changes the id"
        );

        let mut changed = snapshot();
        changed.contract.lock_digest = None;
        assert_ne!(
            snapshot_identity(&changed).unwrap(),
            one,
            "the lock digest changes the id"
        );

        let mut changed = snapshot();
        changed.tree_oid = Some("0".repeat(40));
        assert_ne!(
            snapshot_identity(&changed).unwrap(),
            one,
            "the tree changes the id"
        );

        let mut changed = snapshot();
        changed.tasks[0]
            .inputs
            .insert("Cargo.toml".to_owned(), "0".repeat(64));
        assert_ne!(
            snapshot_identity(&changed).unwrap(),
            one,
            "a task input changes the id"
        );

        let mut changed = snapshot();
        changed.runtime_fingerprint = Some("shell:sha256:0".to_owned());
        assert_ne!(
            snapshot_identity(&changed).unwrap(),
            one,
            "the runtime fingerprint changes the id"
        );
    }

    #[test]
    fn the_snapshot_carries_no_recording_time() {
        // S-8: the evaluator's payload comparison — the snapshot identity the
        // cache key is built on — excludes recording time by construction:
        // the snapshot has no timestamp field at all, so two snapshots of
        // the same inputs are the same snapshot whenever they were taken.
        let value = snapshot_value(&snapshot()).unwrap();
        let object = value.as_object().unwrap();
        assert!(!object.contains_key("recorded_at"));
        assert!(!object.contains_key("observed_at"));
        assert_eq!(
            snapshot_identity(&snapshot()).unwrap(),
            snapshot_identity(&snapshot()).unwrap()
        );
    }

    #[test]
    fn the_snapshot_omits_absent_optionals() {
        let snapshot = InputSnapshot::new(
            SnapshotContract {
                path: None,
                hash: "a".repeat(64),
                lock_digest: None,
            },
            None,
            vec![SnapshotTask {
                name: "t".to_owned(),
                ..SnapshotTask::default()
            }],
            None,
            Vec::new(),
        );
        let value = snapshot_value(&snapshot).unwrap();
        let object = value.as_object().unwrap();
        assert!(!object.contains_key("tree_oid"));
        assert!(!object.contains_key("runtime_fingerprint"));
        assert!(!object.contains_key("evidence"));
        assert!(!value["contract"].as_object().unwrap().contains_key("path"));
        assert!(
            !value["contract"]
                .as_object()
                .unwrap()
                .contains_key("lock_digest")
        );
        assert!(
            value["tasks"][0]
                .as_object()
                .unwrap()
                .get("inputs")
                .is_none()
        );
    }

    // ---- the S-6 cache key ------------------------------------------------

    fn cache_task() -> Value {
        json!({"name": "test", "run": "cargo test", "inputs": ["src/lib.rs"]})
    }

    fn cache_after() -> Value {
        json!({"build": "k".repeat(64)})
    }

    #[test]
    fn the_cache_key_is_deterministic_and_bare_hex() {
        let one = cache_key(&snapshot(), &cache_task(), &cache_after()).unwrap();
        assert_eq!(
            cache_key(&snapshot(), &cache_task(), &cache_after()).unwrap(),
            one,
            "the same inputs always key the same"
        );
        // Bare 64-hex: the key names a cache directory, so it carries no
        // `sha256:` prefix and no ':' (unlike the envelope id form).
        assert_eq!(one.len(), 64);
        assert!(
            one.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "lowercase hex only: {one}"
        );
        assert!(!one.contains(':'));
    }

    #[test]
    fn the_cache_key_bytes_are_the_ratified_form() {
        // Pins the exact S-6 byte structure — domain ‖ 0x00 ‖ snapshot_identity
        // ‖ 0x00 ‖ canonical(task) ‖ 0x00 ‖ canonical(after-keys) — by
        // recomputing it independently. Dropping the domain separator, a 0x00,
        // or reordering the components changes the key and fails here.
        let snapshot = snapshot();
        let task = cache_task();
        let after = cache_after();
        let identity = snapshot_identity(&snapshot).unwrap();
        let mut bytes = CACHE_KEY_DOMAIN.as_bytes().to_vec();
        bytes.push(0);
        bytes.extend(identity.as_bytes());
        bytes.push(0);
        bytes.extend(canonical_value(&task).unwrap());
        bytes.push(0);
        bytes.extend(canonical_value(&after).unwrap());
        assert_eq!(
            cache_key(&snapshot, &task, &after).unwrap(),
            crate::sha256(&bytes)
        );
        assert_eq!(CACHE_KEY_DOMAIN, "sykli-cache-key.v1");
    }

    #[test]
    fn the_cache_key_is_domain_separated_from_the_snapshot_identity() {
        // The key is not the snapshot identity it is built on: a different
        // domain and a bare-hex form, so a snapshot id never names a cache
        // directory and vice versa.
        let key = cache_key(&snapshot(), &cache_task(), &cache_after()).unwrap();
        let identity = snapshot_identity(&snapshot()).unwrap();
        assert_ne!(key, identity);
        assert_ne!(key, identity.trim_start_matches("sha256:"));
    }

    #[test]
    fn every_cache_key_input_changes_the_key() {
        let one = cache_key(&snapshot(), &cache_task(), &cache_after()).unwrap();

        let mut changed = snapshot();
        changed.contract.hash = "0".repeat(64);
        assert_ne!(
            cache_key(&changed, &cache_task(), &cache_after()).unwrap(),
            one,
            "the contract hash changes the key"
        );

        let mut changed = snapshot();
        changed.contract.lock_digest = None;
        assert_ne!(
            cache_key(&changed, &cache_task(), &cache_after()).unwrap(),
            one,
            "the lock digest changes the key"
        );

        let mut changed = snapshot();
        changed.runtime_fingerprint = Some("shell:sha256:0".to_owned());
        assert_ne!(
            cache_key(&changed, &cache_task(), &cache_after()).unwrap(),
            one,
            "the runtime fingerprint changes the key"
        );

        let mut changed = snapshot();
        changed.tasks[0]
            .inputs
            .insert("Cargo.toml".to_owned(), "0".repeat(64));
        assert_ne!(
            cache_key(&changed, &cache_task(), &cache_after()).unwrap(),
            one,
            "a task input digest changes the key"
        );

        // The full task: a changed run command changes the key.
        let mut task = cache_task();
        task["run"] = Value::String("cargo build".to_owned());
        assert_ne!(
            cache_key(&snapshot(), &task, &cache_after()).unwrap(),
            one,
            "the task changes the key"
        );

        // The after-keys.
        let mut after = cache_after();
        after["build"] = Value::String("0".repeat(64));
        assert_ne!(
            cache_key(&snapshot(), &cache_task(), &after).unwrap(),
            one,
            "the after-keys change the key"
        );
    }

    #[test]
    fn the_cache_key_uses_the_full_task_not_just_its_name() {
        // Mutation pin: keying on the task name alone would let a changed run
        // command reuse a cached pass. Two tasks with the same name but
        // different commands must key differently.
        let a = json!({"name": "test", "run": "cargo test"});
        let b = json!({"name": "test", "run": "cargo build"});
        assert_ne!(
            cache_key(&snapshot(), &a, &cache_after()).unwrap(),
            cache_key(&snapshot(), &b, &cache_after()).unwrap()
        );
    }

    #[test]
    fn the_cache_key_binds_the_semantic_evaluator_not_the_binary_version() {
        // Mutation pin (S-4): swapping the evaluator back to the binary
        // VERSION would invalidate every entry on each release, destroying the
        // hit rate. The evaluator rides inside the snapshot identity, so the
        // key changes with it.
        let one = cache_key(&snapshot(), &cache_task(), &cache_after()).unwrap();
        let mut changed = snapshot();
        changed.evaluator = crate::VERSION.to_owned();
        assert_ne!(
            cache_key(&changed, &cache_task(), &cache_after()).unwrap(),
            one,
            "the evaluator changes the key"
        );
        assert_ne!(EVALUATOR, crate::VERSION);
    }

    // ---- the proof envelope (S-2, S-8) ------------------------------------

    fn facts() -> ProofFacts {
        ProofFacts {
            commit: "0".repeat(40),
            tree: "c".repeat(40),
            contract_path: Some("sykli.json".to_owned()),
            contract_hash: "a".repeat(64),
            lock_digest: Some("b".repeat(64)),
            verdict: "proven".to_owned(),
            conflict: None,
            trust: "trusted-local-coordinator-and-journal; no authenticity claim".to_owned(),
            gaps: Vec::new(),
            current: vec![json!({"digest": "d".repeat(64), "judgement": "verified"})],
            historical: Vec::new(),
            runs: vec![json!({"run": "e".repeat(64), "state": "completed"})],
            snapshot: snapshot(),
            observed_at: "2026-12-28T12:00:00Z".to_owned(),
            recorded_at: "2026-12-28T12:00:01Z".to_owned(),
        }
    }

    #[test]
    fn the_proof_envelope_carries_safe_identifiers_only() {
        let (value, bytes) = proof_envelope(&facts()).unwrap();
        let text = String::from_utf8(bytes.clone()).unwrap();
        // X-6: no absolute paths and no machine names in the envelope.
        assert!(!text.contains("/Users"), "{text}");
        assert!(!text.contains("/private"), "{text}");
        assert_eq!(value["schema"], Value::String(PROOF_SCHEMA.to_owned()));
        assert_eq!(value["subject"]["type"], Value::String("commit".to_owned()));
        assert_eq!(value["subject"]["id"], Value::String("0".repeat(40)));
        assert_eq!(
            value["producer"]["domain"],
            Value::String(PRODUCER_DOMAIN.to_owned())
        );
        // S-4: the binary version rides in the producer instance, beside the
        // semantic evaluator identity in the payload.
        assert_eq!(
            value["producer"]["instance"],
            Value::String(format!("sykli/{}", crate::VERSION))
        );
        assert_eq!(
            value["payload"]["evaluator"],
            Value::String(EVALUATOR.to_owned())
        );
        assert_eq!(
            value["payload"]["verdict"],
            Value::String("proven".to_owned())
        );
        assert!(value["payload"]["conflict"].is_null());
        assert_eq!(
            value["coverage"]["state"],
            Value::String("complete".to_owned())
        );
        assert_eq!(value["coverage"]["gaps"], json!([]));
        // The input snapshot rides inside the hashed bytes (OQ-3).
        assert_eq!(
            value["input_snapshot"]["schema"],
            Value::String(SNAPSHOT_SCHEMA.to_owned())
        );
        // The stored bytes are the canonical form, and the id verifies.
        let id = value["id"].as_str().unwrap().to_owned();
        assert!(valid_id(&id));
        assert_eq!(envelope_identity(PROOF_SCHEMA, &value).unwrap(), id);
        assert_eq!(canonical_value(&value).unwrap(), bytes);
    }

    #[test]
    fn recorded_at_sits_inside_the_hashed_bytes() {
        // S-8: recording time is inside the envelope's hashed bytes per the
        // chosen form — two recordings of one evaluation at different times
        // are two distinct, content-addressed proofs — while the evaluation
        // payload they compare (the input snapshot) carries no recording
        // time at all (see the_snapshot_carries_no_recording_time).
        let (one, _) = proof_envelope(&facts()).unwrap();
        let mut other = facts();
        other.recorded_at = "2026-12-28T12:00:02Z".to_owned();
        let (two, _) = proof_envelope(&other).unwrap();
        assert_ne!(one["id"], two["id"]);
        assert_eq!(one["input_snapshot"], two["input_snapshot"]);
    }

    #[test]
    fn gaps_make_the_coverage_partial_and_change_the_id() {
        let (clean, _) = proof_envelope(&facts()).unwrap();
        let mut with_gaps = facts();
        with_gaps.gaps = vec![json!({
            "code": "unreadable_receipt",
            "run": Value::Null,
            "record": "rcpt_0.json",
            "path": Value::Null,
            "scope": "clone-unknown",
            "affects_current": true,
            "message": "its receipt is missing",
        })];
        with_gaps.verdict = "unknown".to_owned();
        let (valued, _) = proof_envelope(&with_gaps).unwrap();
        assert_eq!(
            valued["coverage"]["state"],
            Value::String("partial".to_owned())
        );
        assert_eq!(valued["coverage"]["gaps"].as_array().unwrap().len(), 1);
        assert_ne!(clean["id"], valued["id"], "coverage sits inside the hash");
    }

    #[test]
    fn the_proof_file_name_is_the_bare_digest() {
        let id = "sha256:bf69914b999ddc8bc8129e7f0d19b364351c368f47b35a99b7638b68600620eb";
        assert_eq!(
            proof_file_name(id),
            "bf69914b999ddc8bc8129e7f0d19b364351c368f47b35a99b7638b68600620eb.json"
        );
        assert!(!proof_file_name(id).contains(':'));
    }

    // ---- publication and retention (S-2, S-3) ------------------------------

    /// A temp common dir per test, removed on drop.
    struct Common(PathBuf);

    impl Common {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "sykli-proof-{name}-{}-{}",
                std::process::id(),
                crate::canonical::NONCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Common(path)
        }
    }

    impl Drop for Common {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Publish one proof with a distinct commit and recording second, so
    /// every proof has a distinct id and a distinct eviction order key. The
    /// budget is explicit, so the process environment cannot change what
    /// the test publishes.
    fn publish(common: &Common, marker: u8) -> String {
        let mut facts = facts();
        facts.commit = format!("{marker:040x}");
        facts.recorded_at = format!("2026-12-28T12:00:{:02}Z", marker);
        let (value, bytes) = proof_envelope(&facts).unwrap();
        let id = value["id"].as_str().unwrap().to_owned();
        publish_proof_with_budget(&common.0, &id, &bytes, PROOF_BUDGET).unwrap();
        id
    }

    fn kept_proofs(common: &Common) -> Vec<String> {
        let mut kept = fs::read_dir(proofs_directory(&common.0))
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
            .map(|entry| entry.path())
            .filter(|path| is_proof_file(path))
            .filter_map(|path| {
                path.file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
            })
            .collect::<Vec<_>>();
        kept.sort();
        kept
    }

    #[test]
    fn a_published_proof_is_content_addressed_and_immutable() {
        let common = Common::new("publish");
        let id = publish(&common, 1);
        let path = proofs_directory(&common.0).join(proof_file_name(&id));
        let bytes = fs::read(&path).unwrap();
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["id"], Value::String(id.clone()));
        assert_eq!(envelope_identity(PROOF_SCHEMA, &value).unwrap(), id);
        // Re-publishing the identical bytes is accepted; differing bytes at
        // the same name are a conflict, never an overwrite (ARC-004).
        publish_proof_with_budget(&common.0, &id, &bytes, PROOF_BUDGET).unwrap();
        let mut tampered = value.clone();
        tampered["payload"]["verdict"] = Value::String("failed".to_owned());
        let tampered = canonical_value(&tampered).unwrap();
        assert!(publish_proof_with_budget(&common.0, &id, &tampered, PROOF_BUDGET).is_err());
        // An invalid id is refused before anything is written.
        assert!(publish_proof_with_budget(&common.0, "sha256:short", b"{}", PROOF_BUDGET).is_err());
    }

    #[test]
    fn retention_evicts_the_oldest_first_and_leaves_a_tombstone() {
        let common = Common::new("retention");
        let ids = (1..=5u8)
            .map(|marker| publish(&common, marker))
            .collect::<Vec<_>>();
        assert_eq!(kept_proofs(&common).len(), 5);
        // The budget is a parameter of the policy, so the test pins the
        // order without touching the process environment.
        prune_proofs(&common.0, 3).unwrap();
        let kept = kept_proofs(&common);
        assert_eq!(kept.len(), 3, "at most the budget is kept");
        let bare = |id: &str| id.trim_start_matches("sha256:").to_owned();
        assert!(
            !kept.contains(&bare(&ids[0])),
            "the oldest is evicted first"
        );
        assert!(!kept.contains(&bare(&ids[1])));
        assert!(kept.contains(&bare(&ids[4])), "the newest is kept");
        // Each eviction left a tombstone saying what the proof was.
        let note = fs::read(proof_tombstones(&common.0).join(proof_file_name(&ids[0]))).unwrap();
        let note: Value = serde_json::from_slice(&note).unwrap();
        assert_eq!(note["schema"], Value::String(TOMBSTONE_SCHEMA.to_owned()));
        assert_eq!(note["id"], Value::String(ids[0].clone()));
        assert_eq!(note["verdict"], Value::String("proven".to_owned()));
        assert_eq!(
            note["recorded_at"],
            Value::String("2026-12-28T12:00:01Z".to_owned())
        );
        // A zero budget keeps every proof, as the runs policy does.
        let common = Common::new("zero");
        for marker in 1..=4u8 {
            publish(&common, marker);
        }
        prune_proofs(&common.0, 0).unwrap();
        assert_eq!(kept_proofs(&common).len(), 4);
    }

    #[test]
    fn tombstones_are_bounded() {
        let common = Common::new("tombstones");
        let directory = proof_tombstones(&common.0);
        fs::create_dir_all(&directory).unwrap();
        for index in 0..(PROOF_TOMBSTONE_BUDGET + 5) {
            fs::write(directory.join(format!("{index:064x}.json")), b"{}").unwrap();
        }
        bound_proof_tombstones(&common.0).unwrap();
        let kept = fs::read_dir(&directory).unwrap().flatten().count();
        assert_eq!(kept, PROOF_TOMBSTONE_BUDGET, "the oldest are removed first");
    }

    #[test]
    fn an_unwritable_tombstone_directory_keeps_the_proof() {
        // Review fix: the proof is removed only when its tombstone was
        // written. A `pruned` path that is not a directory makes the
        // tombstone write fail, so retention must keep the evidence rather
        // than destroy it silently.
        let common = Common::new("tombstone-fails");
        let ids = (1..=2u8)
            .map(|marker| publish(&common, marker))
            .collect::<Vec<_>>();
        fs::write(proof_tombstones(&common.0), b"not a directory").unwrap();
        prune_proofs(&common.0, 1).unwrap();
        assert_eq!(
            kept_proofs(&common).len(),
            2,
            "the proof is kept when its tombstone cannot be written: {ids:?}"
        );
    }

    #[test]
    fn an_unrelated_file_at_the_tombstone_path_keeps_the_proof() {
        // Review fix: only a real, readable tombstone of this proof counts
        // as the first note standing. An unrelated file — or a directory —
        // at the tombstone path is not a valid eviction record, so the
        // proof is kept.
        let common = Common::new("tombstone-unrelated");
        let ids = (1..=2u8)
            .map(|marker| publish(&common, marker))
            .collect::<Vec<_>>();
        let pruned = proof_tombstones(&common.0);
        fs::create_dir_all(&pruned).unwrap();
        fs::write(pruned.join(proof_file_name(&ids[0])), b"{}").unwrap();
        prune_proofs(&common.0, 1).unwrap();
        assert_eq!(
            kept_proofs(&common).len(),
            2,
            "an unrelated file is not a tombstone: {ids:?}"
        );
        // A directory at the path is not one either.
        let common = Common::new("tombstone-directory");
        let ids = (1..=2u8)
            .map(|marker| publish(&common, marker))
            .collect::<Vec<_>>();
        let pruned = proof_tombstones(&common.0);
        fs::create_dir_all(pruned.join(proof_file_name(&ids[0]))).unwrap();
        prune_proofs(&common.0, 1).unwrap();
        assert_eq!(
            kept_proofs(&common).len(),
            2,
            "a directory is not a tombstone: {ids:?}"
        );
        // A valid tombstone of the same proof does stand: re-publishing the
        // same proof (identical bytes, same id) and evicting it again keeps
        // the first note, un rewritten.
        let common = Common::new("tombstone-stands");
        let first = publish(&common, 1);
        publish(&common, 2);
        prune_proofs(&common.0, 1).unwrap();
        assert_eq!(kept_proofs(&common).len(), 1);
        let note = proof_tombstones(&common.0).join(proof_file_name(&first));
        let before = fs::read(&note).unwrap();
        publish(&common, 1);
        prune_proofs(&common.0, 1).unwrap();
        assert_eq!(kept_proofs(&common).len(), 1);
        let after = fs::read(&note).unwrap();
        assert_eq!(before, after, "the first note stands, un rewritten");
    }

    #[cfg(unix)]
    #[test]
    fn a_symbolic_link_at_the_tombstone_path_keeps_the_proof() {
        // Review fix: a link at the tombstone path is not a valid eviction
        // record; the proof is kept and the link's target is never written
        // through. The target holds a VALID tombstone of this very proof,
        // so the test fails if validation ever follows the link (a followed
        // link would read a matching note and let the proof be deleted).
        use std::os::unix::fs::symlink;
        let common = Common::new("tombstone-link");
        let victim = Common::new("tombstone-link-victim");
        let ids = (1..=2u8)
            .map(|marker| publish(&common, marker))
            .collect::<Vec<_>>();
        let pruned = proof_tombstones(&common.0);
        fs::create_dir_all(&pruned).unwrap();
        let target = victim.0.join("unrelated.json");
        let valid_note = serde_json::json!({
            "schema": TOMBSTONE_SCHEMA,
            "id": ids[0],
            "pruned_at_ms": 1,
            "subject": {"type": "commit", "id": "0".repeat(40)},
            "verdict": "proven",
            "recorded_at": "2026-12-28T12:00:01Z",
        });
        let target_bytes = serde_json::to_vec(&valid_note).unwrap();
        fs::write(&target, &target_bytes).unwrap();
        symlink(&target, pruned.join(proof_file_name(&ids[0]))).unwrap();
        prune_proofs(&common.0, 1).unwrap();
        assert_eq!(
            kept_proofs(&common).len(),
            2,
            "a link is not a tombstone, even a valid one: {ids:?}"
        );
        assert_eq!(
            fs::read(&target).unwrap(),
            target_bytes,
            "the target is untouched"
        );
    }

    #[cfg(unix)]
    #[test]
    fn bounding_tombstones_never_follows_a_symbolic_link() {
        // Review fix: a `pruned` path that is a symbolic link is never read
        // or removed through; the link's target keeps every file. The target
        // holds more files than the budget, so following the link would
        // remove some — the test fails if it ever does.
        use std::os::unix::fs::symlink;
        let common = Common::new("symlink-bound");
        let victim = Common::new("symlink-victim");
        for index in 0..(PROOF_TOMBSTONE_BUDGET + 5) {
            fs::write(victim.0.join(format!("{index:064x}.json")), b"{}").unwrap();
        }
        fs::create_dir_all(proofs_directory(&common.0)).unwrap();
        symlink(&victim.0, proof_tombstones(&common.0)).unwrap();
        bound_proof_tombstones(&common.0).unwrap();
        assert_eq!(
            fs::read_dir(&victim.0).unwrap().flatten().count(),
            PROOF_TOMBSTONE_BUDGET + 5,
            "the link's target keeps every file"
        );
    }

    #[cfg(unix)]
    #[test]
    fn pruning_never_counts_or_removes_a_symbolic_link() {
        // Review fix: a link named like a proof inside the store is neither
        // counted toward the budget nor removed, and pruning never reads
        // through it.
        use std::os::unix::fs::symlink;
        let common = Common::new("symlink-prune");
        let first = publish(&common, 1);
        let second = publish(&common, 2);
        let proofs = proofs_directory(&common.0);
        let link = proofs.join(proof_file_name(&format!("sha256:{}", "f".repeat(64))));
        symlink(proofs.join(proof_file_name(&first)), &link).unwrap();
        // Two real proofs against a budget of one: the oldest real proof is
        // evicted (its tombstone written to the real pruned/ directory),
        // and the link is neither counted nor removed.
        prune_proofs(&common.0, 1).unwrap();
        assert!(
            link.symlink_metadata().is_ok(),
            "the link itself is left alone"
        );
        let bare = |id: &str| id.trim_start_matches("sha256:").to_owned();
        assert_eq!(
            kept_proofs(&common),
            vec![bare(&second)],
            "the oldest real proof is evicted and the link is not counted"
        );
        assert!(
            proof_tombstones(&common.0)
                .join(proof_file_name(&first))
                .exists(),
            "the evicted proof left a tombstone"
        );
    }
}
