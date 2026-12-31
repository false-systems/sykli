//! Conformance checks for the golden fixtures of the status and review
//! contracts (WP-12-S). Each fixture in `fixtures/` is a wire example captured
//! from the real emitter and specified in `docs/contracts/`; these tests pin
//! the fixture's shape to its spec and, on Unix, pin the emitters to the
//! fixture shape, so drift in either direction fails the gate. The
//! `sykli-commit-status.v1` fixture is vendored byte-identical from false-brain
//! `agent-tooling/contracts/` (register E-03: no repo referenced it before
//! this check).

use std::collections::BTreeSet;
use std::fs;
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
#[cfg(unix)]
use std::process::Command;

fn fixture(name: &str) -> serde_json::Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(name);
    let text = fs::read_to_string(&path).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn keys(value: &serde_json::Value) -> BTreeSet<String> {
    value
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect::<BTreeSet<_>>()
}

/// The object holds exactly these keys.
fn assert_keys(value: &serde_json::Value, expected: &[&str], what: &str) {
    let expected = expected
        .iter()
        .map(|key| key.to_string())
        .collect::<BTreeSet<_>>();
    assert_eq!(keys(value), expected, "{what}");
}

/// The object holds every required key and no key outside required+optional.
fn assert_fields(value: &serde_json::Value, required: &[&str], optional: &[&str], what: &str) {
    let actual = keys(value);
    for key in required {
        assert!(actual.contains(*key), "{what}: missing {key}");
    }
    let allowed = required
        .iter()
        .chain(optional)
        .map(|key| key.to_string())
        .collect::<BTreeSet<_>>();
    for key in &actual {
        assert!(allowed.contains(key), "{what}: unknown key {key}");
    }
}

/// The JSON type of a value, tagged on each object key so a field changing
/// type (string to number, null to object) fails the comparison. Array
/// elements are not tagged: their types follow the values, which differ
/// between captures.
#[cfg_attr(not(unix), allow(dead_code))]
fn type_name(value: &serde_json::Value) -> &'static str {
    match value {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "bool",
        serde_json::Value::Number(_) => "number",
        serde_json::Value::String(_) => "string",
        serde_json::Value::Array(_) => "array",
        serde_json::Value::Object(_) => "object",
    }
}

/// Every key path of a document with its value's type: objects contribute
/// their keys, arrays recurse into every element, so array length never
/// matters.
#[cfg_attr(not(unix), allow(dead_code))]
fn shape(value: &serde_json::Value, at: &str, into: &mut BTreeSet<String>) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, child) in map {
                let path = format!("{at}.{key}");
                into.insert(format!("{path}:{}", type_name(child)));
                shape(child, &path, into);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                shape(item, &format!("{at}[]"), into);
            }
        }
        _ => {}
    }
}

#[cfg_attr(not(unix), allow(dead_code))]
fn shape_of(value: &serde_json::Value) -> BTreeSet<String> {
    let mut into = BTreeSet::new();
    shape(value, "$", &mut into);
    into
}

/// A `sykli-commit-status.v1` document carries its schema identifier, its
/// field shape and its verdict tokens per `docs/contracts/` — checked on the
/// vendored fixture and on what the emitter emits, so a changed identifier,
/// field or token spelling fails on either side.
fn check_commit_status(doc: &serde_json::Value) {
    assert_eq!(doc["schema"], "sykli-commit-status.v1");
    assert_keys(
        doc,
        &[
            "schema",
            "commit",
            "tree",
            "contract",
            "verdict",
            "conflict",
            "current",
            "historical",
            "runs",
            "unreadable_runs",
            "trust",
        ],
        "top level",
    );
    assert_keys(&doc["contract"], &["path", "hash"], "contract");
    let verdict = doc["verdict"].as_str().unwrap();
    assert!(
        ["passed", "failed", "conflict", "pending", "none", "partial"].contains(&verdict),
        "{verdict}"
    );
    if verdict != "conflict" {
        assert!(
            doc["conflict"].is_null(),
            "conflict without a conflict verdict"
        );
    }
    // A current entry is one that verifies now (passed or failed, or a
    // partial selection); every other judgement is historical.
    for (entries, judgements, what) in [
        (
            doc["current"].as_array().unwrap(),
            &["verified", "failed", "partial"][..],
            "current entry",
        ),
        (
            doc["historical"].as_array().unwrap(),
            &[
                "not-applicable",
                "unverifiable",
                "unconcluded",
                "unrecorded",
            ][..],
            "historical entry",
        ),
    ] {
        for entry in entries {
            assert_keys(
                entry,
                &[
                    "receipt",
                    "digest",
                    "run",
                    "started_at_ms",
                    "outcome",
                    "judgement",
                    "stage",
                    "refusal",
                    "recorded",
                    "retried",
                ],
                what,
            );
            let judgement = entry["judgement"].as_str().unwrap();
            assert!(judgements.contains(&judgement), "{what}: {judgement}");
            if let Some(outcome) = entry["outcome"].as_str() {
                assert!(
                    [
                        "passed", "failed", "errored", "cached", "blocked", "partial"
                    ]
                    .contains(&outcome),
                    "{what} outcome: {outcome}"
                );
            }
        }
    }
    for run in doc["runs"].as_array().unwrap() {
        assert_keys(
            run,
            &["run", "state", "outcome", "dirty", "receipt", "tasks"],
            "runs entry",
        );
        let state = run["state"].as_str().unwrap();
        assert!(
            [
                "requested",
                "running",
                "completed",
                "interrupted",
                "lost",
                "unreadable"
            ]
            .contains(&state),
            "runs entry state: {state}"
        );
        if let Some(outcome) = run["outcome"].as_str() {
            assert!(
                [
                    "passed", "failed", "errored", "cached", "blocked", "partial"
                ]
                .contains(&outcome),
                "runs entry outcome: {outcome}"
            );
        }
        for task in run["tasks"].as_array().unwrap() {
            assert_keys(task, &["name", "state", "attempts"], "runs task");
            let task_state = task["state"].as_str().unwrap();
            assert!(
                [
                    "pending",
                    "running",
                    "passed",
                    "failed",
                    "errored",
                    "cached",
                    "blocked",
                    "partial",
                    "interrupted",
                    "lost",
                ]
                .contains(&task_state),
                "runs task state: {task_state}"
            );
            // Attempts here are outcome strings, not objects; an unfinished
            // attempt projects as "running".
            for attempt in task["attempts"].as_array().unwrap() {
                let outcome = attempt.as_str().unwrap();
                assert!(
                    [
                        "passed",
                        "failed",
                        "errored",
                        "cached",
                        "blocked",
                        "partial",
                        "interrupted",
                        "lost",
                        "running",
                    ]
                    .contains(&outcome),
                    "runs task attempt: {outcome}"
                );
            }
        }
    }
    assert!(doc["unreadable_runs"].is_array());
    assert!(doc["trust"].as_str().is_some_and(|trust| !trust.is_empty()));
}

/// A `sykli-branch-status.v1` document, per `docs/contracts/`.
fn check_branch_status(doc: &serde_json::Value) {
    assert_eq!(doc["schema"], "sykli-branch-status.v1");
    assert_keys(
        doc,
        &["schema", "remote", "base", "branches", "warnings"],
        "top level",
    );
    if !doc["base"].is_null() {
        assert_keys(&doc["base"], &["branch", "commit"], "base");
    }
    assert!(!doc["branches"].as_array().unwrap().is_empty());
    for branch in doc["branches"].as_array().unwrap() {
        assert_keys(
            branch,
            &[
                "branch",
                "current",
                "commit",
                "tree",
                "proof",
                "review",
                "reviewer",
                "unresolved",
                "ahead",
                "behind",
                "land",
            ],
            "branch entry",
        );
        let proof = branch["proof"].as_str().unwrap();
        assert!(
            [
                "proven", "failed", "conflict", "pending", "none", "partial", "unknown"
            ]
            .contains(&proof),
            "{proof}"
        );
        if let Some(review) = branch["review"].as_str() {
            assert!(
                [
                    "-",
                    "none",
                    "unreadable",
                    "stale",
                    "no-evidence",
                    "overruled",
                    "unpinned",
                    "fine",
                    "look",
                    "blocking",
                ]
                .contains(&review),
                "review: {review}"
            );
        }
        // Every earlier blocking finding still without a pin or overrule;
        // null when there is none. The emitter always emits the key.
        if let Some(findings) = branch["unresolved"].as_array() {
            for finding in findings {
                assert_keys(finding, &["head", "finding", "text"], "unresolved entry");
                assert!(finding["head"].is_string(), "unresolved.head");
                assert!(
                    finding["finding"].is_null() || finding["finding"].is_u64(),
                    "unresolved.finding"
                );
                assert!(finding["text"].is_string(), "unresolved.text");
            }
        } else {
            assert!(branch["unresolved"].is_null(), "unresolved");
        }
        if !branch["land"].is_null() {
            assert_keys(
                &branch["land"],
                &["review", "person", "needs", "approval", "approved_by"],
                "land",
            );
            let land_review = branch["land"]["review"].as_str().unwrap();
            assert!(
                ["required", "off"].contains(&land_review),
                "land.review: {land_review}"
            );
            if let Some(approval) = branch["land"]["approval"].as_str() {
                assert!(
                    [
                        "-",
                        "behind",
                        "not-needed",
                        "needed",
                        "approved",
                        "stale",
                        "unreadable",
                        "unknown",
                    ]
                    .contains(&approval),
                    "land.approval: {approval}"
                );
            }
            if !branch["land"]["needs"].is_null() {
                assert_keys(
                    &branch["land"]["needs"],
                    &["review", "person", "touched", "changes_land"],
                    "land.needs",
                );
            }
        }
    }
    assert!(doc["warnings"].is_array());
}

/// A `sykli-run-status.v1` document, per `docs/contracts/`.
fn check_run_status(doc: &serde_json::Value) {
    assert_eq!(doc["schema"], "sykli-run-status.v1");
    assert_keys(
        doc,
        &[
            "schema",
            "run",
            "state",
            "generation",
            "coordinator_live",
            "requested_at_ms",
            "contract",
            "contract_digest",
            "lock_digest",
            "subject",
            "tasks",
            "receipt",
            "outcome",
            "stopped",
            "through_sequence",
            "trust",
        ],
        "top level",
    );
    let state = doc["state"].as_str().unwrap();
    assert!(
        ["requested", "running", "completed", "interrupted", "lost"].contains(&state),
        "{state}"
    );
    assert_keys(
        &doc["subject"],
        &[
            "tree",
            "commit",
            "dirty",
            "head_tree",
            "head_commit",
            "inputs_digest",
            "repository",
        ],
        "subject",
    );
    for task in doc["tasks"].as_array().unwrap() {
        assert_fields(task, &["name", "state", "attempts"], &["reused"], "task");
        let task_state = task["state"].as_str().unwrap();
        assert!(
            [
                "pending",
                "running",
                "passed",
                "failed",
                "errored",
                "cached",
                "blocked",
                "partial",
                "interrupted",
                "lost",
            ]
            .contains(&task_state),
            "task state: {task_state}"
        );
        for attempt in task["attempts"].as_array().unwrap() {
            assert_keys(
                attempt,
                &[
                    "id",
                    "started",
                    "finished",
                    "exit",
                    "signal",
                    "outcome",
                    "stopped_by",
                    "supersedes",
                    "generation",
                    "process_group",
                    "recorded",
                    "withdrawn",
                    "reason",
                ],
                "attempt",
            );
            if let Some(outcome) = attempt["outcome"].as_str() {
                assert!(
                    [
                        "passed",
                        "failed",
                        "errored",
                        "cached",
                        "blocked",
                        "partial",
                        "interrupted",
                        "lost",
                    ]
                    .contains(&outcome),
                    "attempt outcome: {outcome}"
                );
            }
        }
    }
    if let Some(outcome) = doc["outcome"].as_str() {
        assert!(
            [
                "passed", "failed", "errored", "cached", "blocked", "partial"
            ]
            .contains(&outcome),
            "run outcome: {outcome}"
        );
    }
    if !doc["receipt"].is_null() {
        assert_keys(
            &doc["receipt"],
            &["path", "digest", "present", "kept"],
            "receipt",
        );
        assert_keys(
            &doc["receipt"]["kept"],
            &["path", "present"],
            "receipt.kept",
        );
    }
    assert_eq!(
        doc["trust"],
        "trusted-local-coordinator-and-journal; no authenticity claim"
    );
}

/// A `sykli-review.v1` note, per `docs/contracts/`.
fn check_review(doc: &serde_json::Value) {
    assert_eq!(doc["schema"], "sykli-review.v1");
    assert_fields(
        doc,
        &[
            "schema",
            "tree",
            "head",
            "base",
            "level",
            "findings",
            "reviewer",
            "authors",
            "independent",
            "at",
            "overruled",
        ],
        &[
            "prompt",
            "addressed_reviewer",
            "verdict_like_lines",
            "reviewer_program",
            "follows",
        ],
        "note",
    );
    assert!(["fine", "look", "blocking"].contains(&doc["level"].as_str().unwrap()));
    assert!(["yes", "no", "unknown"].contains(&doc["independent"].as_str().unwrap()));
    for finding in doc["findings"].as_array().unwrap() {
        assert_keys(finding, &["level", "text"], "finding");
        assert!(["look", "blocking"].contains(&finding["level"].as_str().unwrap()));
    }
    if let Some(program) = doc.get("reviewer_program") {
        assert_fields(
            program,
            &["path", "sha256"],
            &["interpreter"],
            "reviewer_program",
        );
        if let Some(interpreter) = program.get("interpreter") {
            assert_keys(interpreter, &["path", "sha256"], "interpreter");
        }
    }
}

#[test]
fn the_commit_status_fixture_matches_its_spec() {
    check_commit_status(&fixture("sykli-commit-status.v1.fixture.json"));
}

#[test]
fn the_branch_status_fixture_matches_its_spec() {
    check_branch_status(&fixture("sykli-branch-status.v1.fixture.json"));
}

#[test]
fn the_run_status_fixture_matches_its_spec() {
    check_run_status(&fixture("sykli-run-status.v1.fixture.json"));
}

#[cfg(unix)]
#[path = "support/prworld.rs"]
mod prworld;

/// A `sykli-status-pr.v1` document, per `docs/contracts/sykli-status-pr.v1.md`.
fn check_status_pr(doc: &serde_json::Value) {
    assert_eq!(doc["schema"], "sykli-status-pr.v1");
    assert_keys(
        doc,
        &[
            "schema",
            "pr",
            "head",
            "base",
            "head_tree",
            "review",
            "gate",
            "ci",
            "missing",
            "warnings",
        ],
        "top level",
    );
    assert!(doc["pr"].is_number());
    for field in ["head", "base", "head_tree"] {
        let oid = doc[field].as_str().unwrap_or("");
        assert!(
            matches!(oid.len(), 40 | 64) && oid.bytes().all(|b| b.is_ascii_hexdigit()),
            "{field} is no object id: {oid:?}"
        );
    }
    assert_keys(
        &doc["review"],
        &["state", "level", "findings", "note_tree", "at", "overruled"],
        "review",
    );
    let state = doc["review"]["state"].as_str().unwrap();
    assert!(
        [
            "fresh",
            "stale",
            "unreviewed",
            "unreadable",
            "no-evidence",
            "unpinned",
            "unknown"
        ]
        .contains(&state),
        "review.state: {state}"
    );
    if !doc["review"]["level"].is_null() {
        let level = doc["review"]["level"].as_str().unwrap();
        assert!(
            ["fine", "look", "blocking"].contains(&level),
            "review.level: {level}"
        );
    }
    // findings is the note's counts, or null when no note reads — never zero
    // for a missing piece.
    if !doc["review"]["findings"].is_null() {
        assert_keys(
            &doc["review"]["findings"],
            &["blocking", "look"],
            "review.findings",
        );
        assert!(doc["review"]["findings"]["blocking"].is_number());
        assert!(doc["review"]["findings"]["look"].is_number());
    }
    if !doc["review"]["note_tree"].is_null() {
        assert!(doc["review"]["note_tree"].is_string());
    }
    if !doc["review"]["at"].is_null() {
        assert!(doc["review"]["at"].is_number());
    }
    if !doc["review"]["overruled"].is_null() {
        assert!(doc["review"]["overruled"].is_boolean());
    }
    assert_keys(&doc["gate"], &["state", "receipt"], "gate");
    let gate = doc["gate"]["state"].as_str().unwrap();
    assert!(
        ["proven", "unproven", "unknown"].contains(&gate),
        "gate.state: {gate}"
    );
    if gate == "proven" {
        assert!(
            doc["gate"]["receipt"]
                .as_str()
                .is_some_and(|receipt| receipt.starts_with("rcpt_")),
            "a proven gate names its receipt: {}",
            doc["gate"]
        );
    }
    assert_keys(&doc["ci"], &["state"], "ci");
    let ci = doc["ci"]["state"].as_str().unwrap();
    assert!(
        ["green", "failing", "pending", "unknown"].contains(&ci),
        "ci.state: {ci}"
    );
    let missing = doc["missing"].as_array().unwrap();
    let order = ["owner-word", "re-review", "gate", "ci"];
    let mut at = 0;
    for token in missing {
        let token = token.as_str().unwrap();
        let position = order.iter().position(|known| *known == token);
        assert!(position.is_some(), "unknown missing token {token:?}");
        assert!(
            position.unwrap() >= at,
            "missing tokens out of canonical order: {missing:?}"
        );
        at = position.unwrap();
    }
    assert!(doc["warnings"].is_array());
}

/// A `sykli-verdict-comment.v1` comment body, per
/// `docs/contracts/sykli-verdict-comment.v1.md`: one block between exact
/// marker lines, five lines in order, every token validated.
fn check_verdict_comment(body: &str) {
    let lines: Vec<&str> = body.lines().collect();
    assert_eq!(lines.first(), Some(&"<!-- sykli-verdict:v1 -->"), "{body}");
    assert_eq!(lines.last(), Some(&"<!-- /sykli-verdict:v1 -->"), "{body}");
    assert_eq!(
        lines.len(),
        7,
        "the comment is a marker pair and five lines: {body}"
    );
    let level = lines[1]
        .strip_prefix("## sykli review: ")
        .expect("level line");
    assert!(
        ["fine", "look", "blocking"].contains(&level),
        "level: {level}"
    );
    let head_base = lines[2].strip_prefix("head: ").expect("head/base line");
    let (head, rest) = head_base.split_once(" base: ").expect("base");
    let (base, freshness) = rest
        .split_once(" (")
        .and_then(|(base, rest)| rest.strip_suffix(')').map(|f| (base, f)))
        .expect("freshness");
    for oid in [head, base] {
        assert!(
            oid.len() == 12 && oid.bytes().all(|b| b.is_ascii_hexdigit()),
            "short oid: {oid:?}"
        );
    }
    assert!(
        ["fresh", "stale"].contains(&freshness),
        "freshness: {freshness}"
    );
    let findings = lines[3].strip_prefix("findings: ").expect("findings line");
    let (blocking, look) = findings
        .split_once(" blocking · ")
        .and_then(|(b, rest)| rest.strip_suffix(" look").map(|l| (b, l)))
        .expect("findings counts");
    assert!(
        blocking.parse::<u64>().is_ok(),
        "blocking count: {blocking}"
    );
    assert!(look.parse::<u64>().is_ok(), "look count: {look}");
    let gate_ci = lines[4].strip_prefix("gate: ").expect("gate/CI line");
    let (gate, ci) = gate_ci.split_once(" · CI: ").expect("CI state");
    assert!(
        ["proven", "unproven", "unknown"].contains(&gate),
        "gate: {gate}"
    );
    assert!(
        ["green", "failing", "pending", "unknown"].contains(&ci),
        "ci: {ci}"
    );
    let missing = lines[5].strip_prefix("missing: ").expect("missing line");
    if missing != "none" {
        let order = ["owner-word", "re-review", "gate", "ci"];
        let mut at = 0;
        for token in missing.split(", ") {
            let position = order.iter().position(|known| *known == token);
            assert!(position.is_some(), "unknown missing token {token:?}");
            assert!(position.unwrap() >= at, "missing tokens out of order");
            at = position.unwrap();
        }
    }
}

#[test]
fn the_review_fixture_matches_its_spec() {
    check_review(&fixture("sykli-review.v1.fixture.json"));
}

#[test]
fn the_status_pr_fixture_matches_its_spec() {
    check_status_pr(&fixture("sykli-status-pr.v1.fixture.json"));
}

#[test]
fn the_verdict_comment_fixture_matches_its_spec() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join("sykli-verdict-comment.v1.fixture.txt");
    let body = fs::read_to_string(&path).unwrap();
    check_verdict_comment(&body);
}

/// The pull request emitters still emit the fixture shape: the same
/// documents captured into the fixtures, checked against the specs and
/// compared key path by key path (the status document) and line by line (the
/// comment). A field added, renamed or dropped, a token respelled, on either
/// side, fails here. Hermetic: a bare origin, a fake `gh`, a fake reviewer —
/// no real GitHub is touched.
#[cfg(unix)]
#[test]
fn the_pr_emitters_still_emit_the_fixture_shape() {
    let (world, document, comment) = prworld::happy_path("drift");
    check_status_pr(&document);
    assert_eq!(
        shape_of(&document),
        shape_of(&fixture("sykli-status-pr.v1.fixture.json")),
        "status-pr drift"
    );
    check_verdict_comment(&comment);
    let fixture_comment = fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("fixtures")
            .join("sykli-verdict-comment.v1.fixture.txt"),
    )
    .unwrap();
    let emitted: Vec<&str> = comment.lines().collect();
    let captured: Vec<&str> = fixture_comment.lines().collect();
    assert_eq!(emitted.len(), captured.len(), "comment line count drift");
    // The static skeleton of each line — with the variable values (short
    // oids, counts, the missing list) masked — must not drift.
    let mask = |line: &str| {
        let mut masked = String::new();
        let mut rest = line;
        while let Some(at) = rest.find(|c: char| c.is_ascii_hexdigit() || c.is_ascii_digit()) {
            masked.push_str(&rest[..at]);
            let run = rest[at..]
                .find(|c: char| !(c.is_ascii_hexdigit() || c.is_ascii_digit()))
                .unwrap_or(rest.len() - at);
            masked.push_str(if run == 12 { "OID" } else { "N" });
            rest = &rest[at + run..];
        }
        masked.push_str(rest);
        masked
    };
    for (emitted, captured) in emitted.iter().zip(captured.iter()) {
        assert_eq!(
            mask(emitted),
            mask(captured),
            "comment line drift: {emitted:?} vs {captured:?}"
        );
    }
    world.done();
}

/// A scratch repository mirroring the fixture captures: a contract of two
/// tasks, `main` pushed to a bare `origin` as its default branch, and a
/// `feature` branch one commit ahead. Returns the root and the first run id.
#[cfg(unix)]
fn fixture_repo(name: &str) -> (PathBuf, String) {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!("sykli-contracts-{name}-{nonce}"));
    let root = base.join("repo");
    let remote = base.join("remote.git");
    fs::create_dir_all(&root).unwrap();
    let git = |dir: &Path, args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    git(
        &base,
        &[
            "init",
            "--bare",
            "-q",
            "-b",
            "main",
            remote.to_str().unwrap(),
        ],
    );
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["config", "user.name", "Fixture"]);
    git(&root, &["config", "user.email", "fixture@example.invalid"]);
    git(
        &root,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    fs::write(
        root.join("sykli.json"),
        r#"{"schema":"sykli-contract.v1","tasks":[
    {"name":"lint","run":"true","inputs":["sykli.json"]},
    {"name":"test","run":"true","inputs":["sykli.json"],"after":["lint"]}
]}"#,
    )
    .unwrap();
    fs::write(root.join("README.md"), "fixture repo\n").unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "fixture base"]);
    git(&root, &["push", "-q", "-u", "origin", "main"]);
    // Name the default branch explicitly: `set-head --auto` would follow the
    // bare repository's HEAD, which differs between git installations.
    git(&root, &["remote", "set-head", "origin", "main"]);
    let sykli = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(args)
            .arg("--json")
            // The shadow v2 projector is opt-in per environment; the drift
            // test compares v1 documents, so the opt-in must not leak in from
            // a developer's shell.
            .env_remove("SYKLI_COMMIT_STATUS_V2")
            .current_dir(&root)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "sykli {args:?}: {out:?}");
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    sykli(&["run", "sykli.json"]);
    let runs = root.join(".git/sykli/runs");
    let first = fs::read_dir(&runs)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert_eq!(first.len(), 1, "{first:?}");
    let first_run = first[0].clone();
    git(&root, &["checkout", "-q", "-b", "feature"]);
    fs::write(root.join("README.md"), "fixture repo\nmore fixture work\n").unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "feature work"]);
    sykli(&["run", "sykli.json"]);
    (root, first_run)
}

/// The emitters still emit the fixture shape: the same documents captured
/// into the fixtures, checked against the spec's identifiers and tokens and
/// compared key path by key path with the fixture. A field added, renamed or
/// dropped, a schema identifier or token respelled, on either side, fails here.
#[cfg(unix)]
#[test]
fn the_emitters_still_emit_the_fixture_shape() {
    let (root, first_run) = fixture_repo("drift");
    let sykli = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(args)
            .arg("--json")
            .env_remove("SYKLI_COMMIT_STATUS_V2")
            .current_dir(&root)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "sykli {args:?}: {out:?}");
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    let branch = sykli(&["status"]);
    check_branch_status(&branch);
    // Git before 2.41 cannot count ahead/behind, and the contract then emits
    // both distances null, null land.needs and approval "unknown" for every
    // branch, saying so in warnings. Exclude exactly those documented paths
    // from both sides — everything else is still compared, so unrelated
    // drift fails on old git too. The exclusion activates only on that exact
    // signature (both distances null for every branch, with the warning that
    // says why): a branch with only one distance null is malformed and fails
    // loud, on old and modern git alike.
    let mut emitted_shape = shape_of(&branch);
    let mut fixture_shape = shape_of(&fixture("sykli-branch-status.v1.fixture.json"));
    let branches = branch["branches"].as_array().unwrap();
    let null_distances = branches
        .iter()
        .filter(|branch| branch["ahead"].is_null() && branch["behind"].is_null())
        .count();
    if null_distances > 0 {
        assert_eq!(
            null_distances,
            branches.len(),
            "some but not all branch distances are null: git counts them or none do"
        );
        let distance_warning = branch["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|warning| {
                warning
                    .as_str()
                    .is_some_and(|text| text.contains("git 2.41 or later counts it"))
            });
        assert!(
            distance_warning,
            "null branch distances without the warning that says why"
        );
        eprintln!(
            "null branch distances (git cannot count ahead-behind): excluding the \
             distance-dependent paths from the branch-status shape comparison"
        );
        for shape in [&mut emitted_shape, &mut fixture_shape] {
            shape.retain(|path| {
                !path.starts_with("$.branches[].ahead")
                    && !path.starts_with("$.branches[].behind")
                    && !path.starts_with("$.branches[].land.needs")
            });
        }
    }
    assert_eq!(emitted_shape, fixture_shape, "branch status drift");
    let run = sykli(&["status", "--run", &first_run]);
    check_run_status(&run);
    assert_eq!(
        shape_of(&run),
        shape_of(&fixture("sykli-run-status.v1.fixture.json")),
        "run status drift"
    );
    // A kept receipt of HEAD's tree that its run did not conclude with lands
    // in `historical`, as in the vendored fixture: copy the feature run's
    // receipt and change a byte of its content.
    let runs = fs::read_dir(root.join(".git/sykli/runs"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    let feature_run = runs.iter().find(|run| *run != &first_run).unwrap().clone();
    let status = sykli(&["status", "--run", &feature_run]);
    let digest = status["receipt"]["digest"].as_str().unwrap().to_string();
    let receipt = root
        .join(".sykli/receipts")
        .join(format!("rcpt_{digest}.json"));
    let mut forged: serde_json::Value =
        serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
    forged["outcome"] = serde_json::json!("failed");
    fs::write(
        root.join(".sykli/receipts/rcpt_forged.json"),
        serde_json::to_vec(&forged).unwrap(),
    )
    .unwrap();
    let commit = sykli(&["status", "--commit", "HEAD"]);
    check_commit_status(&commit);
    assert!(
        !commit["historical"].as_array().unwrap().is_empty(),
        "the forged receipt should land in historical"
    );
    assert_eq!(
        shape_of(&commit),
        shape_of(&fixture("sykli-commit-status.v1.fixture.json")),
        "commit status drift"
    );
    fs::remove_dir_all(root.parent().unwrap()).unwrap();
}
